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
        static Color Sky { get { return SystemInformation.HighContrast ? Theme.Text : Color.FromArgb(118,222,224); } }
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
                int offset = x + S(10);
                string number = fields[i] ?? "";
                bool memory = hardware && number.EndsWith(" GB",StringComparison.Ordinal);
                if (memory) number = number.Substring(0,number.Length-3);
                Font font = TextRenderer.MeasureText(number,Theme.Head).Width < col - S(18) ? Theme.Head : Theme.Strong;
                LabelAt(g, number, font, Theme.Text, offset,y+1,col-S(20),32);
                if (memory)
                {
                    int size=TextRenderer.MeasureText(g,number,font,new Size(2000,2000),TextFormatFlags.NoPadding).Width;
                    LabelAt(g,"GB",Theme.Strong,Sky,offset+size+S(4),y+6,col-size-S(18),25);
                }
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
                LabelAt(g, tags[i], Theme.Help, key, offset,y+31,col-S(24),20);
            }
            if (hardware) LabelAt(g,fields[4],Theme.Help,Sky,0,111,Width,23);
            else
            {
                LabelAt(g,fields[3],Theme.Body,selected==3 ? Theme.AccentSoft : Theme.Text,S(4),69,Width-S(4),27);
                if (selected >= 4) g.FillRectangle(SystemBrushes.ControlDark,selected==4 ? 0 : Width/2,S(129),Width/2,1);
                string[] lines = (fields[4] ?? "").Split('\n');
                LabelAt(g,lines[0],Theme.Help,selected==4 ? Theme.AccentSoft : Theme.Dim,S(4),97,Width/2-S(6),26);
                if (lines.Length>1) LabelAt(g,lines[1],Theme.Help,selected==5 ? Theme.AccentSoft : Theme.Dim,Width/2,97,Width/2,26);
                if (Focused && selected>=3) ControlPaint.DrawFocusRectangle(g, new Rectangle(0,S(selected==3 ? 69 : 97),Width,S(28)));
            }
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
