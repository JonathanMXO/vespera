// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Text;
using System.Windows.Forms;

namespace Larp
{
    sealed class StickKeys
    {
        internal readonly Dictionary<string, List<int>> Codes = new Dictionary<string, List<int>>();
        internal readonly Dictionary<string, string> Labels = new Dictionary<string, string>();
        public string Profile, FileName;

        public static StickKeys Read(string output)
        {
            var result = new StickKeys();
            foreach (string raw in output.Split('\n'))
            {
                string line = raw.TrimEnd('\r');
                int eq = line.IndexOf('=');
                if (eq < 0) continue;
                string key = line.Substring(0, eq), value = line.Substring(eq + 1);
                if (key == "sticks-v1") { result.Profile = value; continue; }
                if (result.Profile == null) continue;
                if (key == "file") { result.FileName = value; continue; }
                var codes = new List<int>();
                var labels = new List<string>();
                foreach (string entry in value.Split('|'))
                {
                    int pos = entry.IndexOf(':'), vk;
                    if (pos < 1 || !int.TryParse(entry.Substring(0, pos), out vk) || vk <= 0 || vk > 255) continue;
                    codes.Add(vk);
                    labels.Add(entry.Substring(pos + 1));
                }
                result.Codes[key] = codes;
                result.Labels[key] = labels.Count == 0 ? "—" : string.Join("/", labels.ToArray());
            }
            foreach (string k in new[] { "up","left","down","right","rs_up","rs_left","rs_down","rs_right","walk","left_drag","right_drag","mouse" })
                if (!result.Codes.ContainsKey(k)) return null;
            return result;
        }

        // A fixed, local exercise, never used as a runtime profile or saved in controls.ini.
        public static StickKeys Practice()
        {
            var demo = new StickKeys { Profile = "practice" };
            string[] directions = { "up","left","down","right","rs_up","rs_left","rs_down","rs_right" };
            const string keys = "WASDIJKL";
            for (int i=0; i<directions.Length; i++)
            {
                demo.Codes[directions[i]] = new List<int> { keys[i] };
                demo.Labels[directions[i]] = keys[i].ToString();
            }
            return demo;
        }

        public PointF Vector(string prefix, HashSet<int> held)
        {
            Func<string, int> on = k => Codes[prefix + k].Exists(held.Contains) ? 1 : 0;
            float x = on("right") - on("left"), y = on("down") - on("up");
            float divisor = Math.Max(1, (float)Math.Sqrt(x*x + y*y));
            return new PointF(x / divisor, y / divisor);
        }
    }

    sealed class KeyPreviewForm : ScaledForm
    {
        readonly HashSet<int> held = new HashSet<int>();
        readonly Button edit = Theme.Button(L.T("Editar controls.ini"), false);
        readonly Label info = Theme.Label("", Theme.Help, Theme.Text);
        StickKeys layout;

        public KeyPreviewForm(ProcessStartInfo start)
        {
            AutoScaleMode = AutoScaleMode.None;
            Text = L.T("Vista previa de teclas");
            StartPosition = FormStartPosition.CenterParent;
            ClientSize = new Size(748, 524);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MinimizeBox = MaximizeBox = false;
            KeyPreview = true;
            info.AutoSize = false;
            info.Font = Theme.Body;
            info.SetBounds(30, 362, 688, 92);
            info.UseMnemonic = false;
            edit.SetBounds(28, 462, 220, 36);
            edit.Enabled = false;
            edit.Click += delegate
            {
                try { Process.Start("notepad.exe", "\"" + layout.FileName + "\""); }
                catch (Exception ex) { info.Text = ex.Message; }
            };
            Button close = Theme.Button(L.T("Cerrar"), false);
            close.SetBounds(576, 462, 144, 36);
            var clear = Theme.Button(L.T("Centrar sticks"),Theme.RefreshMark);
            clear.SetBounds(382,462,182,36);
            clear.Click += delegate { held.Clear(); Invalidate(); };
            Controls.Add(clear);
            close.DialogResult = DialogResult.Cancel;
            CancelButton = close;
            Controls.AddRange(new Control[] { info, edit, close });
            info.Text = L.T("Leyendo los controles…");
            Shown += delegate
            {
                if (start == null) { Bind(null); return; }
                start.CreateNoWindow = true;
                start.RedirectStandardOutput = true;
                start.StandardOutputEncoding = Encoding.UTF8;
                System.Threading.ThreadPool.QueueUserWorkItem(delegate
                {
                    StickKeys result = null;
                    try
                    {
                        using (Process p = Process.Start(start))
                        {
                            // Drain stdout while waiting. A blocked configuration file must not stall the dialog.
                            var output = p.StandardOutput.ReadToEndAsync();
                            if (p.WaitForExit(3000) && p.ExitCode == 0 && output.Wait(500))
                                result = StickKeys.Read(output.Result);
                        }
                    }
                    catch (Exception) { }
                    try { BeginInvoke((MethodInvoker)delegate { Bind(result); }); }
                    catch (InvalidOperationException) { }
                });
            };
            Deactivate += delegate { held.Clear(); Invalidate(); };
        }

        void Bind(StickKeys value)
        {
            held.Clear();
            layout = value ?? StickKeys.Practice();
            edit.Enabled = edit.Visible = value != null && File.Exists(layout.FileName);
            edit.AccessibleDescription = layout.FileName;
            if (value == null)
            {
                info.Text = L.T("Usa WASD e IJKL a la vez. La R circular representa el stick derecho. Suelta las teclas para volver al centro.") +
                    "\n\n" + L.T("Ejercicio local · No se han leído tus asignaciones. Para verlas y editarlas necesitas un motor compatible.");
                Invalidate();
                return;
            }
            var labels = layout.Labels;
            info.Text = L.T("La R circular indica el stick derecho. Prueba las teclas de ambos lados a la vez.") + "\n" +
                L.F("Paso suave · {0}     Arrastre izquierdo · {1}     Arrastre derecho · {2}", labels["walk"], labels["left_drag"], labels["right_drag"]) +
                "\n" + L.F("Para arrastrar, mantén la tecla o el botón y mueve el ratón. Modificador derecho · {0}", labels["mouse"]);
            Invalidate();
        }

        protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
        {
            Keys code = keyData & Keys.KeyCode;
            if (layout != null && ContainsFocus && code != Keys.Escape && code != Keys.Tab)
                foreach (var keys in layout.Codes.Values)
                    if (keys.Contains((int)code))
                    {
                        if (held.Add((int)code)) Invalidate();
                        return true;
                    }
            return base.ProcessCmdKey(ref msg, keyData);
        }

        protected override void OnKeyDown(KeyEventArgs e)
        {
            if (layout != null && ContainsFocus && held.Add(e.KeyValue)) Invalidate();
            base.OnKeyDown(e);
        }
        protected override void OnKeyUp(KeyEventArgs e)
        {
            if (held.Remove(e.KeyValue)) Invalidate();
            base.OnKeyUp(e);
        }
        static int S(int n) { return Theme.S(n); }

        protected override void OnPaintBackground(PaintEventArgs e) { e.Graphics.Clear(Theme.Back); }

        static void Center(Graphics g, string text, Font font, Rectangle box, Color color)
        {
            TextRenderer.DrawText(g,text,font,box,color,TextFormatFlags.NoPrefix | TextFormatFlags.SingleLine |
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            if (layout == null) return;
            Graphics g = e.Graphics;
            g.SmoothingMode = System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
            bool demo = layout.Profile == "practice";
            string profile = demo ? L.T("Práctica sin motor") :
                L.T(layout.Profile == "classic" ? "Clásico" : layout.Profile == "modern" ? "Moderno" : "Perfil personalizado");
            TextRenderer.DrawText(g,L.T("Controles"), Theme.Head,new Point(S(24),S(18)),Theme.Text);
            var badge = new Rectangle(S(492), S(18), S(228), S(30));
            Theme.FillRound(g,badge,S(14),Theme.Panel,Theme.Border);
            Center(g,profile,Theme.Strong,badge,demo ? Theme.AccentSoft : Theme.Good);
            DrawPad(g, false);
            DrawPad(g, true);
        }

        void DrawPad(Graphics g, bool right)
        {
            string prefix = right ? "rs_" : "";
            int x = S(right ? 551 : 197), y = S(198), r = S(55);
            Color color = SystemInformation.HighContrast ? Theme.Text :
                right ? Color.FromArgb(117,225,222) : Theme.AccentSoft;
            Rectangle card = new Rectangle(x-S(169),S(66),S(338),S(273));
            Theme.FillRound(g,card,S(14),Theme.Surface,Theme.Border);
            Center(g,L.T(right ? "Derecho" : "Izquierdo").ToUpperInvariant(),Theme.Caption,
                new Rectangle(card.X,card.Y+S(10),card.Width,S(20)),color);
            var pos = layout.Vector(prefix,held);
            int dx=(int)Math.Round(pos.X*r), dy=(int)Math.Round(pos.Y*r);
            using (var fill = new SolidBrush(Theme.Panel)) g.FillEllipse(fill,x-r,y-r,2*r,2*r);
            using (var dim = new Pen(Theme.Border,Math.Max(1,S(1))))
            using (var ink = new Pen(color,Math.Max(1,S(2))))
            {
                g.DrawLine(dim,x-r,y,x+r,y);
                g.DrawLine(dim,x,y-r,x,y+r);
                g.DrawEllipse(dim,x-r/2,y-r/2,r,r);
                g.DrawEllipse(ink,x-r,y-r,2*r,2*r);
                g.DrawLine(ink,x,y,x+dx,y+dy);
            }
            int d=S(10);
            using (var glow=new SolidBrush(Color.FromArgb(55,color))) g.FillEllipse(glow,x+dx-2*d,y+dy-2*d,4*d,4*d);
            using (var dot=new SolidBrush(color)) g.FillEllipse(dot,x+dx-d,y+dy-d,2*d,2*d);
            string[] dirs = { "up","left","down","right" };
            for(int i=0;i<4;i++)
            {
                string key=prefix+dirs[i], caption=layout.Labels[key];
                bool on=layout.Codes[key].Exists(held.Contains);
                int cx=x+(i==1 ? -S(117) : i==3 ? S(117) : 0);
                int cy=y+(i==0 ? -S(81) : i==2 ? S(81) : 0);
                int w=Math.Min(S(88),Math.Max(S(44),TextRenderer.MeasureText(caption,Theme.Strong).Width+S(18)));
                Rectangle cap=new Rectangle(cx-w/2,cy-S(15),w,S(30));
                Theme.FillRound(g,cap,S(7),on ? color : Theme.Raised,on ? color : Theme.Border);
                Center(g,caption,Theme.Strong,cap,on ? Theme.Back : Theme.Text);
            }
            Center(g, Math.Abs(dx)+Math.Abs(dy)==0 ? L.T("Centrado") : L.T("En movimiento"),
                Theme.Help,new Rectangle(card.X,S(302),card.Width,S(25)),Math.Abs(dx)+Math.Abs(dy)==0 ? Theme.Dim : color);
        }
    }
}
