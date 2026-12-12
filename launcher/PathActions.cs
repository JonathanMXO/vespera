// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Diagnostics;
using System.IO;
using System.Windows.Forms;

namespace Larp
{
    static class PathActions
    {
        public static string Resolve(Store store, string key)
        {
            string selected = Settings.SelectedPath(store, key);
            if (!string.IsNullOrEmpty(selected)) return selected;
            string runtime = Settings.LarpExe() ?? Application.ExecutablePath;
            if (key == "streamline_dir") return Path.Combine(Path.GetDirectoryName(runtime), "streamline");
            return Path.Combine(Settings.Root(runtime), key == "cache_dir" ? "cache" : key == "data_dir" ? "data" : "controls.ini");
        }

        public static void Menu(Control box, Func<string> path)
        {
            var menu = new ContextMenuStrip();
            var copy = menu.Items.Add(L.T("Copiar ruta completa"), null, delegate
            {
                try { Clipboard.SetText(path()); }
                catch (System.Runtime.InteropServices.ExternalException e) { MessageBox.Show(box, e.Message); }
            });
            string folder = null;
            var open = menu.Items.Add(L.T("Abrir carpeta"), null, delegate
            {
                if (!Directory.Exists(folder)) return;
                try { Process.Start("explorer.exe", "\"" + folder + "\""); }
                catch (Exception e) { MessageBox.Show(box, e.Message); }
            });
            menu.Opening += delegate
            {
                string full = path();
                folder = File.Exists(full) ? Path.GetDirectoryName(full) : full;
                copy.Enabled = !string.IsNullOrEmpty(full);
                open.Enabled = Directory.Exists(folder);
            };
            box.ContextMenuStrip = menu;
            box.Disposed += delegate { menu.Dispose(); };
        }

        internal static bool Valid(string[] paths, bool controls)
        {
            if (paths == null || paths.Length != 1 || !File.Exists(paths[0])) return false;
            string name = Path.GetFileName(paths[0]);
            return controls ? name.Equals("controls.ini", StringComparison.OrdinalIgnoreCase) :
                Path.GetExtension(name).Equals(".exe", StringComparison.OrdinalIgnoreCase);
        }

        public static void Drop(Control target, bool controls, Func<bool> enabled, Action<string> select)
        {
            target.AllowDrop = true;
            target.DragEnter += delegate(object sender, DragEventArgs e)
            {
                e.Effect = enabled() && e.Data.GetDataPresent(DataFormats.FileDrop) &&
                    (e.AllowedEffect & DragDropEffects.Copy) != 0 ? DragDropEffects.Copy : DragDropEffects.None;
            };
            target.DragDrop += delegate(object sender, DragEventArgs e)
            {
                if (!enabled()) return;
                string[] paths = e.Data.GetData(DataFormats.FileDrop) as string[];
                if (!Valid(paths, controls))
                {
                    MessageBox.Show(target, L.T(controls ? "Suelta solo un archivo controls.ini." : "Suelta un único archivo .exe."), "Vespera");
                    return;
                }
                string path = Path.GetFullPath(paths[0]);
                string prompt = L.F("¿Usar {0} como {1}?", Path.GetFileName(path),
                    L.T(controls ? "archivo de controles" : "ejecutable del juego")) + "\n\n" + path;
                if (!controls && !string.Equals(Path.GetFileName(path), GameExe.Name, StringComparison.OrdinalIgnoreCase))
                    prompt += "\n\n" + GameExe.Hint();
                if (MessageBox.Show(target, prompt, "Vespera", MessageBoxButtons.YesNo, MessageBoxIcon.Question,
                    MessageBoxDefaultButton.Button2) == DialogResult.Yes && enabled()) select(path);
            };
        }
    }
}
