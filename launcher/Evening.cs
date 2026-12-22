// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;

namespace Larp
{
    // The evening in layers: the bay (its lights on or off, one sky for the hour), the water and the palms.
    // The layers are made once for a window size. Step moves them in the picture the window already owns:
    // no other bitmap, timer or thread. Without the art, or with the player's own backdrop, there are none.
    sealed partial class Night
    {
        internal static double Lit;             // how much of the city is lit, 0 to 1 (HomeView, from the hours played)
        internal static int TestHour = -1;
        const int ArtWidth = 1344, ArtHeight = 756, PalmsAt = 1040, PalmsWide = 304, PalmsEnd = 560;
        const double Horizon = 440 / 720.0;
        GCHandle pin;
        int[] pixels, still, palms;             // the picture shown, the bay without palms, the palms
        int wide, high, palmLeft, palmWide, palmHigh, skyLeft, seaTop;
        Rectangle cover;

        // The lit windows, in tenths of a 1280x720 picture.
        static readonly short[] windows = {
            9238,4352,11219,4362,8886,4067,11219,3895,9762,4086,8657,4238,11343,4362,7067,4124,9533,3771,8819,3362,8695,
            4371,8638,4314,9543,4095,8143,4381,8343,3952,8438,3600,9686,3762,9762,3914,8533,4276,9705,3876,8543,4362,
            8752,3324,9629,3667,7667,4181,10848,3819,7552,4210,7190,4190,6990,4362,6638,3619,9524,3933,9790,3762,6181,
            3971,7105,3867,8457,4381,6629,3914,8790,4390,11067,3905,8429,3943,5343,4381,11105,4019,8429,4076,8924,4381,
            7295,4390,8419,3810,9571,3829,8343,4229,8886,3857,10362,4057,8848,3724,6505,4029,11324,3886,5514,4286,6657,
            4152,7533,4324,9933,4257,9619,3933,8819,3600,5438,3990,8429,4276,11219,3800,5419,4229,6010,4010,8333,3667,
            4914,4248,7295,3800,9019,4371,10914,3762,9286,4257,6733,3952,5657,4267,10410,3886,7943,4390,8838,4305,7162,
            4000,10771,3762,6143,4286,5876,4248,9667,4086,7429,4267,8714,4276,8790,3933,8333,4362,9029,4229,6619,3819,
            6048,3952,6905,3581,10429,3590,10457,3448,6657,4295,6743,3790,10771,3876,6648,3286,8762,3733,10867,3981,9610,
            4371,11124,3810,6743,3695,6752,3076,8448,3333,11286,3943,7876,4333,8790,4067,6619,3724,9743,3705,8676,4162,
            7133,4067,6610,3448,11133,4390,10781,4029,5962,3943,7571,4095,6571,3514,5124,4162,6752,4314,8505,3210,6771,
            4210,5914,4086,6810,3638,6857,4305,6448,3733,10619,4362,6229,4210,6981,4076,5324,4152,8771,4190,8914,3143,
            10448,3743,7419,3543,8419,3676,7295,3943,10200,4190,6914,3905,7610,3829,5505,4162,9810,3590,5590,4190,6610,
            4362,8324,3390,5838,4171,10648,4105,6067,3810,5495,4067,8467,4171,5971,3810,5343,4276,10257,4362,5781,3819,
            6943,4210,5819,3886,7590,4381,7124,4162,8581,4200,9714,4038,6752,3590,10495,3905,5829,4076,5838,3771,6524,
            3790,9800,4210,6848,3981,6448,3857,5752,4286,6181,4352,10457,4095,6114,4171,6000,4133,9457,4105,7467,4371,
            5838,3981,7524,3552,6600,3143,9810,3867,6114,3629,5362,4019,10771,4381,6190,4114,7600,3705,10543,4390,5419,
            4114,9762,4390,7590,3905,7419,3762,9448,3790,6905,3476,11210,4000,7629,3600,9381,4267,7057,4219,6810,3543,
            7695,4010
        };
        struct Light { public float X, Y, Phase, Speed, Order, Size; }
        static Light[] lamps, ripples, stars;

        internal static string Sky(int hour)
        {
            return hour >= 5 && hour < 16 ? "alba" : hour >= 16 && hour < 20 ? "tarde" : "noche";
        }
        internal static string SkyNow() { return Sky(TestHour >= 0 ? TestHour : DateTime.Now.Hour); }
        internal static double Share(double hours) { return Math.Max(0, Math.Min(1, hours / 100)); }

        static void Lights()
        {
            if (lamps != null) return;
            var any = new Random(77);
            Func<double, double, float> of = (low, span) => (float)(low + any.NextDouble() * span);
            var made = new Light[windows.Length / 2];
            for (int i = 0; i < made.Length; i++)
                made[i] = new Light { X = windows[2*i] / 10f, Y = windows[2*i+1] / 10f, Phase = of(0,6.3), Speed = of(.25,.9), Order = of(0,1) };
            ripples = new Light[150];
            for (int i = 0; i < ripples.Length; i++)
            {
                Light w = made[any.Next(made.Length)];
                float deep = of(0,1);
                ripples[i] = new Light { X = w.X + of(-9,18), Y = 447 + deep*deep*150, Size = 4 + deep*17, Phase = of(0,6.3), Speed = of(.5,1.2), Order = w.Order };
            }
            stars = new Light[45];
            for (int i = 0; i < stars.Length; i++)
                stars[i] = new Light { X = of(590,400), Y = of(0,230), Phase = of(0,6.3), Size = of(.35,.5) };
            lamps = made;
        }

        static Bitmap Art(string name)
        {
            MemoryStream ms = Theme.Resource("vespera." + name);
            return ms == null ? null : new Bitmap(ms);
        }

        static int[] Read(Bitmap b)
        {
            var to = new int[b.Width * b.Height];
            BitmapData d = b.LockBits(new Rectangle(0,0,b.Width,b.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppPArgb);
            try { for (int y = 0; y < b.Height; y++) Marshal.Copy(new IntPtr(d.Scan0.ToInt64() + (long)y*d.Stride), to, y*b.Width, b.Width); }
            finally { b.UnlockBits(d); }
            return to;
        }

        static void Veil(Graphics g, Rectangle r)
        {
            // A narrow window has its words over the city: the shade reaches further.
            float narrow = (float)Math.Max(0, Math.Min(1, (1.6 - (double)r.Width/Math.Max(1,r.Height)) / .5));
            using (var side = new LinearGradientBrush(r, Color.Black, Color.Black, 0f))
            {
                side.InterpolationColors = new ColorBlend {
                    Colors = new[] { Color.FromArgb(158,10,10,22), Color.FromArgb(87+(int)(50*narrow),10,10,22), Color.FromArgb((int)(70*narrow),10,10,22), Color.FromArgb(0,10,10,22) },
                    Positions = new[] { 0f, .32f + .2f*narrow, .6f + .2f*narrow, 1f } };
                g.FillRectangle(side,r);
            }
            using (var ends = new LinearGradientBrush(r, Color.Black, Color.Black, 90f))
            {
                ends.InterpolationColors = new ColorBlend {
                    Colors = new[] { Color.FromArgb(140,11,11,24), Color.FromArgb(0,11,11,24), Color.FromArgb(0,8,8,20), Color.FromArgb(184,8,8,20) },
                    Positions = new[] { 0f, .2f, .6f, 1f } };
                g.FillRectangle(ends,r);
            }
        }

        static bool TileLit(int i, int j, double share) { return share >= 1 || (i*73 + j*151 + i*j*31) % 97 / 97.0 < share; }

        [StructLayout(LayoutKind.Sequential)]
        struct Header { public int Size, Width, Height; public short Planes, Bits; public int Compression, Image, X, Y, Used, Important; }
        [DllImport("gdi32.dll")]
        static extern int SetDIBitsToDevice(IntPtr dc, int x, int y, int w, int h, int fromX, int fromY, uint start, uint lines, IntPtr bits, ref Header info, uint usage);

        // The picture's rows straight to the device: a frame costs a memory copy, not a GDI+ drawing.
        bool Copy(Graphics g, Rectangle part, Size target)
        {
            if (pixels == null || wide != target.Width || high != target.Height) return false;
            using (Matrix m = g.Transform)
            {
                float[] e = m.Elements;
                if (e[0] != 1 || e[1] != 0 || e[2] != 0 || e[3] != 1) return false;
                var info = new Header { Size = 40, Width = wide, Height = -part.Height, Planes = 1, Bits = 32 };
                IntPtr dc = g.GetHdc();
                try
                {
                    return SetDIBitsToDevice(dc, part.X+(int)Math.Round(e[4]), part.Y+(int)Math.Round(e[5]), part.Width, part.Height, part.X, 0, 0,
                        (uint)part.Height, new IntPtr(pin.AddrOfPinnedObject().ToInt64() + (long)part.Y*wide*4), ref info, 0) > 0;
                }
                finally { g.ReleaseHdc(dc); }
            }
        }

        void ReleaseLayers()
        {
            if (pin.IsAllocated) pin.Free();   // after the bitmap over it is gone
            pixels = still = palms = null;
        }

        // The layers at w x h, and the picture at rest in `scene`. False: no art for it.
        bool Compose(int w, int h)
        {
            if (Theme.OwnBackdrop()) return false;
            string sky = SkyNow();
            using (Bitmap off = Art(sky + "-off.jpg"), on = Art(sky + ".jpg"), trees = Art("palmeras.png"))
            {
                if (off == null || on == null || trees == null) return false;
                wide = w; high = h;
                pixels = new int[w*h];
                pin = GCHandle.Alloc(pixels, GCHandleType.Pinned);
                scene = new Bitmap(w, h, w*4, PixelFormat.Format32bppPArgb, pin.AddrOfPinnedObject());
                cover = Cover(new Size(ArtWidth,ArtHeight), new Size(w,h));
                using (Graphics g = Graphics.FromImage(scene))
                {
                    g.Clear(Theme.Back);
                    g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                    g.PixelOffsetMode = PixelOffsetMode.Half;
                    g.DrawImage(off, cover);
                    g.Flush(FlushIntention.Sync);
                    if (Lit > 0) TurnOn(on, Math.Min(1, Lit));
                    Veil(g, new Rectangle(0,0,w,h));
                    g.Flush(FlushIntention.Sync);
                }
                still = (int[])pixels.Clone();
                Trees(trees);
            }
            Plant(0, 0, false);
            return true;
        }

        // The lit picture over the dark one: whole blocks of the city up to `share`, and the water by it.
        void TurnOn(Bitmap on, double share)
        {
            int top = Math.Max(0, cover.Y + cover.Height*262/720), sea = Math.Max(top, cover.Y + (int)(cover.Height*(Horizon + 3/720.0)));
            if (top >= high) return;
            int[] lit;
            using (Bitmap part = Layer(wide, high-top))
            {
                using (Graphics g = Graphics.FromImage(part))
                {
                    g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                    g.PixelOffsetMode = PixelOffsetMode.Half;
                    g.DrawImage(on, new Rectangle(cover.X, cover.Y-top, cover.Width, cover.Height));
                }
                lit = Read(part);
            }
            double unit = cover.Width / 1280.0;
            uint k = (uint)(share*256);
            for (int y = top; y < high; y++)
            {
                int row = y*wide, from = (y-top)*wide;
                if (y >= sea) { for (int x = 0; x < wide; x++) pixels[row+x] = Blend(pixels[row+x], lit[from+x], k); continue; }
                int j = (int)(((y-cover.Y)/unit - 262) / 7.9);
                for (int x = Math.Max(0, cover.X + (int)(385*unit)); x < wide; x++)
                    if (TileLit((int)(((x-cover.X)/unit - 385) / 8), j, share)) pixels[row+x] = lit[from+x];
            }
        }

        // The palms, already under the veil, cut to where they stand.
        void Trees(Bitmap trees)
        {
            double s = cover.Width / (double)ArtWidth;
            palmLeft = cover.X + (int)(PalmsAt*s);
            palmWide = (int)Math.Ceiling(PalmsWide*s);
            palmHigh = Math.Min(high, cover.Y + (int)(PalmsEnd*s));
            palms = null;
            if (palmHigh < 1 || palmLeft >= wide) return;
            using (Bitmap a = Layer(palmWide,palmHigh), v = Layer(palmWide,palmHigh))
            {
                using (Graphics g = Graphics.FromImage(a))
                {
                    g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                    g.PixelOffsetMode = PixelOffsetMode.Half;
                    g.DrawImage(trees, new Rectangle(0, cover.Y, palmWide, cover.Height));
                }
                using (Graphics g = Graphics.FromImage(v)) { g.TranslateTransform(-palmLeft,0); Veil(g, new Rectangle(0,0,wide,high)); }
                int[] tree = Read(a), shade = Read(v);
                for (int i = 0; i < tree.Length; i++)
                {
                    uint t = (uint)tree[i], m = (uint)shade[i], ta = t >> 24, keep = 256 - (m >> 24);
                    if (ta == 0) continue;
                    uint c = 0;
                    for (int b = 0; b < 24; b += 8)
                        c |= Math.Min(ta, ((t >> b & 255)*keep >> 8) + (m >> b & 255)*ta/255) << b;
                    tree[i] = (int)(ta << 24 | c);
                }
                palms = tree;
            }
        }

        static int Blend(int a, int b, uint k)
        {
            uint p = (uint)a, q = (uint)b, n = 256 - k;
            return (int)(0xff000000u | ((p & 0xff00ff)*n + (q & 0xff00ff)*k >> 8 & 0xff00ff) | ((p >> 8 & 0xff)*n + (q >> 8 & 0xff)*k & 0xff00));
        }

        // The palms over the picture; each row leans more the higher it is.
        void Plant(double t, int from, bool sway)
        {
            if (palms == null) return;
            double e = cover.Height / 720.0, foot = cover.Y + 500*e;
            for (int y = from; y < palmHigh; y++)
            {
                double k = Math.Max(0, (foot-y) / (500*e)), lean = 0;
                if (sway) lean = (Math.Sin(t*.62)*5 + Math.Sin(t*1.37+1)*2.2 + Math.Sin(t*2.3+k*7)*.9) * e*k*k;
                int whole = (int)Math.Floor(lean);
                uint f = (uint)((lean-whole)*256), n = 256 - f;
                int src = y*palmWide, dst = y*wide + palmLeft + whole;
                int first = Math.Max(0, -(palmLeft+whole)), last = Math.Min(palmWide, wide - palmLeft - whole);
                uint before = first > 0 ? (uint)palms[src+first-1] : 0;
                for (int x = first; x < last; x++)
                {
                    uint here = (uint)palms[src+x], p = here;
                    if (f != 0 && (here | before) != 0)
                        p = ((here & 0xff00ff)*n + (before & 0xff00ff)*f >> 8 & 0xff00ff) | ((here >> 8 & 0xff00ff)*n + (before >> 8 & 0xff00ff)*f & 0xff00ff00);
                    before = here;
                    uint pa = p >> 24;
                    if (pa == 0) continue;
                    uint back = (uint)pixels[dst+x], keep = 256 - pa - (pa >> 7);
                    pixels[dst+x] = (int)(0xff000000u | (p & 0xffffff) + (((back & 0xff00ff)*keep >> 8 & 0xff00ff) | ((back >> 8 & 0xff)*keep & 0xff00)));
                }
            }
        }

        // Light added at (cx, cy) of the 1280x720 picture, fading out to rx, ry.
        void Glow(double cx, double cy, double rx, double ry, int r, int g, int b, double a)
        {
            double e = cover.Width / 1280.0;
            cx = cover.X + cx*e; cy = cover.Y + cy*e;
            rx = Math.Max(1, rx*e); ry = Math.Max(1, ry*e);
            double deep = (cy/high - .6) / .4;
            if (deep > 0) a *= 1 - .72*Math.Min(1, deep);
            if (a < .012) return;
            int x0 = Math.Max(0,(int)(cx-rx)), x1 = Math.Min(wide-1,(int)(cx+rx)+1), y0 = Math.Max(0,(int)(cy-ry)), y1 = Math.Min(high-1,(int)(cy+ry)+1);
            for (int y = y0; y <= y1; y++)
                for (int x = y < seaTop ? Math.Max(x0,skyLeft) : x0; x <= x1; x++)   // only where each frame starts clean
                {
                    double dx = (x-cx)/rx, dy = (y-cy)/ry, d = 1 - dx*dx - dy*dy;
                    if (d <= 0) continue;
                    int k = (int)(a*d*d*256), i = y*wide + x, p = pixels[i];
                    int red = Math.Min(255,(p >> 16 & 255) + (r*k >> 8)), green = Math.Min(255,(p >> 8 & 255) + (g*k >> 8)), blue = Math.Min(255,(p & 255) + (b*k >> 8));
                    pixels[i] = unchecked((int)0xff000000) | red << 16 | green << 8 | blue;
                }
        }

        // What moves, in the window's coordinates: the bay right of the words, and the water down to `bottom`.
        internal Rectangle[] Moving(Size window, int bottom)
        {
            Rectangle c = Cover(new Size(ArtWidth,ArtHeight), window);
            int sea = Math.Max(0, Math.Min(bottom, c.Y + (int)(c.Height*Horizon))), left = window.Width*45/100;
            return new[] { new Rectangle(left,0,window.Width-left,sea), new Rectangle(0,sea,window.Width,Math.Max(0,bottom-sea)) };
        }

        // The picture `t` seconds on. `bottom`: the window row where the water comes to rest.
        internal bool Step(double t, int bottom)
        {
            if (scene == null || still == null || size.Height < 2 || Dragging) return false;
            Lights();
            double e = cover.Height / 720.0, sea = cover.Y + 444*e;
            int left = wide*45/100, edge = Math.Min(high, (int)((long)bottom*high/size.Height));
            int water = Math.Max(0, Math.Min(edge, (int)sea));
            skyLeft = left; seaTop = water;
            for (int y = 0; y < water; y++) Array.Copy(still, y*wide+left, pixels, y*wide+left, wide-left);
            bool fine = wide <= 2600;   // beyond it whole pixels are small enough
            for (int y = water; y < edge; y++)
            {
                double k = (y-sea) / Math.Max(1, high-sea), sway = (.8 + 7*k) * e * Math.Min(1, (edge-y) / (45*e));
                double d = Math.Sin(t*1.25 + k*52)*sway*.6 + Math.Sin(t*.8 - k*23)*sway*.4;
                Slide(y*wide, d, fine);
            }
            foreach (Light r in ripples)
            {
                if (r.Order > Lit) continue;
                double a = Math.Max(0, Math.Sin(t*r.Speed + r.Phase));
                Glow(r.X + Math.Sin(t+r.Phase)*2, r.Y, r.Size*.5, .5 + r.Size*.05, 255,214,160, a*a*.42);
            }
            foreach (Light s in stars) Glow(s.X, s.Y, s.Size*1.6, s.Size*1.6, 226,220,240, .3 + .26*Math.Sin(t*.9 + s.Phase));
            foreach (Light w in lamps)
                if (w.Order <= Lit && w.X > 580) Glow(w.X, w.Y, 2.6+2*w.Order, 2.6+2*w.Order, 255,214,160, .6*Math.Max(0, Math.Sin(t*w.Speed + w.Phase)));
            // A ferry over the bay with its reflection, and a plane's beacon now and then.
            double sail = t % 70 / 70, bx = 590 + sail*570, dim = Math.Min(1, Math.Sin(sail*Math.PI)*4);
            for (int i = 0; i < 4; i++)
            {
                double x = bx + (i == 3 ? 7 : i*4-5), y = 453 - (i == 3 ? 1.5 : 0);
                int r = i == 3 ? 110 : 255, g = i == 3 ? 240 : 226, b = i == 3 ? 170 : 180;
                Glow(x, y, 1.2, 1.2, r,g,b, .85*dim);
                Glow(x + Math.Sin(t*2+i)*.6, y+7, .9, 6, r,g,b, .2*dim);
            }
            double air = t % 46 / 46;
            if (air < .4) { bool flash = t % 1.3 < .16; Glow(1130-air*1300, 170-air*110, flash ? 1.7 : 1, flash ? 1.7 : 1, 255, flash ? 240 : 160, flash ? 225 : 150, flash ? .95 : .4); }
            Plant(t, 0, true);
            return true;
        }

        // One row of the bay moved sideways by `d`, its ends held.
        void Slide(int row, double d, bool fine)
        {
            int whole = (int)Math.Floor(d), last = row + wide - 1;
            uint f = fine ? (uint)((d-whole)*256) : 0, n = 256 - f;
            int lo = Math.Max(0, whole+1), hi = Math.Min(wide, wide+whole);
            for (int x = 0; x < lo; x++) pixels[row+x] = still[row];
            for (int x = hi; x < wide; x++) pixels[row+x] = still[last];
            if (f == 0) { Array.Copy(still, row+lo-whole, pixels, row+lo, hi-lo); return; }
            int s = row + lo - whole;
            uint b = (uint)still[s-1];
            for (int x = row+lo; x < row+hi; x++, s++)
            {
                uint a = (uint)still[s];
                pixels[x] = (int)(0xff000000u | ((a & 0xff00ff)*n + (b & 0xff00ff)*f >> 8 & 0xff00ff) | ((a >> 8 & 0xff)*n + (b >> 8 & 0xff)*f & 0xff00));
                b = a;
            }
        }
    }
}
