// The launcher's look and its settings file, taken over from DILIH's launcher (DropItLikeItsHot,
// launcher\Launcher.cs: the theme, the custom-drawn controls, the options rows and launcher.ini) with
// only the names of DILIH and its switches taken out. Launcher.cs is what is larp's.
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;

namespace Larp
{
    // launcher.ini (package root; LARP_LAUNCHER_DIR puts it elsewhere, for tests): key=value lines; in a value a line break is written as \n, a backslash as two.
    class Store
    {
        public static string Dir { get { return Environment.GetEnvironmentVariable("LARP_LAUNCHER_DIR") ?? Settings.Root(Application.ExecutablePath); } }
        public static string LogDir { get { return Path.Combine(Dir, "logs"); } }
        readonly Dictionary<string, string> values = new Dictionary<string, string>();
        // The keys this launcher set since it last read or wrote the file, and the file's time then. When another
        // program wrote the file meanwhile (another copy of the launcher),
        // Save reads it again and puts only these keys over it, so what the other program wrote stays (before,
        // the launcher's copy, read at its start, replaced it when the window closed).
        readonly Dictionary<string, bool> changed = new Dictionary<string, bool>();
        DateTime written = DateTime.MinValue;
        static string File_ { get { return Path.Combine(Dir, "launcher.ini"); } }

        public static Store Load()
        {
            Store s = new Store();
            s.written = WriteTime();
            Read(s.values);
            return s;
        }

        // The file's last write (MinValue: no file).
        static DateTime WriteTime()
        {
            try { return File.Exists(File_) ? File.GetLastWriteTimeUtc(File_) : DateTime.MinValue; }
            catch (Exception) { return DateTime.MinValue; }
        }

        // The file's keys into `into`; false when it could not be read.
        static bool Read(Dictionary<string, string> into)
        {
            try
            {
                foreach (string line in File.ReadAllLines(File_, Encoding.UTF8))
                {
                    int eq = line.IndexOf('=');
                    if (eq > 0) into[line.Substring(0, eq)] = Unescape(line.Substring(eq + 1));
                }
                return true;
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return false;
        }

        // \\ is a backslash, \n a line break (a path may hold "\n" itself).
        static string Unescape(string v)
        {
            StringBuilder b = new StringBuilder(v.Length);
            for (int i = 0; i < v.Length; i++)
            {
                if (v[i] == '\\' && i + 1 < v.Length) { i++; b.Append(v[i] == 'n' ? '\n' : v[i]); }
                else b.Append(v[i]);
            }
            return b.ToString();
        }

        public string Get(string key, string otherwise)
        {
            string v;
            return values.TryGetValue(key, out v) ? v : otherwise;
        }

        public bool Has(string key) { return values.ContainsKey(key); }

        public void Set(string key, string value)
        {
            value = value ?? "";
            string was;
            if (values.TryGetValue(key, out was) && was == value) return;
            values[key] = value;
            changed[key] = true;
        }

        public void Save()
        {
            try
            {
                Directory.CreateDirectory(Dir);
                Dictionary<string, string> disk = new Dictionary<string, string>();
                DateTime now = WriteTime();
                if (now != written && now != DateTime.MinValue && Read(disk))
                {
                    foreach (string key in changed.Keys) disk[key] = values[key];
                    values.Clear();
                    foreach (KeyValuePair<string, string> p in disk) values[p.Key] = p.Value;
                }
                List<string> lines = new List<string>();
                foreach (KeyValuePair<string, string> p in values) lines.Add(p.Key + "=" + p.Value.Replace("\r", "").Replace("\\", "\\\\").Replace("\n", "\\n"));
                lines.Sort(StringComparer.Ordinal);
                File.WriteAllLines(File_, lines.ToArray(), new UTF8Encoding(false));
                written = WriteTime();
                changed.Clear();
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }

    // Where a row is shown: the main window's two cards, or the Advanced window.
    enum Group { Main, Picture, Advanced }

    // A row's control: a drop-down list, the values side by side, or a slider over them.
    enum Kind { List, Segments, Slider }

    // One row: a setting and the values it offers. Ini or Env says where larp reads it; a row with
    // neither is used by the launcher itself (console, window, display, priority, precompile).
    class Opt
    {
        public Group Group;
        public string Key, Label, Otherwise, Hint;
        public string[] Values, Names;
        public string Ini;      // its key in the game's settings.ini, which the F10 menu also changes (null: not there)
        public string[] Inis;   // or several keys of settings.ini that the row sets together (null: not such a row)
        public string[][] Presets;   // with Inis: the keys' texts for each of Values (a null entry: the keys are left alone)
        public string Env;      // the variable larp reads it from (null: none)
        public string[] Sets;   // the variable's text for each of Values (null: the value itself; a null entry: not set)
        public Kind Kind;
        public string[] Notes;  // a line about each value, shown in the open list (null, or a null entry: none)
        public string[] Tags;   // a word beside each value ("RTX 50"); a list also tags the default (null: none)
        public string Recommended;   // the value recommended for this PC (Recommended.For), tagged in the list (null: none)
        public Func<Store, string[]> NamesFor;   // names that depend on another row's value (null: Names stay)
        public Opt(Group group, string key, string label, string otherwise, string[] values, string[] names, string hint)
        {
            Group = group; Key = key; Label = label; Otherwise = otherwise; Values = values; Names = names; Hint = hint;
            Kind = values.Length == 2 ? Kind.Segments : Kind.List;
        }

        // The row's value: the stored one if the list has it, else the default. What the list shows and what
        // a run gets both come from here.
        public string Of(Store s)
        {
            return Array.IndexOf(Values, s.Get(Key, Otherwise)) < 0 ? Otherwise : s.Get(Key, Otherwise);
        }
    }

    static class Scaling
    {
        static readonly float screen = ScreenDpi();
        public static readonly float Dpi = TestDpi() > 0 ? TestDpi() : screen;

        static float ScreenDpi()
        {
            try { using (Graphics g = Graphics.FromHwnd(IntPtr.Zero)) return g.DpiX > 0 ? g.DpiX : 96f; }
            catch (Exception) { return 96f; }
        }

        static float TestDpi()
        {
            float v;
            string t = Environment.GetEnvironmentVariable("LARP_LAUNCHER_TEST_DPI");
            return t != null && float.TryParse(t, NumberStyles.Float, CultureInfo.InvariantCulture, out v) && v >= 72f && v <= 480f ? v : 0f;
        }

        // A font of `points` as it looks at Dpi (the screen's own unless testing).
        public static Font Font(string name, float points)
        {
            return new Font(name, points * Dpi / screen);
        }

        public static void Fit(Form f)
        {
            float k = Dpi / 96f;
            Point at = f.Location;
            Size before = f.ClientSize;
            if (Math.Abs(k - 1f) < 0.01f) k = 1f;
            else { f.Scale(new SizeF(k, k)); f.Location = at; }
            // Windows keeps a window within the screen: what does not fit is reached by scrolling.
            Size full = new Size((int)Math.Round(before.Width * k), (int)Math.Round(before.Height * k));
            Rectangle work = Screen.FromPoint(at).WorkingArea;
            int chromeW = f.Width - f.ClientSize.Width, chromeH = f.Height - f.ClientSize.Height;
            if (full.Width + chromeW > work.Width || full.Height + chromeH > work.Height)
            {
                f.Size = new Size(Math.Min(full.Width + chromeW, work.Width), Math.Min(full.Height + chromeH, work.Height));
                f.AutoScroll = true;
                f.AutoScrollMinSize = full;
            }
            // Form.Scale scales the window with its frame, which leaves the client area a few pixels short of
            // its contents (the main window's bottom row was cut at 125%): it gets its full size here.
            else f.ClientSize = full;
            // Grown from where it was placed before scaling: kept on the screen.
            if (f.Bottom > work.Bottom) f.Top = Math.Max(work.Top, work.Bottom - f.Height);
            if (f.Right > work.Right) f.Left = Math.Max(work.Left, work.Right - f.Width);
        }
    }

    class ScaledForm : Form
    {
        bool fitted;

        public ScaledForm()
        {
            DoubleBuffered = true;
            SetStyle(ControlStyles.OptimizedDoubleBuffer | ControlStyles.AllPaintingInWmPaint | ControlStyles.ResizeRedraw, true);
            Icon mark = Theme.AppIcon();
            if (mark != null) Icon = mark;
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            Theme.DarkFrame(Handle);
        }

        protected override void OnLoad(EventArgs e)
        {
            if (!fitted) { fitted = true; Scaling.Fit(this); }
            base.OnLoad(e);
        }

        protected override void OnPaintBackground(PaintEventArgs e)
        {
            if (ClientRectangle.Width < 2 || ClientRectangle.Height < 2) { base.OnPaintBackground(e); return; }
            Theme.PaintFormBackdrop(e.Graphics, this, Point.Empty);
        }
    }

    enum ButtonKind { Primary, Secondary, Ghost }

    // Vespera Vice Noir palette: pure obsidian black with Vice magenta-pink and electric purple accents.
    static class Theme
    {
        public static readonly Color Back = Color.FromArgb(9, 8, 12);            // deep obsidian black
        public static readonly Color BackGlow = Color.FromArgb(17, 11, 24);      // subtle midnight-violet sheen
        public static readonly Color Surface = Color.FromArgb(18, 15, 25);       // dark carbon-violet cards
        public static readonly Color Panel = Color.FromArgb(26, 21, 37);         // fields and lists
        public static readonly Color Raised = Color.FromArgb(36, 28, 52);        // secondary buttons
        public static readonly Color Border = Color.FromArgb(52, 38, 76);        // muted purple hairline
        public static readonly Color BorderHot = Color.FromArgb(255, 59, 154);   // neon pink hover edge
        public static readonly Color Text = Color.FromArgb(245, 241, 250);
        public static readonly Color Dim = Color.FromArgb(174, 156, 196);
        public static readonly Color Faint = Color.FromArgb(118, 102, 142);
        public static readonly Color Accent = Color.FromArgb(255, 46, 147);      // Vice neon pink
        public static readonly Color AccentPurple = Color.FromArgb(157, 78, 221);// Vice electric purple
        public static readonly Color AccentSoft = Color.FromArgb(240, 146, 206); // soft pink headings
        public static readonly Color OnAccent = Color.FromArgb(255, 255, 255);   // crisp white on neon gradient
        public static readonly Color Good = Color.FromArgb(84, 222, 160);        // done, recommended
        public static readonly Color Caution = Color.FromArgb(255, 183, 77);     // a problem, experimental

        // A list tag's colour by what it says: recommended green, experimental amber, the default grey, others pink.
        public static Color TagColour(string tag)
        {
            if (tag.IndexOf(L.T("recomendado"), StringComparison.OrdinalIgnoreCase) >= 0) return Good;
            if (tag.IndexOf(L.T("experimental"), StringComparison.OrdinalIgnoreCase) >= 0) return Caution;
            if (tag == L.T("predeterminado")) return Dim;
            return AccentSoft;
        }

        // The launcher's own type: Bahnschrift (Windows 10 and 11), condensed and sporty, for names, titles and buttons;
        // Segoe UI for the longer texts, which read better in it. Where Bahnschrift is missing, Segoe UI.
        static readonly string Semibold = Face("Segoe UI Semibold", "Segoe UI");
        public static readonly string BrandFace = Face("Bahnschrift", "Segoe UI");
        public static readonly string BrandBold = Face("Bahnschrift SemiBold", "Segoe UI Semibold", "Segoe UI");
        public static readonly string BrandLight = Face("Bahnschrift SemiLight", "Segoe UI Semilight", "Segoe UI");
        public static readonly Font Body = Scaling.Font(BrandFace, BrandFace == "Bahnschrift" ? 10f : 9.5f);
        public static readonly Font Small = Scaling.Font("Segoe UI", 8.5f);
        public static readonly Font Help = Scaling.Font("Segoe UI", 9f);
        public static readonly Font Strong = Scaling.Font(BrandBold, BrandBold == "Bahnschrift SemiBold" ? 11.5f : 10.5f);
        public static readonly Font Caption = Scaling.Font(BrandBold, BrandBold == "Bahnschrift SemiBold" ? 8.5f : 8f);
        public static readonly Font Head = Scaling.Font(BrandBold, 17f);
        public static readonly Font Display = Scaling.Font(BrandBold, 22f);
        public static readonly Font Tag = Scaling.Font(BrandBold, 8.5f);
        public static readonly Font Lead = Scaling.Font(BrandLight, 9.5f);
        public static readonly Font Mono = Scaling.Font(Face("Cascadia Mono", "Consolas"), 9f);

        [DllImport("dwmapi.dll")] static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);
        [DllImport("uxtheme.dll", CharSet = CharSet.Unicode)] static extern int SetWindowTheme(IntPtr window, string app, string ids);

        // The first of the font families that is installed.
        static string Face(params string[] names)
        {
            foreach (string name in names)
            {
                try
                {
                    using (Font f = new Font(name, 9f))
                        if (string.Equals(f.Name, name, StringComparison.OrdinalIgnoreCase)) return name;
                }
                catch (Exception) { }
            }
            return "Segoe UI";
        }

        // Pixels of a 96-DPI layout at the display's scaling (for what is drawn, not placed).
        public static int S(int pixels) { return (int)Math.Round(pixels * Scaling.Dpi / 96f); }

        public static Color Mix(Color a, Color b, double share)
        {
            return Color.FromArgb(
                (int)Math.Round(a.R + (b.R - a.R) * share),
                (int)Math.Round(a.G + (b.G - a.G) * share),
                (int)Math.Round(a.B + (b.B - a.B) * share));
        }

        static Image backdrop;
        static bool backdropLoaded;

        // Custom backdrop.jpg/png next to the launcher wins; otherwise the embedded Vice Noir art.
        public static Image Backdrop()
        {
            if (backdropLoaded) return backdrop;
            backdropLoaded = true;
            try
            {
                foreach (string name in new string[] { "backdrop.jpg", "backdrop.png" })
                {
                    string p = Path.Combine(Store.Dir, name);
                    if (File.Exists(p))
                    {
                        byte[] bytes = File.ReadAllBytes(p);
                        backdrop = Image.FromStream(new MemoryStream(bytes));
                        return backdrop;
                    }
                }
                MemoryStream ms = Resource("vespera.backdrop.jpg");
                if (ms != null) backdrop = Image.FromStream(ms);
            }
            catch (Exception) { backdrop = null; }
            return backdrop;
        }

        // Paints the form's full Vice Noir backdrop (art + readability veil + top neon ribbon),
        // shifted by `offset` so rounded child controls and translucent cards blend seamlessly.
        public static void PaintFormBackdrop(Graphics g, Form form, Point offset)
        {
            Rectangle r = form != null ? form.ClientRectangle : new Rectangle(0, 0, 900, 620);
            if (r.Width < 2 || r.Height < 2) return;
            GraphicsState saved = g.Save();
            if (!offset.IsEmpty) g.TranslateTransform(-offset.X, -offset.Y);
            Image art = Backdrop();
            if (art != null)
            {
                g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                double scale = Math.Max((double)r.Width / art.Width, (double)r.Height / art.Height);
                int dw = (int)Math.Ceiling(art.Width * scale);
                int dh = (int)Math.Ceiling(art.Height * scale);
                // Anchor slightly toward the top-right so the neon skyline and palms frame the header.
                int dx = (r.Width - dw) / 2;
                int dy = Math.Min(0, (r.Height - dh) / 3);
                g.DrawImage(art, new Rectangle(dx, dy, dw, dh));
                // Light graduated veil so the neon skyline and palms shine clearly through the glass cards.
                using (LinearGradientBrush veil = new LinearGradientBrush(r,
                    Color.FromArgb(30, 10, 6, 18), Color.FromArgb(148, 8, 6, 12), 90f))
                    g.FillRectangle(veil, r);
                // Soft left vignette for crisp text readability.
                using (LinearGradientBrush side = new LinearGradientBrush(r,
                    Color.FromArgb(62, 9, 7, 14), Color.FromArgb(0, 9, 7, 14), 0f))
                    g.FillRectangle(side, r);
            }
            else
            {
                using (LinearGradientBrush bg = new LinearGradientBrush(r, Back, BackGlow, 35f))
                    g.FillRectangle(bg, r);
            }
            int ribbonH = Math.Max(3, S(3));
            Rectangle ribbon = new Rectangle(0, 0, r.Width, ribbonH);
            using (LinearGradientBrush rb = new LinearGradientBrush(ribbon, Accent, AccentPurple, 0f))
                g.FillRectangle(rb, ribbon);
            g.Restore(saved);
        }

        // Location of `c` in `form`'s client coordinates.
        public static Point OffsetInForm(Control c, Form form)
        {
            int x = 0, y = 0;
            Control cur = c;
            while (cur != null && cur != form)
            {
                x += cur.Left;
                y += cur.Top;
                cur = cur.Parent;
            }
            return new Point(x, y);
        }

        // Translucent dark-glass fill colour used by Section cards.
        public static Color GlassFill { get { return Color.FromArgb(152, Surface.R, Surface.G, Surface.B); } }

        // Paints whatever lies directly behind a custom-drawn child control (the form's art, plus the
        // translucent glass layer if the control lives inside a Section card) for seamless corners.
        public static void PaintBehind(Graphics g, Control c)
        {
            Form f = c.FindForm();
            if (f == null) { g.Clear(Behind(c.Parent)); return; }
            bool inSection = false;
            for (Control p = c.Parent; p != null && p != f; p = p.Parent)
                if (p is Section) { inSection = true; break; }
            PaintFormBackdrop(g, f, OffsetInForm(c, f));
            if (inSection)
                using (SolidBrush b = new SolidBrush(GlassFill))
                    g.FillRectangle(b, new Rectangle(0, 0, c.Width, c.Height));
            // The row under the mouse: its band, behind the row's label and control.
            for (Control p = c; p != null && p != f; p = p.Parent)
            {
                OptionsPanel rows = p as OptionsPanel;
                if (rows == null || rows.Band.IsEmpty) continue;
                Point at = rows.PointToClient(c.PointToScreen(Point.Empty));
                Rectangle band = rows.Band;
                band.Offset(-at.X, -at.Y);
                SmoothingMode was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                using (GraphicsPath round = Round(band, S(6)))
                using (LinearGradientBrush fill = new LinearGradientBrush(band, Color.FromArgb(46, Accent), Color.FromArgb(8, AccentPurple), 0f))
                    g.FillPath(fill, round);
                g.SmoothingMode = was;
                using (SolidBrush bar = new SolidBrush(Accent))
                    g.FillRectangle(bar, new Rectangle(band.X, band.Y + S(6), Math.Max(2, S(3)), band.Height - S(12)));
                break;
            }
        }

        // The colour behind a control: its nearest parent's that is not see-through.
        public static Color Behind(Control c)
        {
            while (c != null)
            {
                if (c.BackColor.A == 255) return c.BackColor;
                c = c.Parent;
            }
            return Back;
        }

        public static GraphicsPath Round(Rectangle r, int radius)
        {
            GraphicsPath p = new GraphicsPath();
            int d = Math.Max(2, Math.Min(2 * radius, Math.Min(r.Width, r.Height)));
            p.AddArc(r.X, r.Y, d, d, 180, 90);
            p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
            p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
            p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
            p.CloseFigure();
            return p;
        }

        // A rounded box; Color.Empty leaves the fill or the edge out.
        public static void FillRound(Graphics g, Rectangle r, int radius, Color fill, Color edge)
        {
            if (r.Width < 2 || r.Height < 2) return;
            SmoothingMode was = g.SmoothingMode;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (GraphicsPath p = Round(r, radius))
            {
                if (!fill.IsEmpty) using (SolidBrush b = new SolidBrush(fill)) g.FillPath(b, p);
                if (!edge.IsEmpty) using (Pen pen = new Pen(edge)) g.DrawPath(pen, p);
            }
            g.SmoothingMode = was;
        }

        // A resource built into the program by scripts\build-launcher.ps1, copied out (null if it is missing).
        static MemoryStream Resource(string name)
        {
            using (Stream s = Assembly.GetExecutingAssembly().GetManifestResourceStream(name))
            {
                if (s == null) return null;
                MemoryStream ms = new MemoryStream();
                s.CopyTo(ms);
                ms.Position = 0;
                return ms;
            }
        }

        static Image logo;
        static bool logoLoaded;

        // The Vespera mark (assets\vespera-logo.png), drawn into `r`; nothing when it is missing.
        public static void Logo(Graphics g, Rectangle r)
        {
            if (!logoLoaded)
            {
                logoLoaded = true;
                try { MemoryStream ms = Resource("vespera.logo.png"); if (ms != null) logo = Image.FromStream(ms); }
                catch (Exception) { logo = null; }
            }
            if (logo == null) return;
            InterpolationMode was = g.InterpolationMode;
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.DrawImage(logo, r);
            g.InterpolationMode = was;
        }

        static Icon appIcon;

        // The windows' icon, every size of assets\vespera.ico (null if it cannot be read).
        public static Icon AppIcon()
        {
            if (appIcon != null) return appIcon;
            try { MemoryStream ms = Resource("vespera.icon.ico"); if (ms != null) appIcon = new Icon(ms); }
            catch (Exception) { appIcon = null; }
            return appIcon;
        }

        // A dark title bar in the window's own colour, where Windows has one (10 from 1809, 11).
        public static void DarkFrame(IntPtr window)
        {
            try
            {
                int on = 1;
                if (DwmSetWindowAttribute(window, 20, ref on, 4) != 0) DwmSetWindowAttribute(window, 19, ref on, 4);
                int colour = Back.R | Back.G << 8 | Back.B << 16;
                DwmSetWindowAttribute(window, 35, ref colour, 4);   // the caption (Windows 11)
            }
            catch (Exception) { }
        }

        // Dark scroll bars for a control of this program, where Windows has them.
        public static void DarkScroll(Control c) { DarkScroll(c.Handle); }

        public static void DarkScroll(IntPtr window)
        {
            try { SetWindowTheme(window, "DarkMode_Explorer", null); }
            catch (Exception) { }
        }

        public static Button Button(string text, bool accent)
        {
            return Button(text, accent ? ButtonKind.Primary : ButtonKind.Secondary);
        }

        public static Button Button(string text, ButtonKind kind)
        {
            FlatButton b = new FlatButton(kind);
            b.Text = text;
            b.Font = kind == ButtonKind.Primary ? Strong : Body;
            b.Height = kind == ButtonKind.Primary ? 34 : 32;
            return b;
        }

        // A link to a community channel, in the channel's own colour with a plain mark drawn in code before
        // its name (no logo files: the marks are generic shapes).
        public static Button Brand(string text, Color colour, Action<Graphics, Rectangle, Color> mark)
        {
            FlatButton b = new FlatButton(ButtonKind.Primary);
            b.Brand = colour;
            b.Mark = mark;
            b.Text = text;
            b.Font = Strong;
            b.Height = 34;
            return b;
        }

        // Capitals with a hair space between them, the tracking a caption has.
        public static string Spaced(string caps)
        {
            StringBuilder b = new StringBuilder();
            foreach (char c in caps) { if (b.Length > 0 && c != ' ') b.Append('\u200A'); b.Append(c); }
            return b.ToString();
        }

        // The marks of the window's own buttons, drawn in code in `r` with the button's ink.
        static Pen Line(Rectangle r, Color ink) { Pen p = new Pen(ink, Math.Max(1.4f, r.Width / 9f)); p.StartCap = p.EndCap = LineCap.Round; p.LineJoin = LineJoin.Round; return p; }

        static PointF[] Pts(Rectangle r, params float[] xy)
        {
            PointF[] pts = new PointF[xy.Length / 2];
            for (int i = 0; i < pts.Length; i++) pts[i] = new PointF(r.X + xy[2 * i] * r.Width, r.Y + xy[2 * i + 1] * r.Height);
            return pts;
        }

        // A folder (the logs).
        public static void FolderMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
                g.DrawPolygon(p, Pts(r, 0.06f, 0.20f, 0.40f, 0.20f, 0.50f, 0.32f, 0.94f, 0.32f, 0.94f, 0.84f, 0.06f, 0.84f));
        }

        // A picture with a mountain and a sun (the captures).
        public static void PictureMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
            {
                g.DrawRectangle(p, r.X + r.Width * 0.06f, r.Y + r.Height * 0.16f, r.Width * 0.88f, r.Height * 0.70f);
                g.DrawLines(p, Pts(r, 0.14f, 0.78f, 0.40f, 0.48f, 0.60f, 0.68f, 0.72f, 0.56f, 0.88f, 0.76f));
            }
            using (SolidBrush b = new SolidBrush(ink))
                g.FillEllipse(b, r.X + r.Width * 0.62f, r.Y + r.Height * 0.28f, r.Width * 0.16f, r.Height * 0.16f);
        }

        // A circling arrow (look for an update).
        public static void RefreshMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
            {
                RectangleF ring = new RectangleF(r.X + r.Width * 0.14f, r.Y + r.Height * 0.14f, r.Width * 0.72f, r.Height * 0.72f);
                g.DrawArc(p, ring, -60f, 300f);
                g.DrawLines(p, Pts(r, 0.62f, 0.06f, 0.70f, 0.22f, 0.54f, 0.30f));
            }
        }

        // An arrow down to a tray (install an update).
        public static void DownloadMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
            {
                g.DrawLine(p, Pts(r, 0.5f, 0.08f)[0], Pts(r, 0.5f, 0.62f)[0]);
                g.DrawLines(p, Pts(r, 0.26f, 0.40f, 0.5f, 0.64f, 0.74f, 0.40f));
                g.DrawLines(p, Pts(r, 0.10f, 0.66f, 0.10f, 0.90f, 0.90f, 0.90f, 0.90f, 0.66f));
            }
        }

        // A cog (the advanced settings).
        public static void GearMark(Graphics g, Rectangle r, Color ink)
        {
            float cx = r.X + r.Width / 2f, cy = r.Y + r.Height / 2f, outer = r.Width * 0.46f, inner = r.Width * 0.33f;
            PointF[] teeth = new PointF[32];
            for (int i = 0; i < 32; i++)
            {
                double a = Math.PI * 2 * i / 32 - Math.PI / 16;
                float rad = (i / 2) % 2 == 0 ? outer : inner;
                teeth[i] = new PointF(cx + (float)Math.Cos(a) * rad, cy + (float)Math.Sin(a) * rad);
            }
            using (Pen p = Line(r, ink))
            {
                p.Width = Math.Max(1.2f, r.Width / 11f);
                g.DrawPolygon(p, teeth);
                g.DrawEllipse(p, cx - r.Width * 0.13f, cy - r.Height * 0.13f, r.Width * 0.26f, r.Height * 0.26f);
            }
        }

        // A memory chip (the 6 GB profile).
        public static void ChipMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
            {
                g.DrawRectangle(p, r.X + r.Width * 0.22f, r.Y + r.Height * 0.22f, r.Width * 0.56f, r.Height * 0.56f);
                foreach (float t in new float[] { 0.38f, 0.62f })
                {
                    g.DrawLine(p, Pts(r, t, 0.04f)[0], Pts(r, t, 0.20f)[0]);
                    g.DrawLine(p, Pts(r, t, 0.80f)[0], Pts(r, t, 0.96f)[0]);
                    g.DrawLine(p, Pts(r, 0.04f, t)[0], Pts(r, 0.20f, t)[0]);
                    g.DrawLine(p, Pts(r, 0.80f, t)[0], Pts(r, 0.96f, t)[0]);
                }
            }
        }

        // A box with an arrow out of it (prepare a report to share).
        public static void ShareMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
            {
                g.DrawLines(p, Pts(r, 0.34f, 0.36f, 0.12f, 0.36f, 0.12f, 0.92f, 0.88f, 0.92f, 0.88f, 0.36f, 0.66f, 0.36f));
                g.DrawLine(p, Pts(r, 0.5f, 0.06f)[0], Pts(r, 0.5f, 0.64f)[0]);
                g.DrawLines(p, Pts(r, 0.30f, 0.26f, 0.5f, 0.06f, 0.70f, 0.26f));
            }
        }

        // The notice's mark: an i for news, a tick for done, an exclamation for a problem, in a ring of `c`.
        public static void ToneMark(Graphics g, Rectangle r, Tone tone, Color c)
        {
            using (SolidBrush fill = new SolidBrush(Color.FromArgb(46, c)))
                g.FillEllipse(fill, r);
            using (Pen p = Line(r, c))
            {
                p.Width = Math.Max(1.2f, r.Width / 10f);
                g.DrawEllipse(p, r.X + 0.5f, r.Y + 0.5f, r.Width - 1f, r.Height - 1f);
                if (tone == Tone.Good) g.DrawLines(p, Pts(r, 0.30f, 0.52f, 0.45f, 0.67f, 0.72f, 0.36f));
                else if (tone == Tone.Warn) g.DrawLine(p, Pts(r, 0.5f, 0.26f)[0], Pts(r, 0.5f, 0.56f)[0]);
                else g.DrawLine(p, Pts(r, 0.5f, 0.46f)[0], Pts(r, 0.5f, 0.74f)[0]);
            }
            float dot = Math.Max(2f, r.Width / 8f);
            using (SolidBrush b = new SolidBrush(c))
            {
                if (tone == Tone.Warn) g.FillEllipse(b, r.X + r.Width / 2f - dot / 2, r.Y + r.Height * 0.70f - dot / 2, dot, dot);
                else if (tone == Tone.Info) g.FillEllipse(b, r.X + r.Width / 2f - dot / 2, r.Y + r.Height * 0.30f - dot / 2, dot, dot);
            }
        }

        // A gamepad (the game's settings).
        public static void GamepadMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
            {
                using (GraphicsPath body = new GraphicsPath())
                {
                    body.AddLines(Pts(r, 0.30f, 0.26f, 0.70f, 0.26f, 0.86f, 0.32f, 0.98f, 0.72f, 0.88f, 0.84f, 0.72f, 0.76f, 0.62f, 0.64f,
                        0.38f, 0.64f, 0.28f, 0.76f, 0.12f, 0.84f, 0.02f, 0.72f, 0.14f, 0.32f));
                    body.CloseFigure();
                    g.DrawPath(p, body);
                }
                g.DrawLine(p, Pts(r, 0.22f, 0.45f)[0], Pts(r, 0.38f, 0.45f)[0]);
                g.DrawLine(p, Pts(r, 0.30f, 0.37f)[0], Pts(r, 0.30f, 0.53f)[0]);
            }
            float d = Math.Max(2f, r.Width / 8f);
            using (SolidBrush b = new SolidBrush(ink))
            {
                g.FillEllipse(b, r.X + r.Width * 0.66f - d / 2, r.Y + r.Height * 0.40f - d / 2, d, d);
                g.FillEllipse(b, r.X + r.Width * 0.76f - d / 2, r.Y + r.Height * 0.50f - d / 2, d, d);
            }
        }

        // An i in a ring (help).
        public static void InfoMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
            {
                g.DrawEllipse(p, r.X + r.Width * 0.06f, r.Y + r.Height * 0.06f, r.Width * 0.88f, r.Height * 0.88f);
                g.DrawLine(p, Pts(r, 0.5f, 0.46f)[0], Pts(r, 0.5f, 0.72f)[0]);
            }
            float d = Math.Max(2f, r.Width / 7f);
            using (SolidBrush b = new SolidBrush(ink))
                g.FillEllipse(b, r.X + r.Width / 2f - d / 2, r.Y + r.Height * 0.30f - d / 2, d, d);
        }

        // Lines of a list (the variables).
        public static void ListMark(Graphics g, Rectangle r, Color ink)
        {
            using (Pen p = Line(r, ink))
                foreach (float y in new float[] { 0.24f, 0.5f, 0.76f })
                {
                    g.DrawLine(p, Pts(r, 0.10f, y)[0], Pts(r, 0.16f, y)[0]);
                    g.DrawLine(p, Pts(r, 0.32f, y)[0], Pts(r, 0.92f, y)[0]);
                }
        }

        // A secondary button with a mark before its text.
        public static Button Button(string text, Action<Graphics, Rectangle, Color> mark)
        {
            FlatButton b = (FlatButton)Button(text, ButtonKind.Secondary);
            b.Mark = mark;
            return b;
        }

        // A paper plane (Telegram's channels), in `r`.
        public static void PlaneMark(Graphics g, Rectangle r, Color ink)
        {
            Func<float, float, PointF> at = delegate(float x, float y) { return new PointF(r.X + x * r.Width, r.Y + y * r.Height); };
            using (SolidBrush b = new SolidBrush(ink))
                g.FillPolygon(b, new PointF[] { at(0f, 0.46f), at(1f, 0.04f), at(0.80f, 0.96f), at(0.50f, 0.72f), at(0.36f, 0.92f), at(0.34f, 0.64f) });
            using (Pen fold = new Pen(Color.FromArgb(150, 0, 0, 0), Math.Max(1f, r.Width / 12f)))
                g.DrawLine(fold, at(0.34f, 0.64f), at(0.86f, 0.18f));
        }

        // A chat bubble with three dots (Fluxer's chat), in `r`.
        public static void BubbleMark(Graphics g, Rectangle r, Color ink, Color fill)
        {
            Rectangle body = new Rectangle(r.X, r.Y + r.Height / 12, r.Width, r.Height * 3 / 4);
            using (GraphicsPath p = Round(body, Math.Max(2, r.Width / 4)))
            using (SolidBrush b = new SolidBrush(ink))
            {
                g.FillPath(b, p);
                g.FillPolygon(b, new PointF[] { new PointF(r.X + r.Width * 0.22f, body.Bottom - 1), new PointF(r.X + r.Width * 0.18f, r.Bottom), new PointF(r.X + r.Width * 0.48f, body.Bottom - 1) });
            }
            float d = Math.Max(2f, r.Width / 7f), cy = body.Y + body.Height / 2f;
            using (SolidBrush dot = new SolidBrush(fill))
                for (int n = 0; n < 3; n++) g.FillEllipse(dot, r.X + r.Width * (0.27f + 0.23f * n) - d / 2, cy - d / 2, d, d);
        }

        public static Label Label(string text, Font font, Color color)
        {
            Label l = new Label();
            l.Text = text; l.Font = font; l.ForeColor = color; l.BackColor = Color.Transparent; l.AutoSize = true;
            l.UseMnemonic = false;
            return l;
        }

        // The head of a window: the mark, a title and (if any) a line under it. `y` is the mark's top.
        public static void Header(Control host, int x, int y, string title, string under)
        {
            Header(host, x, y, title, under, null, 560);
        }

        // As above, with "by" and the author beside the title (null: none), the words `width` wide at most.
        public static void Header(Control host, int x, int y, string title, string under, string author, int width)
        {
            LogoBox logo = new LogoBox();
            logo.SetBounds(x, y, 40, 40);
            Wordmark words = new Wordmark(title, author, under);
            words.SetBounds(x + 50, y - 10, width, 62);
            host.Controls.Add(logo);
            host.Controls.Add(words);
        }
    }

    // A flat button with rounded corners: the primary one filled with the accent, a secondary one grey,
    // a ghost one text only until the mouse is over it.
    class FlatButton : Button
    {
        readonly ButtonKind kind;
        bool hover, down;
        float heat;   // 0 at rest to 1 under the mouse, eased in and out
        float pulse;  // Play's slow glow, 0 to 1
        readonly System.Windows.Forms.Timer ease = new System.Windows.Forms.Timer();
        public bool PlayMark;   // a play triangle before the text
        public Color Brand = Color.Empty;   // a primary button in this colour instead of the accent (a channel's link)
        public Action<Graphics, Rectangle, Color> Mark;   // drawn before the text, in the text's colour
        string sub;
        // A smaller line under the text (Play: what it starts with), or null.
        public string Sub { get { return sub; } set { if (sub != value) { sub = value; Invalidate(); } } }

        public FlatButton(ButtonKind kind)
        {
            this.kind = kind;
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            FlatStyle = FlatStyle.Flat;
            FlatAppearance.BorderSize = 0;
            ease.Interval = 16;
            ease.Tick += delegate { Step(); };
        }

        // The hover's light eases in and out (about 0.15 s); Play also glows slowly while it can be pressed.
        void Step()
        {
            float target = hover && Enabled ? 1f : 0f;
            heat += Math.Sign(target - heat) * 0.12f;
            if (Math.Abs(target - heat) < 0.12f) heat = target;
            bool glowing = PlayMark && Enabled && Visible;
            if (glowing) pulse = (float)((Math.Sin(Environment.TickCount / 700.0) + 1) / 2);
            if (heat == target && !glowing) ease.Stop();
            ease.Interval = heat == target && glowing ? 50 : 16;
            Invalidate();
        }

        protected override void OnHandleCreated(EventArgs e) { base.OnHandleCreated(e); if (PlayMark) ease.Start(); }
        protected override void OnVisibleChanged(EventArgs e) { base.OnVisibleChanged(e); if (Visible && PlayMark) ease.Start(); }
        protected override void Dispose(bool disposing) { if (disposing) ease.Dispose(); base.Dispose(disposing); }

        protected override void OnMouseEnter(EventArgs e) { hover = true; ease.Start(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; down = false; ease.Start(); base.OnMouseLeave(e); }
        protected override void OnMouseDown(MouseEventArgs e) { if (e.Button == MouseButtons.Left) down = true; Invalidate(); base.OnMouseDown(e); }
        protected override void OnMouseUp(MouseEventArgs e) { down = false; Invalidate(); base.OnMouseUp(e); }
        protected override void OnEnabledChanged(EventArgs e) { ease.Start(); Invalidate(); base.OnEnabledChanged(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Color behind = Theme.Behind(Parent);
            Theme.PaintBehind(g, this);
            Rectangle box = new Rectangle(0, 0, Width - 1, Height - 1);
            int radius = Theme.S(kind == ButtonKind.Primary ? 8 : 6);
            Color ink;
            if (!Enabled)
            {
                Color fill = kind == ButtonKind.Ghost ? Color.FromArgb(90, Theme.Surface) : Theme.Mix(behind, Theme.Raised, 0.5);
                Theme.FillRound(g, box, radius, fill, Color.Empty);
                ink = Theme.Faint;
            }
            else if (kind == ButtonKind.Primary)
            {
                Color from = Brand.IsEmpty ? Theme.Accent : Theme.Mix(Brand, Color.White, 0.10), to = Brand.IsEmpty ? Theme.AccentPurple : Theme.Mix(Brand, Color.Black, 0.22);
                double lift = Math.Max(heat, PlayMark ? pulse * 0.45f : 0f);
                Color c1 = down ? Theme.Mix(from, Color.Black, 0.16) : Theme.Mix(from, Color.White, 0.14 * lift);
                Color c2 = down ? Theme.Mix(to, Color.Black, 0.16) : Theme.Mix(to, Color.White, 0.12 * lift);
                SmoothingMode was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                using (GraphicsPath p = Theme.Round(box, radius))
                using (LinearGradientBrush grad = new LinearGradientBrush(box, c1, c2, 20f))
                using (Pen rim = new Pen(Color.FromArgb(85 + (int)(80 * lift), 255, 255, 255), 1f))
                {
                    g.FillPath(grad, p);
                    g.DrawPath(rim, p);
                }
                g.SmoothingMode = was;
                ink = Theme.OnAccent;
            }
            else if (kind == ButtonKind.Secondary)
            {
                Color fill = down ? Color.FromArgb(225, Theme.Panel) : Color.FromArgb(205 + (int)(25 * heat), Theme.Mix(Theme.Raised, Theme.AccentPurple, 0.24 * heat));
                Color edge = Color.FromArgb(180 + (int)(75 * heat), Theme.Mix(Theme.Border, Theme.BorderHot, heat));
                Theme.FillRound(g, box, radius, fill, edge);
                ink = Theme.Text;
            }
            else
            {
                Color fill = down ? Color.FromArgb(210, Theme.Panel) : hover ? Color.FromArgb(185, Theme.Mix(Theme.Surface, Theme.AccentPurple, 0.28)) : Color.Empty;
                Color edge = hover ? Theme.Mix(Theme.Border, Theme.Accent, 0.55) : Color.Empty;
                if (!fill.IsEmpty) Theme.FillRound(g, box, radius, fill, edge);
                ink = hover ? Theme.Text : Theme.Dim;
            }
            if (Focused && ShowFocusCues)
                Theme.FillRound(g, Rectangle.Inflate(box, -Theme.S(3), -Theme.S(3)), Theme.S(4), Color.Empty, kind == ButtonKind.Primary ? Theme.OnAccent : Theme.Accent);
            TextFormatFlags flags = TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding;
            Size text = TextRenderer.MeasureText(g, Text, Font, new Size(int.MaxValue, int.MaxValue), flags);
            int mark = PlayMark ? Theme.S(11) : Mark != null ? Theme.S(16) : 0, gap = PlayMark ? Theme.S(9) : Mark != null ? Theme.S(8) : 0;
            int left = Math.Max(Theme.S(6), (Width - mark - gap - text.Width) / 2);
            // With a line under it, the text sits higher and the line is centred under the whole button.
            int under = 0, textTop = 0, textHeight = Height;
            if (!string.IsNullOrEmpty(sub))
            {
                under = TextRenderer.MeasureText(g, sub, Theme.Small, Size.Empty, flags).Height;
                textHeight = text.Height;
                textTop = (int)(Height * 0.40f) - textHeight / 2;
            }
            if (Mark != null)
            {
                SmoothingMode was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                Mark(g, new Rectangle(left, textTop + (textHeight - mark) / 2, mark, mark), ink);
                g.SmoothingMode = was;
            }
            if (PlayMark)
            {
                int half = Theme.S(6), mid = textTop + textHeight / 2;
                SmoothingMode was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                using (SolidBrush b = new SolidBrush(ink))
                    g.FillPolygon(b, new PointF[] { new PointF(left, mid - half), new PointF(left + mark, mid), new PointF(left, mid + half) });
                g.SmoothingMode = was;
            }
            TextRenderer.DrawText(g, Text, Font, new Rectangle(left + mark + gap, textTop, Width - left - mark - gap - Theme.S(4), textHeight), ink, flags | TextFormatFlags.EndEllipsis);
            if (under > 0)
                TextRenderer.DrawText(g, sub, Theme.Small, new Rectangle(Theme.S(8), (int)(Height * 0.76f) - under / 2 - Theme.S(3), Width - Theme.S(16), under + Theme.S(6)),
                    Enabled ? Theme.Mix(ink, Theme.Accent, 0.12) : ink, flags | TextFormatFlags.HorizontalCenter | TextFormatFlags.EndEllipsis);
        }
    }

    // The head of a window in the launcher's own type: the title in Bahnschrift SemiBold, widely spaced, in a
    // white-to-pink gradient over a soft neon glow; "by" and the author on a chip in the accent's gradient; the
    // line under it with its first part in spaced capitals and neon diamonds between the parts.
    class Wordmark : Control
    {
        readonly string title, author, under;

        public Wordmark(string title, string author, string under)
        {
            this.title = title; this.author = author; this.under = under ?? "";
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
            Text = title;
            AccessibleName = author == null ? title : title + " " + L.F("por {0}", author);
        }

        // `text` as a path from (x, y), each letter `track` pixels after the last; returns where it ends.
        static float AddSpaced(GraphicsPath path, Graphics g, string text, Font font, float x, float y, float track)
        {
            float em = font.SizeInPoints * g.DpiY / 72f;
            using (StringFormat f = (StringFormat)StringFormat.GenericTypographic.Clone())
            {
                f.FormatFlags |= StringFormatFlags.MeasureTrailingSpaces;
                foreach (char c in text)
                {
                    string s = c.ToString();
                    path.AddString(s, font.FontFamily, (int)font.Style, em, new PointF(x, y), f);
                    x += g.MeasureString(s, font, PointF.Empty, f).Width + track;
                }
            }
            return x - track;
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Theme.PaintBehind(g, this);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
            float pad = Theme.S(4), top = Theme.S(4);
            float end;
            using (GraphicsPath words = new GraphicsPath())
            {
                end = AddSpaced(words, g, title, Theme.Display, pad, top, Theme.S(3));
                RectangleF box = words.GetBounds();
                foreach (int w in new int[] { 12, 7, 3 })
                    using (Pen glow = new Pen(Color.FromArgb(w == 12 ? 14 : w == 7 ? 24 : 40, Theme.Accent), Theme.S(w)))
                    {
                        glow.LineJoin = LineJoin.Round;
                        g.DrawPath(glow, words);
                    }
                using (LinearGradientBrush fill = new LinearGradientBrush(new RectangleF(box.X, box.Y - 1, Math.Max(1, box.Width), box.Height + 2),
                    Color.White, Theme.Mix(Theme.AccentSoft, Theme.Accent, 0.25), 90f))
                    g.FillPath(fill, words);
                if (author != null)
                {
                    // The chip: "by" in the dim colour, the name in the accent's gradient.
                    string by = L.F("por {0}", "").Trim();
                    SizeF bySize = g.MeasureString(by, Theme.Lead, PointF.Empty, StringFormat.GenericTypographic);
                    SizeF nameSize = g.MeasureString(author, Theme.Tag, PointF.Empty, StringFormat.GenericTypographic);
                    float h = Theme.S(22), x = end + Theme.S(14), y = box.Bottom - h + Theme.S(1);
                    RectangleF chip = new RectangleF(x, y, Theme.S(10) + bySize.Width + Theme.S(5) + nameSize.Width + Theme.S(10), h);
                    using (GraphicsPath p = Theme.Round(Rectangle.Round(chip), (int)(h / 2)))
                    using (SolidBrush back = new SolidBrush(Color.FromArgb(70, Theme.AccentPurple)))
                    using (Pen edge = new Pen(Color.FromArgb(140, Theme.Accent), 1f))
                    {
                        g.FillPath(back, p);
                        g.DrawPath(edge, p);
                    }
                    using (SolidBrush dim = new SolidBrush(Theme.Dim))
                        g.DrawString(by, Theme.Lead, dim, x + Theme.S(10), y + (h - bySize.Height) / 2, StringFormat.GenericTypographic);
                    RectangleF name = new RectangleF(x + Theme.S(10) + bySize.Width + Theme.S(5), y + (h - nameSize.Height) / 2, nameSize.Width, nameSize.Height);
                    using (LinearGradientBrush ink = new LinearGradientBrush(new RectangleF(name.X, name.Y, Math.Max(1, name.Width), Math.Max(1, name.Height)),
                        Theme.Mix(Theme.Accent, Color.White, 0.25), Theme.Mix(Theme.AccentPurple, Color.White, 0.35), 0f))
                        g.DrawString(author, Theme.Tag, ink, name.X, name.Y, StringFormat.GenericTypographic);
                }
            }
            if (under.Length == 0) return;
            // The line under it: "VICE NOIR ◆ Optimised for 6 GB of VRAM ◆ ..." (one part: as it is, dim).
            string[] parts = under.Split(new string[] { " · " }, StringSplitOptions.RemoveEmptyEntries);
            float lx = pad + Theme.S(1), ly = Theme.S(40);
            using (SolidBrush soft = new SolidBrush(Theme.AccentSoft))
            using (SolidBrush dim = new SolidBrush(Theme.Dim))
            using (SolidBrush neon = new SolidBrush(Theme.Accent))
                for (int i = 0; i < parts.Length; i++)
                {
                    bool lead = i == 0 && parts.Length > 1;
                    string text = lead ? Theme.Spaced(parts[i].ToUpperInvariant()) : parts[i];
                    Font font = lead ? Theme.Tag : Theme.Lead;
                    SizeF size = g.MeasureString(text, font, PointF.Empty, StringFormat.GenericTypographic);
                    float y = ly + (Theme.S(16) - size.Height) / 2;
                    g.DrawString(text, font, lead ? soft : dim, lx, y, StringFormat.GenericTypographic);
                    lx += size.Width;
                    if (i == parts.Length - 1) break;
                    float d = Theme.S(5), cx = lx + Theme.S(7), cy = ly + Theme.S(8);
                    g.FillPolygon(neon, new PointF[] { new PointF(cx, cy - d / 2), new PointF(cx + d / 2, cy), new PointF(cx, cy + d / 2), new PointF(cx - d / 2, cy) });
                    lx = cx + Theme.S(7);
                }
        }
    }

    enum Tone { Info, Good, Warn }

    // Over the whole window while the game starts: the mark, the phase in the launcher's type, a neon bar that
    // runs and the three steps (starting, the shaders, opening the game), the one in hand lit.
    class LaunchProgress : Control
    {
        int phase;
        readonly System.Windows.Forms.Timer tick = new System.Windows.Forms.Timer();

        public LaunchProgress()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            TabStop = false;
            tick.Interval = 33;
            tick.Tick += delegate { Invalidate(); };
        }

        // 0 starting, 1 the shaders, 2 opening the game.
        public int Phase { get { return phase; } set { phase = Math.Max(0, Math.Min(2, value)); Invalidate(); } }

        protected override void OnVisibleChanged(EventArgs e)
        {
            base.OnVisibleChanged(e);
            if (Visible) tick.Start(); else tick.Stop();
        }

        protected override void Dispose(bool disposing) { if (disposing) tick.Dispose(); base.Dispose(disposing); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Form f = FindForm();
            if (f != null) Theme.PaintFormBackdrop(g, f, Theme.OffsetInForm(this, f));
            using (SolidBrush veil = new SolidBrush(Color.FromArgb(205, Theme.Back)))
                g.FillRectangle(veil, ClientRectangle);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
            int w = Math.Min(Width - Theme.S(48), Theme.S(560)), h = Theme.S(300);
            Rectangle card = new Rectangle((Width - w) / 2, (Height - h) / 2, w, h);
            Theme.FillRound(g, card, Theme.S(14), Color.FromArgb(235, Theme.Surface), Color.FromArgb(170, Theme.Accent));
            int logo = Theme.S(56);
            Theme.Logo(g, new Rectangle(card.X + (w - logo) / 2, card.Y + Theme.S(22), logo, logo));
            string[] titles = { L.T("Iniciando Vespera"), L.T("Preparando shaders"), L.T("Abriendo el juego") };
            string[] lines = { L.T("Cargando el traductor, tus ajustes y la copia del juego."),
                L.T("La primera vez puede tardar varios minutos. Las siguientes, segundos."), L.T("La ventana del juego ya está aquí.") };
            using (StringFormat centre = new StringFormat { Alignment = StringAlignment.Center })
            using (SolidBrush text = new SolidBrush(Theme.Text))
            using (SolidBrush dim = new SolidBrush(Theme.Dim))
            {
                g.DrawString(titles[phase], Theme.Head, text, new RectangleF(card.X, card.Y + Theme.S(90), w, Theme.S(40)), centre);
                g.DrawString(lines[phase], Theme.Help, dim, new RectangleF(card.X + Theme.S(24), card.Y + Theme.S(132), w - Theme.S(48), Theme.S(40)), centre);
            }
            // The bar: a lit stretch that runs along the track.
            Rectangle track = new Rectangle(card.X + Theme.S(40), card.Y + Theme.S(184), w - Theme.S(80), Theme.S(6));
            Theme.FillRound(g, track, track.Height / 2, Theme.Panel, Color.Empty);
            double t = (Environment.TickCount % 1600) / 1600.0;
            int run = track.Width / 3, x = track.X - run + (int)((track.Width + run) * t);
            Rectangle lit = Rectangle.Intersect(new Rectangle(x, track.Y, run, track.Height), track);
            if (lit.Width > 2)
                using (GraphicsPath p = Theme.Round(lit, lit.Height / 2))
                using (LinearGradientBrush b = new LinearGradientBrush(new Rectangle(x, track.Y, run, track.Height), Theme.Accent, Theme.AccentPurple, 0f))
                    g.FillPath(b, p);
            // The steps.
            int y = card.Y + Theme.S(222), step = (w - Theme.S(80)) / 3;
            for (int i = 0; i < 3; i++)
            {
                int cx = track.X + step * i + step / 2, d = Theme.S(i == phase ? 12 : 9);
                Color c = i < phase ? Theme.Good : i == phase ? Theme.Accent : Theme.Faint;
                using (SolidBrush b = new SolidBrush(c))
                    g.FillEllipse(b, cx - d / 2, y - d / 2, d, d);
                if (i == phase)
                    using (Pen ring = new Pen(Color.FromArgb(90, Theme.Accent), Theme.S(3)))
                        g.DrawEllipse(ring, cx - d, y - d, 2 * d, 2 * d);
                TextRenderer.DrawText(g, titles[i], Theme.Small, new Rectangle(cx - step / 2, y + Theme.S(14), step, Theme.S(20)),
                    i == phase ? Theme.Text : Theme.Dim, TextFormatFlags.HorizontalCenter | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis);
            }
        }
    }

    // Facts as pills that wrap on lines, each in the colour of its tone (this PC in the help card).
    class Chips : Control
    {
        readonly List<KeyValuePair<string, Tone>> items = new List<KeyValuePair<string, Tone>>();

        public Chips()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
            Font = Theme.Tag;
        }

        public void Add(string text, Tone tone) { items.Add(new KeyValuePair<string, Tone>(text, tone)); }

        // Each pill's place at this width, and the height they take.
        List<Rectangle> Places(Graphics g, out int height)
        {
            List<Rectangle> at = new List<Rectangle>();
            int x = 0, y = 0, h = Theme.S(24), gap = Theme.S(6);
            foreach (KeyValuePair<string, Tone> i in items)
            {
                int w = TextRenderer.MeasureText(g, i.Key, Font, Size.Empty, TextFormatFlags.NoPadding).Width + Theme.S(30);
                if (x > 0 && x + w > Width) { x = 0; y += h + gap; }
                at.Add(new Rectangle(x, y, Math.Min(w, Width - 1), h));
                x += w + gap;
            }
            height = items.Count == 0 ? 0 : y + h + 1;
            return at;
        }

        public void Fit()
        {
            if (!IsHandleCreated) return;
            using (Graphics g = CreateGraphics())
            {
                int height;
                Places(g, out height);
                if (Height != height) Height = height;
            }
            Invalidate();
        }

        protected override void OnHandleCreated(EventArgs e) { base.OnHandleCreated(e); Fit(); }
        protected override void OnSizeChanged(EventArgs e) { base.OnSizeChanged(e); if (IsHandleCreated) Invalidate(); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Theme.PaintBehind(g, this);
            int height;
            List<Rectangle> at = Places(g, out height);
            for (int n = 0; n < items.Count; n++)
            {
                Rectangle r = at[n];
                Color c = Notice.Of(items[n].Value);
                Theme.FillRound(g, r, r.Height / 2, Color.FromArgb(60, c), Color.FromArgb(150, c));
                int d = Theme.S(6);
                SmoothingMode was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                using (SolidBrush dot = new SolidBrush(c))
                    g.FillEllipse(dot, r.X + Theme.S(10), r.Y + (r.Height - d) / 2, d, d);
                g.SmoothingMode = was;
                TextRenderer.DrawText(g, items[n].Key, Font, new Rectangle(r.X + Theme.S(21), r.Y, r.Width - Theme.S(25), r.Height), Theme.Text,
                    TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding | TextFormatFlags.EndEllipsis);
            }
        }
    }

    // The window's line of news: a strip of dark glass with a mark of its tone (news, done, a problem) and the
    // text wrapped on its lines, so a long warning is read whole instead of cut. Setting Text says news;
    // Say gives the tone.
    class Notice : Label
    {
        Tone tone;

        public Notice()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            AutoSize = false;
            UseMnemonic = false;
            Font = Theme.Small;
            ForeColor = Theme.Text;
        }

        public Tone Tone { get { return tone; } }

        public override string Text
        {
            get { return base.Text; }
            set { tone = Tone.Info; base.Text = value; Invalidate(); }
        }

        public void Say(string text, Tone t) { base.Text = text; tone = t; Invalidate(); }

        public static Color Of(Tone t)
        {
            return t == Tone.Good ? Theme.Good : t == Tone.Warn ? Theme.Caution : Theme.AccentSoft;
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Theme.PaintBehind(g, this);
            if (Text.Length == 0) return;
            Color c = Of(tone);
            Rectangle box = new Rectangle(0, 0, Width - 1, Height - 1);
            Theme.FillRound(g, box, Theme.S(8), Color.FromArgb(150, Theme.Surface), Color.FromArgb(tone == Tone.Info ? 120 : 150, c));
            int d = Theme.S(18), x = Theme.S(12), y = (Height - d) / 2;
            SmoothingMode was = g.SmoothingMode;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Theme.ToneMark(g, new Rectangle(x, y, d, d), tone, c);
            g.SmoothingMode = was;
            int left = x + d + Theme.S(10);
            Rectangle room = new Rectangle(left, Theme.S(2), Width - left - Theme.S(12), Height - Theme.S(4));
            const TextFormatFlags flags = TextFormatFlags.WordBreak | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding | TextFormatFlags.EndEllipsis | TextFormatFlags.TextBoxControl;
            int high = Math.Min(room.Height, TextRenderer.MeasureText(g, Text, Font, new Size(room.Width, int.MaxValue), flags).Height);
            TextRenderer.DrawText(g, Text, Font, new Rectangle(room.X, room.Y + (room.Height - high) / 2, room.Width, high), Theme.Text, flags);
        }
    }

    // What a row's control tells the panel: which of the row's values is picked.
    interface IPick
    {
        int Picked { get; set; }
        event EventHandler PickedChanged;
    }

    // A drop-down list drawn in the theme's colours: the field, and in the open list each value's name, its
    // tag ("default", "RTX 50"), a line about it and a mark on the one picked.
    class ThemedCombo : ComboBox, IPick
    {
        readonly Opt row;
        bool hover;
        int inUse = -1;   // the value picked when the list opened (while it is open SelectedIndex follows the mouse)
        public event EventHandler PickedChanged;
        public int Picked { get { return SelectedIndex; } set { SelectedIndex = value; } }

        [StructLayout(LayoutKind.Sequential)]
        struct ComboInfo { public int Size; public Rectangle Item, Button; public int State; public IntPtr Combo, Edit, List; }
        [DllImport("user32.dll")] static extern bool GetComboBoxInfo(IntPtr combo, ref ComboInfo info);

        public ThemedCombo(Opt row)
        {
            this.row = row;
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            DropDownStyle = ComboBoxStyle.DropDownList;
            DrawMode = DrawMode.OwnerDrawVariable;
            FlatStyle = FlatStyle.Flat;
            IntegralHeight = false;
            BackColor = Theme.Panel; ForeColor = Theme.Text; Font = Theme.Body;
            // (An owner-drawn list's height is its row's and 6 pixels: the scaling of the form leaves it alone.)
            ItemHeight = Theme.S(28) - 6;
            Items.AddRange(row.Names);
        }

        // The open list is a window of its own: dark scroll bars and edge for it too.
        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            ComboInfo i = new ComboInfo();
            i.Size = Marshal.SizeOf(typeof(ComboInfo));
            if (GetComboBoxInfo(Handle, ref i)) Theme.DarkScroll(i.List);
        }

        string Note(int i) { return row.Notes != null ? row.Notes[i] : null; }

        // A value's tag: the row's own for it, and "default" on the default.
        string TagOf(int i)
        {
            string tag = row.Tags != null ? row.Tags[i] : null;
            if (row.Values[i] == row.Recommended) return tag == null ? L.T("recomendado") : tag + ", " + L.T("recomendado");
            return row.Values[i] != row.Otherwise ? tag : tag == null ? L.T("predeterminado") : tag + ", " + L.T("predeterminado");
        }

        protected override void OnMeasureItem(MeasureItemEventArgs e) { e.ItemHeight = Theme.S(e.Index >= 0 && Note(e.Index) != null ? 46 : 32); }
        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
        protected override void OnEnabledChanged(EventArgs e) { Invalidate(); base.OnEnabledChanged(e); }
        protected override void OnDropDownClosed(EventArgs e) { Invalidate(); base.OnDropDownClosed(e); }

        protected override void OnSelectedIndexChanged(EventArgs e)
        {
            Invalidate();
            base.OnSelectedIndexChanged(e);
            if (PickedChanged != null) PickedChanged(this, e);
        }

        // The list is as wide as its longest row and as high as all of them.
        protected override void OnDropDown(EventArgs e)
        {
            int widest = Width, high = 2;
            for (int i = 0; i < Items.Count; i++)
            {
                int name = TextRenderer.MeasureText(row.Names[i], Font).Width;
                if (TagOf(i) != null) name += TextRenderer.MeasureText(TagOf(i), Theme.Caption).Width + Theme.S(22);
                int note = Note(i) != null ? TextRenderer.MeasureText(Note(i), Theme.Small).Width : 0;
                widest = Math.Max(widest, Math.Max(name, note) + Theme.S(52));
                high += GetItemHeight(i);
            }
            DropDownWidth = widest;
            DropDownHeight = high;
            inUse = SelectedIndex;
            Invalidate();
            base.OnDropDown(e);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Color behind = Theme.Behind(Parent);
            Theme.PaintBehind(g, this);
            bool lit = Enabled && (hover || Focused || DroppedDown);
            Color fill = !Enabled ? Color.FromArgb(140, Theme.Panel) : hover ? Color.FromArgb(225, Theme.Mix(Theme.Panel, Theme.AccentPurple, 0.16)) : Color.FromArgb(205, Theme.Panel);
            Color edge = !Enabled ? Theme.Mix(behind, Theme.Border, 0.6) : Focused || DroppedDown ? Theme.Accent : hover ? Theme.BorderHot : Color.FromArgb(180, Theme.Border);
            Theme.FillRound(g, new Rectangle(0, 0, Width - 1, Height - 1), Theme.S(5), fill, edge);
            int arrow = Theme.S(28);
            if (SelectedIndex >= 0)
                TextRenderer.DrawText(g, row.Names[SelectedIndex], Font, new Rectangle(Theme.S(9), 0, Width - Theme.S(9) - arrow, Height),
                    Enabled ? Theme.Text : Theme.Faint, TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
            float cx = Width - arrow / 2f - Theme.S(1), cy = Height / 2f, a = Theme.S(5);
            SmoothingMode was = g.SmoothingMode;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (Pen pen = new Pen(!Enabled ? Theme.Faint : lit ? Theme.Text : Theme.Dim, Theme.S(2)))
            {
                pen.StartCap = LineCap.Round; pen.EndCap = LineCap.Round; pen.LineJoin = LineJoin.Round;
                g.DrawLines(pen, new PointF[] { new PointF(cx - a, cy - a / 2), new PointF(cx, cy + a / 2), new PointF(cx + a, cy - a / 2) });
            }
            g.SmoothingMode = was;
        }

        protected override void OnDrawItem(DrawItemEventArgs e)
        {
            if (e.Index < 0) return;
            Graphics g = e.Graphics;
            Rectangle r = e.Bounds;
            using (SolidBrush b = new SolidBrush(Theme.Panel)) g.FillRectangle(b, r);
            if ((e.State & DrawItemState.Selected) != 0)
                Theme.FillRound(g, new Rectangle(r.X + Theme.S(3), r.Y + Theme.S(2), r.Width - Theme.S(7), r.Height - Theme.S(4)), Theme.S(5), Theme.Mix(Theme.Panel, Theme.Accent, 0.30), Theme.Mix(Theme.Panel, Theme.Accent, 0.55));
            const TextFormatFlags flags = TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding;
            string note = Note(e.Index), tag = TagOf(e.Index);
            // The name's line: the whole row, or its upper part over the line about it.
            Rectangle line = note == null ? r : new Rectangle(r.X, r.Y + Theme.S(4), r.Width, Theme.S(22));
            int x = r.X + Theme.S(12);
            int name = TextRenderer.MeasureText(g, row.Names[e.Index], Font, Size.Empty, flags).Width;
            TextRenderer.DrawText(g, row.Names[e.Index], Font, new Rectangle(x, line.Y, name, line.Height), Theme.Text, flags);
            if (tag != null)
            {
                int wide = TextRenderer.MeasureText(g, tag, Theme.Caption, Size.Empty, flags).Width + Theme.S(14);
                Rectangle pill = new Rectangle(x + name + Theme.S(8), line.Y + (line.Height - Theme.S(18)) / 2, wide, Theme.S(18));
                Color hue = Theme.TagColour(tag);
                Theme.FillRound(g, pill, Theme.S(9), Theme.Mix(Theme.Panel, hue, 0.22), Color.FromArgb(150, hue));
                TextRenderer.DrawText(g, tag, Theme.Caption, pill, Theme.Mix(hue, Color.White, 0.35), flags | TextFormatFlags.HorizontalCenter);
            }
            if (note != null)
                TextRenderer.DrawText(g, note, Theme.Small, new Rectangle(x, r.Y + Theme.S(24), r.Width - Theme.S(48), Theme.S(18)), Theme.Dim, flags | TextFormatFlags.EndEllipsis);
            if (e.Index != inUse) return;
            // A tick on the value in use.
            float cx = r.Right - Theme.S(20), cy = r.Y + r.Height / 2f, u = Theme.S(1);
            SmoothingMode was = g.SmoothingMode;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (Pen pen = new Pen(Theme.Accent, Theme.S(2)))
            {
                pen.StartCap = LineCap.Round; pen.EndCap = LineCap.Round; pen.LineJoin = LineJoin.Round;
                g.DrawLines(pen, new PointF[] { new PointF(cx - 5 * u, cy), new PointF(cx - u, cy + 4 * u), new PointF(cx + 6 * u, cy - 4 * u) });
            }
            g.SmoothingMode = was;
        }
    }

    // A row's control that is not a list: the mouse, the arrow keys and the wheel pick one of the row's values.
    abstract class Picker : Control, IPick
    {
        protected readonly Opt Row;
        protected int Hover = -1;
        int picked;
        public event EventHandler PickedChanged;

        protected Picker(Opt row)
        {
            Row = row;
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw | ControlStyles.Selectable, true);
            TabStop = true;
            Font = Theme.Body;
        }

        public int Picked
        {
            get { return picked; }
            set
            {
                value = Math.Max(0, Math.Min(Row.Values.Length - 1, value));
                if (value == picked) return;
                picked = value;
                Invalidate();
                if (PickedChanged != null) PickedChanged(this, EventArgs.Empty);
            }
        }

        // The value at x (-1: none there).
        protected abstract int At(int x);
        // What the wheel turned up does: the value before (a list's way) or the next (a slider's).
        protected virtual int WheelUp { get { return -1; } }

        protected override bool IsInputKey(Keys key) { return key == Keys.Left || key == Keys.Right || base.IsInputKey(key); }

        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (e.KeyCode == Keys.Left) Picked--;
            else if (e.KeyCode == Keys.Right) Picked++;
            else if (e.KeyCode == Keys.Home) Picked = 0;
            else if (e.KeyCode == Keys.End) Picked = Row.Values.Length - 1;
            base.OnKeyDown(e);
        }

        protected override void OnMouseWheel(MouseEventArgs e) { Picked += e.Delta > 0 ? WheelUp : -WheelUp; }

        protected override void OnMouseDown(MouseEventArgs e)
        {
            Focus();
            if (e.Button == MouseButtons.Left && At(e.X) >= 0) Picked = At(e.X);
            base.OnMouseDown(e);
        }

        protected override void OnMouseMove(MouseEventArgs e)
        {
            int at = At(e.X);
            if (e.Button == MouseButtons.Left && at >= 0) Picked = at;
            if (at != Hover) { Hover = at; Invalidate(); }
            base.OnMouseMove(e);
        }

        protected override void OnMouseLeave(EventArgs e) { Hover = -1; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnGotFocus(EventArgs e) { Invalidate(); base.OnGotFocus(e); }
        protected override void OnLostFocus(EventArgs e) { Invalidate(); base.OnLostFocus(e); }
        protected override void OnEnabledChanged(EventArgs e) { Invalidate(); base.OnEnabledChanged(e); }
    }

    // A few values side by side, the one picked lit: for a row of two to four short values.
    class Segmented : Picker
    {
        public Segmented(Opt row) : base(row) { }

        protected override int At(int x) { return Math.Max(0, Math.Min(Row.Values.Length - 1, x * Row.Values.Length / Math.Max(1, Width))); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Color behind = Theme.Behind(Parent);
            Theme.PaintBehind(g, this);
            Theme.FillRound(g, new Rectangle(0, 0, Width - 1, Height - 1), Theme.S(5), Enabled ? Color.FromArgb(200, Theme.Panel) : Color.FromArgb(135, Theme.Panel),
                !Enabled ? Theme.Mix(behind, Theme.Border, 0.6) : Focused && ShowFocusCues ? Theme.Accent : Color.FromArgb(180, Theme.Border));
            const TextFormatFlags flags = TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding;
            int n = Row.Values.Length;
            for (int i = 0; i < n; i++)
            {
                Rectangle seg = Rectangle.FromLTRB(i * Width / n + Theme.S(3), Theme.S(3), (i + 1) * Width / n - Theme.S(3) - 1, Height - Theme.S(3) - 1);
                if (i == Picked)
                {
                    if (Enabled && seg.Width > 2 && seg.Height > 2)
                    {
                        SmoothingMode was = g.SmoothingMode;
                        g.SmoothingMode = SmoothingMode.AntiAlias;
                        using (GraphicsPath p = Theme.Round(seg, Theme.S(4)))
                        using (LinearGradientBrush grad = new LinearGradientBrush(seg, Theme.Mix(Theme.Panel, Theme.Accent, 0.36), Theme.Mix(Theme.Panel, Theme.AccentPurple, 0.36), 0f))
                        using (Pen edge = new Pen(Theme.Accent, 1f))
                        {
                            g.FillPath(grad, p);
                            g.DrawPath(edge, p);
                        }
                        g.SmoothingMode = was;
                    }
                    else Theme.FillRound(g, seg, Theme.S(4), Theme.Raised, Color.Empty);
                }
                else if (i == Hover && Enabled) Theme.FillRound(g, seg, Theme.S(4), Theme.Raised, Color.Empty);
                // The name, and after it the value's tag, smaller.
                // A name wider than its segment is drawn smaller, and without its tag, before it would be cut.
                string tag = Row.Tags != null ? Row.Tags[i] : null;
                Font font = Font;
                int room = seg.Width - Theme.S(8);
                int name = TextRenderer.MeasureText(g, Row.Names[i], font, Size.Empty, flags).Width;
                int after = tag == null ? 0 : TextRenderer.MeasureText(g, tag, Theme.Caption, Size.Empty, flags).Width + Theme.S(6);
                if (name + after > room && tag != null) { tag = null; after = 0; }
                if (name > room) { font = Theme.Small; name = Math.Min(room, TextRenderer.MeasureText(g, Row.Names[i], font, Size.Empty, flags).Width); }
                int x = seg.X + (seg.Width - name - after) / 2;
                TextRenderer.DrawText(g, Row.Names[i], font, new Rectangle(x, 0, name, Height), !Enabled ? Theme.Faint : i == Picked ? Theme.Text : Theme.Dim, flags | TextFormatFlags.EndEllipsis);
                if (tag != null) TextRenderer.DrawText(g, tag, Theme.Caption, new Rectangle(x + name + Theme.S(6), 1, after, Height), Theme.Faint, flags);
                // The value recommended for this PC: a green dot in the segment's corner.
                if (Enabled && Row.Values[i] == Row.Recommended)
                {
                    int dot = Math.Max(4, Theme.S(5));
                    SmoothingMode was = g.SmoothingMode;
                    g.SmoothingMode = SmoothingMode.AntiAlias;
                    using (SolidBrush b = new SolidBrush(Theme.Good))
                        g.FillEllipse(b, seg.Right - dot - Theme.S(4), seg.Y + Theme.S(4), dot, dot);
                    g.SmoothingMode = was;
                }
            }
        }
    }

    // A strength: a track with a stop for each of the row's values, and the picked one's name beside it.
    class Slider : Picker
    {
        public Slider(Opt row) : base(row) { }

        protected override int WheelUp { get { return 1; } }

        int First { get { return Theme.S(10); } }
        int Last { get { return Width - Theme.S(126); } }
        int Stop(int i) { return First + i * (Last - First) / (Row.Values.Length - 1); }

        protected override int At(int x)
        {
            if (x > Last + Theme.S(12)) return -1;
            return Math.Max(0, Math.Min(Row.Values.Length - 1, (int)Math.Round((x - First) * (Row.Values.Length - 1) / (double)(Last - First))));
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Theme.PaintBehind(g, this);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            int mid = Height / 2, zero = Array.IndexOf(Row.Values, Row.Otherwise);
            Color lit = Enabled ? Theme.Accent : Theme.Faint;
            using (Pen track = new Pen(Enabled ? Theme.Border : Theme.Mix(Theme.Behind(Parent), Theme.Border, 0.6), Theme.S(4)))
            using (Pen filled = new Pen(lit, Theme.S(4)))
            using (SolidBrush dot = new SolidBrush(Theme.Faint))
            using (SolidBrush thumb = new SolidBrush(!Enabled ? Theme.Faint : Hover >= 0 || Focused ? Color.White : Theme.Text))
            using (Pen ring = new Pen(lit, Theme.S(2)))
            {
                track.StartCap = track.EndCap = filled.StartCap = filled.EndCap = LineCap.Round;
                g.DrawLine(track, First, mid, Last, mid);
                // Lit from the default's stop (Off) to the thumb with a pink-to-purple gradient.
                if (Picked != zero)
                {
                    int x0 = Math.Min(Stop(zero), Stop(Picked)), x1 = Math.Max(Stop(zero), Stop(Picked));
                    if (Enabled && x1 - x0 > 2)
                    {
                        using (LinearGradientBrush gb = new LinearGradientBrush(new Rectangle(x0, mid - 2, x1 - x0, 4), Theme.Accent, Theme.AccentPurple, 0f))
                        using (Pen gpen = new Pen(gb, Theme.S(4)))
                        {
                            gpen.StartCap = gpen.EndCap = LineCap.Round;
                            g.DrawLine(gpen, x0, mid, x1, mid);
                        }
                    }
                    else g.DrawLine(filled, Stop(zero), mid, Stop(Picked), mid);
                }
                for (int i = 0; i < Row.Values.Length; i++)
                    if (i != Picked) g.FillEllipse(dot, Stop(i) - Theme.S(1), mid - Theme.S(1), Theme.S(2), Theme.S(2));
                int r = Theme.S(7);
                g.FillEllipse(thumb, Stop(Picked) - r, mid - r, 2 * r, 2 * r);
                if (Enabled && (Picked != zero || (Focused && ShowFocusCues))) g.DrawEllipse(ring, Stop(Picked) - r, mid - r, 2 * r, 2 * r);
            }
            TextRenderer.DrawText(g, Row.Names[Picked], Font, new Rectangle(Last + Theme.S(18), 0, Width - Last - Theme.S(18), Height),
                !Enabled ? Theme.Faint : Picked == zero ? Theme.Dim : Theme.Text, TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
        }
    }

    // A text box in a rounded field (the box itself has no border of its own).
    class FieldBox : Panel
    {
        public readonly TextBox Box = new TextBox();

        public FieldBox(bool lines)
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            BackColor = Theme.Panel;
            Box.BorderStyle = BorderStyle.None;
            Box.BackColor = Theme.Panel; Box.ForeColor = Theme.Text; Box.Font = Theme.Body;
            Box.Multiline = lines;
            Box.Enter += delegate { Invalidate(); };
            Box.Leave += delegate { Invalidate(); };
            Box.HandleCreated += delegate { Theme.DarkScroll(Box); };
            Controls.Add(Box);
        }

        // (Placed here, not by the form's scaling: a one-line box is as high as its font.)
        protected override void OnLayout(LayoutEventArgs e)
        {
            base.OnLayout(e);
            int side = Theme.S(9);
            if (Box.Multiline) Box.SetBounds(side, Theme.S(5), Width - side - Theme.S(3), Height - 2 * Theme.S(5));
            else Box.SetBounds(side, (Height - Box.Height) / 2, Width - 2 * side, Box.Height);
        }

        protected override void OnClick(EventArgs e) { Box.Focus(); base.OnClick(e); }

        protected override void OnPaintBackground(PaintEventArgs e)
        {
            Theme.PaintBehind(e.Graphics, this);
            Theme.FillRound(e.Graphics, new Rectangle(0, 0, Width - 1, Height - 1), Theme.S(5), Color.FromArgb(215, Theme.Panel), Box.Focused && !Box.ReadOnly ? Theme.Accent : Color.FromArgb(180, Theme.Border));
        }
    }

    // A card: a translucent Vice Noir dark-glass surface that groups rows, with a neon title bar accent.
    class Section : Panel
    {
        readonly bool hasTitle;
        readonly Action<Graphics, Rectangle, Color> mark;

        public Section(string title) : this(title, null) { }

        // `mark`: drawn before the title in place of the accent's bar (null: the bar).
        public Section(string title, Action<Graphics, Rectangle, Color> mark)
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            BackColor = Theme.Surface;
            this.mark = mark;
            hasTitle = title.Length > 0;
            if (!hasTitle) return;
            Label l = Theme.Label(Theme.Spaced(title.ToUpperInvariant()), Theme.Caption, Theme.AccentSoft);
            l.Location = new Point(mark != null ? 38 : 26, 13);
            Controls.Add(l);
        }

        protected override void OnPaintBackground(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Theme.PaintBehind(g, this);
            Rectangle box = new Rectangle(0, 0, Width - 1, Height - 1);
            Color edge = Color.FromArgb(165, 168, 72, 186);
            Theme.FillRound(g, box, Theme.S(10), Theme.GlassFill, edge);
            // Subtle top inner glass specular sheen.
            int inset = Theme.S(10);
            if (Width > 2 * inset + 4)
            {
                using (Pen sheen = new Pen(Color.FromArgb(52, 255, 186, 236), 1f))
                    g.DrawLine(sheen, inset, 1, Width - inset, 1);
            }
            if (!hasTitle) return;
            if (mark != null)
            {
                SmoothingMode was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                mark(g, new Rectangle(Theme.S(15), Theme.S(12), Theme.S(16), Theme.S(16)), Theme.Accent);
                g.SmoothingMode = was;
                return;
            }
            Rectangle pill = new Rectangle(Theme.S(16), Theme.S(14), Math.Max(3, Theme.S(3)), Theme.S(13));
            using (LinearGradientBrush b = new LinearGradientBrush(pill, Theme.Accent, Theme.AccentPurple, 90f))
                g.FillRectangle(b, pill);
        }
    }

    // Scrollable container painted with the parent Section's translucent dark-glass backdrop.
    class GlassScroll : Panel
    {
        public GlassScroll()
        {
            SetStyle(ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            AutoScroll = true;
            HandleCreated += delegate { Theme.DarkScroll(this); };
        }

        protected override void OnPaintBackground(PaintEventArgs e)
        {
            Theme.PaintBehind(e.Graphics, this);
        }

        protected override void OnScroll(ScrollEventArgs se)
        {
            base.OnScroll(se);
            Invalidate(true);
        }

        protected override void OnMouseWheel(MouseEventArgs e)
        {
            base.OnMouseWheel(e);
            Invalidate(true);
        }
    }

    // The card that explains the setting in hand: its name and its text, which scrolls when it is long.
    class HelpPane : Section
    {
        readonly Label heading, body;
        readonly GlassScroll scroll = new GlassScroll();
        Control extra;   // shown under the idle text only (the main window's chips of this PC)
        string idleTitle, idleText;

        public HelpPane() : base(L.T("Ayuda"), Theme.InfoMark)
        {
            heading = Theme.Label("", Theme.Strong, Theme.Text);
            heading.AutoSize = false; heading.AutoEllipsis = true;
            body = Theme.Label("", Theme.Help, Theme.Dim);
            body.Location = new Point(0, 0);
            scroll.Controls.Add(body);
            scroll.Layout += delegate { Wrap(); };
            Controls.Add(heading);
            Controls.Add(scroll);
            idleTitle = L.T("Ajustes de Vespera");
            idleText = L.T("Selecciona un ajuste para ver su efecto. Clic derecho sobre cualquier fila la devuelve a su valor por defecto.");
            Set(idleTitle, idleText);
        }

        // What the card shows while no setting is in hand, with `under` below its text.
        public void Idle(string title, string text, Control under)
        {
            if (extra != null) scroll.Controls.Remove(extra);
            idleTitle = title; idleText = text; extra = under;
            if (extra != null) scroll.Controls.Add(extra);
            Set(title, text);
        }

        public void ShowIdle() { Set(idleTitle, idleText); }

        // In pixels of the 96-DPI layout, before the form is scaled.
        public void Place(int x, int y, int width, int height)
        {
            SetBounds(x, y, width, height);
            heading.SetBounds(18, 36, width - 36, 24);
            scroll.SetBounds(18, 66, width - 18 - 5, height - 66 - 12);
        }

        // The text's lines end before the place of the scroll bar.
        void Wrap()
        {
            int width = Math.Max(60, scroll.Width - SystemInformation.VerticalScrollBarWidth - Theme.S(6));
            if (body.MaximumSize.Width != width || body.MaximumSize.Height != 0) body.MaximumSize = new Size(width, 0);
            PlaceExtra(width);
        }

        // The chips under the text, at the text's wrapped height (which changes as the card is placed and scaled).
        void PlaceExtra(int width)
        {
            if (extra == null || !extra.Visible) return;
            Rectangle want = new Rectangle(0, body.Bottom + Theme.S(12), width, extra.Height);
            if (extra.Bounds != want) extra.Bounds = want;
            Chips chips = extra as Chips;
            if (chips != null) chips.Fit();
        }

        public void Set(string title, string text)
        {
            heading.Text = title;
            body.Text = text;
            scroll.AutoScrollPosition = new Point(0, 0);
            if (extra == null) return;
            extra.Visible = title == idleTitle && text == idleText;
            Wrap();
        }
    }

    // The mark, as a control.
    class LogoBox : Control
    {
        public LogoBox()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Theme.PaintBehind(e.Graphics, this);
            int side = Math.Min(Width, Height);
            Theme.Logo(e.Graphics, new Rectangle(0, 0, side, side));
        }
    }

    // The rows of options: a label and the row's control each (a list, segments or a slider). A right click on
    // a row puts it back to its default.
    class OptionsPanel : Panel
    {
        readonly Store store;
        readonly Opt[] options;
        readonly Dictionary<string, IPick> picks = new Dictionary<string, IPick>();
        bool filling;
        readonly HelpPane help;   // the card with the text of the setting in hand: the window's
        public const int LabelWidth = 224, RowPitch = 32;
        readonly Action changed;
        readonly List<Control[]> rowControls = new List<Control[]>();
        int hot = -1;

        // The band of the row under the mouse, in this panel's pixels (empty: none).
        public Rectangle Band
        {
            get { return hot < 0 ? Rectangle.Empty : new Rectangle(0, rowControls[hot][1].Top - Theme.S(2), Width, rowControls[hot][1].Height + Theme.S(4)); }
        }

        void Hover(int row)
        {
            if (hot == row) return;
            hot = row;
            Invalidate(true);
        }

        protected override void OnPaintBackground(PaintEventArgs e) { Theme.PaintBehind(e.Graphics, this); }

        // `changed`: after a row's new value is in the store. Every window's panel writes the game's
        // settings.ini there (a panel that did not lost its choice to the file's old value: Advanced, 1.2.x).
        public OptionsPanel(Store store, HelpPane help, int width, Opt[] list, Action changed)
            : this(store, help, width, LabelWidth, list, changed) { }

        public OptionsPanel(Store store, HelpPane help, int width, int labelWidth, Opt[] list, Action changed)
        {
            this.store = store;
            this.help = help;
            this.changed = changed;
            options = list;
            SetStyle(ControlStyles.OptimizedDoubleBuffer | ControlStyles.AllPaintingInWmPaint | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            Width = width;
            int y = 0;
            foreach (Opt o in options)
            {
                Opt row = o;
                Label l = Theme.Label(o.Label, Theme.Body, Theme.Text);
                l.AutoSize = false;
                l.AutoEllipsis = true;
                l.SetBounds(10, y + 4, labelWidth - 18, 22);
                Controls.Add(l);
                Control c = o.Kind == Kind.Slider ? new Slider(o) : o.Kind == Kind.Segments ? (Control)new Segmented(o) : new ThemedCombo(o);
                c.SetBounds(labelWidth, y, width - labelWidth, 28);
                IPick pick = (IPick)c;
                pick.PickedChanged += delegate { OnPick(row, pick.Picked); };
                c.Enter += delegate { help.Set(row.Label, row.Hint); };
                MouseEventHandler reset = delegate(object sender, MouseEventArgs e)
                {
                    if (e.Button == MouseButtons.Right && c.Enabled) pick.Picked = Array.IndexOf(row.Values, row.Otherwise);
                };
                c.MouseUp += reset;
                l.MouseUp += reset;
                int index = rowControls.Count;
                rowControls.Add(new Control[] { l, c });
                EventHandler enter = delegate { Hover(index); };
                EventHandler leave = delegate { if (!ClientRectangle.Contains(PointToClient(Cursor.Position))) Hover(-1); };
                l.MouseEnter += enter; c.MouseEnter += enter;
                l.MouseLeave += leave; c.MouseLeave += leave;
                Controls.Add(c);
                picks[o.Key] = pick;
                y += RowPitch;
            }
            Height = y - (RowPitch - 28);
            Fill();
        }

        // What the controls show, from the store (and the names that depend on another row, made again).
        public void Fill()
        {
            filling = true;
            foreach (Opt o in options)
            {
                IPick pick = picks[o.Key];
                if (o.NamesFor != null) o.Names = o.NamesFor(store);
                pick.Picked = Array.IndexOf(o.Values, o.Of(store));
                ((Control)pick).Invalidate();
            }
            filling = false;
        }

        void OnPick(Opt o, int at)
        {
            if (filling || at < 0) return;
            store.Set(o.Key, o.Values[at]);
            store.Save();
            help.Set(o.Label, o.Hint);
            changed();
        }

        // A row's control, by the row's key: which value it shows, and picking one as the player does.
        public int Picked(string key) { return picks[key].Picked; }
        public void Pick(string key, int at) { picks[key].Picked = at; }
    }
}
