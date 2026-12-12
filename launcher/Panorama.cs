// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace Larp
{
    sealed class Panorama : Panel
    {
        Bitmap cached;
        public Panorama() { DoubleBuffered = true; BackColor = Theme.Back; }
        public void Release() { if (cached != null) { cached.Dispose(); cached = null; } }
        protected override void OnSizeChanged(EventArgs e) { Release(); base.OnSizeChanged(e); }
        protected override void Dispose(bool disposing) { if (disposing) Release(); base.Dispose(disposing); }
        protected override void OnPaintBackground(PaintEventArgs e) { PaintAt(e.Graphics, Point.Empty); }
        public void PaintAt(Graphics target, Point offset)
        {
            Form f = FindForm();
            if (Width < 2 || Height < 2 || !Visible || SystemInformation.HighContrast ||
                (f != null && f.WindowState == FormWindowState.Minimized)) { target.Clear(Theme.Back); return; }
            if (cached == null)
            {
                Image art = Theme.Backdrop();
                if (art == null) { target.Clear(Theme.Back); return; }
                cached = new Bitmap(Width,Height,System.Drawing.Imaging.PixelFormat.Format32bppPArgb);
                using (Graphics g = Graphics.FromImage(cached))
                {
                    g.Clear(Theme.Back);
                    g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                    double scale = Math.Max((double)Width/art.Width,(double)Height/art.Height);
                    int h = (int)Math.Ceiling(art.Height*scale);
                    g.DrawImage(art,0,(Height-h)/2,(int)Math.Ceiling(art.Width*scale),h);
                    using (var brush = new LinearGradientBrush(ClientRectangle,Theme.Back,Color.Transparent,0f))
                    {
                        brush.InterpolationColors = new ColorBlend { Colors = new[] { Theme.Back,Color.FromArgb(218,Theme.Back),Color.FromArgb(12,Theme.Back) }, Positions = new[] {0f,.32f,1f} };
                        g.FillRectangle(brush,ClientRectangle);
                    }
                    int y = Height * 4/5;
                    using (var pen = new Pen(Color.FromArgb(150,Theme.AccentSoft)))
                        g.DrawLine(pen,Width*2/3,y,Width-Theme.S(25),y);
                    TextRenderer.DrawText(g,"✦",Theme.Head,new Point(Width*4/5,y-Theme.S(15)),Theme.Text);
                }
            }
            target.DrawImageUnscaled(cached,-offset.X,-offset.Y);
        }
    }
}
