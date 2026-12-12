// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace Larp
{
    // A card of Home: its title is followed by a neon rule that fades out to the right.
    sealed class HomeSection : Section
    {
        public HomeSection(string title, Action<Graphics, Rectangle, Color> mark) : base(title, mark) { }

        protected override void OnPaintBackground(PaintEventArgs e)
        {
            base.OnPaintBackground(e);
            if (SystemInformation.HighContrast) return;
            foreach (Control c in Controls)
            {
                Label title = c as Label;
                if (title == null) continue;
                int from = title.Right + Theme.S(12), to = Width - Theme.S(18), y = title.Top + title.Height / 2;
                if (to - from < Theme.S(24)) return;
                Graphics g = e.Graphics;
                SmoothingMode was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                Neon.Diamond(g, Theme.Accent, from + Theme.S(3), y, Theme.S(5));
                using (LinearGradientBrush b = new LinearGradientBrush(new Rectangle(from + Theme.S(9), y - 1, to - from - Theme.S(9), 2),
                    Color.FromArgb(150, Theme.Accent), Color.FromArgb(0, Theme.AccentPurple), 0f))
                    g.FillRectangle(b, from + Theme.S(9), y, to - from - Theme.S(9), 1);
                g.SmoothingMode = was;
                return;
            }
        }
    }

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
        readonly Section profile = new HomeSection(L.T("Perfil actual"), Theme.PictureMark);
        readonly Section machine = new HomeSection(L.T("Tu equipo"), Theme.ChipMark);
        readonly HeroText heading = new HeroText(true), mode = new HeroText(false);
        readonly Button start = Theme.Button(L.T("Inicio"), ButtonKind.Ghost);
        readonly Button image = Theme.Button(L.T("Imagen"), ButtonKind.Ghost);
        readonly Button edit = Theme.Button(L.T("Editar perfil"), false);

        readonly Button links = Theme.Button(L.T("Comunidad"), ButtonKind.Ghost);
        readonly Control settings, picture, help, status, logo, word, controls;
        readonly Button play, preset, advanced, captures, logs, check, update, report;
        bool editing, arranging;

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
            tabs = new Control[] { start, image, controls, advanced };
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
                tab.NavIcon = i;
                tab.Cursor = Cursors.Hand;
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
            page.Controls.AddRange(new Control[] { banner, profile, machine });
            banner.Controls.AddRange(new Control[] { heading, mode, play, edit });
            profile.Controls.AddRange(new Control[] { numbers, preset });
            if (library != null) { profile.Controls.Add(library); library.Visible = true; }
            machine.Controls.AddRange(new Control[] { specs, detail });
            if (light != null && facts.CompactNvidia) { machine.Controls.Add(light); light.Visible = true; }
            specs.Set(facts.Card, facts.Cpu, facts.Memory, facts.Ram, facts.Threads, facts.Capability);
            host.Controls.AddRange(new Control[] { page, deck, help, start, image, links, tips });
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
                if (e.KeyCode == Keys.Menu && !working) { shortcuts(true); return; }
                int index = (int)e.KeyCode - (int)Keys.D1;
                if (working || e.Modifiers != Keys.Alt || index < 0 || index >= tabs.Length || tabs[index] == null) return;
                e.SuppressKeyPress = true;
                shortcuts(false);
                ((Button)tabs[index]).PerformClick();
            };
            host.Activated += delegate {
                if (!working && host.Visible) RefreshValues(Settings.LarpExe() != null, System.IO.File.Exists(Settings.SelectedPath(store,"game_exe")));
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
            play.Font = runtime && selected ? Theme.Head : Theme.Strong;
            ((FlatButton)play).PlayMark = runtime && selected;
            ((FlatButton)play).Mark = runtime && selected ? null : (Action<Graphics, Rectangle, Color>)Theme.FolderMark;
            mode.Text = Value("resolution") + "   ·   " + Value("window") + "   ·   " + Value("console");
            bool custom = Array.Exists(options, row => row.Recommended != null && row.Recommended != row.Of(store));
            mode.Text += custom ? "   ·   " + L.T("Personalizado") : "";
            string size = Value("resolution");
            string fg = Settings.Value(store, options, "framegen");
            string limit = Settings.Value(store, options, "fps");
            numbers.Set(size, Value("upscaler") + "   ·   " + Value("upscaler_mode"),
                size.EndsWith("x1080") && size.StartsWith("1920") ? "1080p" : size.Replace("x", "×"),
                limit, fg == "off" ? L.T("No") : fg.Replace("x","×"),
                L.T("Texturas") + "  " + Value("textures") + "\nRT  " + Value("raytracing"));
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

        void SelectPage(bool show)
        {
            editing = show;
            page.AutoScrollPosition = Point.Empty;
            page.Visible = !show;
            deck.Visible = show;
            deck.MoveTo(0);
            ((FlatButton)start).SelectTab(!show, !working && host.Visible);
            ((FlatButton)image).SelectTab(show, !working && host.Visible);
            start.Invalidate();
            image.Invalidate();
            if (show) banner.Release();
            host.AcceptButton = show ? null : play;
            Arrange();
            if (host.Visible) (show ? image : play).Focus();
            Motion();
        }

        // The banner moves only while Home is seen in the active window and no game starts or runs.
        void Motion()
        {
            banner.Animate(host.Visible, host.WindowState == FormWindowState.Minimized, Form.ActiveForm == host, !editing, working);
        }

        public void SetBusy(bool busy)
        {
            if (busy && editing) SelectPage(false);
            working = busy;
            if (busy) { ((FlatButton)start).SelectTab(!editing,false); ((FlatButton)image).SelectTab(editing,false); }
            image.Enabled = start.Enabled = edit.Enabled = report.Enabled = detail.Enabled = links.Enabled = numbers.Enabled = !busy;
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
                int width = host.ClientSize.Width, height = host.ClientSize.Height;
                bool narrow = Stacked(width, Scaling.Dpi);
                int pad = S(20), gap = S(12);
                int nav = narrow ? S(69) : S(17);
                int x = width - pad;
                int count = controls == null ? 3 : 4;
                int span = narrow ? width - 2*pad : Math.Min(S(574), width-pad-S(384));
                int slot = Math.Max(1,span/count);
                foreach (Control b in new Control[] { advanced, controls, image, start })
                {
                    if (b == null) continue;
                    x -= slot;
                    b.SetBounds(x+S(2),nav,Math.Max(1,slot-S(4)),S(44));
                }
                if (word != null) word.Width = Math.Max(1, (narrow ? width : x) - word.Left - gap);
                int top = nav + S(61);
                int footer = height - S(narrow ? 120 : 88);
                int y = height - S(45);
                int unit = Math.Min(S(126), (width - 2 * pad - S(36)) / 4);
                int left = pad;
                foreach (Button b in new Button[] { captures, logs, report, links })
                {
                    b.SetBounds(left,y,Math.Max(1,unit-S(5)+(b==links ? S(36) : 0)),S(34));
                    b.Cursor = Cursors.Hand;
                    left += unit;
                }
                check.SetBounds(width - pad - S(205), narrow ? y - S(38) : y, S(205), S(34));
                update.Bounds = check.Bounds;
                status.SetBounds(pad, footer, width - 2 * pad, S(40));
                page.AutoScrollPosition = Point.Empty;
                int h = Math.Max(S(72), footer - top - S(6));
                int available = width - 2 * pad;
                int sb = SystemInformation.VerticalScrollBarWidth;
                int inner = Math.Max(S(420), available - (narrow || h < S(430) ? sb + 2 : 0));
                page.SetBounds(pad, top, available, h);
                tips.Visible = editing && narrow;
                if (editing)
                {
                    int leftWidth = Math.Max(S(350), Math.Min(S(554), available - sb - (narrow ? 0 : gap + S(238))));
                    FitCard(settings, leftWidth);
                    FitCard(picture, leftWidth);
                    settings.Location = Point.Empty;
                    picture.Location = new Point(0, settings.Bottom + gap);
                    int margin = narrow ? S(32) : 0;
                    tips.SetBounds(pad, top, S(150), S(30));
                    deck.SetBounds(pad, top + margin, leftWidth + sb, Math.Max(1,h - margin));
                    deck.Fit(leftWidth, picture.Bottom);
                    help.Visible = !narrow;
                    help.Bounds = narrow ? new Rectangle(pad, top + margin, available, h - margin) :
                        new Rectangle(deck.Right + gap, top, Math.Max(1, width - pad - deck.Right - gap), h);
                }
                else
                {
                    help.Visible = false;
                    int high = Math.Max(S(190), h - S(239));
                    banner.SetBounds(0, 0, inner, high);
                    int mid = high / 2;
                    // The words keep to the left: the water on the right moves (Panorama).
                    int words = Math.Min(inner - S(43), Math.Max(S(320), inner * 23 / 50 - S(34)));
                    heading.SetBounds(S(28), Math.Max(S(6), mid - S(104)), words, S(66));
                    mode.SetBounds(S(30), mid - S(42), words, S(26));
                    play.SetBounds(S(32), mid + S(7), Math.Min(S(292), inner - S(64)), S(63));
                    edit.SetBounds(play.Right + gap, play.Top + S(12), S(137), S(39));
                    edit.Visible = edit.Right < inner;
                    int col = narrow ? inner : (inner - gap) / 2;
                    profile.SetBounds(0, high + gap, col, S(226));
                    machine.SetBounds(narrow ? 0 : col + gap, narrow ? profile.Bottom + gap : high + gap, col, S(226));
                    numbers.SetBounds(S(16), S(37), col - S(32), S(135));
                    specs.Bounds = numbers.Bounds;
                    preset.SetBounds(S(16), S(177), Math.Min(S(185),col/2), S(34));
                    if (library != null) library.SetBounds(preset.Right + S(7), preset.Top, col - preset.Right - S(22), preset.Height);
                    detail.SetBounds(S(16), S(177), S(170), S(34));
                    if (light != null && facts.CompactNvidia)
                        light.SetBounds(detail.Right+S(6),detail.Top,col-detail.Right-S(22),detail.Height);
                }
            }
            finally { arranging = false; }
        }
    }
}
