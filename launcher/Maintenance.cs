// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;

namespace Larp
{
    // A closed object has a producer receipt. Never infer ownership from a glob,
    // content equality or a familiar directory. The scope is the current user
    // and installation. It is not a trust boundary against that same user.
    sealed class Evidence
    {
        internal string PathName, Proof, Ticket, Purpose;
        internal long Bytes;
        internal DateTime Date;
        internal string Reason
        {
            get
            {
                return Purpose == "report" ? L.T("Informe exportado. Se pierde la copia para soporte.") :
                    Purpose == "session" ? L.T("Registro cerrado duplicado. Se pierde esta copia.") :
                    L.T("Actualización completada. Se pierde el archivo temporal.");
            }
        }
        internal static bool Ordinary(string name)
        {
            DateTime t;
            return Regex.IsMatch(name,@"\Alarp-[0-9]{8}-[0-9]{6}\.log\z") &&
                DateTime.TryParseExact(name.Substring(5,15),"yyyyMMdd-HHmmss",System.Globalization.CultureInfo.InvariantCulture,
                    System.Globalization.DateTimeStyles.None,out t);
        }
        internal static bool Export(string name)
        {
            return Regex.IsMatch(name,@"\Alarp-logs-[0-9]{1,20}(-[0-9]{1,9})?\.zip\z");
        }
        internal static bool InOperation(string root,string op)
        {
            return GuardedFile.Equal.Equals(Path.GetDirectoryName(op),Path.Combine(root,".update")) &&
                Regex.IsMatch(Path.GetFileName(op),@"\A[a-f0-9]{32}\z");
        }

        internal static bool Permitted(string root,string ticket,string path,string purpose)
        {
            GuardedFile.Local(path);
            GuardedFile.Local(ticket);
            if (!GuardedFile.Inside(root,path) || !GuardedFile.Inside(root,ticket)) return false;
            string parent = Path.GetDirectoryName(path);
            string leaf = Path.GetFileName(path);
            if (purpose == "update")
            {
                string dir = Path.GetDirectoryName(ticket);
                if (!InOperation(root,dir) || Path.GetFileName(ticket) != "complete.v1") return false;
                if (GuardedFile.Equal.Equals(parent,dir))
                    return leaf == "release.zip" || leaf == "apply.exe" || leaf == "signed.txt" || leaf == "signed.sig";
                return false;
            }
            return GuardedFile.Equal.Equals(parent,Path.Combine(root,"logs")) &&
                GuardedFile.Equal.Equals(ticket,path+".owner") &&
                (purpose == "report" ? Export(leaf) : purpose == "session" && Ordinary(leaf));
        }

        internal static Evidence Capture(string path,GuardedFile item,CancellationToken token)
        {
            return new Evidence { PathName=path, Bytes=item.Length, Date=item.Written, Proof=item.Proof(token) };
        }
        internal static void Seal(string root,string purpose,string ticket,IEnumerable<Evidence> files)
        {
            using (GuardedFile.Pin(Path.GetDirectoryName(ticket),false))
            {
                var text = new StringBuilder();
                text.AppendLine("Vespera 1").AppendLine(root).AppendLine(ticket).AppendLine(purpose);
                foreach (var file in files)
                {
                    if (!Permitted(root,ticket,file.PathName,purpose)) throw new InvalidDataException();
                    text.AppendLine(file.PathName).AppendLine(file.Proof);
                }
                byte[] bytes = ProtectedData.Protect(Encoding.UTF8.GetBytes(text.ToString()),null,DataProtectionScope.CurrentUser);
                using (var stream = new FileStream(ticket,FileMode.CreateNew,FileAccess.Write,FileShare.None))
                {
                    stream.Write(bytes,0,bytes.Length);
                    stream.Flush(true);
                }
            }
        }
        internal static Dictionary<string,string> Read(GuardedFile handle,string root,string purpose,string ticket)
        {
            if (handle.Length <= 0 || handle.Length > 8*1024*1024) throw new InvalidDataException();
            handle.Stream.Position = 0;
            byte[] bytes = new BinaryReader(handle.Stream,Encoding.UTF8,true).ReadBytes((int)handle.Length);
            byte[] plain = ProtectedData.Unprotect(bytes,null,DataProtectionScope.CurrentUser);
            var result = new Dictionary<string,string>(GuardedFile.Equal);
            using (var reader = new StringReader(Encoding.UTF8.GetString(plain)))
            {
                if (reader.ReadLine() != "Vespera 1" || reader.ReadLine() != root ||
                    reader.ReadLine() != ticket || reader.ReadLine() != purpose) throw new InvalidDataException();
                string path;
                while ((path=reader.ReadLine()) != null)
                {
                    string proof = reader.ReadLine();
                    if (!Permitted(root,ticket,path,purpose) || proof == null ||
                        !Regex.IsMatch(proof,@"\A[0-9A-F]{136}\z")) throw new InvalidDataException();
                    result.Add(path,proof);
                }
            }
            if (result.Count == 0) throw new InvalidDataException();
            return result;
        }
        internal static List<Evidence> Candidates(string root,string ticket,string purpose,CancellationToken stop)
        {
            var list = new List<Evidence>();
            using (var handle = GuardedFile.Lock(ticket,false))
            foreach (var pair in Read(handle,root,purpose,ticket))
            {
                stop.ThrowIfCancellationRequested();
                try
                {
                    using (var file = GuardedFile.Lock(pair.Key,false))
                    {
                        if (!pair.Value.StartsWith(file.Stamp,StringComparison.Ordinal) || file.Proof(stop) != pair.Value) continue;
                        list.Add(new Evidence { PathName=pair.Key,Ticket=ticket,Purpose=purpose,
                            Proof=pair.Value,Bytes=file.Length,Date=file.Written });
                    }
                }
                catch (IOException) { }
                catch (UnauthorizedAccessException) { }
            }
            return list;
        }
        internal static bool Gone(string path)
        {
            try { File.GetAttributes(path); return false; }
            catch (FileNotFoundException) { return true; }
            catch (DirectoryNotFoundException) { return true; }
        }
        internal static bool Remove(string root,Evidence row,CancellationToken stop)
        {
            stop.ThrowIfCancellationRequested();
            if (!Inventory.Allowed(root,row.Purpose) || !Permitted(root,row.Ticket,row.PathName,row.Purpose) ||
                MainForm.GameRuns()) return false;
            string directory = Path.GetDirectoryName(row.Ticket);
            if (!Gone(Path.Combine(directory,".git")) || !Gone(Path.Combine(directory,"Cargo.toml"))) return false;
            using (var ticket = GuardedFile.Lock(row.Ticket,true))
            {
                string expected;
                var entries = Read(ticket,root,row.Purpose,row.Ticket);
                if (!entries.TryGetValue(row.PathName,out expected) || expected != row.Proof) return false;
                using (var file = GuardedFile.Lock(row.PathName,true))
                {
                    if (file.Length != row.Bytes || file.Written != row.Date) return false;
                    file.Remove(row.PathName,expected,stop);
                }
                // On any ambiguity leave the receipt for the other objects.
                if (row.Purpose != "update" && Gone(row.PathName))
                    ticket.Remove(row.Ticket,ticket.Proof(stop),stop);
                return true;
            }
        }
    }

    static class History
    {
        internal const long Limit = 256L*1024*1024;
        internal const int Keep = 8;
        internal static bool Over(int index,long after) { return index >= Keep || (index >= 2 && after > Limit); }
        internal static void Completed(string root,string path,string identity,CancellationToken stop)
        {
            try
            {
                stop.ThrowIfCancellationRequested();
                if (!Inventory.Allowed(root,"session")) return;
                bool report = identity == null;
                string purpose = report ? "report" : "session";
                if (!Evidence.Permitted(root,path+".owner",path,purpose)) return;
                using (var item = GuardedFile.Lock(path,false))
                {
                    if (!report && identity != item.Id) return;
                    if (report)
                    {
                        // A support bundle containing test history or crashes is protected too.
                        using (var zip = new ZipArchive(item.Stream,ZipArchiveMode.Read,true))
                        {
                            if (zip.Entries.Count == 0) return;
                            foreach (var entry in zip.Entries)
                            {
                                string name = entry.FullName;
                                if (name.EndsWith(".log",StringComparison.OrdinalIgnoreCase) &&
                                    !Evidence.Ordinary(Path.GetFileName(name)) && name != "logs/play.log") return;
                            }
                        }
                    }
                    Evidence.Seal(root,purpose,path+".owner",new[] { Evidence.Capture(path,item,stop) });
                }
            }
            catch (Exception) { } // No receipt means protected, including interrupted sessions.
        }

        internal static List<Evidence> Closed(string root,string purpose,CancellationToken stop)
        {
            var list = new List<Evidence>();
            string logs = Path.Combine(root,"logs");
            using (GuardedFile.Pin(logs,false))
            foreach (string path in Directory.EnumerateFiles(logs))
            {
                stop.ThrowIfCancellationRequested();
                if (!Evidence.Permitted(root,path+".owner",path,purpose)) continue;
                try
                {
                    // Metadata first. Rotation hashes only the files it is about to remove.
                    using (var ticket = GuardedFile.Lock(path+".owner",false))
                    using (var item = GuardedFile.Lock(path,false))
                    {
                        string proof;
                        if (Evidence.Read(ticket,root,purpose,path+".owner").TryGetValue(path,out proof) &&
                            proof.StartsWith(item.Stamp,StringComparison.Ordinal))
                            list.Add(new Evidence { PathName=path,Proof=proof,Ticket=path+".owner",Purpose=purpose,
                                Bytes=item.Length,Date=item.Written });
                    }
                }
                catch (OperationCanceledException) { throw; }
                catch (Exception) { }
            }
            return list.OrderByDescending(x=>x.Date).ThenByDescending(x=>x.PathName,StringComparer.Ordinal).ToList();
        }

        internal static IEnumerable<Evidence> Old(List<Evidence> sorted)
        {
            long bytes = 0;
            for (int i=0;i<sorted.Count;i++)
            {
                bytes = checked(bytes + sorted[i].Bytes);
                if (Over(i,bytes)) yield return sorted[i];
            }
        }
        internal static void Rotate(string root,string completed,CancellationToken stop)
        {
            try
            {
                if (!Inventory.Allowed(root,"session") || MainForm.GameRuns()) return;
                foreach (var item in Old(Closed(root,"session",stop)))
                {
                    stop.ThrowIfCancellationRequested();
                    if (!GuardedFile.Equal.Equals(completed,item.PathName))
                        try { Evidence.Remove(root,item,stop); } catch (IOException) { }
                }
            }
            catch (Exception) { }
        }
    }
}
