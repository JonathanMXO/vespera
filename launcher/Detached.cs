// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace Larp
{
    // The child owns its log handles. No console, pipe reader or launcher process is needed.
    static class Detached
    {
        [StructLayout(LayoutKind.Sequential)]
        struct StartupInfo
        {
            public int Size;
            public IntPtr Reserved, Desktop, Title;
            public uint X, Y, Width, Height, Columns, Rows, Fill, Flags;
            public ushort Show, ReservedBytes;
            public IntPtr ReservedData, Input, Output, Error;
        }

        [StructLayout(LayoutKind.Sequential)]
        struct ProcessInfo
        {
            public IntPtr Process, Thread;
            public uint ProcessId, ThreadId;
        }

        [StructLayout(LayoutKind.Sequential)]
        struct SecurityAttributes
        {
            public int Size;
            public IntPtr Descriptor;
            public int Inherit;
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern SafeFileHandle CreateFile(string name, uint access, uint share,
            ref SecurityAttributes security, uint disposition, uint flags, IntPtr template);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern bool CreateProcess(string application, StringBuilder command, IntPtr processSecurity,
            IntPtr threadSecurity, bool inheritHandles, uint flags, IntPtr environment, string directory,
            ref StartupInfo startup, out ProcessInfo process);

        [DllImport("kernel32.dll")]
        static extern bool CloseHandle(IntPtr handle);

        // Returns the child's process id.
        public static int Start(ProcessStartInfo start, string logPath, string priority)
        {
            const uint useStdHandles = 0x100, unicodeEnvironment = 0x400, noWindow = 0x08000000;
            uint priorityClass = priority == "high" ? 0x80u : priority == "above" ? 0x8000u : 0x20u;
            List<string> names = new List<string>();
            foreach (string key in start.EnvironmentVariables.Keys) names.Add(key);
            names.Sort(StringComparer.OrdinalIgnoreCase);
            StringBuilder block = new StringBuilder();
            foreach (string key in names) block.Append(key).Append('=').Append(start.EnvironmentVariables[key]).Append('\0');
            // StringToHGlobalUni supplies the second terminating NUL.
            SecurityAttributes security = new SecurityAttributes { Size = Marshal.SizeOf(typeof(SecurityAttributes)), Inherit = 1 };
            using (SafeFileHandle input = CreateFile("NUL", 0x80000000, 3, ref security, 3, 0, IntPtr.Zero))
            using (GuardedFile.Pin(Path.GetDirectoryName(GuardedFile.Local(logPath)),false))
            using (SafeFileHandle handle = CreateFile(logPath,0x40000080,1,ref security,4,0x00200000,IntPtr.Zero))
            using (FileStream output = GuardedFile.SessionOutput(logPath,handle))
            {
                if (input.IsInvalid) throw new Win32Exception();
                StartupInfo startup = new StartupInfo { Size = Marshal.SizeOf(typeof(StartupInfo)), Flags = useStdHandles,
                    Input = input.DangerousGetHandle(), Output = output.SafeFileHandle.DangerousGetHandle(),
                    Error = output.SafeFileHandle.DangerousGetHandle() };
                StringBuilder command = new StringBuilder("\"" + start.FileName + "\" " + start.Arguments);
                IntPtr env = Marshal.StringToHGlobalUni(block.ToString());
                try
                {
                    ProcessInfo child;
                    if (!CreateProcess(start.FileName, command, IntPtr.Zero, IntPtr.Zero, true,
                        unicodeEnvironment | noWindow | priorityClass, env, start.WorkingDirectory, ref startup, out child))
                        throw new Win32Exception();
                    CloseHandle(child.Thread);
                    CloseHandle(child.Process);
                    return (int)child.ProcessId;
                }
                finally { Marshal.FreeHGlobal(env); }
            }
        }
    }
}
