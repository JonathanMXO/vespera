// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Windows.Forms;

namespace Larp
{
    // A single height calculation for drawing and scrolling. No AutoSize / MaximumSize
    // feedback loop in a scaled window. Preserve the whole text for screen readers.
    sealed class GuideCopy : Control
    {
        const TextFormatFlags Flags = TextFormatFlags.NoPrefix | TextFormatFlags.WordBreak |
            TextFormatFlags.TextBoxControl | TextFormatFlags.NoPadding;
        public GuideCopy()
        {
            BackColor = Theme.Surface;
            DoubleBuffered = true;
            TabStop = false;
            AccessibleRole = AccessibleRole.StaticText;
            SetStyle(ControlStyles.ResizeRedraw,true);
        }

        protected override void OnTextChanged(EventArgs e)
        {
            base.OnTextChanged(e);
            AccessibleName = Text;
            Invalidate();
        }

        public void Fit(int width)
        {
            Size wanted = new Size(width,Math.Max(1,Compose(null,width)));
            if (Size != wanted) Size = wanted;
        }

        static int S(int x) { return Theme.S(x); }

        int Line(Graphics g,string text,Font font,Color color,int x,int y,int width)
        {
            int w = Math.Max(1,width);
            int h = TextRenderer.MeasureText(text,font,new Size(w,int.MaxValue),Flags).Height+S(3);
            if (g != null) TextRenderer.DrawText(g,text,font,new Rectangle(x,y,w,h),color,Flags);
            return h;
        }

        int Compose(Graphics g, int width)
        {
            int y = 0;
            string[] parts = Text.Replace("\r","").Split(new[] { "\n\n" },StringSplitOptions.RemoveEmptyEntries);
            for (int i=0; i<parts.Length; i++)
            {
                string part=parts[i];
                if (i>0) y+=S(12);
                int sep=part.IndexOf(" · ",StringComparison.Ordinal);
                int nl=part.IndexOf('\n');
                bool tip = i>0 && sep>0 && (nl<0 || sep<nl);
                bool note = i>0 && !tip && nl>0 && nl<44;
                if (!tip && !note)
                {
                    y+=Line(g,part,Theme.Body,i==0 ? Theme.Text : Theme.Dim,0,y,width);
                    continue;
                }
                int end=tip ? sep : nl;
                string title = part.Substring(0,end).ToUpperInvariant();
                string value = part.Substring(end+(tip?3:1));
                Color accent = tip && !SystemInformation.HighContrast ? Color.FromArgb(112,224,218) : Theme.AccentSoft;
                int pad=S(11), w=width-2*pad, top=y+S(8);
                Font font=tip ? Theme.Strong : Theme.Help;
                int titleHeight=Line(null,title,Theme.Caption,accent,pad,top,w);
                int valueY=top+titleHeight+S(2);
                int bottom=valueY+Line(null,value,font,Theme.Text,pad,valueY,w)+S(8);
                if (g!=null && width>S(26))
                {
                    Theme.FillRound(g,new Rectangle(0,y,width-1,bottom-y-1),S(7),Theme.Panel,Theme.Border);
                    using (var b=new SolidBrush(accent)) g.FillRectangle(b,0,top,S(2),bottom-top-S(7));
                    Line(g,title,Theme.Caption,accent,pad,top,w);
                    Line(g,value,font,Theme.Text,pad,valueY,w);
                }
                y=bottom;
            }
            return y;
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            e.Graphics.Clear(Theme.Surface);
            Compose(e.Graphics, Width);
        }
    }
}
