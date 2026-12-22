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
        // The evening's slow motion: the water, the palms, the lights (Night.Step). It runs only while Home is seen
        // in the window the player is using (Moves); nothing runs while a game starts or plays, and the picture
        // rests where it was.
        readonly Timer clock = new Timer();
        readonly Stopwatch since = Stopwatch.StartNew();
        public const int FrameMs = 50;   // 20 frames a second: the motion is slow
        // With no mouse or key for a minute the banner holds still and the clock only looks, once a
        // second, for the player's return.
        public const int RestMs = 60000, LookMs = 1000;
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
        public void Release() { Stop(); }
        protected override void OnSizeChanged(EventArgs e) { base.OnSizeChanged(e); Invalidate(); }
        protected override void Dispose(bool disposing) { if (disposing) { Release(); clock.Dispose(); } base.Dispose(disposing); }
        protected override void OnVisibleChanged(EventArgs e) { base.OnVisibleChanged(e); if (!Visible) Stop(); }
        protected override void OnPaintBackground(PaintEventArgs e)
        {
            PaintAt(e.Graphics, Point.Empty);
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
            bool motion = !Night.Paused && QueryMotion(0x1042, 0, out enabled, 0) && enabled != 0;   // SPI_GETCLIENTAREAANIMATION
            bool on = Visible && Width > 1 && Height > 1 &&
                Moves(shown, minimized, active, home, busy, motion, SystemInformation.HighContrast);
            if (on == clock.Enabled) return;
            if (on) Wake();
            clock.Enabled = on;
        }

        void Stop() { if (clock.Enabled) { clock.Stop(); Wake(); } }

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
                return;
            }
            if (!resting) Step(since.Elapsed.TotalSeconds);
        }

        // One frame: the window's picture moved on, and only what moves in it drawn again.
        internal bool Step(double t)
        {
            var form = FindForm() as ScaledForm;
            if (form == null || Night.RequiresSolid) return false;
            Point at = Theme.OffsetInForm(this,form);
            int bottom = Math.Min(form.ClientSize.Height, at.Y+Height);
            if (!form.City.Step(t,bottom)) return false;
            Rectangle own = new Rectangle(at,Size);
            using (var here = new Region(Rectangle.Empty))
            using (var above = new Region(Rectangle.Empty))
            {
                foreach (Rectangle r in form.City.Moving(form.ClientSize,bottom)) { here.Union(r); above.Union(r); }
                here.Intersect(own);
                here.Translate(-at.X,-at.Y);
                foreach (Control c in Controls) if (c.Visible) here.Exclude(c.Bounds);
                Invalidate(here,false);
                above.Exclude(own);
                foreach (Control c in form.Controls) if (c.Visible) above.Exclude(c.Bounds);
                form.Invalidate(above,false);
            }
            return true;
        }

        void Wake() { resting = false; clock.Interval = FrameMs; }

        public void PaintAt(Graphics target, Point offset)
        {
            Form f = FindForm();
            if (f == null) { target.Clear(Theme.Back); return; }
            Point origin = Theme.OffsetInForm(this,f);
            origin.Offset(offset);
            Theme.PaintFormBackdrop(target,f,origin);
        }
    }
}
