// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace Larp
{
    static class Instance
    {
        const string Marker = "VesperaLauncher-3f9a.Activate";
        static readonly int message = RegisterWindowMessage(Marker);
        delegate bool Visit(IntPtr hwnd, IntPtr state);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int RegisterWindowMessage(string text);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool SetProp(IntPtr h, string key, IntPtr value);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetProp(IntPtr h, string key);
        [DllImport("user32.dll")] static extern bool EnumWindows(Visit callback, IntPtr state);
        [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, int msg, IntPtr w, IntPtr l);
        [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
        [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] static extern IntPtr GetLastActivePopup(IntPtr h);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
        [DllImport("user32.dll")] static extern bool FlashWindow(IntPtr h, bool invert);
        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);

        public static bool IsRequest(int msg) { return message != 0 && msg == message; }
        public static void Register(IntPtr hwnd) { SetProp(hwnd, Marker, new IntPtr(1)); }
        public static void Signal(IntPtr h) { FlashWindow(h, true); }

        public static void Request()
        {
            EnumWindows(delegate(IntPtr h, IntPtr state)
            {
                if (GetProp(h, Marker) == IntPtr.Zero) return true;
                PostMessage(h, message, IntPtr.Zero, IntPtr.Zero);
                return false;
            }, IntPtr.Zero);
        }

        public static void ShowDialogOrOwner(Form form)
        {
            if (!form.Visible) form.Show();
            if (form.WindowState == FormWindowState.Minimized) Native.ShowWindow(form.Handle, 9);
            IntPtr modal = GetLastActivePopup(form.Handle);
            if (!SetForegroundWindow(IsWindowVisible(modal) ? modal : form.Handle)) Signal(form.Handle);
        }

        public static bool Foreground(int id)
        {
            int pid;
            GetWindowThreadProcessId(GetForegroundWindow(), out pid);
            return pid == id;
        }

        internal static bool SameFile(string runtime, string path)
        {
            return !string.IsNullOrEmpty(runtime) && !string.IsNullOrEmpty(path) &&
                string.Equals(Path.GetFullPath(runtime), Path.GetFullPath(path), StringComparison.OrdinalIgnoreCase);
        }

        public static bool OfferReturn(string runtime)
        {
            if (runtime == null) return false;
            bool unavailable = false;
            Process[] candidates = Process.GetProcessesByName(Path.GetFileNameWithoutExtension(runtime));
            try
            {
                foreach (Process p in candidates)
                {
                    try
                    {
                        if (!SameFile(runtime, p.MainModule.FileName)) continue;
                        IntPtr hwnd = p.MainWindowHandle;
                        if (hwnd == IntPtr.Zero) { unavailable = true; continue; }
                        if (!Foreground(p.Id) && MessageBox.Show(L.T("Hay una partida activa. ¿Volver al juego?"),
                            "Vespera", MessageBoxButtons.YesNo, MessageBoxIcon.Question) == DialogResult.Yes)
                        {
                            int pid;
                            GetWindowThreadProcessId(hwnd, out pid);
                            if (!p.HasExited && pid == p.Id)
                            {
                                Native.ShowWindow(hwnd, 9);
                                SetForegroundWindow(hwnd);
                            }
                        }
                        return true;
                    }
                    catch (InvalidOperationException) { }
                    catch (System.ComponentModel.Win32Exception) { unavailable = true; }
                }
            }
            finally { foreach (Process p in candidates) p.Dispose(); }
            if (unavailable) MessageBox.Show(L.T("Hay una sesión en curso. No se pudo identificar su ventana."), "Vespera");
            return unavailable;
        }
    }
}
