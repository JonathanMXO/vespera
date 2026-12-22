// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.Windows.Forms;
using System.Collections.Generic;

namespace Larp
{
    sealed class ProfileDialog : ScaledForm
    {
        public readonly Dictionary<string, string> Changes = new Dictionary<string, string>();

        internal static Dictionary<string, string> Plan(Store current, Opt[] options, bool six)
        {
            Store profile = six ? Settings.Preview6GB(current) : new Store();
            var diff = new Dictionary<string, string>();
            foreach (Opt o in options)
            {
                string to = six ? profile.Get(o.Key, null) : o.Recommended;
                if (to != null && to != o.Of(current) && Array.IndexOf(o.Values, to) >= 0) diff.Add(o.Key, to);
            }
            return diff;
        }

        public ProfileDialog(Store current, Opt[] options, bool personal = false, bool sixGB = false)
        {
            AutoScaleMode = AutoScaleMode.None;
            BackColor = Theme.Back;
            Text = L.T("Comparar perfiles");
            StartPosition = FormStartPosition.CenterParent;
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = MinimizeBox = false;
            ClientSize = new Size(756, 554);
            var saved = new SavedProfiles(current, options);
            var choose = new ComboBox { DropDownStyle = ComboBoxStyle.DropDownList, Font = Theme.Body, AccessibleName = Text };
            choose.Items.AddRange(new[] { L.T("Sugerido para tu equipo"), L.T("Perfil 6 GB (1080p)") });
            choose.SetBounds(24, 22, 336, 32);
            choose.FlatStyle = FlatStyle.Flat;
            if (!SystemInformation.HighContrast)
            {
                choose.DrawMode = DrawMode.OwnerDrawFixed;
                choose.DrawItem += delegate(object sender, DrawItemEventArgs e)
                {
                    var bg = (e.State & DrawItemState.Selected) != 0 ? Theme.Raised : Theme.Panel;
                    using (var wash = new SolidBrush(bg)) e.Graphics.FillRectangle(wash,e.Bounds);
                    if (e.Index >= 0) TextRenderer.DrawText(e.Graphics,choose.Items[e.Index].ToString(),Theme.Body,
                        Rectangle.Inflate(e.Bounds,-4,0),Theme.Text,TextFormatFlags.VerticalCenter |
                        TextFormatFlags.NoPrefix | TextFormatFlags.SingleLine | TextFormatFlags.EndEllipsis);
                };
                choose.FontChanged += delegate { choose.ItemHeight = choose.Font.Height + Theme.S(5); };
                choose.ItemHeight = choose.Font.Height + 5;
            }
            choose.BackColor = Theme.Panel;
            choose.ForeColor = Theme.Text;
            var name = new TextBox { MaxLength = 36, Font = Theme.Body, BackColor = Theme.Panel,
                ForeColor = Theme.Text, AccessibleName = L.T("Nombre del perfil") };
            var label = Theme.Label(name.AccessibleName, Theme.Help, Theme.Dim);
            label.Location = new Point(24,417);
            name.SetBounds(24,440,326,28);
            Button save = Theme.Button(L.T("Guardar perfil actual"),false);
            Button remove = Theme.Button(L.T("Eliminar perfil"),false);
            save.SetBounds(362,432,207,36);
            remove.SetBounds(578,432,154,36);
            Controls.AddRange(new Control[] { name,label,save,remove });
            var description = Theme.Label("", Theme.Body, Theme.Text);
            description.AutoSize = false;
            description.AutoEllipsis = true;
            description.TextAlign = ContentAlignment.MiddleRight;
            description.ForeColor = Theme.AccentSoft;
            description.SetBounds(374, 18, 358, 36);
            var rows = new ListView { View = View.Details, FullRowSelect = true, HeaderStyle = ColumnHeaderStyle.Nonclickable,
                ForeColor = Theme.Text, BackColor = Theme.Panel, Font = Theme.Body, AccessibleName = Text };
            rows.SetBounds(24, 70, 708, 332);
            rows.HideSelection = false;
            rows.ShowItemToolTips = true;
            rows.HandleCreated += delegate { Theme.DarkScroll(rows); };
            rows.BorderStyle = BorderStyle.None;
            rows.OwnerDraw = !SystemInformation.HighContrast;
            rows.DrawColumnHeader += delegate(object sender, DrawListViewColumnHeaderEventArgs e)
            {
                using (var bg = new SolidBrush(Theme.Raised)) e.Graphics.FillRectangle(bg,e.Bounds);
                TextRenderer.DrawText(e.Graphics,e.Header.Text,Theme.Caption,Rectangle.Inflate(e.Bounds,-5,0),
                    Theme.AccentSoft,TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine);
            };
            rows.DrawItem += delegate(object sender, DrawListViewItemEventArgs e) { e.DrawDefault = false; };
            rows.DrawSubItem += delegate(object sender, DrawListViewSubItemEventArgs e)
            {
                var color = e.Item.Selected ? Theme.Raised : e.ItemIndex%2==0 ? Theme.Surface : Theme.Panel;
                using (var wash = new SolidBrush(color)) e.Graphics.FillRectangle(wash,e.Bounds);
                TextRenderer.DrawText(e.Graphics,e.SubItem.Text,Theme.Body,Rectangle.Inflate(e.Bounds,-5,0),
                    e.ColumnIndex == 2 ? Theme.Good : e.ColumnIndex == 1 ? Theme.Dim : Theme.Text,
                    TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis);
            };
            rows.Columns.Add(L.T("Ajuste"), 245);
            rows.Columns.Add(L.T("Actual"), 214);
            rows.Columns.Add(L.T("Propuesta"), 218);
            Action fitColumns = delegate
            {
                int width = Math.Max(0, rows.ClientSize.Width);
                rows.Columns[0].Width = width * 36 / 100;
                rows.Columns[1].Width = width * 32 / 100;
                rows.Columns[2].Width = Math.Max(0,width - rows.Columns[0].Width - rows.Columns[1].Width);
            };
            rows.SizeChanged += delegate { fitColumns(); };
            Shown += delegate { fitColumns(); };
            Button ok = Theme.Button(L.T("Aplicar cambios"), false), cancel = Theme.Button(L.T("Cancelar"), false);
            ok.SetBounds(540, 491, 192, 38);
            cancel.SetBounds(390, 491, 140, 38);
            ok.DialogResult = DialogResult.OK;
            cancel.DialogResult = DialogResult.Cancel;
            CancelButton = cancel;
            Controls.AddRange(new Control[] { choose, rows, description, cancel, ok });
            choose.SelectedIndexChanged += delegate
            {
                if (choose.SelectedIndex < 0) return;
                int index = choose.SelectedIndex - 2;
                remove.Enabled = index >= 0;
                name.Text = index < 0 ? "" : saved.Names[index];
                var diff = index < 0 ? Plan(current, options, index == -1) : saved.Preview(index);
                var proposed = new Store();
                foreach (Opt o in options) proposed.Set(o.Key, diff.ContainsKey(o.Key) ? diff[o.Key] : o.Of(current));
                rows.Items.Clear();
                Changes.Clear();
                foreach (Opt o in options)
                {
                    string to;
                    if (!diff.TryGetValue(o.Key, out to)) continue;
                    Changes.Add(o.Key, to);
                    string[] names = o.NamesFor == null ? o.Names : o.NamesFor(proposed);
                    string[] before = o.NamesFor == null ? o.Names : o.NamesFor(current);
                    rows.Items.Add(new ListViewItem(new[] { o.Label, before[Array.IndexOf(o.Values, o.Of(current))],
                        names[Array.IndexOf(o.Values, to)] }));
                }
                fitColumns();
                ok.Enabled = diff.Count > 0;
                description.Text = ok.Enabled ? L.F("Personalizado · {0} diferencias", diff.Count) : L.T("Ya coincide con tu configuración");
            };
            Action<int> refresh = delegate(int index)
            {
                choose.SelectedIndex = -1;
                while (choose.Items.Count > 2) choose.Items.RemoveAt(2);
                foreach (string title in saved.Names) choose.Items.Add("★  " + title);
                choose.SelectedIndex = index;
            };
            save.Click += delegate
            {
                string title = name.Text.Trim();
                if (saved.Find(title)>=0 && MessageBox.Show(this,L.F("¿Reemplazar «{0}»?",title),Text,
                    MessageBoxButtons.YesNo,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2) != DialogResult.Yes) return;
                if (saved.Save(title)) refresh(2);
                else { MessageBox.Show(this,L.T("Escribe un nombre de hasta 36 caracteres. Puedes tener hasta 20 perfiles.")); name.Focus(); }
            };
            remove.Click += delegate
            {
                int i = choose.SelectedIndex - 2;
                if (i >= 0 && MessageBox.Show(this,L.F("¿Eliminar «{0}»?",saved.Names[i]),Text,
                    MessageBoxButtons.YesNo,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2) == DialogResult.Yes)
                { saved.Delete(i); refresh(0); }
            };
            FormClosing += delegate { if (DialogResult == DialogResult.OK) saved.Recent(choose.SelectedIndex-2); };
            refresh(sixGB ? 1 : personal && saved.Names.Count > 0 ? 2 : 0);
            if (personal) ActiveControl = name;
        }
    }
}
