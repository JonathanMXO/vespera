// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Drawing;

namespace Larp
{
    static class ImageGuide
    {
        static readonly string[][] blocks = {
            new[] { "resolution","display","window","hdr" },
            new[] { "upscaler","upscaler_mode","sharpening" },
            new[] { "fps","vsync","framegen" },
            new[] { "raytracing","exposure" },
            new[] { "textures" },
            new[] { "console","first_person","close_on_play" }
        };
        static readonly string[] names = { "Pantalla y HDR","Reescalado y nitidez","Fluidez y generación",
            "Iluminación y trazado de rayos","Texturas y memoria","Sesión" };
        public static int Block(string key)
        {
            for (int i=0;i<blocks.Length;i++) if (Array.IndexOf(blocks[i],key) >= 0) return i;
            return blocks.Length-1;
        }
        public static int Rank(Opt row)
        {
            int block = Block(row.Key);
            return block*100 + Array.IndexOf(blocks[block],row.Key);
        }

        public static string Info(Opt o, Store store)
        {
            string text = o.Hint;
            int recommended = Array.IndexOf(o.Values,o.Recommended);
            string[] labels = o.NamesFor == null ? o.Names : o.NamesFor(store);
            if (recommended >= 0 && recommended < labels.Length)
                text += "\n\n" + L.F("Sugerido para tu equipo · {0}", labels[recommended]);
            string impact = null;
            switch (o.Key)
            {
                case "resolution": case "upscaler_mode": case "upscaler":
                    impact = L.T("Más píxeles internos suelen aumentar la carga de GPU y el uso de memoria. El tamaño depende del modo de reescalado."); break;
                case "textures":
                    impact = L.T("Bajar un nivel puede ahorrar VRAM y aliviar tirones al cambiar de zona. Se pierde detalle de cerca."); break;
                case "fps":
                    impact = L.T("Un límite base más bajo puede estabilizar el ritmo si la CPU o la GPU llegan al límite."); break;
                case "framegen":
                    impact = L.T("Necesita una GPU compatible y memoria adicional. El multiplicador no cambia el límite base ni garantiza los FPS finales."); break;
                case "raytracing":
                    impact = L.T("Puede aumentar el tiempo de GPU y la memoria. La iluminación depende de la compatibilidad con DXR."); break;
                case "hdr":
                    impact = L.T("Comprueba que la pantalla y Windows tengan HDR activo."); break;
            }
            return impact == null ? text : text + "\n\n" + L.T("Impacto estimado") + "\n" + impact;
        }

        public static void Caption(Graphics g, int index, int y, int width)
        {
            Rectangle r = new Rectangle(Theme.S(10),y+Theme.S(7),Theme.S(16),Theme.S(16));
            var color = Theme.AccentSoft;
            switch (index)
            {
                case 0: Theme.PictureMark(g,r,color); break;
                case 1: Theme.ListMark(g,r,color); break;
                case 2: Theme.RefreshMark(g,r,color); break;
                case 3: Theme.GearMark(g,r,color); break;
                case 4: Theme.ChipMark(g,r,color); break;
                default: Theme.GamepadMark(g,r,color); break;
            }
            string name = L.T(names[index]);
            System.Windows.Forms.TextRenderer.DrawText(g,name,Theme.Strong,new Point(Theme.S(34),y+Theme.S(5)),color);
            int end = Theme.S(34) + System.Windows.Forms.TextRenderer.MeasureText(g,name,Theme.Strong,new Size(4000,400),
                System.Windows.Forms.TextFormatFlags.NoPadding).Width;
            Neon.Rule(g, end + Theme.S(12), width - Theme.S(12), r.Top + r.Height / 2f);
        }
    }
}
