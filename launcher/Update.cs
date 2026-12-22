// SPDX-License-Identifier: GPL-3.0-or-later
// Updates from the project's GitHub releases, so a player never fetches the package by hand. A release carries
// the package ZIP, vespera-update.txt (key=value lines: version, tag, zip, size, sha256, notes) and
// vespera-update.txt.sig, the text's RSA-SHA256 signature in base64, made by scripts\sign-update.ps1 with the
// project's private key, which is kept outside the repository. The launcher reads the latest release's two small
// files and trusts the text only when the signature is the project's (the public key below): then the ZIP's name,
// size and SHA-256 come from it. The ZIP, from the same release, is checked against them and unpacked into
// a fresh operation beneath .update. The helper in that same operation waits for this one to close, puts the files in place and opens the new launcher.
// launcher.ini, cache\, data\, logs\ and screenshots\ are never touched; an edited controls.ini stays and the
// package's comes beside it as controls.ini.new.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

namespace Larp
{
    // A release as its signed text says.
    class Release
    {
        public string Version, Tag, Zip, Sha256, Notes;
        public long Size;
        internal byte[] Description, Signature;
    }

    static partial class Updater
    {
        // Where releases are read: GitHub, or a folder in the tests (file:// URLs work the same way).
        public static string Base = "https://github.com/JonathanMXO/vespera/releases";
        public const string Manifest = "vespera-update.txt";

        // The project's public key (its private half: D:\GAME_TITLE_DEV\keys\vespera-update-key.xml on the release
        // lead's PC, never in the repository). A new key needs a launcher released with the new public key.
        public static string PublicKey = "<RSAKeyValue><Modulus>0tZMBXjRuponVss06iiNQToDXs015qk6gOL8kY0D0Y45ESIqQib/5SzkJKoUmiOU0HUAl711xEg1eg2erwBJ+quutzQgVLg3Oq9Bi73oqSKYhpOKE82QnjaFSWQEGubHwaEKiYXEguYzhk94eqLMW2EeHOwJKCnN/jIea5l+NDL76+nUW6/8uHAzADUohEuxtDU4WMChSptKG8SdQ/sSbRN2dabIBVB9ojrvUjCcVYAxXEdhY1PD+P9shSHlXk0DG8pU+zBuT00N7o/2k6eDdflWjnkjpjnbU+z1mN3qmf7DHYZwFMO+uy0QkLaM1ePAU5dJwXIY/CzQ8PvaiPLJPmcrJuWAjml9jiihg7fe7e+cId0azOVZZhOgVvwaaonk99VCtlTkWf/tupRbHpmgA3c+sPst9MRLLVA2N6YvqweH+oMIL/uVDUcrH67yyOs0PDUrwSw8fEeC+o3rVK9kI5tQiAKUnAY5YvR0G1PgkXl+h+KNjkFJBXsPVXRYnKIJ</Modulus><Exponent>AQAB</Exponent></RSAKeyValue>";

        // Files of the package folder an update never replaces.
        static readonly string[] Kept = { "launcher.ini", "options.ini", "settings.ini", "backdrop.jpg", "backdrop.png", "controls.ini.new" };
        static readonly string[] KeptFolders = { "cache", "data", "logs", "screenshots", "profiles", "saves", "captures", ".update", ".git" };
        const long MostZip = 2L << 30, MostText = 64 << 10;

        // The installed version: the package's VERSION file ("0" without one).
        public static string Installed(string root)
        {
            try { string v = File.ReadAllText(Path.Combine(root, "VERSION")).Trim(); return v.Length > 0 ? v : "0"; }
            catch (Exception) { return "0"; }
        }

        // a against b as versions ("1.0.10" after "1.0.9"; a leading v and a "-beta" ending do not count).
        public static int Compare(string a, string b)
        {
            int[] x = Numbers(a), y = Numbers(b);
            for (int n = 0; n < Math.Max(x.Length, y.Length); n++)
            {
                int p = n < x.Length ? x[n] : 0, q = n < y.Length ? y[n] : 0;
                if (p != q) return p < q ? -1 : 1;
            }
            return 0;
        }

        static int[] Numbers(string v)
        {
            v = (v ?? "").Trim().TrimStart('v', 'V');
            int dash = v.IndexOf('-');
            if (dash >= 0) v = v.Substring(0, dash);
            List<int> n = new List<int>();
            foreach (string part in v.Split('.')) { int i; n.Add(int.TryParse(part, out i) ? i : 0); }
            return n.ToArray();
        }

        // The text's release, or null when a field is missing or not well formed.
        public static Release Parse(string text)
        {
            Dictionary<string, string> d = new Dictionary<string, string>();
            foreach (string raw in text.Replace("\r", "").Split('\n'))
            {
                int eq = raw.IndexOf('=');
                if (eq > 0) d[raw.Substring(0, eq).Trim()] = raw.Substring(eq + 1).Trim();
            }
            Release r = new Release();
            string size;
            if (!d.TryGetValue("version", out r.Version) || !d.TryGetValue("tag", out r.Tag) || !d.TryGetValue("zip", out r.Zip) ||
                !d.TryGetValue("sha256", out r.Sha256) || !d.TryGetValue("size", out size) || !long.TryParse(size, out r.Size)) return null;
            d.TryGetValue("notes", out r.Notes);
            r.Notes = (r.Notes ?? "").Replace("\\n", "\n");
            r.Sha256 = r.Sha256.ToLowerInvariant();
            if (!Regex.IsMatch(r.Version, @"^\d+(\.\d+){1,3}(-[A-Za-z0-9.]+)?$") || !Regex.IsMatch(r.Tag, @"^[A-Za-z0-9._-]{1,64}$") ||
                !Regex.IsMatch(r.Zip, @"^[A-Za-z0-9._-]{1,128}\.zip$") || !Regex.IsMatch(r.Sha256, "^[0-9a-f]{64}$") ||
                r.Size <= 0 || r.Size > MostZip) return null;
            return r;
        }

        // Whether `signature` is the project's RSA-SHA256 signature of `text`.
        public static bool Signed(byte[] text, byte[] signature, string publicKey)
        {
            try
            {
                using (RSACryptoServiceProvider rsa = new RSACryptoServiceProvider())
                {
                    rsa.PersistKeyInCsp = false;
                    rsa.FromXmlString(publicKey);
                    using (SHA256 sha = SHA256.Create()) return rsa.VerifyData(text, sha, signature);
                }
            }
            catch (CryptographicException) { return false; }
        }

        // A URL's bytes, at most `most`; `progress` (may be null) is told the bytes read and the length.
        static byte[] Get(string url, long most, Action<long, long> progress, System.Threading.CancellationToken token = default(System.Threading.CancellationToken))
        {
            ServicePointManager.SecurityProtocol |= (SecurityProtocolType)3072;   // TLS 1.2
            token.ThrowIfCancellationRequested();
            WebRequest request = WebRequest.Create(url);
            request.Timeout = 30000;
            HttpWebRequest http = request as HttpWebRequest;
            if (http != null) { http.UserAgent = "Vespera-Launcher"; http.ReadWriteTimeout = 60000; }
            using (token.Register(request.Abort))
            using (WebResponse response = request.GetResponse())
            using (Stream s = response.GetResponseStream())
            using (MemoryStream m = new MemoryStream())
            {
                long length = response.ContentLength;
                if (length > most) throw new IOException("too large");
                byte[] buffer = new byte[1 << 16];
                int got;
                while ((got = s.Read(buffer, 0, buffer.Length)) > 0)
                {
                    m.Write(buffer, 0, got);
                    if (m.Length > most) throw new IOException("too large");
                    if (progress != null) progress(m.Length, length);
                }
                return m.ToArray();
            }
        }

        // The latest release when it is newer than `installed` and its text is signed (null: none newer). Throws
        // when it cannot be read or its signature is not the project's.
        public static Release Latest(string installed, System.Threading.CancellationToken token = default(System.Threading.CancellationToken))
        {
            string at = Base + "/latest/download/" + Manifest;
            byte[] text = Get(at, MostText, null, token);
            byte[] signature = Convert.FromBase64String(Encoding.ASCII.GetString(Get(at + ".sig", MostText, null, token)).Trim());
            if (!Signed(text, signature, PublicKey)) throw new InvalidDataException("the update's signature is not the project's");
            Release r = Parse(Encoding.UTF8.GetString(text));
            if (r == null) throw new InvalidDataException("the update's description is not readable");
            r.Description = text;
            r.Signature = signature;
            return Compare(r.Version, installed) > 0 ? r : null;
        }

        // The release's ZIP in root\.update, checked against its size and SHA-256; its path.
        public static string Download(Release r, string root, Action<long, long> progress)
        {
            Require(root,DownloadBytes(r.Size));
            byte[] zip = Get(Base + "/download/" + r.Tag + "/" + r.Zip, r.Size, progress);
            if (zip.Length != r.Size) throw new InvalidDataException("the download's size is not the release's");
            string sha;
            using (SHA256 h = SHA256.Create()) sha = BitConverter.ToString(h.ComputeHash(zip)).Replace("-", "").ToLowerInvariant();
            if (sha != r.Sha256) throw new InvalidDataException("the download's SHA-256 is not the release's");
            return SaveDownload(r,root,zip);
        }

        // Whether `relative` (a path inside the package) is one an update leaves alone.
        public static bool Keeps(string relative)
        {
            if (relative.EndsWith(".bak",StringComparison.OrdinalIgnoreCase) ||
                relative.EndsWith(".log",StringComparison.OrdinalIgnoreCase)) return true;
            string first = relative.Split(new char[] { '\\', '/' }, 2)[0];
            foreach (string f in KeptFolders) if (string.Equals(first, f, StringComparison.OrdinalIgnoreCase)) return true;
            foreach (string k in Kept) if (string.Equals(relative, k, StringComparison.OrdinalIgnoreCase)) return true;
            return false;
        }
    }
}
