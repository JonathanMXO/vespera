// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Threading;
using System.Windows.Forms;

namespace Larp
{
    sealed class StoragePane : Section
    {
        internal event Action Back;
        internal Func<Store> Snapshot;
        readonly string root = Path.GetDirectoryName(Application.ExecutablePath);
        readonly Label title = Field(L.T("Almacenamiento"),Theme.Head,Theme.Text);
        readonly Label total = Field("",Theme.Strong,Theme.Text);
        readonly Label info = Field("",Theme.Body,Theme.Dim);
        readonly Label detail = Field("",Theme.Small,Theme.Dim);
        readonly Button back = Theme.Button(L.T("Inicio"),false);
        readonly Button reload = Theme.Button(L.T("Medir de nuevo"),false);
        readonly Button review = Theme.Button(L.T("Revisar archivos"),true);
        readonly ListView list = new ListView();
        readonly Color[] colors = { Theme.Violet,Theme.Violet,Theme.Violet,Theme.Violet,Theme.Violet,
            Theme.Sea,Theme.Sea,Theme.Caution,Theme.AccentPurple,Theme.Sea,Theme.Dim };
        readonly string[] categories = { L.T("Shaders"),L.T("Pipelines"),L.T("DirectStorage"),L.T("Imágenes de caché"),
            L.T("Otras cachés"),L.T("Datos, partidas y perfiles"),L.T("Capturas"),L.T("Registros e informes"),
            L.T("Actualizaciones"),L.T("Recuperación"),L.T("Programa y otros") };
        readonly string protect = L.T("Se conservan cachés, partidas, perfiles, capturas, pruebas y copias de recuperación.");
        Inventory result;
        CancellationTokenSource pending;
        bool preview;
        Rectangle meter;

        static Label Field(string text,Font font,Color color)
        {
            Label label = Theme.Label(text,font,color);
            label.AutoSize = false;
            label.AutoEllipsis = true;
            label.TextAlign = ContentAlignment.MiddleLeft;
            label.UseMnemonic = false;
            return label;
        }
        internal StoragePane() : base("")
        {
            list.View = View.Details;
            list.FullRowSelect = list.ShowItemToolTips = true;
            list.HideSelection = list.MultiSelect = false;
            list.HeaderStyle = ColumnHeaderStyle.Nonclickable;
            list.BorderStyle = BorderStyle.None;
            list.Font = Theme.Body;
            list.BackColor = Theme.Panel;
            list.ForeColor = Theme.Text;
            list.HandleCreated += delegate { if (!SystemInformation.HighContrast) Theme.DarkScroll(list); };
            list.ItemChecked += delegate { if (preview && pending == null) UpdateSelection(); };
            list.SelectedIndexChanged += delegate
            {
                if (list.SelectedItems.Count > 0) detail.Text = list.SelectedItems[0].ToolTipText;
            };
            Controls.AddRange(new Control[] { title,total,info,list,detail,back,reload,review });
            back.Click += delegate { if (preview && pending == null) Render(false); else if (Back != null) Back(); };
            reload.Click += delegate
            {
                if (pending == null) MeasureNow();
                else { Cancel(); reload.Text=L.T("Medir de nuevo"); total.Text=L.T("Medición incompleta"); info.Text=L.T("Operación cancelada. Vuelve a medir para actualizar las cifras."); }
            };
            review.Click += delegate { if (!preview) Render(true); else Confirm(); };
            review.Enabled = false;
        }

        internal void Fit()
        {
            int p = Math.Min(Theme.S(26),Math.Max(4,Height/24));
            int w = Math.Max(1,Width-2*p);
            bool compact = Height < Theme.S(360);
            int row = Theme.S(compact ? 22 : 28);
            int h = Theme.S(compact ? 30 : 37);
            int y = Height-p-h;
            int gap = Theme.S(7);
            int bw = Math.Min(Theme.S(142),Math.Max(1,w/4));
            int action = Math.Min(Theme.S(228),Math.Max(1,w*40/100));
            back.SetBounds(p,y,bw,h);
            review.SetBounds(p+w-action,y,action,h);
            reload.SetBounds(review.Left-gap-Math.Min(Theme.S(164),w-bw-action-2*gap),y,
                Math.Max(1,Math.Min(Theme.S(164),w-bw-action-2*gap)),h);
            title.SetBounds(p,p,w,Theme.S(35));
            total.SetBounds(p,title.Bottom,w,row);
            meter = new Rectangle(p,total.Bottom+2,w,Theme.S(7));
            info.SetBounds(p,meter.Bottom+3,w,compact ? row : row+Theme.S(14));
            int foot = compact ? row : Theme.S(42);
            detail.SetBounds(p,y-foot-gap,w,foot);
            list.SetBounds(p,info.Bottom+gap,w,Math.Max(1,detail.Top-info.Bottom-gap));
            if (list.Columns.Count >= (preview ? 4 : 3))
            {
                int available = Math.Max(Theme.S(366),w-SystemInformation.VerticalScrollBarWidth-2);
                list.Columns[1].Width = Theme.S(110);
                list.Columns[2].Width = Theme.S(preview ? 156 : 96);
                list.Columns[0].Width = Math.Max(Theme.S(154),available-list.Columns[1].Width-list.Columns[2].Width);
                if (preview) list.Columns[3].Width = Theme.S(396);
            }
            Invalidate();
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            if (meter.Width <= 0) return;
            using (var b = new SolidBrush(Theme.Raised)) e.Graphics.FillRectangle(b,meter);
            if (result == null || result.Total == 0) return;
            double sum = 0;
            int x = meter.Left;
            for (int k=0;k<colors.Length;k++)
            {
                sum += result.Sizes[k];
                int end = meter.Left+(int)Math.Round(meter.Width*sum/result.Total);
                if (end > x)
                    using (var b = new SolidBrush(SystemInformation.HighContrast ? Theme.Text : colors[k]))
                        e.Graphics.FillRectangle(b,x,meter.Top,end-x,meter.Height);
                x = end;
            }
        }
        void Render(bool files)
        {
            preview = false;
            list.BeginUpdate();
            try
            {
                list.Items.Clear();
                list.Columns.Clear();
                list.CheckBoxes = files;
                list.Columns.Add(files ? L.T("Ruta") : L.T("Categoría"));
                list.Columns.Add(L.T("Tamaño"));
                list.Columns.Add(files ? L.T("Fecha local") : L.T("Archivos"));
                if (files) list.Columns.Add(L.T("Motivo y consecuencias"));
                if (files)
                {
                    foreach (var row in result.Review)
                    {
                        string date = row.Date.ToLocalTime().ToString("g");
                        var item = new ListViewItem(new[] { row.PathName,Inventory.Amount(row.Bytes),date,row.Reason });
                        item.Tag = row;
                        item.Checked = false;
                        item.ToolTipText = row.PathName + Environment.NewLine + row.Reason;
                        list.Items.Add(item);
                    }
                }
                else for (int i=0;i<categories.Length;i++)
                {
                    var item = new ListViewItem(new[] { categories[i],Inventory.Amount(result.Sizes[i]),result.Counts[i].ToString("N0") });
                    item.ForeColor = SystemInformation.HighContrast ? Theme.Text : colors[i];
                    item.ToolTipText = protect;
                    list.Items.Add(item);
                }
            }
            finally { list.EndUpdate(); }
            preview = files;
            title.Text = list.AccessibleName = files ? L.T("Revisar archivos") : L.T("Almacenamiento");
            total.Text = L.F("Uso {0}    ·    Libres en {1} {2}    ·    Recuperable {3}",Inventory.Amount(result.Total),
                Path.GetPathRoot(root),Inventory.Amount(result.Free),Inventory.Amount(result.Recoverable));
            back.Text = files ? L.T("Volver") : L.T("Inicio");
            reload.Text = L.T("Medir de nuevo");
            review.Text = files ? L.T("Eliminar selección") : L.T("Revisar archivos");
            review.Enabled = !files && result.Review.Count != 0;
            detail.Text = files ? L.T("Selecciona una fila para leer la ruta y el motivo. Marca solo lo que quieras eliminar.") : protect;
            info.Text = result.Restricted ? L.T("Mantenimiento inactivo. Se requiere una instalación válida y el juego cerrado.") :
                L.F("Tamaños lógicos. Omisiones {0}. Copias de play.log en pruebas protegidas {1}.",result.Omitted,result.PlayCopies);
            if (files) UpdateSelection();
            Fit();
            if (files) list.Focus();
        }
        List<Evidence> Chosen()
        {
            return list.CheckedItems.Cast<ListViewItem>().Select(i=>(Evidence)i.Tag).ToList();
        }
        void UpdateSelection()
        {
            var rows = Chosen();
            review.Enabled = rows.Count > 0;
            info.Text = L.F("Selección de {0} archivos · {1}. Eliminación permanente.",rows.Count,Inventory.Amount(rows.Sum(x=>x.Bytes)));
        }
        void Confirm()
        {
            var rows = Chosen();
            if (rows.Count == 0 || pending != null) return;
            if (MessageBox.Show(this,L.F("¿Eliminar definitivamente {0} archivos ({1})? Esta acción no se puede deshacer.",
                rows.Count,Inventory.Amount(rows.Sum(x=>x.Bytes))),L.T("Revisar archivos"),MessageBoxButtons.YesNo,
                MessageBoxIcon.Warning,MessageBoxDefaultButton.Button2) == DialogResult.Yes) Start(rows);
        }
        internal void Cancel()
        {
            var request = pending;
            pending = null;
            if (request != null) { request.Cancel(); request.Dispose(); }
        }
        internal void MeasureNow() { Start(null); }
        void Start(List<Evidence> rows)
        {
            Cancel();
            result = null;
            preview = false;
            review.Enabled = false;
            list.Clear();
            list.CheckBoxes = false;
            title.Text = L.T("Almacenamiento");
            total.Text = rows == null ? L.T("Midiendo archivos…") : L.T("Verificando selección…");
            detail.Text = protect;
            info.Text = L.T("Al volver a Inicio se cancela el trabajo pendiente.");
            back.Text = L.T("Inicio");
            reload.Text = L.T("Cancelar");
            Fit();
            Store settings;
            try { settings = Snapshot(); }
            catch (Exception e) { Failed(e.Message); return; }
            var request = pending = new CancellationTokenSource();
            CancellationToken stop = request.Token;
            ThreadPool.QueueUserWorkItem(delegate
            {
                Inventory map = null;
                int removed = 0;
                string error = null;
                try
                {
                    stop.ThrowIfCancellationRequested();
                    var paths = Inventory.Paths(settings);
                    if (rows != null)
                    {
                        var safe = rows.Where(r=>!paths.Any(path=>Inventory.Overlap(path,
                            Path.Combine(root,r.Purpose == "update" ? ".update" : "logs"))));
                        removed = Inventory.ApplySelection(root,safe,stop);
                    }
                    map = Inventory.Scan(root,paths,stop);
                }
                catch (OperationCanceledException) { return; }
                catch (Exception e) { error = e.Message; }
                if (stop.IsCancellationRequested) return;
                try
                {
                    BeginInvoke((MethodInvoker)delegate
                    {
                        if (pending != request || IsDisposed) return;
                        pending = null;
                        request.Dispose();
                        if (map == null) { Failed(error); return; }
                        result = map;
                        Render(false);
                        if (rows != null) detail.Text = L.F("Eliminados {0}. Omitidos por seguridad {1}.",removed,rows.Count-removed);
                    });
                }
                catch (InvalidOperationException) { }
            });
        }
        void Failed(string error)
        {
            reload.Text = L.T("Medir de nuevo");
            total.Text = L.T("Medición incompleta");
            info.Text = error;
        }
        protected override void Dispose(bool disposing)
        {
            if (disposing) Cancel();
            base.Dispose(disposing);
        }
    }
}
