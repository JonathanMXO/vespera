// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Runtime.InteropServices;

namespace Larp
{
    static class Taskbar
    {
        [ComImport, Guid("56FDF344-FD6D-11d0-958A-006097C9A090")]
        class TaskbarList { }

        [ComImport, Guid("EA1AFB91-9E28-4B86-90E9-9E9F8A5EEA84"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        interface ITaskbarList3
        {
            void HrInit();
            void AddTab(IntPtr h);
            void DeleteTab(IntPtr h);
            void ActivateTab(IntPtr h);
            void SetActiveAlt(IntPtr h);
            void MarkFullscreenWindow(IntPtr h, int full);
            void SetProgressValue(IntPtr h, ulong done, ulong total);
            void SetProgressState(IntPtr h, int state);
        }

        public static void Activity(IntPtr window, bool running)
        {
            ITaskbarList3 bar = null;
            try
            {
                bar = (ITaskbarList3)new TaskbarList();
                bar.HrInit();
                bar.SetProgressState(window, running ? 1 : 0);
            }
            catch (COMException) { } // Explorer may be unavailable.
            catch (InvalidCastException) { }
            finally { if (bar != null) Marshal.ReleaseComObject(bar); }
        }
    }
}
