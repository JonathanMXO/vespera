// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace Larp
{
    sealed class Panorama : Panel
    {
        Bitmap cached;
        // The banner's slow motion: light drifting on the water and a glint along the horizon. It runs only
        // while Home is seen in the window the player is using (Moves); nothing runs while a game starts or
        // plays, and the still picture is the one without motion.
        readonly Timer clock = new Timer();
        readonly Stopwatch since = Stopwatch.StartNew();
        public const int FrameMs = 100;   // 10 frames a second: the motion is slow
        // With no mouse or key for a minute the banner holds still and the clock only looks, once a
        // second, for the player's return.
        public const int RestMs = 60000, LookMs = 1000;
        public const double Travel = 6, Cycle = 9;   // the glint crosses in 6 s, then rests 3 s
        bool resting;
        public bool Moving { get { return clock.Enabled && !resting; } }

        public Panorama()
        {
            DoubleBuffered = true; BackColor = Theme.Back;
            clock.Interval = FrameMs;
            // Each frame checks its window is still the one in use: a dialog opened over it (Advanced,
            // Controls) does not always tell the window, by Deactivate, before it shows.
            clock.Tick += delegate
            {
                Form owner = FindForm();
                if (Visible && owner != null && Form.ActiveForm == owner) Tick(); else Stop();
            };
        }
        public void Release() { if (cached != null) { cached.Dispose(); cached = null; } }
        protected override void OnSizeChanged(EventArgs e) { Release(); base.OnSizeChanged(e); }
        protected override void Dispose(bool disposing) { if (disposing) { clock.Dispose(); Release(); } base.Dispose(disposing); }
        protected override void OnVisibleChanged(EventArgs e) { base.OnVisibleChanged(e); if (!Visible) Stop(); }
        protected override void OnPaintBackground(PaintEventArgs e)
        {
            PaintAt(e.Graphics, Point.Empty);
            if (Moving && cached != null) DrawMotion(e.Graphics, since.Elapsed.TotalSeconds);
        }

        [DllImport("user32.dll", EntryPoint="SystemParametersInfoW")]
        static extern bool QueryMotion(uint action, uint param, out int value, uint flags);

        // Whether the banner moves: Home shown, not minimized, the active window, no game starting or
        // running, Windows' animations on and no high contrast.
        public static bool Moves(bool shown, bool minimized, bool active, bool home, bool busy, bool motion, bool contrast)
        {
            return shown && !minimized && active && home && !busy && motion && !contrast;
        }

        public void Animate(bool shown, bool minimized, bool active, bool home, bool busy)
        {
            int enabled;
            bool motion = QueryMotion(0x1042, 0, out enabled, 0) && enabled != 0;   // SPI_GETCLIENTAREAANIMATION
            bool on = Visible && Width > 1 && Height > 1 &&
                Moves(shown, minimized, active, home, busy, motion, SystemInformation.HighContrast);
            if (on == clock.Enabled) return;
            if (on) Wake();
            clock.Enabled = on;
            InvalidateMotion();   // the first frame, or back to the still picture
        }

        void Stop() { if (clock.Enabled) { clock.Stop(); Wake(); InvalidateMotion(); } }

        [StructLayout(LayoutKind.Sequential)]
        struct LastInput { public uint Size, Time; }
        [DllImport("user32.dll")]
        static extern bool GetLastInputInfo(ref LastInput info);

        // Whether the banner rests: no mouse or key for RestMs.
        public static bool Rests(uint idleMs) { return idleMs >= RestMs; }

        static uint Idle()
        {
            LastInput info = new LastInput();
            info.Size = (uint)Marshal.SizeOf(typeof(LastInput));
            if (!GetLastInputInfo(ref info)) return 0;
            return unchecked((uint)Environment.TickCount - info.Time);
        }

        void Tick()
        {
            bool rest = Rests(Idle());
            if (rest != resting)
            {
                resting = rest;
                clock.Interval = rest ? LookMs : FrameMs;
                InvalidateMotion();   // to the still picture, or the first frame back
                return;
            }
            if (!resting) InvalidateMotion();
        }

        void Wake() { resting = false; clock.Interval = FrameMs; }

        // Where the glint is along the horizon at `seconds`, 0 to 1 eased, or -1 while it rests.
        public static double Glint(double seconds)
        {
            double t = seconds % Cycle;
            if (t < 0 || t >= Travel) return -1;
            return (1 - Math.Cos(Math.PI * t / Travel)) / 2;
        }

        Rectangle Water() { int x = Width * 23 / 50; return new Rectangle(x, Height * 8 / 25, Width * 39 / 50 - x, Height * 5 / 25); }
        Rectangle Horizon()
        {
            int y = Height * 4 / 5, r = Theme.S(14), x = Width * 2 / 3 - r;
            return new Rectangle(x, y - r, Width - Theme.S(25) + r - x, 2 * r);
        }
        void InvalidateMotion()
        {
            if (Width < 2 || Height < 2) return;
            Invalidate(Water());
            // The horizon only while the glint runs, and once after it to clear it.
            double t = since.Elapsed.TotalSeconds;
            if (!Moving || Glint(t) >= 0 || Glint(t - 0.2) >= 0) Invalidate(Horizon());
        }

        // Five soft streaks of light drift and breathe on the water; a glint with a short tail runs along the
        // horizon line. Kept off the heading and buttons, which paint the still picture behind them.
        void DrawMotion(Graphics g, double t)
        {
            GraphicsState saved = g.Save();
            foreach (Control c in Controls) if (c.Visible) g.ExcludeClip(c.Bounds);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Rectangle water = Water();
            Color aqua = Color.FromArgb(119, 225, 219);
            for (int i = 0; i < 5; i++)
            {
                double drift = Math.Sin(t * (0.21 + 0.05 * i) + i * 1.7);
                float w = water.Width * (0.16f + 0.05f * (i % 3));
                float x = water.X + (float)((0.12 + 0.17 * i + 0.06 * drift) * (water.Width - w));
                float y = water.Y + water.Height * (0.15f + 0.17f * i) + (float)(Math.Sin(t * 0.5 + i) * Theme.S(1));
                int alpha = (int)(40 + 75 * (0.5 + 0.5 * Math.Sin(t * (0.6 + 0.11 * i) + i * 2.3)));
                RectangleF streak = new RectangleF(x, y, w, Math.Max(2f, Theme.S(2) * 1.25f));
                using (var brush = new LinearGradientBrush(new RectangleF(x - 1, y, w + 2, streak.Height), Color.Transparent, Color.Transparent, 0f))
                {
                    Color light = Color.FromArgb(alpha, i % 2 == 0 ? Theme.AccentSoft : aqua);
                    brush.InterpolationColors = new ColorBlend { Colors = new[] { Color.FromArgb(0, light), light, Color.FromArgb(0, light) }, Positions = new[] { 0f, .5f, 1f } };
                    g.FillEllipse(brush, streak);
                }
            }
            double at = Glint(t);
            if (at >= 0)
            {
                int y = Height * 4 / 5;
                float from = Width * 2 / 3f, to = Width - Theme.S(25);
                float x = (float)(from + (to - from) * at);
                int fade = (int)(255 * Math.Sin(Math.PI * at));
                float tail = Math.Min(Theme.S(48), x - from);
                if (tail > 1)
                    using (var brush = new LinearGradientBrush(new RectangleF(x - tail, y - 1, tail, 3), Color.FromArgb(0, Theme.AccentSoft), Color.FromArgb(fade * 3 / 4, Theme.AccentSoft), 0f))
                        g.FillRectangle(brush, x - tail, y - 1, tail, 2);
                float r = Theme.S(6);
                using (var glow = new GraphicsPath())
                {
                    glow.AddEllipse(x - r, y - r, 2 * r, 2 * r);
                    using (var brush = new PathGradientBrush(glow))
                    {
                        brush.CenterColor = Color.FromArgb(fade, Color.White);
                        brush.SurroundColors = new[] { Color.FromArgb(0, Theme.AccentSoft) };
                        g.FillPath(brush, glow);
                    }
                }
            }
            g.Restore(saved);
        }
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
