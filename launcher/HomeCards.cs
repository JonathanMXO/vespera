// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Windows.Forms;

namespace Larp
{
    // Home's three glass cards: the time played, the last session and this PC. They are only drawn when what they
    // say changes; the water behind moves without them.
    sealed class HomeCard : Control
    {
        public enum Shows { Time, Last, Machine }
        readonly Shows kind;
        PlayHistory played = new PlayHistory();
        Image shot;
        string[] names = new string[0], values = new string[0];
        int warned = -1;

        public HomeCard(Shows kind)
        {
            this.kind = kind;
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw, true);
            TabStop = false;
            AccessibleRole = AccessibleRole.StaticText;
        }

        protected override void Dispose(bool disposing) { if (disposing) Picture(null); base.Dispose(disposing); }
        public void Picture(Image next) { if (shot != null) shot.Dispose(); shot = next; Invalidate(); }

        public static string Span(int seconds)
        {
            int minutes = Math.Max(1, (int)Math.Round(seconds / 60.0));
            return minutes < 60 ? minutes + " min" : minutes / 60 + " h " + (minutes % 60).ToString("00") + " min";
        }

        public static string When(DateTime local, DateTime now)
        {
            int ago = (now.Date - local.Date).Days;
            return (ago == 0 ? L.T("Hoy") : ago == 1 ? L.T("Ayer") : local.ToString("d")) + ", " + local.ToString("t");
        }

        public void Set(PlayHistory h) { played = h; Tell(); Invalidate(); }

        public void Set(string[] names, string[] values, int warned)
        {
            bool same = this.warned == warned && string.Join("|", this.values) == string.Join("|", values);
            this.names = names; this.values = values; this.warned = warned;
            if (!same) { Tell(); Invalidate(); }
        }

        void Tell()
        {
            if (kind == Shows.Machine)
            {
                AccessibleName = L.T("Tu equipo");
                for (int i = 0; i < names.Length; i++) AccessibleName += ". " + names[i] + " " + values[i];
            }
            else if (played.Count == 0) AccessibleName = L.T(kind == Shows.Time ? "La ciudad te espera" : "Aún sin estrenar");
            else if (kind == Shows.Time) AccessibleName = L.T("Tiempo jugado") + ". " + Total() + ". " + Under();
            else AccessibleName = L.T("Última partida") + ". " + Span(played.Last.Seconds) + ". " + When(played.Last.Start.ToLocalTime(), DateTime.Now);
        }

        string Total() { return played.Hours < 1 ? Span((int)(played.Hours*3600)) : Math.Floor(played.Hours) + " h"; }
        string Under()
        {
            double week = 0;
            foreach (double m in played.Week(DateTime.Now)) week += m;
            string sessions = played.Count == 1 ? L.T("1 partida") : L.F("{0} partidas", played.Count);
            return played.Hours >= 100 ? L.T("Ciudad encendida al completo") + " · " + sessions :
                L.F("{0} en los últimos 7 días", week < 1 ? "0 min" : week < 60 ? Span((int)(week*60)) : Math.Round(week/60) + " h") + " · " + sessions;
        }

        static int S(int n) { return Theme.S(n); }
        static Font Figures(float points) { return Scaling.Font(Theme.BrandBold, points); }
        static int Say(Graphics g, string text, Font font, Color ink, int x, int y, int w)
        {
            int h = font.Height;
            TextRenderer.DrawText(g, text, font, new Rectangle(x,y-S(3),Math.Max(1,w),h+S(6)), ink, Night.Line);
            return y + h;
        }

        // A figure large and its units small: "1 h 04 min".
        static int Figure(Graphics g, string text, int x, int y, int w)
        {
            Font big = Figures(22f), small = Figures(11.5f);
            var plain = TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix | TextFormatFlags.SingleLine;
            int right = x + w, down = big.Height * 86/100 - small.Height * 80/100;
            foreach (string word in text.Split(' '))
            {
                bool number = word.Length > 0 && char.IsDigit(word[0]);
                Font f = number ? big : small;
                Size size = TextRenderer.MeasureText(g, word, f, Size.Empty, plain);
                if (x + size.Width > right) break;
                TextRenderer.DrawText(g, word, f, new Point(x, number ? y : y + down), number ? Theme.Text : Theme.Dim, plain);
                x += size.Width + S(number ? 4 : 9);
            }
            return y + big.Height;
        }

        static int Wrapped(Graphics g, string text, Font font, Color ink, int x, int y, int w, int h)
        {
            var flags = TextFormatFlags.WordBreak | TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding | TextFormatFlags.EndEllipsis;
            TextRenderer.DrawText(g, text, font, new Rectangle(x,y,Math.Max(1,w),Math.Max(1,h)), ink, flags);
            return y + TextRenderer.MeasureText(g, text, font, new Size(Math.Max(1,w),h), flags).Height;
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Theme.PaintBehind(g, this);
            Night.Glass(g, this, new Rectangle(0,0,Width-1,Height-1), S(18));
            if (Width < S(150) || Height < S(90)) return;
            int x = S(20), y = S(16), w = Width - 2*x;
            if (kind == Shows.Last)
            {
                int edge = S(9), wide = Width*41/100;
                var box = new Rectangle(edge, edge, wide, Height - 2*edge - 1);
                Shot(g, box);
                x = box.Right + S(17);
                w = Width - x - S(14);
            }
            y = Say(g, L.T(kind == Shows.Time ? "Tiempo jugado" : kind == Shows.Last ? "Última partida" : "Tu equipo"), Theme.Strong, Theme.Text, x, y, w) + S(5);
            if (kind == Shows.Machine)
            {
                if (names.Length == 0) return;
                int room = Height - y - S(12), row = room / names.Length;
                for (int i = 0; i < names.Length; i++)
                {
                    var line = new Rectangle(x, y + i*row, w, row);
                    int half = TextRenderer.MeasureText(g, names[i], Theme.Body, Size.Empty, Night.Line).Width + S(12);
                    TextRenderer.DrawText(g, names[i], Theme.Body, line, Theme.Dim, Night.Line);
                    TextRenderer.DrawText(g, values[i], Theme.Body, new Rectangle(x+half, line.Y, Math.Max(1,w-half), row),
                        i == warned ? Theme.Caution : Theme.Text, Night.Line | TextFormatFlags.Right);
                }
                return;
            }
            if (played.Count == 0)
            {
                y = Wrapped(g, L.T(kind == Shows.Time ? "La ciudad te espera" : "Aún sin estrenar"), Figures(14f), Theme.Text, x, y + S(4), w, S(54)) + S(6);
                Wrapped(g, L.T(kind == Shows.Time ? "Cada hora que juegues encenderá más luces." : "Aquí verás duración, FPS y tu mejor captura."),
                    Theme.Body, Theme.Dim, x, y, w, Height - y - S(12));
                return;
            }
            if (kind == Shows.Time)
            {
                y = Figure(g, Total(), x, y, w);
                y = Say(g, Under(), Theme.Body, played.Hours >= 100 ? Theme.AccentSoft : Theme.Dim, x, y + S(1), w);
                Days(g, new Rectangle(x, y + S(8), w, Height - y - S(20)));
                return;
            }
            Played last = played.Last;
            y = Figure(g, Span(last.Seconds), x, y, w);
            Say(g, When(last.Start.ToLocalTime(), DateTime.Now), Theme.Body, Theme.Dim, x, y + S(1), w);
            int foot = Height - S(16) - Theme.Small.Height, over = foot - Figures(12.5f).Height, col = last.Fps > 0 ? Math.Min(S(82), w/2) : 0;
            if (last.Fps > 0)
            {
                Say(g, last.Fps.ToString("0.0"), Figures(12.5f), Theme.Text, x, over, col);
                Say(g, L.T("FPS base"), Theme.Small, Theme.Dim, x, foot, col);
            }
            Say(g, last.Shots.ToString(), Figures(12.5f), Theme.Text, x+col, over, w-col);
            Say(g, last.Shots == 1 ? L.T("captura") : L.T("capturas"), Theme.Small, Theme.Dim, x+col, foot, w-col);
        }

        void Shot(Graphics g, Rectangle box)
        {
            var saved = g.Save();
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (GraphicsPath path = Theme.Round(box, S(12)))
            {
                if (shot == null)
                {
                    using (var fill = new LinearGradientBrush(box, Color.FromArgb(120,Theme.AccentPurple), Color.FromArgb(70,Theme.Violet), 60f)) g.FillPath(fill, path);
                    int edge = Math.Min(box.Width, box.Height) * 45/100;
                    Theme.Logo(g, new Rectangle(box.X + (box.Width-edge)/2, box.Y + (box.Height-edge)/2, edge, edge));
                }
                else
                    using (var brush = new TextureBrush(shot, WrapMode.Clamp))   // a brush, so that the corners are smooth
                    {
                        float k = Math.Max((float)box.Width/shot.Width, (float)box.Height/shot.Height);
                        g.InterpolationMode = InterpolationMode.HighQualityBilinear;
                        brush.TranslateTransform(box.X + (box.Width-shot.Width*k)*.55f, box.Y + (box.Height-shot.Height*k)*.5f);
                        brush.ScaleTransform(k,k);
                        g.FillPath(brush, path);
                    }
            }
            g.Restore(saved);
        }

        void Days(Graphics g, Rectangle r)
        {
            double[] week = played.Week(DateTime.Now);
            string letters = L.Code == "es" ? "DLMXJVS" : "SMTWTFS";
            double most = 1;
            foreach (double m in week) most = Math.Max(most, m);
            int gap = S(7), w = (r.Width - 6*gap)/7, text = Theme.Small.Height, room = r.Height - text - S(3);
            if (room < S(8) || w < S(6)) return;
            for (int i = 0; i < 7; i++)
            {
                int h = Math.Max(S(3), (int)(room*week[i]/most));
                var bar = new Rectangle(r.X + i*(w+gap), r.Y + room - h, w, h);
                if (i < 6) Theme.FillRound(g, bar, S(3), Color.FromArgb(46,255,255,255), Color.Empty);
                else
                {
                    var was = g.SmoothingMode;
                    g.SmoothingMode = SmoothingMode.AntiAlias;
                    using (GraphicsPath p = Theme.Round(bar, S(3)))
                    using (var fill = new LinearGradientBrush(Rectangle.Inflate(bar,1,1), Theme.Accent, Theme.AccentPurple, 90f)) g.FillPath(fill, p);
                    g.SmoothingMode = was;
                }
                string day = letters[(int)DateTime.Now.AddDays(i-6).DayOfWeek].ToString();
                TextRenderer.DrawText(g, day, Theme.Small, new Rectangle(bar.X, r.Bottom-text, w, text), i == 6 ? Theme.Text : Theme.Faint, Night.Line | TextFormatFlags.HorizontalCenter);
            }
        }

        // A screenshot no larger than the card needs; null if it cannot be read.
        public static Image Small(string path, int height)
        {
            if (path == null) return null;
            try
            {
                using (var f = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (Image full = Image.FromStream(f, false, false))
                {
                    int h = Math.Min(height, full.Height), w = Math.Max(1, full.Width*h/full.Height);
                    var b = new Bitmap(w, h, System.Drawing.Imaging.PixelFormat.Format32bppPArgb);
                    using (Graphics g = Graphics.FromImage(b)) { g.InterpolationMode = InterpolationMode.HighQualityBicubic; g.DrawImage(full, 0, 0, w, h); }
                    return b;
                }
            }
            catch (Exception ex)
            {
                if (ex is IOException || ex is UnauthorizedAccessException || ex is ArgumentException || ex is OutOfMemoryException) return null;
                throw;
            }
        }
    }
}
