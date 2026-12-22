// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;

namespace Larp
{
    struct Played
    {
        public DateTime Start;   // UTC
        public int Seconds, Shots;
        public double Fps;       // the game's own frames, sampled; 0: not known
    }

    // The sessions played: one line each in data\playtime.txt, kept here because play.log is emptied by the next
    // run. Read from the logs when the launcher opens or comes back; never while the game plays, never sent.
    sealed class PlayHistory
    {
        const int Edge = 64 * 1024, Samples = 40, Shortest = 60, MostLogs = 400;
        static readonly Regex Time = new Regex(@"20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d", RegexOptions.CultureInvariant);
        static readonly Regex Rate = new Regex(@" (\d+\.\d) fps, ", RegexOptions.CultureInvariant);
        readonly SortedDictionary<DateTime, Played> all = new SortedDictionary<DateTime, Played>();
        public string Shot;      // the latest screenshot's file, or null

        public static string FileName { get { return Path.Combine(Store.Dir, "data", "playtime.txt"); } }
        public int Count { get { return all.Count; } }
        public double Hours { get { double s = 0; foreach (Played p in all.Values) s += p.Seconds; return s / 3600; } }
        public Played Last { get { Played last = new Played(); foreach (Played p in all.Values) last = p; return last; } }

        // Minutes played on each of the seven local days that end on `today`.
        public double[] Week(DateTime today)
        {
            var days = new double[7];
            foreach (Played p in all.Values)
            {
                int ago = (today.Date - p.Start.ToLocalTime().Date).Days;
                if (ago >= 0 && ago < 7) days[6-ago] += p.Seconds / 60.0;
            }
            return days;
        }

        static bool At(string text, out DateTime at)
        {
            return DateTime.TryParseExact(text, "yyyy-MM-ddTHH:mm:ss", CultureInfo.InvariantCulture,
                DateTimeStyles.AssumeUniversal | DateTimeStyles.AdjustToUniversal, out at);
        }

        public static PlayHistory Load(string path)
        {
            var h = new PlayHistory();
            try
            {
                if (!File.Exists(path)) return h;
                foreach (string line in File.ReadAllLines(path))
                {
                    string[] part = line.Split('\t');
                    Played p = new Played();
                    if (part.Length < 4 || !At(part[0], out p.Start) ||
                        !int.TryParse(part[1], NumberStyles.None, CultureInfo.InvariantCulture, out p.Seconds) ||
                        !double.TryParse(part[2], NumberStyles.AllowDecimalPoint, CultureInfo.InvariantCulture, out p.Fps) ||
                        !int.TryParse(part[3], NumberStyles.None, CultureInfo.InvariantCulture, out p.Shots)) continue;
                    h.all[p.Start] = p;
                }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return h;
        }

        public bool Save(string path)
        {
            var text = new StringBuilder();
            foreach (Played p in all.Values)
                text.AppendFormat(CultureInfo.InvariantCulture, "{0:yyyy-MM-ddTHH:mm:ss}\t{1}\t{2:0.0}\t{3}\n", p.Start, p.Seconds, p.Fps, p.Shots);
            try
            {
                Directory.CreateDirectory(Path.GetDirectoryName(path));
                string next = path + ".new";
                File.WriteAllText(next, text.ToString());
                if (File.Exists(path)) File.Replace(next, path, null); else File.Move(next, path);
                return true;
            }
            catch (IOException) { return false; }
            catch (UnauthorizedAccessException) { return false; }
        }

        static string Piece(FileStream f, long from)
        {
            f.Seek(Math.Max(0, from), SeekOrigin.Begin);
            var bytes = new byte[Edge];
            int n = 0, got;
            while (n < bytes.Length && (got = f.Read(bytes, n, bytes.Length-n)) > 0) n += got;
            return Encoding.ASCII.GetString(bytes, 0, n);
        }

        // Only the two ends of a log are read (they pass 100 MB), and samples of the newest for its frame rate.
        static bool Ends(string path, out Played p)
        {
            p = new Played();
            try
            {
                using (var f = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                {
                    Match first = Time.Match(Piece(f, 0));
                    MatchCollection last = Time.Matches(Piece(f, f.Length-Edge));
                    DateTime end;
                    if (!first.Success || last.Count == 0 || !At(first.Value, out p.Start) || !At(last[last.Count-1].Value, out end)) return false;
                    double s = (end-p.Start).TotalSeconds;
                    if (s < Shortest || s > 86400*2) return false;
                    p.Seconds = (int)s;
                    return true;
                }
            }
            catch (IOException) { return false; }
            catch (UnauthorizedAccessException) { return false; }
        }

        static double Frames(string path)
        {
            double sum = 0; int n = 0;
            try
            {
                using (var f = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                    for (int i = 4; i < Samples; i++)   // past the start and its menus
                        foreach (Match m in Rate.Matches(Piece(f, f.Length / Samples * i)))
                        { sum += double.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture); n++; }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return n == 0 ? 0 : Math.Round(sum/n, 1);
        }

        // The logs' sessions added, and the screenshots looked at. True: there is something to save.
        public bool Read(string logs, string shots)
        {
            bool changed = false;
            string newest = null;
            DateTime latest = DateTime.MinValue;
            try
            {
                var files = new List<FileInfo>();
                if (Directory.Exists(logs)) files.AddRange(new DirectoryInfo(logs).GetFiles("*.log"));
                files.Sort((a, b) => b.LastWriteTimeUtc.CompareTo(a.LastWriteTimeUtc));
                for (int i = 0; i < files.Count && i < MostLogs; i++)
                {
                    Played p, old;
                    if (!Ends(files[i].FullName, out p)) continue;
                    if (p.Start > latest) { latest = p.Start; newest = files[i].FullName; }
                    if (all.TryGetValue(p.Start, out old) && old.Seconds >= p.Seconds) continue;
                    all[p.Start] = p;
                    changed = true;
                }
                var pictures = new List<FileInfo>();
                if (shots != null && Directory.Exists(shots))
                {
                    // One folder for each session: the two written last hold the ones asked for.
                    pictures.AddRange(new DirectoryInfo(shots).GetFiles("*.png"));
                    var folders = new List<DirectoryInfo>(new DirectoryInfo(shots).GetDirectories());
                    folders.Sort((a, b) => b.LastWriteTimeUtc.CompareTo(a.LastWriteTimeUtc));
                    for (int i = 0; i < folders.Count && i < 2; i++) pictures.AddRange(folders[i].GetFiles("*.png"));
                }
                FileInfo shown = null;
                foreach (FileInfo f in pictures) if (shown == null || f.LastWriteTimeUtc > shown.LastWriteTimeUtc) shown = f;
                Shot = shown == null ? null : shown.FullName;
                Played now = Last;
                if (now.Seconds > 0 && now.Start == latest && now.Fps == 0)
                {
                    now.Fps = Frames(newest);
                    foreach (FileInfo f in pictures)
                        if (f.LastWriteTimeUtc >= now.Start && f.LastWriteTimeUtc <= now.Start.AddSeconds(now.Seconds+5)) now.Shots++;
                    all[now.Start] = now;
                    changed |= now.Fps > 0 || now.Shots > 0;
                }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return changed;
        }
    }
}
