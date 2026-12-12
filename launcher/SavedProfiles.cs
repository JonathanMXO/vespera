// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Text;
using System.Collections.Generic;

namespace Larp
{
    // Store a single, ordered list in launcher.ini. Never serialize paths, custom environment
    // variables, update preferences or language. Only accept values in the live settings schema.
    sealed class SavedProfiles
    {
        const string Key = "visual_profiles_v1";
        const int Max = 20;
        readonly Store current;
        readonly Opt[] options;
        public readonly List<string> Names = new List<string>();
        readonly List<string> entries = new List<string>();

        static bool Allowed(Opt row)
        {
            return row.Group == Group.Picture || (row.Group == Group.Main && row.Key != "close_on_play" &&
                row.Key != "first_person") || row.Key == "kept_mips" || row.Key == "heap_block" ||
                row.Key == "stream_budget" || row.Key == "reflex";
        }
        public SavedProfiles(Store store, Opt[] rows)
        {
            current = store; options = rows;
            foreach (string entry in store.Get(Key,"").Split('\n'))
            {
                int colon = entry.IndexOf(':');
                if (colon <= 0 || colon > 192 || Names.Count == Max) continue;
                string title;
                try { title = Encoding.UTF8.GetString(Convert.FromBase64String(entry.Substring(0,colon))); }
                catch (FormatException) { continue; }
                if (!Valid(title) || Find(title) >= 0) continue;
                Names.Add(title); entries.Add(entry);
            }
        }
        public static bool Valid(string name)
        {
            return !string.IsNullOrWhiteSpace(name) && name.Length <= 36 && !Array.Exists(name.ToCharArray(),char.IsControl);
        }
        public int Find(string name) { return Names.FindIndex(n => n.Equals(name,StringComparison.OrdinalIgnoreCase)); }
        void Write() { current.Set(Key,string.Join("\n",entries.ToArray())); current.Save(); }
        void Drop(int i) { Names.RemoveAt(i); entries.RemoveAt(i); }
        public void Delete(int i) { Drop(i); Write(); }
        public void Recent(int i)
        {
            if (i <= 0) return;
            string name = Names[i], data = entries[i];
            Drop(i); Names.Insert(0,name); entries.Insert(0,data);
            current.Set(Key,string.Join("\n",entries.ToArray()));
        }
        public bool Save(string name)
        {
            if (!Valid(name)) return false;
            int old = Find(name);
            if (old < 0 && Names.Count >= Max) return false;
            var values = new List<string>();
            foreach (Opt row in options)
                if (Allowed(row)) values.Add(row.Key+"="+Convert.ToBase64String(Encoding.UTF8.GetBytes(row.Of(current))));
            if (old >= 0) Drop(old);
            Names.Insert(0,name);
            entries.Insert(0,Convert.ToBase64String(Encoding.UTF8.GetBytes(name))+":"+string.Join(";",values.ToArray()));
            Write();
            return true;
        }
        public Dictionary<string,string> Preview(int i)
        {
            var diff = new Dictionary<string,string>();
            string data = entries[i];
            foreach (string part in data.Substring(data.IndexOf(':')+1).Split(';'))
            {
                int split = part.IndexOf('=');
                if (split<1) continue;
                var opt = Array.Find(options, o => o.Key == part.Substring(0,split));
                if (opt == null || !Allowed(opt)) continue;
                string value;
                try { value = Encoding.UTF8.GetString(Convert.FromBase64String(part.Substring(split+1))); }
                catch (FormatException) { continue; }
                if (Array.IndexOf(opt.Values,value) >= 0 && value != opt.Of(current)) diff[opt.Key]=value;
            }
            return diff;
        }
    }
}
