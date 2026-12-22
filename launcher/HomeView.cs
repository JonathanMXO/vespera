// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace Larp
{
    sealed class HomeView
    {
        readonly Form host;
        readonly Store store;
        readonly Opt[] options;
        readonly GlassScroll page = new GlassScroll();
        readonly Panorama banner = new Panorama();
        readonly ImageDeck deck;
        readonly Button library;
        readonly Button detail = Theme.Button(L.T("Detalles del equipo"), ButtonKind.Ghost);
        readonly SummaryStrip specs = new SummaryStrip(true), numbers = new SummaryStrip(false);
        readonly DesktopFacts facts = new DesktopFacts();
        readonly Button light;
        readonly Control[] tabs;
        bool working;
        readonly Button tips = Theme.Button(L.T("Ayuda"), ButtonKind.Ghost);
        readonly Section profile = new Section(L.T("Perfil actual"), Theme.PictureMark);
        readonly Section machine = new Section(L.T("Tu equipo"), Theme.ChipMark);
        readonly HeroText heading = new HeroText(true), mode = new HeroText(false);
        readonly Button start = Theme.Button(L.T("Inicio"), ButtonKind.Ghost);
        readonly Button image = Theme.Button(L.T("Imagen"), ButtonKind.Ghost);
        readonly Button edit = Theme.Button(L.T("Editar perfil"), false);

        readonly Button links = Theme.Button(L.T("Comunidad"), ButtonKind.Ghost);
        readonly Control settings, picture, help, status, logo, word, controls;
        readonly Button play, preset, advanced, captures, logs, check, update, report;
        readonly Button profiles = Theme.Button(L.T("Perfiles"), ButtonKind.Ghost);
        readonly Button storage = Theme.Button(L.T("Almacenamiento"), ButtonKind.Ghost);
        readonly Button finish = Theme.Button("", false), motion = Theme.Button("", false);
        readonly GlassScroll storageView = new GlassScroll();
        readonly StoragePane space = new StoragePane();
        readonly Label shortcutsBar = Theme.Label("", Theme.Small, Theme.Dim);
        readonly Label gpu = Theme.Label("", Theme.Small, Theme.Dim);
        readonly Timer entrance = new Timer { Interval = 20 };
        readonly System.Diagnostics.Stopwatch travel = new System.Diagnostics.Stopwatch();
        Control entering;
        readonly HomeCard[] cards = { new HomeCard(HomeCard.Shows.Time), new HomeCard(HomeCard.Shows.Last), new HomeCard(HomeCard.Shows.Machine) };
        PlayHistory played = PlayHistory.Load(PlayHistory.FileName);
        string sky = Night.SkyNow();
        DateTime logged;
        bool reading;
        internal bool Reading { get { return reading; } }

        // What the last session left, read on another thread when Home comes back: never while a game runs.
        void Remember()
        {
            Facts();
            if (sky != Night.SkyNow()) { sky = Night.SkyNow(); ((ScaledForm)host).Recompose(); }
            if (reading || working || MainForm.GameRuns()) return;
            DateTime now = System.IO.Directory.Exists(Store.LogDir) ? System.IO.Directory.GetLastWriteTimeUtc(Store.LogDir) : DateTime.MinValue;
            string play = System.IO.Path.Combine(Store.LogDir,"play.log");
            if (System.IO.File.Exists(play) && System.IO.File.GetLastWriteTimeUtc(play) > now) now = System.IO.File.GetLastWriteTimeUtc(play);
            if (now == logged) return;
            logged = now;
            reading = true;
            string runtime = Settings.LarpExe(), shots = runtime == null ? System.IO.Path.Combine(Store.Dir,"screenshots") :
                Settings.Environment_(store,options,runtime)["LARP_SCREENSHOTS_DIR"];
            int height = S(190);
            System.Threading.ThreadPool.QueueUserWorkItem(delegate {
                PlayHistory next = PlayHistory.Load(PlayHistory.FileName);
                if (next.Read(Store.LogDir,shots)) next.Save(PlayHistory.FileName);
                Image picture = next.Count == 0 ? null : HomeCard.Small(next.Shot,height);
                try { host.BeginInvoke((MethodInvoker)delegate { reading = false; Show(next); cards[1].Picture(picture); }); }
                catch (InvalidOperationException) { if (picture != null) picture.Dispose(); }   // the window closed meanwhile
            });
        }

        void Show(PlayHistory next)
        {
            played = next;
            cards[0].Set(played);
            cards[1].Set(played);
            double lit = Night.Share(played.Hours);
            if (Math.Abs(lit-Night.Lit) < .002 && (lit < 1 || Night.Lit >= 1)) return;
            Night.Lit = lit;
            ((ScaledForm)host).Recompose();
        }

        void Facts()
        {
            var power = SystemInformation.PowerStatus;
            bool battery = power.PowerLineStatus == PowerLineStatus.Offline;
            double free = Machine.FreeGB(), disk = 0;
            try { disk = new System.IO.DriveInfo(System.IO.Path.GetPathRoot(Store.Dir)).AvailableFreeSpace / 1073741824.0; }
            catch (Exception ex) { if (!(ex is System.IO.IOException || ex is UnauthorizedAccessException || ex is ArgumentException)) throw; }
            string card = facts.Card.Replace("NVIDIA GeForce ","").Replace("AMD ","").Replace(" Laptop GPU","");
            cards[2].Set(new[] { L.T("Gráfica"), L.T("Corriente"), L.T("RAM libre"), L.T("Espacio en disco") },
                new[] { card, battery ? L.T("Batería, irá más lento") : L.T("Conectada"), DesktopFacts.Amount(free), disk > 0 ? disk.ToString("0") + " GB" : "—" },
                battery ? 1 : free > 0 && free < 2 ? 2 : disk > 0 && disk < 10 ? 3 : -1);
        }
        int atRest, view;
        bool editing, arranging;
        internal static int EntranceOffset(double ms, int pixels)
        {
            double t = Math.Max(0,1-ms/210.0);
            return (int)Math.Round(pixels*t*t*t);
        }
        void Settle()
        {
            entrance.Stop();
            if (entering != null && !entering.IsDisposed) entering.Top = atRest;
            entering = null;
        }
        void ShowFinish()
        {
            finish.Text = Night.Solid ? L.T("Sólido") : L.T("Cristal");
            finish.AccessibleName = L.T("Acabado de los paneles") + " · " + finish.Text;
            motion.Text = Night.Paused ? "▶" : "Ⅱ";
            motion.AccessibleName = Night.Paused ? L.T("Activar animaciones") : L.T("Pausar animaciones");
        }

        // The state over the headline, in the colour of what it asks for.
        public static string Kicker(bool runtime, bool selected)
        {
            return !runtime ? L.T("Instalación incompleta") : !selected ? L.T("Un paso más") : L.T("Todo listo");
        }

        public static string Headline(bool runtime, bool selected)
        {
            return !runtime ? L.T("Falta el motor de Vespera") :
                !selected ? L.T("Elige tu copia del juego") : L.T("Listo para jugar");
        }

        public static bool Stacked(int width, float dpi) { return width < 840 * dpi / 96; }

        public HomeView(Form form, Store s, Opt[] opts, Control game, Control pic, Control hint, Control notice,
            Button[] buttons, Action pick)
        {
            host = form; store = s; options = opts;
            settings = game; picture = pic; help = hint; status = notice;
            play = buttons[0]; preset = buttons[1]; advanced = buttons[2]; captures = buttons[3]; logs = buttons[4];
            check = buttons[5]; update = buttons[6]; report = buttons[7];
            foreach (Control c in form.Controls)
            {
                if (c is Wordmark) word = c;
                if (c is LogoBox) logo = c;
                if (c.Name == "ControlsTab") controls = c;
            }
            deck = new ImageDeck(settings, picture);
            library = form.Controls["ProfileLibrary"] as Button;
            light = form.Controls["SixGBShortcut"] as Button;
            tabs = new Control[] { start, image, controls, advanced, profiles, storage };
            profiles.Name = "ProfilesTab";
            storage.Name = "StorageTab";
            profiles.Click += delegate { Navigate(2); };
            storage.Click += delegate { Navigate(3); };
            storageView.Controls.Add(space);
            space.Snapshot = store.Snapshot;
            space.Back += delegate { Navigate(0); };
            finish.Click += delegate {
                Night.Solid = !Night.Solid;
                ShowFinish();
                ((ScaledForm)host).Recompose();
            };
            motion.Click += delegate { Night.Paused = !Night.Paused; ShowFinish(); Motion(); };
            motion.Enabled = Night.Motion || Night.Paused;
            finish.Enabled = !Night.RequiresSolid;
            if (Night.RequiresSolid) Night.Solid = true;
            ShowFinish();
            entrance.Tick += delegate {
                if (entering == null || !CanMove() || travel.ElapsedMilliseconds >= 210) { Settle(); return; }
                entering.Top = atRest + EntranceOffset(travel.Elapsed.TotalMilliseconds,S(7));
            };
            host.Disposed += delegate { entrance.Dispose(); };
            start.Name = "HomeTab";
            image.Name = "PictureTab";
            image.AccessibleDescription = L.T("Buscar ajustes con Ctrl+F");
            start.Click += delegate { SelectPage(false); };
            edit.Click += delegate { SelectPage(true); };
            image.Click += delegate { SelectPage(true); };

            detail.Click += delegate { facts.Open(host); };
            tips.Click += delegate { help.Visible = !help.Visible; if (help.Visible) help.BringToFront(); };
            for (int i=0; i<tabs.Length; i++)
            {
                if (tabs[i] == null) continue;
                var tab=(FlatButton)tabs[i];
                tab.Navigation = true;
                tab.NavIcon = i >= 4 ? 3 : i;
                tab.Cursor = Cursors.Hand;
            }
            // The footer's buttons as the navigation draws its own, each in its colour.
            Color[] dock = { Color.FromArgb(240,180,118), Color.FromArgb(234,140,124), Color.FromArgb(110,196,208) };
            Button[] footer = { captures, logs, report };
            for (int i = 0; i < footer.Length; i++)
            {
                var b = footer[i] as FlatButton;
                if (b == null) continue;
                b.Navigation = true;
                b.NavIcon = -1;
                b.Brand = dock[i];
            }
            links.Name = "Community";
            links.AccessibleRole = AccessibleRole.ButtonMenu;
            links.Cursor = Cursors.Hand;
            ((FlatButton)links).Navigation = true;
            ((FlatButton)links).NavIcon = 4;
            ((FlatButton)links).SelectedTab = false;
            var keys = new ToolTip();
            keys.SetToolTip(numbers,L.T("Selecciona una cifra para abrir su ajuste. Usa las flechas y pulsa Intro."));
            keys.SetToolTip(image, image.AccessibleDescription);
            keys.SetToolTip(edit,L.T("Imagen") + "  ·  Ctrl+F");
            keys.SetToolTip(finish,L.T("Acabado de los paneles"));
            keys.SetToolTip(motion,L.T("Pausar o activar animaciones"));
            foreach (Control c in tabs) if (c != null) keys.SetToolTip(c,c.Text);
            if (word != null) keys.SetToolTip(word,word.AccessibleDescription);
            host.Disposed += delegate { keys.Dispose(); };
            advanced.Text = L.T("Avanzado");
            report.Text = L.T("Soporte");
            var menu = new ContextMenuStrip { ShowImageMargin = true, ImageScalingSize = new Size(S(20),S(20)), Font = Theme.Body };
            menu.AccessibleName = links.Text;
            menu.Padding = new Padding(S(5));
            links.ContextMenuStrip = menu;
            for (int i = 8; i < buttons.Length; i++)
            {
                Button b = buttons[i];
                form.Controls.Remove(b);
                ToolStripItem channel = menu.Items.Add(b.Text + "     ↗", null, delegate { b.PerformClick(); });
                channel.Padding = new Padding(S(9),S(8),S(16),S(8));
                channel.ForeColor = Theme.Text;
                var glyph=NavigationArt.Channel(i==8);
                channel.Image=glyph;
                form.Disposed += delegate { glyph.Dispose(); };
                form.Disposed += delegate { b.Dispose(); };
            }
            menu.Items.Add(new ToolStripSeparator());
            menu.Items.Add(L.T("Acerca de Vespera"), null, delegate {
                facts.About(host);
            });
            menu.Opened += delegate { ((FlatButton)links).SelectedTab = true; links.Invalidate(); };
            menu.Closed += delegate { ((FlatButton)links).SelectedTab = false; links.Invalidate(); };
            links.Click += delegate { if (!working) menu.Show(links, new Point(0,-S(5)), ToolStripDropDownDirection.AboveRight); };
            form.Disposed += delegate { menu.Dispose(); };
            page.BackColor = Theme.Back;
            page.Controls.AddRange(new Control[] { profile, machine });
            shortcutsBar.AutoSize = gpu.AutoSize = false;
            shortcutsBar.AutoEllipsis = gpu.AutoEllipsis = true;
            shortcutsBar.TextAlign = ContentAlignment.MiddleLeft;
            gpu.TextAlign = ContentAlignment.MiddleRight;
            gpu.Text = facts.Card + "   ·   " + facts.Memory;
            shortcutsBar.Text = "F9  " + L.T("Rendimiento") + "       F10  " + L.T("Ajustes") + "       F12  " + L.T("Captura");
            keys.SetToolTip(gpu,gpu.Text);
            banner.AutoScroll = true;
            banner.Name = "Landing";
            ((FlatButton)edit).Mark = Theme.PictureMark;
            banner.Controls.AddRange(new Control[] { heading, mode, play, edit });
            banner.Controls.AddRange(cards);
            Night.Lit = Night.Share(played.Hours);
            cards[0].Set(played); cards[1].Set(played);
            profile.Controls.AddRange(new Control[] { numbers, preset });
            if (library != null) { profile.Controls.Add(library); library.Visible = true; }
            machine.Controls.AddRange(new Control[] { specs, detail });
            if (light != null && facts.CompactNvidia) { machine.Controls.Add(light); light.Visible = true; }
            specs.Set(facts.Card, facts.Cpu, facts.Memory, facts.Ram, facts.Threads, facts.Capability);
            host.Controls.AddRange(new Control[] { page, deck, help, start, image, links, tips, profiles, storage, finish, motion, banner, storageView, shortcutsBar, gpu });
            var pathMenu = new ContextMenuStrip();
            pathMenu.Items.Add(L.T("Cambiar ejecutable"), null, delegate { if (!working) pick(); });
            edit.ContextMenuStrip = pathMenu;
            host.Disposed += delegate { pathMenu.Dispose(); };

            numbers.Jump = delegate(int index) {
                SelectPage(true);
                string key = new[] { "resolution", "fps", "framegen", "upscaler_mode", "textures", "raytracing" }[index];
                Opt opt = Array.Find(options, o => o.Key == key);
                if (opt == null) return;
                foreach (Control card in new[] { settings, picture })
                    foreach (Control panel in card.Controls)
                        if (panel is OptionsPanel)
                            foreach (Control c in panel.Controls)
                                if (c is IPick && (c.AccessibleName == opt.Label || c.Name == opt.Key)) { c.Focus(); return; }
            };
            string[] titles = Array.ConvertAll(tabs, b => b == null ? "" : b.Text);
            Action<bool> shortcuts = delegate(bool visible)
            {
                for (int i=0;i<tabs.Length;i++)
                    if (tabs[i] != null) tabs[i].Text = visible ? "Alt+" + (i+1) : titles[i];
            };
            host.KeyUp += delegate(object sender, KeyEventArgs e) { if (e.KeyCode == Keys.Menu) shortcuts(false); };
            host.Deactivate += delegate { shortcuts(false); Motion(); };
            host.KeyPreview = true;
            host.KeyDown += delegate(object sender, KeyEventArgs e)
            {
                if (e.KeyData == Keys.Escape && !working && view != 0 && !e.Handled)
                {
                    foreach (Control c in host.Controls) if (c is SettingsSearch && c.Visible) return;
                    if (host.ActiveControl is ComboBox && ((ComboBox)host.ActiveControl).DroppedDown) return;
                    e.SuppressKeyPress = true;
                    Navigate(0);
                    return;
                }
                if (e.KeyCode == Keys.Menu && !working) { shortcuts(true); return; }
                int index = (int)e.KeyCode - (int)Keys.D1;
                if (working || e.Modifiers != Keys.Alt || index < 0 || index >= tabs.Length || tabs[index] == null) return;
                e.SuppressKeyPress = true;
                shortcuts(false);
                ((Button)tabs[index]).PerformClick();
            };
            host.Activated += delegate {
                if (!working && host.Visible) RefreshValues(Settings.LarpExe() != null, System.IO.File.Exists(Settings.SelectedPath(store,"game_exe")));
                if (host.Visible) Remember();
                Motion();
            };
            host.VisibleChanged += delegate { if (!host.Visible) banner.Release(); Motion(); };
            host.SizeChanged += delegate { if (host.WindowState == FormWindowState.Minimized) banner.Release(); Motion(); };
            SelectPage(false);
        }

        string Value(string key)
        {
            Opt o = Array.Find(options, row => row.Key == key);
            if (o == null) return "";
            return (o.NamesFor == null ? o.Names : o.NamesFor(store))[Array.IndexOf(o.Values, o.Of(store))];
        }

        public void RefreshValues(bool runtime, bool selected)
        {
            heading.Text = Headline(runtime, selected);
            heading.Kicker(Kicker(runtime, selected), runtime && selected ? Theme.Good : Theme.Caution);
            play.Text = Primary(runtime, selected);
            play.Font = Theme.Strong;
            ((FlatButton)play).PlayMark = runtime && selected;
            ((FlatButton)play).Mark = runtime && selected ? null : (Action<Graphics, Rectangle, Color>)Theme.FolderMark;
            string size = Value("resolution");
            string output = size == "1920x1080" ? "1080p" : size.Replace("x","×");
            mode.Text = Value("console") + "    |    " + output + "    |    " + Value("upscaler") + " " + Value("upscaler_mode");
            string custom = Array.Exists(options, row => row.Recommended != null && row.Recommended != row.Of(store))
                ? L.T("Personalizado") : L.T("Perfil actual");
            profiles.AccessibleDescription = custom + " · " + Value("window");
            string fg = Settings.Value(store, options, "framegen");
            string limit = Settings.Value(store, options, "fps");
            numbers.Set(size, Value("upscaler") + "   ·   " + Value("upscaler_mode"),
                size.EndsWith("x1080") && size.StartsWith("1920") ? "1080p" : size.Replace("x", "×"),
                limit, fg == "off" ? L.T("No") : fg.Replace("x","×"),
                L.T("Texturas") + "  " + Value("textures") + "\nRT  " + Value("raytracing"));
            if (runtime && selected) mode.Text = custom + "    ·    " + mode.Text;
            if (!runtime) mode.Text = L.T("Revisa la carpeta del motor antes de jugar.");
        }

        public static string Primary(bool runtime, bool selected)
        {
            return !runtime ? L.T("Revisar instalación") : selected ? L.T("Jugar") : L.T("Elegir ejecutable");
        }

        public void Installation()
        {
            string dir = System.IO.Path.GetDirectoryName(Application.ExecutablePath);
            if (MessageBox.Show(host, L.T("Coloca vespera.exe o larp.exe junto al launcher o en la carpeta bin.") +
                "\n\n" + dir + "\n\n" + L.T("¿Abrir esta carpeta?"), L.T("Revisar instalación"),
                MessageBoxButtons.YesNo, MessageBoxIcon.Information) == DialogResult.Yes)
            {
                try { System.Diagnostics.Process.Start("explorer.exe", "\"" + dir + "\""); }
                catch (Exception ex) { MessageBox.Show(host, ex.Message); }
            }
            RefreshValues(Settings.LarpExe() != null, System.IO.File.Exists(Settings.SelectedPath(store, "game_exe")));
        }

        void SelectPage(bool show) { Navigate(show ? 1 : 0); }
        void Navigate(int next)
        {
            Settle();
            if (view == 3 && next != 3) space.Cancel();
            bool change = view != next;
            view = next;
            editing = next == 1;
            page.AutoScrollPosition = Point.Empty;
            page.Visible = next == 2;
            deck.Visible = editing;
            banner.Visible = next == 0;
            storageView.Visible = next == 3;
            deck.MoveTo(0);
            Button[] pages = { start, image, profiles, storage };
            foreach (Button b in pages)
            {
                ((FlatButton)b).SelectTab(b == pages[next], !working && host.Visible);
                b.Invalidate();
            }
            host.AcceptButton = next == 0 ? play : null;
            Arrange();
            if (host.Visible) (next == 0 ? play : pages[next]).Focus();
            Motion();
            if (next == 3 && change && host.Visible) space.MeasureNow();
            if (change && CanMove())
            {
                entering = new Control[] {banner,deck,page,storageView}[next];
                atRest = entering.Top;
                entering.Top += S(7);
                travel.Restart();
                entrance.Start();
            }
        }

        bool CanMove()
        {
            return !working && host.Visible && Form.ActiveForm == host &&
                host.WindowState != FormWindowState.Minimized && Night.Motion;
        }
        void Motion()
        {
            if (!CanMove()) Settle();
            banner.Animate(host.Visible,host.WindowState == FormWindowState.Minimized,Form.ActiveForm == host,view == 0,working);
        }

        public void SetBusy(bool busy)
        {
            working = busy;
            if (busy) { space.Cancel(); Settle(); if (view != 0) Navigate(0); }
            image.Enabled = start.Enabled = edit.Enabled = report.Enabled = detail.Enabled = links.Enabled = numbers.Enabled = !busy;
            profiles.Enabled = storage.Enabled = !busy;
            finish.Enabled = !busy && !Night.RequiresSolid;
            motion.Enabled = !busy && (Night.Motion || Night.Paused);
            if (library != null) library.Enabled = !busy;
            if (light != null) light.Enabled = !busy;
            if (controls != null) controls.Enabled = !busy;
            Motion();
        }

        // Keep the value column and file picker in view on small displays.
        static void FitCard(Control card, int width)
        {
            int delta = width - card.Width;
            if (delta == 0) return;
            card.Width = width;
            foreach (Control item in card.Controls)
            {
                if (item is OptionsPanel)
                {
                    item.Width += delta;
                    foreach (Control option in item.Controls)
                        if (option is IPick) option.Width = Math.Max(1, option.Width + delta);
                }
                else if (item is FieldBox) item.Width = Math.Max(1, item.Width + delta);
                else if (item is Button) item.Left += delta;
            }
        }

        static int S(int n) { return Theme.S(n); }
        public void Arrange()
        {
            if (arranging || host.ClientSize.Width < 100) return;
            arranging = true;
            try
            {
                Settle();
                int width = host.ClientSize.Width, height = host.ClientSize.Height;
                if (height < 2) return;
                bool stack = width < S(1070);
                bool tiny = width < S(737);
                bool shortWindow = height < S(565);
                int pad = tiny ? S(12) : Night.Margin(width), gap = S(12);
                int area = Math.Max(1,width-2*pad);
                int brand = S(shortWindow ? 30 : 40), head = S(shortWindow ? 44 : stack ? 60 : 92);
                int y = (head-brand)/2;
                if (logo != null) logo.SetBounds(pad,y,brand,brand);
                if (word != null) word.SetBounds(pad+brand+S(10),y,S(116),brand);
                motion.SetBounds(width-pad-S(44),y,S(44),brand);
                finish.SetBounds(motion.Left-S(101),y,S(92),brand);
                Control[] row = { start, image, controls, storage, profiles, advanced };
                int navLeft = stack ? pad : pad + S(170);
                int navWidth = stack ? area : Math.Max(1,finish.Left-gap-navLeft);
                int tabH = S(shortWindow ? 30 : 39);
                int navTop = stack ? head : (head-tabH)/2;
                int total = 0;
                foreach (Control tab in row) total += tab == storage ? 150 : tab == start ? 83 : 111;
                int maxRow = Math.Min(navWidth,S(total+28));
                navLeft += (navWidth-maxRow)/2;
                int pos = 0;
                for (int i = 0; i < row.Length; i++)
                {
                    Control tab = row[i];
                    int first = pos;
                    pos += tab == storage ? 150 : tab == start ? 83 : 111;
                    if (tab == null) continue;
                    if (tiny) tab.SetBounds(pad+area*(i%3)/3,navTop+(i/3)*tabH,area/3,tabH);
                    else tab.SetBounds(navLeft+first*maxRow/total,navTop,Math.Max(1,(pos-first)*maxRow/total),tabH);
                }
                int top = (stack ? navTop+tabH*(tiny ? 2 : 1) : head) + S(4);
                int tools = S(shortWindow ? 27 : 34);
                int footY = height - tools - S(6);
                int unit = Math.Max(1,Math.Min(S(116),(area-(tiny ? 0 : S(213)))/4));
                int x = pad;
                foreach (Button b in new Button[] { captures, logs, report, links })
                {
                    b.SetBounds(x,footY,unit,tools);
                    x += unit;
                }
                check.SetBounds(width-pad-S(210),tiny ? footY-tools : footY,S(210),tools);
                update.Bounds = check.Bounds;
                int line = tiny ? footY-tools : footY;
                bool showKeys = view==0 && !shortWindow && !tiny;
                shortcutsBar.Visible = showKeys;
                gpu.Visible = false;
                if (showKeys)
                {
                    line -= S(36);
                    shortcutsBar.SetBounds(pad,line,area/2,S(32));
                    gpu.SetBounds(pad+area/2,line,area-area/2,S(32));
                }
                int hNotice = shortWindow ? S(28) : S(40);
                status.SetBounds(pad,line-hNotice,area,hNotice);
                int h = Math.Max(1,status.Top-top-S(5));
                int sb = SystemInformation.VerticalScrollBarWidth;
                bool narrow = Stacked(width, Scaling.Dpi);
                tips.Visible = editing && narrow;
                help.Visible = editing && !narrow;
                if (editing)
                {
                    int full = Math.Min(area,S(970));
                    int startX = (width-full)/2;
                    int leftWidth = Math.Max(S(340),Math.Min(S(554),full-sb-(narrow ? 0 : gap+S(226))));
                    FitCard(settings,leftWidth);
                    FitCard(picture,leftWidth);
                    settings.Location = Point.Empty;
                    picture.Location = new Point(0,settings.Bottom+gap);
                    int margin = narrow ? S(32) : 0;
                    tips.SetBounds(startX,top,S(150),S(30));
                    deck.SetBounds(startX,top+margin,leftWidth+sb,Math.Max(1,h-margin));
                    deck.Fit(leftWidth,picture.Bottom);
                    help.Bounds = narrow ? new Rectangle(startX,top+margin,full,Math.Max(1,h-margin)) :
                        new Rectangle(deck.Right+gap,top,Math.Max(1,startX+full-deck.Right-gap),h);
                }
                else if (view == 3)
                {
                    int w = Math.Min(area,S(900));
                    storageView.SetBounds((width-w)/2,top,w,h);
                    storageView.AutoScrollPosition = Point.Empty;
                    int contentHeight = Math.Max(S(310),h);
                    space.SetBounds(0,0,Math.Max(S(476),w-(contentHeight > h ? sb : 0)),contentHeight);
                    space.Fit();
                }
                else if (view == 2)
                {
                    int w = Math.Min(area,S(1060));
                    page.AutoScrollPosition = Point.Empty;
                    page.SetBounds((width-w)/2, top, w,h);
                    int inner = w - sb - S(3);
                    int col = narrow ? inner : (inner-gap)/2;
                    int mid = Math.Max(0,(h-S(narrow ? 464 : 226))/2);
                    profile.SetBounds(0,mid,col,S(226));
                    machine.SetBounds(narrow ? 0 : col+gap,narrow ? profile.Bottom+gap : mid,col,S(226));
                    numbers.SetBounds(S(16),S(37),col-S(32),S(135));
                    specs.Bounds = numbers.Bounds;
                    preset.SetBounds(S(16),S(177),Math.Min(S(185),col/2),S(34));
                    if (library != null) library.SetBounds(preset.Right+S(7),preset.Top,col-preset.Right-S(22),preset.Height);
                    detail.SetBounds(S(16),S(177),S(170),S(34));
                    if (light != null && facts.CompactNvidia)
                        light.SetBounds(detail.Right+S(6),detail.Top,col-detail.Right-S(22),detail.Height);
                }
                else
                {
                    banner.AutoScrollPosition = Point.Empty;
                    banner.SetBounds(0,top,width,h);
                    int deckH = Math.Max(S(166),Math.Min(S(196),h*30/100));
                    bool deckOn = width >= S(960) && h >= deckH + S(250);
                    int spare = area - 2*S(16), one = spare*112/340, two = spare*128/340;
                    cards[0].SetBounds(pad,h-deckH-S(8),one,deckH);
                    cards[1].SetBounds(cards[0].Right+S(16),h-deckH-S(8),two,deckH);
                    cards[2].SetBounds(cards[1].Right+S(16),h-deckH-S(8),pad+area-cards[1].Right-S(16),deckH);
                    foreach (HomeCard c in cards) c.Visible = deckOn;
                    if (deckOn) h -= deckH+S(8);
                    int left = pad;
                    int usable = width-left-pad-sb;
                    int hero = Math.Max(S(96),Math.Min(S(128), Math.Min(width/7,h*43/100)));
                    int action = S(shortWindow ? 44 : 54);
                    int spacing = S(shortWindow ? 12 : 22);
                    int words = Math.Min(S(720),usable);
                    int begin = Math.Max(0,(h-hero-S(36)-spacing-action)/2);
                    heading.SetBounds(left,begin,words,hero);
                    mode.SetBounds(left,heading.Bottom,words,S(36));
                    int button = Math.Min(S(205),usable);
                    play.SetBounds(left,mode.Bottom+spacing,button,action);
                    int right = usable-button-gap;
                    if (right >= S(145)) edit.SetBounds(play.Right+gap,play.Top,Math.Min(right,S(173)),action);
                    else edit.SetBounds(left,play.Bottom+gap,button,action);
                }
            }
            finally { arranging = false; }
        }
    }
}
