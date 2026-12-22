//! Full Mouse & Keyboard support for `larp` (`LARP_CONTROLS=auto|mnk|pad`).
//!
//! - Raw Input (`WM_INPUT`) mouse look mapped smoothly to the right analog stick
//! - Mouse buttons: LMB = Right Trigger (Shoot/Gas), RMB = Left Trigger (Aim/Brake),
//!   MMB = Right Stick Click, XButton1 = LB, XButton2 = RB
//! - Scroll wheel (`WM_MOUSEWHEEL`) for weapon/radio cycling (`LARP_WHEEL_SENS`, `LARP_WHEEL_SCROLL_INVERT`)
//! - Natural PC action-game keybinds + customizable `controls.ini` beside `larp`
//! - Auto cursor capture on window click (when in `mnk` mode or no controller used),
//!   auto release on focus loss, `F10` menu open, or `Alt+Tab`
//! - In gamepad-only mode, hide the OS cursor only over the client area while
//!   the game window is foreground; keep title-bar and resize cursors visible
//! - While captured, the OS cursor is centre-locked (`ClipCursor` 1×1) so relative
//!   Raw Input look does not stall at the window edges (#1063)
//! - On the world map the mouse is let go and drives the map (`crate::mapmouse`:
//!   click = waypoint, drag = pan, wheel = zoom); it is taken back when the map closes.
//!   With `LARP_MAP_MOUSE=wheel` it stays captured there (no cursor): the wheel
//!   zooms and the buttons press what they press in play

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER, RIGHT_STICK,
    UP, VIEW, X, Y, KeyState,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlsMode {
    Auto,
    Mnk,
    Pad,
}

pub fn controls_mode() -> ControlsMode {
    static MODE: OnceLock<ControlsMode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let v = std::env::var("LARP_CONTROLS")
            .or_else(|_| std::env::var("DARNER_CONTROLS"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match v.as_str() {
            "mnk" | "kbm" | "kb" | "mouse" | "keyboard" => ControlsMode::Mnk,
            "pad" | "controller" | "gamepad" => ControlsMode::Pad,
            _ => ControlsMode::Auto,
        }
    })
}

pub fn mnk_enabled() -> bool {
    if controls_mode() == ControlsMode::Pad {
        return false;
    }
    if !STORE_INIT.load(Ordering::Acquire) {
        let _ = store();
    }
    MNK_LIVE_ENABLED.load(Ordering::Relaxed)
}

static RAW_DX: AtomicI32 = AtomicI32::new(0);
static RAW_DY: AtomicI32 = AtomicI32::new(0);
static WHEEL_ACCUM: AtomicI32 = AtomicI32::new(0);
static MOUSE_BUTTONS: AtomicU32 = AtomicU32::new(0);
static CAPTURED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static MANUAL_CURSOR: AtomicBool = AtomicBool::new(false);
static REGISTERED: AtomicBool = AtomicBool::new(false);
static STORE_INIT: AtomicBool = AtomicBool::new(false);
static MNK_LIVE_ENABLED: AtomicBool = AtomicBool::new(true);
static REBIND_CAPTURING: AtomicBool = AtomicBool::new(false);
static REBIND_MOUSE_VK: AtomicU8 = AtomicU8::new(0);
static CONFIG_REV: AtomicU64 = AtomicU64::new(0);
static SENS_BITS: AtomicU32 = AtomicU32::new(0);
static INVERT_Y: AtomicBool = AtomicBool::new(false);
static WHEEL_INVERT: AtomicBool = AtomicBool::new(false);
/// `lmb_melee` / `LARP_LMB_MELEE` (off by default): on foot and unarmed, the
/// left mouse button also presses X (melee). Needs the weapon read
/// (`crate::vehicle::is_unarmed`, build 1.0.2.1).
static LMB_MELEE: AtomicBool = AtomicBool::new(false);
/// `ads_sensitivity` / `LARP_ADS_SENS` (1.0 by default: no change): the look
/// sensitivity multiplier while aiming a weapon on foot (stick and direct camera).
static ADS_SENS_BITS: AtomicU32 = AtomicU32::new(0);
/// Aiming a weapon on foot now (set by `mnk_pad`).
static ARMED_AIMING: AtomicBool = AtomicBool::new(false);
/// `walk_scale` / `LARP_WALK_SCALE`: the left stick's length while the walk key is held.
static WALK_SCALE_BITS: AtomicU32 = AtomicU32::new(0);
const DEFAULT_WALK_SCALE: f32 = 0.4;
/// Vehicle camera auto-center mode (`vehicle_auto_center` / `LARP_VEHICLE_AUTO_CENTER`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum AutoCenterMode {
    /// Stock title behavior: auto-center vehicle camera normally.
    #[default]
    On = 0,
    /// Hold camera free for 1.5 s after mouse motion, then auto-center smoothly.
    Auto = 1,
    /// Never auto-center vehicle camera while in a vehicle.
    Off = 2,
}

impl AutoCenterMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }

    pub fn ini_value(self) -> &'static str {
        match self {
            Self::On => "1",
            Self::Auto => "auto",
            Self::Off => "0",
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Auto,
            2 => Self::Off,
            _ => Self::On,
        }
    }

    pub fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "auto" | "delay" | "pc" => Some(Self::Auto),
            "0" | "off" | "false" | "no" => Some(Self::Off),
            "1" | "on" | "true" | "yes" => Some(Self::On),
            _ => None,
        }
    }
}

static VEHICLE_AUTO_CENTER_MODE: AtomicU8 = AtomicU8::new(AutoCenterMode::On as u8);
/// `keyboard_driving` / `LARP_KEYBOARD_DRIVING` (on by default in Classic PC; `crate::vehicle`).
static KEYBOARD_DRIVING: AtomicBool = AtomicBool::new(false);
/// The capture was let go because the world map opened; taken back when it closes.
static MAP_RELEASED: AtomicBool = AtomicBool::new(false);
/// Capture handoff across the F10 settings menu open/close lifecycle (matching
/// `MAP_RELEASED`): 0 = idle, 1 = F10 released capture before the 8 ms poll
/// thread opened the menu, 2 = menu observed open (re-capture once it closes).
const MENU_CAP_IDLE: u8 = 0;
const MENU_CAP_F10_PENDING: u8 = 1;
const MENU_CAP_OPEN: u8 = 2;
static MENU_CAPTURE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(MENU_CAP_IDLE);
/// True while the player holds `right_stick_mouse` (default Alt) under
/// `LARP_MOUSE_CAMERA=direct` to steer the 360-degree Right Stick with the mouse.
static RIGHT_STICK_MOUSE_ACTIVE: AtomicBool = AtomicBool::new(false);
static MANUAL_LOOK: AtomicBool = AtomicBool::new(false);
/// Cached map-open flag updated every 8 ms poll so high-rate `WM_INPUT` packets
/// avoid calling `mapmouse::is_map_active()` during live captured gameplay (with
/// a 50 ms staleness guard for hybrid `HOST_PAD_USED` sessions).
static MAP_OPEN_HINT: AtomicBool = AtomicBool::new(false);
static LAST_MAP_POLL_US: AtomicU64 = AtomicU64::new(0);
const MAP_HINT_MAX_AGE_US: u64 = 50_000;
/// Real host gamepad input hid the Windows cursor until real mouse movement or
/// a mouse button takes control again (adapted from vodka-0.7.3 `menumouse.rs` / `mnk.rs`).
static PAD_CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);
/// Relative Raw Input accumulated while captured on the open world map under
/// gamepad control; capture is released only once squared motion reaches
/// `crate::mapmouse::MAP_CURSOR_ACTIVATE_SQ`.
static MAP_RAW_DX: AtomicI32 = AtomicI32::new(0);
static MAP_RAW_DY: AtomicI32 = AtomicI32::new(0);
/// Client cursor position first seen (packed by [`pack_xy`]) after gamepad input hid the
/// arrow off the map, or [`NO_XY`]: the arrow comes back once the mouse really moves
/// `crate::mapmouse::MAP_CURSOR_ACTIVATE_SQ` from there, so a keyboard-and-mouse player
/// who touched a pad is never left without one in an uncaptured window.
static PAD_HIDDEN_XY: AtomicU64 = AtomicU64::new(NO_XY);
const NO_XY: u64 = u64::MAX;

pub fn right_stick_mouse_active() -> bool {
    RIGHT_STICK_MOUSE_ACTIVE.load(Ordering::Relaxed)
}

pub(crate) const MIN_SENS: f32 = 0.05;
pub(crate) const MAX_SENS: f32 = 10.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlMeta {
    pub(crate) key: &'static str,
    pub(crate) aliases: &'static [&'static str],
    pub(crate) label: &'static str,
    pub(crate) about: &'static str,
    pub(crate) default_text: &'static str,
}

/// Ordered list of controls editable live in `F10 -> Controls`.
pub(crate) const CONTROLS: &[ControlMeta] = &[
    ControlMeta {
        key: "move_up",
        aliases: &["moveup"],
        label: "Move forward / Gas",
        about: "Move forward on foot. Gas in a vehicle when Keyboard driving is on (Vehicle section; applies live); otherwise LMB.",
        default_text: "W",
    },
    ControlMeta {
        key: "move_down",
        aliases: &["movedown"],
        label: "Move backward / Brake",
        about: "Move backward on foot. Brake/reverse in a vehicle when Keyboard driving is on (Vehicle section; applies live); otherwise RMB.",
        default_text: "S",
    },
    ControlMeta {
        key: "move_left",
        aliases: &["moveleft"],
        label: "Move left / Steer left",
        about: "Strafe left on foot, or steer left in a vehicle.",
        default_text: "A",
    },
    ControlMeta {
        key: "move_right",
        aliases: &["moveright"],
        label: "Move right / Steer right",
        about: "Strafe right on foot, or steer right in a vehicle.",
        default_text: "D",
    },
    ControlMeta {
        key: "sprint",
        aliases: &["a"],
        label: "Jump / Confirm (A)",
        about: "Default game layout: jump on foot, confirm in menus, handbrake in vehicles.",
        default_text: "Shift",
    },
    ControlMeta {
        key: "jump",
        aliases: &["x"],
        label: "Melee (X)",
        about: "Default game layout: melee on foot and contextual actions.",
        default_text: "Space",
    },
    ControlMeta {
        key: "reload",
        aliases: &["b"],
        label: "Crouch / Back (B)",
        about: "Default game layout: crouch on foot and go back in menus.",
        default_text: "R",
    },
    ControlMeta {
        key: "enter_vehicle",
        aliases: &["y"],
        label: "Enter / Hijack (Y)",
        about: "Xbox Y: enter, hijack, or exit vehicles.",
        default_text: "F",
    },
    ControlMeta {
        key: "interact",
        aliases: &[],
        label: "Interact (D-pad Right)",
        about: "Context interact action (also drives D-pad Right).",
        default_text: "E",
    },
    ControlMeta {
        key: "weapon_wheel",
        aliases: &["lb"],
        label: "Weapon wheel (LB)",
        about: "Left bumper: hold to open the weapon/item wheel.",
        default_text: "Tab",
    },
    ControlMeta {
        key: "cover",
        aliases: &["rb"],
        label: "Cover / Next inventory (RB)",
        about: "Take cover on foot, switch inventory panels while holding the wheel key, fire from vehicles.",
        default_text: "Q",
    },
    ControlMeta {
        key: "crouch",
        aliases: &["ls"],
        label: "Sprint / Horn (LS)",
        about: "Default game layout: sprint on foot, horn in vehicles.",
        default_text: "Ctrl",
    },
    ControlMeta {
        key: "look_behind",
        aliases: &["rs"],
        label: "Look behind (RS)",
        about: "Right stick click: look behind you. An unassigned middle click also sends this input.",
        default_text: "C",
    },
    ControlMeta {
        key: "focus",
        aliases: &[],
        label: "Focus / Special (LS+RS)",
        about: "Presses LS + RS together in one button (CapsLock, Mouse4, Mouse5, or any key).",
        default_text: "CapsLock",
    },
    ControlMeta {
        key: "menu",
        aliases: &["start"],
        label: "Pause / Menu (Start)",
        about: "Open the pause menu.",
        default_text: "Esc",
    },
    ControlMeta {
        key: "pause",
        aliases: &[],
        label: "Pause shortcut (Start)",
        about: "Alternate key for the pause menu.",
        default_text: "P",
    },
    ControlMeta {
        key: "map",
        aliases: &[],
        label: "Map (Start)",
        about: "Opens the map directly, without the pause menu.",
        default_text: "M",
    },
    ControlMeta {
        key: "view",
        aliases: &["back", "select"],
        label: "Camera / View (Back)",
        about: "Cycle camera distance or view mode.",
        default_text: "V",
    },
    ControlMeta {
        key: "confirm",
        aliases: &["foot_confirm"],
        label: "Confirm / Accept (A)",
        about: "Confirm in menus and prompts (Xbox A).",
        default_text: "Enter",
    },
    ControlMeta {
        key: "cancel",
        aliases: &[],
        label: "Cancel / Back (B)",
        about: "Cancel or go back in menus (Xbox B).",
        default_text: "Backspace",
    },
    ControlMeta {
        key: "melee",
        aliases: &[],
        label: "Melee extra key (X)",
        about: "Extra key for melee / contextual X actions alongside the main X binding.",
        default_text: "none",
    },
    ControlMeta {
        key: "dpad_up",
        aliases: &["dpadup"],
        label: "D-pad Up (Phone)",
        about: "D-pad Up: phone / menu up.",
        default_text: "Up",
    },
    ControlMeta {
        key: "dpad_down",
        aliases: &["dpaddown"],
        label: "D-pad Down",
        about: "D-pad Down: character switch / menu down.",
        default_text: "Down",
    },
    ControlMeta {
        key: "dpad_left",
        aliases: &["dpadleft"],
        label: "D-pad Left",
        about: "D-pad Left: context action / menu left.",
        default_text: "Left",
    },
    ControlMeta {
        key: "dpad_right",
        aliases: &["dpadright"],
        label: "D-pad Right",
        about: "D-pad Right: interact / menu right.",
        default_text: "Right",
    },
    ControlMeta {
        key: "shoot_key",
        aliases: &["rt"],
        label: "Shoot fallback (RT)",
        about: "Keyboard fallback for Right Trigger (LMB always fires/accelerates).",
        default_text: "X",
    },
    ControlMeta {
        key: "aim_key",
        aliases: &["lt"],
        label: "Aim fallback (LT)",
        about: "Keyboard fallback for Left Trigger (RMB always aims/brakes).",
        default_text: "Z",
    },
    ControlMeta {
        key: "handbrake",
        aliases: &[],
        label: "Driving handbrake (A)",
        about: "Vehicle handbrake when keyboard_driving=1 (yields to X in Cinematic Camera for Auto Drive).",
        default_text: "Space",
    },
    ControlMeta {
        key: "drive_cruise",
        aliases: &[],
        label: "Cruise speed (hold)",
        about: "Hold while driving with Keyboard driving on to limit throttle and steering to a smooth cruising speed.",
        default_text: "Ctrl",
    },
    ControlMeta {
        key: "right_stick_mouse",
        aliases: &["rightstickmouse"],
        label: "Mouse -> Right stick",
        about: "Hold under LARP_MOUSE_CAMERA=direct to steer the 360-degree Right Stick with mouse (minigames).",
        default_text: "Alt",
    },
    ControlMeta {
        key: "rs_up",
        aliases: &[],
        label: "Right stick up",
        about: "Digital Right Stick up (radio wheel, weapon wheel, minigames).",
        default_text: "I",
    },
    ControlMeta {
        key: "rs_left",
        aliases: &[],
        label: "Right stick left",
        about: "Digital Right Stick left (radio wheel, weapon wheel, minigames).",
        default_text: "J",
    },
    ControlMeta {
        key: "rs_down",
        aliases: &[],
        label: "Right stick down",
        about: "Digital Right Stick down (radio wheel, weapon wheel, minigames).",
        default_text: "K",
    },
    ControlMeta {
        key: "rs_right",
        aliases: &[],
        label: "Right stick right",
        about: "Digital Right Stick right (radio wheel, weapon wheel, minigames).",
        default_text: "L",
    },
    ControlMeta {
        key: "walk",
        aliases: &[],
        label: "Walk (hold)",
        about: "Hold to walk slowly: the left stick is shortened to walk_scale (LARP_WALK_SCALE, 0.4). Unbound unless set here or by LARP_WALK_KEY.",
        default_text: "none",
    },
    ControlMeta {
        key: "horn",
        aliases: &[],
        label: "Horn (in vehicle)",
        about: "Hold to sound the horn while driving (presses LS; needs keyboard_driving). Replaces that key's on-foot action in a vehicle. Unbound by default.",
        default_text: "none",
    },
    ControlMeta {
        key: "radio_wheel",
        aliases: &[],
        label: "Radio / vehicle menu (in vehicle)",
        about: "While driving (keyboard_driving): D-pad Left, which is radio on foot and the indicator / vehicle menu at the wheel. Replaces that key's on-foot action in a vehicle. Unbound by default.",
        default_text: "none",
    },
    ControlMeta {
        key: "headlights",
        aliases: &[],
        label: "Headlights (in vehicle)",
        about: "While driving (keyboard_driving): toggles headlights (presses B; also duck if held). Replaces that key's on-foot action in a vehicle. Unbound by default.",
        default_text: "none",
    },
    ControlMeta {
        key: "left_stick_drag",
        aliases: &[],
        label: "Puzzle drag: left stick (hold)",
        about: "For left-stick puzzles, hold the binding and move the mouse. Releasing it centers the stick. Classic PC uses Mouse4.",
        default_text: "none",
    },
    ControlMeta {
        key: "right_stick_drag",
        aliases: &[],
        label: "Puzzle drag: right stick (R icon)",
        about: "When a puzzle shows the R stick icon, hold R or Mouse5 and move the mouse. Releasing it centers the stick. The binding can be changed here.",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_throttle_up",
        aliases: &[],
        label: "Aircraft: throttle up / climb",
        about: "Pilot seat only: plane throttle, helicopter climb (Right Trigger). Replaces the key's normal action while flying. Unbound by default (Classic PC profile: Num+).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_throttle_down",
        aliases: &[],
        label: "Aircraft: throttle down / descend",
        about: "Pilot seat only: plane brake / reverse, helicopter descend (Left Trigger). Unbound by default (Classic PC profile: Num-).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_yaw_left",
        aliases: &[],
        label: "Aircraft: yaw left (X)",
        about: "Pilot seat only: yaw / rudder left (sends X, the game's aircraft scheme). Unbound by default (Classic PC profile: Q, Num7).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_yaw_right",
        aliases: &[],
        label: "Aircraft: yaw right (B)",
        about: "Pilot seat only: yaw / rudder right (sends B, the game's aircraft scheme). Unbound by default (Classic PC profile: E, Num9).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_pitch_down",
        aliases: &[],
        label: "Aircraft: pitch forward (nose down)",
        about: "Pilot seat only: left stick forward. Unbound by default (Classic PC profile: W, Num8).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_pitch_up",
        aliases: &[],
        label: "Aircraft: pitch back (nose up)",
        about: "Pilot seat only: left stick back (lift off / climb). Unbound by default (Classic PC profile: S, Num5).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_roll_left",
        aliases: &[],
        label: "Aircraft: roll left",
        about: "Pilot seat only: left stick left. Unbound by default (Classic PC profile: A, Num4).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_roll_right",
        aliases: &[],
        label: "Aircraft: roll right",
        about: "Pilot seat only: left stick right. Unbound by default (Classic PC profile: D, Num6).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_fire",
        aliases: &[],
        label: "Aircraft: fire (RB)",
        about: "Pilot seat only: fire the aircraft's weapons (sends RB, the game's aircraft scheme). Unbound by default (Classic PC profile: Space, Num0).",
        default_text: "none",
    },
    ControlMeta {
        key: "flight_gear",
        aliases: &[],
        label: "Aircraft: landing gear (L3)",
        about: "Pilot seat only: landing gear (sends Left Stick click). Unbound by default (Classic PC profile: G).",
        default_text: "none",
    },
];

/// The keys that fly an aircraft from the pilot's seat (`flight_*`,
/// `flight_gear` in `controls.ini`). All unbound by default (the Modern PC
/// profile): mouse & keyboard then flies as before, through the on-foot keys.
#[derive(Clone, Debug, Default, PartialEq)]
struct FlightBinds {
    throttle_up: Vec<u8>,
    throttle_down: Vec<u8>,
    yaw_left: Vec<u8>,
    yaw_right: Vec<u8>,
    pitch_down: Vec<u8>,
    pitch_up: Vec<u8>,
    roll_left: Vec<u8>,
    roll_right: Vec<u8>,
    fire: Vec<u8>,
    gear: Vec<u8>,
}

impl FlightBinds {
    fn all(&self) -> impl Iterator<Item = u8> + '_ {
        [
            &self.throttle_up,
            &self.throttle_down,
            &self.yaw_left,
            &self.yaw_right,
            &self.pitch_down,
            &self.pitch_up,
            &self.roll_left,
            &self.roll_right,
            &self.fire,
            &self.gear,
        ]
        .into_iter()
        .flatten()
        .copied()
    }

    /// Any flight key is bound: only then is the pilot's seat read and flown.
    fn any(&self) -> bool {
        self.all().next().is_some()
    }

    fn claims(&self, vk: u8) -> bool {
        self.all().any(|k| k == vk)
    }
}

const MB_LEFT: u32 = 1 << 0;
const MB_RIGHT: u32 = 1 << 1;
const MB_MIDDLE: u32 = 1 << 2;
const MB_X1: u32 = 1 << 3;
const MB_X2: u32 = 1 << 4;

#[derive(Clone, Debug, PartialEq)]
struct Bindings {
    // Map of virtual key code -> button bit
    buttons: Vec<(u8, u32)>,
    /// Keys or side mouse buttons that press LS + RS simultaneously (Focus / Special).
    focus_vks: Vec<u8>,
    /// Keys bound to direct map toggle (default M).
    map_vks: Vec<u8>,
    left_trigger_vk: u8,
    right_trigger_vk: u8,
    move_up: Vec<u8>,
    move_down: Vec<u8>,
    move_left: Vec<u8>,
    move_right: Vec<u8>,
    /// Vehicle handbrake key when `keyboard_driving = 1` (default Space -> Xbox A,
    /// yielding back to Xbox X in Cinematic Camera so holding Space enables Auto Drive).
    handbrake_vk: u8,
    cruise_vks: Vec<u8>,
    rs_up: Vec<u8>,
    rs_left: Vec<u8>,
    rs_down: Vec<u8>,
    rs_right: Vec<u8>,
    /// Modifier held under `LARP_MOUSE_CAMERA=direct` to steer the analog Right Stick
    /// with the mouse (carjacking, lockpicking, fishing; default Alt).
    right_stick_mouse_vk: u8,
    /// Held: walk (the left stick shortened to `walk_scale`). None unless
    /// `walk` in controls.ini or `LARP_WALK_KEY` names keys.
    walk_vks: Vec<u8>,
    /// Held while driving (`keyboard_driving`): sounds the horn (presses LS). None by default.
    horn_vks: Vec<u8>,
    /// Held while driving: radio / vehicle menu (presses D-pad Left). None by default.
    radio_vks: Vec<u8>,
    /// Held while driving: headlights (presses B). None by default.
    headlights_vks: Vec<u8>,
    /// Held: the mouse places the left / right stick (puzzle drag). None by default.
    left_drag_vks: Vec<u8>,
    right_drag_vks: Vec<u8>,
    /// Pilot-seat keys. None by default.
    flight: FlightBinds,
}

fn parse_vk(name: &str) -> Option<u8> {
    let s = name.trim().to_ascii_uppercase();
    if s.len() == 1 {
        let b = s.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            return Some(b);
        }
    }
    if let Some(hex) = s.strip_prefix("0X") {
        if let Ok(v) = u8::from_str_radix(hex, 16) {
            return Some(v);
        }
    }
    match s.as_str() {
        "MOUSE1" | "LMB" | "LEFTMOUSE" => Some(0x01),
        "MOUSE2" | "RMB" | "RIGHTMOUSE" => Some(0x02),
        "MOUSE3" | "MMB" => Some(0x04),
        "MOUSE4" | "XBUTTON1" => Some(0x05),
        "MOUSE5" | "XBUTTON2" => Some(0x06),
        "SPACE" | "SPACEBAR" => Some(0x20),
        "SHIFT" => Some(0x10),
        "LSHIFT" | "LEFT_SHIFT" | "LEFTSHIFT" => Some(0xA0),
        "RSHIFT" | "RIGHT_SHIFT" | "RIGHTSHIFT" => Some(0xA1),
        "CTRL" | "CONTROL" => Some(0x11),
        "LCTRL" | "LCONTROL" | "LEFT_CTRL" | "LEFTCTRL" => Some(0xA2),
        "RCTRL" | "RCONTROL" | "RIGHT_CTRL" | "RIGHTCTRL" => Some(0xA3),
        "ALT" | "MENU" => Some(0x12),
        "LALT" | "LMENU" | "LEFT_ALT" | "LEFTALT" => Some(0xA4),
        "RALT" | "RMENU" | "RIGHT_ALT" | "RIGHTALT" => Some(0xA5),
        "TAB" => Some(0x09),
        "ENTER" | "RETURN" => Some(0x0D),
        "ESC" | "ESCAPE" => Some(0x1B),
        "BACKSPACE" | "BACK" => Some(0x08),
        "UP" | "ARROW_UP" => Some(0x26),
        "DOWN" | "ARROW_DOWN" => Some(0x28),
        "LEFT" | "ARROW_LEFT" => Some(0x25),
        "RIGHT" | "ARROW_RIGHT" => Some(0x27),
        "CAPSLOCK" | "CAPS" => Some(0x14),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PGUP" => Some(0x21),
        "PAGEDOWN" | "PGDN" => Some(0x22),
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "NUM0" | "NUMPAD0" => Some(0x60),
        "NUM1" | "NUMPAD1" => Some(0x61),
        "NUM2" | "NUMPAD2" => Some(0x62),
        "NUM3" | "NUMPAD3" => Some(0x63),
        "NUM4" | "NUMPAD4" => Some(0x64),
        "NUM5" | "NUMPAD5" => Some(0x65),
        "NUM6" | "NUMPAD6" => Some(0x66),
        "NUM7" | "NUMPAD7" => Some(0x67),
        "NUM8" | "NUMPAD8" => Some(0x68),
        "NUM9" | "NUMPAD9" => Some(0x69),
        "NUMMULTIPLY" | "NUMPADMULTIPLY" | "NUM*" => Some(0x6A),
        "NUMADD" | "NUMPADADD" | "NUMPLUS" | "NUM+" => Some(0x6B),
        "NUMSUBTRACT" | "NUMPADSUBTRACT" | "NUMMINUS" | "NUM-" => Some(0x6D),
        "NUMDECIMAL" | "NUMPADDECIMAL" | "NUM." => Some(0x6E),
        "NUMDIVIDE" | "NUMPADDIVIDE" | "NUM/" => Some(0x6F),
        "MINUS" | "-" => Some(0xBD),
        "EQUALS" | "PLUS" | "=" => Some(0xBB),
        "COMMA" | "," => Some(0xBC),
        "PERIOD" | "DOT" | "." => Some(0xBE),
        "SLASH" | "/" => Some(0xBF),
        "SEMICOLON" | ";" => Some(0xBA),
        "LBRACKET" | "[" => Some(0xDB),
        "RBRACKET" | "]" => Some(0xDD),
        "BACKSLASH" | "\\" => Some(0xDC),
        "GRAVE" | "TILDE" | "`" => Some(0xC0),
        "QUOTE" | "'" => Some(0xDE),
        _ => None,
    }
}

fn vk_name(vk: u8) -> String {
    if vk.is_ascii_uppercase() || vk.is_ascii_digit() {
        return (vk as char).to_string();
    }
    match vk {
        0x01 => "Mouse1".to_owned(),
        0x02 => "Mouse2".to_owned(),
        0x04 => "Mouse3".to_owned(),
        0x05 => "Mouse4".to_owned(),
        0x06 => "Mouse5".to_owned(),
        0x20 => "Space".to_owned(),
        0x10 => "Shift".to_owned(),
        0xA0 => "LShift".to_owned(),
        0xA1 => "RShift".to_owned(),
        0x11 => "Ctrl".to_owned(),
        0xA2 => "LCtrl".to_owned(),
        0xA3 => "RCtrl".to_owned(),
        0x12 => "Alt".to_owned(),
        0xA4 => "LAlt".to_owned(),
        0xA5 => "RAlt".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x1B => "Esc".to_owned(),
        0x08 => "Backspace".to_owned(),
        0x26 => "Up".to_owned(),
        0x28 => "Down".to_owned(),
        0x25 => "Left".to_owned(),
        0x27 => "Right".to_owned(),
        0x14 => "CapsLock".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        0x24 => "Home".to_owned(),
        0x23 => "End".to_owned(),
        0x21 => "PageUp".to_owned(),
        0x22 => "PageDown".to_owned(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x6A => "NumMultiply".to_owned(),
        0x6B => "NumAdd".to_owned(),
        0x6D => "NumSubtract".to_owned(),
        0x6E => "NumDecimal".to_owned(),
        0x6F => "NumDivide".to_owned(),
        0xBD => "Minus".to_owned(),
        0xBB => "Equals".to_owned(),
        0xBC => "Comma".to_owned(),
        0xBE => "Period".to_owned(),
        0xBF => "Slash".to_owned(),
        0xBA => "Semicolon".to_owned(),
        0xDB => "LBracket".to_owned(),
        0xDD => "RBracket".to_owned(),
        0xDC => "Backslash".to_owned(),
        0xC0 => "Grave".to_owned(),
        0xDE => "Quote".to_owned(),
        other => format!("0x{other:02X}"),
    }
}

fn normalize_rebind_vk(vk: u8) -> u8 {
    match vk {
        0xA0 | 0xA1 => 0x10, // LShift / RShift -> Shift
        0xA2 | 0xA3 => 0x11, // LCtrl / RCtrl -> Ctrl
        0xA4 | 0xA5 => 0x12, // LAlt / RAlt -> Alt
        other => other,
    }
}

struct IniLine<'a> {
    raw: &'a str,
    name: &'a str,
    value: &'a str,
    on_foot: bool,
}

impl<'a> IniLine<'a> {
    // The on-foot section uses action names from the Default pad layout.
    // F10 and older files address those same bindings by their historical names.
    fn key(&self) -> &'a str {
        const ACTIONS: &[(&str, &str)] = &[
            ("sprint", "crouch"), ("jump", "sprint"), ("crouch", "reload"),
            ("reload", "context_reload"), ("melee", "jump"), ("confirm", "foot_confirm"),
        ];
        if self.on_foot {
            for &(action, key) in ACTIONS {
                if self.name.eq_ignore_ascii_case(action) { return key; }
            }
        }
        self.name
    }
}

fn ini_lines(text: &str) -> impl Iterator<Item = IniLine<'_>> {
    let mut on_foot = false;
    text.trim_start_matches('\u{FEFF}').lines().map(move |raw| {
        let code = raw.split([';', '#']).next().unwrap_or("").trim();
        let (name, value) = if code.starts_with('[') {
            on_foot = code.eq_ignore_ascii_case("[on_foot]");
            ("", "")
        } else {
            code.split_once('=').unwrap_or(("", ""))
        };
        IniLine { raw, name: name.trim(), value: value.trim(), on_foot }
    })
}

pub(crate) fn parse_ini_text(text: &str) -> HashMap<String, String> {
    let mut custom = HashMap::new();
    for line in ini_lines(text) {
        if !line.name.is_empty() && !line.value.is_empty() {
            custom.insert(line.key().to_ascii_lowercase(), line.value.to_owned());
        }
    }
    custom
}

/// The text of the `controls.ini` at `path`, or none when it cannot be read:
/// UTF-16 by its byte order mark (LE or BE), else UTF-8 with any byte that
/// is not (a code page's accented letter in a comment) replaced. The keys
/// and values are ASCII, so no binding is lost to the encoding.
fn read_controls(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|bytes| decode_controls(&bytes))
}

/// A `controls.ini`'s bytes as text, as [`read_controls`] decodes them.
pub(crate) fn decode_controls(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words = rest.chunks_exact(2).map(|c| word([c[0], c[1]]));
        char::decode_utf16(words)
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect()
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

fn key_held(keys: &[KeyState], vk: u8) -> bool {
    // `gameinput::host::keys()` intentionally omits generic VK_SHIFT/CONTROL/MENU
    // (0x10..=0x12) and reports left/right virtual keys (0xA0..=0xA5) instead.
    match vk {
        0x10 => keys.iter().any(|k| matches!(k.virtual_key, 0x10 | 0xA0 | 0xA1)),
        0x11 => keys.iter().any(|k| matches!(k.virtual_key, 0x11 | 0xA2 | 0xA3)),
        0x12 => keys.iter().any(|k| matches!(k.virtual_key, 0x12 | 0xA4 | 0xA5)),
        _ => keys.iter().any(|k| k.virtual_key == vk),
    }
}

struct LiveStore {
    path: PathBuf,
    raw_text: String,
    entries: HashMap<String, String>,
    bindings: Arc<Bindings>,
    sens: f32,
    invert_y: bool,
    wheel_invert: bool,
    vehicle_auto_center: AutoCenterMode,
    keyboard_driving: bool,
    enabled: bool,
    profile: Profile,
}

/// The places a `controls.ini` is looked for, in order: `searched` (the
/// environment's, the Larp folder's, the folder of `larp.exe`, the working
/// folder), then the folder of the title's `settings.ini` (its data folder,
/// by `LARP_DATA_DIR` or in the user's folder), each place once (the folder
/// of `larp.exe` is often the working folder).
/// The first of `candidates` that can be read, with its text (an empty
/// file counts: it is the user's, and says "no custom keys"); and the
/// places tried, in order, up to and with it.
fn first_controls(candidates: &[PathBuf]) -> (Option<(PathBuf, String)>, Vec<String>) {
    let mut tried = Vec::new();
    for path in candidates {
        tried.push(path.display().to_string());
        if let Some(text) = read_controls(path) {
            return (Some((path.clone(), text)), tried);
        }
    }
    (None, tried)
}

fn search_paths(settings: &std::path::Path) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(explicit) = std::env::var("LARP_CONTROLS_INI") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(root) = exe.parent().and_then(|p| p.parent()) {
            candidates.push(root.join("controls.ini"));
            candidates.push(root.join("data").join("7952987A").join("controls.ini"));
        }
        if let Some(bin) = exe.parent() {
            candidates.push(bin.join("controls.ini"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("controls.ini"));
    }
    controls_candidates(candidates, settings)
}

/// Use the live INI reader and profile inference, without installing hooks or writing the normalized file.
pub fn controls_preview(settings: &std::path::Path) -> String {
    let (found, _) = first_controls(&search_paths(settings));
    let (path, text) = found.unwrap_or_default();
    let mut output = preview_text(text);
    output.push_str(&format!("file={}\n", path.display()));
    output
}

fn preview_text(mut raw: String) -> String {
    let mut entries = parse_ini_text(&raw);
    let profile = load_profile(&mut raw, &mut entries);
    let b = build_bindings(&entries);
    let mut output = format!("sticks-v1={}\n", profile.as_str());
    let line = |name: &str, keys: &[u8]| -> String {
        let values: Vec<_> = keys.iter().filter(|k| **k != 0).map(|&k| format!("{}:{}", k, vk_name(k))).collect();
        format!("{}={}\n", name, values.join("|"))
    };
    // For the launcher's controls page: each pad button's keys as the game's own evaluator
    // presses them, on foot and at the wheel, and the keys pressed outside the buttons.
    let driving = match entries.get("keyboard_driving") {
        Some(v) => v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on"),
        None => match std::env::var("LARP_KEYBOARD_DRIVING") {
            Ok(v) => v.trim() == "1",
            Err(_) => profile == Profile::Classic,
        },
    };
    let mut pads = String::new();
    for (place, at_wheel) in [("foot", false), ("car", true)] {
        for (name, keys) in preview_pads(&b, at_wheel) {
            pads.push_str(&line(&format!("{place}.{name}"), &keys));
        }
    }
    let pads_of = bound_keys_of(&b);
    let pad = |c: larp_core::pad::PadControl| pads_of.iter().find(|(k, _)| *k == c).map(|(_, v)| v.clone()).unwrap_or_default();
    pads.push_str(&line("lt", &pad(larp_core::pad::PadControl::LeftTrigger)));
    pads.push_str(&line("rt", &pad(larp_core::pad::PadControl::RightTrigger)));
    for (name, keys) in [
        ("focus", &b.focus_vks), ("map", &b.map_vks), ("cruise", &b.cruise_vks),
        ("fly.throttle_up", &b.flight.throttle_up), ("fly.throttle_down", &b.flight.throttle_down),
        ("fly.yaw_left", &b.flight.yaw_left), ("fly.yaw_right", &b.flight.yaw_right),
        ("fly.pitch_down", &b.flight.pitch_down), ("fly.pitch_up", &b.flight.pitch_up),
        ("fly.roll_left", &b.flight.roll_left), ("fly.roll_right", &b.flight.roll_right),
        ("fly.fire", &b.flight.fire), ("fly.gear", &b.flight.gear),
    ] {
        pads.push_str(&line(name, keys));
    }
    pads.push_str(&format!("driving={}\n", u8::from(driving)));
    for (name, keys) in [
        ("up", b.move_up), ("left", b.move_left), ("down", b.move_down), ("right", b.move_right),
        ("rs_up", b.rs_up), ("rs_left", b.rs_left), ("rs_down", b.rs_down), ("rs_right", b.rs_right),
        ("walk", b.walk_vks), ("left_drag", b.left_drag_vks), ("right_drag", b.right_drag_vks),
        ("mouse", vec![b.right_stick_mouse_vk]),
    ] {
        let values: Vec<_> = keys.into_iter().filter(|k| *k != 0)
            .map(|k| format!("{}:{}", k, vk_name(k))).collect();
        output.push_str(&format!("{}={}\n", name, values.join("|")));
    }
    output.push_str(&pads);
    output
}

/// The keys that press each pad button, by `eval_buttons` (the game's own), on foot or at
/// the wheel (`driving`). Focus (LS + RS together) is left out: `focus` lists it. A left and a
/// right Shift, Ctrl or Alt are one key.
fn preview_pads(b: &Bindings, driving: bool) -> Vec<(&'static str, Vec<u8>)> {
    const BUTTONS: [(&str, u32); 14] = [
        ("a", A), ("b", B), ("x", X), ("y", Y), ("lb", LEFT_SHOULDER), ("rb", RIGHT_SHOULDER),
        ("ls", LEFT_STICK), ("rs", RIGHT_STICK), ("up", UP), ("down", DOWN), ("left", LEFT),
        ("right", RIGHT), ("menu", MENU), ("view", VIEW),
    ];
    let plain = Bindings { focus_vks: Vec::new(), ..b.clone() };
    let mut out: Vec<(&'static str, Vec<u8>)> = BUTTONS.iter().map(|&(n, _)| (n, Vec::new())).collect();
    // The host reports left and right modifiers, never the generic 0x10..=0x12.
    for vk in (1..=255u8).filter(|v| !(0x10..=0x12).contains(v)) {
        let (keys, mb) = match vk {
            0x01 => (Vec::new(), MB_LEFT),
            0x02 => (Vec::new(), MB_RIGHT),
            0x04 => (Vec::new(), MB_MIDDLE),
            0x05 => (Vec::new(), MB_X1),
            0x06 => (Vec::new(), MB_X2),
            _ => (vec![KeyState { virtual_key: vk, ..Default::default() }], 0),
        };
        let bits = eval_buttons(&plain, &keys, mb, driving, false, false);
        for (i, &(_, bit)) in BUTTONS.iter().enumerate() {
            if bits & bit != 0 {
                out[i].1.push(vk);
            }
        }
    }
    for (_, keys) in &mut out {
        for (l, r, both) in [(0xA0, 0xA1, 0x10), (0xA2, 0xA3, 0x11), (0xA4, 0xA5, 0x12)] {
            if let (Some(i), Some(j)) = (keys.iter().position(|&k| k == l), keys.iter().position(|&k| k == r)) {
                keys[i] = both;
                keys.remove(j);
            }
        }
    }
    out
}

fn controls_candidates(mut searched: Vec<PathBuf>, settings: &std::path::Path) -> Vec<PathBuf> {
    if let Some(dir) = settings.parent().filter(|d| !d.as_os_str().is_empty()) {
        searched.push(dir.join("controls.ini"));
    }
    let mut seen = std::collections::HashSet::new();
    searched.retain(|p| seen.insert(place_key(p)));
    searched
}

/// What makes two candidate paths one place on Windows: its paths ignore
/// case and take either slash, so `C:\Games\Larp` and `c:/games/larp` name
/// the same folder.
fn place_key(path: &std::path::Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn default_controls_save_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("LARP_CONTROLS_INI") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            if bin
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
                && let Some(root) = bin.parent()
            {
                return root.join("controls.ini");
            }
            return bin.join("controls.ini");
        }
    }
    PathBuf::from("controls.ini")
}

/// The walk keys: `walk` in controls.ini, else `LARP_WALK_KEY`, else none.
fn walk_keys(custom: &HashMap<String, String>) -> Vec<u8> {
    let raw = custom
        .get("walk")
        .cloned()
        .or_else(|| std::env::var("LARP_WALK_KEY").ok())
        .unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("unbound")
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for part in trimmed.split(',') {
        if let Some(vk) = parse_vk(part.trim())
            && !out.contains(&vk)
        {
            out.push(vk);
        }
    }
    out
}

fn key_list(custom: &HashMap<String, String>, names: &[&str], default: u8) -> Vec<u8> {
    for &name in names {
        if let Some(raw) = custom.get(name) {
            let trimmed = raw.trim();
            if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("unbound") {
                return Vec::new();
            }
            let mut parsed = Vec::new();
            for part in trimmed.split(',') {
                if let Some(vk) = parse_vk(part.trim())
                    && !parsed.contains(&vk)
                {
                    parsed.push(vk);
                }
            }
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    vec![default]
}

fn build_bindings(custom: &HashMap<String, String>) -> Bindings {
    let key_for = |names: &[&str], default: u8| -> Vec<u8> {
        for &name in names {
            if let Some(raw) = custom.get(name) {
                let trimmed = raw.trim();
                if trimmed.eq_ignore_ascii_case("none")
                    || trimmed.eq_ignore_ascii_case("unbound")
                {
                    return Vec::new();
                }
                let parsed: Vec<u8> = trimmed
                    .split(',')
                    .filter_map(|part| parse_vk(part.trim()))
                    .collect();
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        vec![default]
    };

    // Supports both larp controls.ini names (sprint, jump, enter_vehicle, ...)
    // and Darner bindings.ini names (A, X, Y, B, LB, RB, LS, RS, Menu, View, DpadUp, MoveUp, ...),
    // including comma-separated multi-key binds (e.g. `A = Shift, Enter`).
    let mut buttons: Vec<(u8, u32)> = Vec::new();
    let mut push_bind = |names: &[&str], default: u8, bit: u32| {
        for vk in key_for(names, default) {
            buttons.push((vk, bit));
        }
    };
    push_bind(&["menu", "start"], 0x1B, MENU);
    push_bind(&["pause"], b'P', MENU);
    push_bind(&["view", "back", "select"], b'V', VIEW);
    push_bind(&["map"], b'M', MENU);
    // The action layout puts confirm first in A prompts (including IIS).
    let action_confirm = custom.contains_key("foot_confirm");
    if action_confirm {
        push_bind(&["foot_confirm"], 0x0D, A);
    }
    push_bind(&["a", "sprint"], 0x10, A);
    if !action_confirm {
        push_bind(&["confirm"], 0x0D, A);
    }
    push_bind(&["x", "jump"], 0x20, X);
    push_bind(&["b", "reload"], b'R', B);
    if custom.contains_key("context_reload") {
        push_bind(&["context_reload"], b'R', B);
    }
    push_bind(&["cancel"], 0x08, B);
    push_bind(&["y", "enter_vehicle"], b'F', Y);
    push_bind(&["interact"], b'E', RIGHT);
    push_bind(&["lb", "weapon_wheel"], 0x09, LEFT_SHOULDER);
    push_bind(&["rb", "cover"], b'Q', RIGHT_SHOULDER);
    push_bind(&["ls", "crouch"], 0x11, LEFT_STICK);
    push_bind(&["rs", "look_behind"], b'C', RIGHT_STICK);
    push_bind(&["dpadup", "dpad_up"], 0x26, UP);
    push_bind(&["dpaddown", "dpad_down"], 0x28, DOWN);
    push_bind(&["dpadleft", "dpad_left"], 0x25, LEFT);
    push_bind(&["dpadright", "dpad_right"], 0x27, RIGHT);
    // `melee`: more keys for X beside jump's, none by default.
    for vk in key_for(&["melee"], 0) {
        if vk != 0 {
            buttons.push((vk, X));
        }
    }
    buttons.push((b'1', UP));
    buttons.push((b'2', DOWN));
    buttons.push((b'3', LEFT));
    buttons.push((b'4', RIGHT));

    let single_key = |names: &[&str], default: u8| -> u8 {
        for &name in names {
            if let Some(raw) = custom.get(name) {
                let trimmed = raw.trim();
                if trimmed.eq_ignore_ascii_case("none")
                    || trimmed.eq_ignore_ascii_case("unbound")
                {
                    return 0;
                }
                if let Some(vk) = trimmed.split(',').find_map(|part| parse_vk(part.trim())) {
                    return vk;
                }
            }
        }
        default
    };

    // Keys that are unbound unless the file names them.
    let optional_keys = |names: &[&str]| -> Vec<u8> {
        key_for(names, 0).into_iter().filter(|&vk| vk != 0).collect()
    };

    Bindings {
        buttons,
        focus_vks: key_for(&["focus"], 0x14),
        map_vks: key_for(&["map"], b'M'),
        left_trigger_vk: single_key(&["lt", "aim_key"], b'Z'),
        right_trigger_vk: single_key(&["rt", "shoot_key"], b'X'),
        move_up: key_list(custom, &["moveup", "move_up"], b'W'),
        move_down: key_list(custom, &["movedown", "move_down"], b'S'),
        move_left: key_list(custom, &["moveleft", "move_left"], b'A'),
        move_right: key_list(custom, &["moveright", "move_right"], b'D'),
        cruise_vks: key_list(custom, &["drive_cruise"], 0x11),
        rs_up: key_list(custom, &["rs_up"], b'I'),
        rs_left: key_list(custom, &["rs_left"], b'J'),
        rs_down: key_list(custom, &["rs_down"], b'K'),
        rs_right: key_list(custom, &["rs_right"], b'L'),
        handbrake_vk: single_key(&["handbrake"], 0x20),
        right_stick_mouse_vk: single_key(&["rightstickmouse", "right_stick_mouse"], 0x12),
        walk_vks: walk_keys(custom),
        horn_vks: optional_keys(&["horn"]),
        radio_vks: optional_keys(&["radio_wheel"]),
        headlights_vks: optional_keys(&["headlights"]),
        left_drag_vks: optional_keys(&["left_stick_drag"]),
        right_drag_vks: optional_keys(&["right_stick_drag"]),
        flight: FlightBinds {
            throttle_up: optional_keys(&["flight_throttle_up", "flightthrottleup"]),
            throttle_down: optional_keys(&["flight_throttle_down", "flightthrottledown"]),
            yaw_left: optional_keys(&["flight_yaw_left", "flightyawleft"]),
            yaw_right: optional_keys(&["flight_yaw_right", "flightyawright"]),
            pitch_down: optional_keys(&["flight_pitch_down", "flightpitchdown"]),
            pitch_up: optional_keys(&["flight_pitch_up", "flightpitchup"]),
            roll_left: optional_keys(&["flight_roll_left", "flightrollleft"]),
            roll_right: optional_keys(&["flight_roll_right", "flightrollright"]),
            fire: optional_keys(&["flight_fire", "flightfire"]),
            gear: optional_keys(&["flight_gear", "flightgear"]),
        },
    }
}

/// Updates `key = value` inside an INI text in place while preserving comments,
/// sections, and unrelated lines. Removes duplicate `aliases` so old alias keys
/// cannot shadow a newly edited value.
fn upsert_ini_key(text: &str, key: &str, aliases: &[&str], value: &str) -> String {
    let matches_target = |k: &str| -> bool {
        k.eq_ignore_ascii_case(key) || aliases.iter().any(|a| k.eq_ignore_ascii_case(a))
    };
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out_lines: Vec<String> = Vec::new();
    let mut replaced = false;
    let mut on_foot = false;
    for line in ini_lines(text) {
        on_foot = line.on_foot;
        if matches_target(line.key()) {
            if !replaced {
                let name = if on_foot { line.name } else { key };
                out_lines.push(format!("{name} = {value}"));
                replaced = true;
            }
            continue;
        }
        out_lines.push(line.raw.to_owned());
    }
    if !replaced {
        if out_lines.is_empty() {
            out_lines.push("# Mouse & Keyboard controls for larp (editable live via F10 -> Controls)".to_owned());
        }
        if on_foot { out_lines.push("[controls]".to_owned()); }
        out_lines.push(format!("{key} = {value}"));
    }
    let mut joined = out_lines.join(eol);
    joined.push_str(eol);
    joined
}

fn save_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("ini.new");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn sync_atomics(s: &LiveStore) {
    SENS_BITS.store(s.sens.to_bits(), Ordering::Relaxed);
    INVERT_Y.store(s.invert_y, Ordering::Relaxed);
    WHEEL_INVERT.store(s.wheel_invert, Ordering::Relaxed);
    VEHICLE_AUTO_CENTER_MODE.store(s.vehicle_auto_center as u8, Ordering::Relaxed);
    crate::vehicle::set_auto_center_mode(s.vehicle_auto_center);
    KEYBOARD_DRIVING.store(s.keyboard_driving, Ordering::Relaxed);
    let _ = crate::vehicle::set_keyboard_driving(s.keyboard_driving);
    MNK_LIVE_ENABLED.store(s.enabled, Ordering::Relaxed);
    CONFIG_REV.fetch_add(1, Ordering::Release);
    STORE_INIT.store(true, Ordering::Release);
}

fn store() -> &'static Mutex<LiveStore> {
    static STORE: OnceLock<Mutex<LiveStore>> = OnceLock::new();
    STORE.get_or_init(|| {
        let mut sens = std::env::var("LARP_MOUSE_SENS")
            .or_else(|_| std::env::var("DARNER_MOUSE_SENS"))
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.05)
            .unwrap_or(1.0);
        let mut invert_y = std::env::var("LARP_MOUSE_INVERT_Y")
            .or_else(|_| std::env::var("DARNER_MOUSE_INVERT_Y"))
            .is_ok_and(|v| v.trim() == "1");
        let mut wheel_inv = std::env::var("LARP_WHEEL_SCROLL_INVERT")
            .or_else(|_| std::env::var("DARNER_WHEEL_SCROLL_INVERT"))
            .is_ok_and(|v| v.trim() == "1");
        let mut auto_center = std::env::var("LARP_VEHICLE_AUTO_CENTER")
            .or_else(|_| std::env::var("DARNER_VEHICLE_AUTO_CENTER"))
            .ok()
            .and_then(|v| AutoCenterMode::parse(&v))
            .unwrap_or(AutoCenterMode::On);
        let mut enabled = controls_mode() != ControlsMode::Pad;

        let mut custom: HashMap<String, String> = HashMap::new();
        let mut raw_text = String::new();
        let mut loaded_path: Option<PathBuf> = None;
        let candidates = search_paths(&crate::runtime::title().settings_file());
        let (found, tried) = first_controls(&candidates);
        if let Some((path, text)) = found {
            custom = parse_ini_text(&text);
            raw_text = text;
            tracing::info!(
                path = %path.display(),
                entries = custom.len(),
                "loaded custom controls.ini"
            );
            loaded_path = Some(path);
        }
        if loaded_path.is_none() {
            tracing::warn!(
                searched = %tried.join("; "),
                "no controls.ini found (default keybinds in use). To customise keys, copy controls.example.ini to controls.ini in your Larp folder (next to options.ini), or set LARP_CONTROLS_INI to its full path"
            );
        }

        if let Some(v) = custom
            .get("sensitivity")
            .or_else(|| custom.get("mouse_sensitivity"))
            .and_then(|s| s.parse::<f32>().ok())
        {
            if v.is_finite() && v >= 0.01 {
                sens = v;
            }
        }
        if let Some(v) = custom.get("invert_y") {
            invert_y = v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on");
        }
        if let Some(v) = custom.get("wheel_invert") {
            wheel_inv = v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on");
        }
        if let Some(v) = custom.get("vehicle_auto_center")
            && let Some(mode) = AutoCenterMode::parse(v)
        {
            auto_center = mode;
        }
        if controls_mode() == ControlsMode::Auto
            && let Some(v) = custom.get("enabled")
        {
            enabled = !(v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off"));
        }
        let profile = load_profile(&mut raw_text, &mut custom);
        let on_off = |v: &str| v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on");
        let keyboard_driving = if let Some(v) = custom.get("keyboard_driving") {
            on_off(v)
        } else if let Ok(v) = std::env::var("LARP_KEYBOARD_DRIVING") {
            v.trim() == "1"
        } else {
            // Preserve the resolved option if the user later changes profile or rebinds a key.
            let on = profile == Profile::Classic;
            let value = if on { "1" } else { "0" };
            custom.insert("keyboard_driving".to_owned(), value.to_owned());
            raw_text = upsert_ini_key(&raw_text, "keyboard_driving", &[], value);
            on
        };
        let env_f32 = |name: &str| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite())
        };
        let lmb_melee = custom
            .get("lmb_melee")
            .map(|v| on_off(v))
            .unwrap_or_else(|| std::env::var("LARP_LMB_MELEE").is_ok_and(|v| on_off(v.trim())));
        let ads_sens = custom
            .get("ads_sensitivity")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .or_else(|| env_f32("LARP_ADS_SENS"))
            .unwrap_or(1.0)
            .clamp(0.1, 2.0);
        let walk_scale = custom
            .get("walk_scale")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .or_else(|| env_f32("LARP_WALK_SCALE"))
            .unwrap_or(DEFAULT_WALK_SCALE)
            .clamp(0.1, 0.95);
        let flight_mouse = custom
            .get("flight_mouse")
            .map(|v| on_off(v))
            .unwrap_or_else(|| std::env::var("LARP_FLIGHT_MOUSE").is_ok_and(|v| on_off(v.trim())));
        let drag_range = custom
            .get("stick_drag_range")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .or_else(|| env_f32("LARP_STICK_DRAG_RANGE"))
            .unwrap_or(DEFAULT_DRAG_RANGE)
            .clamp(50.0, 5000.0);
        DRIVE_TUNING.get_or_init(|| DriveTuning::from_ini(&custom, |name| std::env::var(name).ok()));
        FLIGHT_MOUSE.store(flight_mouse, Ordering::Relaxed);
        DRAG_RANGE_BITS.store(drag_range.to_bits(), Ordering::Relaxed);
        LMB_MELEE.store(lmb_melee, Ordering::Relaxed);
        ADS_SENS_BITS.store(ads_sens.to_bits(), Ordering::Relaxed);
        WALK_SCALE_BITS.store(walk_scale.to_bits(), Ordering::Relaxed);

        let bindings = Arc::new(build_bindings(&custom));
        if lmb_melee || ads_sens != 1.0 || !bindings.walk_vks.is_empty() {
            tracing::info!(
                lmb_melee,
                ads_sensitivity = ads_sens,
                walk_keys = ?bindings.walk_vks.iter().map(|&vk| vk_name(vk)).collect::<Vec<_>>(),
                walk_scale,
                "mouse & keyboard extras on"
            );
        }
        if bindings.flight.any() || !bindings.left_drag_vks.is_empty() || !bindings.right_drag_vks.is_empty() {
            let names = |vks: &[u8]| vks.iter().map(|&vk| vk_name(vk)).collect::<Vec<_>>();
            tracing::info!(
                left_stick_drag = ?names(&bindings.left_drag_vks),
                right_stick_drag = ?names(&bindings.right_drag_vks),
                stick_drag_range = drag_range,
                flight_keys = bindings.flight.any(),
                flight_mouse,
                "mouse & keyboard: puzzle drag / pilot-seat flight keys"
            );
        }
        tracing::info!(
            sensitivity = sens,
            invert_y,
            wheel_invert = wheel_inv,
            binds = bindings.buttons.len(),
            profile = profile.as_str(),
            "mouse & keyboard config ready"
        );

        let live = LiveStore {
            path: loaded_path.unwrap_or_else(default_controls_save_path),
            raw_text,
            entries: custom,
            bindings,
            sens,
            invert_y,
            wheel_invert: wheel_inv,
            vehicle_auto_center: auto_center,
            keyboard_driving,
            enabled,
            profile,
        };
        sync_atomics(&live);
        Mutex::new(live)
    })
}

/// Returns the active bindings snapshot (cached per thread via `CONFIG_REV` so
/// the 8 ms poll never contends on `store()` unless settings were edited).
fn load_config() -> Arc<Bindings> {
    if !STORE_INIT.load(Ordering::Acquire) {
        let _ = store();
    }
    thread_local! {
        static CACHE: std::cell::RefCell<Option<(u64, Arc<Bindings>)>> = const { std::cell::RefCell::new(None) };
    }
    let rev = CONFIG_REV.load(Ordering::Acquire);
    CACHE.with(|cell| {
        if let Some((cached_rev, ref b)) = *cell.borrow()
            && cached_rev == rev
        {
            return Arc::clone(b);
        }
        let guard = store().lock().unwrap_or_else(|e| e.into_inner());
        let b = Arc::clone(&guard.bindings);
        let cur_rev = CONFIG_REV.load(Ordering::Acquire);
        drop(guard);
        *cell.borrow_mut() = Some((cur_rev, Arc::clone(&b)));
        b
    })
}

fn mutate_and_save(f: impl FnOnce(&mut LiveStore)) -> Result<PathBuf, String> {
    let (path, text) = {
        let mut guard = store().lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard);
        guard.bindings = Arc::new(build_bindings(&guard.entries));
        sync_atomics(&guard);
        (guard.path.clone(), guard.raw_text.clone())
    };
    save_atomic(&path, &text)
        .map(|()| path)
        .map_err(|e| e.to_string())
}

pub(crate) fn controls_path() -> PathBuf {
    store().lock().unwrap_or_else(|e| e.into_inner()).path.clone()
}

pub(crate) fn set_capturing_rebind(capturing: bool) {
    REBIND_CAPTURING.store(capturing, Ordering::Relaxed);
    REBIND_MOUSE_VK.store(0, Ordering::Relaxed);
}

pub(crate) fn take_rebind_mouse_vk() -> Option<u8> {
    match REBIND_MOUSE_VK.swap(0, Ordering::Relaxed) {
        0 => None,
        vk => Some(vk),
    }
}

pub(crate) fn live_enabled() -> bool {
    mnk_enabled()
}

pub(crate) fn set_live_enabled(on: bool) -> Result<PathBuf, String> {
    if controls_mode() == ControlsMode::Pad {
        return Err("fixed by LARP_CONTROLS=pad".to_owned());
    }
    mutate_and_save(|s| {
        s.enabled = on;
        let val = if on { "1" } else { "0" };
        s.entries.insert("enabled".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "enabled", &[], val);
    })
}

pub(crate) fn set_sensitivity(sens: f32) -> Result<PathBuf, String> {
    let clamped = sens.clamp(MIN_SENS, MAX_SENS);
    mutate_and_save(|s| {
        s.sens = clamped;
        let val = format!("{clamped:.2}");
        s.entries.insert("sensitivity".to_owned(), val.clone());
        s.entries.remove("mouse_sensitivity");
        s.raw_text = upsert_ini_key(&s.raw_text, "sensitivity", &["mouse_sensitivity"], &val);
    })
}

pub(crate) fn adjust_sensitivity(factor: f32) -> f32 {
    let cur = look_sensitivity();
    let next = (cur * factor).clamp(MIN_SENS, MAX_SENS);
    let _ = set_sensitivity(next);
    next
}

pub(crate) fn set_invert_y(on: bool) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.invert_y = on;
        let val = if on { "1" } else { "0" };
        s.entries.insert("invert_y".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "invert_y", &[], val);
    })
}

pub(crate) fn wheel_invert() -> bool {
    let _ = load_config();
    WHEEL_INVERT.load(Ordering::Relaxed)
}

pub(crate) fn set_wheel_invert(on: bool) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.wheel_invert = on;
        let val = if on { "1" } else { "0" };
        s.entries.insert("wheel_invert".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "wheel_invert", &[], val);
    })
}

pub(crate) fn set_vehicle_auto_center_mode(mode: AutoCenterMode) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.vehicle_auto_center = mode;
        let val = mode.ini_value();
        s.entries
            .insert("vehicle_auto_center".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "vehicle_auto_center", &[], val);
    })
}

/// Localized display name for a control row (`controls.bind.<key>.label`).
pub(crate) fn control_label(meta: &ControlMeta) -> &'static str {
    let key = format!("controls.bind.{}.label", meta.key);
    larp_core::i18n::lookup(&key).unwrap_or(meta.label)
}

/// Localized help description for a control row (`controls.bind.<key>.about`).
pub(crate) fn control_about(meta: &ControlMeta) -> &'static str {
    let key = format!("controls.bind.{}.about", meta.key);
    larp_core::i18n::lookup(&key).unwrap_or(meta.about)
}

/// Localized display text for a control's current binding.
pub(crate) fn format_binding_display(control_key: &str) -> String {
    let shown = format_binding(control_key);
    match shown.as_str() {
        "(unbound)" => larp_core::i18n::lookup("controls.unbound").unwrap_or("(unbound)").to_owned(),
        "(unknown)" => larp_core::i18n::lookup("controls.unknown").unwrap_or("(unknown)").to_owned(),
        _ => shown,
    }
}

/// Localized label for a controls profile.
pub(crate) fn profile_label(p: Profile) -> &'static str {
    let key = match p {
        Profile::Modern => "controls.profile.modern",
        Profile::Classic => "controls.profile.classic",
        Profile::Custom => "controls.profile.custom",
    };
    larp_core::i18n::lookup(key).unwrap_or_else(|| p.label())
}

/// Saves whether W/S should drive the vehicle throttle and brake, and applies
/// it live whenever the build 1.0.2.1 image base is registered.
pub(crate) fn set_keyboard_driving(on: bool) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.keyboard_driving = on;
        let val = if on { "1" } else { "0" };
        s.entries
            .insert("keyboard_driving".to_owned(), val.to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, "keyboard_driving", &[], val);
    })
}

pub(crate) fn format_binding(control_key: &str) -> String {
    let guard = store().lock().unwrap_or_else(|e| e.into_inner());
    let Some(meta) = CONTROLS.iter().find(|m| m.key == control_key) else {
        return "(unknown)".to_owned();
    };
    let lookup = std::iter::once(meta.key)
        .chain(meta.aliases.iter().copied())
        .find_map(|k| guard.entries.get(k));
    match lookup {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("unbound") {
                "(unbound)".to_owned()
            } else {
                let names: Vec<String> = trimmed
                    .split(',')
                    .filter_map(|p| parse_vk(p.trim()).map(vk_name))
                    .collect();
                if names.is_empty() {
                    meta.default_text.to_owned()
                } else {
                    names.join(", ")
                }
            }
        }
        None if meta.key == "walk" => {
            let names: Vec<String> = guard.bindings.walk_vks.iter().map(|&vk| vk_name(vk)).collect();
            if names.is_empty() { "(unbound)".to_owned() } else { names.join(", ") }
        }
        None if meta.default_text == "none" => "(unbound)".to_owned(),
        None => meta.default_text.to_owned(),
    }
}

pub(crate) fn rebind_control(control_key: &str, raw_vk: u8) -> Result<(String, PathBuf), String> {
    let meta = CONTROLS
        .iter()
        .find(|m| m.key == control_key)
        .ok_or_else(|| format!("unknown control: {control_key}"))?;
    let vk = normalize_rebind_vk(raw_vk);
    let name = vk_name(vk);
    let path = mutate_and_save(|s| {
        for &alias in meta.aliases {
            s.entries.remove(alias);
        }
        s.entries.insert(meta.key.to_owned(), name.clone());
        s.raw_text = upsert_ini_key(&s.raw_text, meta.key, meta.aliases, &name);
        mark_custom(s);
    })?;
    Ok((name, path))
}

pub(crate) fn clear_control(control_key: &str) -> Result<PathBuf, String> {
    let meta = CONTROLS
        .iter()
        .find(|m| m.key == control_key)
        .ok_or_else(|| format!("unknown control: {control_key}"))?;
    mutate_and_save(|s| {
        for &alias in meta.aliases {
            s.entries.remove(alias);
        }
        s.entries.insert(meta.key.to_owned(), "none".to_owned());
        s.raw_text = upsert_ini_key(&s.raw_text, meta.key, meta.aliases, "none");
        mark_custom(s);
    })
}

/// The key text of a control as the F10 Controls tab has it now, for the
/// settings export: key names joined by `, `, or `none` when unbound.
pub(crate) fn binding_text(control_key: &str) -> Option<String> {
    let shown = format_binding(control_key);
    match shown.as_str() {
        "(unknown)" => None,
        "(unbound)" => Some("none".to_owned()),
        _ => Some(shown),
    }
}

/// A key text from a settings file checked and written the way the file
/// keeps it: each key name known (`none` for unbound), none otherwise.
pub(crate) fn clean_binding(text: &str) -> Option<String> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("unbound") {
        return Some("none".to_owned());
    }
    let names: Option<Vec<String>> = t.split(',').map(|p| parse_vk(p.trim()).map(vk_name)).collect();
    names.filter(|n| !n.is_empty()).map(|n| n.join(", "))
}

/// What a settings import changes in `controls.ini` (the F10 Controls tab's
/// own values, each checked by the caller); every part is optional.
#[derive(Default)]
pub(crate) struct ControlsImport {
    pub(crate) profile: Option<Profile>,
    pub(crate) enabled: Option<bool>,
    pub(crate) sensitivity: Option<f32>,
    pub(crate) invert_y: Option<bool>,
    pub(crate) wheel_invert: Option<bool>,
    pub(crate) vehicle_auto_center: Option<AutoCenterMode>,
    pub(crate) keyboard_driving: Option<bool>,
    /// Control key (`CONTROLS`) and its key text (`clean_binding`'s).
    pub(crate) binds: Vec<(&'static str, String)>,
}

impl ControlsImport {
    /// How many values it sets.
    pub(crate) fn count(&self) -> usize {
        [
            self.profile.is_some(),
            self.enabled.is_some(),
            self.sensitivity.is_some(),
            self.invert_y.is_some(),
            self.wheel_invert.is_some(),
            self.vehicle_auto_center.is_some(),
            self.keyboard_driving.is_some(),
        ]
        .into_iter()
        .filter(|&b| b)
        .count()
            + self.binds.len()
    }
}

/// Applies the import live and saves `controls.ini` once. A profile other
/// than Custom replaces every binding first; the listed bindings come after
/// and make the profile Custom.
pub(crate) fn import_controls(c: &ControlsImport) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        if let Some(p) = c.profile {
            apply_profile_to(&mut s.raw_text, &mut s.entries, p);
            s.profile = p;
        }
        if let Some(on) = c.enabled
            && controls_mode() != ControlsMode::Pad
        {
            s.enabled = on;
            let val = if on { "1" } else { "0" };
            s.entries.insert("enabled".to_owned(), val.to_owned());
            s.raw_text = upsert_ini_key(&s.raw_text, "enabled", &[], val);
        }
        if let Some(sens) = c.sensitivity {
            let clamped = sens.clamp(MIN_SENS, MAX_SENS);
            s.sens = clamped;
            let val = format!("{clamped:.2}");
            s.entries.insert("sensitivity".to_owned(), val.clone());
            s.entries.remove("mouse_sensitivity");
            s.raw_text = upsert_ini_key(&s.raw_text, "sensitivity", &["mouse_sensitivity"], &val);
        }
        if let Some(on) = c.invert_y {
            s.invert_y = on;
            let val = if on { "1" } else { "0" };
            s.entries.insert("invert_y".to_owned(), val.to_owned());
            s.raw_text = upsert_ini_key(&s.raw_text, "invert_y", &[], val);
        }
        if let Some(on) = c.wheel_invert {
            s.wheel_invert = on;
            let val = if on { "1" } else { "0" };
            s.entries.insert("wheel_invert".to_owned(), val.to_owned());
            s.raw_text = upsert_ini_key(&s.raw_text, "wheel_invert", &[], val);
        }
        if let Some(mode) = c.vehicle_auto_center {
            s.vehicle_auto_center = mode;
            let val = mode.ini_value();
            s.entries.insert("vehicle_auto_center".to_owned(), val.to_owned());
            s.raw_text = upsert_ini_key(&s.raw_text, "vehicle_auto_center", &[], val);
        }
        if let Some(on) = c.keyboard_driving {
            s.keyboard_driving = on;
            let val = if on { "1" } else { "0" };
            s.entries.insert("keyboard_driving".to_owned(), val.to_owned());
            s.raw_text = upsert_ini_key(&s.raw_text, "keyboard_driving", &[], val);
        }
        for (key, value) in &c.binds {
            let Some(meta) = CONTROLS.iter().find(|m| m.key == *key) else { continue };
            for &alias in meta.aliases {
                s.entries.remove(alias);
            }
            s.entries.insert(meta.key.to_owned(), value.clone());
            s.raw_text = upsert_ini_key(&s.raw_text, meta.key, meta.aliases, value);
        }
        if !c.binds.is_empty() {
            mark_custom(s);
        }
    })
}

/// A set of key & mouse bindings the F10 Controls tab can switch between.
///
/// `Modern` is the built-in layout (a file without binding keys); `Classic` is the
/// classic PC action-game layout (`CLASSIC_PRESET`); `Custom` is whatever the file
/// says, and is what any single rebind, clear or hand-edit turns the profile into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Profile {
    Modern,
    Classic,
    Custom,
}

impl Profile {
    pub(crate) const ALL: [Profile; 3] = [Profile::Classic, Profile::Modern, Profile::Custom];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Profile::Modern => "modern",
            Profile::Classic => "classic",
            Profile::Custom => "custom",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Profile::Modern => "Modern PC",
            Profile::Classic => "Classic PC (default)",
            Profile::Custom => "Custom",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Profile> {
        match text.trim().to_ascii_lowercase().as_str() {
            "modern" | "default" => Some(Profile::Modern),
            "classic" => Some(Profile::Classic),
            "custom" => Some(Profile::Custom),
            _ => None,
        }
    }

    /// The `controls.ini` entries the profile sets (every binding key it does
    /// not list is unbound from the file, i.e. at the built-in default).
    fn preset(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Profile::Classic => CLASSIC_PRESET,
            Profile::Modern | Profile::Custom => &[],
        }
    }
}

/// The Classic PC layout, mapped onto the title's Default pad scheme.
///
/// `controls.ini` names follow the pad buttons (`sprint` is Xbox A, ...).
/// Under the title's Default pad scheme those buttons perform different actions
/// (A jumps, L3 sprints, B crouches, X is melee, Y interacts). This table binds
/// traditional PC keys to the ini names that emit the matching pad button.
const CLASSIC_PRESET: &[(&str, &str)] = &[
    ("move_up", "W"),
    ("move_down", "S"),
    ("move_left", "A"),
    ("move_right", "D"),
    ("walk", "G"),
    // Space -> A (jump / climb; handbrake in a vehicle): the ini's `sprint`.
    ("sprint", "SPACE"),
    // X is melee in the game's Default layout.
    ("jump", "B"),
    // Shift -> L3 (run). Not `sprint` (that is A).
    ("crouch", "SHIFT"),
    // Ctrl -> B (crouch / rest; headlights in a vehicle, superseded by headlights=H).
    ("reload", "CTRL"),
    // F / E -> Y (interact on foot, enter / exit vehicle).
    ("enter_vehicle", "F, E"),
    ("interact", "none"),
    ("weapon_wheel", "TAB"),
    // The middle button can press RB while the other hand holds Tab (LB).
    ("cover", "Q, MOUSE3"),
    ("look_behind", "C"),
    ("focus", "CAPSLOCK"),
    ("confirm", "ENTER"),
    ("cancel", "BACKSPACE"),
    ("view", "V, M"),
    ("menu", "ESC"),
    ("pause", "P"),
    ("map", "none"),
    ("dpad_up", "UP, T"),
    ("dpad_down", "DOWN"),
    ("dpad_left", "LEFT"),
    ("dpad_right", "RIGHT"),
    ("aim_key", "Z"),
    ("shoot_key", "X"),
    ("handbrake", "SPACE"),
    ("right_stick_mouse", "ALT"),
    ("horn", "G"),
    // Q in a vehicle -> D-pad Left (radio on foot; indicator / vehicle menu at the wheel).
    ("radio_wheel", "Q"),
    ("headlights", "H"),
    // Added after the profile shipped (see `PRESET_ADDITIONS`): puzzle drag
    // on the mouse's side buttons, and classic PC flight keys (pilot seat only).
    ("left_stick_drag", "MOUSE4"),
    ("right_stick_drag", "R, MOUSE5"),
    // The game's aircraft keys as upstream PR #482 defines them (WASD pitch / roll,
    // Q / E yaw, Space fire; LMB / RMB stay the throttle triggers), plus the
    // numpad as classic PC games have it (NumLock on). No key is bound twice.
    ("flight_throttle_up", "NUMADD"),
    ("flight_throttle_down", "NUMSUBTRACT"),
    ("flight_yaw_left", "Q, NUM7"),
    ("flight_yaw_right", "E, NUM9"),
    ("flight_pitch_down", "W, NUM8"),
    ("flight_pitch_up", "S, NUM5"),
    ("flight_roll_left", "A, NUM4"),
    ("flight_roll_right", "D, NUM6"),
    ("flight_fire", "SPACE, NUM0"),
    ("flight_gear", "G"),
];

/// Preset keys added after `profile = classic` files were already written. A
/// file that names the profile but not these keys is still that profile:
/// the missing keys take the preset's value (filled in at load, so the
/// Classic PC profile picks up new bindings without turning Custom).
const PRESET_ADDITIONS: &[&str] = &[
    "left_stick_drag",
    "right_stick_drag",
    "flight_throttle_up",
    "flight_throttle_down",
    "flight_yaw_left",
    "flight_yaw_right",
    "flight_pitch_down",
    "flight_pitch_up",
    "flight_roll_left",
    "flight_roll_right",
    "flight_fire",
    "flight_gear",
];

/// `entries` with every [`PRESET_ADDITIONS`] key it lacks set to `p`'s value.
fn with_preset_additions(entries: &HashMap<String, String>, p: Profile) -> HashMap<String, String> {
    let mut filled = entries.clone();
    for &(k, v) in p.preset() {
        if PRESET_ADDITIONS.contains(&k) && !filled.contains_key(k) {
            filled.insert(k.to_owned(), v.to_owned());
        }
    }
    filled
}

/// Every `controls.ini` key (and alias) that binds a key or mouse button.
fn binding_key_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = Vec::new();
    for m in CONTROLS {
        names.push(m.key);
        names.extend(m.aliases.iter().copied());
    }
    names.extend(["melee", "confirm", "cancel", "pause", "map", "context_reload", "foot_confirm",
                  "drive_cruise", "rs_up", "rs_left", "rs_down", "rs_right"]);
    names
}

/// `text` without the lines that set any of `names` (comments and the rest stay).
fn remove_ini_keys(text: &str, names: &[&str]) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let kept: Vec<&str> = ini_lines(text)
        .filter(|line| !names.iter().any(|n| line.key().eq_ignore_ascii_case(n)))
        .map(|line| line.raw)
        .collect();
    let mut joined = kept.join(eol);
    if !joined.is_empty() {
        joined.push_str(eol);
    }
    joined
}

fn preset_entries(p: Profile) -> HashMap<String, String> {
    p.preset().iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect()
}

fn matches_preset(entries: &HashMap<String, String>, p: Profile) -> bool {
    build_bindings(&preset_entries(p)) == build_bindings(&with_preset_additions(entries, p))
}

/// Recognize the old preset bindings so an update can add the new shortcuts.
fn matches_previous_classic(entries: &HashMap<String, String>) -> bool {
    let mut previous = preset_entries(Profile::Classic);
    previous.insert("right_stick_drag".into(), "MOUSE5".into());
    let mut old_entries = with_preset_additions(entries, Profile::Classic);
    if !entries.contains_key("right_stick_drag") {
        old_entries.insert("right_stick_drag".into(), "MOUSE5".into());
    }
    let actual = build_bindings(&old_entries);
    if actual == build_bindings(&previous) {
        return true;
    }
    previous.insert("cover".into(), "Q".into());
    previous.insert("jump".into(), "MOUSE3, B".into());
    if actual == build_bindings(&previous) {
        return true;
    }
    // Some older files set the same keys in the separate melee entry.
    previous.insert("jump".into(), "none".into());
    previous.insert("melee".into(), "MOUSE3, B".into());
    actual == build_bindings(&previous)
}

/// Read presets by name or exact layout. Keep edited and explicitly custom
/// files as they are. A file with only non-binding options uses Classic PC.
fn infer_profile(entries: &HashMap<String, String>) -> Profile {
    let no_bindings = || !binding_key_names().iter().any(|key| entries.contains_key(*key));
    let classic = || {
        no_bindings()
            || matches_preset(entries, Profile::Classic)
            || matches_previous_classic(entries)
    };
    match entries.get("profile").and_then(|v| Profile::parse(v)) {
        Some(Profile::Classic) | None if classic() => Profile::Classic,
        Some(Profile::Modern) | None if matches_preset(entries, Profile::Modern) => Profile::Modern,
        _ => Profile::Custom,
    }
}

fn load_profile(raw_text: &mut String, entries: &mut HashMap<String, String>) -> Profile {
    let profile = infer_profile(entries);
    if profile == Profile::Classic {
        if matches_preset(entries, profile) {
            // Older Classic files may omit the puzzle and flight keys.
            for &(key, value) in profile.preset() {
                if PRESET_ADDITIONS.contains(&key) && !entries.contains_key(key) {
                    entries.insert(key.to_owned(), value.to_owned());
                    *raw_text = upsert_ini_key(raw_text, key, &[], value);
                }
            }
        } else {
            apply_profile_to(raw_text, entries, profile);
        }
    }
    profile
}

fn set_profile_entry(s: &mut LiveStore, p: Profile) {
    s.profile = p;
    s.entries.insert("profile".to_owned(), p.as_str().to_owned());
    s.raw_text = upsert_ini_key(&s.raw_text, "profile", &[], p.as_str());
}

/// Any edit of a single binding makes the profile Custom.
fn mark_custom(s: &mut LiveStore) {
    set_profile_entry(s, Profile::Custom);
}

/// Makes `p` the active profile in the file's text and entries: a preset
/// replaces every binding (options such as sensitivity stay), Custom only
/// names the bindings as they are.
fn apply_profile_to(raw_text: &mut String, entries: &mut HashMap<String, String>, p: Profile) {
    if p != Profile::Custom {
        let names = binding_key_names();
        *raw_text = remove_ini_keys(raw_text, &names);
        entries.retain(|k, _| !names.contains(&k.as_str()));
        for &(k, v) in p.preset() {
            entries.insert(k.to_owned(), v.to_owned());
            *raw_text = upsert_ini_key(raw_text, k, &[], v);
        }
    }
    entries.insert("profile".to_owned(), p.as_str().to_owned());
    *raw_text = upsert_ini_key(raw_text, "profile", &[], p.as_str());
}

/// The active profile.
pub(crate) fn profile() -> Profile {
    store().lock().unwrap_or_else(|e| e.into_inner()).profile
}

/// Switches to profile `p` and saves `controls.ini`.
pub(crate) fn set_profile(p: Profile) -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        apply_profile_to(&mut s.raw_text, &mut s.entries, p);
        s.profile = p;
    })
}

fn default_controls_ini_text(keyboard_driving: bool) -> String {
    let mut lines = vec![
        "# Mouse & Keyboard controls for larp (editable live via F10 -> Controls)".to_owned(),
        "enabled = 1".to_owned(),
        "sensitivity = 1.00".to_owned(),
        "invert_y = 0".to_owned(),
        "wheel_invert = 0".to_owned(),
        "vehicle_auto_center = 1".to_owned(),
        format!(
            "keyboard_driving = {}",
            if keyboard_driving { "1" } else { "0" }
        ),
    ];
    for m in CONTROLS.iter().filter(|m| m.default_text != "none") {
        lines.push(format!("{} = {}", m.key, m.default_text));
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

pub(crate) fn reset_defaults() -> Result<PathBuf, String> {
    mutate_and_save(|s| {
        s.raw_text = default_controls_ini_text(s.keyboard_driving);
        s.entries = parse_ini_text(&s.raw_text);
        s.sens = 1.0;
        s.invert_y = false;
        s.wheel_invert = false;
        s.vehicle_auto_center = AutoCenterMode::On;
        s.enabled = controls_mode() != ControlsMode::Pad;
        apply_profile_to(&mut s.raw_text, &mut s.entries, Profile::Classic);
        s.profile = Profile::Classic;
    })
}

/// The keys mouse & keyboard binds to each gamepad control (`controls.ini`,
/// or the defaults), first choice first: what the key-cap prompts show
/// (`larp_game::prompts::use_bound_keys`). The right stick's directions are
/// the mouse and are left out, so their prompts keep the stick's picture: an
/// R, which the Classic PC layout makes a key to press, since R drags the
/// stick in puzzles (`right_stick_drag`). A layout that drags it with other
/// keys only (R bound to something else) names the stick's own keys
/// instead (`rs_up` ... `rs_right`), which move it anywhere: pressing R there
/// would do R's other action.
pub fn bound_keys() -> Vec<(larp_core::pad::PadControl, Vec<u8>)> {
    let cfg = load_config();
    let bound = bound_keys_of(&cfg);
    if let Some((_, keys)) = bound.iter().find(|(control, _)| *control == larp_core::pad::PadControl::LeftStick) {
        // The movie keeps its original key after an F10 rebind.
        MOVIE_LS.get_or_init(|| keys.clone());
    }
    bound
}

fn bound_keys_of(cfg: &Bindings) -> Vec<(larp_core::pad::PadControl, Vec<u8>)> {
    use larp_core::pad::PadControl as C;
    // Virtual keys of the mouse buttons, as `prompts::key_label` names them.
    const VK_LBUTTON: u8 = 0x01;
    const VK_RBUTTON: u8 = 0x02;
    const VK_MBUTTON: u8 = 0x04;
    const VK_XBUTTON1: u8 = 0x05;
    const VK_XBUTTON2: u8 = 0x06;

    // In the order `load_config` binds them, which puts a control's named
    // action (sprint, enter_vehicle, interact, ...) before its extra keys.
    let keys = |bit: u32| -> Vec<u8> {
        let mut found: Vec<u8> = Vec::new();
        for &(vk, bound) in &cfg.buttons {
            if bound == bit && !found.contains(&vk) {
                found.push(vk);
            }
        }
        found
    };
    let then = |mut first: Vec<u8>, more: &[u8]| -> Vec<u8> {
        for &vk in more {
            if vk != 0 && !first.contains(&vk) {
                first.push(vk);
            }
        }
        first
    };
    let mouse_claimed = |vk: u8| {
        cfg.buttons.iter().any(|&(k, _)| k == vk)
            || cfg.focus_vks.contains(&vk)
            || cfg.walk_vks.contains(&vk)
            || cfg.left_drag_vks.contains(&vk)
            || cfg.right_drag_vks.contains(&vk)
    };
    let then_mouse = |first: Vec<u8>, vk: u8| -> Vec<u8> {
        if mouse_claimed(vk) {
            first
        } else {
            then(first, &[vk])
        }
    };
    let mut bound = vec![
        (C::Menu, keys(MENU)),
        (C::View, keys(VIEW)),
        (C::A, keys(A)),
        (C::B, keys(B)),
        (C::X, keys(X)),
        (C::Y, keys(Y)),
        (C::Up, keys(UP)),
        (C::Down, keys(DOWN)),
        (C::Left, keys(LEFT)),
        (C::Right, keys(RIGHT)),
        (C::LeftShoulder, then_mouse(keys(LEFT_SHOULDER), VK_XBUTTON1)),
        (C::RightShoulder, then_mouse(keys(RIGHT_SHOULDER), VK_XBUTTON2)),
        (C::LeftStick, keys(LEFT_STICK)),
        (C::RightStick, then_mouse(keys(RIGHT_STICK), VK_MBUTTON)),
        // The mouse buttons are the triggers first (`mnk_pad`): aim and shoot.
        (C::LeftTrigger, then(vec![VK_RBUTTON], &[cfg.left_trigger_vk])),
        (C::RightTrigger, then(vec![VK_LBUTTON], &[cfg.right_trigger_vk])),
        (C::LeftStickUp, cfg.move_up.clone()),
        (C::LeftStickDown, cfg.move_down.clone()),
        (C::LeftStickLeft, cfg.move_left.clone()),
        (C::LeftStickRight, cfg.move_right.clone()),
    ];
    if !cfg.right_drag_vks.is_empty() && !cfg.right_drag_vks.contains(&b'R') {
        bound.extend([
            (C::RightStickUp, cfg.rs_up.clone()),
            (C::RightStickDown, cfg.rs_down.clone()),
            (C::RightStickLeft, cfg.rs_left.clone()),
            (C::RightStickRight, cfg.rs_right.clone()),
        ]);
    }
    bound
}

pub fn mouse_captured() -> bool {
    CAPTURED.load(Ordering::Relaxed)
}

// Losing capture or changing mapping invalidates even a direct sample
// cached for another blended camera. Keep other stick owners intact.
fn discard_look(manual: &AtomicBool, active: &AtomicBool, reset: impl FnOnce()) {
    if manual.swap(false, Ordering::Relaxed) {
        active.store(false, Ordering::Relaxed);
    }
    reset();
}

pub(super) fn discard_motion() {
    super::taps::set_pedals(false, false);
    *KEY_RAMPS.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
    RAW_DX.store(0, Ordering::Relaxed);
    RAW_DY.store(0, Ordering::Relaxed);
    WHEEL_ACCUM.store(0, Ordering::Relaxed);
    *RADIO_WHEEL_PULSE.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
    // F10 / other blocked input stops calling `mnk_pad`, which is what
    // otherwise clears this. Leave it set and the F10 Controls row (and
    // `[` / `]` adjustment) would read the ADS-scaled sensitivity.
    ARMED_AIMING.store(false, Ordering::Relaxed);
    discard_look(&MANUAL_LOOK, &RIGHT_STICK_MOUSE_ACTIVE, crate::mousehook::reset_manual_motion);
    *LOOK_FILTER.lock().unwrap_or_else(|e| e.into_inner()) = LookFilter::default();
}

/// The saved look sensitivity (`controls.ini` `sensitivity`, `LARP_MOUSE_SENS`;
/// 1.0 by default). Used by F10 Controls and the `[` / `]` adjustment; this is
/// never multiplied by `ads_sensitivity`.
pub fn look_sensitivity() -> f32 {
    let _ = load_config();
    f32::from_bits(SENS_BITS.load(Ordering::Relaxed)).max(0.01)
}

/// Runtime camera look: `look_sensitivity()` times `ads_sensitivity` while
/// aiming a weapon. Used by `mnk_pad` and the direct mouse camera.
pub fn camera_look_sensitivity() -> f32 {
    effective_look_sensitivity(
        look_sensitivity(),
        ads_multiplier(),
        ARMED_AIMING.load(Ordering::Relaxed),
    )
}

/// `base`, times `ads_mult` while aiming a weapon (`ads_sensitivity`).
fn effective_look_sensitivity(base: f32, ads_mult: f32, armed_aiming: bool) -> f32 {
    if armed_aiming { (base * ads_mult).max(0.01) } else { base.max(0.01) }
}

fn ads_multiplier() -> f32 {
    match ADS_SENS_BITS.load(Ordering::Relaxed) {
        0 => 1.0,
        bits => f32::from_bits(bits).clamp(0.1, 2.0),
    }
}

/// Whether the weapon-aware extras (`lmb_melee`, `ads_sensitivity`) want the
/// equipped weapon read (`crate::vehicle::install`).
pub fn weapon_read_wanted() -> bool {
    let _ = load_config();
    LMB_MELEE.load(Ordering::Relaxed) || ads_multiplier() != 1.0
}

/// On foot and unarmed, LMB also presses X (melee) when `lmb_melee` is on.
/// Unknown weapon state: nothing, so hip fire never reloads.
fn apply_lmb_melee(on_foot: bool, wheel_open: bool, mb: u32, enabled: bool, unarmed: Option<bool>, buttons: &mut u32) {
    if enabled && on_foot && !wheel_open && mb & MB_LEFT != 0 && unarmed == Some(true) {
        *buttons |= X;
    }
}

/// The left stick shortened to `scale` (its direction kept) while walking.
fn walk_stick(x: f32, y: f32, scale: f32) -> (f32, f32) {
    let len = x.hypot(y);
    if len <= 0.001 {
        return (x, y);
    }
    (x / len * scale, y / len * scale)
}

/// Vehicle camera auto-center mode (`vehicle_auto_center`, `LARP_VEHICLE_AUTO_CENTER`).
pub fn vehicle_auto_center_mode() -> AutoCenterMode {
    let _ = load_config();
    AutoCenterMode::from_u8(VEHICLE_AUTO_CENTER_MODE.load(Ordering::Relaxed))
}

/// Whether the title's vehicle camera auto-center is enabled (`on` or `auto`).
pub fn vehicle_auto_center() -> bool {
    vehicle_auto_center_mode() != AutoCenterMode::Off
}

/// Whether keyboard driving is asked for (`keyboard_driving`,
/// `LARP_KEYBOARD_DRIVING`; on by default in Classic PC). `crate::vehicle::keyboard_driving`
/// says whether it is on.
pub fn keyboard_driving_wanted() -> bool {
    let _ = load_config();
    KEYBOARD_DRIVING.load(Ordering::Relaxed)
}

/// Whether any pilot-seat flight key is bound (`flight_*` / `flight_gear`):
/// `crate::vehicle` then reads where the player sits.
pub fn flight_keys_wanted() -> bool {
    mnk_enabled() && load_config().flight.any()
}

/// Whether the mouse's vertical look is inverted (`invert_y`).
pub fn look_invert_y() -> bool {
    let _ = load_config();
    INVERT_Y.load(Ordering::Relaxed)
}

#[cfg(windows)]
pub fn register_raw_mouse(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    if !mnk_enabled() || REGISTERED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = load_config();
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC
        usUsage: 0x02,     // HID_USAGE_GENERIC_MOUSE
        dwFlags: 0,
        hwndTarget: hwnd,
    };
    let ok = unsafe { RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) };
    if ok == 0 {
        tracing::warn!("mouse: RegisterRawInputDevices failed");
    } else {
        tracing::info!("mouse: Raw Input registered for KB+M camera control");
    }
}

/// Pins the OS cursor to a 1×1 clip at the client centre while captured.
/// Full-client `ClipCursor` lets the pointer ride the edges and stalls relative
/// Raw Input deltas; centre-lock matches Darner/FPS relative-mouse behaviour (#1063).
#[cfg(windows)]
fn clip_cursor_to_client_center(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClientRect, GetClipCursor, GetForegroundWindow};
    unsafe {
        if hwnd.is_null() || GetForegroundWindow() != hwnd {
            return;
        }
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc) == 0 || rc.right <= rc.left || rc.bottom <= rc.top {
            return;
        }
        let mut center = POINT { x: (rc.left + rc.right) / 2, y: (rc.top + rc.bottom) / 2 };
        if ClientToScreen(hwnd, &mut center) == 0 {
            return;
        }
        let expected = [center.x, center.y, center.x + 1, center.y + 1];
        let mut current = RECT::default();
        let actual = (GetClipCursor(&mut current) != 0)
            .then_some([current.left, current.top, current.right, current.bottom]);
        if clip_needs_repair(actual, expected) {
            // Windows moves the cursor inside the new clip, including after a DPI change.
            ClipCursor(&RECT { left: expected[0], top: expected[1], right: expected[2], bottom: expected[3] });
        }
    }
}

#[cfg(windows)]
fn clip_needs_repair(actual: Option<[i32; 4]>, expected: [i32; 4]) -> bool {
    actual != Some(expected)
}

#[cfg(windows)]
fn check_capture_clip(hwnd: windows_sys::Win32::Foundation::HWND, message: u32, wparam: usize, now: u64) {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    static LAST_CHECK_US: AtomicU64 = AtomicU64::new(0);
    match message {
        wm::WM_INPUT | wm::WM_MOUSEMOVE => {
            // High polling-rate mice may send thousands of packets per second.
            if now.saturating_sub(LAST_CHECK_US.load(Ordering::Relaxed)) < 8_000 {
                return;
            }
        }
        wm::WM_SETFOCUS | wm::WM_EXITSIZEMOVE | wm::WM_DPICHANGED | wm::WM_SIZE | wm::WM_MOVE => {}
        wm::WM_ACTIVATE if wparam & 0xffff != 0 => {}
        _ => return,
    }
    LAST_CHECK_US.store(now, Ordering::Relaxed);
    clip_cursor_to_client_center(hwnd);
}

#[cfg(windows)]
pub fn set_capture(hwnd: windows_sys::Win32::Foundation::HWND, capture: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, ShowCursor};
    let prev = CAPTURED.swap(capture, Ordering::Relaxed);
    if prev != capture {
        seat_notice::capture(hwnd, capture);
    }
    if prev == capture {
        return;
    }
    unsafe {
        if capture {
            MANUAL_CURSOR.store(false, Ordering::Relaxed);
            clip_cursor_to_client_center(hwnd);
            while ShowCursor(0) >= 0 {}
            tracing::debug!("mouse: captured for camera look (centre-locked)");
        } else {
            ClipCursor(std::ptr::null());
            while ShowCursor(1) < 0 {}
            MOUSE_BUTTONS.store(0, Ordering::Relaxed);
            RIGHT_STICK_MOUSE_ACTIVE.store(false, Ordering::Relaxed);
            discard_motion();
            tracing::debug!("mouse: released");
        }
    }
}

/// What the open world map does with a window message: whether the mouse is
/// let go for it (and taken back once the map closes), and whether the
/// message goes to the map (`crate::mapmouse`) instead of the play handling.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MapRoute {
    let_go: bool,
    to_map: bool,
}

/// [`MapRoute`] of `message` while the map is open. With
/// `LARP_MAP_MOUSE=wheel` (`wheel_only`) the mouse is never let go and the
/// map gets the wheel alone: moves, raw input and the buttons stay on the
/// captured path, as in play.
#[cfg(windows)]
fn map_route(wheel_only: bool, message: u32) -> MapRoute {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    if wheel_only {
        return MapRoute {
            let_go: false,
            to_map: message == wm::WM_MOUSEWHEEL,
        };
    }
    let to_map = matches!(
        message,
        wm::WM_MOUSEMOVE
            | wm::WM_LBUTTONDOWN
            | wm::WM_LBUTTONUP
            | wm::WM_RBUTTONDOWN
            | wm::WM_RBUTTONUP
            | wm::WM_MBUTTONDOWN
            | wm::WM_MBUTTONUP
            | wm::WM_XBUTTONDOWN
            | wm::WM_MOUSEWHEEL
    );
    MapRoute { let_go: true, to_map }
}

#[cfg(windows)]
fn should_hide_pad_cursor(message: u32, lparam: isize, foreground: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    message == wm::WM_SETCURSOR && foreground && (lparam as u16) == wm::HTCLIENT as u16
}

#[cfg(windows)]
fn hide_map_arrow(on_map: bool, driven: bool, captured: bool, menu: bool) -> bool {
    on_map && driven && !captured && !menu
}

#[cfg(windows)]
fn should_hide_active_pad_cursor(
    pad_hidden: bool,
    captured: bool,
    menu_open: bool,
    on_map: bool,
    map_cursor_active: bool,
) -> bool {
    pad_hidden && !captured && !menu_open && (!on_map || !map_cursor_active)
}

#[cfg(windows)]
fn map_pad_let_go_on_message(pad_driving_map: bool, message: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    if !pad_driving_map {
        return true;
    }
    matches!(
        message,
        wm::WM_LBUTTONDOWN
            | wm::WM_RBUTTONDOWN
            | wm::WM_MBUTTONDOWN
            | wm::WM_XBUTTONDOWN
            | wm::WM_MOUSEWHEEL
    )
}

#[cfg(windows)]
fn map_raw_motion_activates(acc_x: &AtomicI32, acc_y: &AtomicI32, dx: i32, dy: i32) -> bool {
    if dx == 0 && dy == 0 {
        return false;
    }
    let nx = acc_x.fetch_add(dx, Ordering::Relaxed).saturating_add(dx);
    let ny = acc_y.fetch_add(dy, Ordering::Relaxed).saturating_add(dy);
    let dist_sq = i64::from(nx) * i64::from(nx) + i64::from(ny) * i64::from(ny);
    if dist_sq >= i64::from(crate::mapmouse::MAP_CURSOR_ACTIVATE_SQ) {
        acc_x.store(0, Ordering::Relaxed);
        acc_y.store(0, Ordering::Relaxed);
        true
    } else {
        false
    }
}

fn pack_xy(x: i32, y: i32) -> u64 {
    u64::from(x as u32) | (u64::from(y as u32) << 32)
}

/// Whether a `WM_MOUSEMOVE` at `lparam` is real motion away from the position first
/// seen since gamepad input hid the arrow (stationary and synthetic moves are not).
fn pad_hidden_motion_reveals(first: &AtomicU64, lparam: isize) -> bool {
    let x = i32::from(lparam as u16 as i16);
    let y = i32::from((lparam >> 16) as u16 as i16);
    let seen = first.load(Ordering::Relaxed);
    if seen == NO_XY {
        first.store(pack_xy(x, y), Ordering::Relaxed);
        return false;
    }
    let (dx, dy) = (i64::from(x - seen as u32 as i32), i64::from(y - (seen >> 32) as u32 as i32));
    if dx * dx + dy * dy >= i64::from(crate::mapmouse::MAP_CURSOR_ACTIVATE_SQ) {
        first.store(NO_XY, Ordering::Relaxed);
        true
    } else {
        false
    }
}

/// Posts a `WM_SETCURSOR` refresh to our foreground game window so a stationary
/// Windows cursor updates or map-close re-capture runs without waiting for
/// mouse movement (adapted from vodka-0.7.3 `mnk.rs::update_pad_cursor`).
#[cfg(windows)]
fn post_cursor_refresh(require_cursor_in_client: bool) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    // SAFETY: plain Win32 queries/post scoped to our own foreground process window.
    unsafe {
        let hwnd = wm::GetForegroundWindow();
        if hwnd.is_null() {
            return;
        }
        let mut pid = 0;
        wm::GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != std::process::id() {
            return;
        }
        if require_cursor_in_client {
            let mut point = POINT::default();
            let mut rect = RECT::default();
            if wm::GetCursorPos(&mut point) == 0
                || wm::WindowFromPoint(point) != hwnd
                || ScreenToClient(hwnd, &mut point) == 0
                || wm::GetClientRect(hwnd, &mut rect) == 0
                || point.x < 0
                || point.y < 0
                || point.x >= rect.right
                || point.y >= rect.bottom
            {
                return;
            }
        }
        wm::PostMessageW(hwnd, wm::WM_SETCURSOR, hwnd as usize, wm::HTCLIENT as isize);
    }
}

/// Real host gamepad input arrived: yield any active map mouse cursor back to
/// the controller and hide a stationary Windows cursor over the client area.
pub(super) fn on_pad_activity() {
    MAP_PAD_INPUT.store(true, Ordering::Release);
    crate::mapmouse::on_pad_activity();
    MAP_RAW_DX.store(0, Ordering::Relaxed);
    MAP_RAW_DY.store(0, Ordering::Relaxed);
    PAD_HIDDEN_XY.store(NO_XY, Ordering::Relaxed);
    let was_hidden = PAD_CURSOR_HIDDEN.swap(true, Ordering::Relaxed);
    #[cfg(windows)]
    if !was_hidden && !CAPTURED.load(Ordering::Relaxed) && !crate::settings::is_open() {
        post_cursor_refresh(true);
    }
    #[cfg(not(windows))]
    let _ = was_hidden;
}

/// Refreshes the cached map-open flag from the 8 ms input poll (including while
/// playing on a gamepad) and wakes the window thread to restore capture when
/// the map closes without mouse movement.
pub(super) fn sync_map_poll() {
    let map_open = crate::mapmouse::is_map_active();
    let was_open = MAP_OPEN_HINT.swap(map_open, Ordering::Relaxed);
    LAST_MAP_POLL_US.store(super::now(), Ordering::Release);
    #[cfg(windows)]
    {
        // A stationary mouse gets no natural WM_SETCURSOR when map ownership
        // changes (including F10). Only the window thread sets the cursor.
        static DRIVEN: AtomicBool = AtomicBool::new(false);
        let driven = map_open && crate::mapmouse::cursor_driven();
        let changed = DRIVEN.load(Ordering::Relaxed) != driven;
        if changed {
            DRIVEN.store(driven, Ordering::Relaxed);
        }
        if was_open && !map_open && MAP_RELEASED.load(Ordering::Relaxed) && !crate::settings::is_open() {
            post_cursor_refresh(false);
        } else if changed {
            post_cursor_refresh(true);
        }
    }
    #[cfg(not(windows))]
    let _ = was_open;
}

#[cfg(any(windows, test))]
fn right_click_aims(cfg: &Bindings) -> bool {
    // Do not recapture onto a remapped fire button.
    (!is_mouse_vk(cfg.left_trigger_vk) || cfg.left_trigger_vk == 0x02) && cfg.right_trigger_vk != 0x02
}

#[cfg(any(windows, test))]
fn resume_aim(foreground: bool, map: bool, manual_cursor: bool, mapped: bool, menu_pending: bool) -> bool {
    foreground && !map && !manual_cursor && mapped && !menu_pending
}

#[cfg(windows)]
pub fn handle_window_message(
    hwnd: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> bool {
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    if message == wm::WM_KILLFOCUS || (message == wm::WM_ACTIVATE && wparam & 0xffff == 0) {
        MAP_FOCUS_LOST.store(true, Ordering::Release);
    } else if MAP_ACTIVE.load(Ordering::Acquire) {
        // The poll may see a shortcut before its own window message. A release
        // followed by another down is a new gesture, including between polls.
        let event = match message {
            wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN if lparam & (1 << 30) == 0 => Some((wparam as u8, true)),
            wm::WM_KEYUP | wm::WM_SYSKEYUP => Some((wparam as u8, false)),
            wm::WM_LBUTTONDOWN | wm::WM_LBUTTONUP => Some((1, message == wm::WM_LBUTTONDOWN)),
            wm::WM_RBUTTONDOWN | wm::WM_RBUTTONUP => Some((2, message == wm::WM_RBUTTONDOWN)),
            wm::WM_MBUTTONDOWN | wm::WM_MBUTTONUP => Some((4, message == wm::WM_MBUTTONDOWN)),
            wm::WM_XBUTTONDOWN | wm::WM_XBUTTONUP => Some((if wparam >> 16 == 1 { 5 } else { 6 }, message == wm::WM_XBUTTONDOWN)),
            wm::WM_MOUSEWHEEL | wm::WM_MOUSEHWHEEL => Some((0, true)),
            _ => None,
        };
        if let Some((vk, down)) = event {
            let mapped = vk != 0 && load_config().map_vks.iter().any(|&key| overlaps_key(key, vk));
            if mapped && !down {
                MAP_KEY_UP.store(true, Ordering::Release);
            }
            if down {
                let code = map_message(vk, mapped, MAP_KEY_UP.load(Ordering::Acquire));
                if code != 0 { MAP_MANUAL.store(code, Ordering::Release); }
            }
        }
    }
    if seat_notice::message(hwnd, message) {
        return true;
    }
    if !mnk_enabled() {
        if CAPTURED.load(Ordering::Relaxed) {
            set_capture(hwnd, false);
        }
        let foreground = unsafe { wm::GetForegroundWindow() == hwnd };
        if should_hide_pad_cursor(message, lparam, foreground) {
            unsafe { wm::SetCursor(std::ptr::null_mut()) };
            return true;
        }
        return false;
    }
    if !REGISTERED.load(Ordering::Relaxed) {
        register_raw_mouse(hwnd);
    }

    // Fast path for high-rate captured `WM_INPUT` packets: skip `mapmouse::is_map_active()`
    // when the 8 ms poll recently confirmed the map is closed.
    let now = super::now();
    let hint_fresh = {
        let last = LAST_MAP_POLL_US.load(Ordering::Acquire);
        last != 0 && now.saturating_sub(last) <= MAP_HINT_MAX_AGE_US
    };
    let on_map = if message == wm::WM_INPUT
        && CAPTURED.load(Ordering::Relaxed)
        && !MAP_RELEASED.load(Ordering::Relaxed)
        && hint_fresh
        && !MAP_OPEN_HINT.load(Ordering::Relaxed)
    {
        false
    } else {
        crate::mapmouse::is_map_active()
    };
    let menu_open = crate::settings::is_open();
    if menu_open {
        if CAPTURED.load(Ordering::Relaxed) {
            set_capture(hwnd, false);
            MENU_CAPTURE.store(MENU_CAP_OPEN, Ordering::Relaxed);
        } else if MENU_CAPTURE.load(Ordering::Relaxed) == MENU_CAP_F10_PENDING {
            MENU_CAPTURE.store(MENU_CAP_OPEN, Ordering::Relaxed);
        }
    }
    if on_map {
        let route = map_route(crate::mapmouse::wheel_only(), message);
        let pad_driving_map =
            PAD_CURSOR_HIDDEN.load(Ordering::Relaxed) && !crate::mapmouse::cursor_active();
        if route.let_go && map_pad_let_go_on_message(pad_driving_map, message) {
            PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
            MAP_RAW_DX.store(0, Ordering::Relaxed);
            MAP_RAW_DY.store(0, Ordering::Relaxed);
            if CAPTURED.load(Ordering::Relaxed) {
                set_capture(hwnd, false);
                MAP_RELEASED.store(true, Ordering::Relaxed);
            }
        }
        if route.to_map {
            let activated = crate::mapmouse::on_message(hwnd, message, wparam, lparam);
            if activated {
                PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
                MAP_RAW_DX.store(0, Ordering::Relaxed);
                MAP_RAW_DY.store(0, Ordering::Relaxed);
                if route.let_go && CAPTURED.load(Ordering::Relaxed) {
                    set_capture(hwnd, false);
                    MAP_RELEASED.store(true, Ordering::Relaxed);
                }
            }
            return false;
        }
    } else {
        MAP_RAW_DX.store(0, Ordering::Relaxed);
        MAP_RAW_DY.store(0, Ordering::Relaxed);
        // Off the map and uncaptured (before the first click, or in a title menu), the
        // arrow gamepad input hid comes back with real mouse motion, not only a click.
        if message == wm::WM_MOUSEMOVE
            && !CAPTURED.load(Ordering::Relaxed)
            && PAD_CURSOR_HIDDEN.load(Ordering::Relaxed)
            && pad_hidden_motion_reveals(&PAD_HIDDEN_XY, lparam)
        {
            PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
            post_cursor_refresh(true);
        }
        if !menu_open {
            if MAP_RELEASED.load(Ordering::Relaxed)
                && !matches!(message, wm::WM_KILLFOCUS | wm::WM_ACTIVATE)
            {
                MAP_RELEASED.store(false, Ordering::Relaxed);
                MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
                set_capture(hwnd, true);
            } else if MENU_CAPTURE.load(Ordering::Relaxed) == MENU_CAP_OPEN
                && matches!(message, wm::WM_MOUSEMOVE | wm::WM_INPUT)
            {
                MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
                set_capture(hwnd, true);
            }
        }
    }

    if message == wm::WM_SETCURSOR {
        let captured = CAPTURED.load(Ordering::Relaxed);
        let hide = should_hide_active_pad_cursor(
            PAD_CURSOR_HIDDEN.load(Ordering::Relaxed), captured, menu_open, on_map, crate::mapmouse::cursor_active(),
        ) || hide_map_arrow(on_map, on_map && crate::mapmouse::cursor_driven(), captured, menu_open);
        if hide && should_hide_pad_cursor(message, lparam, unsafe { wm::GetForegroundWindow() == hwnd }) {
            // SAFETY: foreground client on its window thread. No ShowCursor
            // debt, clipping, warping or replacement of the map input route.
            unsafe { wm::SetCursor(std::ptr::null_mut()) };
            return true;
        }
    }

    if matches!(
        message,
        wm::WM_RBUTTONDOWN | wm::WM_MBUTTONDOWN | wm::WM_XBUTTONDOWN | wm::WM_MOUSEWHEEL
    ) {
        // Any mouse button or the wheel takes control back from the pad, as the left does.
        PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
    }

    if !menu_open && !on_map && CAPTURED.load(Ordering::Relaxed) {
        check_capture_clip(hwnd, message, wparam, now);
    }

    match message {
        wm::WM_KILLFOCUS => {
            MAP_RELEASED.store(false, Ordering::Relaxed);
            MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
            PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
            MAP_RAW_DX.store(0, Ordering::Relaxed);
            MAP_RAW_DY.store(0, Ordering::Relaxed);
            crate::mapmouse::on_focus_lost();
            set_capture(hwnd, false);
            false
        }
        wm::WM_ACTIVATE => {
            if (wparam & 0xFFFF) == 0 {
                MAP_RELEASED.store(false, Ordering::Relaxed);
                MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
                PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
                MAP_RAW_DX.store(0, Ordering::Relaxed);
                MAP_RAW_DY.store(0, Ordering::Relaxed);
                crate::mapmouse::on_focus_lost();
                set_capture(hwnd, false);
            }
            false
        }
        wm::WM_LBUTTONDOWN => {
            PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
            if menu_open || REBIND_CAPTURING.load(Ordering::Relaxed) {
                return false;
            }
            if !CAPTURED.load(Ordering::Relaxed) && super::maps_keys() {
                MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
                set_capture(hwnd, true);
                return true;
            }
            MOUSE_BUTTONS.fetch_or(MB_LEFT, Ordering::Relaxed);
            false
        }
        wm::WM_LBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_LEFT, Ordering::Relaxed);
            false
        }
        wm::WM_RBUTTONDOWN => {
            // Reacquire on aim, before a subsequent shoot click would be
            // consumed for capture. Never latch a button from a free cursor.
            if menu_open || REBIND_CAPTURING.load(Ordering::Relaxed) {
                return false;
            }
            if !CAPTURED.load(Ordering::Relaxed) {
                // SAFETY: window identity query only.
                let foreground = !hwnd.is_null() && unsafe { wm::GetForegroundWindow() == hwnd };
                if !resume_aim(foreground, on_map, MANUAL_CURSOR.load(Ordering::Relaxed),
                    super::maps_keys(), MENU_CAPTURE.load(Ordering::Relaxed) == MENU_CAP_F10_PENDING)
                    || crate::vehicle::is_pause_menu_open()
                    || !right_click_aims(&load_config())
                {
                    return false;
                }
                MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
                set_capture(hwnd, true);
            }
            MOUSE_BUTTONS.fetch_or(MB_RIGHT, Ordering::Relaxed);
            false
        }
        wm::WM_RBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_RIGHT, Ordering::Relaxed);
            false
        }
        wm::WM_MBUTTONDOWN => {
            if REBIND_CAPTURING.load(Ordering::Relaxed) {
                REBIND_MOUSE_VK.store(0x04, Ordering::Relaxed);
                return true;
            }
            MOUSE_BUTTONS.fetch_or(MB_MIDDLE, Ordering::Relaxed);
            false
        }
        wm::WM_MBUTTONUP => {
            MOUSE_BUTTONS.fetch_and(!MB_MIDDLE, Ordering::Relaxed);
            false
        }
        wm::WM_XBUTTONDOWN => {
            let hi = (wparam >> 16) as u16;
            if REBIND_CAPTURING.load(Ordering::Relaxed) {
                if hi == 1 {
                    REBIND_MOUSE_VK.store(0x05, Ordering::Relaxed);
                    return true;
                } else if hi == 2 {
                    REBIND_MOUSE_VK.store(0x06, Ordering::Relaxed);
                    return true;
                }
            }
            if hi == 1 {
                MOUSE_BUTTONS.fetch_or(MB_X1, Ordering::Relaxed);
            } else if hi == 2 {
                MOUSE_BUTTONS.fetch_or(MB_X2, Ordering::Relaxed);
            }
            false
        }
        wm::WM_XBUTTONUP => {
            let hi = (wparam >> 16) as u16;
            if hi == 1 {
                MOUSE_BUTTONS.fetch_and(!MB_X1, Ordering::Relaxed);
            } else if hi == 2 {
                MOUSE_BUTTONS.fetch_and(!MB_X2, Ordering::Relaxed);
            }
            false
        }
        wm::WM_MOUSEWHEEL => {
            if CAPTURED.load(Ordering::Relaxed) {
                let delta = ((wparam >> 16) as u16) as i16;
                let signed = if WHEEL_INVERT.load(Ordering::Relaxed) {
                    -i32::from(delta)
                } else {
                    i32::from(delta)
                };
                WHEEL_ACCUM.fetch_add(signed, Ordering::Relaxed);
            }
            false
        }
        wm::WM_SYSKEYDOWN => {
            // On Windows, F10 delivers WM_SYSKEYDOWN rather than WM_KEYDOWN.
            // Release capture when opening the menu and mark it to re-capture on close.
            if wparam == 0x79 /* VK_F10 */ && CAPTURED.load(Ordering::Relaxed) && !menu_open {
                set_capture(hwnd, false);
                MENU_CAPTURE.store(MENU_CAP_F10_PENDING, Ordering::Relaxed);
            }
            false
        }
        wm::WM_KEYDOWN => {
            // F10 releases mouse capture cleanly (and re-captures on close); F5 toggles force on-foot mode,
            // F6 toggles cursor capture, F8 cycles vehicle camera auto-center when hooked,
            // and '[' / ']' adjust look sensitivity live.
            let is_repeat = (lparam & (1 << 30)) != 0;
            if wparam == 0x79 /* VK_F10 */ {
                if CAPTURED.load(Ordering::Relaxed) && !menu_open {
                    set_capture(hwnd, false);
                    MENU_CAPTURE.store(MENU_CAP_F10_PENDING, Ordering::Relaxed);
                }
            } else if !is_repeat
                && !menu_open
                && !REBIND_CAPTURING.load(Ordering::Relaxed)
            {
                if wparam == 0x74 /* VK_F5 */ {
                    let next = !FORCE_ON_FOOT_MODE.fetch_xor(true, Ordering::SeqCst);
                    tracing::info!(active = next, "mouse: force on-foot mode toggled (F5)");
                    return true;
                } else if wparam == 0x75 /* VK_F6 */ {
                    MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
                    let next = !CAPTURED.load(Ordering::Relaxed);
                    MANUAL_CURSOR.store(!next, Ordering::Relaxed);
                    set_capture(hwnd, next);
                    return true;
                } else if wparam == 0x77 /* VK_F8 */
                    && crate::vehicle::auto_center_hook_active()
                {
                    let next = crate::vehicle::cycle_auto_center();
                    let _ = set_vehicle_auto_center_mode(next);
                    return true;
                } else if CAPTURED.load(Ordering::Relaxed) {
                    if wparam == 0xDB /* '[' */ {
                        let next = adjust_sensitivity(1.0 / 1.15);
                        tracing::info!(sensitivity = next, "mouse sensitivity decreased");
                        return true;
                    } else if wparam == 0xDD /* ']' */ {
                        let next = adjust_sensitivity(1.15);
                        tracing::info!(sensitivity = next, "mouse sensitivity increased");
                        return true;
                    }
                }
            }
            false
        }
        wm::WM_INPUT => {
            if !CAPTURED.load(Ordering::Relaxed) {
                return false;
            }
            let mut raw = std::mem::MaybeUninit::<RAWINPUT>::zeroed();
            let mut size = size_of::<RAWINPUT>() as u32;
            let got = unsafe {
                GetRawInputData(
                    lparam as HRAWINPUT,
                    RID_INPUT,
                    raw.as_mut_ptr().cast(),
                    &mut size,
                    size_of::<RAWINPUTHEADER>() as u32,
                )
            };
            if got != u32::MAX {
                let raw = unsafe { raw.assume_init() };
                if raw.header.dwType == RIM_TYPEMOUSE as u32 {
                    let m = unsafe { raw.data.mouse };
                    if (m.usFlags & 1) == 0 {
                        if on_map && !crate::mapmouse::wheel_only() {
                            if map_raw_motion_activates(&MAP_RAW_DX, &MAP_RAW_DY, m.lLastX, m.lLastY) {
                                PAD_CURSOR_HIDDEN.store(false, Ordering::Relaxed);
                                set_capture(hwnd, false);
                                MAP_RELEASED.store(true, Ordering::Relaxed);
                                crate::mapmouse::activate_cursor();
                            }
                            return false;
                        }
                        // Relative motion
                        RAW_DX.fetch_add(m.lLastX, Ordering::Relaxed);
                        RAW_DY.fetch_add(m.lLastY, Ordering::Relaxed);
                        if m.lLastX != 0 || m.lLastY != 0 {
                            crate::vehicle::note_mouse_motion();
                        }
                        // The direct camera's share (LARP_MOUSE_CAMERA=direct; nothing otherwise).
                        if !RIGHT_STICK_MOUSE_ACTIVE.load(Ordering::Relaxed) {
                            crate::mousehook::add_motion(m.lLastX, m.lLastY);
                        }
                    }
                }
            }
            false
        }
        _ => false,
    }
}

#[derive(Default)]
struct LookFilter {
    vx: f32,
    vy: f32,
    last: Option<Instant>,
    last_motion: Option<Instant>,
}

static LOOK_FILTER: Mutex<LookFilter> = Mutex::new(LookFilter {
    vx: 0.0,
    vy: 0.0,
    last: None,
    last_motion: None,
});

/// Converts raw mouse counts into a responsive right-stick vector using Darner's
/// velocity-filtered radial deadzone-clear curve (`0.24 + 0.76 * len.min(1.0)`).
/// Clearing the game's ~0.24 right-stick deadzone radially preserves exact aim
/// direction while keeping slow and fast mouse sweeps responsive (Issues #11, #30).
fn smooth_mouse_stick(dx: f32, dy: f32, sens: f32, invert_y: bool) -> (f32, f32) {
    let now = Instant::now();
    let (vx, vy) = {
        let mut f = LOOK_FILTER.lock().unwrap_or_else(|e| e.into_inner());
        let dt = f
            .last
            .replace(now)
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(0.004)
            .clamp(0.001, 0.05);
        if dx != 0.0 || dy != 0.0 {
            f.last_motion = Some(now);
        }
        if f.last_motion
            .is_none_or(|t| now.duration_since(t).as_millis() >= 40)
        {
            f.vx = 0.0;
            f.vy = 0.0;
            return (0.0, 0.0);
        }
        // Exponential smoothing (~20 ms tau, matching Darner's mnk.rs)
        let weight = 1.0 - (-dt / 0.020).exp();
        // Scale so `sensitivity = 1.0` maps ~800 counts/sec to full stick deflection
        // (responsive PC-like feel; scales linearly with `sensitivity` in controls.ini).
        let scale = sens * 0.00125 / dt;
        let y_sign = if invert_y { 1.0 } else { -1.0 };
        let target_x = dx * scale;
        let target_y = dy * y_sign * scale;
        f.vx += weight * (target_x - f.vx);
        f.vy += weight * (target_y - f.vy);
        (f.vx, f.vy)
    };

    let length = vx.hypot(vy);
    if length <= 0.001 {
        return (0.0, 0.0);
    }
    // Darner radial deadzone clear (0.24 floor, linear to 1.0) preserving exact angle.
    let gain = (0.24 + 0.76 * length.min(1.0)) / length;
    ((vx * gain).clamp(-1.0, 1.0), (vy * gain).clamp(-1.0, 1.0))
}

fn bound_vk_held(keys: &[KeyState], mb: u32, vk: u8) -> bool {
    match vk {
        0x01 => mb & MB_LEFT != 0,
        0x02 => mb & MB_RIGHT != 0,
        0x04 => mb & MB_MIDDLE != 0,
        0x05 => mb & MB_X1 != 0,
        0x06 => mb & MB_X2 != 0,
        _ => key_held(keys, vk),
    }
}

fn any_bound_vk_held(keys: &[KeyState], mb: u32, vks: &[u8]) -> bool {
    vks.iter().any(|&vk| bound_vk_held(keys, mb, vk))
}

/// Whether `vk` names a mouse button (Mouse1..Mouse5), not a keyboard key.
fn is_mouse_vk(vk: u8) -> bool {
    matches!(vk, 0x01 | 0x02 | 0x04 | 0x05 | 0x06)
}

/// `F5` temporarily overrides `keyboard_driving` back to on-foot bindings
/// (useful in scripted vehicle seats where the game expects normal prompts).
static FORCE_ON_FOOT_MODE: AtomicBool = AtomicBool::new(false);

fn keyboard_right_stick(cfg: &Bindings, on: impl Fn(&[u8]) -> f32) -> (f32, f32) {
    normalize_unit_circle(on(&cfg.rs_right) - on(&cfg.rs_left), on(&cfg.rs_up) - on(&cfg.rs_down))
}

// This state shares the drive ramp lock. Only keyboard directions enter
// it. The mouse, radial picker and physical controller keep their own input.
type Stick = (f32, f32);

#[derive(Default)]
struct KeySticks {
    last: Option<Instant>,
    left: Stick,
    right: Stick,
}

impl KeySticks {
    // A vehicle prompt can ask the left stick to hold a position while
    // the right returns to centre. Keep precision for that entire hold,
    // but return ordinary driving to the steering ramps without a tail.
    fn accepts_input(driving: bool, fine: bool, right_active: bool) -> bool {
        !driving || fine || right_active
    }

    fn approach(pos: Stick, keys: Stick, dt: f32, fine: bool) -> Stick {
        let (x, y) = normalize_unit_circle(keys.0, keys.1);
        let limit = if fine { 0.50 } else { 1.0 };
        let dx = limit * x - pos.0;
        let dy = limit * y - pos.1;
        let distance = dx.hypot(dy);
        let rest = keys == (0.0, 0.0);
        let step = if rest {
            dt * 8.0
        } else if pos == (0.0, 0.0) {
            // A short tap starts close to the centre, independent of FPS.
            if fine { 0.16 } else { 0.22 }
        } else {
            let reversing = pos.0 * x + pos.1 * y < 0.0;
            dt * if reversing { 6.0 } else if fine { 1.0 } else { 2.6 }
        };
        if distance <= step {
            (limit * x, limit * y)
        } else {
            let scale = step / distance;
            (pos.0 + dx * scale, pos.1 + dy * scale)
        }
    }

    fn poll(&mut self, now: Instant, enabled: bool, fine: bool, left: Stick, right: Stick) -> Option<(Stick, Stick)> {
        let elapsed = self.last.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32());
        if !enabled || elapsed > 0.25 {
            *self = Self::default();
        }
        // Left alone never changes ordinary movement. In a two-stick
        // prompt it can continue independently until both keys are up.
        if !enabled || (self.last.is_none() && right == (0.0, 0.0) && !(fine && left != (0.0, 0.0))) {
            return None;
        }
        let dt = elapsed.min(0.08);
        self.left = Self::approach(self.left, left, dt, fine);
        self.right = Self::approach(self.right, right, dt, fine);
        if self.left == (0.0, 0.0) && self.right == (0.0, 0.0)
            && left == (0.0, 0.0) && right == (0.0, 0.0)
        {
            self.last = None;
            return None;
        }
        self.last = Some(now);
        Some((self.left, self.right))
    }
}

fn normalize_unit_circle(x: f32, y: f32) -> (f32, f32) {
    let len = x.hypot(y);
    if len > 1.0 { (x / len, y / len) } else { (x, y) }
}

fn eval_buttons(
    cfg: &Bindings,
    keys: &[KeyState],
    mb: u32,
    driving: bool,
    cinematic: bool,
    direct_active: bool,
) -> u32 {
    let radio = driving && any_bound_vk_held(keys, mb, &cfg.radio_vks);
    routed_buttons(cfg, keys, mb, driving, cinematic, direct_active, radio)
}

fn suppressed_for_lean(vk: u8, ctrl_is_cruise: bool) -> bool {
    matches!(vk, 0x10 | 0xA0 | 0xA1) || (!ctrl_is_cruise && matches!(vk, 0x11 | 0xA2 | 0xA3))
}

fn routed_buttons(
    cfg: &Bindings, keys: &[KeyState], mb: u32, driving: bool, cinematic: bool,
    direct_active: bool, radio_held: bool,
) -> u32 {
    // Horn / radio / headlights keys act only at the wheel; their on-foot action stays on foot.
    // Cruise modifier (`drive_cruise`, default Ctrl) only suppresses its regular binding (`B`,
    // which is also phone Back / hang up) while throttle (`move_up`) is held, so pressing Ctrl
    // inside a car to back out of the phone or hang up a call works as prompted on screen.
    let in_vehicle = driving;
    let gas_held = any_bound_vk_held(keys, mb, &cfg.move_up);
    let cruise_active = in_vehicle && gas_held;
    let vehicle_key = |vk| {
        cfg.horn_vks.contains(&vk)
            || cfg.radio_vks.contains(&vk)
            || cfg.headlights_vks.contains(&vk)
            || (cruise_active && cfg.cruise_vks.contains(&vk))
    };
    // At the wheel Shift leans forward; Ctrl leans back only when it is not used as `drive_cruise`.
    // The configurable handbrake key (default Space) acts as Xbox A handbrake instead of its
    // on-foot binding — yielding back to Xbox X in Cinematic Camera for Auto Drive.
    let ctrl_is_cruise = cfg.cruise_vks.iter().any(|&k| matches!(k, 0x11 | 0xA2 | 0xA3));
    let lean_key = |vk| suppressed_for_lean(vk, ctrl_is_cruise);
    let handbrake_active = driving && !cinematic && cfg.handbrake_vk != 0;
    let mut buttons = cfg
        .buttons
        .iter()
        .filter(|&&(vk, _)| {
            !(driving && lean_key(vk))
                && !(handbrake_active && vk == cfg.handbrake_vk)
                // Horn / radio keys do that, not their on-foot action, at the wheel.
                && !(in_vehicle && vehicle_key(vk))
                // While holding radio wheel (Q), E cycles to the next station (RB) instead of melee/X.
                && !(radio_held && vk == b'E')
                && bound_vk_held(keys, mb, vk)
        })
        .fold(0u32, |all, &(_, bit)| all | bit);
    if in_vehicle {
        if any_bound_vk_held(keys, mb, &cfg.horn_vks) {
            buttons |= LEFT_STICK;
        }
        // D-pad Left is radio on foot and the indicator / vehicle menu at the wheel.
        if radio_held {
            buttons |= LEFT;
            // Q is held to keep the radio wheel open, so E serves as RB (next station) beside Tab (LB).
            if bound_vk_held(keys, mb, b'E') {
                buttons |= RIGHT_SHOULDER;
            }
        }
        if any_bound_vk_held(keys, mb, &cfg.headlights_vks) {
            buttons |= B;
        }
    }
    if handbrake_active && bound_vk_held(keys, mb, cfg.handbrake_vk) {
        buttons |= A;
    }

    if cfg.focus_vks.iter().copied().any(|vk| !(driving && vehicle_key(vk)) && bound_vk_held(keys, mb, vk)) {
        buttons |= LEFT_STICK | RIGHT_STICK;
    }

    let mouse_claimed = |vk: u8| {
        cfg.buttons.iter().any(|&(k, _)| k == vk)
            || cfg.focus_vks.contains(&vk)
            || (handbrake_active && cfg.handbrake_vk == vk)
            || (direct_active && cfg.right_stick_mouse_vk == vk)
            || cfg.left_trigger_vk == vk
            || cfg.right_trigger_vk == vk
            || cfg.walk_vks.contains(&vk)
            || cfg.left_drag_vks.contains(&vk)
            || cfg.right_drag_vks.contains(&vk)
            || (in_vehicle && vehicle_key(vk))
    };
    if mb & MB_MIDDLE != 0 && !mouse_claimed(0x04) {
        buttons |= RIGHT_STICK;
    }
    if mb & MB_X1 != 0 && !mouse_claimed(0x05) {
        buttons |= LEFT_SHOULDER;
    }
    if mb & MB_X2 != 0 && !mouse_claimed(0x06) {
        buttons |= RIGHT_SHOULDER;
    }
    buttons
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct DriveTuning {
    pedal_ms: u32,
    steer_ms: u32,
    cruise_scale: f32,
}

impl DriveTuning {
    const DEFAULT: Self = Self { pedal_ms: 400, steer_ms: 140, cruise_scale: 0.48 };

    fn from_ini(entries: &HashMap<String, String>, env: impl Fn(&str) -> Option<String>) -> Self {
        let duration = |key: &str, var: &str, default| {
            let parse = |s: &str| s.trim().parse::<u32>().ok();
            entries.get(key).and_then(|s| parse(s)).or_else(|| env(var).and_then(|s| parse(&s))).unwrap_or(default)
        };
        let scale = |s: &str| s.trim().parse::<f32>().ok().filter(|v| v.is_finite() && (0.0..=1.0).contains(v));
        Self {
            pedal_ms: duration("drive_ramp_ms", "LARP_DRIVE_RAMP_MS", Self::DEFAULT.pedal_ms),
            steer_ms: duration("drive_steer_ramp_ms", "LARP_DRIVE_STEER_RAMP_MS", Self::DEFAULT.steer_ms),
            cruise_scale: entries.get("drive_cruise_scale").and_then(|s| scale(s))
                .or_else(|| env("LARP_DRIVE_CRUISE_SCALE").and_then(|s| scale(&s)))
                .unwrap_or(Self::DEFAULT.cruise_scale),
        }
    }
}

static DRIVE_TUNING: OnceLock<DriveTuning> = OnceLock::new();

#[derive(Default)]
struct DriveRamps {
    aim_owned: bool,
    gas: Option<Instant>,
    brake: Option<Instant>,
    turn: Option<Instant>,
    direction: i8,
}

static KEY_RAMPS: Mutex<(DriveRamps, KeySticks)> = Mutex::new((
    DriveRamps { aim_owned: false, gas: None, brake: None, turn: None, direction: 0 },
    KeySticks { last: None, left: (0.0, 0.0), right: (0.0, 0.0) },
));

fn held_ramp(start: &mut Option<Instant>, held: bool, now: Instant, ms: u32, floor: f32, target: f32) -> f32 {
    if !held {
        *start = None;
        return 0.0;
    }
    let elapsed = now.saturating_duration_since(*start.get_or_insert(now));
    let progress = if ms == 0 { 1.0 } else { (elapsed.as_secs_f32() * 1000.0 / ms as f32).min(1.0) };
    floor + (target - floor) * progress
}

impl DriveRamps {
    // A shot following a held aim must not become RB just because the
    // director changed. Never acquire this override in normal driving.
    fn keep_aim(&mut self, explicit_pair: bool, mb: u32, cinematic: bool, allowed: bool) -> bool {
        let acquire = cinematic && mb & MB_RIGHT != 0;
        let continue_shot = self.aim_owned && mb & (MB_RIGHT | MB_LEFT) != 0;
        self.aim_owned = explicit_pair && allowed && (acquire || continue_shot);
        self.aim_owned
    }

    fn apply(&mut self, cfg: &Bindings, tuning: DriveTuning, keys: &[KeyState], mb: u32, now: Instant,
             driving: bool, radial_wheel_active: bool, cinematic: bool, pad: &mut PadState) {
        if !driving {
            *self = Self::default();
            super::taps::set_pedals(false, false);
            return;
        }
        let held = |vks: &[u8]| any_bound_vk_held(keys, mb, vks);
        let cruise = held(&cfg.cruise_vks);
        let cap = if cruise { tuning.cruise_scale } else { 1.0 };
        let gas_down = held(&cfg.move_up);
        let brake_down = held(&cfg.move_down);
        let gas = held_ramp(&mut self.gas, gas_down, now, tuning.pedal_ms, 0.22_f32.min(cap), cap);
        let brake = held_ramp(&mut self.brake, brake_down, now, tuning.pedal_ms, 0.22, 1.0);
        let direction = i8::from(held(&cfg.move_right)) - i8::from(held(&cfg.move_left));
        if direction != self.direction {
            self.turn = None;
            self.direction = direction;
        }
        pad.left_x = f32::from(direction) * held_ramp(&mut self.turn, direction != 0, now, tuning.steer_ms, 0.0, 1.0);
        let lean = |modifier| {
            keys.iter().any(|key| {
                normalize_rebind_vk(key.virtual_key) == modifier
                    && !cfg.cruise_vks.contains(&modifier)
                    && !cfg.cruise_vks.contains(&key.virtual_key)
            })
        };
        pad.left_y = f32::from(lean(0x10)) - f32::from(lean(0x11));

        // Cinematic speed prompts keep the mouse triggers. In normal driving,
        // LMB fires RB and the dedicated trigger keys remain independent of W/S.
        if !cinematic && !self.aim_owned {
            pad.left_trigger = f32::from(key_held(keys, cfg.left_trigger_vk));
            pad.right_trigger = f32::from(key_held(keys, cfg.right_trigger_vk));
            if !radial_wheel_active && mb & MB_LEFT != 0 {
                pad.buttons |= RIGHT_SHOULDER;
            }
        }
        super::taps::set_pedals(brake_down && pad.left_trigger == 0.0, gas_down && pad.right_trigger == 0.0);
        pad.left_trigger = pad.left_trigger.max(brake);
        pad.right_trigger = pad.right_trigger.max(gas);
    }
}

/// The game's stick dead zone, cleared radially for the puzzle drag (as the
/// mouse-look curve does) so a small drag already registers its direction.
const DRAG_DEAD_ZONE: f32 = 0.24;
/// Drags shorter than this (stick units) stay centered.
const DRAG_REST: f32 = 0.02;
const DEFAULT_DRAG_RANGE: f32 = 400.0;

/// `stick_drag_range` / `LARP_STICK_DRAG_RANGE`: mouse counts from the center
/// to a full stick (400 by default: about half an inch at 800 DPI).
static DRAG_RANGE_BITS: AtomicU32 = AtomicU32::new(0);
/// `flight_mouse` / `LARP_FLIGHT_MOUSE` (off by default): in the pilot's seat
/// (with flight keys bound) the mouse flies (pitch / roll on the left stick)
/// instead of turning the camera, like the classic PC "mouse control for flying".
static FLIGHT_MOUSE: AtomicBool = AtomicBool::new(false);

/// Where the puzzle drag has put each stick (raw, before the dead-zone clear).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DragSticks {
    left: Option<(f32, f32)>,
    right: Option<(f32, f32)>,
    /// The right stick while the weapon / equipment wheel is open.
    wheel: Option<(f32, f32)>,
}

static DRAG: Mutex<DragSticks> = Mutex::new(DragSticks { left: None, right: None, wheel: None });

/// The stick's place after `dx`, `dy` mouse counts: `range` counts make a
/// full stick, mouse up is stick up (unless `invert_y`), and it stays inside
/// the unit circle, so circling the mouse turns the stick round its rim.
fn drag_step(pos: (f32, f32), dx: f32, dy: f32, range: f32, invert_y: bool) -> (f32, f32) {
    let y_sign = if invert_y { 1.0 } else { -1.0 };
    normalize_unit_circle(pos.0 + dx / range, pos.1 + dy * y_sign / range)
}

/// The stick a drag place gives the game: centered while short, else its
/// direction kept and its length lifted past the dead zone.
fn drag_output(pos: (f32, f32)) -> (f32, f32) {
    let len = pos.0.hypot(pos.1);
    if len < DRAG_REST {
        return (0.0, 0.0);
    }
    let out = DRAG_DEAD_ZONE + (1.0 - DRAG_DEAD_ZONE) * len.min(1.0);
    (pos.0 / len * out, pos.1 / len * out)
}

/// Advances one stick's drag: held, it starts at the center and follows the
/// mouse; released, it is gone (the stick recenters).
fn advance_drag(slot: &mut Option<(f32, f32)>, held: bool, dx: f32, dy: f32, range: f32, invert_y: bool) -> Option<(f32, f32)> {
    if !held {
        *slot = None;
        return None;
    }
    let pos = drag_step(slot.unwrap_or((0.0, 0.0)), dx, dy, range, invert_y);
    *slot = Some(pos);
    Some(drag_output(pos))
}

/// Whether the mouse places the right stick on the open weapon / equipment
/// wheel: outside the vehicle radio context, while the
/// mouse is captured, and not on the map, while the right-stick key (Alt)
/// is held or while the mouse flies.
fn wheel_aims(
    wheel_open: bool,
    captured: bool,
    map_open: bool,
    rs_mouse_held: bool,
    flight_mouse: bool,
    in_vehicle: bool,
) -> bool {
    wheel_open && captured && !map_open && !rs_mouse_held && !flight_mouse && !in_vehicle
}

fn drag_range() -> f32 {
    match DRAG_RANGE_BITS.load(Ordering::Relaxed) {
        0 => DEFAULT_DRAG_RANGE,
        bits => f32::from_bits(bits),
    }
}

/// `eval_buttons` in the pilot's seat: keys bound to flying do that only.
fn eval_flight_buttons(cfg: &Bindings, keys: &[KeyState], mb: u32, direct_active: bool) -> u32 {
    let mut free = Bindings {
        buttons: cfg.buttons.iter().copied().filter(|&(vk, _)| !cfg.flight.claims(vk)).collect(),
        focus_vks: cfg.focus_vks.iter().copied().filter(|&vk| !cfg.flight.claims(vk)).collect(),
        ..cfg.clone()
    };
    // A mouse button bound to flying does not also press its stand-in pad button.
    let mut mb_free = mb;
    for (vk, bit) in [(0x04, MB_MIDDLE), (0x05, MB_X1), (0x06, MB_X2)] {
        if cfg.flight.claims(vk) {
            mb_free &= !bit;
        }
    }
    free.walk_vks.clear();
    eval_buttons(&free, keys, mb_free, false, false, direct_active)
}

/// The pilot's-seat keys on the pad the game's aircraft read (RT / LT throttle
/// or climb / descend, X / B yaw, the left stick pitch and roll, RB fire, L3
/// the landing gear). Move keys that are not flight
/// keys still move the left stick; LMB / RMB stay RT / LT.
#[allow(clippy::too_many_arguments)]
fn apply_flight_overrides(
    cfg: &Bindings,
    keys: &[KeyState],
    mb: u32,
    buttons: &mut u32,
    left_trigger: &mut f32,
    right_trigger: &mut f32,
    left_x: &mut f32,
    left_y: &mut f32,
) {
    let f = &cfg.flight;
    let held = |vks: &[u8]| -> f32 { if any_bound_vk_held(keys, mb, vks) { 1.0 } else { 0.0 } };
    let free = |vks: &[u8]| -> f32 {
        if vks.iter().any(|&vk| !f.claims(vk) && bound_vk_held(keys, mb, vk)) { 1.0 } else { 0.0 }
    };
    *left_x = (held(&f.roll_right) - held(&f.roll_left) + free(&cfg.move_right) - free(&cfg.move_left)).clamp(-1.0, 1.0);
    *left_y = (held(&f.pitch_down) - held(&f.pitch_up) + free(&cfg.move_up) - free(&cfg.move_down)).clamp(-1.0, 1.0);
    *right_trigger = right_trigger.max(held(&f.throttle_up));
    *left_trigger = left_trigger.max(held(&f.throttle_down));
    // the game's aircraft scheme (as documented in upstream PRs #482 and #794):
    // yaw left / right are X / B, fire is RB, the landing gear is L3.
    if held(&f.yaw_left) > 0.0 {
        *buttons |= X;
    }
    if held(&f.yaw_right) > 0.0 {
        *buttons |= B;
    }
    if held(&f.fire) > 0.0 {
        *buttons |= RIGHT_SHOULDER;
    }
    if held(&f.gear) > 0.0 {
        *buttons |= LEFT_STICK;
    }
}

/// Of a key axis and a mouse axis, the one pushed further.
fn stronger(key: f32, mouse: f32) -> f32 {
    if mouse.abs() > key.abs() { mouse } else { key }
}

fn movement_pad(cfg: &Bindings, keys: &[KeyState], mb: u32, buttons: u32) -> PadState {
    let axis = |positive, negative| {
        f32::from(any_bound_vk_held(keys, mb, positive)) - f32::from(any_bound_vk_held(keys, mb, negative))
    };
    // Triggers: a mouse-button bind (e.g. `rt = Mouse4`) is read from the
    // mouse buttons; the hard LMB/RMB claims only stand while that trigger
    // is not itself bound to a mouse button, so rebinding a trigger frees
    // the mouse button it used to own.
    let bound_trigger = |vk, hard_bit| {
        f32::from(bound_vk_held(keys, mb, vk) || (!is_mouse_vk(vk) && mb & hard_bit != 0))
    };
    PadState {
        left_trigger: bound_trigger(cfg.left_trigger_vk, MB_RIGHT),
        right_trigger: bound_trigger(cfg.right_trigger_vk, MB_LEFT),
        left_x: axis(&cfg.move_right, &cfg.move_left),
        left_y: axis(&cfg.move_up, &cfg.move_down),
        buttons,
        ..Default::default()
    }
}

// The window path only latches edges. A repeated WM_KEYDOWN from a held
// accelerator is not navigation. Unknown bindings fail closed.
fn map_message(vk: u8, mapped: bool, released: bool) -> u8 {
    match vk {
        0x0D => 1,
        0x08 | 0x1B => 2,
        _ if mapped => if released { 4 } else { 0 },
        0x7B => 0,
        _ => 3,
    }
}

#[derive(Clone, Copy, Default)]
struct MapKeys([u64; 4]);

impl MapKeys {
    fn sample(keys: &[KeyState]) -> Self {
        let mut mask = Self::default();
        for k in keys {
            let v = k.virtual_key;
            mask.0[usize::from(v / 64)] |= 1u64 << (v % 64);
        }
        mask
    }

    fn navigation(self, cfg: &Bindings, keys: &[KeyState]) -> bool {
        keys.iter().any(|k| {
            let v = k.virtual_key;
            if cfg.map_vks.iter().any(|&key| overlaps_key(key, v)) { return false; }
            // A movement key with a second, digital binding is ambiguous.
            if cfg.buttons.iter().any(|&(key, _)| overlaps_key(key, v)) { return true; }
            if v == 0x7B { return false; }
            self.0[usize::from(v / 64)] & (1u64 << (v % 64)) == 0
                || ![&cfg.move_up, &cfg.move_down, &cfg.move_left, &cfg.move_right]
                    .iter().any(|axis| axis.iter().any(|&key| overlaps_key(key, v)))
        })
    }
}

/// M opens the map as the pad's View button does, not through the pause menu; the title shows it
/// with its list of missions out, which one press of Left folds. Each button is pressed once.
#[derive(Default)]
struct MapShortcut {
    previous: MapKeys,
    sampled: Option<Instant>,
    prev_down: bool,
    suppress: bool,
    start: Option<Instant>,
    /// Since when the map is seen, and since when it is not again.
    seen: Option<Instant>,
    lost: Option<Instant>,
    fold: Option<Instant>,
    /// The pad is not held at rest: the title is only waited for.
    released: bool,
}

/// How long each button is held, and the map is open before its list is folded.
const MAP_PULSE_MS: u128 = 120;
const MAP_SETTLE_MS: u128 = 400;

#[derive(Clone, Copy, Default)]
struct MapInput {
    down: bool,
    map: bool,
    pause: bool,
    hud: Option<bool>,
    probe: crate::mousehook::PauseProbe,
    frame: u64,
    stop: Option<&'static str>,
}

impl MapShortcut {
    fn finish(&mut self, now: Instant, reason: &'static str) {
        if let Some(start) = self.start.take() {
            let ms = now.saturating_duration_since(start).as_millis() as u64;
            tracing::info!(ms, map = self.seen.is_some(), folded = self.fold.is_some(), reason, "M shortcut finished");
        }
    }

    /// The buttons to give in place of M's own (`Some(0)`: none), or `None` to leave M's.
    fn step(&mut self, input: MapInput, now: Instant) -> Option<u32> {
        let MapInput { down, map, pause, hud, frame, stop, probe } = input;
        let rising = down && !self.prev_down;
        self.prev_down = down;
        self.suppress &= down;
        let idle = self.suppress.then_some(0);
        if let Some(reason) = stop {
            if rising && self.start.is_none() {
                tracing::info!(frame, reason, "M shortcut interrupted at start");
            }
            self.finish(now, reason);
            return idle;
        }
        let age = |t| now.saturating_duration_since(t).as_millis();
        let Some(start) = self.start else {
            // With the map or the pause menu open M stays the Menu button, which closes them.
            if !rising || map {
                return idle;
            }
            if let Some(reason) = probe.danger() {
                tracing::info!(frame, ?probe, reason, "M shortcut unsafe screen");
                return idle;
            }
            if pause || hud != Some(false) {
                tracing::info!(frame, pause, ?hud, ?probe, "M shortcut left to MENU");
                return idle;
            }
            *self = Self { prev_down: true, suppress: true, start: Some(now), ..Self::default() };
            tracing::info!(frame, pulse = "VIEW", "M shortcut started");
            return Some(VIEW);
        };
        if rising {
            self.finish(now, "repeat");
            self.suppress = !(pause || map);
            return self.suppress.then_some(0);
        }
        if map {
            self.lost = None;
            self.seen.get_or_insert_with(|| {
                tracing::info!(ms = age(start) as u64, frame, "M shortcut map open");
                now
            });
        }
        let Some(seen) = self.seen else {
            if age(start) < MAP_PULSE_MS {
                return Some(VIEW);
            }
            self.released = true;
            if age(start) >= 5_000 {
                self.finish(now, "no map");
                return idle;
            }
            return Some(0);
        };
        // (The map's own update can miss a poll or two.)
        if !map && age(*self.lost.get_or_insert(now)) >= 300 {
            self.finish(now, "map closed");
            return idle;
        }
        self.released = false;
        match self.fold {
            None if !map || age(seen) < MAP_SETTLE_MS => Some(0),
            None => {
                tracing::info!(ms = age(start) as u64, frame, pulse = "LEFT", "M shortcut folds the list");
                self.fold = Some(now);
                Some(LEFT)
            }
            Some(t) if age(t) < MAP_PULSE_MS => Some(LEFT),
            Some(_) => {
                self.finish(now, "map open, list folded");
                idle
            }
        }
    }
}

fn shortcut_pad(pad: PadState, isolate: bool) -> PadState {
    if isolate { PadState { buttons: pad.buttons, ..PadState::default() } } else { pad }
}

static MAP_SHORTCUT: std::sync::LazyLock<Mutex<MapShortcut>> =
    std::sync::LazyLock::new(|| Mutex::new(MapShortcut::default()));
// Latch quick manual presses that fall entirely between two input polls.
static MAP_KEY_UP: AtomicBool = AtomicBool::new(false);
static MAP_MANUAL: AtomicU8 = AtomicU8::new(0);
static MAP_PAD_INPUT: AtomicBool = AtomicBool::new(false);
static MAP_ACTIVE: AtomicBool = AtomicBool::new(false);
static MAP_FOCUS_LOST: AtomicBool = AtomicBool::new(false);

// Synthetic MENU/A already have a bounded lifetime. Replaying a pending
// tap after cancellation could activate another row on a later reading.
pub(super) fn map_pulse_pending() -> bool {
    MAP_ACTIVE.load(Ordering::Acquire)
}

pub(super) fn interrupt_map(reason: &'static str) {
    if MAP_ACTIVE.load(Ordering::Relaxed) {
        let mut shortcut = MAP_SHORTCUT.lock().unwrap_or_else(|e| e.into_inner());
        shortcut.finish(Instant::now(), reason);
        shortcut.sampled = None;
        MAP_ACTIVE.store(false, Ordering::Relaxed);
    }
}

/// Holds a short button pulse for mouse-wheel notches while the vehicle radio wheel is open,
/// so every scroll step registers cleanly even at 20-30 native FPS.
#[derive(Default)]
struct RadioWheelPulse {
    owner: WheelPress,
    bit: u32,
    until: Option<Instant>,
}

// The HUD identifies both radials as quick-select. Remember who owned
// the shared press first, including while the HUD catches up with LB.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WheelPress {
    #[default]
    Up,
    Radio,
    Waiting,
    Items,
    Consumed,
}

impl RadioWheelPulse {
    fn route(&mut self, cfg: &Bindings, keys: &[KeyState], mb: u32, driving: bool, open: bool) -> (bool, bool, bool) {
        let held = |vk| bound_vk_held(keys, mb, vk);
        let radio_down = driving && cfg.radio_vks.iter().copied().any(held);
        let lb = driving && (open || radio_down) && cfg.buttons.iter().any(|&(vk, bit)| {
            bit == LEFT_SHOULDER && !cfg.radio_vks.contains(&vk) && held(vk)
        });
        let shared = || cfg.buttons.iter().any(|&(vk, bit)| {
            bit == RIGHT_SHOULDER && cfg.radio_vks.contains(&vk) && held(vk)
        });
        self.owner = match self.owner {
            _ if !radio_down => WheelPress::Up,
            WheelPress::Radio => WheelPress::Radio,
            WheelPress::Consumed => WheelPress::Consumed,
            WheelPress::Up if !lb || !shared() => WheelPress::Radio,
            _ if !lb || !shared() => WheelPress::Consumed,
            _ if open => WheelPress::Items,
            WheelPress::Items => WheelPress::Consumed,
            _ => WheelPress::Waiting,
        };
        let radio = self.owner == WheelPress::Radio;
        (radio, self.owner == WheelPress::Items, open && lb && !radio)
    }

    const PULSE_MS: u64 = 90;

    fn step(&mut self, radio_held: bool, wheel: i32, now: Instant) -> u32 {
        if !radio_held {
            self.bit = 0;
            self.until = None;
            return 0;
        }
        if wheel > 0 {
            self.bit = LEFT_SHOULDER;
            self.until = Some(now + std::time::Duration::from_millis(Self::PULSE_MS));
        } else if wheel < 0 {
            self.bit = RIGHT_SHOULDER;
            self.until = Some(now + std::time::Duration::from_millis(Self::PULSE_MS));
        }
        if self.until.is_some_and(|u| now < u) {
            self.bit
        } else {
            self.bit = 0;
            self.until = None;
            0
        }
    }
}

static RADIO_WHEEL_PULSE: Mutex<RadioWheelPulse> = Mutex::new(RadioWheelPulse { owner: WheelPress::Up, bit: 0, until: None });

fn suppress_manual_motion(filter: &mut LookFilter, now: Instant) {
    *filter = LookFilter { last: Some(now), ..LookFilter::default() };
}

#[test]
fn manual_keyboard_override_releases_without_hidden_mouse_velocity() {
    let t = Instant::now();
    let mut f = LookFilter { vx: -1.0, vy: 1.0, last: None, last_motion: Some(t) };
    suppress_manual_motion(&mut f, t);
    assert_eq!((f.vx, f.vy, f.last_motion, f.last), (0.0, 0.0, None, Some(t)));
}
fn reset_manual_stick(filter: &mut LookFilter, x: &AtomicI32, y: &AtomicI32, preserve: bool) {
    *filter = LookFilter::default();
    if !preserve {
        x.store(0, Ordering::Relaxed);
        y.store(0, Ordering::Relaxed);
    }
}

// The movie's key caps are baked before the seat is known. Explain a pad
// control only. Neither the seat nor a stopped vehicle identifies a mission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SeatKeys {
    pilot: bool,
    keys: [u8; 2],
    ls: u8,
}

static MOVIE_LS: OnceLock<Vec<u8>> = OnceLock::new();

fn seat_key_available(cfg: &Bindings, vk: u8) -> bool {
    (is_mouse_vk(vk) || (8..=254).contains(&vk))
        && !matches!(vk, 0x2C | 0x74..=0x79 | 0x7B | 0xDB | 0xDD)
        && !cfg.map_vks.iter().any(|&key| overlaps_key(vk, key))
}

fn driver_ls(cfg: &Bindings) -> u8 {
    let available = |vk| {
        seat_key_available(cfg, vk)
            && !overlaps_key(vk, cfg.right_stick_mouse_vk)
            && ![&cfg.left_drag_vks, &cfg.right_drag_vks, &cfg.radio_vks]
                .into_iter().flatten().any(|&key| overlaps_key(vk, key))
    };
    if let Some(&key) = cfg.horn_vks.iter().find(|&&key| available(key)) {
        return key;
    }
    // No dedicated key. Only name an LS binding that survives driving
    // suppression even under throttle. A focus chord is not a plain LS.
    let cruise = cfg.cruise_vks.iter().any(|&vk| overlaps_key(vk, 0x11));
    cfg.buttons.iter().find_map(|&(vk, bit)| {
        (bit == LEFT_STICK && !suppressed_for_lean(vk, cruise)
            && !overlaps_key(vk, cfg.handbrake_vk) && available(vk)
            && ![&cfg.cruise_vks, &cfg.headlights_vks, &cfg.focus_vks]
                .into_iter().flatten().any(|&key| overlaps_key(vk, key))).then_some(vk)
    }).unwrap_or(0)
}

fn ls_conflict(cfg: &Bindings, movie: &[u8], keys: &[KeyState], mb: u32, buttons: u32) -> bool {
    buttons & LEFT_STICK == 0 && (any_bound_vk_held(keys, mb, movie)
        || cfg.buttons.iter().any(|&(vk, bit)| bit == LEFT_STICK && bound_vk_held(keys, mb, vk)))
}

#[cfg(any(windows, test))]
fn seat_label(hint: SeatKeys) -> String {
    let [first, second] = hint.keys;
    let mut label = String::new();
    if hint.ls != 0 {
        label = format!("LS  {}", vk_name(hint.ls));
    }
    if first != 0 {
        if !label.is_empty() {
            label.push_str("    ");
        }
        label.push_str(if hint.pilot { "RB  " } else { "RT  " });
        label.push_str(&vk_name(first));
        if second != 0 {
            label.push_str(" / ");
            label.push_str(&vk_name(second));
        }
        // Keep both controls within the existing popup bound.
        if hint.ls != 0 && label.len() > 40 {
            label = format!("LS  {}    RT  {}", vk_name(hint.ls), vk_name(first));
        }
    }
    label
}

// Reject the same physical modifier even when the two rows name it
// differently (for example Alt and Left Alt).
fn overlaps_key(a: u8, b: u8) -> bool {
    let generic = |vk: u8| match vk {
        0xA0..=0xA5 => 0x10 + (vk - 0xA0) / 2,
        _ => vk,
    };
    a == b || generic(a) == b || generic(b) == a
}

fn seat_attempt(cfg: &Bindings, flying: bool, keys: &[KeyState], mb: u32) -> bool {
    if flying {
        cfg.buttons.iter().any(|&(vk, bit)| {
            bit == RIGHT_SHOULDER && bound_vk_held(keys, mb, vk) && cfg.flight.claims(vk)
        })
    } else {
        // Match movement_pad's on-foot mouse trigger, including its
        // hard fallback only when the trigger is not itself a mouse bind.
        let vk = if is_mouse_vk(cfg.right_trigger_vk) { cfg.right_trigger_vk } else { 1 };
        bound_vk_held(keys, mb, vk)
    }
}

fn seat_keys(cfg: &Bindings, pilot: bool) -> Option<SeatKeys> {
    let mut keys = [0; 2];
    let add = |keys: &mut [u8; 2], vk: u8| {
        // Host keyboard range + the five captured mouse buttons. Skip
        // screenshot, perf and settings keys consumed before pad mapping.
        if seat_key_available(cfg, vk)
            && !(pilot && {
                let f = &cfg.flight;
                [&f.yaw_left, &f.yaw_right, &f.gear, &f.throttle_up, &f.throttle_down,
                    &f.pitch_down, &f.pitch_up, &f.roll_left, &f.roll_right]
                    .into_iter().flatten().any(|&key| overlaps_key(vk, key))
            })
            && !keys.contains(&vk)
            && let Some(slot) = keys.iter_mut().find(|k| **k == 0)
        {
            *slot = vk;
        }
    };
    if pilot {
        for &vk in &cfg.flight.fire {
            add(&mut keys, vk);
        }
        for &(vk, bit) in &cfg.buttons {
            if keys[1] != 0 { break; }
            if bit == RIGHT_SHOULDER && !cfg.flight.claims(vk) {
                add(&mut keys, vk);
            }
        }
    } else {
        // DriveRamps uses key_held for the dedicated trigger, but accepts
        // mouse buttons too for the progressive pedal.
        if cfg.right_trigger_vk >= 8 {
            add(&mut keys, cfg.right_trigger_vk);
        }
        for &vk in &cfg.move_up {
            add(&mut keys, vk);
        }
    }
    let ls = if pilot { 0 } else { driver_ls(cfg) };
    (keys[0] != 0 || ls != 0).then_some(SeatKeys { pilot, keys, ls })
}

#[derive(Default)]
pub(super) struct SeatHint {
    route: Option<SeatKeys>,
    down: bool,
    ls_down: bool,
    pending: bool,
    until: u64,
    shown: bool,
    #[cfg(windows)]
    retry: bool,
}

impl SeatHint {
    // An unrelated held trigger or its cooldown cannot swallow the
    // first LS conflict. A held lean never extends a visible notice.
    fn ls_edge(&mut self, conflict: bool) {
        if conflict && !self.ls_down && !self.shown {
            self.until = 0;
        }
        self.ls_down = conflict;
    }

    fn step(&mut self, route: Option<SeatKeys>, down: bool, eligible: bool, now: u64) -> bool {
        let changed = self.route != route;
        let was_shown = self.shown;
        if changed {
            *self = Self { route, ..Self::default() };
        }
        // A held press gets one chance, even if it began during cooldown.
        // A press already covered by a visible hint cannot extend or repeat it.
        if !down {
            self.pending = false;
        } else if !self.down && (!self.shown || now >= self.until) {
            self.pending = true;
        }
        self.down = down;
        if route.is_some() && eligible {
            if self.until == 0 || (self.pending && now >= self.until.saturating_add(6_000_000)) {
                self.until = now.saturating_add(4_000_000);
                self.shown = true;
            }
            self.shown &= now < self.until;
            if self.shown {
                self.pending = false;
            }
        } else {
            self.shown = false;
        }
        was_shown != self.shown || (changed && self.shown)
    }

    pub(super) fn update(&mut self, route: Option<SeatKeys>, down: bool, eligible: bool) {
        let _changed = self.step(route, down, eligible && !crate::settings::is_open(), super::now());
        #[cfg(windows)]
        if _changed || self.retry {
            self.retry = !seat_notice::publish(route.filter(|_| self.shown));
        }
    }
}

// The centered GPU painter may fall back to an opaque copy of its entire
// rectangle. Use only a small owned, click-through Windows label above aim.
#[cfg(any(windows, test))]
fn notice_rect(w: i32, h: i32, chars: usize) -> Option<(i32, i32, i32, i32)> {
    if chars > 40 || h < 160 {
        return None;
    }
    let width = chars as i32 * 12 + 24;
    (w >= width + 16).then(|| ((w - width) / 2, h / 8, width, 30))
}

#[cfg(windows)]
mod seat_notice {
    use super::{SeatKeys, notice_rect, seat_label};
    use std::cell::Cell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    const REFRESH: u32 = wm::WM_APP + 0x56;
    static OWNER: AtomicUsize = AtomicUsize::new(0);
    static CURRENT: Mutex<Option<SeatKeys>> = Mutex::new(None);
    thread_local! { static POPUP: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) }; }

    // Polling holds the input lock. Never call a window procedure synchronously here.
    pub(super) fn publish(keys: Option<SeatKeys>) -> bool {
        *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = keys;
        let owner = OWNER.load(Ordering::Acquire) as HWND;
        if !owner.is_null() {
            // SAFETY: asynchronous notification only, no pointers in the message.
            return unsafe { wm::PostMessageW(owner, REFRESH, 0, 0) != 0 };
        }
        keys.is_none()
    }

    pub(super) fn capture(hwnd: HWND, on: bool) {
        if on {
            OWNER.store(hwnd as usize, Ordering::Release);
        } else if OWNER.compare_exchange(hwnd as usize, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = None;
            dismiss(hwnd);
        }
    }

    fn dismiss(hwnd: HWND) {
        let popup = POPUP.replace(std::ptr::null_mut());
        // SAFETY: only the owning window thread creates and destroys the label.
        unsafe {
            if !popup.is_null() && wm::GetWindow(popup, wm::GW_OWNER) == hwnd {
                wm::DestroyWindow(popup);
            }
        }
    }

    pub(super) fn message(hwnd: HWND, msg: u32) -> bool {
        if msg == wm::WM_NCDESTROY {
            capture(hwnd, false);
        }
        if !matches!(msg, REFRESH | wm::WM_MOVE | wm::WM_SIZE | wm::WM_KILLFOCUS) {
            return false;
        }
        if OWNER.load(Ordering::Acquire) == hwnd as usize && !hwnd.is_null() {
            dismiss(hwnd);
            let keys = *CURRENT.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(keys) = keys
                && msg != wm::WM_KILLFOCUS && super::mouse_captured() && !crate::settings::is_open()
            {
                show(hwnd, keys);
            }
        }
        msg == REFRESH
    }

    fn show(hwnd: HWND, hint: SeatKeys) {
        let label = seat_label(hint);
        let text: Vec<u16> = label.encode_utf16().chain([0]).collect();
        let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
        let mut rect = RECT::default();
        // SAFETY: on the title window thread, valid output storage, nul-terminated
        // strings copied by the system STATIC control. No callback or borrowed data.
        unsafe {
            if wm::GetForegroundWindow() != hwnd || wm::IsIconic(hwnd) != 0
                || wm::GetClientRect(hwnd, &mut rect) == 0 {
                return;
            }
            let Some((x, y, w, h)) = notice_rect(rect.right, rect.bottom, label.len()) else { return };
            let mut at = POINT { x, y };
            if ClientToScreen(hwnd, &mut at) == 0 { return; }
            const CENTERED: u32 = 0x0001 | 0x0200; // SS_CENTER | SS_CENTERIMAGE
            let popup = wm::CreateWindowExW(
                wm::WS_EX_NOACTIVATE | wm::WS_EX_TOOLWINDOW | wm::WS_EX_TRANSPARENT | wm::WS_EX_LAYERED,
                class.as_ptr(), text.as_ptr(), wm::WS_POPUP | CENTERED,
                at.x, at.y, w, h, hwnd, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null(),
            );
            if popup.is_null() { return; }
            if wm::SetLayeredWindowAttributes(popup, 0, 225, wm::LWA_ALPHA) == 0 {
                wm::DestroyWindow(popup);
                return;
            }
            POPUP.set(popup);
            wm::ShowWindow(popup, wm::SW_SHOWNOACTIVATE);
        }
    }
}

/// Builds a `PadState` from PC Mouse & Keyboard when `LARP_CONTROLS=mnk` or mouse is captured.
pub(super) fn mnk_pad(keys: &[KeyState], hint: &mut SeatHint) -> PadState {
    let cfg = load_config();
    let direct_active = crate::mousehook::active();
    let captured = CAPTURED.load(Ordering::Relaxed);
    let map_open = crate::mapmouse::is_map_active();
    MAP_OPEN_HINT.store(map_open, Ordering::Relaxed);
    LAST_MAP_POLL_US.store(super::now(), Ordering::Release);
    let wheel_open = crate::mousehook::refresh_radial_wheel_cache();

    let mb = if captured {
        MOUSE_BUTTONS.load(Ordering::Relaxed)
    } else {
        0
    };
    // Where the player sits, read only when a seat feature is on.
    let force_on_foot = FORCE_ON_FOOT_MODE.load(Ordering::Relaxed);
    let probe = super::input_probe_live(&super::PROBE_ROUTE);
    // Read the raw seat during the bounded probe even with F5 forced,
    // without changing the effective seat or enabling vehicle features.
    let raw_seat = if probe.is_some() || (!force_on_foot && (crate::vehicle::keyboard_driving() || cfg.flight.any())) {
        crate::vehicle::seat()
    } else {
        crate::vehicle::Seat::None
    };
    let seat = if force_on_foot { crate::vehicle::Seat::None } else { raw_seat };
    let driving = crate::vehicle::keyboard_driving() && seat == crate::vehicle::Seat::Driver;
    let flying = cfg.flight.any() && seat == crate::vehicle::Seat::AircraftPilot;
    let flight_mouse = flying && captured && !map_open && FLIGHT_MOUSE.load(Ordering::Relaxed);

    // Right-Stick mouse hold (default Alt) for carjacking / lockpicking / fishing
    // under `LARP_MOUSE_CAMERA=direct`: temporarily pauses direct camera look and
    // steers the 360-degree analog right stick directly with the mouse.
    let rs_mouse_held = direct_active
        && captured
        && cfg.right_stick_mouse_vk != 0
        && bound_vk_held(keys, mb, cfg.right_stick_mouse_vk)
        && !key_held(keys, 0x0D) // don't collide with Alt+Enter
        && !key_held(keys, 0x09); // don't collide with Alt+Tab
    // Puzzle drag (`left_stick_drag` / `right_stick_drag`): while held the
    // mouse places that stick, and it stays where the mouse leaves it.
    let drag_ok = captured && !map_open;
    let left_drag_held = drag_ok && any_bound_vk_held(keys, mb, &cfg.left_drag_vks);
    let right_drag_held = drag_ok && any_bound_vk_held(keys, mb, &cfg.right_drag_vks);
    // The mouse is on a stick now, not the direct camera.
    let mouse_on_pad = rs_mouse_held || left_drag_held || right_drag_held || flight_mouse;
    let was_on_pad = RIGHT_STICK_MOUSE_ACTIVE.swap(mouse_on_pad, Ordering::Relaxed);
    // Drop the ambiguous boundary packet in both directions. Never reset
    // pedal ramps, taps, drag positions, radio ownership or the wheel here.
    let manual = rs_mouse_held && !flight_mouse && !left_drag_held && !right_drag_held;
    let was_manual = MANUAL_LOOK.swap(manual, Ordering::Relaxed);
    if manual != was_manual {
        crate::mousehook::reset_manual_motion();
        let preserve = flight_mouse || left_drag_held || right_drag_held || wheel_open || map_open;
        let mut filter = LOOK_FILTER.lock().unwrap_or_else(|e| e.into_inner());
        reset_manual_stick(&mut filter, &RAW_DX, &RAW_DY, preserve);
    } else if mouse_on_pad && !was_on_pad {
        crate::mousehook::clear_motion();
    }

    let cinematic = driving && crate::vehicle::is_cinematic_camera_active();
    let now = Instant::now();
    let wheel = WHEEL_ACCUM.swap(0, Ordering::Relaxed);
    let (radio_held, items, selector, radio_wheel_btn) = {
        let mut pulse = RADIO_WHEEL_PULSE.lock().unwrap_or_else(|e| e.into_inner());
        let (radio, items, selector) = if direct_active {
            pulse.route(&cfg, keys, mb, driving, wheel_open)
        } else {
            // No HUD wheel hint without the hook. Preserve radio controls.
            (driving && any_bound_vk_held(keys, mb, &cfg.radio_vks), false, false)
        };
        (radio, items, selector, pulse.step(radio, wheel, now))
    };
    let mut buttons = if flying {
        eval_flight_buttons(&cfg, keys, mb, direct_active)
    } else {
        routed_buttons(&cfg, keys, mb, driving, cinematic, direct_active, radio_held)
    };
    if items {
        buttons |= RIGHT_SHOULDER;
    }

    let pause_open = crate::vehicle::is_pause_menu_open();
    let map_key_down = any_bound_vk_held(keys, mb, &cfg.map_vks);
    if radio_held {
        buttons |= radio_wheel_btn;
    } else if !selector && wheel > 0 {
        buttons |= LEFT;
    } else if !selector && wheel < 0 {
        buttons |= RIGHT;
    }

    let mut pad = movement_pad(&cfg, keys, mb, buttons);
    let rs_keys = keyboard_right_stick(&cfg, |vks| f32::from(any_bound_vk_held(keys, mb, vks)));
    let rs_keys_active = rs_keys != (0.0, 0.0);
    let (keyboard, aim_owned) = {
        let mut ramps = KEY_RAMPS.lock().unwrap_or_else(|e| e.into_inner());
        let sticks = ramps.1.poll(
            now,
            captured && !map_open && !pause_open && !wheel_open && !flying && !flight_mouse
                && !left_drag_held && !right_drag_held
                && KeySticks::accepts_input(driving, rs_mouse_held, rs_keys_active),
            rs_mouse_held,
            (pad.left_x, pad.left_y),
            rs_keys,
        );
        let moving = driving && mb & (MB_RIGHT | MB_LEFT) != 0
            && (any_bound_vk_held(keys, mb, &cfg.move_up) || any_bound_vk_held(keys, mb, &cfg.move_down));
        ramps.0.keep_aim(cfg.left_trigger_vk == 0x02 && cfg.right_trigger_vk == 0x01,
            mb, cinematic,
            driving && captured && !moving && !wheel_open && !map_open && !pause_open
                && !radio_held && !mouse_on_pad && !force_on_foot);
        ramps.0.apply(
            &cfg, *DRIVE_TUNING.get().unwrap_or(&DriveTuning::DEFAULT), keys, mb, now,
            driving, wheel_open, cinematic, &mut pad,
        );
        (sticks, ramps.0.aim_owned)
    };
    let PadState { mut left_trigger, mut right_trigger, mut left_x, mut left_y, mut buttons, .. } = pad;
    if flying {
        apply_flight_overrides(
            &cfg,
            keys,
            mb,
            &mut buttons,
            &mut left_trigger,
            &mut right_trigger,
            &mut left_x,
            &mut left_y,
        );
    }

    // The world map's clicks (`crate::mapmouse`): short presses of A, B, X,
    // LB, RB and the triggers.
    let map = crate::mapmouse::pad();
    for (pressed, bit) in [
        (map.a, A),
        (map.b, B),
        (map.x, X),
        (map.left_shoulder, LEFT_SHOULDER),
        (map.right_shoulder, RIGHT_SHOULDER),
    ] {
        if pressed {
            buttons |= bit;
        }
    }
    if map.left_trigger {
        left_trigger = 1.0;
    }
    if map.right_trigger {
        right_trigger = 1.0;
    }

    // Weapon-aware extras (off unless asked): unarmed LMB melee, and the
    // aiming sensitivity. The weapon is read only when one of them is on.
    let weapon_extras = LMB_MELEE.load(Ordering::Relaxed) || ads_multiplier() != 1.0;
    let on_foot = weapon_extras && crate::vehicle::seat() == crate::vehicle::Seat::None;
    let unarmed = if weapon_extras && on_foot { crate::vehicle::is_unarmed() } else { None };
    apply_lmb_melee(on_foot, wheel_open, mb, LMB_MELEE.load(Ordering::Relaxed), unarmed, &mut buttons);
    ARMED_AIMING.store(
        on_foot && !wheel_open && unarmed == Some(false) && left_trigger > 0.5,
        Ordering::Relaxed,
    );

    let dx = RAW_DX.swap(0, Ordering::Relaxed) as f32;
    let dy = RAW_DY.swap(0, Ordering::Relaxed) as f32;
    let sens = camera_look_sensitivity();
    let invert_y = INVERT_Y.load(Ordering::Relaxed);
    // With the weapon / equipment wheel open (Tab) the mouse places the
    // right stick, as the puzzle drag does: the pick stays on the slot the
    // mouse points at. The look curve gave the stick the mouse's speed, so
    // the pick followed each stroke's direction and fell back on a stop.
    // Keep the look curve for radio. A driver holding the weapon
    // selector gets the same persistent pointer as on foot.
    let in_vehicle = wheel_open && !selector && crate::vehicle::seat() != crate::vehicle::Seat::None;
    let wheel_aim_on = wheel_aims(wheel_open, captured, map_open, rs_mouse_held, flight_mouse, in_vehicle);
    let (left_drag, right_drag, wheel_aim) = {
        let mut d = DRAG.lock().unwrap_or_else(|e| e.into_inner());
        let range = drag_range();
        (
            advance_drag(&mut d.left, left_drag_held, dx, dy, range, invert_y),
            advance_drag(&mut d.right, right_drag_held, dx, dy, range, invert_y),
            advance_drag(&mut d.wheel, wheel_aim_on, dx, dy, range, invert_y),
        )
    };
    // With the direct camera (LARP_MOUSE_CAMERA=direct) live, the mouse turns the camera
    // itself (`mousehook`), not the stick; in menus, the map, the weapon wheel, and while
    // holding `right_stick_mouse` (Alt) for minigames it stays here.
    let mut direct = false;
    let (mut rx, mut ry) = if let Some(r) = right_drag {
        r
    } else if left_drag.is_some() {
        (0.0, 0.0)
    } else if flight_mouse {
        let (mx, my) = smooth_mouse_stick(dx, dy, sens, invert_y);
        left_x = stronger(left_x, mx);
        left_y = stronger(left_y, my);
        (0.0, 0.0)
    } else if let Some(w) = wheel_aim {
        w
    } else if !rs_mouse_held && crate::mousehook::camera_live() {
        direct = true;
        (0.0, 0.0)
    } else if crate::mapmouse::wheel_only() && MAP_OPEN_HINT.load(Ordering::Relaxed) {
        // On the map with `LARP_MAP_MOUSE=wheel` the mouse moves nothing.
        (0.0, 0.0)
    } else if manual && keyboard.is_some() && rs_keys_active && !driving
        && !aim_owned && left_trigger == 0.0 && right_trigger == 0.0 && mb == 0
    {
        // The keyboard owns both axes below. Don't feed the hidden
        // mouse delta into the next 40 ms of manual stick motion.
        let mut filter = LOOK_FILTER.lock().unwrap_or_else(|e| e.into_inner());
        suppress_manual_motion(&mut filter, Instant::now());
        (0.0, 0.0)
    } else {
        smooth_mouse_stick(dx, dy, sens, invert_y)
    };

    // Fine mode gives the right keys precedence over residual mouse
    // smoothing. With no right key the mouse still owns its stick.
    let analog = keyboard.filter(|_| left_drag.is_none() && right_drag.is_none());
    if let Some((left, right)) = analog {
        (left_x, left_y) = left;
        if (rs_mouse_held && rs_keys_active) || (rx == 0.0 && ry == 0.0) {
            (rx, ry) = right;
        }
    } else if rx == 0.0 && ry == 0.0 {
        (rx, ry) = rs_keys;
    }

    // In-car dual-stick minigames (e.g. hotwire / carjacking showing WASD + Right Stick):
    // while the player steers the Right Stick (Alt+Mouse, Mouse5 drag, or I/J/K/L) inside a
    // vehicle, let WASD drive the full 360-degree Left Stick instead of DriveRamps zeroing left_y.
    if analog.is_none() && driving && (rs_mouse_held || right_drag.is_some() || rs_keys_active) {
        let kx = f32::from(any_bound_vk_held(keys, mb, &cfg.move_right))
            - f32::from(any_bound_vk_held(keys, mb, &cfg.move_left));
        let ky = f32::from(any_bound_vk_held(keys, mb, &cfg.move_up))
            - f32::from(any_bound_vk_held(keys, mb, &cfg.move_down));
        (left_x, left_y) = normalize_unit_circle(kx, ky);
    }

    if analog.is_none() && !driving && !flying && cfg.walk_vks.iter().any(|&vk| bound_vk_held(keys, mb, vk)) {
        let scale = match WALK_SCALE_BITS.load(Ordering::Relaxed) {
            0 => DEFAULT_WALK_SCALE,
            bits => f32::from_bits(bits),
        };
        (left_x, left_y) = walk_stick(left_x, left_y, scale);
    }
    if let Some(l) = left_drag {
        (left_x, left_y) = l;
    }

    let (map_override, isolate) = {
        let mut shortcut = MAP_SHORTCUT.lock().unwrap_or_else(|e| e.into_inner());
        let watch = shortcut.start.is_some() || (map_key_down && !shortcut.prev_down);
        if watch && shortcut.start.is_none() {
            MAP_KEY_UP.store(false, Ordering::Release);
            MAP_ACTIVE.store(true, Ordering::Release);
        }
        let lost = MAP_FOCUS_LOST.swap(false, Ordering::AcqRel);
        let pad = MAP_PAD_INPUT.swap(false, Ordering::AcqRel);
        let manual_map = MAP_MANUAL.swap(0, Ordering::AcqRel);
        let mut input = MapInput { down: map_key_down, map: map_open, pause: pause_open, ..MapInput::default() };
        let manual_menu = buttons & MENU != 0 && cfg.buttons.iter().any(|&(vk, bit)| {
            bit & MENU != 0 && !cfg.map_vks.contains(&vk) && bound_vk_held(keys, mb, vk)
        });
        if watch {
            input.frame = larp_gpu::frame::current();
            let previous = if shortcut.start.is_some() || shortcut.sampled.is_some_and(|t| now.saturating_duration_since(t).as_millis() <= 200) {
                shortcut.previous
            } else { MapKeys::default() };
            input.stop = if lost || !super::host::focused() || crate::settings::is_open() {
                Some("focus")
            } else if pad {
                Some("pad")
            } else if manual_map == 1 || key_held(keys, 0x0D) {
                Some("manual enter")
            } else if manual_map == 2 || key_held(keys, 0x1B) || key_held(keys, 0x08) {
                Some("cancel")
            } else if manual_map == 4 && !(map_key_down && !shortcut.prev_down) {
                Some("repeat between polls")
            } else if manual_menu || manual_map == 3 || wheel != 0 || wheel_open || buttons & !MENU != 0
                || radio_held || selector || items || mouse_on_pad || rs_keys_active
                || previous.navigation(&cfg, keys)
                || (1..=6).any(|vk| is_mouse_vk(vk) && bound_vk_held(keys, mb, vk) && !cfg.map_vks.contains(&vk))
            {
                Some("manual navigation")
            } else {
                None
            };
            input.map |= crate::mapmouse::is_map_active();
            if input.stop.is_none() && !input.map {
                let probe = crate::vehicle::map_pause_visible();
                input.hud = probe.hud;
                input.pause = probe.paused();
                input.probe = probe;
            }
        }
        // Timestamp the observation after the HUD lookup and lock acquisition.
        let now = if watch { Instant::now() } else { now };
        if watch && input.stop.is_none() && (MAP_MANUAL.load(Ordering::Acquire) != 0
            || MAP_FOCUS_LOST.load(Ordering::Acquire) || MAP_PAD_INPUT.load(Ordering::Acquire))
        {
            input.stop = Some("intervention during probe");
        }
        let mut bits = shortcut.step(input, now);
        shortcut.previous = MapKeys::sample(keys);
        shortcut.sampled = Some(now);
        if bits == Some(0) && manual_menu {
            bits = None;
        }
        let active = shortcut.start.is_some();
        MAP_ACTIVE.store(active, Ordering::Release);
        (bits, active && !shortcut.released)
    };
    if let Some(override_bits) = map_override {
        buttons = (buttons & !MENU) | override_bits;
    }

    let pad = PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x,
        left_y,
        right_x: rx,
        right_y: ry,
    };
    // Keep the physical reading and ramps intact. Only the synthetic
    // pad is neutral during the gesture, including its first MENU frame.
    let pad = shortcut_pad(pad, isolate);
    let eligible = captured && !pause_open && !map_open && !wheel_open && !radio_held
        && !selector && !items && !manual && !left_drag_held && !right_drag_held && !cinematic && !aim_owned && !map_key_down
        && !larp_gpu::overlay::startup_ready_shown() && (driving || flying);
    let route = if driving || flying { seat_keys(&cfg, flying) } else { None };
    let conflict = driving && eligible && route.is_some_and(|r| r.ls != 0)
        && ls_conflict(&cfg, MOVIE_LS.get().map(Vec::as_slice).unwrap_or_default(), keys, mb, buttons);
    hint.ls_edge(conflict);
    let down = conflict || (route.is_some_and(|r| r.keys[0] != 0) && seat_attempt(&cfg, flying, keys, mb));
    let delivered = if flying { buttons & RIGHT_SHOULDER != 0 } else { right_trigger > 0.0 };
    if down && delivered && !conflict {
        // Releasing another input (pedal/fire) is not a new attempt.
        hint.down = true;
        hint.pending = false;
    }
    hint.update(route, down, eligible);
    if let Some(ticket) = probe {
        super::observe_route(ticket, &pad, [
            captured, driving, flying, wheel_open, selector, radio_held, direct, rs_mouse_held,
            mb & MB_RIGHT != 0, mb & MB_LEFT != 0,
            force_on_foot, raw_seat == crate::vehicle::Seat::Driver, cinematic, aim_owned,
        ], [dx, dy], rs_keys_active);
    }
    pad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn clip_recovery_compares_position_and_extent_in_screen_coordinates() {
        let center = [-960, 540, -959, 541];
        assert!(!clip_needs_repair(Some(center), center));
        for lost in [None, Some([-1920, 0, 1920, 1080]), Some([-959, 540, -958, 541]),
                     Some([-960, 540, -958, 541]), Some([-960, 540, -959, 540])] {
            assert!(clip_needs_repair(lost, center));
        }
    }

    #[test]
    fn launcher_preview_resolves_live_profiles() {
        let classic = preview_text("profile=classic".into());
        assert!(classic.starts_with("sticks-v1=classic\n"));
        assert!(classic.contains("right_drag=82:R|6:Mouse5\n"));
        let modern = preview_text("profile=modern".into());
        assert!(modern.starts_with("sticks-v1=modern\n"));
        assert!(modern.contains("rs_up=73:I\n"));
        assert!(modern.contains("right_drag=\n"));
        let custom = preview_text("profile=classic\nmoveup=T\nrs_up=none\nright_stick_drag=Mouse5".into());
        assert!(custom.starts_with("sticks-v1=custom\nup=84:T\n"));
        assert!(custom.contains("rs_up=\n"));
        assert!(custom.contains("right_drag=6:Mouse5\n"));
    }

    #[test]
    fn launcher_preview_lists_each_pad_buttons_keys() {
        let text = include_str!("../../../../../docs/vespera/controls.ini").to_owned();
        let out = preview_text(text);
        // On foot: Space jumps (A), Shift sprints (LS), F enters (Y), Q covers (RB), M and Esc pause.
        assert!(out.contains("foot.a=13:Enter|32:Space\n"), "{out}");
        assert!(out.contains("foot.ls=16:Shift\n"), "{out}");
        assert!(out.contains("foot.y=70:F\n"), "{out}");
        assert!(out.contains("foot.rb=4:Mouse3|81:Q\n"), "{out}");
        assert!(out.contains("foot.menu=27:Esc|77:M|80:P\n"), "{out}");
        // At the wheel: Space is the handbrake (A), G the horn (LS), H the lights (B), Q the radio.
        assert!(out.contains("car.a=13:Enter|32:Space\n"), "{out}");
        assert!(out.contains("car.ls=71:G\n"), "{out}");
        assert!(out.contains("car.left=37:Left|51:3|81:Q\n"), "{out}");
        assert!(out.contains("lt=2:Mouse2\n") && out.contains("rt=1:Mouse1|88:X\n"), "{out}");
        assert!(out.contains("focus=20:CapsLock\n") && out.contains("fly.gear=71:G\n"), "{out}");
        assert!(out.contains("driving=1\n"), "{out}");
        // A modern profile without keyboard_driving does not drive with the keyboard.
        assert!(preview_text("profile=modern".into()).contains("driving=0\n"));
    }

    #[test]
    fn vespera_controls_match_the_default_pad_layout() {
        let mut text = include_str!("../../../../../docs/vespera/controls.ini").to_owned();
        let mut ini = parse_ini_text(&text);
        assert_eq!(load_profile(&mut text, &mut ini), Profile::Custom);
        let names = binding_key_names();
        for (k, v) in &ini {
            if ["keyboard_driving", "vehicle_auto_center", "profile", "drive_ramp_ms", "drive_steer_ramp_ms",
                "drive_cruise_scale"].contains(&k.as_str()) { continue; }
            assert!(names.contains(&k.as_str()) && clean_binding(v).is_some(), "{k} = {v}");
        }
        assert_eq!(ini["keyboard_driving"], "1");
        assert_eq!(DriveTuning::from_ini(&ini, |_| None), DriveTuning::DEFAULT);
        let cfg = build_bindings(&ini);
        let press = |key, driving| eval_buttons(&cfg, &[ks(key)], 0, driving, false, false);
        for (key, expected) in [(0x0d, A), (0x20, A), (0xa0, LEFT_STICK), (0xa2, B), (b'R', B),
                                (b'E', X), (b'F', Y), (0x08, B), (b'V', VIEW), (b'M', MENU),
                                (0x1b, MENU), (b'P', MENU), (b'Q', RIGHT_SHOULDER), (b'T', UP),
                                (0x28, DOWN), (0x25, LEFT), (0x27, RIGHT)] {
            assert_eq!(press(key, false), expected, "key {key:#x}");
        }
        // At the wheel: Ctrl alone passes B (phone Back / hang up); W + Ctrl suppresses B for cruise.
        for (key, expected) in [(0x20, A), (b'Q', LEFT), (0xa2, B), (b'G', LEFT_STICK), (b'H', B)] {
            assert_eq!(press(key, true), expected, "driving key {key:#x}");
        }
        assert_eq!(eval_buttons(&cfg, &[ks(b'W'), ks(0xa2)], 0, true, false, false), 0);
        // Holding radio wheel (Q) while driving maps E to RB (next station) instead of melee/X.
        assert_eq!(eval_buttons(&cfg, &[ks(b'Q'), ks(b'E')], 0, true, false, false), LEFT | RIGHT_SHOULDER);
        for (key, expected) in [(b'I', (0., 1.)), (b'J', (-1., 0.)), (b'K', (0., -1.)), (b'L', (1., 0.))] {
            assert_eq!(keyboard_right_stick(&cfg, |vks| f32::from(vks.contains(&key))), expected);
        }
        assert_eq!(keys_of(&bound_keys_of(&cfg), larp_core::pad::PadControl::A)[0], 0x0d);
        assert_eq!(cfg.flight, build_bindings(&preset_entries(Profile::Classic)).flight);
        assert_eq!(cfg.walk_vks, [b'Z']);
        assert_eq!(cfg.left_trigger_vk, 0);
    }

    #[test]
    fn action_names_survive_f10_rebind_and_profile_switch() {
        let text = "[on_foot]\nsprint = SHIFT\njump = SPACE\ncrouch = CTRL\nmelee = E\nreload = R\n";
        let changed = upsert_ini_key(text, "crouch", &["ls"], "V");
        assert!(changed.contains("sprint = V"));
        let mut changed = upsert_ini_key(&changed, "menu", &[], "ESC");
        let mut entries = parse_ini_text(&changed);
        assert_eq!(entries["crouch"], "V");
        assert_eq!(entries["sprint"], "SPACE");
        apply_profile_to(&mut changed, &mut entries, Profile::Classic);
        assert_eq!(parse_ini_text(&changed), entries);
        assert_eq!(build_bindings(&entries), build_bindings(&preset_entries(Profile::Classic)));
    }

    #[test]
    fn drive_options_use_ini_then_environment_then_defaults() {
        let vars = |key: &str| Some(match key {
            "LARP_DRIVE_RAMP_MS" => "800", "LARP_DRIVE_STEER_RAMP_MS" => "300", "LARP_DRIVE_CRUISE_SCALE" => "0.6",
            _ => unreachable!(),
        }.to_string());
        assert_eq!(DriveTuning::from_ini(&HashMap::new(), vars), DriveTuning { pedal_ms: 800, steer_ms: 300, cruise_scale: 0.6 });
        let ini = parse_ini_text("drive_ramp_ms=0\ndrive_steer_ramp_ms=0\ndrive_cruise_scale=0.35");
        assert_eq!(DriveTuning::from_ini(&ini, vars), DriveTuning { pedal_ms: 0, steer_ms: 0, cruise_scale: 0.35 });
        assert_eq!(DriveTuning::from_ini(&parse_ini_text("drive_ramp_ms=-1\ndrive_cruise_scale=NaN"), |_| None), DriveTuning::DEFAULT);
    }

    #[test]
    fn keyboard_pedals_and_steering_follow_elapsed_time_only_in_the_driver_seat() {
        let cfg = build_bindings(&parse_ini_text(include_str!("../../../../../docs/vespera/controls.ini")));
        let mut ramps = DriveRamps::default();
        let mut taps = super::super::taps::Taps::default();
        let start = Instant::now();
        let mut poll = |ms, vks: &[u8], mb, driving, tuning| {
            let keys: Vec<_> = vks.iter().copied().map(ks).collect();
            let mut pad = movement_pad(&cfg, &keys, mb, eval_buttons(&cfg, &keys, mb, driving, false, false));
            ramps.apply(&cfg, tuning, &keys, mb, start + std::time::Duration::from_millis(ms), driving, false, false, &mut pad);
            // As in State::poll: even when there has been no current-reading
            // request yet, digital tap retention must not raise or hold a pedal.
            let sampled = taps.poll(pad, true, ms * 1000);
            if !driving { taps.read(sampled); }
            use super::super::{READING, Reading, Value, gamepad_state, with_keys};
            let reading = Reading {
                vtable: &READING, refs: AtomicU32::new(1), device: std::ptr::null(), sequence: 1,
                timestamp: ms * 1000, value: Value::Pad(with_keys(PadState::default(), &sampled)),
            };
            let mut result = PadState::default();
            assert!(gamepad_state(&reading, &mut result));
            result
        };
        let t = DriveTuning::DEFAULT;
        for (ms, expected) in [(0, 0.22), (200, 0.61), (400, 1.0)] {
            let pad = poll(ms, b"WS", 0, true, t);
            assert!((pad.left_trigger - expected).abs() < 0.0001 && (pad.right_trigger - expected).abs() < 0.0001);
        }
        let released = poll(401, b"", 0, true, t);
        assert_eq!((released.left_trigger, released.right_trigger), (0.0, 0.0));
        let cruise = &[b'W', 0xa2];
        assert_eq!(poll(405, cruise, 0, true, t).right_trigger, 0.22);
        let capped = poll(805, cruise, 0, true, t);
        assert_eq!((capped.right_trigger, capped.left_y, capped.buttons), (0.48, 0.0, 0));
        assert_eq!(poll(806, b"D", 0, true, t).left_x, 0.0);
        assert_eq!(poll(876, b"D", 0, true, t).left_x, 0.5);
        assert_eq!(poll(946, b"D", 0, true, t).left_x, 1.0);
        assert_eq!(poll(947, b"A", 0, true, t).left_x, 0.0);
        assert_eq!(poll(1087, b"A", 0, true, t).left_x, -1.0);
        assert_eq!(poll(1088, b"", 0, true, t).left_x, 0.0);
        let instant = DriveTuning { pedal_ms: 0, steer_ms: 0, ..t };
        let full = poll(1100, b"WSD", 0, true, instant);
        assert_eq!((full.left_trigger, full.right_trigger, full.left_x), (1.0, 1.0, 1.0));
        let released = poll(1108, b"", 0, true, instant);
        assert_eq!((released.left_trigger, released.right_trigger), (0.0, 0.0));
        for (mb, lt, rt) in [(0, 0., 0.), (MB_LEFT, 0., 1.), (MB_RIGHT, 1., 0.)] {
            let foot = poll(1200, b"WA", mb, false, t);
            assert_eq!((foot.left_x, foot.left_y, foot.left_trigger, foot.right_trigger), (-1., 1., lt, rt));
        }
        assert_eq!(poll(1300, b"W", 0, true, t).right_trigger, 0.22);
        let above_half = poll(1500, b"W", 0, true, t);
        assert!((above_half.right_trigger - 0.61).abs() < 0.0001);
        assert_eq!(poll(1508, b"", 0, true, t).right_trigger, 0.0);
    }

    #[test]
    #[cfg(windows)]
    fn gamepad_cursor_hides_only_over_foreground_client_area() {
        use windows_sys::Win32::UI::WindowsAndMessaging as wm;
        assert!(should_hide_pad_cursor(wm::WM_SETCURSOR, wm::HTCLIENT as isize, true));
        assert!(!should_hide_pad_cursor(wm::WM_SETCURSOR, wm::HTCAPTION as isize, true));
        assert!(!should_hide_pad_cursor(wm::WM_SETCURSOR, wm::HTLEFT as isize, true));
        assert!(!should_hide_pad_cursor(wm::WM_SETCURSOR, wm::HTCLIENT as isize, false));
        assert!(!should_hide_pad_cursor(wm::WM_MOUSEMOVE, wm::HTCLIENT as isize, true));
    }

    #[cfg(windows)]
    #[test]
    fn map_arrow_needs_a_fed_cursor_and_yields_to_menus_and_capture() {
        assert!(hide_map_arrow(true, true, false, false));
        assert!(!hide_map_arrow(false, true, false, false));
        assert!(!hide_map_arrow(true, false, false, false));
        assert!(!hide_map_arrow(true, true, true, false));
        assert!(!hide_map_arrow(true, true, false, true));
    }


    fn ks(vk: u8) -> KeyState {
        KeyState {
            virtual_key: vk,
            ..Default::default()
        }
    }

    #[test]
    fn ini_parses_with_utf8_bom_comments_and_sections() {
        let raw = "\u{FEFF}sensitivity = 2.5 ; fast\r\n[Controls]\r\njump = E # remap jump\r\nsprint = LSHIFT\r\n";
        let map = parse_ini_text(raw);
        assert_eq!(map.get("sensitivity").map(String::as_str), Some("2.5"));
        assert_eq!(map.get("jump").map(String::as_str), Some("E"));
        assert_eq!(map.get("sprint").map(String::as_str), Some("LSHIFT"));
    }

    /// A controls.ini in UTF-16 (PowerShell 5's `>` and `Out-File`, Notepad's
    /// "Unicode") or in a code page (an accented comment saved as ANSI) is
    /// read, not skipped as if there were none.
    #[test]
    fn a_controls_ini_that_is_not_utf8_is_read() {
        let dir = std::env::temp_dir().join(format!("larp-controls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let text = "jump = E\r\nsensitivity = 2\r\n";
        let mut le = vec![0xFF, 0xFE];
        le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let mut be = vec![0xFE, 0xFF];
        be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        let ansi = b"; touche \xE9\r\njump = E\r\nsensitivity = 2\r\n".to_vec();
        for (name, bytes) in [("le.ini", le), ("be.ini", be), ("ansi.ini", ansi)] {
            let path = dir.join(name);
            std::fs::write(&path, bytes).expect("the file written");
            let map = parse_ini_text(&read_controls(&path).unwrap_or_default());
            let value = |key: &str| map.get(key).cloned();
            assert_eq!(value("jump").as_deref(), Some("E"), "{name}");
            assert_eq!(value("sensitivity").as_deref(), Some("2"), "{name}");
        }
        assert_eq!(read_controls(&dir.join("missing.ini")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directional_controls_accept_comma_separated_alternatives() {
        use larp_core::pad::PadControl as C;
        let custom = parse_ini_text(
            "move_up = W, Up, W\nmove_down = S, Down\nmove_left = A, Left\nmove_right = D, Right\n",
        );
        let cfg = build_bindings(&custom);
        assert_eq!(cfg.move_up, vec![b'W', 0x26]);
        assert_eq!(cfg.move_down, vec![b'S', 0x28]);
        assert_eq!(cfg.move_left, vec![b'A', 0x25]);
        assert_eq!(cfg.move_right, vec![b'D', 0x27]);

        let bound = bound_keys_of(&cfg);
        assert_eq!(keys_of(&bound, C::LeftStickUp), vec![b'W', 0x26]);
        assert_eq!(keys_of(&bound, C::LeftStickDown), vec![b'S', 0x28]);
        assert_eq!(keys_of(&bound, C::LeftStickLeft), vec![b'A', 0x25]);
        assert_eq!(keys_of(&bound, C::LeftStickRight), vec![b'D', 0x27]);
        assert!(any_bound_vk_held(&[ks(0x26)], 0, &cfg.move_up));
        assert!(any_bound_vk_held(&[ks(b'W')], 0, &cfg.move_up));
        assert!(!any_bound_vk_held(&[ks(b'X')], 0, &cfg.move_up));

        let unbound = build_bindings(&parse_ini_text("move_up = none\n"));
        assert!(unbound.move_up.is_empty());
    }

    #[test]
    fn reset_controls_text_preserves_keyboard_driving_on_and_off() {
        for (enabled, expected) in [(false, "0"), (true, "1")] {
            let parsed = parse_ini_text(&default_controls_ini_text(enabled));
            assert_eq!(
                parsed.get("keyboard_driving").map(String::as_str),
                Some(expected)
            );
        }
    }

    #[test]
    fn walk_key_is_unbound_by_default_and_read_from_controls_ini() {
        let none = build_bindings(&parse_ini_text("sprint = SHIFT\n"));
        if std::env::var("LARP_WALK_KEY").is_err() {
            assert!(none.walk_vks.is_empty());
        }
        let cfg = build_bindings(&parse_ini_text("walk = G, Mouse4\n"));
        assert_eq!(cfg.walk_vks, vec![b'G', 0x05]);
        let off = build_bindings(&parse_ini_text("walk = none\n"));
        assert!(off.walk_vks.is_empty());
    }

    #[test]
    fn profile_of_a_file_without_the_key_keeps_existing_files_working() {
        let mut text = "sensitivity = 2.0\n".to_owned();
        let mut entries = parse_ini_text(&text);
        assert_eq!(load_profile(&mut text, &mut entries), Profile::Classic);
        assert_eq!(entries.get("sensitivity").map(String::as_str), Some("2.0"));
        assert_eq!(parse_ini_text(&text), entries);
        assert!(matches_preset(&entries, Profile::Classic));
        // Bindings from before profiles: Custom, nothing is rewritten.
        assert_eq!(infer_profile(&parse_ini_text("sprint = Ctrl\n")), Profile::Custom);
        // A file that holds exactly the Classic PC layout is recognised as it.
        assert_eq!(infer_profile(&preset_entries(Profile::Classic)), Profile::Classic);
        let modern = parse_ini_text("profile = modern\n");
        assert_eq!(infer_profile(&modern), Profile::Modern);
    }

    #[test]
    fn profile_key_is_believed_only_while_bindings_match() {
        let mut classic = preset_entries(Profile::Classic);
        classic.insert("profile".to_owned(), "classic".to_owned());
        assert_eq!(infer_profile(&classic), Profile::Classic);
        classic.insert("jump".to_owned(), "J".to_owned());
        assert_eq!(infer_profile(&classic), Profile::Custom, "one edited binding");
        let mut modern = HashMap::new();
        modern.insert("profile".to_owned(), "modern".to_owned());
        assert_eq!(infer_profile(&modern), Profile::Modern);
        modern.insert("sprint".to_owned(), "Ctrl".to_owned());
        assert_eq!(infer_profile(&modern), Profile::Custom);
        // Custom stays Custom even if the bindings equal a preset.
        let mut custom = preset_entries(Profile::Classic);
        custom.insert("profile".to_owned(), "custom".to_owned());
        assert_eq!(infer_profile(&custom), Profile::Custom);
    }

    #[test]
    fn older_classic_files_take_the_mouse_shortcut_without_overwriting_edits() {
        for (name, jump, melee) in [("classic", "MOUSE3, B", None), ("an-older-name", "none", Some("MOUSE3, B"))] {
            let mut text = "sensitivity = 2.0\n".to_owned();
            let mut entries = preset_entries(Profile::Classic);
            entries.insert("profile".into(), name.into());
            entries.insert("jump".into(), jump.into());
            entries.insert("cover".into(), "Q".into());
            entries.insert("right_stick_drag".into(), "MOUSE5".into());
            if let Some(melee) = melee {
                entries.insert("melee".into(), melee.into());
            }
            for (key, value) in &entries {
                text = upsert_ini_key(&text, key, &[], value);
            }
            entries = parse_ini_text(&text);
            assert_eq!(load_profile(&mut text, &mut entries), Profile::Classic);
            assert_eq!(entries.get("cover").map(String::as_str), Some("Q, MOUSE3"));
            assert_eq!(entries.get("jump").map(String::as_str), Some("B"));
            assert_eq!(entries.get("right_stick_drag").map(String::as_str), Some("R, MOUSE5"));
            assert_eq!(entries.get("sensitivity").map(String::as_str), Some("2.0"));
            assert_eq!(parse_ini_text(&text), entries);
        }

        let mut text = "profile = classic\ncover = E\n".to_owned();
        let mut entries = parse_ini_text(&text);
        assert_eq!(load_profile(&mut text, &mut entries), Profile::Custom);
        assert_eq!(text, "profile = classic\ncover = E\n");
    }

    #[test]
    fn an_unknown_profile_name_on_the_classic_layout_loads_as_classic_unchanged() {
        // A file written with an older name for the Classic PC profile, layout untouched.
        let mut text = "sensitivity = 1.5\n".to_owned();
        let mut entries = preset_entries(Profile::Classic);
        entries.insert("profile".into(), "an-older-name".into());
        for (key, value) in &entries {
            text = upsert_ini_key(&text, key, &[], value);
        }
        entries = parse_ini_text(&text);
        let before = entries.clone();
        assert_eq!(load_profile(&mut text, &mut entries), Profile::Classic);
        for (key, value) in &before {
            assert_eq!(entries.get(key), Some(value), "{key} kept");
        }
        assert_eq!(parse_ini_text(&text), entries);

        // The same name on a layout that is neither preset stays the user's own.
        let mut text = "profile = an-older-name\ncover = E\n".to_owned();
        let mut entries = parse_ini_text(&text);
        assert_eq!(load_profile(&mut text, &mut entries), Profile::Custom);
        assert_eq!(text, "profile = an-older-name\ncover = E\n");
    }

    #[test]
    fn switching_profile_replaces_bindings_and_keeps_options() {
        let mut text = "# my file\nsensitivity = 2.5\nsprint = Ctrl\nA = Shift\nlb = Q\nprofile = custom\n".to_owned();
        let mut entries = parse_ini_text(&text);
        apply_profile_to(&mut text, &mut entries, Profile::Classic);
        let parsed = parse_ini_text(&text);
        assert_eq!(parsed, entries, "text and entries agree");
        assert_eq!(parsed.get("sensitivity").map(String::as_str), Some("2.5"));
        assert_eq!(parsed.get("sprint").map(String::as_str), Some("SPACE"));
        assert_eq!(parsed.get("crouch").map(String::as_str), Some("SHIFT"));
        assert!(!parsed.contains_key("a") && !parsed.contains_key("lb"));
        assert_eq!(parsed.get("profile").map(String::as_str), Some("classic"));
        assert!(text.contains("# my file"));
        assert_eq!(infer_profile(&parsed), Profile::Classic);

        apply_profile_to(&mut text, &mut entries, Profile::Modern);
        let parsed = parse_ini_text(&text);
        assert_eq!(parsed.get("profile").map(String::as_str), Some("modern"));
        assert!(!parsed.contains_key("jump") && !parsed.contains_key("horn"));
        assert_eq!(parsed.get("sensitivity").map(String::as_str), Some("2.5"));
        assert_eq!(infer_profile(&parsed), Profile::Modern);
        // Modern PC is exactly the default bindings.
        assert_eq!(build_bindings(&parsed), build_bindings(&HashMap::new()));

        // Custom keeps the bindings, only names them.
        let mut text = "jump = J\n".to_owned();
        let mut entries = parse_ini_text(&text);
        apply_profile_to(&mut text, &mut entries, Profile::Custom);
        assert_eq!(parse_ini_text(&text).get("jump").map(String::as_str), Some("J"));
        assert_eq!(infer_profile(&parse_ini_text(&text)), Profile::Custom);
    }

    #[test]
    fn classic_preset_only_uses_known_binding_keys_and_valid_keys() {
        let names = binding_key_names();
        for &(k, v) in CLASSIC_PRESET {
            assert!(names.contains(&k), "{k} is not a binding key");
            if !v.eq_ignore_ascii_case("none") {
                for part in v.split(',') {
                    assert!(parse_vk(part.trim()).is_some(), "{k} = {v}: bad key {part}");
                }
            }
        }
        assert_ne!(build_bindings(&preset_entries(Profile::Classic)), build_bindings(&HashMap::new()));
    }

    #[test]
    fn aim_recaptures_only_in_play_and_held_aim_plus_fire_reaches_both_triggers() {
        assert!(resume_aim(true, false, false, true, false));
        assert!(!resume_aim(false, false, false, true, false));
        assert!(!resume_aim(true, true, false, true, false));
        assert!(!resume_aim(true, false, true, true, false));
        assert!(!resume_aim(true, false, false, false, false));
        assert!(!resume_aim(true, false, false, true, true));
        let mut cfg = default_bindings();
        cfg.left_trigger_vk = 0;
        assert!(right_click_aims(&cfg));
        let p = movement_pad(&cfg, &[], MB_RIGHT | MB_LEFT, 0);
        assert_eq!((p.left_trigger, p.right_trigger), (1., 1.));
        let p = movement_pad(&cfg, &[ks(b'X')], MB_RIGHT, 0);
        assert_eq!((p.left_trigger, p.right_trigger), (1., 1.));
        cfg.left_trigger_vk = 0x05;
        assert!(!right_click_aims(&cfg));
        cfg.left_trigger_vk = 0x02;
        assert!(right_click_aims(&cfg));
        cfg.right_trigger_vk = 0x02;
        assert!(!right_click_aims(&cfg));
    }

    #[test]
    fn driver_radials_keep_the_first_owner_through_both_release_orders() {
        let mut cfg = default_bindings();
        cfg.radio_vks = vec![b'Q'];
        let tab = ks(0x09);
        let q = ks(b'Q');
        let mut p = RadioWheelPulse::default();
        let mut poll = |keys: &[KeyState], open: bool, wheel: i32| {
            let (radio, items, selector) = p.route(&cfg, keys, 0, true, open);
            let mut buttons = routed_buttons(&cfg, keys, 0, true, false, true, radio);
            if items { buttons |= RIGHT_SHOULDER; }
            buttons |= p.step(radio, wheel, Instant::now());
            (buttons, selector)
        };
        assert_eq!(poll(&[tab], true, 0), (LEFT_SHOULDER, true));
        assert_eq!(poll(&[tab, q], true, 0), (LEFT_SHOULDER | RIGHT_SHOULDER, true));
        assert_eq!(poll(&[tab, q], true, 0), (LEFT_SHOULDER | RIGHT_SHOULDER, true));
        assert_eq!(poll(&[q], true, 0), (0, false));
        assert_eq!(poll(&[q], false, 0), (0, false));
        poll(&[], false, 0);
        assert_eq!(poll(&[q], false, 0), (LEFT, false));
        assert_eq!(poll(&[q, tab], true, 0), (LEFT | LEFT_SHOULDER, false));
        assert_eq!(poll(&[q, ks(b'E')], true, 0), (LEFT | RIGHT_SHOULDER, false));
        assert_eq!(poll(&[q], true, 1), (LEFT | LEFT_SHOULDER, false));
        assert_eq!(poll(&[], false, 0), (0, false));
        assert_eq!(poll(&[tab, q], false, 0), (LEFT_SHOULDER, false));
        assert_eq!(poll(&[tab, q], true, 0), (LEFT_SHOULDER | RIGHT_SHOULDER, true));
        assert_eq!(poll(&[tab], true, 0), (LEFT_SHOULDER, true));
        assert_eq!(poll(&[], false, 0), (0, false));
    }

    #[test]
    fn shared_vehicle_bindings_follow_the_actual_remap() {
        let mut cfg = default_bindings();
        cfg.buttons = vec![(b'T', LEFT_SHOULDER), (0x04, RIGHT_SHOULDER)];
        cfg.radio_vks = vec![0x04, b'R'];
        let mut p = RadioWheelPulse::default();
        assert_eq!(p.route(&cfg, &[ks(b'T')], MB_MIDDLE, true, true), (false, true, true));
        assert_eq!(p.route(&cfg, &[], 0, true, false), (false, false, false));
        assert_eq!(p.route(&cfg, &[ks(b'T'), ks(b'R')], 0, true, true), (true, false, false));
        assert_eq!(p.route(&cfg, &[ks(b'T')], MB_MIDDLE, false, true), (false, false, false));
    }

    #[test]
    fn horn_and_radio_keys_act_only_in_a_vehicle() {
        let mut b = default_bindings();
        b.horn_vks = vec![b'G'];
        b.radio_vks = vec![b'Q'];
        // On foot: Q is cover (RB), G does nothing.
        assert_eq!(eval_buttons(&b, &[ks(b'Q')], 0, false, false, false), RIGHT_SHOULDER);
        assert_eq!(eval_buttons(&b, &[ks(b'G')], 0, false, false, false), 0);
        // Driving: G is the horn (LS), Q is D-pad Left (radio / vehicle menu), not cover (RB).
        assert_eq!(eval_buttons(&b, &[ks(b'G')], 0, true, false, false), LEFT_STICK);
        assert_eq!(eval_buttons(&b, &[ks(b'Q')], 0, true, false, false), LEFT);
        b.headlights_vks = vec![b'H'];
        // On foot H does nothing; driving, H is headlights (B).
        assert_eq!(eval_buttons(&b, &[ks(b'H')], 0, false, false, false), 0);
        assert_eq!(eval_buttons(&b, &[ks(b'H')], 0, true, false, false), B);
    }

    /// W / S drive only with keyboard_driving on (#2278); their help says so.
    #[test]
    fn the_gas_and_brake_rows_name_the_keyboard_driving_toggle() {
        for key in ["move_up", "move_down"] {
            let m = CONTROLS.iter().find(|m| m.key == key).expect("a row");
            assert!(m.about.contains("Keyboard driving"), "{key}: {}", m.about);
        }
    }

    #[test]
    fn classic_preset_keys_emit_the_games_default_pad_actions() {
        let b = build_bindings(&preset_entries(Profile::Classic));
        let press = |vk: u8| eval_buttons(&b, &[ks(vk)], 0, false, false, false);
        // Shift runs (L3), it does not jump (A).
        assert_eq!(press(0x10), LEFT_STICK);
        // Space jumps (A), it does not melee (X).
        assert_eq!(press(0x20), A);
        // Ctrl crouches (B).
        assert_eq!(press(0x11), B);
        // F / E interact or enter (Y), not D-pad Right.
        assert_eq!(press(b'F'), Y);
        assert_eq!(press(b'E'), Y);
        // R moves the puzzle stick without pressing a pad button.
        assert_eq!(press(b'R'), 0);
        assert!(any_bound_vk_held(&[ks(b'R')], 0, &b.right_drag_vks));
        assert!(any_bound_vk_held(&[], MB_X2, &b.right_drag_vks));
        assert_eq!(press(b'Q'), RIGHT_SHOULDER);
        assert_eq!(press(b'C'), RIGHT_STICK);
        // Tab is the loadout / holster (LB); CapsLock is focus (LS+RS).
        assert_eq!(press(0x09), LEFT_SHOULDER);
        assert_eq!(press(0x14), LEFT_STICK | RIGHT_STICK);
        // Tab can stay held while the mouse switches panels (LB + RB).
        assert_eq!(
            eval_buttons(&b, &[ks(0x09)], MB_MIDDLE, false, false, false),
            LEFT_SHOULDER | RIGHT_SHOULDER,
        );
        assert_eq!(eval_buttons(&b, &[], MB_MIDDLE, false, false, false), RIGHT_SHOULDER);
        // Keyboard B still sends melee (X).
        assert_eq!(press(b'B'), X);
        // In a vehicle: Space handbrake is A (same button), G horn, Q D-pad Left, H headlights.
        assert_eq!(eval_buttons(&b, &[ks(0x20)], 0, true, false, false), A);
        assert_eq!(eval_buttons(&b, &[ks(b'G')], 0, true, false, false), LEFT_STICK);
        assert_eq!(eval_buttons(&b, &[ks(b'Q')], 0, true, false, false), LEFT);
        assert_eq!(eval_buttons(&b, &[ks(b'H')], 0, true, false, false), B);
        // On foot G walks (no pad button) and H is only headlights in a vehicle.
        assert_eq!(press(b'G'), 0);
        assert_eq!(press(b'H'), 0);
    }

    #[test]
    fn releasing_right_in_a_vehicle_keeps_precision_until_the_modifier_is_up() {
        let mut keys = KeySticks::default();
        let start = Instant::now();
        let mut poll = |ms, fine, right: Stick| {
            let enabled = KeySticks::accepts_input(true, fine, right != (0.0, 0.0));
            keys.poll(start + std::time::Duration::from_millis(ms), enabled, fine, (0.0, 1.0), right)
        };
        assert_eq!(poll(0, true, (0.0, 1.0)).unwrap().0.1, 0.16);
        let (left, right) = poll(50, true, (0.0, 0.0)).unwrap();
        assert!((left.1 - 0.21).abs() < 1e-5);
        assert_eq!(right, (0.0, 0.0));
        assert!(poll(60, false, (0.0, 0.0)).is_none());
        assert!(poll(70, false, (1.0, 0.0)).is_some());
    }

    #[test]
    fn stick_taps_build_travel_by_time_and_return_to_center() {
        let start = Instant::now();
        let mut keys = KeySticks::default();
        let rest = (0.0, 0.0);
        let up = (0.0, 1.0);
        assert!(keys.poll(start, true, false, up, rest).is_none());
        let tap = keys.poll(start, true, false, (1.0, 1.0), up).unwrap();
        assert!((tap.0.0.hypot(tap.0.1) - 0.22).abs() < 1e-5);
        assert_eq!(tap.1, (0.0, 0.22));
        assert_eq!(keys.poll(start, true, false, (1.0, 1.0), up), Some(tap));
        let at = |ms| start + std::time::Duration::from_millis(ms);
        let partial = keys.poll(at(50), true, false, rest, up).unwrap();
        assert_eq!(partial.0, rest);
        assert!((partial.1.1 - 0.35).abs() < 1e-5);
        assert!(keys.poll(at(66), true, false, rest, rest).unwrap().1.1 < 0.35);
        assert!(keys.poll(at(100), true, false, rest, rest).is_none());
        assert_eq!(keys.poll(at(120), true, true, up, rest).unwrap().0.1, 0.16);
        assert!(keys.poll(at(150), false, true, up, up).is_none());
        assert!(keys.poll(at(151), true, false, up, rest).is_none());
    }

    #[test]
    fn keyboard_sticks_have_independent_precision_and_no_latched_turns() {
        let mut keys = KeySticks::default();
        let t = Instant::now();
        let at = |ms| t + std::time::Duration::from_millis(ms);
        for n in 0..=8 {
            keys.poll(at(n * 50), true, true, (1.0, 1.0), (-1.0, 0.0));
        }
        assert_eq!(keys.right, (-0.5, 0.0));
        assert!((keys.left.0.hypot(keys.left.1) - 0.5).abs() < 1e-5);
        let turn = keys.poll(at(425), true, true, (0.0, 0.0), (1.0, 0.0)).unwrap();
        assert!(turn.1.0 > -0.5 && turn.1.0 < 0.0);
        for n in 9..=20 {
            keys.poll(at(n * 50), true, false, (0.0, 0.0), (1.0, 0.0));
        }
        assert_eq!(keys.right, (1.0, 0.0));
        assert!(keys.poll(at(1300), true, false, (0.0, 0.0), (0.0, 0.0)).is_none());
    }

    #[test]
    fn walk_stick_keeps_direction_and_shortens() {
        let (x, y) = walk_stick(1.0, 1.0, 0.4);
        assert!((x.hypot(y) - 0.4).abs() < 1e-5);
        assert!((x - y).abs() < 1e-6);
        let (x, y) = walk_stick(0.0, -1.0, 0.4);
        assert!(x.abs() < 1e-6 && (y + 0.4).abs() < 1e-6);
        assert_eq!(walk_stick(0.0, 0.0, 0.4), (0.0, 0.0));
    }

    #[test]
    fn ads_sensitivity_scales_only_while_aiming_armed() {
        assert!((effective_look_sensitivity(0.8, 0.5, false) - 0.8).abs() < 1e-6);
        assert!((effective_look_sensitivity(0.8, 0.5, true) - 0.4).abs() < 1e-6);
    }

    #[cfg(windows)]
    #[test]
    fn on_the_map_the_wheel_mode_keeps_the_mouse_and_gives_the_map_the_wheel_alone() {
        use windows_sys::Win32::UI::WindowsAndMessaging as wm;
        let buttons = [
            wm::WM_LBUTTONDOWN,
            wm::WM_LBUTTONUP,
            wm::WM_RBUTTONDOWN,
            wm::WM_RBUTTONUP,
            wm::WM_MBUTTONDOWN,
            wm::WM_MBUTTONUP,
            wm::WM_XBUTTONDOWN,
            wm::WM_XBUTTONUP,
        ];
        // `LARP_MAP_MOUSE=wheel`: the wheel goes to the map and only there
        // (the play handling, which makes D-pad presses of it, never sees it).
        assert_eq!(map_route(true, wm::WM_MOUSEWHEEL), MapRoute { let_go: false, to_map: true });
        // Moves, raw input, the buttons and the focus stay on the captured
        // path, as in play. The mouse is never let go, so nothing is taken
        // back when the map closes.
        for m in [wm::WM_MOUSEMOVE, wm::WM_INPUT, wm::WM_KILLFOCUS, wm::WM_SETFOCUS, wm::WM_ACTIVATE]
            .into_iter()
            .chain(buttons)
        {
            assert_eq!(map_route(true, m), MapRoute { let_go: false, to_map: false }, "message {m:#x}");
        }
        // The full map mouse, as before: let go, and the map takes the moves,
        // the buttons (not an X button's up) and the wheel.
        for m in [wm::WM_MOUSEMOVE, wm::WM_MOUSEWHEEL].into_iter().chain(buttons) {
            let to_map = m != wm::WM_XBUTTONUP;
            assert_eq!(map_route(false, m), MapRoute { let_go: true, to_map }, "message {m:#x}");
        }
        assert_eq!(map_route(false, wm::WM_INPUT), MapRoute { let_go: true, to_map: false });
    }

    #[test]
    fn discarding_direct_or_manual_look_always_invalidates_blended_motion() {
        for (was_manual, on_pad) in [(false, false), (true, true), (false, true)] {
            let manual = AtomicBool::new(was_manual);
            let active = AtomicBool::new(on_pad);
            let mut sample = Some((7, -3));
            discard_look(&manual, &active, || sample = None);
            assert_eq!(sample, None);
            assert!(!manual.load(Ordering::Relaxed));
            assert_eq!(active.load(Ordering::Relaxed), on_pad && !was_manual);
        }
    }

    #[test]
    fn discard_motion_clears_armed_aiming_so_look_sensitivity_stays_at_the_base() {
        ARMED_AIMING.store(true, Ordering::Relaxed);
        discard_motion();
        assert!(!ARMED_AIMING.load(Ordering::Relaxed));
    }


    #[test]
    fn lmb_melee_only_on_foot_unarmed_and_when_on() {
        let run = |on_foot, wheel, mb, enabled, unarmed| {
            let mut b = 0;
            apply_lmb_melee(on_foot, wheel, mb, enabled, unarmed, &mut b);
            b & X != 0
        };
        assert!(run(true, false, MB_LEFT, true, Some(true)));
        assert!(!run(true, false, MB_LEFT, false, Some(true)));
        assert!(!run(true, false, MB_LEFT, true, Some(false)));
        assert!(!run(true, false, MB_LEFT, true, None));
        assert!(!run(false, false, MB_LEFT, true, Some(true)));
        assert!(!run(true, true, MB_LEFT, true, Some(true)));
        assert!(!run(true, false, MB_RIGHT, true, Some(true)));
    }

    #[test]
    fn reset_text_leaves_walk_to_the_environment() {
        assert!(!parse_ini_text(&default_controls_ini_text(false)).contains_key("walk"));
    }

    #[test]
    fn modifier_vks_match_left_and_right_host_keys() {
        // Host reports VK_LSHIFT (0xA0), VK_RCONTROL (0xA3), VK_LMENU (0xA4)
        let keys = [ks(0xA0), ks(0xA3), ks(0xA4)];
        assert!(key_held(&keys, 0x10), "generic SHIFT must match VK_LSHIFT");
        assert!(key_held(&keys, 0xA0), "explicit LSHIFT must match VK_LSHIFT");
        assert!(!key_held(&keys, 0xA1), "explicit RSHIFT must not match VK_LSHIFT");
        assert!(key_held(&keys, 0x11), "generic CTRL must match VK_RCONTROL");
        assert!(key_held(&keys, 0x12), "generic ALT must match VK_LMENU");
    }

    fn default_bindings() -> Bindings {
        Bindings {
            buttons: vec![
                (0x1B, MENU),
                (b'V', VIEW),
                (0x10, A),
                (0x0D, A),
                (0x20, X),
                (b'R', B),
                (0x08, B),
                (b'F', Y),
                (b'E', RIGHT),
                (0x27, RIGHT),
                (0x09, LEFT_SHOULDER),
                (b'Q', RIGHT_SHOULDER),
                (0x11, LEFT_STICK),
                (b'C', RIGHT_STICK),
            ],
            focus_vks: vec![0x14],
            map_vks: vec![b'M'],
            left_trigger_vk: b'Z',
            right_trigger_vk: b'X',
            move_up: vec![b'W'],
            move_down: vec![b'S'],
            move_left: vec![b'A'],
            move_right: vec![b'D'],
            cruise_vks: vec![0x11],
            rs_up: vec![b'I'],
            rs_left: vec![b'J'],
            rs_down: vec![b'K'],
            rs_right: vec![b'L'],
            handbrake_vk: 0x20,
            right_stick_mouse_vk: 0x12,
            walk_vks: Vec::new(),
            horn_vks: Vec::new(),
            radio_vks: Vec::new(),
            headlights_vks: Vec::new(),
            left_drag_vks: Vec::new(),
            right_drag_vks: Vec::new(),
            flight: FlightBinds::default(),
        }
    }

    fn keys_of(
        bound: &[(larp_core::pad::PadControl, Vec<u8>)],
        control: larp_core::pad::PadControl,
    ) -> Vec<u8> {
        bound
            .iter()
            .find(|(c, _)| *c == control)
            .map(|(_, keys)| keys.clone())
            .unwrap_or_default()
    }

    #[test]
    fn prompts_get_the_keys_that_drive_each_control() {
        use larp_core::pad::PadControl as C;
        let bound = bound_keys_of(&default_bindings());
        // Issue #62: the prompts named the stand-in pad's keys (Y, X, C, F, ...)
        // while mouse & keyboard reads these.
        assert_eq!(keys_of(&bound, C::Y), vec![b'F']);
        assert_eq!(keys_of(&bound, C::X), vec![0x20]);
        assert_eq!(keys_of(&bound, C::A), vec![0x10, 0x0D]);
        assert_eq!(keys_of(&bound, C::Right), vec![b'E', 0x27]);
        assert_eq!(keys_of(&bound, C::LeftStick), vec![0x11]);
        assert_eq!(keys_of(&bound, C::RightStick), vec![b'C', 0x04]);
        assert_eq!(keys_of(&bound, C::LeftShoulder), vec![0x09, 0x05]);
        assert_eq!(keys_of(&bound, C::RightTrigger), vec![0x01, b'X']);
        assert_eq!(keys_of(&bound, C::LeftTrigger), vec![0x02, b'Z']);
        assert_eq!(keys_of(&bound, C::LeftStickUp), vec![b'W']);
        // The mouse still drives the right stick, so its prompt keeps the stick icon.
        assert!(keys_of(&bound, C::RightStickUp).is_empty());
    }

    /// Test #26: a Custom layout with R on reload and the puzzle drag on
    /// Mouse5 only showed the stick's R in a two-stick puzzle, and R did not
    /// move it. Such a layout names the stick's keys; Classic PC, whose R
    /// drags it, keeps the picture.
    #[test]
    fn the_right_stick_prompt_names_its_keys_when_r_does_not_drag_it() {
        use larp_core::pad::PadControl as C;
        let mut entries = preset_entries(Profile::Classic);
        entries.insert("reload".into(), "R".into());
        entries.insert("right_stick_drag".into(), "MOUSE5".into());
        let custom = build_bindings(&entries);
        let bound = bound_keys_of(&custom);
        assert_eq!(keys_of(&bound, C::RightStickUp), vec![b'I']);
        assert_eq!(keys_of(&bound, C::RightStickLeft), vec![b'J']);
        assert_eq!(keys_of(&bound, C::RightStickDown), vec![b'K']);
        assert_eq!(keys_of(&bound, C::RightStickRight), vec![b'L']);
        let classic = bound_keys_of(&build_bindings(&preset_entries(Profile::Classic)));
        assert!(keys_of(&classic, C::RightStickUp).is_empty(), "R drags it: the picture stays");
    }

    #[test]
    fn a_key_bound_twice_to_one_control_is_listed_once() {
        use larp_core::pad::PadControl as C;
        let mut cfg = default_bindings();
        cfg.buttons.push((b'F', Y));
        cfg.right_trigger_vk = 0x01;
        let bound = bound_keys_of(&cfg);
        assert_eq!(keys_of(&bound, C::Y), vec![b'F']);
        assert_eq!(keys_of(&bound, C::RightTrigger), vec![0x01]);
    }

    #[test]
    fn parse_vk_supports_extended_keys() {
        assert_eq!(parse_vk("SHIFT"), Some(0x10));
        assert_eq!(parse_vk("LSHIFT"), Some(0xA0));
        assert_eq!(parse_vk("RCTRL"), Some(0xA3));
        assert_eq!(parse_vk("F5"), Some(0x74));
        assert_eq!(parse_vk("NUM0"), Some(0x60));
        assert_eq!(parse_vk("0x45"), Some(0x45));
    }

    #[test]
    fn vk_name_round_trips_with_parse_vk() {
        for vk in [
            b'W', b'E', b'0', b'9', 0x20, 0x10, 0x11, 0x12, 0x09, 0x0D, 0x1B, 0x08, 0x25, 0x26,
            0x27, 0x28, 0x14, 0x2D, 0x2E, 0x24, 0x23, 0x21, 0x22, 0x70, 0x7B, 0x60, 0x69, 0x6A, 0x6B, 0x6D, 0x6E, 0x6F, 0xBD,
            0xBB, 0xBC, 0xBE, 0xBF, 0xBA, 0xDB, 0xDD, 0xDC, 0xC0, 0xDE,
        ] {
            let name = vk_name(vk);
            assert_eq!(parse_vk(&name), Some(vk), "round-trip failed for {vk:#x} ({name})");
        }
    }

    #[test]
    fn upsert_ini_key_preserves_comments_and_deduplicates_aliases() {
        let raw = "# User comment\n[Controls]\na = Shift\nsensitivity = 1.5\njump = Space\n";
        let updated = upsert_ini_key(raw, "sprint", &["a"], "Ctrl");
        assert!(updated.contains("# User comment"));
        assert!(updated.contains("[Controls]"));
        assert!(updated.contains("sprint = Ctrl"));
        assert!(!updated.contains("a = Shift"));
        assert!(updated.contains("sensitivity = 1.5"));
        let parsed = parse_ini_text(&updated);
        assert_eq!(parsed.get("sprint").map(String::as_str), Some("Ctrl"));
        assert!(!parsed.contains_key("a"));
    }

    #[test]
    fn unbound_value_clears_control_binding() {
        let map = parse_ini_text("jump = none\nsprint = unbound\nshoot_key = none\n");
        let b = build_bindings(&map);
        assert!(!b.buttons.iter().any(|&(_, bit)| bit == X));
        assert!(!b.buttons.iter().any(|&(vk, bit)| bit == A && vk == 0x10));
        assert_eq!(b.right_trigger_vk, 0);
    }

    #[test]
    fn focus_presses_ls_and_rs_and_mouse4_override_suppresses_default_lb() {
        // Default: CapsLock presses LS + RS, while Mouse4 keeps default LB.
        let def = build_bindings(&HashMap::new());
        assert_eq!(eval_buttons(&def, &[ks(0x14)], 0, false, false, false), LEFT_STICK | RIGHT_STICK);
        assert_eq!(eval_buttons(&def, &[], MB_X1, false, false, false), LEFT_SHOULDER);

        // Rebound to Mouse4: Mouse4 presses LS + RS only (does not also trigger LB).
        let map = parse_ini_text("focus = Mouse4\n");
        let b = build_bindings(&map);
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, false), LEFT_STICK | RIGHT_STICK);
        assert_eq!(eval_buttons(&b, &[], MB_X2, false, false, false), RIGHT_SHOULDER);
        assert_eq!(parse_vk("Mouse4"), Some(0x05));
        assert_eq!(parse_vk("Mouse5"), Some(0x06));
        assert_eq!(vk_name(0x05), "Mouse4");
        assert_eq!(vk_name(0x06), "Mouse5");
    }

    #[test]
    fn melee_alias_and_mouse_button_trigger_binds() {
        assert_eq!(parse_vk("Mouse1"), Some(0x01));
        assert_eq!(parse_vk("LMB"), Some(0x01));
        assert_eq!(parse_vk("Mouse2"), Some(0x02));
        assert_eq!(vk_name(0x01), "Mouse1");
        assert_eq!(vk_name(0x02), "Mouse2");
        // `melee = Mouse4`: Mouse4 presses X (melee), not the LB fallback.
        let map = parse_ini_text("melee = Mouse4\n");
        let b = build_bindings(&map);
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, false), X);
        // `rt = Mouse4`: Mouse4 is claimed by the trigger, no LB fallback.
        let map = parse_ini_text("rt = Mouse4\n");
        let b = build_bindings(&map);
        assert_eq!(b.right_trigger_vk, 0x05);
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, false), 0);
    }

    #[test]
    fn melee_adds_a_key_for_x_beside_jump() {
        let mouse4 = |b: &Bindings| eval_buttons(b, &[], MB_X1, false, false, false);
        let space = |b: &Bindings| eval_buttons(b, &[ks(0x20)], 0, false, false, false);
        // An explicit X binding and a separate melee binding both emit X.
        let b = build_bindings(&parse_ini_text("jump = SPACE\nmelee = Mouse4\n"));
        assert_eq!(mouse4(&b), X, "Mouse4 presses X, not LB");
        assert_eq!(space(&b), X, "Space still jumps");
        // Melee alone keeps jump's default key.
        let b = build_bindings(&parse_ini_text("melee = Mouse4\n"));
        assert_eq!(space(&b), X, "Space still jumps");
        // Each is cleared on its own.
        let b = build_bindings(&parse_ini_text("jump = none\nmelee = Mouse4\n"));
        assert_eq!(mouse4(&b), X);
        assert_eq!(space(&b), 0);
        let b = build_bindings(&parse_ini_text("jump = SPACE\nmelee = none\n"));
        assert_eq!(space(&b), X);
    }

    #[test]
    fn driving_space_maps_to_a_handbrake_without_on_foot_binding() {
        let cfg = default_bindings();
        let buttons = eval_buttons(&cfg, &[ks(0x20)], 0, true, false, false);
        assert_ne!(buttons & A, 0, "Space should press A handbrake while driving");
        assert_eq!(buttons & X, 0, "Space must not also trigger on-foot X binding");
    }

    #[test]
    fn held_cinematic_aim_survives_director_change_without_rebinding_driver_fire() {
        let mut cfg = default_bindings();
        cfg.left_trigger_vk = 0x02;
        cfg.right_trigger_vk = 0x01;
        let mut ramps = DriveRamps::default();
        let mut sample = |mb, cine, allowed| {
            let mut pad = movement_pad(&cfg, &[], mb, 0);
            ramps.keep_aim(true, mb, cine, allowed);
            ramps.apply(&cfg, DriveTuning::DEFAULT, &[], mb, Instant::now(), true, false, cine, &mut pad);
            (pad.left_trigger, pad.right_trigger, pad.buttons & RIGHT_SHOULDER)
        };
        let both = MB_LEFT | MB_RIGHT;
        assert_eq!(sample(both, false, true), (0., 0., RIGHT_SHOULDER));
        assert_eq!(sample(MB_RIGHT, true, true), (1., 0., 0));
        assert_eq!(sample(both, false, true), (1., 1., 0));
        assert_eq!(sample(MB_LEFT, false, true), (0., 1., 0));
        assert_eq!(sample(0, false, true), (0., 0., 0));
        assert_eq!(sample(MB_LEFT, false, true), (0., 0., RIGHT_SHOULDER));
        sample(MB_RIGHT, true, true);
        assert_eq!(sample(MB_RIGHT, false, false), (0., 0., 0));
        assert_eq!(sample(both, false, true), (0., 0., RIGHT_SHOULDER));
        assert!(!ramps.keep_aim(false, MB_RIGHT, true, true));
    }

    #[test]
    fn driving_rmb_does_not_strobe_lb_while_lmb_fires_rb() {
        let cfg = default_bindings();
        let sample = |mb, wheel, cinematic| {
            let mut pad = PadState { left_trigger: f32::from(mb & MB_RIGHT != 0),
                                     right_trigger: f32::from(mb & MB_LEFT != 0), ..Default::default() };
            DriveRamps::default().apply(&cfg, DriveTuning::DEFAULT, &[], mb, Instant::now(),
                                        true, wheel, cinematic, &mut pad);
            pad
        };
        let brake = sample(MB_RIGHT, false, false);
        assert_eq!((brake.buttons & LEFT_SHOULDER, brake.left_trigger), (0, 0.0));
        assert_ne!(sample(MB_LEFT, false, false).buttons & RIGHT_SHOULDER, 0);
        assert_eq!(sample(MB_LEFT, true, false).buttons & RIGHT_SHOULDER, 0);
        let cin = sample(MB_LEFT | MB_RIGHT, false, true);
        assert_eq!((cin.buttons, cin.left_trigger, cin.right_trigger), (0, 1.0, 1.0));
    }

    #[test]
    fn driving_preserves_gas_brake_and_motorcycle_lean() {
        let cfg = default_bindings();
        let keys = [ks(b'W'), ks(0xA0)];
        let mut pad = PadState { buttons: eval_buttons(&cfg, &keys, 0, true, false, false), ..Default::default() };
        DriveRamps::default().apply(&cfg, DriveTuning::DEFAULT, &keys, 0, Instant::now(), true, false, false, &mut pad);
        assert_eq!((pad.left_trigger, pad.right_trigger, pad.left_y), (0.0, 0.22, 1.0));
        assert_eq!(pad.buttons & A, 0, "Shift lean should suppress on-foot A binding");
    }

    #[test]
    fn driving_handbrake_sends_a_normally_and_yields_to_x_in_cinematic_mode() {
        let mut cfg = default_bindings();
        cfg.buttons.push((b'G', X));
        let space = [ks(0x20)];
        // On foot: Space remains X.
        assert_eq!(eval_buttons(&cfg, &space, 0, false, false, false), X);
        // Normal driving: Space becomes A (Handbrake) and suppresses X.
        assert_eq!(eval_buttons(&cfg, &space, 0, true, false, false), A);
        // Normal driving with secondary X key held simultaneously: keeps both A and X.
        let space_and_g = [ks(0x20), ks(b'G')];
        assert_eq!(eval_buttons(&cfg, &space_and_g, 0, true, false, false), A | X);
        // Cinematic camera in vehicle: Space yields back to X (Enable Auto Drive).
        assert_eq!(eval_buttons(&cfg, &space, 0, true, true, false), X);
        // Mouse4 bound to handbrake: stays LB on foot, pulls pure handbrake (A) while driving.
        let mut mb_cfg = default_bindings();
        mb_cfg.handbrake_vk = 0x05;
        assert_eq!(eval_buttons(&mb_cfg, &[], MB_X1, false, false, false), LEFT_SHOULDER);
        assert_eq!(eval_buttons(&mb_cfg, &[], MB_X1, true, false, false), A);
    }

    #[test]
    fn auto_center_mode_parses_all_aliases_and_normalizes_right_stick() {
        assert_eq!(AutoCenterMode::parse("auto"), Some(AutoCenterMode::Auto));
        assert_eq!(AutoCenterMode::parse("pc"), Some(AutoCenterMode::Auto));
        assert_eq!(AutoCenterMode::parse("0"), Some(AutoCenterMode::Off));
        assert_eq!(AutoCenterMode::parse("off"), Some(AutoCenterMode::Off));
        assert_eq!(AutoCenterMode::parse("1"), Some(AutoCenterMode::On));
        assert_eq!(AutoCenterMode::parse("true"), Some(AutoCenterMode::On));
        assert_eq!(AutoCenterMode::parse("invalid"), None);

        assert_eq!(normalize_unit_circle(1.0, 0.0), (1.0, 0.0));
        let (dx, dy) = normalize_unit_circle(1.0, 1.0);
        assert!((dx.hypot(dy) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn modern_default_binds_no_flight_or_drag_keys() {
        let b = build_bindings(&HashMap::new());
        assert!(!b.flight.any());
        assert!(b.left_drag_vks.is_empty() && b.right_drag_vks.is_empty());
        // An explicitly selected Modern PC profile can omit its bindings.
        assert_eq!(infer_profile(&parse_ini_text("profile = modern\n")), Profile::Modern);
        let mut modern = HashMap::new();
        modern.insert("profile".to_owned(), "modern".to_owned());
        assert_eq!(with_preset_additions(&modern, Profile::Modern), modern);
    }

    #[test]
    fn hints_follow_the_live_seat_bindings_without_replacing_yaw_or_fire() {
        let mut cfg = build_bindings(&preset_entries(Profile::Classic));
        assert_eq!(seat_keys(&cfg, false).unwrap().keys, [b'X', b'W']);
        assert_eq!(seat_keys(&cfg, true).unwrap().keys, [0x20, 0x60]);
        cfg.flight.fire = vec![b'V'];
        assert_eq!(seat_keys(&cfg, true).unwrap().keys, [b'V', 4]);
        cfg.right_trigger_vk = 1;
        assert_eq!(seat_keys(&cfg, false).unwrap().keys, [b'W', 0]);
        let mut ramps = DriveRamps::default();
        for (mb, gas) in [(MB_LEFT, false), (0, true), (0, true), (0, false)] {
            let keys = if gas { vec![ks(b'W')] } else { Vec::new() };
            let mut pad = movement_pad(&cfg, &keys, mb, 0);
            ramps.apply(&cfg, DriveTuning::DEFAULT, &keys, mb, Instant::now(), true, false, false, &mut pad);
            assert_eq!(pad.right_trigger > 0.0, gas);
            assert_eq!(pad.buttons & RIGHT_SHOULDER != 0, mb != 0);
        }
        cfg.right_trigger_vk = 5;
        cfg.move_up = vec![b'T', b'T'];
        assert_eq!(seat_keys(&cfg, false).unwrap().keys, [b'T', 0]);
        cfg.move_up.clear();
        assert_eq!(seat_keys(&cfg, false).map(|r| r.keys), (driver_ls(&cfg) != 0).then_some([0; 2]));
        cfg.horn_vks.clear();
        cfg.buttons.retain(|&(_, bit)| bit != LEFT_STICK);
        assert_eq!(seat_keys(&cfg, false), None);
        for (vk, expected) in [(b'Q', X), (b'V', RIGHT_SHOULDER), (b'V', RIGHT_SHOULDER), (0, 0)] {
            let keys = [KeyState { virtual_key: vk, ..Default::default() }];
            let mut bits = eval_flight_buttons(&cfg, &keys, 0, true);
            let mut pad = PadState::default();
            apply_flight_overrides(&cfg, &keys, 0, &mut bits, &mut pad.left_trigger,
                &mut pad.right_trigger, &mut pad.left_x, &mut pad.left_y);
            assert_eq!(bits & (X | RIGHT_SHOULDER), expected);
        }
    }

    #[test]
    fn ls_notice_follows_live_driver_route_even_when_movie_still_says_shift() {
        let mut b = build_bindings(&parse_ini_text("ls = SHIFT\nhorn = G\n"));
        let pad = |b: &Bindings, vk, drive| routed_buttons(b, &[ks(vk)], 0, drive, false, true, false);
        assert_ne!(pad(&b, 0x10, false) & LEFT_STICK, 0);
        assert_eq!(pad(&b, 0x10, true) & LEFT_STICK, 0);
        assert_ne!(pad(&b, b'G', true) & LEFT_STICK, 0);
        assert!(seat_label(seat_keys(&b, false).unwrap()).starts_with("LS  G"));
        b.buttons.retain(|&(_, bit)| bit != LEFT_STICK);
        b.horn_vks = vec![0x79, b'V'];
        assert!(ls_conflict(&b, &[0x10], &[ks(0x10)], 0, 0));
        assert!(!ls_conflict(&b, &[0x10], &[ks(0x10)], 0, LEFT_STICK));
        assert_eq!(seat_keys(&b, false).unwrap().ls, b'V');
        assert_ne!(pad(&b, b'V', true) & LEFT_STICK, 0);
        assert!(seat_keys(&b, true).is_none_or(|r| r.ls == 0));
        b.map_vks.push(b'V');
        assert_eq!(driver_ls(&b), 0);
        b.horn_vks.clear();
        assert_eq!(driver_ls(&b), 0);
        b.buttons.push((b'H', LEFT_STICK));
        assert_eq!(driver_ls(&b), b'H');
        assert_ne!(pad(&b, b'H', true) & LEFT_STICK, 0);

        let mut hint = SeatHint::default();
        let route = seat_keys(&b, false);
        assert!(hint.step(route, true, true, 0));
        assert!(hint.step(route, true, true, 4_000_000));
        hint.ls_edge(true);
        assert!(hint.step(route, true, true, 4_000_001));
        hint.ls_edge(true);
        assert!(hint.step(route, true, true, 8_000_001));
        hint.ls_edge(true);
        assert!(!hint.step(route, true, true, 8_000_002));
    }

    #[test]
    fn hint_expires_even_when_held_and_rearms_after_release() {
        let mut hint = SeatHint::default();
        let route = Some(SeatKeys { pilot: false, keys: [b'X', b'W'], ls: 0 });
        assert!(hint.step(route, false, true, 0));
        assert!(!hint.step(route, true, true, 1));
        assert!(hint.step(route, true, true, 4_000_000));
        assert!(!hint.shown);
        assert!(!hint.step(route, true, true, 12_000_000));
        assert!(!hint.step(route, false, true, 12_000_001));
        assert!(hint.step(route, true, true, 12_000_002));
        assert!(hint.step(None, false, true, 12_000_003));
        assert!(!hint.shown);
        assert!(notice_rect(16, 16, 16).is_none());
        for (w, h) in [(640, 480), (1920, 1080), (1280, 720)] {
            let (x, y, width, height) = notice_rect(w, h, 40).unwrap();
            assert!(x >= 0 && x + width <= w && y + height < h / 2);
        }
    }

    #[test]
    fn late_press_waits_once_and_release_cancels_even_at_deadline() {
        let route = Some(SeatKeys { pilot: true, keys: [32, 96], ls: 0 });
        let mut hint = SeatHint::default();
        assert!(!hint.step(route, false, false, 0));
        assert!(hint.step(route, false, true, 2_000_000));
        assert!(hint.step(route, false, true, 6_000_000));
        assert!(!hint.step(route, true, true, 9_000_000));
        assert!(hint.pending);
        assert!(hint.step(route, true, true, 12_000_000));
        assert!(hint.shown && !hint.pending);
        assert!(hint.step(route, true, true, 16_000_000));
        assert!(!hint.step(route, true, true, 23_000_000));
        assert!(!hint.step(route, false, true, 24_000_000));
        assert!(hint.step(route, true, true, 25_000_000));
        assert!(hint.step(route, false, true, 29_000_000));
        assert!(!hint.step(route, true, false, 32_000_000));
        assert!(!hint.step(route, false, true, 35_000_000));
        assert!(!hint.pending && !hint.shown);
        assert!(!hint.step(route, true, false, 36_000_000));
        assert!(hint.step(route, true, true, 37_000_000));
        assert!(hint.step(None, false, false, 38_000_000));
        assert!(!hint.pending && !hint.shown);
    }

    #[test]
    fn seat_attempt_tracks_rebound_trigger_and_drops_reserved_or_dual_flight_keys() {
        let mut cfg = build_bindings(&preset_entries(Profile::Classic));
        cfg.right_trigger_vk = 5;
        assert!(!seat_attempt(&cfg, false, &[], MB_LEFT));
        assert!(seat_attempt(&cfg, false, &[], MB_X1));
        assert!(seat_attempt(&cfg, true, &[ks(b'Q')], 0));
        cfg.flight.fire = vec![0x74, 0x75, 0x77, b'Q', 0x12, 32, 96];
        cfg.flight.yaw_right.push(0xA4);
        assert_eq!(seat_keys(&cfg, true).unwrap().keys, [32, 96]);
    }

    #[test]
    fn manual_handoff_clears_both_axes_and_filter_but_preserves_drag_counts() {
        let x = AtomicI32::new(17);
        let y = AtomicI32::new(-9);
        let mut filter = LookFilter::default();
        for preserve in [true, false] {
            filter.vx = 1.0;
            filter.vy = -1.0;
            filter.last_motion = Some(Instant::now());
            reset_manual_stick(&mut filter, &x, &y, preserve);
            assert_eq!((filter.vx, filter.vy), (0.0, 0.0));
            assert!(filter.last_motion.is_none());
            assert_eq!((x.load(Ordering::Relaxed), y.load(Ordering::Relaxed)),
                if preserve { (17, -9) } else { (0, 0) });
        }
    }

    #[test]
    fn classic_preset_flies_with_upstream_console_keys_and_the_numpad() {
        let b = build_bindings(&preset_entries(Profile::Classic));
        let f = &b.flight;
        // Throttle: Num+ / Num- (LMB / RMB are the throttle triggers themselves).
        assert_eq!(f.throttle_up, vec![0x6B]);
        assert_eq!(f.throttle_down, vec![0x6D]);
        // #482's keys first, the numpad as the alternate.
        assert_eq!(f.yaw_left, vec![b'Q', 0x67]);
        assert_eq!(f.yaw_right, vec![b'E', 0x69]);
        assert_eq!(f.pitch_down, vec![b'W', 0x68], "W / Num8: nose down");
        assert_eq!(f.pitch_up, vec![b'S', 0x65], "S / Num5: nose up");
        assert_eq!(f.roll_left, vec![b'A', 0x64]);
        assert_eq!(f.roll_right, vec![b'D', 0x66]);
        assert_eq!(f.fire, vec![0x20, 0x60]);
        assert_eq!(f.gear, vec![b'G']);
        // No key does two flight actions.
        let all: Vec<u8> = f.all().collect();
        let mut unique = all.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(all.len(), unique.len(), "a key is bound to two flight actions: {all:?}");
        assert_eq!(b.left_drag_vks, vec![0x05]);
        assert_eq!(b.right_drag_vks, vec![b'R', 0x06]);
        for k in PRESET_ADDITIONS {
            assert!(CLASSIC_PRESET.iter().any(|&(n, _)| n == *k), "{k} is not in the preset");
            assert!(CONTROLS.iter().any(|m| m.key == *k && m.default_text == "none"), "{k}: unbound by default");
        }
    }

    #[test]
    fn a_classic_file_from_before_the_flight_keys_stays_classic_and_takes_them() {
        // The user's file: profile = classic with the layout as it shipped.
        let mut old = preset_entries(Profile::Classic);
        for k in PRESET_ADDITIONS {
            old.remove(*k);
        }
        old.insert("profile".to_owned(), "classic".to_owned());
        assert_eq!(infer_profile(&old), Profile::Classic);
        let filled = with_preset_additions(&old, Profile::Classic);
        assert_eq!(filled.get("flight_pitch_down").map(String::as_str), Some("W, NUM8"));
        assert_eq!(filled.get("left_stick_drag").map(String::as_str), Some("MOUSE4"));
        // Without the profile line, the old exact layout is Classic PC too.
        old.remove("profile");
        assert_eq!(infer_profile(&old), Profile::Classic);
        // An edited old binding is still Custom; additions are not forced on Custom.
        old.insert("jump".to_owned(), "J".to_owned());
        assert_eq!(infer_profile(&old), Profile::Custom);
        assert!(!build_bindings(&with_preset_additions(&old, Profile::Custom)).flight.any());
        // A flight key the user cleared is respected (not refilled): Custom.
        let mut cleared = preset_entries(Profile::Classic);
        cleared.insert("profile".to_owned(), "classic".to_owned());
        cleared.insert("flight_pitch_down".to_owned(), "none".to_owned());
        assert_eq!(infer_profile(&cleared), Profile::Custom);
    }

    #[test]
    fn switching_to_modern_removes_flight_and_drag_keys() {
        let mut text = "sensitivity = 2.0\nflight_pitch_down = NUM8\nleft_stick_drag = MOUSE4\nprofile = classic\n".to_owned();
        let mut entries = parse_ini_text(&text);
        apply_profile_to(&mut text, &mut entries, Profile::Modern);
        let parsed = parse_ini_text(&text);
        assert!(!parsed.contains_key("flight_pitch_down"));
        assert!(!parsed.contains_key("left_stick_drag"));
        assert_eq!(parsed.get("sensitivity").map(String::as_str), Some("2.0"));
        apply_profile_to(&mut text, &mut entries, Profile::Classic);
        let parsed = parse_ini_text(&text);
        assert_eq!(parsed.get("flight_roll_right").map(String::as_str), Some("D, NUM6"));
        assert_eq!(infer_profile(&parsed), Profile::Classic);
    }

    fn fly(b: &Bindings, keys: &[KeyState], mb: u32) -> (u32, f32, f32, f32, f32) {
        let mut buttons = eval_flight_buttons(b, keys, mb, true);
        let (mut lt, mut rt) = (0.0, 0.0);
        let mut lx = 0.0;
        let mut ly = 0.0;
        apply_flight_overrides(b, keys, mb, &mut buttons, &mut lt, &mut rt, &mut lx, &mut ly);
        (buttons, lt, rt, lx, ly)
    }

    #[test]
    fn pilot_seat_keys_map_to_console_pad_flight_controls() {
        let b = build_bindings(&preset_entries(Profile::Classic));
        // Each action by its upstream key and by its numpad key: the same pad input.
        // W / Num8 nose down (stick forward), S / Num5 nose up (stick back): no throttle.
        for vk in [b'W', 0x68] {
            assert_eq!(fly(&b, &[ks(vk)], 0), (0, 0.0, 0.0, 0.0, 1.0));
        }
        for vk in [b'S', 0x65] {
            assert_eq!(fly(&b, &[ks(vk)], 0), (0, 0.0, 0.0, 0.0, -1.0));
        }
        // A / Num4 roll left, D / Num6 roll right (left stick), not yaw.
        for vk in [b'A', 0x64] {
            assert_eq!(fly(&b, &[ks(vk)], 0), (0, 0.0, 0.0, -1.0, 0.0));
        }
        for vk in [b'D', 0x66] {
            assert_eq!(fly(&b, &[ks(vk)], 0), (0, 0.0, 0.0, 1.0, 0.0));
        }
        // Q / Num7 yaw left (X), E / Num9 yaw right (B): not cover (RB), not LB / RB.
        for vk in [b'Q', 0x67] {
            assert_eq!(fly(&b, &[ks(vk)], 0), (X, 0.0, 0.0, 0.0, 0.0));
        }
        for vk in [b'E', 0x69] {
            assert_eq!(fly(&b, &[ks(vk)], 0), (B, 0.0, 0.0, 0.0, 0.0));
        }
        // Num+ throttle up (RT), Num- throttle down (LT).
        assert_eq!(fly(&b, &[ks(0x6B)], 0), (0, 0.0, 1.0, 0.0, 0.0));
        assert_eq!(fly(&b, &[ks(0x6D)], 0), (0, 1.0, 0.0, 0.0, 0.0));
        // Space / Num0 fire (RB), it does not jump / handbrake (A).
        for vk in [0x20, 0x60] {
            assert_eq!(fly(&b, &[ks(vk)], 0).0, RIGHT_SHOULDER);
        }
        // G landing gear (L3), not walk.
        assert_eq!(fly(&b, &[ks(b'G')], 0).0, LEFT_STICK);
        // LMB / RMB keep RT / LT (the triggers mnk_pad sets are not cleared).
        let (mut buttons, mut lt, mut rt, mut lx, mut ly) = (0, 1.0, 1.0, 0.0, 0.0);
        apply_flight_overrides(&b, &[], MB_LEFT | MB_RIGHT, &mut buttons, &mut lt, &mut rt, &mut lx, &mut ly);
        assert_eq!((lt, rt), (1.0, 1.0));
        // Diagonals: nose up + roll right together.
        let (_, _, _, lx, ly) = fly(&b, &[ks(0x65), ks(0x66)], 0);
        assert_eq!((lx, ly), (1.0, -1.0));
        // The key and its numpad twin together do not double the stick.
        assert_eq!(fly(&b, &[ks(b'W'), ks(0x68)], 0).4, 1.0);
    }

    #[test]
    fn flight_keys_win_over_their_on_foot_button_and_free_move_keys_still_steer() {
        // Custom: Num8 also bound to D-pad Up, W left as a move key only.
        let b = build_bindings(&parse_ini_text(
            "dpad_up = NUM8\nflight_pitch_down = NUM8\nflight_yaw_left = Q\n",
        ));
        let (buttons, _, rt, _, ly) = fly(&b, &[ks(0x68)], 0);
        assert_eq!(buttons & UP, 0, "Num8 flies, it does not press D-pad Up");
        assert_eq!(ly, 1.0);
        assert_eq!(rt, 0.0);
        // Q is yaw (X), not cover (RB); W still pushes the left stick.
        assert_eq!(fly(&b, &[ks(b'Q')], 0).0, X);
        assert_eq!(fly(&b, &[ks(b'W')], 0).4, 1.0);
        // Off the pilot seat nothing changes: Num8 is D-pad Up, Q is cover.
        assert_eq!(eval_buttons(&b, &[ks(0x68)], 0, false, false, false), UP);
        assert_eq!(eval_buttons(&b, &[ks(b'Q')], 0, false, false, false), RIGHT_SHOULDER);
    }

    #[test]
    fn flight_keys_accept_the_compact_spelling_of_upstream_pr_794() {
        let b = build_bindings(&parse_ini_text("FlightPitchDown = Num8\nflightyawleft = Q\nFlightFire = Mouse4, Space\nflightgear = G\n"));
        assert_eq!(b.flight.pitch_down, vec![0x68]);
        assert_eq!(b.flight.yaw_left, vec![b'Q']);
        assert_eq!(parse_vk("NumAdd"), Some(0x6B));
        assert_eq!(vk_name(0x6D), "NumSubtract");
        assert_eq!(b.flight.fire, vec![0x05, 0x20]);
        assert_eq!(b.flight.gear, vec![b'G']);
        // Flying with a fire key: Space does not also jump, and Mouse4 is not LB.
        assert_eq!(fly(&b, &[ks(0x20)], 0).0, RIGHT_SHOULDER);
        assert_eq!(fly(&b, &[], MB_X1).0, RIGHT_SHOULDER);
    }

    #[test]
    fn puzzle_drag_holds_its_place_and_turns_round_the_rim() {
        let range = 400.0;
        // 200 counts right: half a stick, held while the mouse rests.
        let p = drag_step((0.0, 0.0), 200.0, 0.0, range, false);
        assert!((p.0 - 0.5).abs() < 1e-6 && p.1 == 0.0);
        assert_eq!(drag_step(p, 0.0, 0.0, range, false), p);
        // Mouse up (negative counts) is stick up; invert_y flips it.
        assert!(drag_step((0.0, 0.0), 0.0, -400.0, range, false).1 > 0.99);
        assert!(drag_step((0.0, 0.0), 0.0, -400.0, range, true).1 < -0.99);
        // Pushed past the rim it stays on the unit circle and turns with the mouse.
        let rim = drag_step((0.0, 0.0), 4000.0, 0.0, range, false);
        assert!((rim.0 - 1.0).abs() < 1e-6);
        let turned = drag_step(rim, 0.0, -400.0, range, false);
        assert!((turned.0.hypot(turned.1) - 1.0).abs() < 1e-5);
        assert!(turned.1 > 0.5, "moving up at the right rim turns it upward");
        // Output: tiny drags rest, others clear the dead zone keeping the angle.
        assert_eq!(drag_output((0.01, 0.0)), (0.0, 0.0));
        let o = drag_output((0.1, 0.1));
        assert!((o.0 - o.1).abs() < 1e-6 && o.0.hypot(o.1) > DRAG_DEAD_ZONE);
        let full = drag_output((1.0, 0.0));
        assert!((full.0 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn puzzle_drag_recenters_on_release_and_starts_from_the_center() {
        let mut slot = None;
        assert!(advance_drag(&mut slot, true, 400.0, 0.0, 400.0, false).is_some());
        let held = advance_drag(&mut slot, true, 0.0, 0.0, 400.0, false).unwrap();
        assert!((held.0 - 1.0).abs() < 1e-5 && held.1 == 0.0, "held where the mouse left it");
        assert_eq!(advance_drag(&mut slot, false, 50.0, 0.0, 400.0, false), None);
        assert_eq!(slot, None);
        let again = advance_drag(&mut slot, true, 0.0, 0.0, 400.0, false);
        assert_eq!(again, Some((0.0, 0.0)), "a new hold starts centered");
    }

    /// Test #28: on the Tab wheel the pick did not stay on the slot the
    /// mouse pointed at. Now a stroke places the stick, a stop keeps it, a
    /// stroke the other way turns it round the rim, and closing recenters.
    #[test]
    fn the_open_wheel_keeps_the_pick_where_the_mouse_points() {
        assert!(wheel_aims(true, true, false, false, false, false));
        assert!(!wheel_aims(false, true, false, false, false, false));
        assert!(!wheel_aims(true, false, false, false, false, false));
        assert!(!wheel_aims(true, true, true, false, false, false));
        assert!(!wheel_aims(true, true, false, true, false, false));
        assert!(!wheel_aims(true, true, false, false, true, false));
        // In a vehicle the wheel is the radio's: it keeps the look curve.
        assert!(!wheel_aims(true, true, false, false, false, true));

        let mut slot = None;
        // Up and right, then the mouse rests for many polls.
        advance_drag(&mut slot, true, 300.0, -300.0, 400.0, false);
        let mut stick = (0.0, 0.0);
        for _ in 0..30 {
            stick = advance_drag(&mut slot, true, 0.0, 0.0, 400.0, false).unwrap();
        }
        let angle = stick.1.atan2(stick.0).to_degrees();
        assert!((angle - 45.0).abs() < 0.5 && stick.0.hypot(stick.1) > 0.99, "{stick:?}");
        // A stroke to the left goes round the rim to the top-left.
        let left = advance_drag(&mut slot, true, -600.0, 0.0, 400.0, false).unwrap();
        assert!(left.0 < 0.0 && left.1 > 0.0 && left.0.hypot(left.1) > 0.99, "{left:?}");
        // Closed: centered, and the next opening starts from the center.
        assert_eq!(advance_drag(&mut slot, false, 10.0, 0.0, 400.0, false), None);
        assert_eq!(advance_drag(&mut slot, true, 0.0, 0.0, 400.0, false), Some((0.0, 0.0)));
    }

    #[test]
    fn side_buttons_bound_to_a_drag_do_not_press_lb_rb_or_show_in_prompts() {
        let b = build_bindings(&preset_entries(Profile::Classic));
        assert_eq!(eval_buttons(&b, &[], MB_X1, false, false, true), 0);
        assert_eq!(eval_buttons(&b, &[], MB_X2, false, false, true), 0);
        use larp_core::pad::PadControl as C;
        let bound = bound_keys_of(&b);
        assert!(!keys_of(&bound, C::LeftShoulder).contains(&0x05));
        assert!(!keys_of(&bound, C::RightShoulder).contains(&0x06));
        // Modern PC default: the side buttons are still LB / RB.
        let d = default_bindings();
        assert_eq!(eval_buttons(&d, &[], MB_X1, false, false, true), LEFT_SHOULDER);
        assert_eq!(eval_buttons(&d, &[], MB_X2, false, false, true), RIGHT_SHOULDER);
    }

    #[test]
    fn controls_candidates_add_the_data_folder_last_and_each_place_once() {
        let bin = PathBuf::from("/larp/bin/controls.ini");
        let got = controls_candidates(
            vec![
                PathBuf::from("/larp/controls.ini"),
                bin.clone(),
                bin.clone(),
            ],
            std::path::Path::new("/data/7952987A/settings.ini"),
        );
        assert_eq!(
            got,
            vec![
                PathBuf::from("/larp/controls.ini"),
                bin,
                PathBuf::from("/data/7952987A/controls.ini"),
            ]
        );
    }

    #[test]
    fn controls_candidates_take_a_folder_once_whatever_its_case_or_slashes() {
        let got = controls_candidates(
            vec![
                PathBuf::from(r"C:\Games\Larp\controls.ini"),
                PathBuf::from(r"c:\games\larp\CONTROLS.INI"),
                PathBuf::from("c:/Games/Larp/controls.ini"),
            ],
            std::path::Path::new(r"C:\GAMES\LARP\settings.ini"),
        );
        // The first spelling met is the one kept.
        assert_eq!(got, vec![PathBuf::from(r"C:\Games\Larp\controls.ini")]);
    }

    #[test]
    fn first_controls_takes_the_first_readable_file_even_when_empty() {
        let root = std::env::temp_dir().join(format!("larp-controls-first-{}", std::process::id()));
        let (high, data) = (root.join("larp"), root.join("data").join("7952987A"));
        std::fs::create_dir_all(&high).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let missing = root.join("bin").join("controls.ini");
        std::fs::write(data.join("controls.ini"), "sensitivity=2.5\n").unwrap();

        // Only the title's data folder has one: it is loaded, its keys read.
        let order = [
            missing.clone(),
            high.join("controls.ini"),
            data.join("controls.ini"),
        ];
        let (found, tried) = first_controls(&order);
        let (path, text) = found.unwrap();
        assert_eq!(path, data.join("controls.ini"));
        assert_eq!(
            parse_ini_text(&text).get("sensitivity").map(String::as_str),
            Some("2.5")
        );
        assert_eq!(tried.len(), 3);

        // An empty file earlier in the order wins: loaded (no warning), no keys.
        std::fs::write(high.join("controls.ini"), "").unwrap();
        let (found, tried) = first_controls(&order);
        let (path, text) = found.unwrap();
        assert_eq!(path, high.join("controls.ini"));
        assert!(parse_ini_text(&text).is_empty());
        assert_eq!(tried.len(), 2);

        // None anywhere: nothing loaded, every place tried.
        let none = [missing.clone(), root.join("nowhere").join("controls.ini")];
        assert_eq!(
            first_controls(&none),
            (None, none.iter().map(|p| p.display().to_string()).collect())
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn controls_candidates_skip_a_settings_file_with_no_folder() {
        let got = controls_candidates(
            vec![PathBuf::from("controls.ini")],
            std::path::Path::new("settings.ini"),
        );
        assert_eq!(got, vec![PathBuf::from("controls.ini")]);
    }

    #[cfg(windows)]
    #[test]
    fn syskeydown_f10_releases_mouse_capture_without_releasing_on_other_syskeys() {
        use std::sync::Mutex;
        use windows_sys::Win32::UI::WindowsAndMessaging as wm;

        static CAPTURE_TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = CAPTURE_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        struct Reset {
            captured: bool,
            registered: bool,
            menu_open: bool,
            menu_capture: u8,
        }
        impl Drop for Reset {
            fn drop(&mut self) {
                CAPTURED.store(self.captured, Ordering::Relaxed);
                REGISTERED.store(self.registered, Ordering::Relaxed);
                crate::settings::set_menu_open_for_test(self.menu_open);
                MENU_CAPTURE.store(self.menu_capture, Ordering::Relaxed);
                MOUSE_BUTTONS.store(0, Ordering::Relaxed);
                RIGHT_STICK_MOUSE_ACTIVE.store(false, Ordering::Relaxed);
            }
        }
        let _reset = Reset {
            captured: CAPTURED.load(Ordering::Relaxed),
            registered: REGISTERED.load(Ordering::Relaxed),
            menu_open: crate::settings::is_open(),
            menu_capture: MENU_CAPTURE.load(Ordering::Relaxed),
        };

        // Mark Raw Input already registered so handle_window_message exercises
        // the WM_SYSKEYDOWN / WM_KEYDOWN / re-capture lifecycle with a null HWND.
        REGISTERED.store(true, Ordering::Relaxed);
        crate::settings::set_menu_open_for_test(false);
        MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
        CAPTURED.store(true, Ordering::Relaxed);
        let hwnd = std::ptr::null_mut();

        // Non-F10 system key (VK_MENU / Alt) must leave capture intact.
        assert!(!handle_window_message(hwnd, wm::WM_SYSKEYDOWN, 0x12, 0));
        assert!(mouse_captured());
        assert_eq!(MENU_CAPTURE.load(Ordering::Relaxed), MENU_CAP_IDLE);

        // Windows delivers F10 via WM_SYSKEYDOWN: releases capture and arms handoff.
        assert!(!handle_window_message(hwnd, wm::WM_SYSKEYDOWN, 0x79, 0));
        assert!(!mouse_captured());
        assert_eq!(MENU_CAPTURE.load(Ordering::Relaxed), MENU_CAP_F10_PENDING);

        // Mouse motion before the 8 ms poll thread opens the menu must not re-capture early.
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, 0));
        assert!(!mouse_captured());

        // Once the menu opens, the handoff promotes to MENU_CAP_OPEN while staying released.
        crate::settings::set_menu_open_for_test(true);
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, 0));
        assert!(!mouse_captured());
        assert_eq!(MENU_CAPTURE.load(Ordering::Relaxed), MENU_CAP_OPEN);

        // Closing the menu by any route restores mouse capture on the next mouse event.
        crate::settings::set_menu_open_for_test(false);
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, 0));
        assert!(mouse_captured());
        assert_eq!(MENU_CAPTURE.load(Ordering::Relaxed), MENU_CAP_IDLE);

        // If capture was already off before F10 (e.g. F6), opening/closing does not hijack it.
        CAPTURED.store(false, Ordering::Relaxed);
        assert!(!handle_window_message(hwnd, wm::WM_KEYDOWN, 0x79, 0));
        crate::settings::set_menu_open_for_test(true);
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, 0));
        crate::settings::set_menu_open_for_test(false);
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, 0));
        assert!(!mouse_captured());

        // Losing focus while the menu is open cancels pending re-capture.
        CAPTURED.store(true, Ordering::Relaxed);
        assert!(!handle_window_message(hwnd, wm::WM_SYSKEYDOWN, 0x79, 0));
        crate::settings::set_menu_open_for_test(true);
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, 0));
        assert!(!handle_window_message(hwnd, wm::WM_KILLFOCUS, 0, 0));
        crate::settings::set_menu_open_for_test(false);
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, 0));
        assert!(!mouse_captured());
    }

    #[test]
    fn m_opens_the_map_with_view_and_folds_its_list_once() {
        let mut s = MapShortcut::default();
        let t = Instant::now();
        let at = |ms| t + std::time::Duration::from_millis(ms);
        let play = MapInput { hud: Some(false), ..Default::default() };
        let key = MapInput { down: true, ..play };
        let map = MapInput { map: true, ..Default::default() };
        // Held or let go, View is pressed once and Menu and A never.
        assert_eq!(s.step(key, t), Some(VIEW));
        assert_eq!(s.step(key, at(100)), Some(VIEW));
        assert_eq!(s.step(key, at(120)), Some(0));
        assert!(s.released, "the pad is the player's while the map loads");
        assert_eq!(s.step(play, at(1800)), Some(0));
        // The map, which misses a poll while it opens.
        assert_eq!(s.step(map, at(1900)), Some(0));
        assert!(!s.released);
        assert_eq!(s.step(play, at(1950)), Some(0));
        assert_eq!(s.step(map, at(2299)), Some(0));
        assert_eq!(s.step(map, at(2300)), Some(LEFT));
        assert_eq!(s.step(map, at(2419)), Some(LEFT));
        assert_eq!(s.step(map, at(2420)), None);
        assert!(s.start.is_none());
        for ms in [2430, 5000, 9000] {
            assert_eq!(s.step(map, at(ms)), None);
        }
        // M again is the Menu button, which closes the map; then it opens anew.
        assert_eq!(s.step(MapInput { down: true, ..map }, at(9010)), None);
        assert_eq!(s.step(play, at(9500)), None);
        assert_eq!(s.step(key, at(9600)), Some(VIEW));
    }

    #[test]
    fn m_gives_way_and_never_repeats_a_button() {
        let t = Instant::now();
        let at = |ms| t + std::time::Duration::from_millis(ms);
        let key = MapInput { down: true, hud: Some(false), ..Default::default() };
        let map = MapInput { map: true, ..Default::default() };
        for reason in ["focus", "cancel", "manual enter", "pad", "manual navigation"] {
            for sent in [false, true] {
                let mut s = MapShortcut::default();
                assert_eq!(s.step(key, t), Some(VIEW));
                if sent {
                    let held = MapInput { down: true, ..map };
                    s.step(held, at(500));
                    assert_eq!(s.step(held, at(900)), Some(LEFT));
                }
                assert_eq!(s.step(MapInput { stop: Some(reason), ..key }, at(910)), Some(0));
                assert_eq!(s.step(MapInput { down: false, ..map }, at(2000)), None);
                assert!(s.start.is_none());
            }
        }
        // No map: given up, with nothing more pressed.
        let mut s = MapShortcut::default();
        s.step(key, t);
        for ms in [200, 3000, 4999] {
            assert_eq!(s.step(key, at(ms)), Some(0));
        }
        assert_eq!(s.step(MapInput { down: false, ..key }, at(5000)), None);
        assert!(s.start.is_none());
        // Closed before its list was folded.
        let mut s = MapShortcut::default();
        s.step(key, t);
        s.step(map, at(300));
        assert_eq!(s.step(MapInput { down: false, ..key }, at(350)), Some(0));
        assert_eq!(s.step(MapInput { down: false, ..key }, at(650)), None);
        assert!(s.start.is_none());
        // A long stall between two polls does not skip the fold, nor press it twice.
        let mut s = MapShortcut::default();
        s.step(key, t);
        s.step(map, at(300));
        assert_eq!(s.step(map, at(4000)), Some(LEFT));
        assert_eq!(s.step(map, at(8000)), None);
        // Over the pause menu, a shop or an unknown screen M is left as it was.
        use crate::mousehook::PauseProbe;
        for input in [MapInput { pause: true, ..key }, MapInput { hud: None, ..key }, MapInput { hud: Some(true), ..key }, MapInput { map: true, ..key },
            MapInput { probe: PauseProbe { issue: Some("shop"), ..Default::default() }, ..key }]
        {
            let mut s = MapShortcut::default();
            assert_eq!(s.step(input, t), None);
            assert!(s.start.is_none());
        }
    }

    #[test]
    fn map_carries_only_existing_movement_and_yields_to_remapped_edges() {
        let cfg = build_bindings(&parse_ini_text("map = G, Mouse4\nmove_up = W, Z\nconfirm = N\n"));
        let old = MapKeys::sample(&[ks(b'W'), ks(b'Z')]);
        assert!(!old.navigation(&cfg, &[ks(b'G'), ks(b'W')]));
        assert!(!old.navigation(&cfg, &[ks(b'Z')]));
        for vk in [b'S', b'N', 0x26, 0x0D, 0x1B] {
            assert!(old.navigation(&cfg, &[ks(vk)]));
        }
        assert!(MapKeys::sample(&[]).navigation(&cfg, &[ks(b'W')]));
        assert_eq!(map_message(b'G', true, false), 0);
        assert_eq!(map_message(5, true, true), 4);
        assert_eq!(map_message(b'N', false, false), 3);
        assert_eq!(map_message(0x0D, false, false), 1);
        assert_eq!(map_message(0x1B, false, false), 2);
        let pad = PadState { buttons: MENU, left_y: 1.0, right_trigger: 1.0, ..Default::default() };
        let quiet = shortcut_pad(pad, true);
        assert_eq!((quiet.buttons, quiet.left_y, quiet.right_trigger), (MENU, 0.0, 0.0));
        assert_eq!(shortcut_pad(pad, false).right_trigger, 1.0);
    }

    /// The window-message tests share the capture and pad statics.
    #[cfg(windows)]
    static MAP_PAD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(windows)]
    #[test]
    fn off_the_map_the_arrow_a_pad_hid_comes_back_with_real_mouse_motion_or_any_button() {
        use windows_sys::Win32::UI::WindowsAndMessaging as wm;
        let _guard = MAP_PAD_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let saved = (
            CAPTURED.load(Ordering::Relaxed),
            REGISTERED.load(Ordering::Relaxed),
            crate::settings::is_open(),
            MAP_RELEASED.load(Ordering::Relaxed),
            PAD_CURSOR_HIDDEN.load(Ordering::Relaxed),
        );
        let xy = |x: i16, y: i16| -> isize {
            ((u16::from_ne_bytes(x.to_ne_bytes()) as usize)
                | ((u16::from_ne_bytes(y.to_ne_bytes()) as usize) << 16)) as isize
        };
        REGISTERED.store(true, Ordering::Relaxed);
        crate::settings::set_menu_open_for_test(false);
        MAP_RELEASED.store(false, Ordering::Relaxed);
        CAPTURED.store(false, Ordering::Relaxed);
        crate::mapmouse::set_map_active_for_test(Some(false));
        let hwnd = std::ptr::null_mut();
        let hidden = || {
            should_hide_active_pad_cursor(
                PAD_CURSOR_HIDDEN.load(Ordering::Relaxed),
                CAPTURED.load(Ordering::Relaxed),
                false,
                false,
                false,
            )
        };

        on_pad_activity();
        assert!(hidden());
        // The first position seen, then a 1 px jitter: the arrow stays hidden.
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(400, 200)));
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(401, 200)));
        assert!(hidden());
        // Real motion (3 px from where it was first seen) brings it back.
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(403, 200)));
        assert!(!hidden());

        // Each new pad press starts over from a fresh position.
        on_pad_activity();
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(403, 200)));
        assert!(hidden());

        // Any button or the wheel, not only the left, brings it back at once.
        for (m, w) in [
            (wm::WM_RBUTTONDOWN, 0),
            (wm::WM_MBUTTONDOWN, 0),
            (wm::WM_XBUTTONDOWN, 1 << 16),
            (wm::WM_MOUSEWHEEL, 120 << 16),
        ] {
            on_pad_activity();
            assert!(hidden());
            handle_window_message(hwnd, m, w, xy(403, 200));
            assert!(!hidden(), "message {m:#x}");
        }

        CAPTURED.store(saved.0, Ordering::Relaxed);
        REGISTERED.store(saved.1, Ordering::Relaxed);
        crate::settings::set_menu_open_for_test(saved.2);
        MAP_RELEASED.store(saved.3, Ordering::Relaxed);
        PAD_CURSOR_HIDDEN.store(saved.4, Ordering::Relaxed);
        MOUSE_BUTTONS.store(0, Ordering::Relaxed);
        crate::mapmouse::set_map_active_for_test(None);
    }

    #[cfg(windows)]
    #[test]
    fn gamepad_map_open_keeps_capture_until_real_mouse_motion_and_recaptures_on_close() {
        use windows_sys::Win32::UI::WindowsAndMessaging as wm;

        let _guard = MAP_PAD_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        struct Reset {
            captured: bool,
            registered: bool,
            menu_open: bool,
            map_released: bool,
            pad_hidden: bool,
        }
        impl Drop for Reset {
            fn drop(&mut self) {
                CAPTURED.store(self.captured, Ordering::Relaxed);
                REGISTERED.store(self.registered, Ordering::Relaxed);
                crate::settings::set_menu_open_for_test(self.menu_open);
                MAP_RELEASED.store(self.map_released, Ordering::Relaxed);
                PAD_CURSOR_HIDDEN.store(self.pad_hidden, Ordering::Relaxed);
                MAP_RAW_DX.store(0, Ordering::Relaxed);
                MAP_RAW_DY.store(0, Ordering::Relaxed);
                crate::mapmouse::set_map_active_for_test(None);
            }
        }
        let _reset = Reset {
            captured: CAPTURED.load(Ordering::Relaxed),
            registered: REGISTERED.load(Ordering::Relaxed),
            menu_open: crate::settings::is_open(),
            map_released: MAP_RELEASED.load(Ordering::Relaxed),
            pad_hidden: PAD_CURSOR_HIDDEN.load(Ordering::Relaxed),
        };

        let xy = |x: i16, y: i16| -> isize {
            ((u16::from_ne_bytes(x.to_ne_bytes()) as usize)
                | ((u16::from_ne_bytes(y.to_ne_bytes()) as usize) << 16)) as isize
        };

        REGISTERED.store(true, Ordering::Relaxed);
        crate::settings::set_menu_open_for_test(false);
        MAP_RELEASED.store(false, Ordering::Relaxed);
        CAPTURED.store(true, Ordering::Relaxed);
        crate::mapmouse::set_map_active_for_test(Some(false));
        let hwnd = std::ptr::null_mut();

        // 1. Gamepad activity marks pad control; opening the map keeps capture
        // and does not show the Windows cursor on stationary/non-mouse events.
        on_pad_activity();
        assert!(PAD_CURSOR_HIDDEN.load(Ordering::Relaxed));
        crate::mapmouse::set_map_active_for_test(Some(true));

        assert!(!handle_window_message(hwnd, wm::WM_SETCURSOR, 0, wm::HTCLIENT as isize));
        assert!(mouse_captured());
        assert!(!MAP_RELEASED.load(Ordering::Relaxed));
        assert!(!crate::mapmouse::cursor_active());

        // Stationary or sub-threshold (< 2 px) WM_MOUSEMOVE leaves capture intact.
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(500, 300)));
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(501, 300)));
        assert!(mouse_captured());
        assert!(!MAP_RELEASED.load(Ordering::Relaxed));
        assert!(!crate::mapmouse::cursor_active());

        // Sub-threshold Raw Input while captured does not release capture either;
        // real motion (>= MAP_CURSOR_ACTIVATE_SQ) activates and resets accumulators.
        assert!(!map_raw_motion_activates(&MAP_RAW_DX, &MAP_RAW_DY, 1, 0));
        assert!(map_raw_motion_activates(&MAP_RAW_DX, &MAP_RAW_DY, 1, 0));
        assert_eq!(MAP_RAW_DX.load(Ordering::Relaxed), 0);

        // 2. Real mouse movement on the map releases capture and activates cursor.
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(503, 300)));
        assert!(!mouse_captured());
        assert!(MAP_RELEASED.load(Ordering::Relaxed));
        assert!(crate::mapmouse::cursor_active());
        assert!(!PAD_CURSOR_HIDDEN.load(Ordering::Relaxed));

        // 3. Gamepad activity on the open map yields the cursor and hides the arrow.
        on_pad_activity();
        assert!(!crate::mapmouse::cursor_active());
        assert!(PAD_CURSOR_HIDDEN.load(Ordering::Relaxed));
        assert!(should_hide_active_pad_cursor(true, false, false, true, false));
        assert!(!should_hide_active_pad_cursor(true, false, true, true, false));

        // 4. Closing the map without touching the mouse restores capture on the
        // next non-focus message (such as the WM_SETCURSOR posted by sync_map_poll).
        crate::mapmouse::set_map_active_for_test(Some(false));
        assert!(!handle_window_message(hwnd, wm::WM_SETCURSOR, 0, wm::HTCLIENT as isize));
        assert!(mouse_captured());
        assert!(!MAP_RELEASED.load(Ordering::Relaxed));

        // 5. Re-opening and closing the map purely on gamepad never drops capture.
        on_pad_activity();
        crate::mapmouse::set_map_active_for_test(Some(true));
        assert!(!handle_window_message(hwnd, wm::WM_MOUSEMOVE, 0, xy(500, 300)));
        assert!(mouse_captured());
        crate::mapmouse::set_map_active_for_test(Some(false));
        assert!(!handle_window_message(hwnd, wm::WM_SETCURSOR, 0, wm::HTCLIENT as isize));
        assert!(mouse_captured());
    }

    #[test]
    fn radio_wheel_scroll_pulses_shoulders_only_while_held() {
        let mut p = RadioWheelPulse::default();
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);
        assert_eq!(p.step(false, 1, t0), 0);
        assert_eq!(p.step(true, 1, at(10)), LEFT_SHOULDER);
        assert_eq!(p.step(true, 0, at(50)), LEFT_SHOULDER);
        assert_eq!(p.step(true, 0, at(110)), 0);
        assert_eq!(p.step(true, -1, at(120)), RIGHT_SHOULDER);
        assert_eq!(p.step(false, 0, at(140)), 0);
    }
}
