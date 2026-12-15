// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace Larp
{
    // The numbers describe configured limits and installed hardware. No polling.
    sealed class SummaryStrip : Control
    {
        readonly bool hardware;
        readonly string[] tags;
        readonly string[] fields = new string[6];
        int selected = -1;
        public Action<int> Jump;

        public SummaryStrip(bool pc)
        {
            hardware = pc;
            tags = pc ? new[] { "VRAM", "RAM", L.T("Hilos") } :
                new[] { L.T("Resolución"), L.T("FPS base"), L.T("Generación") };
            TabStop = !pc;
            BackColor = Theme.Surface;
            DoubleBuffered = true;
            SetStyle(ControlStyles.ResizeRedraw, true);
            AccessibleRole = pc ? AccessibleRole.StaticText : AccessibleRole.PushButton;
            if (!pc) Cursor = Cursors.Hand;
        }

        public void Set(string title, string sub, string left, string center, string right, string line)
        {
            fields[0] = left; fields[1] = center; fields[2] = right;
            fields[3] = sub; fields[4] = line; fields[5] = title;
            AccessibleName = title + ". " + sub + ". " + line;
            for (int i = 0; i < 3; i++) AccessibleName += ". " + tags[i] + " " + fields[i];
            Invalidate();
        }

        static int S(int n) { return Theme.S(n); }
        static Color Sky { get { return SystemInformation.HighContrast ? Theme.Text : Color.FromArgb(120,200,212); } }
        void LabelAt(Graphics g, string value, Font font, Color ink, int x, int y, int w, int h)
        {
            TextRenderer.DrawText(g, value ?? "", font, new Rectangle(x, S(y), Math.Max(1,w), S(h)), ink,
                TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.EndEllipsis |
                TextFormatFlags.NoPrefix | TextFormatFlags.NoPadding);
        }

        void Device(Graphics g)
        {
            var save = g.Save();
            g.SmoothingMode = SmoothingMode.AntiAlias;
            int sz = S(44);
            Theme.FillRound(g, new Rectangle(0, 0, sz, sz), S(10), Theme.Mix(Theme.Surface,Sky,0.08), Theme.Mix(Theme.Surface,Sky,0.45));
            g.ScaleTransform(sz/44f, sz/44f);
            using (var pen = new Pen(Sky, 1.5f))
            {
                g.DrawRectangle(pen, 8, 13, 28, 17);
                g.DrawLine(pen, 6, 10, 6, 33);
                g.DrawLine(pen, 12, 33, 24, 33);
                for (int x = 16; x <= 28; x += 12)
                {
                    g.DrawEllipse(pen, x-4, 17, 8, 8);
                    g.DrawLine(pen, x-1, 21, x+1, 21);
                }
            }
            g.Restore(save);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.Clear(BackColor);
            if (hardware)
            {
                Device(g);
                string gpu = fields[5] ?? "";
                Font model = TextRenderer.MeasureText(gpu,Theme.Head).Width < Width-S(58) ? Theme.Head : Theme.Strong;
                LabelAt(g,gpu,model,Theme.Text,S(55),-1,Width-S(56),26);
                LabelAt(g,"CPU",Theme.Caption,Sky,S(56),25,S(32),19);
                LabelAt(g,fields[3],Theme.Help,Theme.Dim,S(90),25,Width-S(93),19);
            }
            int y = hardware ? 52 : 4;
            int col = Width / 3;
            for (int i = 0; i < 3; i++)
            {
                int x = col*i;
                bool active = !hardware && i == selected;
                Color key = hardware ? Sky : Theme.AccentSoft;
                Rectangle box = new Rectangle(x,S(y), Math.Max(1,col-S(6)),S(57));
                Theme.FillRound(g, box, S(6), active ? Theme.Raised : Theme.Panel, active ? key : Theme.Border);
                // A neon strip down the tile's left edge, in its card's colour.
                if (!SystemInformation.HighContrast)
                {
                    Rectangle strip = new Rectangle(box.X + S(1), box.Y + S(11), Math.Max(2, S(2)), box.Height - S(22));
                    using (LinearGradientBrush b = new LinearGradientBrush(strip, key, Color.FromArgb(60, hardware ? key : Theme.AccentPurple), 90f))
                        g.FillRectangle(b, strip);
                }
                int offset = x + S(12);
                string number = fields[i] ?? "";
                // The unit after the figure in its card's colour: "GB" of memory, "×" of frame generation.
                string unit = hardware && number.EndsWith(" GB",StringComparison.Ordinal) ? "GB" : number.EndsWith("×",StringComparison.Ordinal) ? "×" : null;
                bool memory = unit != null;
                if (memory) number = number.Substring(0,number.Length-(unit == "GB" ? 3 : 1));
                // The figure in the neon type (as the window's name), shrunk to fit its tile.
                var was = g.SmoothingMode;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                int size = (int)Math.Ceiling(Neon.Title(g, number, Theme.Head, offset, S(y + 9), col - S(24) - (memory ? S(30) : 0), false));
                g.SmoothingMode = was;
                if (memory) LabelAt(g,unit,Theme.Strong,key,offset+size+S(unit == "GB" ? 5 : 3),y+5,col-size-S(18),25);
                if (hardware && i > 0)
                {
                    var mark = new Rectangle(offset,S(y+35),S(13),S(13));
                    if (i == 2) Theme.ChipMark(g, mark, key);
                    else using (Pen pen = new Pen(key,1))
                    {
                        g.DrawRectangle(pen, mark.X, mark.Y+S(2), mark.Width, S(8));
                        for (int n=1; n<4; n++) g.DrawLine(pen,mark.X+S(n*3),mark.Y+S(4),mark.X+S(n*3),mark.Y+S(8));
                    }
                    offset += S(19);
                }
                LabelAt(g, Theme.Spaced(tags[i].ToUpperInvariant()), Theme.Caption, key, offset,y+32,col-S(26),20);
            }
            if (hardware) Neon.Line(g,fields[4],Theme.Help,Sky,Theme.Accent,0,S(122),Width);
            else
            {
                Neon.Line(g,fields[3],Theme.Body,selected==3 ? Theme.AccentSoft : Theme.Text,Theme.Accent,S(4),S(82),Width-S(4));
                if (selected >= 4) g.FillRectangle(SystemBrushes.ControlDark,selected==4 ? 0 : Width/2,S(129),Width/2,1);
                string[] lines = (fields[4] ?? "").Split('\n');
                Detail(g,lines[0],selected==4,S(4),Width/2-S(10));
                if (lines.Length>1) Detail(g,lines[1],selected==5,Width/2,Width/2-S(4));
                if (Focused && selected>=3) ControlPaint.DrawFocusRectangle(g, new Rectangle(0,S(selected==3 ? 69 : 97),Width,S(28)));
            }
        }

        // "Texturas  −1 nivel": the name in spaced capitals in the accent, then the value.
        void Detail(Graphics g, string line, bool hot, int x, int w)
        {
            int cut = line.IndexOf("  ", StringComparison.Ordinal);
            if (cut <= 0) { LabelAt(g,line,Theme.Help,hot ? Theme.AccentSoft : Theme.Dim,x,97,w,26); return; }
            string name = Theme.Spaced(line.Substring(0,cut).ToUpperInvariant());
            int nw = TextRenderer.MeasureText(g,name,Theme.Caption,new Size(2000,200),TextFormatFlags.NoPadding).Width;
            LabelAt(g,name,Theme.Caption,hot ? Theme.AccentSoft : Theme.Mix(Theme.AccentSoft,Theme.Dim,0.45),x,97,Math.Min(nw,w),26);
            LabelAt(g,line.Substring(cut).Trim(),Theme.Help,hot ? Theme.AccentSoft : Theme.Text,x+nw+S(8),97,w-nw-S(8),26);
        }

        int At(Point p) { return p.Y < S(65) ? Math.Min(2, 3*p.X/Math.Max(1,Width)) : p.Y < S(96) ? 3 : p.X < Width/2 ? 4 : 5; }
        void Highlight(int n) { if (!hardware && n != selected) { selected = n; Invalidate(); } }
        protected override void OnMouseMove(MouseEventArgs e) { base.OnMouseMove(e); Highlight(At(e.Location)); }
        protected override void OnMouseLeave(EventArgs e) { base.OnMouseLeave(e); if (!Focused) Highlight(-1); }
        protected override void OnMouseClick(MouseEventArgs e)
        {
            base.OnMouseClick(e);
            if (e.Button == MouseButtons.Left && Jump != null) Jump(At(e.Location));
        }
        protected override void OnGotFocus(EventArgs e) { base.OnGotFocus(e); if (selected<0) Highlight(0); }
        protected override void OnLostFocus(EventArgs e) { base.OnLostFocus(e); Highlight(-1); }
        protected override bool ProcessCmdKey(ref Message m, Keys key)
        {
            if (Jump == null) return base.ProcessCmdKey(ref m,key);
            if (key == Keys.Right || key == Keys.Left) { Highlight((selected + (key == Keys.Right ? 1 : 5)) % 6); return true; }
            if (key == Keys.Enter || key == Keys.Space) { Jump(Math.Max(0,selected)); return true; }
            return base.ProcessCmdKey(ref m,key);
        }
    }
}
