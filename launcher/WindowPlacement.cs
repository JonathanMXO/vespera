// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Windows.Forms;

namespace Larp
{
    static class WindowPlacement
    {
        public static Rectangle Clamp(Rectangle requested, Rectangle work, Size minimum)
        {
            int width = Math.Min(work.Width, Math.Max(minimum.Width, requested.Width));
            int height = Math.Min(work.Height, Math.Max(minimum.Height, requested.Height));
            return new Rectangle(Math.Min(work.Right - width, Math.Max(work.Left, requested.Left)),
                Math.Min(work.Bottom - height, Math.Max(work.Top, requested.Top)), width, height);
        }

        public static void Remember(Form form, Store store)
        {
            if (form.WindowState == FormWindowState.Minimized) return;
            bool max = form.WindowState == FormWindowState.Maximized;
            Rectangle r = max ? form.RestoreBounds : form.Bounds;
            if (r.IsEmpty) return;
            store.Set("launcher_bounds", string.Join(",", new[] { r.X, r.Y, r.Width, r.Height, max ? 1 : 0, (int)Scaling.Dpi }));
        }

        public static void Restore(Form form, Store store)
        {
            string[] fields = store.Get("launcher_bounds", "").Split(',');
            if (fields.Length != 6) return;
            int[] n = new int[6];
            for (int i = 0; i < n.Length; i++)
                if (!int.TryParse(fields[i], out n[i]) || Math.Abs((long)n[i]) > 100000) return;
            if (n[2] < 1 || n[3] < 1 || n[5] < 72 || n[5] > 480) return;
            float scale = Scaling.Dpi / n[5];
            Rectangle r = new Rectangle(n[0], n[1], (int)(n[2]*scale), (int)(n[3]*scale));
            form.Bounds = Clamp(r, Screen.FromRectangle(r).WorkingArea, form.MinimumSize);
            if (n[4] == 1) form.WindowState = FormWindowState.Maximized;
        }
    }
}
