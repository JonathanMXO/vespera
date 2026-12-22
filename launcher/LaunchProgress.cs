// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Windows.Forms;

namespace Larp
{
    // One coordinate system for rendering, hit-testing and invalidation.
    struct WaitLayout
    {
        public Rectangle Brand, Card, Arc, Caption, Title, Detail, Rail, Log, Time, Hint;
        internal static WaitLayout For(Size area, float dpi)
        {
            var result = new WaitLayout();
            int w = area.Width, h = area.Height;
            if (w < 32 || h < 32) return result;
            double k = Math.Min(dpi/96.0,Math.Min(w/395.0,h/350.0));
            Func<int,int> px = n => Math.Max(1,(int)Math.Round(n*k));
            int x = Night.Left(w);
            int width = Math.Min(px(720),w-x*2);
            int pad = Math.Min(px(44),Math.Max(px(20),(int)(w*.031)));
            int height = px(188)+2*pad;
            int top = Math.Min(h-height,Math.Max(px(65),(h-height)/2-px(7)));
            int left = x+pad, right = x+width-pad;
            int size = px(40);
            result.Brand = new Rectangle(Night.Margin(w),Math.Min(px(32),(top-size)/2),px(175),size);
            result.Card = new Rectangle(x,top,width,height);
            int y = top+pad;
            result.Arc = new Rectangle(left,y,px(19),px(19));
            result.Caption = new Rectangle(left+px(31),y,right-left-px(31),px(20));
            result.Title = new Rectangle(left,y+px(30),right-left,px(56));
            result.Detail = new Rectangle(left,y+px(86),right-left,px(30));
            result.Rail = new Rectangle(left,y+px(136),right-left,px(5));
            int t = Math.Min(px(116),(right-left)/3);
            result.Time = new Rectangle(right-t,y+px(154),t,px(34));
            result.Log = new Rectangle(left,y+px(154),Math.Min(px(160),right-left-t-px(5)),px(34));
            int floor = result.Card.Bottom + px(20);
            if (h-floor >= px(29)) result.Hint = new Rectangle(x+px(6),floor,width-px(6),px(29));
            return result;
        }
    }

    sealed class LaunchProgress : Control
    {
        readonly Button showLog = Theme.Button(L.T("Ver registro"), false);
        public string LogPath;
        WaitLayout layout;
        Form owner;
        int elapsed = -1;
        bool animate;
        double phase;
        public LaunchProgress()
        {
            SetStyle(ControlStyles.UserPaint | ControlStyles.AllPaintingInWmPaint |
                ControlStyles.OptimizedDoubleBuffer | ControlStyles.ResizeRedraw | ControlStyles.Opaque, true);
            TabStop = false;
            AccessibleRole = AccessibleRole.Grouping;
            AccessibleName = L.T("Iniciando Vespera");
            showLog.Name = "WaitLog";
            showLog.Visible = false;
            showLog.Click += delegate {
                if (!File.Exists(LogPath)) return;
                try { System.Diagnostics.Process.Start("notepad.exe", "\"" + LogPath + "\""); }
                catch (Exception ex) { MessageBox.Show(this,ex.Message,AccessibleName); }
            };
            Controls.Add(showLog);
        }
        internal static string Waiting(double seconds)
        {
            return L.F("Esperando la ventana del juego · {0} s",(int)Math.Max(0,seconds));
        }
        internal static bool OffersLog(double seconds, bool exists) { return seconds >= 8 && exists; }
        internal static string Clock(int seconds)
        {
            return (seconds/60).ToString("00")+":"+(seconds%60).ToString("00");
        }

        void Observe(Form next)
        {
            if (owner == next) return;
            if (owner != null)
            {
                owner.Resize -= Changed;
                owner.LocationChanged -= Changed;
                owner.Activated -= Activation;
                owner.Deactivate -= Activation;
                owner.SystemColorsChanged -= Changed;
            }
            owner = next;
            if (owner == null) return;
            owner.Resize += Changed;
            owner.LocationChanged += Changed;
            owner.Activated += Activation;
            owner.Deactivate += Activation;
            owner.SystemColorsChanged += Changed;
        }
        void Activation(object sender, EventArgs e) { animate = false; Invalidate(layout.Card); }
        void Changed(object sender, EventArgs e) { Reflow(); }
        protected override void OnParentChanged(EventArgs e)
        {
            base.OnParentChanged(e);
            Observe(FindForm());
            Reflow();
        }
        protected override void OnVisibleChanged(EventArgs e)
        {
            base.OnVisibleChanged(e);
            animate = false;
            Observe(Visible ? FindForm() : null);
            Reflow();
        }
        protected override void OnSizeChanged(EventArgs e) { base.OnSizeChanged(e); Reflow(); }
        protected override void OnLocationChanged(EventArgs e) { base.OnLocationChanged(e); Reflow(); }
        protected override void WndProc(ref Message m)
        {
            base.WndProc(ref m);
            if (m.Msg == 0x02e3 || m.Msg == 0x007e) Reflow(); // DPI after parent, display change
        }
        protected override void Dispose(bool disposing)
        {
            if (disposing) Observe(null);
            base.Dispose(disposing);
        }
        internal void Reflow()
        {
            if (IsDisposed || Disposing || showLog == null) return;
            layout = WaitLayout.For(ClientSize,Scaling.Dpi);
            showLog.Bounds = layout.Log;
            var form = FindForm() as ScaledForm;
            if (form != null) form.City.Dispose();
            Invalidate(true);
        }

        // Driven by the existing window poll. No animation clock survives the wait.
        public void Advance(double seconds)
        {
            if (seconds <= 0) { elapsed = -1; showLog.Visible = false; Reflow(); }
            int current = (int)Math.Max(0,seconds);
            if (current != elapsed)
            {
                elapsed = current;
                showLog.Visible = OffersLog(seconds, seconds >= 8 && File.Exists(LogPath));
                AccessibleDescription = Waiting(seconds);
                Invalidate(layout.Time);
            }
            bool active = Visible && owner != null && owner.WindowState != FormWindowState.Minimized &&
                Form.ActiveForm == owner && Night.Motion;
            phase = seconds % 2.8 / 2.8;
            if (active || animate)
            {
                Invalidate(Rectangle.Inflate(layout.Arc,Theme.S(3),Theme.S(3)));
                Invalidate(Rectangle.Inflate(layout.Rail,2,2));
            }
            animate = active;
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            if (owner == null || layout.Card.IsEmpty) { g.Clear(Theme.Back); return; }
            Theme.PaintFormBackdrop(g,owner,Theme.OffsetInForm(this,owner));
            bool high = SystemInformation.HighContrast;
            if (!high) using (var dim = new SolidBrush(Color.FromArgb(30,10,9,22))) g.FillRectangle(dim,e.ClipRectangle);
            if (e.ClipRectangle.IntersectsWith(layout.Brand)) Night.Brand(g,layout.Brand);
            if (e.ClipRectangle.IntersectsWith(layout.Hint))
                TextRenderer.DrawText(g,L.T("F10 · Ajustes de Vespera durante la partida"),Theme.Body,layout.Hint,Theme.Text,Night.Line);
            if (!e.ClipRectangle.IntersectsWith(layout.Card)) return;
            Night.Glass(g,this,layout.Card,Theme.S(24));
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Rectangle r = layout.Card;
            if (!high) using (var light = new LinearGradientBrush(r,Theme.Accent,Color.Transparent,0f))
                g.FillRectangle(light,r.Left+r.Width/20,r.Top,r.Width*3/4,1);
            using (var p = new Pen(Theme.Border,Math.Max(1,Theme.S(2)))) g.DrawEllipse(p,layout.Arc);
            using (var p = new Pen(Theme.AccentSoft,Math.Max(1,Theme.S(2))))
                g.DrawArc(p,layout.Arc,animate ? (float)(phase*360) : -50,90);
            TextRenderer.DrawText(g,Theme.Spaced(L.T("Inicio del juego").ToUpperInvariant()),Theme.Caption,
                layout.Caption,Theme.AccentSoft,Night.Line);
            Font font = layout.Title.Width < Theme.S(430) ? Theme.Head :
                Scaling.Font(Theme.BrandBold,Width >= Theme.S(1350) ? 30 : 25);
            TextRenderer.DrawText(g,AccessibleName,font,layout.Title,Theme.Text,Night.Line);
            TextRenderer.DrawText(g,L.T("Esperando la ventana del juego."),Theme.Body,layout.Detail,Theme.Text,Night.Line);
            TextRenderer.DrawText(g,Clock(Math.Max(0,elapsed)),Theme.Strong,layout.Time,Theme.AccentSoft,
                Night.Line | TextFormatFlags.Right);
            Rectangle rail = layout.Rail;
            Theme.FillRound(g,rail,rail.Height,Theme.Border,Color.Empty);
            if (!animate || rail.Width < 5) return;
            int segment = Math.Max(2,rail.Width/4);
            int travel = (int)((rail.Width+segment)*phase)-segment;
            var band = new Rectangle(rail.Left+travel,rail.Top,segment,rail.Height);
            var state = g.Save();
            g.SetClip(rail,CombineMode.Intersect);
            using (var light = new LinearGradientBrush(band,Color.Transparent,Theme.Accent,0f))
            {
                light.InterpolationColors = new ColorBlend { Positions = new[] {0f,.5f,1f},
                    Colors = new[] {Color.Transparent,Theme.AccentSoft,Color.Transparent} };
                g.FillRectangle(light,band);
            }
            g.Restore(state);
        }
    }
}
