// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Text.RegularExpressions;
using System.Windows.Forms;

namespace Larp
{
    // The launcher's neon type, as the window's wordmark draws it: words as paths filled white to silver over a
    // soft pink glow, and the parts of a line split by small neon diamonds.
    static class Neon
    {
        static readonly Regex Dot = new Regex(@"\s+·\s+");

        // The parts of a line written "a · b · c" (any spaces around the dot).
        public static string[] Parts(string line)
        {
            return string.IsNullOrEmpty(line) ? new string[0] : Dot.Split(line.Trim());
        }

        // `text` filled white to silver (with the accent's glow when `glow`), its top-left at (x, y), no wider
        // than `room` (the type shrinks to fit). Returns its width.
        public static float Title(Graphics g, string text, Font font, float x, float y, float room, bool glow)
        {
            return Draw(g, text, font, x, y, room, glow, false);
        }

        // As Title, the words centred on cy.
        public static float TitleAt(Graphics g, string text, Font font, float x, float cy, float room, bool glow)
        {
            return Draw(g, text, font, x, cy, room, glow, true);
        }

        // After a title: a small diamond and a neon line that fades out to the right, from `from` to `to`.
        public static void Rule(Graphics g, float from, float to, float y)
        {
            if (SystemInformation.HighContrast || to - from < Theme.S(24)) return;
            SmoothingMode was = g.SmoothingMode;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Diamond(g, Theme.Accent, from + Theme.S(3), y, Theme.S(5));
            float start = from + Theme.S(9);
            using (LinearGradientBrush b = new LinearGradientBrush(new RectangleF(start, y - 1, to - start, 2),
                Color.FromArgb(150, Theme.Accent), Color.FromArgb(0, Theme.AccentPurple), 0f))
                g.FillRectangle(b, start, y, to - start, 1);
            g.SmoothingMode = was;
        }

        static float Draw(Graphics g, string text, Font font, float x, float y, float room, bool glow, bool centre)
        {
            if (string.IsNullOrEmpty(text) || room < 1) return 0;
            float em = font.SizeInPoints * g.DpiY / 72f;
            using (GraphicsPath path = new GraphicsPath())
            {
                path.AddString(text, font.FontFamily, (int)font.Style, em, PointF.Empty, StringFormat.GenericTypographic);
                RectangleF box = path.GetBounds();
                if (box.Width <= 0) return 0;
                float k = Math.Min(1f, room / box.Width);
                float top = centre ? y - box.Height * k / 2 : y + (1 - k) * box.Height / 2;
                using (Matrix m = new Matrix(k, 0, 0, k, x - box.X * k, top - box.Y * k))
                    path.Transform(m);
                box = path.GetBounds();
                bool plain = SystemInformation.HighContrast;
                if (glow && !plain)
                    foreach (int w in new int[] { 7, 3 })
                        using (Pen pen = new Pen(Color.FromArgb(w == 7 ? 22 : 38, Theme.Accent), Theme.S(w)))
                        {
                            pen.LineJoin = LineJoin.Round;
                            g.DrawPath(pen, path);
                        }
                using (Brush fill = plain ? (Brush)new SolidBrush(Theme.Text) :
                    new LinearGradientBrush(new RectangleF(box.X, box.Y - 1, Math.Max(1, box.Width), box.Height + 2),
                        Color.White, Color.FromArgb(191, 196, 221), 90f))
                    g.FillPath(fill, path);
                return box.Width;
            }
        }

        // A small four-pointed diamond centred on (cx, cy), `d` across.
        public static void Diamond(Graphics g, Color ink, float cx, float cy, float d)
        {
            using (SolidBrush b = new SolidBrush(ink))
                g.FillPolygon(b, new PointF[] { new PointF(cx, cy - d / 2), new PointF(cx + d / 2, cy), new PointF(cx, cy + d / 2), new PointF(cx - d / 2, cy) });
        }

        // The parts of `line` from x, centred on cy, with neon diamonds between them; parts past `right` are
        // left out (the last shown ends with an ellipsis if it is cut).
        public static void Line(Graphics g, string line, Font font, Color ink, Color diamond, float x, float cy, float right)
        {
            string[] parts = Parts(line);
            for (int i = 0; i < parts.Length && x < right; i++)
            {
                Size size = TextRenderer.MeasureText(g, parts[i], font, new Size(4000, 400), TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix);
                int w = (int)Math.Min(size.Width, right - x);
                TextRenderer.DrawText(g, parts[i], font, new Rectangle((int)x, (int)(cy - size.Height / 2f), Math.Max(1, w), size.Height), ink,
                    TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix | TextFormatFlags.SingleLine | TextFormatFlags.EndEllipsis);
                x += w;
                if (i == parts.Length - 1) break;
                float d = Theme.S(5);
                Diamond(g, diamond, x + Theme.S(9), cy, d);
                x += Theme.S(18);
            }
        }
    }

    // A label in the neon type (a help card's heading): plain text in high contrast.
    sealed class NeonLabel : Label
    {
        protected override void OnPaint(PaintEventArgs e)
        {
            if (SystemInformation.HighContrast) { base.OnPaint(e); return; }
            SmoothingMode was = e.Graphics.SmoothingMode;
            e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
            Neon.TitleAt(e.Graphics, Text, Font, 1, Height / 2f, Width - 2, false);
            e.Graphics.SmoothingMode = was;
        }
    }

    // Home's headline (`title`: the state in spaced capitals over the words in the neon type) or the line under
    // it (its parts split by neon diamonds). Text is read by screen readers as it is.
    sealed class HeroText : Control
    {
        readonly bool title;
        string kicker = "";
        Color tone = Theme.Good;

        public HeroText(bool title)
        {
            this.title = title;
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                ControlStyles.ResizeRedraw | ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
            TabStop = false;
            AccessibleRole = AccessibleRole.StaticText;
        }

        // The state over the headline ("ALL SET") and its colour.
        public void Kicker(string state, Color ink)
        {
            if (state == kicker && ink == tone) return;
            kicker = state ?? "";
            tone = ink;
            AccessibleDescription = kicker;
            Invalidate();
        }

        protected override void OnTextChanged(EventArgs e) { AccessibleName = Text; Invalidate(); base.OnTextChanged(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            Theme.PaintBehind(g, this);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
            float s = Theme.S(1);
            if (!title)
            {
                Neon.Line(g, Text, Theme.Lead, Theme.Mix(Theme.Text, Theme.Dim, 0.25), Theme.Accent, 2 * s, Height / 2f, Width - s);
                return;
            }
            // The kicker: a glowing diamond and the state in spaced capitals, in the state's colour.
            float cy = 9 * s;
            Color ink = SystemInformation.HighContrast ? Theme.Text : tone;
            if (!SystemInformation.HighContrast)
                using (SolidBrush halo = new SolidBrush(Color.FromArgb(48, ink)))
                    g.FillEllipse(halo, 2 * s, cy - 6 * s, 12 * s, 12 * s);
            Neon.Diamond(g, ink, 8 * s, cy, 8 * s);
            // (The brand is the window's wordmark: the kicker names only the state.)
            if (kicker.Length > 0)
            {
                string state = Theme.Spaced(kicker.ToUpperInvariant());
                Size ks = TextRenderer.MeasureText(g, state, Theme.Tag, new Size(4000, 400), TextFormatFlags.NoPadding);
                TextRenderer.DrawText(g, state, Theme.Tag, new Point((int)(20 * s), (int)(cy - ks.Height / 2f)), ink, TextFormatFlags.NoPadding);
            }
            Neon.Title(g, Text, Theme.Display, 3 * s, 29 * s, Width - 10 * s, true);
        }
    }
}
