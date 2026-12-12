// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Drawing;
using System.IO;
using System.Windows.Forms;
using Microsoft.Win32;

namespace Larp
{
    sealed class DesktopFacts
    {
        public readonly string Card, Cpu, Memory, Ram, Threads, Capability;
        public readonly bool CompactNvidia;

        public DesktopFacts()
        {
            double gb;
            string card = Machine.Card(out gb);
            Card = card ?? L.T("GPU sin detectar");
            Cpu = L.T("Procesador sin detectar");
            try
            {
                string cpu = Registry.GetValue(@"HKEY_LOCAL_MACHINE\HARDWARE\DESCRIPTION\System\CentralProcessor\0","ProcessorNameString",null) as string;
                if (!string.IsNullOrWhiteSpace(cpu)) Cpu = cpu.Trim().Replace("(R)","").Replace("(TM)","");
            }
            catch (System.Security.SecurityException) { }
            catch (UnauthorizedAccessException) { }
            catch (IOException) { }
            CompactNvidia = card != null && Machine.Nvidia(card) && gb > 0 && gb <= 6.5;
            Memory = Amount(gb);
            Ram = Amount(Machine.RamGB());
            Threads = Environment.ProcessorCount.ToString();
            int max;
            string fg = Machine.FrameGeneration(card,gb,out max);
            Capability = fg == null ? L.T("Generación sin confirmar") :
                L.F("Según modelo  ·  {0}  ·  hasta {1}×",fg.ToUpperInvariant(),max);
        }

        public static string Amount(double gb) { return gb > 0 ? gb.ToString("0.#") + " GB" : "—"; }
        public string Report()
        {
            return "GPU    " + Card + "\r\nCPU    " + Cpu + "\r\nVRAM    " + Memory + "    /    RAM    " + Ram +
                "    /    " + L.T("Hilos") + "    " + Threads + "\r\n" + Capability +
                "\r\nResizable BAR    " + L.T("Sin verificar") + "\r\n" +
                L.T("Motor") + "    " + (Settings.LarpExe()==null ? L.T("Sin instalar") : L.T("Detectado")) +
                "\r\n" + L.T("Versión") + "    " + Version();
        }
        static string Version()
        {
            string v = Updater.Installed(Application.StartupPath);
            return v == "0" ? L.T("Desarrollo") : v;
        }

        public void Open(Form owner) { Show(owner,false); }
        public void About(Form owner) { Show(owner,true); }
        void Show(Form owner, bool about)
        {
            using (var f = new ScaledForm())
            {
                f.StartPosition = FormStartPosition.CenterParent;
                f.AutoScaleMode = AutoScaleMode.None;
                f.FormBorderStyle = FormBorderStyle.FixedDialog;
                f.MinimizeBox = f.MaximizeBox = false;
                f.ClientSize = new Size(610,360);
                f.Text = about ? L.T("Acerca de Vespera") : L.T("Diagnóstico del equipo");
                Theme.Header(f,24,24,about ? "VESPERA" : L.T("TU EQUIPO"),"VICE NOIR · " + Version());
                string content = about ? L.F("Vespera por {0}. Usa tu propia copia del juego.", MainForm.Author) +
                    "\r\n\r\n" + L.T("Alt+1   Inicio     Alt+2   Imagen     Alt+3   Controles     Alt+4   Avanzado") +
                    "\r\n" + L.T("Ctrl+F   Buscar     Ctrl+Z   Deshacer     F1   Ayuda") : Report();
                var text = new TextBox { ReadOnly = true, Multiline = true, BackColor = Theme.Surface,
                    ForeColor = Theme.Text, Font = Theme.Body, Text = content, BorderStyle = BorderStyle.None,
                    AccessibleName = f.Text, ScrollBars = ScrollBars.Vertical };
                text.SetBounds(30,105,550,162);
                var close = Theme.Button(L.T("Cerrar"), false);
                close.SetBounds(454,295,128,38);
                close.DialogResult = DialogResult.Cancel;
                f.CancelButton = close;
                f.Controls.AddRange(new Control[] { text, close });
                if (!about)
                {
                    var save = Theme.Button(L.T("Exportar diagnóstico"),Theme.ShareMark);
                    save.SetBounds(24,295,250,38);
                    save.Click += delegate
                    {
                        using (var dlg = new SaveFileDialog { Filter = "TXT|*.txt", FileName = "Vespera.txt", OverwritePrompt = true })
                        {
                            if (dlg.ShowDialog(f) != DialogResult.OK) return;
                            try { File.WriteAllText(dlg.FileName, content); save.Text = L.T("Diagnóstico guardado"); }
                            catch (Exception ex) { MessageBox.Show(f,ex.Message); }
                        }
                    };
                    f.Controls.Add(save);
                }
                f.ShowDialog(owner);
            }
        }
    }
}
