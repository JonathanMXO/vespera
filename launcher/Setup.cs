// SPDX-License-Identifier: GPL-3.0-or-later
// The first start, before the main window: the language (English unless Spanish is picked), the game's
// executable and the essentials for this PC, set from what it has: upscaling (DLSS on an RTX, FSR on the
// others), frame generation where the card has it (DLSS on an RTX 40 or 50, FSR on the others), the FPS limit,
// the icons of the game's prompts and update checks; with what the PC has, and whether its memory (RAM plus
// page file) and its free space are enough. Shown once (launcher.ini's setup_done); every choice stays a row of
// the main or the Advanced window.
using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Windows.Forms;

namespace Larp
{
    static class Setup
    {
        public static bool Needed(Store s) { return s.Get("setup_done", "") != "1"; }

        // Frame generation on where the card has it, unless the player already chose (a setting from before:
        // kept). Returns the generator ("dlss", "fsr", null: none) and the most frames it makes of one.
        public static string FrameGeneration(Store s, out int most)
        {
            double vram;
            string card = Machine.Card(out vram);
            string by = Machine.FrameGeneration(card, vram, s.Get("mfg_unlocker", "off") == "on", out most);
            if (by != null && !s.Has("framegen_set_up") && (!s.Has("framegen") || s.Get("framegen", "") == "off")) s.Set("framegen", "2x");
            s.Set("framegen_set_up", "1");
            return by;
        }

        // The FPS limit at the first start: 30 or 60, whichever this PC holds steadily (Recommended.Fps), never
        // 40 or a ceiling it cannot reach; DLSS and frame generation then show more from it. Set once: what the
        // player picks in the window afterwards stays, also when it is shown again in another language.
        public static string Fps(Store s)
        {
            if (!s.Has("fps_set_up"))
            {
                s.Set("fps", Recommended.Fps(Machine.RamGB(), Environment.ProcessorCount));
                s.Set("fps_set_up", "1");
            }
            if (s.Get("fps", "") != "30" && s.Get("fps", "") != "60") s.Set("fps", Recommended.Fps(Machine.RamGB(), Environment.ProcessorCount));
            return s.Get("fps", "");
        }

        // Shown again in the new language when the player changes it.
        public static void Run()
        {
            while (true)
            {
                Store store = Store.Load();
                if (!store.Has("language")) store.Set("language", "en");
                L.Code = L.For(store.Get("language", ""));
                using (SetupForm f = new SetupForm(store))
                {
                    f.ShowDialog();
                    if (!f.Again) return;
                }
            }
        }
    }

    class SetupForm : ScaledForm
    {
        readonly Store store;
        readonly Opt[] opts = Settings.Options();
        readonly TextBox gameBox;
        readonly Label fgNote;
        readonly Notice status;
        string generator;   // again when MFG Unlocker is turned on
        int most;
        public bool Again;   // the language changed: the window is shown again in it

        public SetupForm(Store store)
        {
            this.store = store;
            Text = L.T("Vespera · Primer inicio");
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false; MinimizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = Theme.Back;
            AutoScaleMode = AutoScaleMode.None;
            Recommended.ApplyIfNew(store);
            generator = Setup.FrameGeneration(store, out most);
            Setup.Fps(store);
            store.Save();

            const int m = 24, pad = 18, leftW = 536, gap = 12, helpW = 300, w = leftW - 2 * pad, full = leftW + gap + helpW, top = 88;
            Theme.Header(this, m, 24, L.T("PRIMER INICIO"), L.T("Elige lo esencial. Todo se puede cambiar después en el launcher."), MainForm.Author, full - 50);
            HelpPane help = new HelpPane();

            // Language and game: the language row is the Advanced window's (larp's F9 and F10 too), with the two
            // languages the launcher has, each named in itself.
            Section basics = new Section(L.T("Idioma y juego"), Theme.GamepadMark);
            Opt language = new Opt(Group.Advanced, "language", L.T("Idioma"), "en", new string[] { "en", "es" }, new string[] { "English", "Español" },
                L.T("Elige el idioma del launcher y de los menús F9 y F10 de Vespera. El idioma del propio juego se elige dentro del juego."));
            OptionsPanel languageRow = new OptionsPanel(store, help, w, new Opt[] { language }, delegate
            {
                if (L.For(store.Get("language", "")) == L.Code) return;
                Again = true;
                Close();
            });
            languageRow.Location = new Point(pad, 38);
            basics.Controls.Add(languageRow);
            gameBox = MainForm.PathRow(basics, L.T("Ejecutable"), pad, 38 + 34, w, PickGame);
            Label expected = Theme.Label(GameExe.Hint(), Theme.Small, Theme.Dim);
            expected.AutoSize = false;
            expected.SetBounds(pad + OptionsPanel.LabelWidth, 38 + 34 + 31, w - OptionsPanel.LabelWidth, 34);
            basics.Controls.Add(expected);
            OptionsPanel updates = new OptionsPanel(store, help, w, Pick("auto_update"), delegate { });
            updates.Location = new Point(pad, expected.Bottom + 4);
            basics.Controls.Add(updates);
            basics.SetBounds(m, top, leftW, updates.Bottom + 18);

            // Graphics for this PC: the main window's rows, set for it above.
            Section graphics = new Section(L.T("Gráficos para tu equipo"), Theme.PictureMark);
            OptionsPanel rows = null;
            List<Opt> graphicRows = new List<Opt>(Pick("upscaler", "upscaler_mode", "framegen"));
            graphicRows.Add(SteadyFps());
            rows = new OptionsPanel(store, help, w, graphicRows.ToArray(), delegate { rows.Fill(); SayFrameGeneration(); });
            rows.Location = new Point(pad, 38);
            graphics.Controls.Add(rows);
            fgNote = Theme.Label("", Theme.Small, Theme.AccentSoft);
            fgNote.AutoSize = false;
            fgNote.SetBounds(pad, rows.Bottom + 6, w, 48);
            graphics.Controls.Add(fgNote);
            graphics.SetBounds(m, basics.Bottom + gap, leftW, fgNote.Bottom + 12);

            Section controls = new Section(L.T("Controles"), Theme.GamepadMark);
            OptionsPanel prompts = new OptionsPanel(store, help, w, Pick("prompts"), delegate { });
            prompts.Location = new Point(pad, 38);
            controls.Controls.Add(prompts);
            Label promptsNote = Theme.Label(L.T("Qué iconos muestran las indicaciones del juego. Automático usa las teclas y cambia a los botones del mando cuando lo usas."), Theme.Small, Theme.Text);
            promptsNote.AutoSize = false;
            promptsNote.SetBounds(pad, prompts.Bottom + 6, w, 34);
            controls.Controls.Add(promptsNote);
            controls.SetBounds(m, graphics.Bottom + gap, leftW, promptsNote.Bottom + 12);

            // The PC: what it has, and its memory and space against what a run needs.
            // Then, where they apply: a card without the ray tracing the runtime needs, and NVIDIA's shader heap
            // (checked in the background), with its button while it is below what a run asks for.
            Section pc = new Section(L.T("Tu equipo"), Theme.ChipMark);
            int pw = helpW - 2 * pad;
            double vram;
            string card = Machine.Card(out vram);
            Label facts = Note(pc, Facts(), Theme.Text, pad, 38, pw);
            int below = facts.Bottom + 10;
            if (!Machine.RayTracing(card)) below = Note(pc, Machine.NoRayTracing, Theme.Accent, pad, below, pw).Bottom + 10;
            if (Machine.Nvidia(card) && Settings.LarpExe() != null)
            {
                heapNote = Note(pc, HeapText(0), Theme.Dim, pad, below, pw);   // as tall as its longest text
                heapNote.Text = L.T("Memoria de shaders NVIDIA: comprobando…");
                heapButton = Theme.Button(L.T("Reservar memoria NVIDIA"), false);
                heapButton.SetBounds(pad, heapNote.Bottom + 4, pw, 32);
                heapButton.Visible = false;
                heapButton.Click += delegate { ReserveHeap(); };
                pc.Controls.Add(heapButton);
                below = heapButton.Bottom + 10;
                Shown += delegate { CheckHeap(); };   // with the window's handle, which the answer is sent to
            }
            // An RTX 20 or 30: DLSS frame generation through MFG Unlocker, which the package carries.
            if (Machine.MfgHelps(card) && Machine.MfgDll(Settings.LarpExe()) != null)
            {
                string offer = L.T("Tu tarjeta puede usar la generación de fotogramas DLSS con MFG Unlocker, incluido con Vespera (experimental).");
                string on = L.T("MFG Unlocker activado: la generación de fotogramas DLSS se usará al jugar. Si algo falla, desactívalo en Avanzado.");
                Label mfgNote = Note(pc, offer.Length > on.Length ? offer : on, Theme.Dim, pad, below, pw);   // as tall as the longer
                mfgNote.Text = store.Get("mfg_unlocker", "off") == "on" ? on : offer;
                Button mfgButton = Theme.Button(L.T("Activar generación DLSS"), false);
                mfgButton.SetBounds(pad, mfgNote.Bottom + 4, pw, 32);
                mfgButton.Enabled = store.Get("mfg_unlocker", "off") != "on";
                mfgButton.Click += delegate
                {
                    Settings.EnableMfg(store);
                    generator = Setup.FrameGeneration(store, out most);
                    mfgNote.Text = on;
                    mfgButton.Enabled = false;
                    rows.Fill();
                    SayFrameGeneration();
                };
                pc.Controls.Add(mfgButton);
                below = mfgButton.Bottom + 10;
            }
            int pcH = Math.Max(below + 4, 300);
            pc.SetBounds(m + leftW + gap, top, helpW, pcH);
            help.Place(m + leftW + gap, top + pcH + gap, helpW, Math.Max(controls.Bottom - top - pcH - gap, 160));

            int foot = Math.Max(controls.Bottom, top + pcH + gap + Math.Max(controls.Bottom - top - pcH - gap, 160)) + 10;
            status = new Notice();
            status.SetBounds(m, foot, full - 260, 46);
            foot += 6;
            Button skip = Theme.Button(L.T("Omitir"), false);
            skip.SetBounds(m + full - 250, foot, 110, 34);
            skip.Click += delegate { Done(); };
            Button go = Theme.Button(L.T("Continuar"), true);
            go.SetBounds(m + full - 130, foot, 130, 34);
            go.Click += delegate
            {
                if (!File.Exists(Settings.SelectedPath(store, "game_exe"))) { status.Say(L.T("Selecciona el ejecutable del juego para continuar, u Omitir para hacerlo después."), Tone.Warn); return; }
                Done();
            };
            Controls.AddRange(new Control[] { basics, graphics, controls, pc, help, status, skip, go });
            ClientSize = new Size(full + 2 * m, status.Bottom + 14);
            AcceptButton = go;
            ActiveControl = go;
            ShowGame();
            Shown += delegate { ShowGame(); };   // at its scaled size, which the path is shortened to
            SayFrameGeneration();
        }

        // The main window's rows of these keys, as they are there.
        Opt[] Pick(params string[] keys)
        {
            List<Opt> found = new List<Opt>();
            foreach (string k in keys) { Opt o = Array.Find(opts, x => x.Key == k); if (o != null) found.Add(o); }
            return found.ToArray();
        }

        // The main window's FPS row with its two steady limits only (40 stays a choice of the main window).
        Opt SteadyFps()
        {
            Opt all = Pick("fps")[0];
            Opt o = new Opt(all.Group, all.Key, all.Label, Recommended.Fps(Machine.RamGB(), Environment.ProcessorCount),
                new string[] { "30", "60" }, new string[] { "30 fps", "60 fps" },
                L.T("Límite que tu equipo puede sostener: 60 con 30 GB de RAM o más y 12 hilos, 30 en los demás. DLSS y la generación de fotogramas muestran más a partir de él."));
            o.Ini = all.Ini;
            return o;
        }

        void Done()
        {
            store.Set("setup_done", "1");
            store.Save();
            string larp = Settings.LarpExe();
            if (larp != null) Settings.Push(store, opts, Settings.IniFile(store, larp));   // a settings.ini from before takes these
            Close();
        }

        void ShowGame()
        {
            GameExe.Show(gameBox, Settings.SelectedPath(store, "game_exe"));
        }

        void PickGame()
        {
            string warning = "";
            string picked = GameExe.Pick(this, Settings.SelectedPath(store, "game_exe"), delegate(string w) { warning = w; });
            if (picked == null) return;
            Settings.SelectPath(store, "game_exe", picked);
            store.Save();
            ShowGame();
            status.Say(warning, Tone.Warn);
        }

        // What frame generation does here, with the FPS limit picked.
        void SayFrameGeneration()
        {
            int fps;
            int.TryParse(Settings.Value(store, opts, "fps"), out fps);
            string fg = Settings.Value(store, opts, "framegen");
            int times = fg == "off" ? 1 : Math.Min(fg[0] - '0', Math.Max(most, 1));
            string text = generator == "dlss" ? L.F("Tu tarjeta admite la generación de fotogramas DLSS (hasta {0}x). Con un límite de {1} fps verás unos {2} fps.", most, fps, fps * times)
                : generator == "fsr" ? L.F("Tu tarjeta usa la generación de fotogramas FSR (2x). Con un límite de {0} fps verás unos {1} fps.", fps, fps * times)
                : L.T("No se encontró una tarjeta con generación de fotogramas.");
            double vram;
            Machine.Card(out vram);
            if (generator != null && vram > 0 && vram < 8) text += L.T(" Usa algo más de memoria de vídeo: si notas tirones, desactívala.");
            string upscaler = Settings.Value(store, opts, "upscaler");
            fgNote.Text = (upscaler == "dlss" && generator == "dlss" ? L.T("DLSS en tu NVIDIA RTX: imagen nítida dibujando menos píxeles.") + " "
                : upscaler == "fsr" ? L.T("FSR en tu tarjeta: imagen nítida dibujando menos píxeles.") + " " : "") + text;
        }

        // A wrapped note of `text` at (x, y), `width` wide and as tall as its lines (the layout's units are 96 DPI's;
        // the font is drawn at Scaling.Dpi), added to `to`.
        static Label Note(Control to, string text, Color color, int x, int y, int width)
        {
            Label l = Theme.Label(text, Theme.Small, color);
            l.AutoSize = false;
            float k = Scaling.Dpi / 96f;
            Size s = TextRenderer.MeasureText(text, Theme.Small, new Size((int)(width * k), int.MaxValue), TextFormatFlags.WordBreak);
            l.SetBounds(x, y, width, (int)Math.Ceiling(s.Height / k) + 6);
            to.Controls.Add(l);
            return l;
        }

        // NVIDIA's shader heap: `mb` as Machine.HeapMB tells it (0: the driver's 512 MiB; -1: not told).
        static string HeapText(int mb)
        {
            if (mb >= Machine.HeapEnough) return L.F("Memoria de shaders NVIDIA: {0} MiB. Lista.", mb);
            if (mb >= 0) return L.F("Memoria de shaders NVIDIA: {0} MiB. Resérvale 2048 MiB para evitar que el juego se cierre con el error 0x887A0005. Se hace una vez y Windows pide permiso de administrador.", mb == 0 ? 512 : mb);
            return L.T("No se pudo comprobar la memoria de shaders NVIDIA. Si el juego se cierra con el error 0x887A0005, resérvale 2048 MiB (Windows pide permiso de administrador).");
        }

        Label heapNote;
        Button heapButton;

        // NVIDIA's shader heap, read in the background (the runtime's report takes a moment), then shown.
        void CheckHeap()
        {
            string runtime = Settings.LarpExe();
            System.Threading.ThreadPool.QueueUserWorkItem(delegate
            {
                int mb = Machine.HeapMB(runtime);
                try
                {
                    BeginInvoke((MethodInvoker)delegate
                    {
                        heapNote.Text = HeapText(mb);
                        heapNote.ForeColor = mb >= Machine.HeapEnough ? Theme.Dim : Theme.Text;
                        heapButton.Visible = mb < Machine.HeapEnough;
                        heapButton.Enabled = true;
                    });
                }
                catch (InvalidOperationException) { }   // the window closed first, or was not shown yet
            });
        }

        void ReserveHeap()
        {
            if (Machine.ReserveHeap(this, delegate(string result) { status.Text = result; CheckHeap(); })) heapButton.Enabled = false;
        }

        // What NVIDIA's shader cache may take on the system drive (measured on the 6 GB card's PC, 2026-12-10).
        const double DriverCacheGB = 25;

        // The PC's card, memory and threads; its RAM plus page file and the free space where a run writes,
        // against what a run needs.
        static string Facts()
        {
            double vram, ram = Machine.RamGB(), commit = Machine.CommitLimitGB();
            string card = Machine.Card(out vram) ?? L.T("GPU sin detectar");
            List<string> lines = new List<string>();
            lines.Add(L.F("Tarjeta: {0} ({1:0} GB) · RAM: {2:0} GB · Hilos: {3}", card, vram, Math.Ceiling(ram), Environment.ProcessorCount));
            if (commit > 0)
                lines.Add(commit + 0.5 < Machine.CommitNeeded
                    ? L.F("RAM más paginación: {0:0} GB. Se necesitan al menos 36 GB: aumenta el archivo de paginación de Windows (en un SSD) a {1:0} GB o más.", commit, Math.Ceiling(Machine.CommitNeeded - ram))
                    : L.F("RAM más paginación: {0:0} GB (se necesitan 36 GB).", commit));
            string system = Path.GetPathRoot(Environment.SystemDirectory);
            double free = Machine.FreeGB(system);
            if (free >= 0)
                lines.Add(free < DriverCacheGB
                    ? L.F("Espacio libre en {0} {1:0} GB. Libera al menos {2:0} GB: la caché de shaders del controlador puede ocupar hasta 25 GB ahí.", system.TrimEnd('\\'), free, Math.Ceiling(DriverCacheGB - free))
                    : L.F("Espacio libre en {0} {1:0} GB. La caché de shaders del controlador puede ocupar hasta 25 GB ahí.", system.TrimEnd('\\'), free));
            string here = Path.GetPathRoot(Path.GetFullPath(Application.ExecutablePath));
            double freeHere = Machine.FreeGB(here);
            if (freeHere >= 0 && !string.Equals(here, system, StringComparison.OrdinalIgnoreCase))
                lines.Add(L.F("Espacio libre en {0} {1:0} GB.", here.TrimEnd('\\'), freeHere));
            return string.Join("\n\n", lines.ToArray());
        }
    }
}
