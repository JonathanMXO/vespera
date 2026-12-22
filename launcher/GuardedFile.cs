// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using Microsoft.Win32.SafeHandles;

namespace Larp
{
    // Local DOS paths only. Keep each ancestor open without FILE_SHARE_DELETE
    // through the operation. Never turn a failed open into a path-based delete.
    sealed class GuardedFile : IDisposable
    {
        [StructLayout(LayoutKind.Sequential)]
        struct Info
        {
            internal uint Attributes, CreatedLow, CreatedHigh, AccessLow, AccessHigh,
                WriteLow, WriteHigh, Volume, SizeHigh, SizeLow, Links, IdHigh, IdLow;
        }
        [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
        static extern SafeFileHandle CreateFile(string path,uint access,uint share,IntPtr sa,uint creation,uint flags,IntPtr template);
        [DllImport("kernel32.dll",SetLastError=true)]
        static extern bool GetFileInformationByHandle(SafeFileHandle h,out Info info);
        [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]
        static extern uint GetFinalPathNameByHandle(SafeFileHandle h,StringBuilder buffer,uint size,uint flags);
        [DllImport("kernel32.dll",SetLastError=true)]
        static extern bool SetFileInformationByHandle(SafeFileHandle h,int kind,ref int remove,uint bytes);
        const uint Read = 0x80000000, Delete = 0x10000, NoFollow = 0x00200000, DirectoryFlag = 0x02000000;
        readonly List<SafeFileHandle> parents = new List<SafeFileHandle>();
        SafeFileHandle file;
        internal FileStream Stream;
        internal string Stamp, Id;
        internal DateTime Written;
        internal long Length;
        internal uint Links;
        internal static readonly StringComparer Equal = StringComparer.OrdinalIgnoreCase;
        internal static bool Inside(string root,string path)
        {
            return path.StartsWith(root.TrimEnd('\\')+"\\",StringComparison.OrdinalIgnoreCase);
        }
        internal static string Local(string path)
        {
            if (string.IsNullOrEmpty(path) || path.Length < 4 || path[1] != ':' || path[2] != '\\' ||
                path.IndexOf(':',2) >= 0 || path.IndexOf('/') >= 0 || path.EndsWith("\\",StringComparison.Ordinal) ||
                !Equal.Equals(path,Path.GetFullPath(path))) throw new IOException(L.T("Ruta no admitida."));
            foreach (string piece in path.Substring(3).Split('\\'))
                if (piece.Length == 0 || piece.EndsWith(".",StringComparison.Ordinal) || piece.EndsWith(" ",StringComparison.Ordinal))
                    throw new IOException(L.T("Ruta no admitida."));
            return path;
        }
        static IOException Failure() { return new IOException(new Win32Exception(Marshal.GetLastWin32Error()).Message); }
        static Info Verify(SafeFileHandle h,string path,bool directory)
        {
            if (h.IsInvalid) throw Failure();
            Info info;
            if (!GetFileInformationByHandle(h,out info)) throw Failure();
            var text = new StringBuilder(1024);
            uint n = GetFinalPathNameByHandle(h,text,(uint)text.Capacity,0);
            if (n == 0 || n >= text.Capacity || !Equal.Equals(text.ToString(),@"\\?\"+path) ||
                (info.Attributes & 0x400) != 0 || ((info.Attributes & 16) != 0) != directory ||
                (!directory && (info.IdLow | info.IdHigh) == 0))
                throw new IOException(L.T("Ruta o vínculo no verificable."));
            return info;
        }
        internal static GuardedFile Pin(string directory,bool create)
        {
            Local(directory);
            var scope = new GuardedFile();
            try
            {
                string current = directory.Substring(0,2);
                foreach (string part in directory.Substring(3).Split('\\'))
                {
                    current += "\\"+part;
                    if (create && !Directory.Exists(current)) Directory.CreateDirectory(current);
                    SafeFileHandle h = CreateFile(current,0x80,1,IntPtr.Zero,3,DirectoryFlag|NoFollow,IntPtr.Zero);
                    scope.parents.Add(h);
                    Verify(h,current,true);
                }
                return scope;
            }
            catch { scope.Dispose(); throw; }
        }
        // Enumeration already holds the parent chain. An identity-only open
        // does not read file contents, even for a cache containing many entries.
        internal static GuardedFile Inspect(string path)
        {
            var item = new GuardedFile();
            try { item.Open(path,0x80,7); return item; }
            catch { item.Dispose(); throw; }
        }
        internal static GuardedFile Lock(string path,bool remove)
        {
            return Access(path,remove,false);
        }
        // The detached child keeps its inherited handle. Validate before truncation.
        internal static FileStream SessionOutput(string path, SafeFileHandle handle)
        {
            if (Verify(handle,path,false).Links != 1) throw new IOException(L.T("Archivo con varios vínculos."));
            var stream = new FileStream(handle,FileAccess.Write);
            try { stream.SetLength(0); return stream; }
            catch { stream.Dispose(); throw; }
        }
        internal static GuardedFile Access(string path,bool remove,bool shared)
        {
            return OpenRead(path,remove,shared ? 1u : 0u);
        }
        // Informational comparison only. Let a detached launch replace play.log immediately.
        internal static GuardedFile ReadLive(string path) { return OpenRead(path,false,7); }
        static GuardedFile OpenRead(string path,bool remove,uint share)
        {
            var item = Pin(Path.GetDirectoryName(Local(path)),false);
            try
            {
                item.Open(path,Read | (remove ? Delete : 0u),share);
                if (item.Links != 1) throw new IOException(L.T("Archivo con varios vínculos."));
                item.Stream = new FileStream(item.file,FileAccess.Read,65536,false);
                return item;
            }
            catch { item.Dispose(); throw; }
        }
        void Open(string path,uint access,uint share)
        {
            file = CreateFile(path,access,share,IntPtr.Zero,3,NoFollow,IntPtr.Zero);
            Info i = Verify(file,path,false);
            Length = ((long)i.SizeHigh<<32) | i.SizeLow;
            Written = DateTime.FromFileTimeUtc(((long)i.WriteHigh<<32) | i.WriteLow);
            Id = i.Volume.ToString("X8")+i.IdHigh.ToString("X8")+i.IdLow.ToString("X8");
            Stamp = Id+i.CreatedHigh.ToString("X8")+i.CreatedLow.ToString("X8")+
                i.WriteHigh.ToString("X8")+i.WriteLow.ToString("X8")+Length.ToString("X16");
            Links = i.Links;
        }
        internal static string Hash(Stream input,CancellationToken stop)
        {
            using (var sha = SHA256.Create())
            {
                byte[] buf = new byte[65536];
                for (;;)
                {
                    stop.ThrowIfCancellationRequested();
                    int count = input.Read(buf,0,buf.Length);
                    if (count == 0) break;
                    sha.TransformBlock(buf,0,count,buf,0);
                }
                sha.TransformFinalBlock(buf,0,0);
                return BitConverter.ToString(sha.Hash).Replace("-","");
            }
        }
        internal string Proof(CancellationToken stop)
        {
            Stream.Position = 0;
            return Stamp + Hash(Stream,stop);
        }
        // Both the decision and the disposition refer to the open object.
        internal void Remove(string path,string expected,CancellationToken stop)
        {
            if (Proof(stop) != expected || Verify(file,path,false).Links != 1)
                throw new IOException(L.T("El archivo cambió."));
            stop.ThrowIfCancellationRequested();
            int yes = 1;
            if (!SetFileInformationByHandle(file,4,ref yes,4)) throw Failure();
        }
        internal static void EmptyFolder(string root,string path)
        {
            if (!Inside(root,Local(path))) return;
            using (Pin(Path.GetDirectoryName(path),false))
            using (var h = CreateFile(path,Delete|0x80,0,IntPtr.Zero,3,DirectoryFlag|NoFollow,IntPtr.Zero))
            {
                Verify(h,path,true);
                int yes = 1; // Windows refuses nonempty directories.
                if (!SetFileInformationByHandle(h,4,ref yes,4)) throw Failure();
            }
        }
        internal static bool Package(string root)
        {
            try
            {
                using (Pin(root,false))
                {
                    for (var dir = new DirectoryInfo(root); dir != null; dir = dir.Parent)
                    {
                        string git = Path.Combine(dir.FullName,".git");
                        if (!Evidence.Gone(git) || !Evidence.Gone(Path.Combine(dir.FullName,"Cargo.toml"))) return false;
                    }
                    using (var exe = Inspect(Path.Combine(root,"vespera-launcher.exe")))
                    using (var version = Inspect(Path.Combine(root,"VERSION")))
                        return exe.Links == 1 && version.Links == 1 && MainForm.CanUpdate(root);
                }
            }
            catch (Exception) { return false; }
        }
        public void Dispose()
        {
            if (Stream != null) Stream.Dispose();
            if (file != null) file.Dispose();
            for (int i=parents.Count-1;i>=0;i--) parents[i].Dispose();
            parents.Clear();
        }
    }
}
