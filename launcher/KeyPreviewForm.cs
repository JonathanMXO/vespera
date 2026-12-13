// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;

namespace Larp
{
    // What `larp controls-preview` prints (crates\larp-hle\src\modules\gameinput\mouse.rs preview_text): the
    // keys of every stick direction and pad button, read with the game's own parser and evaluator.
    sealed class StickKeys
    {
        internal readonly Dictionary<string, List<int>> Codes = new Dictionary<string, List<int>>();
        internal readonly Dictionary<string, string> Labels = new Dictionary<string, string>();
        internal readonly Dictionary<string, List<string>> Names = new Dictionary<string, List<string>>();
        public string Profile, FileName;
        // Keyboard driving: at the wheel W/S are the pedals and the `car.` keys apply.
        public bool Driving;

        public static StickKeys Read(string output)
        {
            var result = new StickKeys();
            foreach (string raw in output.Split('\n'))
            {
                string line = raw.TrimEnd('\r');
                int eq = line.IndexOf('=');
                if (eq < 0) continue;
                string key = line.Substring(0, eq), value = line.Substring(eq + 1);
                if (key == "sticks-v1") { result.Profile = value; continue; }
                if (result.Profile == null) continue;
                if (key == "file") { result.FileName = value; continue; }
                if (key == "driving") { result.Driving = value == "1"; continue; }
                var codes = new List<int>();
                var labels = new List<string>();
                foreach (string entry in value.Split('|'))
                {
                    int pos = entry.IndexOf(':'), vk;
                    if (pos < 1 || !int.TryParse(entry.Substring(0, pos), out vk) || vk <= 0 || vk > 255) continue;
                    codes.Add(vk);
                    labels.Add(entry.Substring(pos + 1));
                }
                result.Codes[key] = codes;
                result.Names[key] = labels;
                result.Labels[key] = labels.Count == 0 ? "—" : string.Join("/", labels.ToArray());
            }
            foreach (string k in new[] { "up","left","down","right","rs_up","rs_left","rs_down","rs_right","walk","left_drag","right_drag","mouse" })
                if (!result.Codes.ContainsKey(k)) return null;
            return result;
        }

        // A fixed, local exercise, never used as a runtime profile or saved in controls.ini.
        public static StickKeys Practice()
        {
            var demo = new StickKeys { Profile = "practice" };
            string[] directions = { "up","left","down","right","rs_up","rs_left","rs_down","rs_right" };
            const string keys = "WASDIJKL";
            for (int i=0; i<directions.Length; i++)
            {
                demo.Codes[directions[i]] = new List<int> { keys[i] };
                demo.Names[directions[i]] = new List<string> { keys[i].ToString() };
                demo.Labels[directions[i]] = keys[i].ToString();
            }
            demo.Codes["mouse"] = new List<int> { 0x12 };
            return demo;
        }

        // The keys of `sources` (preview names, comma separated), each once, in order.
        public List<int> CodesOf(string sources)
        {
            var all = new List<int>();
            foreach (string s in sources.Split(','))
            {
                List<int> codes;
                if (Codes.TryGetValue(s, out codes)) foreach (int c in codes) if (!all.Contains(c)) all.Add(c);
            }
            return all;
        }

        public List<string> NamesOf(string sources)
        {
            var all = new List<string>();
            foreach (string s in sources.Split(','))
            {
                List<string> names;
                if (Names.TryGetValue(s, out names)) foreach (string n in names) if (!all.Contains(n)) all.Add(n);
            }
            return all;
        }

        // The name of key `vk` as the preview gave it, if it has it.
        public string NameOf(int vk)
        {
            foreach (var pair in Codes)
            {
                int at = pair.Value.IndexOf(vk);
                List<string> names;
                if (at >= 0 && Names.TryGetValue(pair.Key, out names) && at < names.Count) return names[at];
            }
            return null;
        }

        public bool Precision(HashSet<int> held)
        {
            return Codes["mouse"].Exists(c => ControlActions.KeyHeld(c, held)) &&
                !held.Contains(9) && !held.Contains(13);
        }

        public PointF Vector(string prefix, HashSet<int> held)
        {
            Func<string, int> on = k => Codes[prefix + k].Exists(c => ControlActions.KeyHeld(c, held)) ? 1 : 0;
            float x = on("right") - on("left"), y = on("down") - on("up");
            float divisor = Math.Max(1, (float)Math.Sqrt(x*x + y*y)) * (Precision(held) ? 2 : 1);
            return new PointF(x / divisor, y / divisor);
        }
    }

    // Same response as KeySticks in gameinput/mouse.rs. Only the active
    // keyboard practice page advances this preview.
    sealed class StickMotion
    {
        public PointF Left, Right;
        int last;
        bool active;

        public void Reset()
        {
            Left = Right = PointF.Empty;
            active = false;
        }

        static PointF Approach(PointF pos, PointF target, float dt, bool fine)
        {
            float dx = target.X - pos.X, dy = target.Y - pos.Y;
            float d = (float)Math.Sqrt(dx*dx + dy*dy);
            bool reversing = pos.X * target.X + pos.Y * target.Y < 0;
            float step = target.IsEmpty ? dt * 8 : pos.IsEmpty ? (fine ? 0.16f : 0.22f)
                : dt * (reversing ? 6 : fine ? 1 : 2.6f);
            if (d <= step) return target;
            return new PointF(pos.X + dx * step / d, pos.Y + dy * step / d);
        }

        public bool Update(StickKeys keys, HashSet<int> held, int now)
        {
            bool fine = keys.Precision(held);
            PointF l = keys.Vector("", held), r = keys.Vector("rs_", held);
            float dt = Math.Min(80, Math.Max(0, unchecked(now - last))) / 1000f;
            last = now;
            if (!active && r.IsEmpty && !fine) { Left = l; Right = r; return false; }
            if (!active) Reset();
            Left = Approach(Left, l, dt, fine);
            Right = Approach(Right, r, dt, fine);
            active = !l.IsEmpty || !r.IsEmpty || !Left.IsEmpty || !Right.IsEmpty;
            return Left != l || Right != r;
        }
    }

    // One action of the game: its name, the preview's names of its keys ("@mouse": the mouse moves it)
    // and its pad control.
    sealed class GameAction
    {
        public readonly string Name, Keys, Pad;
        public GameAction(string name, string keys, string pad) { Name = name; Keys = keys; Pad = pad; }
    }

    // The game's actions by place, on the default pad layout (docs\vespera\controls.ini names each one;
    // mouse.rs vespera_controls_match_the_default_pad_layout checks its keys). The pad control is the game's
    // whatever the keys; the keys come from the player's controls.ini through larp.
    static class ControlActions
    {
        public static readonly string[] Places = { "A pie", "Vehículo", "Vuelo", "Menús y mapa", "Sticks" };

        public static List<GameAction> Of(int place, bool driving)
        {
            var list = new List<GameAction>();
            Action<string, string, string> add = (name, keys, pad) => list.Add(new GameAction(name, keys, pad));
            switch (place)
            {
                case 0:
                    add("Moverse", "up,left,down,right", "lstick");
                    add("Cámara", "@mouse", "rstick");
                    add("Caminar (mantener)", "walk", "lstick");
                    add("Correr", "foot.ls", "ls");
                    add("Saltar · Confirmar", "foot.a", "a");
                    add("Agacharse · Recargar · Volver", "foot.b", "b");
                    add("Cuerpo a cuerpo", "foot.x", "x");
                    add("Entrar en un vehículo", "foot.y", "y");
                    add("Cubrirse", "foot.rb", "rb");
                    add("Rueda de armas", "foot.lb", "lb");
                    add("Apuntar", "lt", "lt");
                    add("Disparar", "rt", "rt");
                    add("Mirar atrás", "foot.rs", "rs");
                    add("Enfoque", "focus", "focus");
                    add("Cambiar vista", "foot.view", "view");
                    add("Pausa · Mapa", "foot.menu", "menu");
                    add("Teléfono", "foot.up", "up");
                    add("Cambiar de personaje", "foot.down", "down");
                    add("Radio · Acción", "foot.left", "left");
                    add("Interactuar", "foot.right", "right");
                    break;
                case 1:
                    // With keyboard driving W/S are the pedals and the wheel's own keys apply; without it the
                    // mouse buttons are, as a pad's triggers.
                    string at = driving ? "car." : "foot.";
                    add("Acelerar", driving ? "up" : "rt", "rt");
                    add("Frenar · Marcha atrás", driving ? "down" : "lt", "lt");
                    add("Girar", "left,right", "lstick");
                    add("Cámara", "@mouse", "rstick");
                    add("Freno de mano", at + "a", "a");
                    add(driving ? "Luces · Volver" : "Luces", at + "b", "b");
                    add("Bocina", at + "ls", "ls");
                    add("Radio · Menú del vehículo", at + "left", "left");
                    add("Salir del vehículo", at + "y", "y");
                    add("Mirar atrás", at + "rs", "rs");
                    if (driving) add("Crucero (con Acelerar)", "cruise", "none");
                    add("Cambiar vista", at + "view", "view");
                    add("Teléfono", at + "up", "up");
                    break;
                case 2:
                    add("Potencia · Subir", "fly.throttle_up", "rt");
                    add("Reducir · Bajar", "fly.throttle_down", "lt");
                    add("Morro abajo", "fly.pitch_down", "lup");
                    add("Morro arriba", "fly.pitch_up", "ldown");
                    add("Alabeo a la izquierda", "fly.roll_left", "lleft");
                    add("Alabeo a la derecha", "fly.roll_right", "lright");
                    add("Timón a la izquierda", "fly.yaw_left", "x");
                    add("Timón a la derecha", "fly.yaw_right", "b");
                    add("Disparar", "fly.fire", "rb");
                    add("Tren de aterrizaje", "fly.gear", "ls");
                    break;
                case 3:
                    add("Confirmar", "foot.a", "a");
                    add("Volver", "foot.b", "b");
                    add("Pausa", "foot.menu", "menu");
                    add("Mapa", "map", "menu");
                    add("Pestaña anterior", "foot.lb", "lb");
                    add("Pestaña siguiente", "foot.rb", "rb");
                    add("Moverse por el menú", "foot.up,foot.down,foot.left,foot.right", "dpad");
                    add("Cambiar vista", "foot.view", "view");
                    break;
            }
            return list;
        }

        // What a place says under its list (Spanish, through L.T).
        public static string Note(int place, bool driving)
        {
            switch (place)
            {
                case 1: return driving ? "Conducción con teclado: W y S son los pedales. Mantén la tecla de crucero con Acelerar para ir suave."
                    : "Conducción con teclado desactivada: aceleras con clic izquierdo y frenas con clic derecho. Actívala en Avanzado.";
                case 2: return "Solo en el asiento del piloto. Activa Bloq Num para usar el teclado numérico.";
                case 3: return "En el mapa: clic izquierdo marca, arrastrar desplaza y la rueda acerca o aleja.";
                default: return null;
            }
        }

        // Whether key `vk` of a binding is held: Windows Forms reports Shift, Ctrl and Alt without their side.
        public static bool KeyHeld(int vk, HashSet<int> held)
        {
            if (held.Contains(vk)) return true;
            if (vk == 0xA0 || vk == 0xA1) return held.Contains(0x10);
            if (vk == 0xA2 || vk == 0xA3) return held.Contains(0x11);
            if (vk == 0xA4 || vk == 0xA5) return held.Contains(0x12);
            return false;
        }

        // A key's name for the player, from the preview's (English, as controls.ini writes them).
        public static string KeyName(string name)
        {
            switch (name)
            {
                case "Space": return L.T("Espacio");
                case "Enter": return L.T("Intro");
                case "Backspace": return L.T("Retroceso");
                case "Shift": return L.T("Mayús");
                case "LShift": return L.T("Mayús izq.");
                case "RShift": return L.T("Mayús der.");
                case "LCtrl": case "RCtrl": return "Ctrl";
                case "LAlt": return "Alt";
                case "RAlt": return "AltGr";
                case "CapsLock": return L.T("Bloq Mayús");
                case "Up": return "↑";
                case "Down": return "↓";
                case "Left": return "←";
                case "Right": return "→";
                case "Mouse1": return L.T("Clic izq.");
                case "Mouse2": return L.T("Clic der.");
                case "Mouse3": return L.T("Clic rueda");
                case "Mouse4": return L.T("Ratón 4");
                case "Mouse5": return L.T("Ratón 5");
                case "NumAdd": return "Num +";
                case "NumSubtract": return "Num −";
                case "NumMultiply": return "Num *";
                case "NumDivide": return "Num /";
                default: return name;
            }
        }

        // The keys of an action as chips: four letters (WASD) as one.
        public static List<string> Chips(List<string> names)
        {
            var chips = new List<string>();
            if (names.Count == 4 && names.TrueForAll(n => n.Length == 1)) { chips.Add(string.Join("", names.ToArray())); return chips; }
            foreach (string n in names) chips.Add(n == "@mouse" ? L.T("Ratón") : KeyName(n));
            return chips;
        }

        // A pad control's text on an Xbox (`playstation` false) or a PlayStation pad; "" for one drawn as a shape.
        public static string PadText(string pad, bool playstation)
        {
            switch (pad)
            {
                case "lb": return playstation ? "L1" : "LB";
                case "rb": return playstation ? "R1" : "RB";
                case "lt": return playstation ? "L2" : "LT";
                case "rt": return playstation ? "R2" : "RT";
                case "ls": return playstation ? "L3" : "LS";
                case "rs": return playstation ? "R3" : "RS";
                case "focus": return playstation ? "L3 + R3" : "LS + RS";
                case "menu": return playstation ? "OPTIONS" : L.T("MENÚ");
                case "view": return playstation ? "CREATE" : L.T("VISTA");
                case "a": return playstation ? "" : "A";
                case "b": return playstation ? "" : "B";
                case "x": return playstation ? "" : "X";
                case "y": return playstation ? "" : "Y";
                default: return "";
            }
        }

        // Whether the pad as read lights control `pad`.
        public static bool PadLit(string pad, Gamepad.State s)
        {
            if (s == null) return false;
            const int far = 9000;
            switch (pad)
            {
                case "a": return s.Has(0x1000);
                case "b": return s.Has(0x2000);
                case "x": return s.Has(0x4000);
                case "y": return s.Has(0x8000);
                case "lb": return s.Has(0x0100);
                case "rb": return s.Has(0x0200);
                case "ls": return s.Has(0x0040);
                case "rs": return s.Has(0x0080);
                case "focus": return s.Has(0x0040) && s.Has(0x0080);
                case "up": return s.Has(0x0001);
                case "down": return s.Has(0x0002);
                case "left": return s.Has(0x0004);
                case "right": return s.Has(0x0008);
                case "dpad": return s.Has(0x000F);
                case "menu": return s.Has(0x0010);
                case "view": return s.Has(0x0020);
                case "lt": return s.LeftTrigger > 40;
                case "rt": return s.RightTrigger > 40;
                case "lstick": return Math.Abs((int)s.LX) > far || Math.Abs((int)s.LY) > far;
                case "rstick": return Math.Abs((int)s.RX) > far || Math.Abs((int)s.RY) > far;
                case "lup": return s.LY > far;
                case "ldown": return s.LY < -far;
                case "lleft": return s.LX < -far;
                case "lright": return s.LX > far;
                default: return false;
            }
        }
    }

    // An Xbox-type pad through XInput (a PlayStation pad shows as one through Steam Input or DS4Windows). Read
    // only while the controls window is open, active and showing a pad.
    static class Gamepad
    {
        [StructLayout(LayoutKind.Sequential)]
        struct XState { public uint Packet; public ushort Buttons; public byte LeftTrigger, RightTrigger; public short LX, LY, RX, RY; }
        [DllImport("xinput1_4.dll", EntryPoint = "XInputGetState")]
        static extern int Get14(int user, out XState state);
        [DllImport("xinput9_1_0.dll", EntryPoint = "XInputGetState")]
        static extern int Get910(int user, out XState state);
        static int api = 1;   // 1: XInput 1.4, 2: XInput 9.1.0, 0: none

        public sealed class State
        {
            public int Buttons, LeftTrigger, RightTrigger;
            public short LX, LY, RX, RY;
            public bool Has(int bits) { return (Buttons & bits) != 0; }
            // Alike for what the window shows: the same buttons, triggers and sticks within a step.
            public bool Same(State o)
            {
                return o != null && o.Buttons == Buttons && (o.LeftTrigger > 40) == (LeftTrigger > 40) && (o.RightTrigger > 40) == (RightTrigger > 40)
                    && o.LX / 2048 == LX / 2048 && o.LY / 2048 == LY / 2048 && o.RX / 2048 == RX / 2048 && o.RY / 2048 == RY / 2048;
            }
        }

        // The pad of `slot` (0..3), or null when none is there.
        public static State Read(int slot)
        {
            XState x;
            try
            {
                int result;
                if (api == 1) result = Get14(slot, out x);
                else if (api == 2) result = Get910(slot, out x);
                else return null;
                if (result != 0) return null;
            }
            catch (DllNotFoundException) { api = api == 1 ? 2 : 0; return api == 0 ? null : Read(slot); }
            catch (EntryPointNotFoundException) { api = 0; return null; }
            return new State { Buttons = x.Buttons, LeftTrigger = x.LeftTrigger, RightTrigger = x.RightTrigger, LX = x.LX, LY = x.LY, RX = x.RX, RY = x.RY };
        }
    }

    // A place's actions, each lit while one of its keys, mouse buttons or its pad control is held.
    sealed class ActionGrid : Control
    {
        public new StickKeys Layout;
        public List<GameAction> Rows = new List<GameAction>();
        public int Device;   // 0 keyboard and mouse, 1 Xbox, 2 PlayStation
        public bool Sticks;
        public readonly StickMotion Motion = new StickMotion();
        public HashSet<int> Held;
        public Gamepad.State Pad;
        public event EventHandler Changed;
        static int S(int n) { return Theme.S(n); }
        public const int RowH = 34, PerColumn = 10;

        public ActionGrid()
        {
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer | ControlStyles.UserPaint |
                ControlStyles.ResizeRedraw | ControlStyles.Selectable, true);
            TabStop = true;
            AccessibleRole = AccessibleRole.List;
        }

        public static Color DeviceInk(int device)
        {
            if (SystemInformation.HighContrast) return SystemColors.Highlight;
            return device == 1 ? Color.FromArgb(120, 210, 120) : device == 2 ? Color.FromArgb(116, 150, 255) : Theme.Accent;
        }

        public bool Lit(GameAction a)
        {
            if (Layout == null || Held == null) return false;
            if (a.Keys != "@mouse")
                foreach (int vk in Layout.CodesOf(a.Keys)) if (ControlActions.KeyHeld(vk, Held)) return true;
            return ControlActions.PadLit(a.Pad, Pad);
        }

        protected override void OnMouseDown(MouseEventArgs e)
        {
            Focus();
            int vk = e.Button == MouseButtons.Left ? 1 : e.Button == MouseButtons.Right ? 2 : e.Button == MouseButtons.Middle ? 4 :
                e.Button == MouseButtons.XButton1 ? 5 : e.Button == MouseButtons.XButton2 ? 6 : 0;
            if (vk > 0 && Held != null && Held.Add(vk)) { Invalidate(); Raise(); }
            base.OnMouseDown(e);
        }

        protected override void OnMouseUp(MouseEventArgs e)
        {
            if (Held != null && Held.RemoveWhere(k => k >= 1 && k <= 6) > 0) { Invalidate(); Raise(); }
            base.OnMouseUp(e);
        }

        protected override void OnGotFocus(EventArgs e) { base.OnGotFocus(e); Invalidate(); }
        protected override void OnLostFocus(EventArgs e) { base.OnLostFocus(e); Invalidate(); }
        void Raise() { var c = Changed; if (c != null) c(this, EventArgs.Empty); }

        static void Center(Graphics g, string text, Font font, Rectangle box, Color color)
        {
            TextRenderer.DrawText(g, text, font, box, color, TextFormatFlags.NoPrefix | TextFormatFlags.SingleLine |
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.Clear(Theme.Surface);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            if (Layout == null) return;
            if (Sticks) { DrawPad(g, false); DrawPad(g, true); }
            else
            {
                int colW = (Width - S(16)) / 2;
                for (int i = 0; i < Rows.Count; i++)
                {
                    int col = i / PerColumn, row = i % PerColumn;
                    DrawRow(g, Rows[i], new Rectangle(col * (colW + S(16)), row * S(RowH), colW, S(RowH - 4)));
                }
            }
            if (Focused && ShowFocusCues)
                ControlPaint.DrawFocusRectangle(g, new Rectangle(0, 0, Width, Height), Theme.Text, Theme.Surface);
        }

        void DrawRow(Graphics g, GameAction a, Rectangle r)
        {
            bool lit = Lit(a);
            Color accent = DeviceInk(Device);
            Theme.FillRound(g, r, S(7), lit ? Theme.Mix(Theme.Panel, accent, 0.30) : Theme.Panel, lit ? accent : Theme.Border);
            if (lit) Theme.FillRound(g, Rectangle.Inflate(r, S(2), S(2)), S(9), Color.Empty, Color.FromArgb(90, accent));
            int right = r.Right - S(8), cy = r.Y + r.Height / 2;
            List<string> names = a.Keys == "@mouse" ? new List<string> { "@mouse" } : Layout.NamesOf(a.Keys);
            if (Device == 0)
            {
                // Key chips, and the pad control beside them small and dim.
                right = Glyphs.Draw(g, a.Pad, false, right, cy, S(18), false, true) - S(8);
                // Only the held key's chip lights (the codes and names come in the same order).
                List<int> codes = a.Keys == "@mouse" ? new List<int>() : Layout.CodesOf(a.Keys);
                var on = new List<bool>();
                for (int i = 0; i < names.Count; i++)
                    on.Add(codes.Count == names.Count ? ControlActions.KeyHeld(codes[i], Held) : lit);
                right = DrawChips(g, names, on, right, cy, accent);
            }
            else
            {
                // The pad control, and the keys beside it in small dim text.
                right = Glyphs.Draw(g, a.Pad, Device == 2, right, cy, S(24), lit, false) - S(10);
                string keys = names.Count == 0 ? "" : string.Join(" · ", ControlActions.Chips(names).ToArray());
                if (keys.Length > 0)
                {
                    Size ks = TextRenderer.MeasureText(g, keys, Theme.Small, new Size(4000, 100), TextFormatFlags.NoPadding);
                    int w = Math.Min(ks.Width, S(150));
                    TextRenderer.DrawText(g, keys, Theme.Small, new Rectangle(right - w, cy - ks.Height / 2, w, ks.Height), Theme.Dim,
                        TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis | TextFormatFlags.SingleLine);
                    right -= w + S(8);
                }
            }
            TextRenderer.DrawText(g, L.T(a.Name), Theme.Body, new Rectangle(r.X + S(12), r.Y, Math.Max(1, right - r.X - S(12)), r.Height),
                lit ? Theme.Text : Color.FromArgb(222, 216, 238),
                TextFormatFlags.NoPrefix | TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine | TextFormatFlags.EndEllipsis | TextFormatFlags.NoPadding);
        }

        // Up to three chips, right-aligned to `right`; returns their left edge.
        int DrawChips(Graphics g, List<string> names, List<bool> held, int right, int cy, Color accent)
        {
            List<string> chips = ControlActions.Chips(names);
            // WASD as one chip lights with any of its keys.
            if (chips.Count != names.Count) held = new List<bool> { held.Contains(true) };
            if (chips.Count > 3) { chips = chips.GetRange(0, 3); chips[2] = "…"; }
            if (chips.Count == 0) chips.Add("—");
            for (int i = chips.Count - 1; i >= 0; i--)
            {
                bool none = chips[i] == "—", lit = i < held.Count && held[i];
                Size s = TextRenderer.MeasureText(g, chips[i], Theme.Small, new Size(4000, 100), TextFormatFlags.NoPadding);
                int w = Math.Max(S(26), s.Width + S(14));
                var box = new Rectangle(right - w, cy - S(11), w, S(22));
                if (!none) Theme.FillRound(g, box, S(5), lit ? accent : Theme.Raised, lit ? accent : Theme.Mix(Theme.Border, Theme.Text, 0.15));
                Center(g, chips[i], Theme.Small, box, none ? Theme.Faint : lit ? Theme.Back : Theme.Text);
                right = box.X - S(5);
            }
            return right;
        }

        void DrawPad(Graphics g, bool right)
        {
            string prefix = right ? "rs_" : "";
            int half = Width / 2;
            var card = new Rectangle(right ? half + S(8) : 0, 0, half - S(8), Height - 1);
            int x = card.X + card.Width / 2, y = card.Y + card.Height / 2 + S(8), r = S(55);
            Color color = SystemInformation.HighContrast ? Theme.Text : right ? Color.FromArgb(117,225,222) : Theme.AccentSoft;
            Theme.FillRound(g, card, S(14), Theme.Panel, Theme.Border);
            Center(g, L.T(right ? "Stick derecho" : "Stick izquierdo").ToUpperInvariant(), Theme.Caption,
                new Rectangle(card.X, card.Y + S(12), card.Width, S(20)), color);
            PointF pos = Device == 0 ? (right ? Motion.Right : Motion.Left) : Layout.Vector(prefix, Held);
            // A pad, when one is read, moves the stick as it is.
            if (Pad != null && Device > 0)
            {
                short sx = right ? Pad.RX : Pad.LX, sy = right ? Pad.RY : Pad.LY;
                if (Math.Abs((int)sx) > 4000 || Math.Abs((int)sy) > 4000) pos = new PointF(sx / 32768f, -sy / 32768f);
            }
            int dx = (int)Math.Round(pos.X * r), dy = (int)Math.Round(pos.Y * r);
            using (var fill = new SolidBrush(Theme.Surface)) g.FillEllipse(fill, x - r, y - r, 2 * r, 2 * r);
            using (var dim = new Pen(Theme.Border, Math.Max(1, S(1))))
            using (var ink = new Pen(color, Math.Max(1, S(2))))
            {
                g.DrawLine(dim, x - r, y, x + r, y);
                g.DrawLine(dim, x, y - r, x, y + r);
                g.DrawEllipse(dim, x - r / 2, y - r / 2, r, r);
                g.DrawEllipse(ink, x - r, y - r, 2 * r, 2 * r);
                g.DrawLine(ink, x, y, x + dx, y + dy);
            }
            int d = S(10);
            using (var glow = new SolidBrush(Color.FromArgb(55, color))) g.FillEllipse(glow, x + dx - 2 * d, y + dy - 2 * d, 4 * d, 4 * d);
            using (var dot = new SolidBrush(color)) g.FillEllipse(dot, x + dx - d, y + dy - d, 2 * d, 2 * d);
            string[] dirs = { "up", "left", "down", "right" };
            for (int i = 0; i < 4; i++)
            {
                string key = prefix + dirs[i];
                string caption = Layout.Labels.ContainsKey(key) ? Layout.Labels[key] : "—";
                bool on = Layout.Codes.ContainsKey(key) && Layout.Codes[key].Exists(c => ControlActions.KeyHeld(c, Held));
                int cx = x + (i == 1 ? -S(117) : i == 3 ? S(117) : 0);
                int cy = y + (i == 0 ? -S(81) : i == 2 ? S(81) : 0);
                int w = Math.Min(S(88), Math.Max(S(44), TextRenderer.MeasureText(caption, Theme.Strong).Width + S(18)));
                var cap = new Rectangle(cx - w / 2, cy - S(15), w, S(30));
                Theme.FillRound(g, cap, S(7), on ? color : Theme.Raised, on ? color : Theme.Border);
                Center(g, caption, Theme.Strong, cap, on ? Theme.Back : Theme.Text);
            }
        }
    }

    // Pad controls as the pads show them: Xbox's lettered colour buttons or PlayStation's shapes, bumpers,
    // triggers, sticks, the cross and the two small buttons.
    static class Glyphs
    {
        static int S(int n) { return Theme.S(n); }

        static Color Face(string pad, bool playstation)
        {
            if (SystemInformation.HighContrast) return SystemColors.WindowText;
            if (playstation)
                return pad == "a" ? Color.FromArgb(124, 160, 255) : pad == "b" ? Color.FromArgb(242, 96, 116)
                    : pad == "x" ? Color.FromArgb(232, 134, 204) : Color.FromArgb(80, 212, 180);
            return pad == "a" ? Color.FromArgb(110, 200, 96) : pad == "b" ? Color.FromArgb(234, 84, 84)
                : pad == "x" ? Color.FromArgb(76, 146, 240) : Color.FromArgb(240, 200, 64);
        }

        static void Text(Graphics g, string text, Font font, Rectangle box, Color ink)
        {
            TextRenderer.DrawText(g, text, font, box, ink,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding | TextFormatFlags.SingleLine | TextFormatFlags.NoPrefix);
        }

        // Draws control `pad` right-aligned to `right`, centred on `cy`, `size` high; returns its left edge.
        // `faint`: small and dim, beside a key.
        public static int Draw(Graphics g, string pad, bool playstation, int right, int cy, int size, bool lit, bool faint)
        {
            int alpha = faint ? 130 : 255;
            Color ink = Color.FromArgb(alpha, lit ? Theme.Text : Color.FromArgb(232, 228, 245));
            Color rim = Color.FromArgb(alpha, lit ? Theme.Text : Theme.Mix(Theme.Border, Theme.Text, 0.35));
            float pen = Math.Max(1f, size / 12f);
            Font small = size >= S(22) ? Theme.Tag : Theme.Caption;
            var box = new Rectangle(right - size, cy - size / 2, size, size);
            switch (pad)
            {
                case "a": case "b": case "x": case "y":
                {
                    Color face = Face(pad, playstation);
                    using (var fill = new SolidBrush(Color.FromArgb(faint ? 70 : lit ? 255 : 170, face))) g.FillEllipse(fill, box);
                    using (var edge = new Pen(Color.FromArgb(alpha, face), pen)) g.DrawEllipse(edge, box);
                    Color mark = lit ? Theme.Back : Color.FromArgb(alpha, Color.White);
                    if (!playstation) Text(g, ControlActions.PadText(pad, false), size >= S(22) ? Theme.Strong : Theme.Tag, box, mark);
                    else
                    {
                        float c = box.X + box.Width / 2f, m = box.Y + box.Height / 2f, k = size * 0.22f;
                        using (var p = new Pen(mark, Math.Max(1.2f, size / 11f)))
                        {
                            if (pad == "a") { g.DrawLine(p, c - k, m - k, c + k, m + k); g.DrawLine(p, c - k, m + k, c + k, m - k); }
                            else if (pad == "b") g.DrawEllipse(p, c - k, m - k, 2 * k, 2 * k);
                            else if (pad == "x") g.DrawRectangle(p, c - k, m - k, 2 * k, 2 * k);
                            else g.DrawPolygon(p, new[] { new PointF(c, m - k * 1.15f), new PointF(c + k * 1.1f, m + k * 0.8f), new PointF(c - k * 1.1f, m + k * 0.8f) });
                        }
                    }
                    return box.X;
                }
                case "up": case "down": case "left": case "right": case "dpad":
                {
                    int t = Math.Max(2, size / 3), c = box.X + size / 2, m = cy, arm = size / 2 - t / 2;
                    var arms = new[] {
                        new Rectangle(c - t / 2, box.Y, t, arm), new Rectangle(c - t / 2, m + t / 2, t, arm),
                        new Rectangle(box.X, m - t / 2, arm, t), new Rectangle(c + t / 2, m - t / 2, arm, t) };
                    string[] names = { "up", "down", "left", "right" };
                    using (var hub = new SolidBrush(Color.FromArgb(alpha / 2, rim))) g.FillRectangle(hub, c - t / 2, m - t / 2, t, t);
                    for (int i = 0; i < 4; i++)
                    {
                        bool on = pad == names[i] || pad == "dpad";
                        Color arm2 = on ? Color.FromArgb(alpha, lit ? Theme.Text : Theme.AccentSoft) : Color.FromArgb(alpha / 2, rim);
                        using (var b = new SolidBrush(arm2)) g.FillRectangle(b, arms[i]);
                    }
                    return box.X;
                }
                case "lstick": case "rstick": case "lup": case "ldown": case "lleft": case "lright":
                {
                    using (var p = new Pen(rim, pen)) g.DrawEllipse(p, box);
                    using (var p = new Pen(Color.FromArgb(alpha / 2, rim), pen)) g.DrawEllipse(p, Rectangle.Inflate(box, -size / 5, -size / 5));
                    Text(g, pad == "rstick" ? "R" : "L", small, box, lit ? Theme.Text : ink);
                    if (pad != "lstick" && pad != "rstick")
                    {
                        // A small arrow inside the ring's edge: which way the stick goes.
                        float c = box.X + size / 2f, m = cy, a = size * 0.5f, k = Math.Max(2.5f, size / 7f);
                        PointF tip = pad == "lup" ? new PointF(c, m - a) : pad == "ldown" ? new PointF(c, m + a) : pad == "lleft" ? new PointF(c - a, m) : new PointF(c + a, m);
                        float ux = (tip.X - c) / a, uy = (tip.Y - m) / a;
                        using (var b = new SolidBrush(Color.FromArgb(alpha, Theme.AccentSoft)))
                            g.FillPolygon(b, new[] { new PointF(tip.X + ux * k, tip.Y + uy * k), new PointF(tip.X - uy * k - ux * k * 0.4f, tip.Y + ux * k - uy * k * 0.4f),
                                new PointF(tip.X + uy * k - ux * k * 0.4f, tip.Y - ux * k - uy * k * 0.4f) });
                    }
                    return box.X;
                }
                case "none":
                    return right;
                default:
                {
                    // Bumpers, triggers, stick clicks and the two small buttons: a pill with their name.
                    string text = ControlActions.PadText(pad, playstation);
                    if (text.Length == 0) return right;
                    Size s = TextRenderer.MeasureText(g, text, small, new Size(4000, 100), TextFormatFlags.NoPadding);
                    int h = Math.Max(S(14), size * 3 / 4), w = Math.Max(h * 3 / 2, s.Width + S(12));
                    var pill = new Rectangle(right - w, cy - h / 2, w, h);
                    bool trigger = pad == "lt" || pad == "rt";
                    Theme.FillRound(g, pill, trigger ? S(3) : h / 2, lit ? Theme.AccentSoft : Color.FromArgb(faint ? 40 : 90, Theme.Raised), rim);
                    Text(g, text, small, pill, lit ? Theme.Back : ink);
                    return pill.X;
                }
            }
        }
    }

    // The game's actions with the player's keys, mouse or pad: what each control does on foot, at the wheel,
    // in the air and in the menus, lit as the player presses it; and the two sticks to try.
    sealed class KeyPreviewForm : ScaledForm
    {
        readonly HashSet<int> held = new HashSet<int>();
        readonly Button edit = Theme.Button(L.T("Editar controls.ini"), Theme.FolderMark);
        readonly Label info = Theme.Label("", Theme.Body, Theme.Text);
        readonly Label note = Theme.Label("", Theme.Help, Theme.Dim);
        readonly ActionGrid grid = new ActionGrid();
        readonly FlatButton[] devices = new FlatButton[3];
        readonly FlatButton[] places = new FlatButton[ControlActions.Places.Length];
        readonly Timer poll = new Timer();
        int place, slot = -1;
        int lookedAt, looked;
        StickKeys layout;

        public static int DeviceFor(string prompts) { return prompts == "playstation" ? 2 : prompts == "xbox" ? 1 : 0; }

        public KeyPreviewForm(ProcessStartInfo start, string prompts)
        {
            AutoScaleMode = AutoScaleMode.None;
            Text = L.T("Vespera · Controles");
            StartPosition = FormStartPosition.CenterParent;
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MinimizeBox = MaximizeBox = false;
            ShowInTaskbar = false;
            BackColor = Theme.Back;
            KeyPreview = true;
            Theme.Header(this, 24, 20, L.T("CONTROLES"), L.T("Lo que hace cada tecla y cada botón del ratón o del mando en el juego"));

            string[] deviceNames = { "Teclado y ratón", "Mando Xbox", "Mando PlayStation" };
            int[] deviceW = { 214, 180, 230 };
            int x = 24;
            for (int i = 0; i < 3; i++)
            {
                int index = i;
                var b = (FlatButton)Theme.Button(L.T(deviceNames[i]), i == 0 ? (Action<Graphics, Rectangle, Color>)KeyboardMark : Theme.GamepadMark);
                b.Navigation = true; b.NavIcon = -1; b.Brand = ActionGrid.DeviceInk(i);
                b.SetBounds(x, 92, deviceW[i], 40);
                x += deviceW[i] + 10;
                b.Click += delegate { SetDevice(index); grid.Focus(); };
                devices[i] = b;
                Controls.Add(b);
            }
            int[] placeW = { 104, 120, 104, 156, 104 };
            x = 24;
            for (int i = 0; i < places.Length; i++)
            {
                int index = i;
                var b = (FlatButton)Theme.Button(L.T(ControlActions.Places[i]), (Action<Graphics, Rectangle, Color>)null);
                b.Navigation = true; b.NavIcon = -1; b.Brand = Theme.AccentSoft;
                b.SetBounds(x, 142, placeW[i], 34);
                x += placeW[i] + 8;
                b.Click += delegate { SetPlace(index); grid.Focus(); };
                places[i] = b;
                Controls.Add(b);
            }

            Section card = new Section(L.T("Acciones del juego"), Theme.GamepadMark);
            card.SetBounds(24, 188, 892, 400);
            grid.Held = held;
            grid.SetBounds(18, 46, 856, ActionGrid.RowH * ActionGrid.PerColumn);
            grid.AccessibleName = L.T("Acciones del juego");
            grid.Changed += delegate { PreviewKeys(); Say(); };
            card.Controls.Add(grid);
            Controls.Add(card);

            info.AutoSize = false;
            info.AutoEllipsis = true;
            info.SetBounds(26, 598, 888, 24);
            note.AutoSize = false;
            note.AutoEllipsis = true;
            note.SetBounds(26, 622, 888, 20);
            edit.SetBounds(24, 648, 220, 36);
            edit.Enabled = false;
            edit.Click += delegate
            {
                try { Process.Start("notepad.exe", "\"" + layout.FileName + "\""); }
                catch (Exception ex) { info.Text = ex.Message; }
            };
            Button close = Theme.Button(L.T("Cerrar"), true);
            close.SetBounds(796, 648, 120, 36);
            close.DialogResult = DialogResult.Cancel;
            CancelButton = close;
            Controls.AddRange(new Control[] { info, note, edit, close });
            ClientSize = new Size(940, 700);

            poll.Interval = 50;
            poll.Tick += delegate { if (grid.Device > 0) ReadPad(); else PreviewKeys(); };
            Activated += delegate { Poll(); };
            Deactivate += delegate { held.Clear(); grid.Motion.Reset(); poll.Stop(); grid.Pad = null; grid.Invalidate(); Say(); };
            FormClosed += delegate { poll.Stop(); poll.Dispose(); };

            SetDevice(DeviceFor(prompts));
            SetPlace(0);
            info.Text = L.T("Leyendo los controles…");
            Shown += delegate
            {
                grid.Focus();
                if (start == null) { Bind(null); return; }
                start.CreateNoWindow = true;
                start.RedirectStandardOutput = true;
                start.StandardOutputEncoding = Encoding.UTF8;
                System.Threading.ThreadPool.QueueUserWorkItem(delegate
                {
                    StickKeys result = null;
                    try
                    {
                        using (Process p = Process.Start(start))
                        {
                            // Drain stdout while waiting. A blocked configuration file must not stall the dialog.
                            var output = p.StandardOutput.ReadToEndAsync();
                            if (p.WaitForExit(3000) && p.ExitCode == 0 && output.Wait(500))
                                result = StickKeys.Read(output.Result);
                        }
                    }
                    catch (Exception) { }
                    try { BeginInvoke((MethodInvoker)delegate { Bind(result); }); }
                    catch (InvalidOperationException) { }
                });
            };
        }

        static void KeyboardMark(Graphics g, Rectangle r, Color ink)
        {
            using (var p = new Pen(ink, Math.Max(1.4f, r.Width / 12f)))
            {
                var body = new Rectangle(r.X, r.Y + r.Height / 5, r.Width - 1, r.Height * 3 / 5);
                using (var path = Theme.Round(body, Math.Max(2, r.Width / 8))) g.DrawPath(p, path);
                float row1 = body.Y + body.Height * 0.36f, row2 = body.Y + body.Height * 0.70f;
                for (int i = 1; i <= 4; i++) g.DrawLine(p, body.X + body.Width * i / 5f - 0.5f, row1, body.X + body.Width * i / 5f + 0.5f, row1);
                g.DrawLine(p, body.X + body.Width * 0.28f, row2, body.X + body.Width * 0.72f, row2);
            }
        }

        void SetDevice(int device)
        {
            grid.Motion.Reset();
            grid.Device = device;
            for (int i = 0; i < devices.Length; i++) { devices[i].SelectTab(i == device, true); devices[i].Invalidate(); }
            grid.Invalidate();
            Poll();
            Say();
        }

        void SetPlace(int index)
        {
            place = index;
            for (int i = 0; i < places.Length; i++) { places[i].SelectTab(i == index, true); places[i].Invalidate(); }
            grid.Sticks = index == ControlActions.Places.Length - 1;
            grid.Rows = grid.Sticks ? new List<GameAction>() : ControlActions.Of(index, layout != null && layout.Driving);
            grid.Motion.Reset();
            grid.Invalidate();
            Poll();
        }

        void PreviewKeys()
        {
            if (grid.Device != 0 || !grid.Sticks || layout == null || Form.ActiveForm != this) return;
            poll.Enabled = grid.Motion.Update(layout, held, Environment.TickCount);
            grid.Invalidate();
        }

        // No idle timer for keyboard practice.
        void Poll()
        {
            bool on = grid.Device > 0 && Form.ActiveForm == this;
            if (on != poll.Enabled) poll.Enabled = on;
            if (!on && grid.Pad != null) { grid.Pad = null; grid.Invalidate(); }
            if (!on) PreviewKeys();
            Say();
        }

        void ReadPad()
        {
            Gamepad.State s = slot >= 0 ? Gamepad.Read(slot) : null;
            if (s == null)
            {
                // Without a pad, ask one slot a second in turn: asking an empty slot is slow.
                int now = Environment.TickCount;
                bool had = slot >= 0;
                if (had || unchecked(now - lookedAt) >= 1000)
                {
                    lookedAt = now;
                    slot = -1;
                    int next = (looked++) & 3;
                    s = Gamepad.Read(next);
                    if (s != null) slot = next;
                    if (had != (slot >= 0)) Say();
                }
            }
            if (s == null ? grid.Pad == null : s.Same(grid.Pad)) return;
            grid.Pad = s;
            grid.Invalidate();
            Say();
        }

        void Bind(StickKeys value)
        {
            held.Clear();
            layout = value ?? StickKeys.Practice();
            grid.Layout = layout;
            edit.Enabled = edit.Visible = value != null && File.Exists(layout.FileName);
            edit.AccessibleDescription = layout.FileName;
            SetPlace(place);
        }

        // The line under the list: what the held key or button does, or how to try one.
        void Say()
        {
            if (layout == null) return;
            string profile = layout.Profile == "practice" ? L.T("Práctica sin motor") :
                L.T(layout.Profile == "classic" ? "Clásico" : layout.Profile == "modern" ? "Moderno" : "Perfil personalizado");
            var names = new List<string>();
            foreach (GameAction a in grid.Rows) if (grid.Lit(a)) names.Add(L.T(a.Name));
            string text;
            if (names.Count > 0) text = "→  " + string.Join("   ·   ", names.ToArray());
            else if (grid.Sticks)
                text = layout.Profile == "practice" ? L.T("WASD + IJKL · Toque suave, mantén para ampliar el giro. Alt limita el recorrido al 50 %.")
                    : L.F("Paso · {0}   Arrastre I/D · {1}/{2}   Ratón al stick D · {3}   Precisión · {3} + dirección",
                        layout.Labels["walk"], layout.Labels["left_drag"], layout.Labels["right_drag"], layout.Labels["mouse"]);
            else if (held.Count > 0) text = L.F("{0}: sin acción aquí", HeldName());
            else if (grid.Device > 0 && poll.Enabled && slot < 0) text = L.T("Conecta un mando para probar sus botones. Uno de PlayStation funciona con Steam Input o DS4Windows.");
            else text = grid.Device > 0 ? L.T("Pulsa un botón del mando para ver qué hace.") : L.T("Pulsa una tecla, o un botón del ratón sobre la lista, para ver qué hace.");
            info.Text = profile + "   ·   " + text;
            info.ForeColor = names.Count > 0 ? Theme.Text : Theme.Dim;
            grid.AccessibleDescription = info.Text;
            string about = layout.Profile == "practice" ? "No se han leído tus asignaciones: para verlas necesitas el motor de Vespera." : ControlActions.Note(place, layout.Driving);
            note.Text = about == null ? "" : L.T(about);
        }

        string HeldName()
        {
            foreach (int vk in held)
            {
                string n = layout.NameOf(vk);
                return n != null ? ControlActions.KeyName(n) : ((Keys)vk).ToString();
            }
            return "";
        }

        protected override bool ProcessCmdKey(ref Message msg, Keys keyData)
        {
            Keys code = keyData & Keys.KeyCode;
            // Over the list every key but Esc and Tab is tried, not typed.
            if (layout != null && grid.Focused && code != Keys.Escape && code != Keys.Tab)
            {
                if (held.Add((int)code)) { PreviewKeys(); grid.Invalidate(); Say(); }
                return true;
            }
            return base.ProcessCmdKey(ref msg, keyData);
        }

        protected override void OnKeyUp(KeyEventArgs e)
        {
            if (held.Remove(e.KeyValue)) { PreviewKeys(); grid.Invalidate(); Say(); }
            base.OnKeyUp(e);
        }
    }
}
