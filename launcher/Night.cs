// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace Larp
{
    // Owned by one ScaledForm. Both layers sample the exact same crop.
    // No desktop capture, DWM blur, timer or cross-window bitmap ownership.
    sealed partial class Night : IDisposable
    {
        internal static bool Solid, Paused;
        [DllImport("user32.dll", EntryPoint="SystemParametersInfoW")]
        static extern bool SystemParametersInfo(uint action, uint param, out int value, uint flags);
        internal static bool RequiresSolid
        {
            get
            {
                int disabled;
                return SystemInformation.HighContrast ||
                    (SystemParametersInfo(0x1040,0,out disabled,0) && disabled != 0);
            }
        }
        internal static bool Motion
        {
            get
            {
                int value;
                return !Paused && !SystemInformation.HighContrast &&
                    SystemParametersInfo(0x1042, 0, out value, 0) && value != 0;
            }
        }
        internal static int Margin(int width) { return (int)Math.Round(width * .053); }
        internal static int Left(int width) { return (int)Math.Round(width * .073); }

        internal static Rectangle Cover(Size image, Size area)
        {
            if (image.Width <= 0 || image.Height <= 0 || area.Width <= 0 || area.Height <= 0) return Rectangle.Empty;
            double k = Math.Max((double)area.Width / image.Width, (double)area.Height / image.Height);
            int w = (int)Math.Ceiling(image.Width*k), h = (int)Math.Ceiling(image.Height*k);
            return new Rectangle((int)Math.Round((area.Width-w)*.53), (area.Height-h)/2, w, h);
        }

        Bitmap scene, frost;
        Size size;
        float dpi;
        bool failed, opaque;
        internal bool Dragging;
        public void Dispose()
        {
            if (scene != null) scene.Dispose();
            if (frost != null) frost.Dispose();
            scene = frost = null;
            ReleaseLayers();
            failed = false;
        }
        static Bitmap Layer(int w, int h)
        {
            return new Bitmap(Math.Max(1,w), Math.Max(1,h), PixelFormat.Format32bppPArgb);
        }

        static void Landscape(Graphics g, Rectangle r, bool quick)
        {
            using (var fill = new SolidBrush(Theme.Back)) g.FillRectangle(fill,r);
            Image art = Theme.Backdrop();
            if (art != null)
            {
                g.InterpolationMode = quick ? InterpolationMode.Bilinear : InterpolationMode.HighQualityBicubic;
                g.DrawImage(art, Cover(art.Size, r.Size));
            }
            using (var shadow = new LinearGradientBrush(r, Color.FromArgb(196,10,10,22), Color.Transparent, 0f))
            {
                shadow.InterpolationColors = new ColorBlend {
                    Colors = new[] { Color.FromArgb(196,10,10,22), Color.FromArgb(122,10,10,22), Color.FromArgb(0,10,10,22), Color.FromArgb(0,10,10,22) },
                    Positions = new[] { 0f, .34f, .74f, 1f } };
                // Extend the transparent stop to the edge (GDI+ requires a final position of 1).
                g.FillRectangle(shadow,r);
            }
            using (var veil = new LinearGradientBrush(r, Theme.Back, Theme.Back, 90f))
            {
                veil.InterpolationColors = new ColorBlend {
                    Colors = new[] { Color.FromArgb(173,11,11,24), Color.FromArgb(0,11,11,24),
                        Color.FromArgb(0,8,8,20), Color.FromArgb(202,8,8,20) },
                    Positions = new[] { 0f, .23f, .46f, 1f } };
                g.FillRectangle(veil,r);
            }
        }

        void Prepare(Size target, bool glass)
        {
            if (size != target || dpi != Scaling.Dpi || opaque != Solid)
            {
                Dispose();
                size = target;
                dpi = Scaling.Dpi;
                opaque = Solid;
            }
            if (failed || target.Width < 2 || target.Height < 2) return;
            if (scene == null)
            {
                // Bound persistent memory even on a very large desktop.
                double k = Math.Min(1.0, 3840.0 / Math.Max(target.Width, target.Height));
                int w = (int)(target.Width*k), h = (int)(target.Height*k);
                if (!Compose(w,h)) scene = Layer(w,h);
                if (still == null) using (var g = Graphics.FromImage(scene)) Landscape(g, new Rectangle(Point.Empty,scene.Size), false);
            }
            if (!glass || frost != null) return;
            int step = Math.Max(12,Theme.S(22));
            using (Bitmap low = Layer(size.Width/step,size.Height/step))
            {
                using (Graphics g = Graphics.FromImage(low))
                {
                    g.InterpolationMode = InterpolationMode.HighQualityBilinear;
                    g.DrawImage(scene, new Rectangle(Point.Empty,low.Size));
                }
                frost = Layer(scene.Width/4,scene.Height/4);
                using (Graphics g = Graphics.FromImage(frost))
                {
                    g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                    var box = new Rectangle(Point.Empty, frost.Size);
                    g.DrawImage(low, box);
                    using (var wash = new SolidBrush(Color.FromArgb(162,21,19,35))) g.FillRectangle(wash,box);
                }
            }
        }

        internal void Draw(Graphics g, Form form, Point offset, bool glass)
        {
            Size target = form.ClientSize;
            Color fallback = glass ? Theme.Surface : Theme.Back;
            var saved = g.Save();
            try
            {
                g.TranslateTransform(-offset.X,-offset.Y);
                Rectangle area = new Rectangle(Point.Empty,target);
                if (target.Width < 2 || target.Height < 2 || SystemInformation.HighContrast ||
                    (glass && (Solid || RequiresSolid)) || form.WindowState == FormWindowState.Minimized || !form.Visible)
                {
                    using (var fill = new SolidBrush(fallback)) g.FillRectangle(fill,area);
                    return;
                }
                if (Dragging)
                {
                    if (!glass) Landscape(g,area,true);
                    else using (var fill = new SolidBrush(fallback)) g.FillRectangle(fill,area);
                    return;
                }
                Prepare(target,glass);
                Bitmap b = glass ? frost : scene;
                if (b == null) { using (var fill = new SolidBrush(fallback)) g.FillRectangle(fill,area); return; }
                Rectangle part = Rectangle.Intersect(Rectangle.Ceiling(g.VisibleClipBounds),area);
                if (part.IsEmpty || part.Width <= 0 || part.Height <= 0) return;
                float x = (float)b.Width/target.Width, y = (float)b.Height/target.Height;
                if (!glass && Copy(g,part,target)) return;
                if (b.Size == target)
                {
                    // Pixel for pixel, with nothing under it: a moving frame only costs its copy.
                    g.InterpolationMode = InterpolationMode.NearestNeighbor;
                    g.CompositingMode = CompositingMode.SourceCopy;
                    g.DrawImage(b, part, part, GraphicsUnit.Pixel);
                    return;
                }
                g.InterpolationMode = InterpolationMode.Bilinear;
                g.DrawImage(b, (RectangleF)part, new RectangleF(part.X*x, part.Y*y, part.Width*x, part.Height*y), GraphicsUnit.Pixel);
            }
            catch (Exception ex)
            {
                if (!(ex is ArgumentException || ex is OutOfMemoryException || ex is ExternalException)) throw;
                Dispose();
                failed = true;
                using (var fill = new SolidBrush(fallback)) g.FillRectangle(fill,new Rectangle(Point.Empty,target));
            }
            finally { g.Restore(saved); }
        }

        internal static void Glass(Graphics g, Control control, Rectangle box, int radius)
        {
            if (box.Width < 3 || box.Height < 3) return;
            var form = control.FindForm() as ScaledForm;
            if (form == null || Solid || RequiresSolid)
            {
                Theme.FillRound(g,box,radius,Theme.Surface,Theme.Border);
                return;
            }
            var saved = g.Save();
            using (GraphicsPath path = Theme.Round(box,radius))
            {
                g.SetClip(path, CombineMode.Intersect);
                form.City.Draw(g,form,Theme.OffsetInForm(control,form),true);
            }
            g.Restore(saved);
            // A light from the upper left: over the glass, and along its edge.
            SmoothingMode was = g.SmoothingMode;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using (GraphicsPath path = Theme.Round(box,radius))
            using (var sheen = new LinearGradientBrush(Rectangle.Inflate(box,1,1),Color.FromArgb(24,255,236,226),Color.FromArgb(0,255,255,255),55f))
            using (var edge = new LinearGradientBrush(Rectangle.Inflate(box,1,1),Color.FromArgb(104,255,228,214),Color.FromArgb(26,255,255,255),55f))
            using (var rim = new Pen(edge))
            {
                sheen.Blend = new Blend { Factors = new[] { 0f, 1f, 1f }, Positions = new[] { 0f, .5f, 1f } };
                if (control is HomeCard) g.FillPath(sheen,path);   // elsewhere labels repaint the plain glass
                g.DrawPath(rim,path);
            }
            g.SmoothingMode = was;
        }

        internal const TextFormatFlags Line = TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix |
            TextFormatFlags.SingleLine | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis;
        internal static void Brand(Graphics g, Rectangle box)
        {
            int edge = Math.Min(box.Width, box.Height);
            Theme.Logo(g,new Rectangle(box.X,box.Y,edge,edge));
            box.X += edge + Theme.S(12);
            box.Width -= edge + Theme.S(12);
            if (box.Width > 0) TextRenderer.DrawText(g,"V E S P E R A",Theme.Strong,box,Theme.Text,Line);
        }
    }
}
