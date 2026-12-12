// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Diagnostics;
using System.IO;
using System.Windows.Forms;

namespace Larp
{
    sealed class SessionResult
    {
        readonly string path, details;
        public readonly string Summary;
        public SessionResult(string path, int code)
        {
            this.path = path;
            Summary = code == 0 ? L.T("Partida finalizada · Ver registro") : L.T("Partida interrumpida · Ver detalles");
            details = L.F("Vespera terminó (código {0}).", code) + Environment.NewLine + path;
            if (code != 0) details += Environment.NewLine + LastError(path);
        }

        public static string LastError(string file)
        {
            const int limit = 64 * 1024;
            try
            {
                using (var f = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                {
                    if (f.Length > limit) f.Seek(-limit, SeekOrigin.End);
                    bool partial = f.Length > limit;
                    using (var reader = new StreamReader(f))
                    {
                        if (partial) reader.ReadLine();
                        string last = "", line;
                        while ((line = reader.ReadLine()) != null)
                            if (line.StartsWith("Error: ", StringComparison.Ordinal)) last = line.Substring(7);
                        return last;
                    }
                }
            }
            catch (IOException) { return ""; }
            catch (UnauthorizedAccessException) { return ""; }
        }

        public void Open(Form owner, Control anchor)
        {
            var menu = new ContextMenuStrip();
            menu.Items.Add(L.T("Ver registro de sesión"), null, delegate
            {
                try { Process.Start("notepad.exe", "\"" + path + "\""); }
                catch (Exception ex) { MessageBox.Show(owner, ex.Message, Summary); }
            });
            menu.Items.Add(L.T("Ver detalles"), null, delegate { MessageBox.Show(owner, details, Summary); });
            menu.Items.Add(L.T("Copiar detalles"), null, delegate
            {
                try { Clipboard.SetText(details); }
                catch (System.Runtime.InteropServices.ExternalException ex) { MessageBox.Show(owner, ex.Message, Summary); }
            });
            var report = owner.Controls["SessionReport"] as Button;
            if (report != null) menu.Items.Add(L.T("Preparar registros para reportar"), null, delegate { report.PerformClick(); });
            menu.Closed += delegate { owner.BeginInvoke((MethodInvoker)delegate { menu.Dispose(); }); };
            menu.Show(anchor, System.Drawing.Point.Empty, ToolStripDropDownDirection.AboveRight);
        }
    }
}
