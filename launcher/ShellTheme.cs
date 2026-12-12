// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Windows.Forms;

namespace Larp
{
    static class ShellTheme
    {
        public static void Apply()
        {
            if (!SystemInformation.HighContrast) ToolStripManager.Renderer = new MenuRenderer();
        }

        sealed class MenuRenderer : ToolStripProfessionalRenderer
        {
            public MenuRenderer() : base(new Palette()) { RoundedEdges = false; }
            protected override void OnRenderItemText(ToolStripItemTextRenderEventArgs e)
            {
                e.TextColor = e.Item.Enabled ? Theme.Text : Theme.Dim;
                base.OnRenderItemText(e);
            }
        }

        internal sealed class Palette : ProfessionalColorTable
        {
            public override Color ToolStripDropDownBackground { get { return Theme.Surface; } }
            public override Color ImageMarginGradientBegin { get { return Theme.Surface; } }
            public override Color ImageMarginGradientMiddle { get { return Theme.Surface; } }
            public override Color ImageMarginGradientEnd { get { return Theme.Surface; } }
            public override Color MenuBorder { get { return Theme.Border; } }
            public override Color MenuItemBorder { get { return Theme.AccentSoft; } }
            public override Color MenuItemSelected { get { return Theme.Raised; } }
            public override Color MenuItemSelectedGradientBegin { get { return Theme.Raised; } }
            public override Color MenuItemSelectedGradientEnd { get { return Theme.Raised; } }
            public override Color SeparatorDark { get { return Theme.Border; } }
            public override Color SeparatorLight { get { return Theme.Surface; } }
        }
    }
}
