// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Threading;
using System.Windows.Forms;

namespace Larp
{
    static partial class Updater
    {
        internal const long Margin = 32L << 20;
        internal static long DownloadBytes(long size) { return checked(size + Margin); }
        internal static long StageBytes(long unpacked,long recovery,long helper)
        {
            // Worst case: expanded payload, one extra installation copy,
            // recovery of existing files and helper. The ZIP is already on disk.
            return checked(2*unpacked+recovery+helper+Margin);
        }
        internal static long Available(string root)
        {
            return new DriveInfo(Path.GetPathRoot(GuardedFile.Local(root))).AvailableFreeSpace;
        }
        static void Require(string root,long needed)
        {
            long free = Available(root);
            if (free < needed) throw new IOException(L.F("Espacio insuficiente. Se necesitan {0} y hay {1}.",
                Inventory.Amount(needed), Inventory.Amount(free)));
        }
        static void WriteNew(string path,byte[] bytes)
        {
            using (var output = new FileStream(path,FileMode.CreateNew,FileAccess.Write,FileShare.None))
            {
                output.Write(bytes,0,bytes.Length);
                output.Flush(true);
            }
        }
        static string SaveDownload(Release release,string root,byte[] bytes)
        {
            string dir = Path.Combine(root,".update",Guid.NewGuid().ToString("N"));
            using (GuardedFile.Pin(dir,true))
            {
                Require(root,DownloadBytes(bytes.LongLength));
                WriteNew(Path.Combine(dir,"signed.txt"),release.Description);
                WriteNew(Path.Combine(dir,"signed.sig"),release.Signature);
                string zip = Path.Combine(dir,"release.zip");
                WriteNew(zip,bytes);
                return zip;
            }
        }
        static byte[] Small(string path,List<Evidence> files)
        {
            using (var f = GuardedFile.Lock(path,false))
            {
                if (f.Length <= 0 || f.Length > MostText) throw new InvalidDataException();
                if (files != null) files.Add(Evidence.Capture(path,f,CancellationToken.None));
                f.Stream.Position=0;
                return new BinaryReader(f.Stream,Encoding.UTF8,true).ReadBytes((int)f.Length);
            }
        }
        // The new process does not trust staging, the previous process's
        // verification, or a list of files found by walking a directory.
        static Release VerifyPackage(string operation,GuardedFile zip,List<Evidence> files)
        {
            byte[] text = Small(Path.Combine(operation,"signed.txt"),files);
            if (!Signed(text,Small(Path.Combine(operation,"signed.sig"),files),PublicKey)) throw new InvalidDataException();
            var release = Parse(Encoding.UTF8.GetString(text));
            if (release == null || zip.Length != release.Size ||
                !GuardedFile.Equal.Equals(GuardedFile.Hash(zip.Stream,CancellationToken.None),release.Sha256))
                throw new InvalidDataException();
            zip.Stream.Position = 0;
            return release;
        }
        internal static string Relative(string name)
        {
            string rel = name.Replace('/','\\');
            if (rel.EndsWith("\\",StringComparison.Ordinal)) rel=rel.Substring(0,rel.Length-1);
            foreach (string part in rel.Split('\\'))
                if (part.Length == 0 || part.EndsWith(".",StringComparison.Ordinal) ||
                    part.EndsWith(" ",StringComparison.Ordinal) || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 ||
                    System.Text.RegularExpressions.Regex.IsMatch(part,@"(?i)^(con|prn|aux|nul|com[0-9]|lpt[0-9])(\.|$)"))
                    throw new InvalidDataException(L.T("Ruta no admitida."));
            return rel;
        }
        static Dictionary<string,ZipArchiveEntry> Plan(ZipArchive zip)
        {
            var entries = new Dictionary<string,ZipArchiveEntry>(GuardedFile.Equal);
            foreach (var entry in zip.Entries)
            {
                string rel = Relative(entry.FullName);
                if (entry.Name.Length == 0 || Keeps(rel)) continue;
                if (entries.ContainsKey(rel) || entries.Count >= 8192) throw new InvalidDataException();
                entries.Add(rel,entry);
            }
            if (!entries.ContainsKey("vespera-launcher.exe")) throw new InvalidDataException("the update holds no launcher");
            return entries;
        }
        static long Recovery(string root,IEnumerable<string> files)
        {
            long total = 0;
            foreach (string relative in files)
            {
                string dest = Path.Combine(root,relative);
                if (!File.Exists(dest)) continue;
                using (GuardedFile.Pin(Path.GetDirectoryName(dest),false))
                using (var current = GuardedFile.Inspect(dest))
                {
                    if (current.Links != 1) throw new IOException(L.T("Archivo con varios vínculos."));
                    total = checked(total + current.Length);
                }
            }
            return total;
        }
        public static string Unpack(string zip,string root)
        {
            string dir = Path.GetDirectoryName(zip);
            if (!Evidence.InOperation(root,dir) || Path.GetFileName(zip) != "release.zip")
                throw new InvalidDataException(L.T("Ruta no admitida."));
            string stage = Path.Combine(dir,"staging");
            using (var source = GuardedFile.Lock(zip,false))
            {
                VerifyPackage(dir,source,null);
                using (var archive = new ZipArchive(source.Stream,ZipArchiveMode.Read,true))
                {
                    var plan = Plan(archive);
                    ZipArchiveEntry controls;
                    if (plan.TryGetValue("controls.ini",out controls))
                        Destination(root,"controls.ini",EntryHash(controls));
                    long bytes = plan.Values.Sum(e=>e.Length);
                    Require(root,StageBytes(bytes,Recovery(root,plan.Keys),new FileInfo(Application.ExecutablePath).Length));
                    foreach (var pair in plan)
                    {
                        string dest = Path.Combine(stage,pair.Key);
                        using (GuardedFile.Pin(Path.GetDirectoryName(dest),true))
                        using (var output = new FileStream(dest,FileMode.CreateNew,FileAccess.Write,FileShare.None))
                        using (var input = pair.Value.Open())
                        {
                            byte[] buffer = new byte[65536];
                            int n;
                            while ((n = input.Read(buffer,0,buffer.Length)) != 0)
                            {
                                if (n > pair.Value.Length-output.Length) throw new InvalidDataException();
                                output.Write(buffer,0,n);
                            }
                            if (output.Length != pair.Value.Length) throw new InvalidDataException();
                            output.Flush(true);
                        }
                    }
                }
            }
            return stage;
        }

        public static void Begin(string root,string stage)
        {
            string dir = Path.GetDirectoryName(stage);
            if (!GuardedFile.Package(root) || !Evidence.InOperation(root,dir) || MainForm.GameRuns())
                throw new IOException(L.T("No se pudo verificar la instalación."));
            using (GuardedFile.Pin(dir,false))
            {
                string helper = Path.Combine(dir,"apply.exe");
                File.Copy(Application.ExecutablePath,helper,false);
                using (var check = GuardedFile.Access(helper,false,true))
                using (var self = GuardedFile.Access(Application.ExecutablePath,false,true))
                {
                    if (GuardedFile.Hash(self.Stream,CancellationToken.None) != GuardedFile.Hash(check.Stream,CancellationToken.None))
                        throw new InvalidDataException();
                    using (Process parent = Process.GetCurrentProcess())
                    using (Process child = Process.Start(new ProcessStartInfo(helper,
                        "--apply-update \"" + root + "\" " + parent.Id) { UseShellExecute=false,WorkingDirectory=dir }))
                        if (child == null) throw new IOException();
                }
            }
        }

        static string EntryHash(ZipArchiveEntry entry)
        {
            using (var input = entry.Open()) return GuardedFile.Hash(input,CancellationToken.None);
        }
        internal static string Destination(string root,string relative,string expected)
        {
            string to = Path.Combine(root,relative);
            if (!GuardedFile.Equal.Equals(relative,"controls.ini") || Evidence.Gone(to)) return to;
            using (var current = GuardedFile.Lock(to,false))
                if (GuardedFile.Hash(current.Stream,CancellationToken.None) == expected) return to;
            if (!Evidence.Gone(to+".new"))
                throw new IOException(L.T("Ya existe una copia de controles pendiente."));
            return to+".new";
        }
        static void Replace(string root,string source,string relative,string expected)
        {
            string to = Path.Combine(root,relative);
            using (GuardedFile.Pin(Path.GetDirectoryName(source),false))
            using (GuardedFile.Pin(Path.GetDirectoryName(to),true))
            {
                using (var stage = GuardedFile.Lock(source,false))
                    if (GuardedFile.Hash(stage.Stream,CancellationToken.None) != expected) throw new InvalidDataException();
                string target = Destination(root,relative,expected);
                // Move cannot overwrite a pending copy created since preflight.
                if (target != to || Evidence.Gone(to)) File.Move(source,target);
                else
                {
                    using (var dest = GuardedFile.Lock(to,false)) { }
                    // Replace atomically within this volume. Never replace an
                    // existing recovery file or follow it as a write target.
                    string backup = to + ".bak";
                    bool executable = to.EndsWith(".exe",StringComparison.OrdinalIgnoreCase);
                    if (executable && Evidence.Gone(backup))
                        using (var previous = GuardedFile.Lock(to,false))
                        using (var recovery = new FileStream(backup,FileMode.CreateNew,FileAccess.Write,FileShare.None))
                        {
                            previous.Stream.CopyTo(recovery);
                            recovery.Flush(true);
                        }
                    File.Replace(source,to,null);
                }
                using (var check = GuardedFile.Lock(target,false))
                    if (GuardedFile.Hash(check.Stream,CancellationToken.None) != expected)
                        throw new InvalidDataException();
            }
        }
        static void Record(string root,List<string> applied)
        {
            // Never truncate an earlier diagnostic, even when an update fails.
            if (applied.Count == 0 || !Inventory.Allowed(root,"session")) return;
            string dir = Path.Combine(root,"logs");
            using (GuardedFile.Pin(dir,true))
                WriteNew(Path.Combine(dir,"update.log"),Encoding.UTF8.GetBytes(string.Join(Environment.NewLine,applied)));
        }
        public static string Apply(string root,int pid)
        {
            var applied = new List<string>();
            try
            {
                string dir = Path.GetDirectoryName(Application.ExecutablePath);
                if (pid <= 0 || !Evidence.InOperation(root,dir) || !Inventory.Allowed(root,"update"))
                    throw new InvalidDataException();
                try { using (Process p = Process.GetProcessById(pid)) if (!p.WaitForExit(60000)) throw new TimeoutException(); }
                catch (ArgumentException) { }
                if (MainForm.GameRuns()) throw new IOException(L.T("Cierra el juego antes de actualizar."));
                var residue = new List<Evidence>();
                var empty = new HashSet<string>(GuardedFile.Equal);
                string stage = Path.Combine(dir,"staging"), zip = Path.Combine(dir,"release.zip");
                using (var package = GuardedFile.Lock(zip,false))
                {
                    Release r = VerifyPackage(dir,package,residue);
                    string helper = Path.Combine(dir,"apply.exe");
                    using (var copy = GuardedFile.Access(helper,false,true))
                    using (var launcher = GuardedFile.Lock(Path.Combine(root,"vespera-launcher.exe"),false))
                    {
                        var own = Evidence.Capture(helper,copy,CancellationToken.None);
                        if (own.Proof.Substring(72) != GuardedFile.Hash(launcher.Stream,CancellationToken.None))
                            throw new InvalidDataException();
                        residue.Add(own);
                    }
                    if (Compare(r.Version,Installed(root)) <= 0) throw new InvalidDataException();
                    using (var archive = new ZipArchive(package.Stream,ZipArchiveMode.Read,true))
                    {
                        var entries = Plan(archive);
                        if (!entries.ContainsKey("VERSION")) throw new InvalidDataException();
                        long bytes = entries.Values.Sum(e=>e.Length);
                        Require(root,checked(bytes + Recovery(root,entries.Keys) + Margin));
                        // Validate every staged object before the first replacement.
                        var hashes = new Dictionary<string,string>(GuardedFile.Equal);
                        foreach (var pair in entries)
                        {
                            string path = Path.Combine(stage,pair.Key);
                            using (var item = GuardedFile.Lock(path,false))
                            {
                                string expected = EntryHash(pair.Value);
                                if (item.Length != pair.Value.Length ||
                                    GuardedFile.Hash(item.Stream,CancellationToken.None) != expected)
                                    throw new InvalidDataException();
                                hashes.Add(pair.Key,expected);
                            }
                            for (string d=Path.GetDirectoryName(path); GuardedFile.Inside(dir,d); d=Path.GetDirectoryName(d))
                                empty.Add(d);
                        }
                        if (Installed(stage) != r.Version) throw new InvalidDataException();
                        // Refuse a conflicting or locked destination before replacing any payload.
                        foreach (var pair in hashes)
                        {
                            string target = Destination(root,pair.Key,pair.Value);
                            if (!Evidence.Gone(target))
                                using (var existing = GuardedFile.Lock(target,false)) { }
                        }
                        foreach (string key in entries.Keys.OrderBy(k=>GuardedFile.Equal.Equals(k,"VERSION") ? 2 :
                            GuardedFile.Equal.Equals(k,"vespera-launcher.exe") ? 1 : 0))
                        {
                            if (MainForm.GameRuns()) throw new IOException(L.T("Cierra el juego antes de actualizar."));
                            for (int tries=0;;tries++)
                            {
                                try { Replace(root,Path.Combine(stage,key),key,hashes[key]); applied.Add(key); break; }
                                catch (IOException) { if (tries >= 20) throw; Thread.Sleep(500); }
                            }
                        }
                    }
                    if (Installed(root) != r.Version) throw new InvalidDataException();
                    residue.Add(Evidence.Capture(zip,package,CancellationToken.None));
                }
                string ticket = Path.Combine(dir,"complete.v1");
                // Maintenance failure must not report an already installed release as failed.
                try { Evidence.Seal(root,"update",ticket,residue); }
                catch (Exception) { ticket = null; }
                if (ticket != null)
                    foreach (string folder in empty.OrderByDescending(f=>f.Length))
                        try { GuardedFile.EmptyFolder(dir,folder); } catch (Exception) { }
                using (Process self = Process.GetCurrentProcess())
                using (Process restarted = Process.Start(new ProcessStartInfo(Path.Combine(root,"vespera-launcher.exe"),
                    "--finish-update " + Path.GetFileName(dir) + " " + self.Id) { UseShellExecute=false,WorkingDirectory=root }))
                    if (restarted == null) throw new IOException();
                return null;
            }
            catch (Exception e) { return e.Message; }
            finally { try { Record(root,applied); } catch (Exception) { } }
        }
        // Only the operation handed off by a successful worker, never a TEMP sweep.
        internal static void Finish(string root,string id,int pid,CancellationToken stop)
        {
            try
            {
                string dir = Path.Combine(root,".update",id);
                stop.ThrowIfCancellationRequested();
                if (!Evidence.InOperation(root,dir) || !Inventory.Allowed(root,"update") || pid <= 0 || MainForm.GameRuns()) return;
                try { using (Process p = Process.GetProcessById(pid)) if (!p.WaitForExit(5000)) return; }
                catch (ArgumentException) { }
                string ticket = Path.Combine(dir,"complete.v1");
                foreach (var row in Evidence.Candidates(root,ticket,"update",stop))
                    try { Evidence.Remove(root,row,stop); } catch (IOException) { }
                Retire(root,ticket,stop);
            }
            catch (Exception) { } // interrupted, locked or incomplete: keep it
        }
        internal static void Retire(string root,string ticket,CancellationToken stop)
        {
            stop.ThrowIfCancellationRequested();
            if (!Inventory.Allowed(root,"update") || MainForm.GameRuns() ||
                !Evidence.InOperation(root,Path.GetDirectoryName(ticket))) return;
            using (var proof = GuardedFile.Lock(ticket,true))
            {
                var owned = Evidence.Read(proof,root,"update",ticket);
                if (!owned.Keys.All(Evidence.Gone)) return;
                proof.Remove(ticket,proof.Proof(stop),stop);
            }
            GuardedFile.EmptyFolder(Path.Combine(root,".update"),Path.GetDirectoryName(ticket));
        }
    }
}
