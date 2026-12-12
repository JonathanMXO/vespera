// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Globalization;
using System.Windows.Forms;

namespace Larp
{
    sealed class SettingsSearch : Panel
    {
        readonly TextBox query = new TextBox();
        readonly ListBox results = new ListBox();
        readonly Store store;
        readonly OptionsPanel[] panels;
        readonly Form owner;
        Control previous;
        bool fromHome;

        sealed class Result
        {
            public OptionsPanel Panel;
            public string Key, Label;
            public override string ToString() { return Label; }
        }

        public static bool Match(Opt option, string query)
        {
            string aliases = "";
            switch (option.Key)
            {
                case "fps": case "textures": aliases = L.T("tirones fluidez"); break;
                case "stream_budget": case "heap_block": aliases = L.T("memoria VRAM"); break;
                case "prompts": aliases = L.T("mando controles teclado"); break;
                case "upscaler": case "upscaler_mode": aliases = "DLSS FSR"; break;
            }
            return CultureInfo.CurrentCulture.CompareInfo.IndexOf(option.Label + " " + option.Hint + " " + aliases +
                " " + option.Key, query.Trim(), CompareOptions.IgnoreCase | CompareOptions.IgnoreNonSpace) >= 0;
        }

        public static void Attach(Form form, Store s, params OptionsPanel[] panels)
        {
            form.KeyPreview = true;
            SettingsSearch search = null;
            form.KeyDown += delegate(object sender, KeyEventArgs e)
            {
                if (e.KeyData == (Keys.Control | Keys.F) && panels[0].Enabled)
                {
                    e.SuppressKeyPress = true;
                    if (search == null) search = new SettingsSearch(form, s, panels);
                    search.Open();
                }
            };
        }

        SettingsSearch(Form form, Store s, OptionsPanel[] list)
        {
            owner = form; panels = list; store = s;
            Visible = false;
            BackColor = Theme.Surface;
            query.AccessibleName = L.T("Buscar ajustes");
            query.BackColor = results.BackColor = Theme.Panel;
            query.ForeColor = results.ForeColor = Theme.Text;
            query.Font = results.Font = Theme.Body;
            results.IntegralHeight = false;
            var dismiss = Theme.Button(L.T("Cerrar"), false);
            dismiss.Dock = DockStyle.Right;
            dismiss.Width = Theme.S(92);
            dismiss.Click += delegate { Dismiss(true); };
            var bar = new Panel { Dock = DockStyle.Top, Height = Theme.S(38) };
            query.Dock = DockStyle.Fill;
            bar.Controls.Add(query);
            bar.Controls.Add(dismiss);
            results.Dock = DockStyle.Fill;
            results.HorizontalScrollbar = true;
            results.AccessibleName = query.AccessibleName;
            query.TextChanged += delegate { Filter(); };
            results.DoubleClick += delegate { Choose(); };
            Padding = new Padding(Theme.S(12));
            Controls.AddRange(new Control[] { results, bar });
            form.Controls.Add(this);
            Leave += delegate { if (!ContainsFocus) Visible = false; };
        }

        void Open()
        {
            if (!Visible)
            {
                previous = owner.ActiveControl;
                var tab = owner.Controls["PictureTab"] as Button;
                fromHome = tab != null && !panels[0].Visible;
                if (fromHome) tab.PerformClick();
            }
            int width = Math.Min(owner.ClientSize.Width - Theme.S(24), Theme.S(610));
            int height = Math.Min(owner.ClientSize.Height - Theme.S(40), Theme.S(338));
            SetBounds((owner.ClientSize.Width - width) / 2, Theme.S(18), width, height);
            BringToFront();
            Visible = true;
            Filter();
            query.Focus();
            query.SelectAll();
        }

        void Filter()
        {
            results.BeginUpdate();
            results.Items.Clear();
            foreach (var panel in panels)
            foreach (var row in panel.SearchRows)
            {
                if (!Match(row, query.Text)) continue;
                string section = L.T(row.Group == Group.Advanced ? "Ajustes avanzados" : row.Group == Group.Main ? "Juego" : "Imagen");
                string value = row.Names[Array.IndexOf(row.Values, row.Of(store))];
                results.Items.Add(new Result { Panel = panel, Key = row.Key, Label = section + "   /   " + row.Label + "    ·    " + value });
            }
            if (results.Items.Count > 0) results.SelectedIndex = 0;
            else results.Items.Add(L.T("Sin resultados"));
            results.EndUpdate();
        }

        void Dismiss(bool restore)
        {
            Visible = false;
            var home = owner.Controls["HomeTab"] as Button;
            if (restore && fromHome && home != null) home.PerformClick();
            if (restore && previous != null && previous.CanFocus) previous.Focus();
        }

        void Choose()
        {
            var hit = results.SelectedItem as Result;
            if (hit == null) return;
            Dismiss(false);
            hit.Panel.Reveal(hit.Key);
        }

        protected override bool ProcessCmdKey(ref Message msg, Keys key)
        {
            if (key == Keys.Escape) { Dismiss(true); return true; }
            if (key == Keys.Enter) { Choose(); return true; }
            if (query.Focused && (key == Keys.Down || key == Keys.Up))
            {
                results.SelectedIndex = Math.Max(0, Math.Min(results.Items.Count - 1, results.SelectedIndex + (key == Keys.Up ? -1 : 1)));
                return true;
            }
            return base.ProcessCmdKey(ref msg, key);
        }
    }
}
