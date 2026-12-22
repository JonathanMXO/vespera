// The launcher's logic, without its windows and without starting anything: the settings-for-this-PC rules
// (Recommended.For), every row against larp's own source (its settings.ini values and the variables larp
// reads), what a run is given (Settings.Environment_, Arguments) and the game's settings.ini (GameIni, Pull,
// Push). Run by scripts\test-launcher.ps1 with the repository's folder; exit code 1 on a failure.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

namespace Larp
{
    static class LauncherTests
    {
        static int fails;

        static void Same(string what, string got, string want)
        {
            if (got == want) return;
            fails++;
            Console.WriteLine("FAIL " + what + "\n got  " + got + "\n want " + want);
        }

        static void Check(string card, double vram, double ram, int threads, int height, string want)
        {
            StringBuilder got = new StringBuilder();
            foreach (KeyValuePair<string, string> p in Recommended.For(card, vram, ram, threads, height)) got.Append(p.Key + "=" + p.Value + " ");
            Same(card ?? "no card", got.ToString().Trim(), want);
        }

        // A run's variables that come from rows or Further switches (not the folders), sorted.
        static string Env(Store s, Opt[] opts)
        {
            List<string> parts = new List<string>();
            foreach (KeyValuePair<string, string> p in Settings.Environment_(s, opts, Path.Combine(Store.Dir, @"pkg\bin\vespera.exe")))
                if (p.Key != "LARP_CACHE_DIR" && p.Key != "LARP_DATA_DIR" && p.Key != "LARP_SCREENSHOTS_DIR") parts.Add(p.Key + "=" + p.Value);
            parts.Sort(StringComparer.Ordinal);
            return string.Join(" ", parts.ToArray());
        }

        static Store Stored(params string[] pairs)
        {
            Store s = new Store();
            for (int n = 0; n < pairs.Length; n += 2) s.Set(pairs[n], pairs[n + 1]);
            return s;
        }

        // Validate built-in options against this checkout, including releases without Git refs.
        static void Rows(Opt[] opts, string repo)
        {
            string settings = File.ReadAllText(Path.Combine(repo, @"crates\larp-game\src\settings.rs"));
            StringBuilder rust = new StringBuilder();
            foreach (string dir in new string[] { "crates", "apps" })
                foreach (string f in Directory.GetFiles(Path.Combine(repo, dir), "*.rs", SearchOption.AllDirectories)) rust.Append(File.ReadAllText(f));
            string all = rust.ToString();
            foreach (Opt o in opts)
            {
                Same(o.Key + ": a name for every value", o.Names.Length.ToString(), o.Values.Length.ToString());
                Same(o.Key + ": its default is in its list", (Array.IndexOf(o.Values, o.Otherwise) >= 0).ToString(), "True");
                Same(o.Key + ": no name says (default); the list tags it", string.Join("|", o.Names).Contains("default").ToString(), "False");
                foreach (string[] per in new string[][] { o.Sets, o.Notes, o.Tags, o.NamesFor == null ? null : o.NamesFor(new Store()) })
                    if (per != null) Same(o.Key + ": one for every value", per.Length.ToString(), o.Values.Length.ToString());
                if (o.Ini == null && o.Inis == null && o.Env == null)
                    Same(o.Key + ": used by the launcher itself", (Array.IndexOf(new string[] { "window", "display", "console", "priority", "precompile", "intro", "close_on_play", "stream_budget", "auto_update" }, o.Key) >= 0).ToString(), "True");
                // The texture heap override is supplied by Vespera's separate GPU port.
                if (o.Env != null && o.Env != "LARP_TEXHEAP_BLOCK_MB")
                    Same(o.Key + ": runtime reads " + o.Env, all.Contains("\"" + o.Env + "\"").ToString(), "True");
                if (o.Inis != null)
                {
                    Same(o.Key + ": texts for every value", o.Presets.Length.ToString(), o.Values.Length.ToString());
                    for (int k = 0; k < o.Inis.Length; k++)
                    {
                        Match m = Regex.Match(settings, "untested\\(\"" + o.Inis[k] + "\",[^\n]*?Kind::\\w+, (\\w+), When");
                        string list = Regex.Match(settings, "const " + m.Groups[1].Value + ": &\\[Choice\\] = &\\[(.*?)\\];").Groups[1].Value;
                        Same(o.Key + ": settings.ini has " + o.Inis[k], (m.Success && list.Length > 0).ToString(), "True");
                        foreach (string[] texts in o.Presets)
                            if (texts != null) Same(o.Key + ": " + o.Inis[k] + " takes " + texts[k], (texts[k] == "default" || list.Contains("c(\"" + texts[k] + "\"")).ToString(), "True");
                    }
                }
                if (o.Ini == null) continue;
                List<string> takes = new List<string>(new string[] { "default" });
                Match choice = Regex.Match(settings, "key: \"" + o.Ini + "\",.*?choices: (SWITCH|&\\[(.*?)\\]),\\s*when:", RegexOptions.Singleline);
                if (choice.Groups[1].Value == "SWITCH") takes.AddRange(new string[] { "off", "on" });
                foreach (Match c in Regex.Matches(choice.Groups[2].Value, "c\\(\"([^\"]*)\"")) takes.Add(c.Groups[1].Value);
                Same(o.Key + ": settings.ini has " + o.Ini, (takes.Count > 1).ToString(), "True");
                foreach (string v in o.Values) Same(o.Key + ": " + o.Ini + " takes " + v, takes.Contains(v).ToString(), "True");
            }
            Same("--console takes series-x and series-s", all.Contains("SeriesX,").ToString() + all.Contains("SeriesS,").ToString(), "TrueTrue");
            // The output-size parser accepts only listed choices.
            foreach (string v in Array.Find(opts, o => o.Key == "resolution").Values)
                Same("resolution: larp takes " + v, settings.Contains("c(\"" + v + "\"").ToString(), "True");
        }

        static void SaveFailures(Opt[] opts, string dir)
        {
            var prompt = SaveFile.Prompt;
            string lang = L.Code;
            Store s = Stored("upscaler", "fsr");
            string local = Path.Combine(Store.Dir, "launcher.ini");
            string ini = Path.Combine(dir, "readonly.ini");
            string warning = "";
            try
            {
                SaveFile.Prompt = text => { warning = text; return System.Windows.Forms.DialogResult.Cancel; };
                s.Save();
                s.Set("upscaler", "dlss");
                using (File.Open(local, FileMode.Open, FileAccess.Read, FileShare.None))
                    Same("locked launcher file", s.Save().ToString(), "False");
                Same("launcher error is visible", (warning.Contains(local) && s.SaveFailed).ToString(), "True");
                Same("old file intact", Store.Load().Get("upscaler", ""), "fsr");
                Same("pending choice retries", (s.Save() && !s.SaveFailed).ToString(), "True");
                File.WriteAllText(ini, "[picture]");
                File.SetAttributes(ini, FileAttributes.ReadOnly);
                Same("read-only game file", Settings.Push(s, opts, ini, true).ToString(), "False");
                Same("partial save identified", (s.PendingIni && warning.Contains("Se guardó launcher.ini") && warning.Contains(ini)).ToString(), "True");
                Same("launcher file succeeded", Store.Load().Get("upscaler", ""), "dlss");
                L.Code = "en";
                int attempts = 0;
                SaveFile.Prompt = delegate(string text)
                {
                    attempts++;
                    Same("retry in English", text.StartsWith("Saved launcher.ini").ToString(), "True");
                    File.SetAttributes(ini, FileAttributes.Normal);
                    return attempts == 1 ? System.Windows.Forms.DialogResult.Retry : System.Windows.Forms.DialogResult.Cancel;
                };
                Same("retry both states", (Settings.Push(s, opts, ini, true) && !s.PendingIni && attempts == 1).ToString(), "True");
                Same("retry persisted", GameIni.Read(ini)["upscaler"], "dlss");
            }
            finally
            {
                SaveFile.Prompt = prompt;
                L.Code = lang;
                if (File.Exists(ini)) File.SetAttributes(ini, FileAttributes.Normal);
            }

            using (Slider slider = new Slider(opts.First(o => o.Kind == Kind.Slider)))
            {
                slider.Width = Theme.S(500);
                int changes = 0;
                slider.PickedChanged += delegate { changes++; };
                Action<string, int> mouse = (name, x) => typeof(Slider).GetMethod(name,
                    System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic).Invoke(slider,
                    new object[] { new System.Windows.Forms.MouseEventArgs(System.Windows.Forms.MouseButtons.Left, 1, Theme.S(x), 8, 0) });
                mouse("OnMouseDown", 10);
                for (int x = 10; x <= 360; x += 5) mouse("OnMouseMove", x);
                Same("no intermediate writes", changes.ToString(), "0");
                mouse("OnMouseUp", 360);
                Same("one save for one drag", changes.ToString(), "1");
            }
        }

        static void VesperaPackage(Opt[] options, string dir)
        {
            string bin = Directory.CreateDirectory(Path.Combine(dir, "bin")).FullName;
            string fallback = Path.Combine(dir, "larp.exe"), runtime = Path.Combine(bin, "vespera.exe");
            File.WriteAllText(fallback, "");
            Same("legacy runtime", Settings.FindRuntime(dir), fallback);
            File.WriteAllText(runtime, "");
            Same("Vespera preferred across directories", Settings.FindRuntime(dir), runtime);
            Same("portable root", Settings.Root(runtime), dir);
            Same("portable selection", Settings.PortablePath(dir, runtime), Path.Combine("bin", "vespera.exe"));
            Same("select package itself", Settings.PortablePath(dir, dir), ".");
            Same("external selection", Settings.PortablePath(bin, fallback), fallback);
            File.WriteAllText(Path.Combine(dir, "vespera.exe"), "");
            Same("Vespera beside launcher first", Settings.FindRuntime(dir), Path.Combine(dir, "vespera.exe"));
            Store preset = new Store();
            preset.Set("close_on_play", "off");
            Settings.Apply6GB(preset, "30", true);
            Same("6 GB profile as the first start", Settings.Value(preset, options, "upscaler_mode") + "|" + Settings.Value(preset, options, "fps")
                + "|" + Settings.Value(preset, options, "framegen"), "performance|30|2x");
            var small = new Store();
            Settings.Set6GB(small, "30", true, "AMD Radeon RX 6550M", 4);
            Same("4 GB auto + FSR", small.Get("stream_budget", "") + "|" + small.Get("upscaler", "") + "|" +
                small.Get("framegen_by", "") + "|" + small.Get("reflex", ""), "auto|fsr|default|auto");
            Settings.Set6GB(small, "30", true, "NVIDIA GeForce RTX 4050 Laptop GPU", 5.8);
            Same("6 GB RTX", small.Get("stream_budget", "") + "|" + small.Get("upscaler", ""), "2600|dlss");
            Settings.Set6GB(small, "60", false, "NVIDIA GeForce RTX 3080", 10);
            Same("larger card uses its own budget", small.Get("stream_budget", ""), "auto");
            Settings.Set6GB(small, "30", false, null, 0);
            Same("unknown hardware", small.Get("stream_budget", "") + "|" + small.Get("upscaler", ""), "auto|fsr");
            Store noFg = new Store();
            Settings.Apply6GB(noFg, "60", false);
            Same("6 GB profile without frame generation", Settings.Value(noFg, options, "fps") + "|" + Settings.Value(noFg, options, "framegen"), "60|off");
            Store mfg = new Store();
            Settings.EnableMfg(mfg);
            Same("MFG Unlocker on", Settings.Value(mfg, options, "mfg_unlocker") + "|" + Settings.Value(mfg, options, "framegen_by") + "|"
                + Settings.Value(mfg, options, "framegen"), "on|dlss|2x");
            Same("MFG Unlocker environment", Settings.Environment_(mfg, options, runtime)["LARP_MFG_UNLOCKER"], "1");
            // Vertical sync: on by default (the engine's LARP_NO_TEARING), nothing (tearing allowed) when turned off.
            Same("vertical sync on by default", Settings.Environment_(new Store(), options, runtime)["LARP_NO_TEARING"], "1");
            Same("vertical sync off", Settings.Environment_(Stored("vsync", "off"), options, runtime).ContainsKey("LARP_NO_TEARING").ToString(), "False");
            // A launcher.ini of a test package had it off: turned on once, then the player's choice stays.
            Store oldIni = Stored("vsync", "off");
            Settings.VsyncOnce(oldIni);
            Same("vertical sync on once", Settings.Value(oldIni, options, "vsync"), "on");
            oldIni.Set("vsync", "off");
            Settings.VsyncOnce(oldIni);
            Same("vertical sync choice kept after", Settings.Value(oldIni, options, "vsync"), "off");
            int mostMfg;
            Same("MFG cards", (Machine.MfgHelps("NVIDIA GeForce RTX 3050") ? "y" : "n") + (Machine.MfgHelps("NVIDIA GeForce RTX 2060 SUPER") ? "y" : "n")
                + (Machine.MfgHelps("NVIDIA GeForce RTX 3070 Laptop GPU") ? "y" : "n") + (Machine.MfgHelps("NVIDIA GeForce RTX 4050 Laptop GPU") ? "y" : "n")
                + (Machine.MfgHelps("NVIDIA GeForce GTX 1660 Ti") ? "y" : "n") + (Machine.MfgHelps(null) ? "y" : "n"), "yyynnn");
            Same("MFG gives an RTX 30 DLSS 2x", Machine.FrameGeneration("NVIDIA GeForce RTX 3050", 6, true, out mostMfg) + mostMfg, "dlss2");
            Same("without MFG an RTX 30 has FSR", Machine.FrameGeneration("NVIDIA GeForce RTX 3050", 6, false, out mostMfg) + mostMfg, "fsr2");
            Same("close on play by default", Settings.Value(preset, options, "close_on_play"), "on");
            Same("6 GB budget", Settings.Arguments(preset, options), "run \"\" --console series-s --stream-budget 2600 --execute");
            var env = Settings.Environment_(preset, options, runtime);
            Same("6 GB environment", string.Join("|", new string[] { env["LARP_RESOLUTION"], env["LARP_REFLEX"],
                env["LARP_KEYBOARD_DRIVING"], env["LARP_PROMPTS"] }), "1920x1080|on|1|keys");
            Same("6 GB preset leaves the language alone", env.ContainsKey("LARP_LANGUAGE").ToString(), "False");
            Same("6 GB memory switches", env["LARP_TEXHEAP_BLOCK_MB"] + "|" + env["LARP_KEPT_MIPS_MB"] + "|" + env["LARP_AUDIO_LOCK"], "16|160|1");
            Same("heap auto", Settings.Environment_(new Store(), options, runtime).ContainsKey("LARP_TEXHEAP_BLOCK_MB").ToString(), "False");
            Same("cache", env["LARP_CACHE_DIR"], Path.Combine(dir, "cache"));
            Same("data", env["LARP_DATA_DIR"], Path.Combine(dir, "data"));
            string ini = Path.Combine(dir, "preset.ini");
            Same("capture folder", env["LARP_SCREENSHOTS_DIR"], Path.Combine(dir, "screenshots"));
            Store custom = Stored("data_dir", bin, "extra", "SCREENSHOTS_DIR=custom shots");
            Same("relative capture override", Settings.Environment_(custom, options, runtime)["LARP_SCREENSHOTS_DIR"], Path.Combine(dir, "custom shots"));
            Same("capture folder independent of save location", Settings.Environment_(Stored("data_dir", bin), options, runtime)["LARP_SCREENSHOTS_DIR"], Path.Combine(dir, "screenshots"));
            string captureFolder = Settings.EnsureScreenshotsFolder(preset, options, runtime);
            Same("folder button creates the PNG destination", Directory.Exists(captureFolder) && captureFolder == env["LARP_SCREENSHOTS_DIR"] ? "yes" : "no", "yes");
            Same("folder button reopens the same directory", Settings.EnsureScreenshotsFolder(preset, options, runtime), captureFolder);
            Environment.SetEnvironmentVariable("LARP_SCREENSHOTS_DIR", "inherited shots");
            try
            {
                Same("inherited capture destination", Settings.Environment_(preset, options, runtime)["LARP_SCREENSHOTS_DIR"], Path.Combine(dir, "inherited shots"));
                Same("launcher capture override takes precedence", Settings.EnsureScreenshotsFolder(custom, options, runtime), Path.Combine(dir, "custom shots"));
            }
            finally { Environment.SetEnvironmentVariable("LARP_SCREENSHOTS_DIR", null); }
            foreach (string budget in new string[] { "2400", "2600", "2800", "3000" })
                Same("budget choice " + budget, Settings.Value(Stored("stream_budget", budget), options, "stream_budget"), budget);
            File.WriteAllText(ini, "[untested]\nrt_directional_shadows = high\nglobal_illumination_quality = high\nreflection_quality = medium\n");
            Settings.Push(preset, options, ini);
            var picture = GameIni.Read(ini);
            Same("6 GB picture", picture["upscaler"] + "|" + picture["upscaler_mode"] + "|" + picture["frame_rate"], "dlss|performance|30");
            Same("6 GB texture, sharpness and FG", picture["texture_detail"] + "|" + picture["upscaler_sharpening"] + "|" + picture["frame_generation"], "1 level down|0.3|2x");
            Same("6 GB shadows and BVH", picture["rt_directional_shadows"] + "|" + picture["rt_local_shadows"] + "|" + picture["bvh_quality"], "default|low|low");
            Same("GI and reflections preserved", picture["global_illumination_quality"] + "|" + picture["reflection_quality"], "high|medium");
            Store reloaded = new Store();
            Settings.Pull(reloaded, options, ini);
            Same("6 GB RT preset round-trip", reloaded.Get("raytracing", ""), "series-s-6gb");
            preset.Set("keyboard_driving", "off");
            foreach (string size in new string[] { "16", "32", "64" })
            {
                preset.Set("heap_block", size);
                env = Settings.Environment_(preset, options, runtime);
                Same("heap and keyboard off", env["LARP_TEXHEAP_BLOCK_MB"] + "|" + env["LARP_KEYBOARD_DRIVING"], size + "|0");
            }

            string testExe = System.Reflection.Assembly.GetExecutingAssembly().Location;
            string launcher = Path.Combine(dir, "fixture-launcher.exe");
            File.Copy(testExe, launcher);
            File.Copy(testExe, Path.Combine(dir, "vespera.exe"), true);
            var info = new ProcessStartInfo(launcher, "--test-play") { UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = dir };
            info.EnvironmentVariables["LARP_LAUNCHER_DIR"] = dir;
            using (Process parent = Process.Start(info))
            {
                if (!parent.WaitForExit(15000)) { parent.Kill(); parent.WaitForExit(); throw new Exception("Play did not close the launcher"); }
                if (parent.ExitCode != 0) throw new Exception("Detached parent failed");
            }
            Same("preload uses the runtime run command", File.ReadAllText(Path.Combine(dir, "preloaded")), "2600");
            File.WriteAllText(Path.Combine(dir, "released"), "");
            if (!System.Threading.SpinWait.SpinUntil(() => File.Exists(Path.Combine(dir, "done")), 10000))
                throw new Exception("Detached child did not finish after parent exit");
            int childId = int.Parse(File.ReadAllText(Path.Combine(dir, "done")));
            try { using (Process child = Process.GetProcessById(childId)) child.WaitForExit(5000); }
            catch (ArgumentException) { } // The child already exited.

            Same("detached output after parent exit", File.ReadAllText(Path.Combine(dir, @"logs\play.log")).Trim(), "series-s|2600|on" + Environment.NewLine + "child-stderr");
            File.Delete(Path.Combine(dir, "released"));
            File.Delete(Path.Combine(dir, "ready"));
            File.Delete(Path.Combine(dir, "done"));
            info.Arguments = "--test-follow";
            using (Process parent = Process.Start(info))
            {
                if (!System.Threading.SpinWait.SpinUntil(() => File.Exists(Path.Combine(dir, "ready")), 10000) || parent.HasExited)
                    throw new Exception("Supervised launcher did not stay with its child");
                File.WriteAllText(Path.Combine(dir, "released"), "");
                if (!parent.WaitForExit(15000) || parent.ExitCode != 0) throw new Exception("Supervised launcher did not finish");
            }
            string[] tracked = Directory.GetFiles(Path.Combine(dir, "logs"), "larp-*.log");
            Same("supervised log", (tracked.Length == 1 && File.ReadAllText(tracked[0]).Contains("child-stderr")).ToString(), "True");
        }

        static void ReleaseArt(string repo)
        {
            string path = Path.Combine(Store.Dir, "backdrop.jpg");
            File.Copy(Path.Combine(repo, @"launcher\backdrop.jpg"), path);
            try
            {
                Theme.ReleaseArt();
                var old = Theme.Backdrop();
                if (old == null) throw new Exception("test backdrop missing");
                var size = old.Size;
                Theme.ReleaseArt();
                Theme.ReleaseArt();
                bool disposed = false;
                try { GC.KeepAlive(old.Width); }
                catch (ArgumentException) { disposed = true; }
                Same("hidden backdrop disposed", disposed.ToString(), "True");
                var again = Theme.Backdrop();
                Same("restore reloads backdrop", (again != old && again.Size == size).ToString(), "True");
                Same("visible paints reuse image", (again == Theme.Backdrop()).ToString(), "True");
            }
            finally { Theme.ReleaseArt(); File.Delete(path); }
        }

        // In English no row keeps a Spanish text (a text missing from Lang.cs's table shows as written).
        static void English()
        {
            string was = L.Code;
            L.Code = "en";
            try
            {
                Regex spanish = new Regex("[áéíóúñÁÉÍÓÚÑ¿¡]|\\b(el|la|los|las|del|para|con|una|que|en)\\b");
                foreach (Opt o in Settings.Options())
                {
                    List<string> texts = new List<string>(new string[] { o.Label, o.Hint });
                    foreach (string[] per in new string[][] { o.Names, o.Notes, o.Tags }) if (per != null) texts.AddRange(per);
                    foreach (string t in texts)
                        if (t != null && spanish.IsMatch(t)) Same(o.Key + ": English text", t, "(no Spanish)");
                }
                Same("English language row", Array.Find(Settings.Options(), o => o.Key == "language").Names[1], "Spanish");
                Same("English suffix", L.T("Nitidez") + "|" + L.T("Elige cómo ampliar la imagen a la resolución de salida. DLSS requiere una NVIDIA RTX. Si eliges DLSS en una GPU AMD o Intel, Vespera usa FSR. También puedes cambiarlo en F10.").EndsWith(" You can also change it in F10.").ToString(), "Sharpening|True");
                Same("English format", L.F("Actualizar a {0}", "1.3.0"), "Update to 1.3.0");
                // Advanced's card and an empty executable box.
                Same("English card and empty path", L.T("Opciones técnicas") + "|" + L.T("Sin elegir"), "Technical options|Not chosen");
                Same("language for a row value", L.For("es", "fr") + L.For("auto", "fr") + L.For("", "fr") + L.For("de", "es"), "esenenen");
                Same("Windows' language until one is picked", L.For("auto", "es") + L.For("", "es") + L.For("en", "es"), "esesen");
            }
            finally { L.Code = was; }
            Same("Spanish stays as written", L.T("Nitidez"), "Nitidez");
        }

        static void RowMenu(Opt row)
        {
            int reset = Array.IndexOf(row.Values, row.Otherwise);
            int other = (reset + 1) % row.Values.Length;
            int suggested = (reset + 2) % row.Values.Length;
            row.Recommended = row.Values[suggested];
            Store store = Stored(row.Key, row.Values[other]);
            int writes = 0;
            using (HelpPane help = new HelpPane())
            using (OptionsPanel panel = new OptionsPanel(store, help, 550, new Opt[] { row }, delegate { writes++; }))
            {
                var label = panel.Controls[0];
                var control = panel.Controls[1];
                var menu = control.ContextMenuStrip;
                var up = typeof(System.Windows.Forms.Control).GetMethod("OnMouseUp",
                    System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic);
                foreach (var source in new[] { label, control })
                {
                    up.Invoke(source, new object[] { new System.Windows.Forms.MouseEventArgs(System.Windows.Forms.MouseButtons.Right, 1, 1, 1, 0) });
                    Same("row menu available", (menu != null && source.ContextMenuStrip == menu && panel.BuildMenu(source)).ToString(), "True");
                    Same("recommendation label", menu.Items[0].Text, "Usar valor recomendado · " + row.Names[suggested]);
                    menu.Items[menu.Items.Count - 1].PerformClick();
                }
                Same("opening and help preserve selection", row.Of(store), row.Values[other]);
                Same("no implicit save", writes.ToString(), "0");
                menu.Items[0].PerformClick();
                Same("explicit recommendation", row.Of(Store.Load()), row.Recommended);
                row.Recommended = row.Otherwise;
                panel.BuildMenu(label);
                Same("no duplicate recommendation", menu.Items.Count.ToString(), "3");
                menu.Items[0].PerformClick();
                Same("explicit reset", row.Of(Store.Load()), row.Otherwise);
                Same("one change per command", writes.ToString(), "2");
                control.Enabled = false;
                Same("disabled row", panel.BuildMenu(label).ToString(), "False");
            }
        }

        // Frame generation by card, and the FPS limit a PC holds.
        static void FrameGeneration()
        {
            Func<string, double, string> fg = delegate(string card, double vram) { int most; string by = Machine.FrameGeneration(card, vram, out most); return (by ?? "none") + " " + most; };
            Same("FG, RTX 4050 Laptop", fg("NVIDIA GeForce RTX 4050 Laptop GPU", 6), "dlss 2");
            Same("FG, RTX 5070", fg("NVIDIA GeForce RTX 5070", 12), "dlss 4");
            Same("FG, RTX 3060", fg("NVIDIA GeForce RTX 3060", 12), "fsr 2");
            Same("FG, RX 6600", fg("AMD Radeon RX 6600", 8), "fsr 2");
            Same("FG, small card", fg("Intel(R) UHD Graphics", 1), "none 0");
            Same("FG, no card", fg(null, 0), "none 0");
            // Ray tracing (DXR 1.1) by card name; unsure: on.
            Func<string, string> rt = delegate(string card) { return Machine.RayTracing(card) ? "y" : "n"; };
            Same("RT, RTX, RX 6000+, Arc, unknown", rt("NVIDIA GeForce RTX 2060") + rt("NVIDIA GeForce RTX 4050 Laptop GPU") + rt("NVIDIA Quadro RTX 4000")
                + rt("AMD Radeon RX 6600") + rt("AMD Radeon RX 7900 XTX") + rt("Intel(R) Arc(TM) A770 Graphics") + rt(null), "yyyyyyy");
            Same("RT, GTX, GT, MX, Quadro, RX 400/500/5000, Vega, Intel iGPU", rt("NVIDIA GeForce GTX 1660 Ti") + rt("NVIDIA GeForce GTX 1080 Ti")
                + rt("NVIDIA GeForce GT 1030") + rt("NVIDIA GeForce MX450") + rt("NVIDIA Quadro P4000") + rt("Radeon RX 580 Series") + rt("AMD Radeon RX 5700 XT")
                + rt("Radeon RX Vega") + rt("Intel(R) UHD Graphics 630") + rt("Intel(R) Iris(R) Xe Graphics"), "nnnnnnnnnn");
            Same("NVIDIA by name", (Machine.Nvidia("NVIDIA GeForce RTX 4050 Laptop GPU") ? "y" : "n") + (Machine.Nvidia("AMD Radeon RX 6600") ? "y" : "n") + (Machine.Nvidia(null) ? "y" : "n"), "ynn");
            // NVIDIA's shader heap, from nv-profile's report (as the runtime prints it).
            string report = "larp.exe: profile \"larp\", shader heap 1024 MiB (0x40000000)\r\nvespera.exe: profile \"Larp (shader heap)\", shader heap 2048 MiB (0x80000000)\r\n";
            Same("heap, set", Machine.HeapMB(report, "vespera.exe") + " " + Machine.HeapMB(report, "larp.exe"), "2048 1024");
            Same("heap, default", Machine.HeapMB("vespera.exe: in no profile, shader heap not set (the driver's 512 MiB)\r\n", "vespera.exe")
                + " " + Machine.HeapMB("vespera.exe: profile \"x\", shader heap not set (the driver's 512 MiB)", "vespera.exe"), "0 0");
            Same("heap, not named", Machine.HeapMB("larp.exe: in no profile, shader heap not set (the driver's 512 MiB)", "vespera.exe") + " " + Machine.HeapMB(null, "vespera.exe"), "-1 -1");
            // A report's ZIP from zip-logs' output, and the PC's facts.
            Same("report zip", Report.Zip("in the zip: logs/play.log\r\nLogs zipped (12 KB, Windows username stripped): D:\\V\\logs\\larp-logs-1.zip\r\n") + "|" + Report.Zip("No log files found yet.\r\n"), "D:\\V\\logs\\larp-logs-1.zip|");
            Same("report facts, NVIDIA", Report.Facts("1.1.0", "NVIDIA GeForce RTX 4050 Laptop GPU", 6, 15.7, 35.2, 12, 0, "24H2, build 26100"),
                "Vespera 1.1.0 · NVIDIA GeForce RTX 4050 Laptop GPU (6 GB) · RAM 16 GB · RAM + page file 35 GB · 12 threads · NVIDIA shader heap 512 MiB · Windows 24H2, build 26100");
            Same("report facts, GTX and others", Report.Facts("0", "NVIDIA GeForce GTX 1660 Ti", 6, 16, 23, 12, 2048, null) + " | " + Report.Facts("1.1.0", "AMD Radeon RX 6600", 8, 32, 0, 12, -2, null),
                "Vespera 0 · NVIDIA GeForce GTX 1660 Ti (6 GB), no DXR 1.1 · RAM 16 GB · RAM + page file 23 GB · 12 threads · NVIDIA shader heap 2048 MiB | Vespera 1.1.0 · AMD Radeon RX 6600 (8 GB) · RAM 32 GB · 12 threads");
            Same("steady FPS", Recommended.Fps(16, 12) + Recommended.Fps(32, 8) + Recommended.Fps(32, 12) + Recommended.Fps(64, 32), "30306060");
        }

        static string Sha(byte[] b) { using (SHA256 h = SHA256.Create()) return BitConverter.ToString(h.ComputeHash(b)).Replace("-", "").ToLowerInvariant(); }

        static byte[] Zip(params string[] entries)
        {
            using (MemoryStream m = new MemoryStream())
            {
                using (ZipArchive a = new ZipArchive(m, ZipArchiveMode.Create, true))
                    foreach (string e in entries)
                    {
                        ZipArchiveEntry z = a.CreateEntry(e);
                        if (!e.EndsWith("/")) using (StreamWriter w = new StreamWriter(z.Open())) w.Write(e);
                    }
                return m.ToArray();
            }
        }

        // Updates: versions, the signed text, the download from a release folder (file://, as GitHub's) and the
        // unpacking, which no entry may leave.
        [System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Auto)]
        static extern IntPtr SendMessage(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam);

        static void ScrollRows(Opt[] opts)
        {
            Opt[] rows = new[] { Kind.Slider, Kind.Segments, Kind.List }
                .Select(kind => opts.First(o => o.Kind == kind)).ToArray();
            int changes = 0;
            using (GlassScroll scroll = new GlassScroll())
            using (HelpPane help = new HelpPane())
            using (OptionsPanel panel = new OptionsPanel(new Store(), help, 500, rows, delegate { changes++; }))
            {
                scroll.SetBounds(0, 0, 550, 120);
                scroll.AutoScrollMinSize = new System.Drawing.Size(500, 1000);
                scroll.Controls.Add(panel);
                scroll.CreateControl();
                foreach (System.Windows.Forms.Control c in panel.Controls)
                {
                    if (!(c is IPick)) continue;
                    int before = ((IPick)c).Picked;
                    scroll.AutoScrollPosition = System.Drawing.Point.Empty;
                    foreach (int delta in new[] { -120, 120 })
                    {
                        SendMessage(c.Handle, 0x020A, new IntPtr(delta << 16), IntPtr.Zero);
                        Same(c.GetType().Name + " wheel preserves selection", ((IPick)c).Picked.ToString(), before.ToString());
                        if (delta < 0) Same("wheel reaches parent " + c.GetType().Name, (scroll.AutoScrollPosition.Y < 0).ToString(), "True");
                    }
                }
                Same("scrolling never saves", changes.ToString(), "0");
            }
        }

        static void Updates(string dir)
        {
            Same("versions", string.Join(",", new string[] { Updater.Compare("1.0.10", "1.0.9").ToString(), Updater.Compare("v1.2", "1.2.0").ToString(),
                Updater.Compare("1.2.4-beta", "1.2.5").ToString(), Updater.Compare("0", "1.0").ToString() }), "1,0,-1,-1");
            Same("installed, no VERSION", Updater.Installed(dir), "0");
            const string good = "version=1.3.0\ntag=v1.3.0\nzip=Vespera-windows-x64.zip\nsize=10\nsha256=" + "ab" + "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcd" + "\nnotes=one\\ntwo\n";
            Release r = Updater.Parse(good);
            Same("parsed", r == null ? "null" : r.Version + "|" + r.Tag + "|" + r.Zip + "|" + r.Size + "|" + r.Notes.Replace("\n", "/"), "1.3.0|v1.3.0|Vespera-windows-x64.zip|10|one/two");
            foreach (string[] bad in new string[][] { new[] { "zip=Vespera-windows-x64.zip", "zip=../x.zip" }, new[] { "zip=Vespera-windows-x64.zip", "zip=a/b.zip" },
                new[] { "version=1.3.0", "version=latest" }, new[] { "size=10", "size=-1" }, new[] { "size=10", "size=99999999999" },
                new[] { "tag=v1.3.0", "tag=v1 3" }, new[] { "sha256=ab", "sha256=zz" }, new[] { "version=1.3.0\n", "" } })
                Same("not parsed: " + bad[1], (Updater.Parse(good.Replace(bad[0], bad[1])) == null).ToString(), "True");

            // A key of this run's own in place of the project's.
            string key, pub;
            using (RSACryptoServiceProvider rsa = new RSACryptoServiceProvider(2048)) { rsa.PersistKeyInCsp = false; key = rsa.ToXmlString(true); pub = rsa.ToXmlString(false); }
            Func<byte[], byte[]> sign = delegate(byte[] text)
            {
                using (RSACryptoServiceProvider rsa = new RSACryptoServiceProvider()) { rsa.PersistKeyInCsp = false; rsa.FromXmlString(key); return rsa.SignData(text, "SHA256"); }
            };
            byte[] textBytes = Encoding.UTF8.GetBytes(good);
            Same("signed", Updater.Signed(textBytes, sign(textBytes), pub).ToString(), "True");
            Same("changed after signing", Updater.Signed(Encoding.UTF8.GetBytes(good.Replace("1.3.0", "9.9.9")), sign(textBytes), pub).ToString(), "False");
            Same("another key", Updater.Signed(textBytes, sign(textBytes), Updater.PublicKey).ToString(), "False");
            Same("not a signature", Updater.Signed(textBytes, new byte[] { 1, 2, 3 }, pub).ToString(), "False");

            Same("kept", string.Join(",", new string[] { "launcher.ini", "LAUNCHER.INI", "cache\\x.bin", "data/7952987A/settings.ini", "logs\\a.log", "screenshots\\s.png", ".update\\staging\\x" }
                .Select(x => Updater.Keeps(x).ToString()).ToArray()), "True,True,True,True,True,True,True");
            Same("replaced", string.Join(",", new string[] { "vespera-launcher.exe", "bin\\vespera.exe", "controls.ini", "README.md", "cachefile.txt" }
                .Select(x => Updater.Keeps(x).ToString()).ToArray()), "False,False,False,False,False");

            // A release folder as GitHub serves it: latest/download/<text> and download/<tag>/<zip>.
            string site = Path.Combine(dir, "releases"), root = Path.Combine(dir, "package");
            Directory.CreateDirectory(Path.Combine(site, @"latest\download"));
            Directory.CreateDirectory(Path.Combine(site, @"download\v1.3.0"));
            Directory.CreateDirectory(root);
            byte[] zip = Zip("vespera-launcher.exe", "bin/vespera.exe", "notices/", "notices/a.txt");
            File.WriteAllBytes(Path.Combine(site, @"download\v1.3.0\Vespera-windows-x64.zip"), zip);
            Action<string> publish = delegate(string text)
            {
                byte[] t = Encoding.UTF8.GetBytes(text);
                File.WriteAllBytes(Path.Combine(site, @"latest\download\vespera-update.txt"), t);
                File.WriteAllText(Path.Combine(site, @"latest\download\vespera-update.txt.sig"), Convert.ToBase64String(sign(t)));
            };
            string text1 = "version=1.3.0\ntag=v1.3.0\nzip=Vespera-windows-x64.zip\nsize=" + zip.Length + "\nsha256=" + Sha(zip) + "\nnotes=Fixes\n";
            publish(text1);
            string oldBase = Updater.Base, oldKey = Updater.PublicKey;
            Updater.Base = new Uri(site).AbsoluteUri;
            Updater.PublicKey = pub;
            try
            {
                Release latest = Updater.Latest("1.2.4");
                Same("latest", latest == null ? "null" : latest.Version + " " + latest.Notes, "1.3.0 Fixes");
                Same("up to date", (Updater.Latest("1.3.0") == null).ToString(), "True");
                long told = 0;
                string got = Updater.Download(latest, root, delegate(long n, long length) { told = n; });
                Same("downloaded", Sha(File.ReadAllBytes(got)) + " " + told, Sha(zip) + " " + zip.Length);
                string staging = Updater.Unpack(got, root);
                Same("unpacked", File.ReadAllText(Path.Combine(staging, @"bin\vespera.exe")) + "|" + File.Exists(Path.Combine(staging, @"notices\a.txt")), "bin/vespera.exe|True");
                // Another key's signature: nothing is trusted.
                Updater.PublicKey = oldKey;
                string error = "";
                try { Updater.Latest("1.2.4"); } catch (InvalidDataException e) { error = e.Message; }
                Same("signature not the project's", error, "the update's signature is not the project's");
                Updater.PublicKey = pub;
                // A text that says another size or SHA-256 than the ZIP's: not kept.
                foreach (string lie in new string[] { text1.Replace("size=" + zip.Length, "size=" + (zip.Length + 1)), text1.Replace(Sha(zip), Sha(new byte[1])) })
                {
                    publish(lie);
                    error = "";
                    try { Updater.Download(Updater.Latest("1.2.4"), root, null); } catch (InvalidDataException e) { error = e.Message; }
                    Same("download refused", error.StartsWith("the download's").ToString(), "True");
                }
            }
            finally { Updater.Base = oldBase; Updater.PublicKey = oldKey; }

            // No entry may leave the staging folder; an update with no launcher is refused.
            foreach (string[] entries in new string[][] { new[] { "vespera-launcher.exe", "../evil.txt" }, new[] { "vespera-launcher.exe", "bin/../../evil.txt" }, new[] { "bin/vespera.exe" } })
            {
                string z = Path.Combine(dir, "bad.zip");
                File.WriteAllBytes(z, Zip(entries));
                string error = "";
                try { Updater.Unpack(z, root); } catch (InvalidDataException e) { error = e.Message; }
                Same("refused: " + string.Join(" ", entries), (error.Length > 0 && !File.Exists(Path.Combine(Path.Combine(root, ".update"), "evil.txt")) && !File.Exists(Path.Combine(root, "evil.txt"))).ToString(), "True");
            }
            File.WriteAllText(Path.Combine(root, "VERSION"), "1.3.0\r\n");
            Same("installed", Updater.Installed(root), "1.3.0");
        }

        static void HardwareThresholds()
        {
            Same("round required space up",SetupHardware.Shortfall(15.99,25).ToString(),"10");
            Same("unknown space is not zero",SetupHardware.Shortfall(-1,25).ToString(),"0");
            Same("missing memory cannot be classified",SetupHardware.LowCommit(0).ToString(),"False");
            Same("under commit threshold",SetupHardware.LowCommit(Machine.CommitNeeded-1).ToString(),"True");
        }

        static void DesktopShell()
        {
            Same("development has no upgrade", MainForm.CanUpdate(Path.Combine(Path.GetTempPath(),Guid.NewGuid().ToString("N"))).ToString(),"False");
            Same("signature stays clear of tabs",Wordmark.SignatureSpace(300,290).ToString(),"0");
            Same("menu surface",new ShellTheme.Palette().ToolStripDropDownBackground.ToArgb().ToString(),Theme.Surface.ToArgb().ToString());
        }

        static void ImageHints()
        {
            var rows = Settings.Options();
            var textures = rows.First(o => o.Key == "textures");
            Same("textures explain memory", ImageGuide.Info(textures,new Store()).Contains("VRAM").ToString(), "True");
            Same("sharpness under scaling",rows.First(o => o.Key == "sharpening").Group.ToString(),Group.Main.ToString());
            Same("framegen sits beside fps", ImageGuide.Block("framegen").ToString(), ImageGuide.Block("fps").ToString());
        }

        sealed class ScrollProbe : GlassScroll
        {
            public int StyleBits { get { return CreateParams.ExStyle; } }
        }

        static void OpaqueScrolling()
        {
            using (var view = new ScrollProbe())
            using (var pane = new HelpPane())
            {
                Same("scroll subtree composition", ((view.StyleBits & 0x02000000) != 0).ToString(), "True");
                pane.Size = new System.Drawing.Size(280, 235);
                view.Controls.Add(pane);
                pane.Set("Zoom", "Description\n\nRecommendation · DLSS\n\nImpact\nText");
                pane.PerformLayout();
                var scroll = pane.Controls.OfType<GlassScroll>().Single();
                var body = scroll.Controls.OfType<GuideCopy>().Single();
                Same("help wraps inside the viewport", (body.Width <= scroll.Width && body.Height>0).ToString(),"True");
                foreach (System.Windows.Forms.Control c in pane.Controls)
                    Same("help contents fit after resize", (c.Right <= pane.Width && c.Bottom <= pane.Height).ToString(), "True");
            }
        }

        static void OfflinePractice()
        {
            StickKeys sample = StickKeys.Practice();
            var both = new HashSet<int> { 'W','A','L','K' };
            Same("practice sticks independent", (sample.Vector("",both).X < 0 && sample.Vector("rs_",both).Y > 0).ToString(),"True");
            var fine = new HashSet<int> { 'W', 'L', 18 };
            Same("fine sticks", (sample.Vector("", fine).Y == -0.5f && sample.Vector("rs_", fine).X == 0.5f).ToString(), "True");
            fine.Remove('L');
            Same("fine left alone", (sample.Vector("", fine).Y == -0.5f).ToString(), "True");
            var sticks = new StickMotion();
            Same("tap starts near center", (sticks.Update(sample, fine, 0) && sticks.Left.Y == -0.16f).ToString(), "True");
            fine.Add('L');
            sticks.Update(sample, fine, 50);
            Same("independent onset", (Math.Abs(sticks.Left.Y + 0.21f) < 0.001 && sticks.Right.X == 0.16f).ToString(), "True");
            for (int t = 100; t <= 450; t += 50) sticks.Update(sample, fine, t);
            Same("hold reaches half", (sticks.Left.Y == -0.5f && sticks.Right.X == 0.5f).ToString(), "True");
            fine.Clear();
            Same("spring returning", sticks.Update(sample, fine, 500).ToString(), "True");
            Same("stop at center", (!sticks.Update(sample, fine, 550) && sticks.Right.IsEmpty && sticks.Left.IsEmpty).ToString(), "True");
            Same("exercise has no configuration path",string.IsNullOrEmpty(sample.FileName).ToString(),"True");
            both.Clear();
            Same("release centers right", sample.Vector("rs_",both).IsEmpty.ToString(),"True");
        }

        static void PersonalProfiles()
        {
            Same("reject control characters", SavedProfiles.Valid("A\nB").ToString(), "False");
            var s = Stored("visual_profiles_v1", "VmVzcGVyYQ==:fps=MzA=;game_exe=YQ==;extra=YQ==;textures=%%%","fps","60");
            var lib = new SavedProfiles(s,Settings.Options());
            Same("only safe keys in preview",lib.Preview(0).Count.ToString(),"1");
            Same("personal preview never applies",s.Get("fps",""),"60");
            Same("profile name case insensitive",lib.Find("vespera").ToString(),"0");
        }

        static void SaveNotice()
        {
            Same("failed saves never signal success",MainForm.SaveMessage(false,true),L.T("Cambios pendientes de guardar."));
            Same("local only",MainForm.SaveMessage(true,false),L.T("Ajustes locales guardados. Falta instalar el motor."));
        }

        static void CancelPaths()
        {
            Store store = Store.Load();
            foreach (string key in new string[] { "data_dir", "cache_dir", "streamline_dir", "bindings" })
            {
                string path = Path.Combine(Store.Dir, key);
                AdvancedForm.SavePath(store, key, System.Windows.Forms.DialogResult.OK, path);
                Same(key + " cancel", AdvancedForm.SavePath(store, key, System.Windows.Forms.DialogResult.Cancel, "").ToString(), "False");
                Same(key + " still selected", Settings.SelectedPath(store, key), path);
                Same(key + " persisted", Settings.SelectedPath(Store.Load(), key), path);
                AdvancedForm.SavePath(store, key, System.Windows.Forms.DialogResult.OK, "");
                Same(key + " explicit default", Settings.SelectedPath(Store.Load(), key), "");
            }
        }

        [STAThread]
        static int Main(string[] args)
        {
            if (args.Length == 1 && args[0] == "--write-preset") { Settings.Apply6GB(Store.Load(), "30", true); return 0; }
            if (args.Length == 1 && (args[0] == "--test-play" || args[0] == "--test-follow"))
            {
                Store fixture = Store.Load();
                Settings.Apply6GB(fixture, "30", true);
                bool follow = args[0] == "--test-follow";
                if (follow) fixture.Set("close_on_play", "off");
                fixture.Set("game_exe", "fixture-launcher.exe");
                fixture.Set("precompile", follow ? "off" : "on");
                fixture.Set("auto_update", "off");   // no network in the tests
                fixture.Save();
                MainForm.CloseWait = 1;   // the child waits for the launcher's exit (at most 10 s)
                using (MainForm form = new MainForm())
                {
                    form.Opacity = 0;
                    form.ShowInTaskbar = false;
                    form.Shown += delegate
                    {
                        form.AcceptButton.PerformClick();
                        if (!follow) return;
                        form.Close();
                        if (!form.WaitingWithoutPolling) Environment.ExitCode = 4;
                    };
                    System.Windows.Forms.Application.Run(form);
                }
                return Environment.ExitCode;
            }
            if (args.Length > 0 && args[0] == "run")
            {
                if (Environment.GetEnvironmentVariable("LARP_PRELOAD") == "1")
                {
                    File.WriteAllText("preloaded", args[Array.IndexOf(args, "--stream-budget") + 1]);
                    return 0;
                }
                File.WriteAllText("ready", "");
                if (!System.Threading.SpinWait.SpinUntil(() => File.Exists("released"), 10000)) return 1;
                Console.WriteLine(args[Array.IndexOf(args, "--console") + 1] + "|" +
                    args[Array.IndexOf(args, "--stream-budget") + 1] + "|" + Environment.GetEnvironmentVariable("LARP_REFLEX"));
                Console.Error.WriteLine("child-stderr");
                File.WriteAllText("completing", Process.GetCurrentProcess().Id.ToString());
                File.Move("completing", "done");
                return 0;
            }
            // The launcher's own settings file (a panel saves it at every pick): in a folder of this run.
            string testStore = Path.Combine(Path.GetTempPath(), "vespera-launcher-test-store-" + Guid.NewGuid().ToString("N"));
            Environment.SetEnvironmentVariable("LARP_LAUNCHER_DIR", testStore);
            Environment.SetEnvironmentVariable("LARP_SCREENSHOTS_DIR", null);
            if (Store.Dir != testStore) throw new Exception("Test store is not isolated");
            // The rows' texts as written (Spanish); English() checks the other language.
            L.Code = "es";
            English();
            HardwareThresholds();
            DesktopShell();
            ImageHints();
            OpaqueScrolling();
            OfflinePractice();
            PersonalProfiles();
            SaveNotice();
            CancelPaths();
            FrameGeneration();
            // The start's card stays until the game's window, which came at 14 to 22 s in Tests 42-44.
            Same("the start's card outlasts the engine's start", (MainForm.DefaultCloseWait >= 30).ToString(), "True");
            // The dark ink on Play and on the primary buttons (amber to coral) reads at 4.5:1 or more,
            // lightened under the mouse and darkened while pressed (FlatButton's own mixes).
            {
                Func<byte, double> linear = c => Math.Pow((c / 255.0 + 0.055) / 1.055, 2.4);
                Func<System.Drawing.Color, double> lum = c => 0.2126 * linear(c.R) + 0.7152 * linear(c.G) + 0.0722 * linear(c.B);
                double ink = lum(Theme.OnAccent);
                foreach (var endpoint in new[] { FlatButton.PlayFrom, FlatButton.PlayTo, Theme.Accent, Theme.AccentPurple })
                    foreach (var state in new[] { Theme.Mix(endpoint, System.Drawing.Color.White, 0.14), Theme.Mix(endpoint, System.Drawing.Color.Black, 0.16) })
                        Same("dark ink on Play and the primary buttons, hovered or pressed", ((lum(state) + 0.05) / (ink + 0.05) >= 4.5).ToString(), "True");
            }
            // 8 GB cards, 16 GB of RAM, 6 cores: the lightest settings, never 4K.
            Check("NVIDIA GeForce RTX 4060", 8, 15.8, 12, 1080, "console=series-s resolution=1920x1080 upscaler=dlss upscaler_mode=performance textures=1 level down framegen=off fps=30");
            Check("AMD Radeon RX 6600", 8, 15.8, 6, 1440, "console=series-s resolution=1920x1080 upscaler=fsr upscaler_mode=performance textures=1 level down framegen=off fps=30");
            Check("NVIDIA GeForce RTX 5080", 15.9, 31.6, 16, 1440, "resolution=2560x1440 upscaler=dlss upscaler_mode=balanced framegen=off fps=60");
            Check("NVIDIA GeForce RTX 4090", 24, 64, 32, 2160, "resolution=2560x1440 upscaler=dlss upscaler_mode=quality framegen=off fps=60");
            {
                var box = new System.Drawing.Rectangle(13, 37, 91, 23);
                var right = new System.Drawing.Rectangle(box.Right, 37, 100, 23);
                foreach (int dpi in new[] { 96, 120, 144, 192, 96 })
                    Same("DPI adjacent edges", Scaling.AtDpi(box, dpi).Right.ToString(), Scaling.AtDpi(right, dpi).Left.ToString());
                Same("100% design", Scaling.AtDpi(box, 96).ToString(), box.ToString());
            }
            // No RTX: FSR.
            Same("a delay does not prove compilation", LaunchProgress.Waiting(91.9), "Esperando la ventana del juego · 91 s");
            NightTests.Check(Same);
            Check("NVIDIA GeForce GTX 1080 Ti", 11, 32, 12, 1440, "resolution=2560x1440 upscaler=fsr upscaler_mode=balanced framegen=off fps=60");
            Check(null, 0, 16, 8, 0, "resolution=1920x1080 framegen=off fps=30");

            Opt[] opts = Settings.Options();
            Rows(opts, args.Length > 0 ? args[0] : ".");
            Same("home missing executable", HomeView.Headline(true, false), "Elige tu copia del juego");
            Same("home missing runtime", HomeView.Headline(false, true), "Falta el motor de Vespera");
            Same("no Play without engine", HomeView.Primary(false, true), "Revisar instalación");
            Same("unknown memory", DesktopFacts.Amount(0), "—");
            using (var d = new ImageDeck(new System.Windows.Forms.Panel(),new System.Windows.Forms.Panel()))
            {
                d.Height = 180;
                d.Fit(360, 500);
                d.MoveTo(1000);
                Same("single sheet lower limit", d.Offset.ToString(), "320");
                d.MoveTo(-2);
                Same("single sheet upper limit", d.Offset.ToString(), "0");
            }
            Same("home configured", HomeView.Headline(true, true), "Listo para jugar");
            using (var chat = NavigationArt.Channel(true))
            using (var channel = NavigationArt.Channel(false))
                Same("community icons share scale",chat.Size.ToString(),channel.Size.ToString());
            Same("narrow layout", HomeView.Stacked(600, 96).ToString(), "True");
            RowMenu(Array.Find(Settings.Options(), o => o.Key == "upscaler_mode"));
            // The banner moves only on Home, seen and active, with no game starting or running, and Windows'
            // animations on: never while the game plays (the launcher is then hidden and busy).
            Same("banner moves on Home", Panorama.Moves(true, false, true, true, false, true, false).ToString(), "True");
            Same("banner still while a game runs", Panorama.Moves(true, false, true, true, true, true, false).ToString(), "False");
            Same("banner still when hidden", Panorama.Moves(false, false, false, true, true, true, false).ToString(), "False");
            Same("banner still when minimized", Panorama.Moves(true, true, false, true, false, true, false).ToString(), "False");
            Same("banner still in another window", Panorama.Moves(true, false, false, true, false, true, false).ToString(), "False");
            Same("banner still on Picture", Panorama.Moves(true, false, true, false, false, true, false).ToString(), "False");
            Same("banner still without animations", Panorama.Moves(true, false, true, true, false, false, false).ToString(), "False");
            // The controls window: larp's preview read whole, the game's actions by place, the pads' names.
            {
                StickKeys k = StickKeys.Read("sticks-v1=custom\nup=87:W\nleft=65:A\ndown=83:S\nright=68:D\nrs_up=73:I\nrs_left=74:J\nrs_down=75:K\nrs_right=76:L\n" +
                    "walk=90:Z\nleft_drag=5:Mouse4\nright_drag=6:Mouse5\nmouse=18:Alt\nfoot.a=13:Enter|32:Space\nfoot.ls=16:Shift\ncar.a=32:Space\nlt=2:Mouse2\n" +
                    "driving=1\nfile=C:\\x\\controls.ini\n");
                Same("preview: driving and a button's keys", k.Driving + "|" + string.Join(",", k.NamesOf("foot.a").ToArray()) + "|" + k.NameOf(32), "True|Enter,Space|Space");
                Same("preview: generic Shift held lights a side's", ControlActions.KeyHeld(0xA0, new HashSet<int> { 0x10 }) + "|" + ControlActions.KeyHeld(16, new HashSet<int> { 0x10 }), "True|True");
                Same("preview: WASD one chip", string.Join(",", ControlActions.Chips(new List<string> { "W", "A", "S", "D" }).ToArray()), "WASD");
                var foot = ControlActions.Of(0, true);
                Same("on foot: twenty actions, each with a pad control", foot.Count + "|" + foot.TrueForAll(x => x.Pad.Length > 0), "20|True");
                Same("at the wheel with keyboard driving", ControlActions.Of(1, true)[0].Keys + "|" + ControlActions.Of(1, true)[4].Keys, "up|car.a");
                Same("at the wheel without it", ControlActions.Of(1, false)[0].Keys + "|" + ControlActions.Of(1, false)[4].Keys, "rt|foot.a");
                Same("pad names", ControlActions.PadText("lb", false) + ControlActions.PadText("lb", true) + ControlActions.PadText("rt", true) + ControlActions.PadText("rs", true), "LBL1R2R3");
                Same("pad device from the prompt icons", KeyPreviewForm.DeviceFor("playstation") + "" + KeyPreviewForm.DeviceFor("xbox") + KeyPreviewForm.DeviceFor("auto") + KeyPreviewForm.DeviceFor("keys"), "2100");
                var pad = new Gamepad.State { Buttons = 0x1000 | 0x0040 | 0x0080, LY = 20000 };
                Same("pad lights", ControlActions.PadLit("a", pad) + "|" + ControlActions.PadLit("focus", pad) + "|" + ControlActions.PadLit("lup", pad) + "|" + ControlActions.PadLit("b", pad), "True|True|True|False");
            }
            // Further switches: a stray comma, a line without =, a name twice.
            {
                var found = Settings.ExtraProblems("OWNED=1\nPRELOAD_THREADS=6, \nCARD_TIMES=1\nnot a switch\nLARP_OWNED=0\n# a note\n");
                Same("extra problems", found.Count.ToString(), "3");
                Same("extra: the comma", found[0].Contains("PRELOAD_THREADS") && found[0].Contains("2") ? "ok" : found[0], "ok");
                Func<string, bool> fits = s => s.Length <= 24;
                Same("path cut in its middle", GameExe.Fit(@"(por defecto: C:\Users\someone\AppData\Local\Vespera\cache)", s => s.Length <= 34), @"(por defecto: C:\…\Vespera\cache)");
                Same("text cut at its end", GameExe.Fit("(controles predeterminados)", fits), "(controles predetermina…");
                Same("extra: none in a clean list", Settings.ExtraProblems("OWNED=1\nCARD_TIMES=1\nA=0 B=1\n").Count.ToString(), "0");
            }
            // The driver cache's drive, through a junction.
            {
                string root = Path.Combine(Path.GetTempPath(), "vespera-junction-" + Guid.NewGuid().ToString("N"));
                string target = Path.Combine(root, "target"), link = Path.Combine(root, "link");
                Directory.CreateDirectory(target);
                try
                {
                    var mk = Process.Start(new ProcessStartInfo("cmd.exe", "/c mklink /J \"" + link + "\" \"" + target + "\"") { CreateNoWindow = true, UseShellExecute = false });
                    mk.WaitForExit(5000);
                    Same("real path through a junction", string.Equals(Machine.RealPath(link), Machine.RealPath(target), StringComparison.OrdinalIgnoreCase) && Machine.RealPath(link).EndsWith("target") ? "target" : Machine.RealPath(link), "target");
                    Same("real path of nothing", Machine.RealPath(Path.Combine(root, "none")), "");
                }
                finally { try { Directory.Delete(link); Directory.Delete(root, true); } catch (Exception) { } }
            }
            Same("banner rests after a minute without input", Panorama.Rests(59999).ToString() + Panorama.Rests(60000).ToString(), "FalseTrue");
            Same("banner frame rate", (1000 / Panorama.FrameMs).ToString(), "20");
            Same("banner still in high contrast", Panorama.Moves(true, false, true, true, false, true, true).ToString(), "False");
            Same("the sky follows the hour", string.Join(",", Array.ConvertAll(new[] { 4, 5, 15, 16, 19, 20 }, h => Night.Sky(h))), "noche,alba,alba,tarde,tarde,noche");
            Same("the city lights with the hours", Night.Share(0) + " " + (Night.Share(48) == .48) + " " + Night.Share(250), "0 True 1");
            {
                // The history: a session read from its log once, grown if it went on, kept when play.log is emptied.
                string root = Path.Combine(Path.GetTempPath(), "vespera-played-" + Guid.NewGuid().ToString("N")), logs = Path.Combine(root, "logs"), kept = Path.Combine(root, "data", "playtime.txt"), play = Path.Combine(logs, "play.log");
                Directory.CreateDirectory(logs);
                Func<string, string, string> run = (a, b) => "\u001b[2m2026-12-20T" + a + ".1Z\u001b[0m start\n" + string.Concat(System.Linq.Enumerable.Repeat("x 20.0 fps, 50.0 ms/frame\n", 20000)) + "2026-12-20T" + b + ".9Z end\n";
                try
                {
                    Same("no history yet", PlayHistory.Load(kept).Count.ToString(), "0");
                    File.WriteAllText(play, run("10:00:00", "10:30:00"));
                    var h = PlayHistory.Load(kept);
                    Same("session read", h.Read(logs, null) + " " + h.Count + " " + h.Last.Seconds + " " + (h.Last.Fps == 20), "True 1 1800 True");
                    Same("history saved", h.Save(kept) + " " + PlayHistory.Load(kept).Last.Seconds, "True 1800");
                    Same("read again: nothing new", PlayHistory.Load(kept).Read(logs, null).ToString(), "False");
                    File.WriteAllText(play, run("10:00:00", "11:00:00"));
                    h = PlayHistory.Load(kept); h.Read(logs, null);
                    Same("the same session went on", h.Count + " " + h.Last.Seconds, "1 3600");
                    h.Save(kept);
                    File.WriteAllText(play, run("23:00:00", "23:00:20"));
                    h = PlayHistory.Load(kept);
                    Same("a start of seconds is no session, the log's loss no loss", h.Read(logs, null) + " " + h.Count + " " + h.Hours, "False 1 1");
                    File.WriteAllText(kept, "rubbish\n2026-12-20T10:00:00\t-5\t1\t1\n2026-12-20T10:00:00\t60\t18.4\t3\n");
                    Same("bad lines left out", PlayHistory.Load(kept).Count + " " + PlayHistory.Load(kept).Last.Shots, "1 3");
                }
                finally { foreach (string f in new[] { play, kept }) File.Delete(f); Directory.Delete(logs); Directory.Delete(Path.GetDirectoryName(kept)); Directory.Delete(root); }
                Same("spans", HomeCard.Span(20) + " " + HomeCard.Span(762) + " " + HomeCard.Span(3840), "1 min 13 min 1 h 04 min");
            }
            using (var still = new Panorama())
            {
                still.Animate(true, false, true, true, true);
                Same("no clock while busy", still.Moving.ToString(), "False");
            }
            // Home's headline names its state over the words, and lines split on their dots.
            Same("kicker ready", HomeView.Kicker(true, true), "Todo listo");
            Same("kicker without executable", HomeView.Kicker(true, false), "Un paso más");
            Same("kicker without engine", HomeView.Kicker(false, true), "Instalación incompleta");
            Same("line parts", string.Join("|", Neon.Parts("1920x1080   ·   Sin bordes · Series S")), "1920x1080|Sin bordes|Series S");
            Same("line without dots", string.Join("|", Neon.Parts("Revisa la carpeta del motor antes de jugar.")), "Revisa la carpeta del motor antes de jugar.");
            Same("empty line", Neon.Parts("").Length.ToString(), "0");
            // The executable the launcher asks for is the one the batch profiles run.
            Same("expected executable", File.ReadAllText(Path.Combine(args.Length > 0 ? args[0] : ".", @"docs\launchers\3-Play-SeriesS-KBM.bat")).Contains("\\" + GameExe.Name + "\"").ToString(), "True");
            Same("installation identity", Instance.SameFile(@"C:\one\bin\vespera.exe", @"C:\two\bin\vespera.exe").ToString(), "False");
            Same("installation casing", Instance.SameFile(@"C:\ONE\bin\vespera.exe", @"c:\one\bin\vespera.exe").ToString(), "True");
            // The channels' buttons open the links the READMEs give.
            foreach (string readme in new string[] { "README.md", "README.es.md" })
            {
                string text = File.ReadAllText(Path.Combine(args.Length > 0 ? args[0] : ".", readme));
                Same(readme + " has the launcher's Fluxer and Telegram links", (text.Contains("(" + MainForm.FluxerUrl + ")") && text.Contains("(" + MainForm.TelegramUrl + ")")).ToString(), "True");
            }
            {
                Same("unsupported runtime", (StickKeys.Read("") == null).ToString(), "True");
                var layout = StickKeys.Read("sticks-v1=custom\nup=87:W\nleft=\ndown=\nright=\nrs_up=73:I\nrs_left=\nrs_down=\nrs_right=76:L\nwalk=\nleft_drag=\nright_drag=6:Mouse5\nmouse=18:Alt");
                var held = new HashSet<int> { 87, 73, 76 };
                Same("unbound", layout.Labels["left"], "—");
                Same("two sticks", (layout.Vector("", held).Y == -1 && Math.Abs(layout.Vector("rs_", held).X - 0.707) < 0.001).ToString(), "True");
            }
            // What Recommended sets is in the rows' lists.
            foreach (KeyValuePair<string, string> p in Recommended.For("NVIDIA GeForce RTX 4060", 8, 15.8, 12, 1080))
                Same("recommended " + p.Key + "=" + p.Value + " is a row's value", (Array.IndexOf(Array.Find(opts, o => o.Key == p.Key).Values, p.Value) >= 0).ToString(), "True");

            // The variables: nothing chosen, every row changed, a stored value no list has (the default runs, as
            // the list shows), Further switches.
            ScrollRows(opts);
            const string defaults = "LARP_DISPLAY_MODE=borderless LARP_MFG_UNLOCKER=0 LARP_MOUSE_CAMERA=direct LARP_NO_TEARING=1 LARP_RESOLUTION=1920x1080";
            Same("env defaults", Env(new Store(), opts), defaults);
            Same("unsupported stored choices fall back", Env(Stored("kept_mips", "invalid", "audio_lock", "bad"), opts), defaults);
            Same("decoded UI text", Array.Find(opts, o => o.Key == "heap_block").Label, "Tama\u00f1o de bloques VRAM");
            Opt languageRow = Array.Find(opts, o => o.Key == "language");
            using (var segment = new Segmented(languageRow))
            using (var range = new Slider(languageRow))
            {
                var group = segment.AccessibilityObject;
                group.GetChild(1).DoDefaultAction();
                Same("spoken selection", group.Value, languageRow.Names[1]);
                segment.Enabled = false;
                group.GetChild(0).DoDefaultAction();
                Same("disabled selection", segment.Picked.ToString(), "1");
                Same("range role", range.AccessibilityObject.Role.ToString(), "Slider");
            }
            Same("Spanish name", Array.Find(opts, o => o.Key == "language").Names[1], "Espa\u00f1ol");
            Same("further switches, several on a line", string.Join("|", Settings.ExtraItems("LARP_MEMORY_LINE=0 LARP_DRIVER_CACHE_PRESSURE_MB=0\nLARP_CACHE_DIR=My Games\\x\n# c=1\nreflex=boost")),
                "LARP_MEMORY_LINE=0|LARP_DRIVER_CACHE_PRESSURE_MB=0|LARP_CACHE_DIR=My Games\\x|reflex=boost");
            Same("env, further switches", Env(Stored("extra", "reflex=boost\n# no\nLARP_RESOLUTION = 1920x1080"), opts),
                "LARP_DISPLAY_MODE=borderless LARP_MFG_UNLOCKER=0 LARP_MOUSE_CAMERA=direct LARP_NO_TEARING=1 LARP_REFLEX=boost LARP_RESOLUTION=1920x1080");
            Same("runtime switches", Env(Stored("fg_backend", "ngx", "mouse_mode", "stick", "audio_lock", "off", "shadow_replace", "od", "kept_mips", "256"), opts),
                "LARP_AUDIO_LOCK=0 LARP_DISPLAY_MODE=borderless LARP_FG_BACKEND=ngx LARP_KEPT_MIPS_MB=256 LARP_MFG_UNLOCKER=0 LARP_MOUSE_CAMERA=stick LARP_NO_TEARING=1 LARP_NVIDIA_SHADOW_REPLACE=od LARP_RESOLUTION=1920x1080");
            // The names of Upscaler quality: the render sizes larp makes (dlss.rs render_size), also of a wide size.
            Same("quality names, 1440p", string.Join("|", Settings.QualityNames("2560x1440")), "Native 100% \u00B7 2560x1440|Ultra quality 77% \u00B7 1968x1104|Quality 67% \u00B7 1712x960|Balanced 58% \u00B7 1488x832|Performance 50% \u00B7 1280x720|Ultra performance 33% \u00B7 848x480");
            {
                var work = new System.Drawing.Rectangle(-1280, 0, 1280, 720);
                var gone = new System.Drawing.Rectangle(5000, 700, 2300, 1500);
                Same("restore on available display", WindowPlacement.Clamp(gone, work, System.Drawing.Size.Empty).ToString(), work.ToString());
            }
            Same("quality names, 1080p", string.Join("|", Settings.QualityNames("1920x1080")), "Native 100% \u00B7 1920x1072|Ultra quality 77% \u00B7 1472x832|Quality 67% \u00B7 1280x720|Balanced 58% \u00B7 1120x624|Performance 50% \u00B7 960x544|Ultra performance 33% \u00B7 640x368");
            Same("shapes", Settings.Shape("2560x1440") + "," + Settings.Shape("3440x1440") + "," + Settings.Shape("2560x1080") + "," + Settings.Shape("5120x1440"), ",21:9,21:9,32:9");
            Same("search by symptom", SettingsSearch.Match(opts.First(o => o.Key == "fps"), "TIRONES").ToString(), "True");
            Same("accent-independent search", SettingsSearch.Match(opts.First(o => o.Key == "resolution"), "resolucion").ToString(), "True");
            Same("controller alias", SettingsSearch.Match(opts.First(o => o.Key == "prompts"), "mando").ToString(), "True");
            // The rows the F10 menu has are never given as variables (a variable fixes them there).
            Same("env, F10's rows", Env(Stored("upscaler", "fsr", "upscaler_mode", "native", "framegen", "4x", "fps", "30", "textures", "2 levels down", "sharpening", "0.5", "framegen_by", "fsr", "exposure", "+1.0", "first_person", "on", "hud_scale", "150%", "hud_placement", "screen edges"), opts),
                defaults);
            Same("arguments: the intro played at each start", Settings.Arguments(Stored("game_exe", @"game folder\game.exe", "console", "series-s"), opts), "run \"game folder\\game.exe\" --console series-s --execute");
            Same("arguments, straight to the menu", Settings.Arguments(Stored("game_exe", "g.exe", "intro", "skip"), opts), "run \"g.exe\" --console series-s --execute -- -skipToIIS");
            {
                bool stopped = false;
                try { Updater.Latest("0", new System.Threading.CancellationToken(true)); }
                catch (OperationCanceledException) { stopped = true; }
                Same("cancelled check exits before any request", stopped.ToString(), "True");
            }
            Same("arguments, the intro played", Settings.Arguments(Stored("game_exe", "g.exe", "intro", "play"), opts), "run \"g.exe\" --console series-s --execute");
            // The intro on auto (only the first start): played on a first run, until larp marks the pipelines made.
            string cache = Path.Combine(Path.GetTempPath(), "vespera-first-run-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(Path.Combine(cache, "pipelines"));
            try
            {
                Same("intro default", Settings.Value(Stored(), opts, "intro"), "play");
                Same("first run: the intro played", Settings.Arguments(Stored("game_exe", "g.exe", "intro", "auto"), opts, cache), "run \"g.exe\" --console series-s --execute");
                Same("first run, skip asked", Settings.Arguments(Stored("game_exe", "g.exe", "intro", "skip"), opts, cache), "run \"g.exe\" --console series-s --execute -- -skipToIIS");
                File.WriteAllText(Path.Combine(Path.Combine(cache, "pipelines"), Settings.PipelinesReady), "made");
                Same("after the first run: straight to the menu", Settings.Arguments(Stored("game_exe", "g.exe", "intro", "auto"), opts, cache), "run \"g.exe\" --console series-s --execute -- -skipToIIS");
                Same("after the first run, the default plays it again", Settings.Arguments(Stored("game_exe", "g.exe"), opts, cache), "run \"g.exe\" --console series-s --execute");
                Same("after the first run, play asked", Settings.Arguments(Stored("game_exe", "g.exe", "intro", "play"), opts, cache), "run \"g.exe\" --console series-s --execute");
                Same("no cache folder known: not a first run", Settings.FirstRun(null).ToString(), "False");
            }
            finally { Directory.Delete(cache, true); }
            Same("arguments, console not in the list", Settings.Arguments(Stored("game_exe", "g.exe", "console", "xbox"), opts), "run \"g.exe\" --console series-s --execute");

            // settings.ini: the file's other lines stay; F10's change comes in; the rows go out.
            string dir = Path.Combine(Path.GetTempPath(), "larp-launcher-test-" + Guid.NewGuid().ToString("N"));
            string ini = Path.Combine(dir, @"7952987A\settings.ini");
            try
            {
                VesperaPackage(opts, dir);
                Updates(dir);
                MaintenanceTests.Check(dir,Same);
                {
                    Store original = Stored("audio_lock", "off", "keyboard_driving", "off", "prompts", "pad", "fps", "40");
                    string file = Path.Combine(Store.Dir, "launcher.ini");
                    string before = File.Exists(file) ? File.ReadAllText(file) : null;
                    var diff = ProfileDialog.Plan(original, opts, true);
                    Same("6 GB includes audio and controls", (diff.ContainsKey("audio_lock") && diff.ContainsKey("keyboard_driving") && diff.ContainsKey("prompts")).ToString(), "True");
                    Same("preview leaves store alone", original.Get("fps", ""), "40");
                    Same("preview leaves launcher.ini alone", File.Exists(file) ? File.ReadAllText(file) : null, before);
                    Same("preview creates no game settings", File.Exists(ini).ToString(), "False");
                    original.ApplyChoices(diff, opts);
                    Same("undo profile once", (original.UndoChoice() && !original.UndoChoice()).ToString(), "True");
                    Same("restored FPS", original.Get("fps", ""), "40");
                }
                SaveFailures(opts, dir);
                // No file yet: one is made with the rows.
                Settings.Push(Stored("synced", "1", "upscaler", "fsr"), opts, ini);
                Same("a new settings.ini", File.ReadAllText(ini).Replace("\r\n", "|"),
                    "[picture]|frame_generator = default|hud_scale = 100%|hud_placement = centered|texture_detail = full|exposure = 0.0|upscaler_sharpening = off|first_person = off|frame_rate = 60|frame_generation = off|upscaler_mode = performance|upscaler = fsr|");
                File.WriteAllText(ini, "; larp's settings\n[picture]\nupscaler = dlss-rr ; mine\nupscaler_mode = default\nframe_rate = 40\ngamma = 12\ntexture_detail = 0.25\n[untested]\nwater_quality = high\n");
                Store s = Stored("synced", "1", "upscaler_mode", "quality", "fps", "60");
                Settings.Pull(s, opts, ini);
                Same("pulled", s.Get("upscaler", "") + "," + s.Get("upscaler_mode", "") + "," + s.Get("fps", "") + "," + s.Get("textures", "-"), "dlss,quality,40,-");
                s.Set("framegen", "2x");
                Settings.Push(s, opts, ini);
                Same("pushed", File.ReadAllText(ini).Replace("\r\n", "|"),
                    "; larp's settings|[picture]|frame_generator = default|hud_scale = 100%|hud_placement = centered|exposure = 0.0|upscaler_sharpening = off|first_person = off|frame_generation = 2x|upscaler = dlss ; mine|upscaler_mode = quality|frame_rate = 40|gamma = 12|texture_detail = full|[untested]|water_quality = high|");
                DateTime written = File.GetLastWriteTimeUtc(ini);
                Settings.Push(s, opts, ini);
                Same("nothing changed, nothing written", File.GetLastWriteTimeUtc(ini).Ticks.ToString(), written.Ticks.ToString());
                Store old = Stored("synced", "1", "upscaler", "dlss-rr", "fg_backend", "native", "framegen_by", "skodar");
                File.WriteAllText(ini, "[picture]\nupscaler_mode = dlaa\n");
                Settings.Pull(old, opts, ini);
                Same("legacy choices", old.Get("upscaler", "") + "|" + old.Get("upscaler_mode", "") + "|" + old.Get("fg_backend", "")
                    + "|" + Settings.Value(old, opts, "framegen_by"), "dlss|native|ngx|default");
                // An older launcher's store (variables: the file never had its choices): its choices win once.
                File.WriteAllText(ini, "[picture]\nupscaler = fsr\nupscaler_mode = default\nframe_rate = 40\n");
                s = Stored("upscaler", "dlss", "upscaler_mode", "0.5", "textures", "1", "framegen", "dlss-3x", "sharpening", "menu");
                Settings.Pull(s, opts, ini);
                Settings.Push(s, opts, ini);
                Same("an older launcher's choices", File.ReadAllText(ini).Replace("\r\n", "|"),
                    "[picture]|frame_generator = dlss|hud_scale = 100%|hud_placement = centered|texture_detail = 1 level down|exposure = 0.0|upscaler_sharpening = off|first_person = off|frame_generation = 3x|upscaler = dlss|upscaler_mode = performance|frame_rate = 40|");
                // From then on the file's (F10's) value comes in.
                File.WriteAllText(ini, File.ReadAllText(ini).Replace("upscaler = dlss", "upscaler = off"));
                Settings.Pull(s, opts, ini);
                Same("F10's change after that", s.Get("upscaler", ""), "off");
                // Ray tracing: each choice's keys; Auto writes nothing; the file's keys name the choice again.
                string rt = Path.Combine(dir, @"rt\settings.ini");
                Opt[] rays = Array.FindAll(opts, o => o.Key == "raytracing");
                Func<string, string> chosen = delegate(string choice)
                {
                    Settings.Push(Stored("raytracing", choice), rays, rt);
                    Store back = Stored("synced", "1");
                    Settings.Pull(back, rays, rt);
                    return (File.Exists(rt) ? File.ReadAllText(rt).Replace("\r\n", "|") : "(no file)") + " -> " + back.Get("raytracing", "");
                };
                Same("ray tracing auto, no file", chosen("auto"), "(no file) -> auto");
                Same("ray tracing ultra", chosen("ultra"), "[picture]|rt_lod_light_shadows = on|rt_dynamic_shadows = on|bvh_quality = ultra|rt_local_shadows = ultra|rt_directional_shadows = ultra| -> ultra");
                Same("ray tracing high", chosen("high"), "[picture]|rt_lod_light_shadows = on|rt_dynamic_shadows = on|bvh_quality = high|rt_local_shadows = high|rt_directional_shadows = high| -> high");
                Same("ray tracing medium", chosen("medium"), "[picture]|rt_lod_light_shadows = default|rt_dynamic_shadows = default|bvh_quality = medium|rt_local_shadows = medium|rt_directional_shadows = medium| -> medium");
                Same("ray tracing low", chosen("low"), "[picture]|rt_lod_light_shadows = off|rt_dynamic_shadows = default|bvh_quality = low|rt_local_shadows = low|rt_directional_shadows = medium| -> low");
                Same("ray tracing auto, over low", chosen("auto"), "[picture]|rt_lod_light_shadows = default|rt_dynamic_shadows = default|bvh_quality = default|rt_local_shadows = default|rt_directional_shadows = default| -> auto");
                // A mix from the F10 menu is Custom, and Play leaves it alone.
                File.WriteAllText(rt, "[untested]\r\nrt_local_shadows = high\r\nbvh_quality = low\r\n");
                Store mix = Stored("synced", "1", "raytracing", "ultra");
                Settings.Pull(mix, rays, rt);
                Settings.Push(mix, rays, rt);
                Same("ray tracing custom", mix.Get("raytracing", "") + " " + File.ReadAllText(rt).Replace("\r\n", "|"), "custom [untested]|rt_local_shadows = high|bvh_quality = low|");
                // No preset lets the sun's shadows below Medium (their Low gives blocky tiles).
                foreach (string other in new string[] { "auto", "ultra", "high", "medium", "low", "custom" })
                    Same("env, ray tracing " + other, Env(Stored("raytracing", other), opts).Contains("SUN_FLOOR").ToString(), "False");

                // A pick in any window stays: after the window closes (the main window reads settings.ini again),
                // in a window opened again, and in a launcher started again. (1.2.x: MVFG picked in Advanced was
                // AMD FSR again after Close, the file's old value: Advanced did not write the file.)
                string shared = Path.Combine(dir, @"shared\settings.ini");
                Directory.CreateDirectory(Path.GetDirectoryName(shared));
                File.WriteAllText(shared, "[picture]\r\nframe_generator = fsr\r\nhud_scale = 75%\r\nupscaler = fsr\r\n");
                Store live = Store.Load();
                live.Set("synced", "1");
                Settings.Pull(live, opts, shared);
                foreach (Group g in new Group[] { Group.Advanced, Group.Main, Group.Picture })
                {
                    Opt[] rows = Settings.In(opts, g);
                    OptionsPanel window = new OptionsPanel(live, new HelpPane(), 500, rows, delegate { Settings.Push(live, opts, shared); });
                    foreach (Opt o in rows)
                    {
                        if (o.Ini == null && o.Inis == null) continue;
                        // MVFG for the generator; else a value that is not the one shown (not Custom).
                        int at = o.Key == "framegen_by" ? Array.IndexOf(o.Values, "mvfg") : window.Picked(o.Key) == 0 ? 1 : 0;
                        window.Pick(o.Key, at);
                        Settings.Pull(live, opts, shared);
                        OptionsPanel again = new OptionsPanel(live, new HelpPane(), 500, rows, delegate { });
                        Store restarted = Store.Load();
                        Settings.Pull(restarted, opts, shared);
                        Same(o.Key + " picked, window closed and opened / launcher restarted", o.Values[again.Picked(o.Key)] + " / " + o.Of(restarted), o.Values[at] + " / " + o.Values[at]);
                    }
                }
                ReleaseArt(args.Length > 0 ? args[0] : ".");
                File.Delete(Path.Combine(testStore, "launcher.ini"));
                Directory.Delete(testStore);

                string tailFile = Path.Combine(dir, "session-tail.txt");
                File.WriteAllText(tailFile, "Error: stale\n" + new string('x', 70000));
                Same("tail is bounded", SessionResult.LastError(tailFile), "");
                File.AppendAllText(tailFile, "\nError: earlier\nError: final\n");
                Same("last complete error", SessionResult.LastError(tailFile), "final");
                // The logs button's folder: made if missing; a log file's own folder.
                string logs = Path.Combine(dir, "logs");
                string dropped = Path.Combine(logs, "controls.ini");
                File.WriteAllText(dropped, "");
                Same("accept controls", PathActions.Valid(new[] { dropped }, true).ToString(), "True");
                Same("reject multiple", PathActions.Valid(new[] { dropped, dropped }, true).ToString(), "False");
                Same("reject ini as executable", PathActions.Valid(new[] { dropped }, false).ToString(), "False");
                Same("logs folder, missing", Settings.LogFolder(logs) + "," + Directory.Exists(logs), logs + ",True");
                File.WriteAllText(Path.Combine(logs, "larp-1.log"), "");
                Same("logs folder, of a file", Settings.LogFolder(Path.Combine(logs, "larp-1.log")), logs);
            }
            finally { try { Directory.Delete(dir, true); } catch (IOException) { } }

            Console.WriteLine(fails == 0 ? "launcher tests: all pass" : "launcher tests: " + fails + " failed");
            return fails == 0 ? 0 : 1;
        }
    }
}
