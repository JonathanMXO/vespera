// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace Larp
{
    static class NavigationArt
    {
        static int S(int n) { return Theme.S(n); }
        // The tabs' marks: amber, coral, petrol blue, a pale sea and rose, from the evening of the theme.
        static readonly Color[] ink = { Color.FromArgb(240,180,118),Color.FromArgb(234,140,124),
            Color.FromArgb(110,196,208),Color.FromArgb(150,186,204),Color.FromArgb(236,170,150) };

        public static Bitmap Channel(bool chat)
        {
            var b = new Bitmap(S(22),S(22));
            using (var g=Graphics.FromImage(b)) Glyph(g,new Rectangle(0,0,b.Width,b.Height),chat ? 4 : 5,chat ? ink[1] : ink[2]);
            return b;
        }

        public static void Paint(Graphics g,FlatButton tab,Rectangle box,int index,bool hover,bool down,bool active)
        {
            bool special = index == 4;
            // -1: a button of the footer, with its own mark and colour.
            Color brand = tab.Brand;
            Color accent = index >= 0 && index < ink.Length ? ink[index] : brand.IsEmpty ? ink[3] : brand;
            Color stroke = active || hover ? accent : special ? Theme.Mix(Theme.Border,accent,.50) : Theme.Border;
            var state=g.Save();
            g.SmoothingMode=SmoothingMode.AntiAlias;
            var tint=Theme.Mix(Theme.Surface,accent,active ? .27 : hover ? .17 : special ? .12 : .035);
            if (down) tint=Theme.Mix(tint,Theme.Back,.33);
            using (var path=Theme.Round(new Rectangle(box.X+1,box.Y+1,box.Width-2,box.Height-2),S(special ? 14 : 9)))
            using (var wash=new LinearGradientBrush(box,tint,Theme.Mix(Theme.Surface,accent,active ? .09 : .02),23f))
            using (var rim=new Pen(stroke,1f))
            {
                g.FillPath(wash,path);
                g.DrawPath(rim,path);
            }
            int icon=index<0 && tab.Mark==null ? 0 : S(special ? 19 : 21);
            int gap=icon==0 ? 0 : S(8), reserve=special ? S(16):0;
            Font face=Theme.Strong;
            int w = Measure(g,tab.Text,face);
            if (w+icon+gap+reserve+S(12)>box.Width)
            { face=Theme.Body; w=Measure(g,tab.Text,face); if (icon>0) { icon=S(16); gap=S(4); } }
            if (w+icon+gap+reserve+S(4)>box.Width) { icon=0; gap=0; }
            int x=Math.Max(S(4),(box.Width-w-icon-gap-reserve)/2);
            int middle=box.Height/2+(down ? S(1) : 0);
            if (icon>0)
            {
                Rectangle mark = new Rectangle(x,middle-icon/2,icon,icon);
                if (index < 0 && tab.Mark != null) { mark.Inflate(-S(2),-S(2)); tab.Mark(g,mark,tab.Enabled ? accent : Theme.Faint); }
                else if (index >= 0) Glyph(g,mark,index,tab.Enabled ? accent : Theme.Faint);
            }
            int left=x+icon+gap;
            TextRenderer.DrawText(g,tab.Text,face,new Rectangle(left,middle-box.Height/2,Math.Max(1,box.Width-left-reserve),box.Height),
                !tab.Enabled ? Theme.Faint : active || hover || special ? Theme.Text : Color.FromArgb(218,211,236),
                TextFormatFlags.SingleLine | TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis | TextFormatFlags.VerticalCenter);
            if (special)
            {
                int mx=box.Right-S(16),s=S(4),dy=active ? -S(2) : S(2);
                using (var pen=new Pen(accent,Math.Max(1,S(1))))
                    g.DrawLines(pen,new[] {new Point(mx-s,middle+dy),new Point(mx,middle-dy),new Point(mx+s,middle+dy)});
            }
            g.Restore(state);
        }

        static int Measure(Graphics g,string text,Font font)
        {
            return TextRenderer.MeasureText(g,text,font,new Size(9999,9999),
                TextFormatFlags.NoPadding | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix).Width;
        }

        // Paths in a 24-unit box, aligned and scaled together at the current DPI.
        static void Glyph(Graphics g,Rectangle rect,int index,Color tone)
        {
            var state=g.Save();
            g.SmoothingMode=SmoothingMode.AntiAlias;
            g.TranslateTransform(rect.X,rect.Y);
            g.ScaleTransform(rect.Width/24f,rect.Height/24f);
            using(var pen=new Pen(tone,1.85f))
            using(var solid=new SolidBrush(tone))
            using(var fill=new SolidBrush(Color.FromArgb(37,tone)))
            {
                pen.LineJoin=LineJoin.Round;
                pen.StartCap=pen.EndCap=LineCap.Round;
                switch(index)
                {
                    case 0:
                        Point[] house={new Point(3,10),new Point(12,3),new Point(21,10),new Point(21,21),new Point(15,21),
                            new Point(15,14),new Point(9,14),new Point(9,21),new Point(3,21)};
                        g.FillPolygon(fill,house);g.DrawPolygon(pen,house);
                        g.DrawLine(pen,1.5f,11,12,2.5f);g.DrawLine(pen,12,2.5f,22.5f,11); break;
                    case 1:
                        using(var p=Theme.Round(new Rectangle(2,3,20,15),3)) { g.FillPath(fill,p);g.DrawPath(pen,p); }
                        g.DrawLines(pen,new[]{new Point(3,15),new Point(8,10),new Point(13,15),new Point(16,12),new Point(21,16)});
                        g.FillEllipse(solid,14,6,4,4); g.DrawLine(pen,8,21,16,21); break;
                    case 2:
                        using(var p=new GraphicsPath())
                        {
                            p.AddBezier(2,16,3,4,6,4,12,6);p.AddBezier(12,6,18,4,21,4,22,16);
                            p.AddBezier(22,16,22,23,18,19,15,16);p.AddLine(15,16,9,16);p.AddBezier(9,16,6,19,2,23,2,16);
                            g.FillPath(fill,p);g.DrawPath(pen,p);
                        }
                        g.DrawLine(pen,5,11,10,11);g.DrawLine(pen,7.5f,8.5f,7.5f,13.5f);
                        g.FillEllipse(solid,14,10,3,3);g.FillEllipse(solid,17,7,3,3); break;
                    case 3:
                        for(int i=0;i<3;i++)
                        {
                            int y=5+7*i,x=i==1 ? 8 : 16;
                            g.DrawLine(pen,2,y,x-3,y); g.DrawLine(pen,x+3,y,22,y);
                            g.DrawEllipse(pen,x-2.5f,y-2.5f,5,5);
                        }
                        break;
                    case 4:
                        g.DrawArc(pen,8,8,14,11,270,155);
                        g.DrawLines(pen,new[]{new Point(21,16),new Point(21,21),new Point(16,18),new Point(12,18)});
                        using(var p=Theme.Round(new Rectangle(2,3,16,12),5)) { g.FillPath(fill,p);g.DrawPath(pen,p); }
                        g.DrawLine(pen,6,14,4,17);for(int i=0;i<3;i++)g.FillEllipse(solid,5+4*i,8,2,2);break;
                    default: g.DrawPolygon(pen,new[]{new Point(2,10),new Point(22,3),new Point(17,21),new Point(10,15)});
                        g.DrawLine(pen,10,15,21,4); break;
                }
            }
            g.Restore(state);
        }
    }
}
