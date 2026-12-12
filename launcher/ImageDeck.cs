// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Windows.Forms;

namespace Larp
{
    // Only the opaque sheet moves. No ScrollWindowEx on a panel containing the help
    // card, no translated copies of the wallpaper and no per-frame work.
    sealed class ImageDeck : Panel
    {
        sealed class Sheet : Panel { public Sheet() { DoubleBuffered = true; BackColor = Theme.Back; } }
        readonly Sheet sheet = new Sheet();
        readonly VScrollBar rail = new VScrollBar();
        int remainder;
        public ImageDeck(Control first, Control second)
        {
            Name = "ImageDeck";
            DoubleBuffered = true;
            BackColor = Theme.Back;
            rail.TabStop = false;
            rail.AccessibleName = L.T("Desplazar ajustes");
            rail.HandleCreated += delegate { Theme.DarkScroll(rail); };
            rail.ValueChanged += delegate { sheet.Top = -rail.Value; };
            Controls.AddRange(new Control[] { rail, sheet });
            sheet.Controls.AddRange(new[] { first, second });
            Track(sheet);
        }

        protected override CreateParams CreateParams
        {
            get { var p = base.CreateParams; p.ExStyle |= 0x02000000; return p; }
        }

        void Track(Control node)
        {
            if (node.TabStop)
                node.Enter += delegate
                {
                    if (!Visible || !node.CanFocus) return;
                    int y = sheet.PointToClient(node.PointToScreen(Point.Empty)).Y;
                    int margin = Theme.S(5);
                    if (y < rail.Value) MoveTo(y - margin);
                    else if (y + node.Height > rail.Value + Height)
                        MoveTo(y + node.Height - Height + margin);
                };
            foreach (Control c in node.Controls) Track(c);
        }

        public void Fit(int width, int full)
        {
            int at = rail.Value;
            rail.SetBounds(width, 0, SystemInformation.VerticalScrollBarWidth, Height);
            rail.Maximum = Math.Max(0, full - 1);
            rail.LargeChange = Math.Max(1, Height);
            rail.SmallChange = Theme.S(32);
            rail.Visible = full > Height;
            sheet.Size = new Size(width, full);
            MoveTo(at);
        }

        public void MoveTo(int value)
        {
            rail.Value = Math.Max(0, Math.Min(Math.Max(0, sheet.Height - Height), value));
            sheet.Top = -rail.Value;
        }

        public int Offset { get { return rail.Value; } }
        protected override void OnMouseWheel(MouseEventArgs e)
        {
            int lines = SystemInformation.MouseWheelScrollLines;
            int pixels = lines < 0 ? Height : Theme.S(16) * lines;
            remainder += e.Delta * pixels;
            MoveTo(Offset - remainder / 120);
            remainder %= 120;
            var handled = e as HandledMouseEventArgs;
            if (handled != null) handled.Handled = true;
        }
    }
}
