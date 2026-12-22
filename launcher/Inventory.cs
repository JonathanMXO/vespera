// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using System.Windows.Forms;

namespace Larp
{
    sealed class Inventory
    {
        internal enum Group { Shaders, Pipelines, Storage, Images, Cache, Data, Screens, Logs, Update, Recovery, Other }
        internal readonly long[] Sizes = new long[11], Counts = new long[11];
        internal readonly List<Evidence> Review = new List<Evidence>();
        internal long Free, Omitted, PlayCopies;
        internal long Total { get { return Sizes.Sum(); } }
        internal long Recoverable { get { return Review.Sum(x=>x.Bytes); } }
        readonly HashSet<string> visited = new HashSet<string>(GuardedFile.Equal);
        readonly HashSet<string> links = new HashSet<string>(GuardedFile.Equal);
        readonly List<string> tests = new List<string>();
        readonly CancellationToken stop;
        readonly string root;
        internal bool Restricted;

        internal static string Amount(long bytes)
        {
            string[] units = { "B","KiB","MiB","GiB","TiB","PiB","EiB" };
            double size = bytes;
            int unit = 0;
            while (size >= 1024 && unit < units.Length-1) { size /= 1024; unit++; }
            return size.ToString(unit == 0 ? "0" : "0.##")+" "+units[unit];
        }
        internal static string[] Paths(Store store)
        {
            string run = Settings.LarpExe() ?? Application.ExecutablePath;
            var env = Settings.Environment_(store,new Opt[0],run);
            return new[] { "LARP_SCREENSHOTS_DIR","LARP_DATA_DIR","LARP_CACHE_DIR" }
                .Select(k=>Path.GetFullPath(Path.Combine(Settings.Root(run),env[k])).TrimEnd('\\')).ToArray();
        }
        internal static bool Overlap(string a,string b)
        {
            return GuardedFile.Equal.Equals(a,b) || GuardedFile.Inside(a,b) || GuardedFile.Inside(b,a);
        }
        internal static bool Allowed(string root,string purpose)
        {
            if (!GuardedFile.Package(root) || !GuardedFile.Equal.Equals(root,Store.Dir)) return false;
            string area = Path.Combine(root,purpose == "update" ? ".update" : "logs");
            try
            {
                if (!Evidence.Gone(Path.Combine(area,".git")) || !Evidence.Gone(Path.Combine(area,"Cargo.toml"))) return false;
                return Paths(Store.MaintenanceSettings()).All(path=>!Overlap(area,path));
            }
            catch (Exception) { return false; }
        }

        Inventory(string package,CancellationToken token) { root=package; stop=token; }
        internal static Inventory Scan(string root,string[] paths,CancellationToken stop)
        {
            stop.ThrowIfCancellationRequested();
            var map = new Inventory(root,stop);
            map.Free = Updater.Available(root);
            if (!GuardedFile.Package(root)) { map.Restricted=true; return map; }
            string[] general = new[] { Environment.SpecialFolder.UserProfile,Environment.SpecialFolder.Windows,
                Environment.SpecialFolder.ProgramFiles,Environment.SpecialFolder.ProgramFilesX86,
                Environment.SpecialFolder.MyDocuments,Environment.SpecialFolder.DesktopDirectory }
                .Select(x=>Environment.GetFolderPath(x)).Where(p=>!string.IsNullOrEmpty(p)).ToArray();
            // Visit specific roots first. A configured folder may be nested
            // in another one, or on a different volume than the installation.
            Group[] groups = { Group.Screens,Group.Data,Group.Cache };
            foreach (int i in Enumerable.Range(0,3).OrderByDescending(n=>paths[n].Length))
            {
                if (GuardedFile.Equal.Equals(root,paths[i]) || GuardedFile.Inside(paths[i],root) ||
                    paths[i].Length < 4 || general.Any(p=>GuardedFile.Equal.Equals(p,paths[i]) || GuardedFile.Inside(paths[i],p))) { map.Omitted++; continue; }
                map.Walk(paths[i],groups[i]);
            }
            map.Walk(root,Group.Other);
            stop.ThrowIfCancellationRequested();
            if (MainForm.GameRuns()) map.Restricted=true;
            else
            {
                if (!paths.Any(p=>Overlap(Path.Combine(root,"logs"),p)) && Allowed(root,"session"))
                    map.Attempt(map.Logs);
                if (!paths.Any(p=>Overlap(Path.Combine(root,".update"),p)) && Allowed(root,"update"))
                    map.Attempt(map.Operations);
            }
            return map;
        }
        void Attempt(Action action)
        {
            stop.ThrowIfCancellationRequested();
            try { action(); }
            catch (OperationCanceledException) { throw; }
            catch (Exception) { Omitted++; }
        }
        static Group Child(Group parent,string name)
        {
            string key = name.ToLowerInvariant();
            if (parent == Group.Cache)
            {
                if (key == "shaders") return Group.Shaders;
                if (key == "pipelines") return Group.Pipelines;
                if (key == "dstorage") return Group.Storage;
                if (key == "images") return Group.Images;
            }
            if (parent == Group.Other)
            {
                if (key == "cache") return Group.Cache;
                if (key == "screenshots" || key == "captures") return Group.Screens;
                if (key == "data" || key == "profiles" || key == "saves") return Group.Data;
                if (key == "logs") return Group.Logs;
                if (key == ".update") return Group.Update;
            }
            return parent;
        }
        void Walk(string folder,Group category)
        {
            Attempt(delegate
            {
                if (!visited.Add(folder) || Evidence.Gone(folder)) return;
                using (GuardedFile.Pin(folder,false))
                {
                    if (Directory.Exists(Path.Combine(folder,".git")) || File.Exists(Path.Combine(folder,".git")) ||
                        File.Exists(Path.Combine(folder,"Cargo.toml"))) { Omitted++; return; }
                    foreach (string path in Directory.EnumerateFileSystemEntries(folder))
                    {
                        stop.ThrowIfCancellationRequested();
                        try
                        {
                            FileAttributes attr = File.GetAttributes(path);
                            if ((attr & FileAttributes.ReparsePoint) != 0) { Omitted++; continue; }
                            string leaf = Path.GetFileName(path);
                            if ((attr & FileAttributes.Directory) != 0) { Walk(path,Child(category,leaf)); continue; }
                            using (var file = GuardedFile.Inspect(path))
                            {
                                if (file.Links > 1 && !links.Add(file.Id)) continue;
                                int index = (int)(leaf.EndsWith(".bak",StringComparison.OrdinalIgnoreCase) ? Group.Recovery : category);
                                Sizes[index] = checked(Sizes[index]+file.Length);
                                Counts[index]++;
                                if (category == Group.Logs && leaf.StartsWith("test",StringComparison.OrdinalIgnoreCase) &&
                                    leaf.EndsWith(".log",StringComparison.OrdinalIgnoreCase)) tests.Add(path);
                            }
                        }
                        catch (OperationCanceledException) { throw; }
                        catch (Exception) { Omitted++; }
                    }
                }
            });
        }

        void Logs()
        {
            string dir = Path.Combine(root,"logs");
            if (!Directory.Exists(dir)) return;
            // This comparison is informational. Neither side is ever eligible.
            string play = Path.Combine(dir,"play.log");
            if (tests.Count > 0 && File.Exists(play)) Attempt(delegate
            {
                using (var current = GuardedFile.ReadLive(play))
                {
                    string digest = null;
                    foreach (string path in tests)
                        Attempt(delegate
                        {
                            using (var test = GuardedFile.Lock(path,false))
                            {
                                if (test.Length != current.Length) return;
                                if (digest == null) digest = GuardedFile.Hash(current.Stream,stop);
                                if (digest != GuardedFile.Hash(test.Stream,stop)) return;
                                using (var now = GuardedFile.Inspect(play))
                                    if (now.Stamp == current.Stamp) PlayCopies++;
                            }
                        });
                }
            });
            foreach (string purpose in new[] { "session","report" })
            {
                var closed = History.Closed(root,purpose,stop);
                foreach (Evidence row in closed.Skip(2))
                    Attempt(delegate
                    {
                        using (var witness = Witness(closed,row,stop))
                        {
                            if (purpose == "session" && witness == null) return;
                            using (var file = GuardedFile.Lock(row.PathName,false))
                                if (file.Proof(stop) == row.Proof) Review.Add(row);
                        }
                    });
            }
        }
        internal static bool Matches(Evidence a,Evidence b)
        {
            return a.Bytes == b.Bytes && !GuardedFile.Equal.Equals(a.PathName,b.PathName) &&
                a.Proof.Substring(72) == b.Proof.Substring(72);
        }
        // Keep the first matching, newer file open through the disposition.
        static GuardedFile Witness(List<Evidence> closed,Evidence row,CancellationToken stop)
        {
            if (row.Purpose != "session") return null;
            foreach (var candidate in closed)
            {
                if (GuardedFile.Equal.Equals(candidate.PathName,row.PathName)) break;
                if (!Matches(candidate,row)) continue;
                var copy = GuardedFile.Lock(candidate.PathName,false);
                try { if (copy.Proof(stop) == candidate.Proof) return copy; }
                catch { copy.Dispose(); throw; }
                copy.Dispose();
            }
            return null;
        }
        void Operations()
        {
            string updates = Path.Combine(root,".update");
            if (!Directory.Exists(updates)) return;
            using (GuardedFile.Pin(updates,false))
            foreach (string dir in Directory.EnumerateDirectories(updates))
            {
                stop.ThrowIfCancellationRequested();
                if (!Evidence.InOperation(root,dir)) continue;
                string ticket = Path.Combine(dir,"complete.v1");
                if (File.Exists(ticket)) Attempt(delegate { Review.AddRange(Evidence.Candidates(root,ticket,"update",stop)); });
            }
        }
        internal static int ApplySelection(string root,IEnumerable<Evidence> rows,CancellationToken stop)
        {
            int count = 0;
            foreach (var row in rows)
            {
                stop.ThrowIfCancellationRequested();
                try
                {
                    if (!Allowed(root,row.Purpose) || MainForm.GameRuns()) continue;
                    if (row.Purpose == "update")
                    {
                        if (!Evidence.Remove(root,row,stop)) continue;
                        count++;
                        Updater.Retire(root,row.Ticket,stop);
                        continue;
                    }
                    var list = History.Closed(root,row.Purpose,stop);
                    if (!list.Skip(2).Any(x=>x.PathName == row.PathName && x.Proof == row.Proof)) continue;
                    using (var witness = Witness(list,row,stop))
                        if ((row.Purpose == "report" || witness != null) && Evidence.Remove(root,row,stop)) count++;
                }
                catch (OperationCanceledException) { throw; }
                catch (Exception) { } // omitted and reported by count
            }
            return count;
        }
    }
}
