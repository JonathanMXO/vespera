//! The settings menu's look: a panel of glass against the right edge of the picture, so that the
//! game stays in sight and a change shows as it is made. The tabs along the top, the rows of the
//! tab, and under them what the row picked does. The rows, their values and what changing them
//! does are the menu's (`super::menu`); this file says which tab and section a row is in and how
//! it all looks. The window that asks before the game restarts or ends ([`show_exit`]) is drawn
//! here too.
//!
//! Painted on the processor with GDI (Sora and Segoe UI) into a picture the size of the panel
//! only when something changes, and laid over the game by `larp_gpu::overlay`, which softens
//! what shows through the background. The layout is that of a 1920 x 1080 reference, scaled. If
//! the picture cannot be painted the classic panel is shown instead.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;

use larp_game::settings::{Page, When};

use crate::modules::gameinput::mouse;

use super::State;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};

/// Where the cursor is in the new look.
#[derive(Default)]
pub(super) struct Place {
    tab: usize,
    /// Per tab: the row picked (an index into the tab's rows).
    row: Vec<usize>,
    /// Asking whether to reset the tab's options to their defaults.
    ask_reset: bool,
    /// Choosing a value of the row from its list (Enter opened it): the
    /// value the cursor is on.
    pub(super) choosing: Option<usize>,
    /// The last input came from a pad: its buttons are shown at the foot.
    pub(super) pad: bool,
}

/// A row of a tab: an option (an index into the state's) or the menu's style.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Opt(usize),
    Style,
    Console,
    See,
    /// The size of the new look's text.
    Text,
    /// The colour theme of the new look (Vespera, Obsidian, Plum).
    Theme,
    /// NVIDIA's shader heap.
    Heap,
    /// One of `super::extra::STARTS`.
    Start(usize),
    /// Writes every F10 setting to a shareable `.ini` (`super::share`).
    Export,
    /// Reads such a file, chosen in a dialog, and applies it.
    Import,
    /// Starts the game again (two presses).
    Restart,
    Quit,
    /// Keyboard driving (applies live when build 1.0.2.1 image base is registered).
    KeyboardDriving,
    /// Controls keybind profile (Classic PC, Modern PC, Custom).
    ControlProfile,
    /// Live rebindable keyboard / mouse action (`mouse::CONTROLS[i]`).
    ControlBind(usize),
    /// Resets all keyboard & mouse controls to Classic PC defaults.
    ControlReset,
}

struct Section {
    title: &'static str,
    items: Vec<Item>,
}

struct Tab {
    name: &'static str,
    sections: Vec<Section>,
}

/// The tested options' places: tab, then its sections and their keys. A
/// key that is not an option is passed over; `*style` is the menu's style.
const LAYOUT: &[(&str, &[(&str, &[&str])])] = &[
    (
        "look.tab.display",
        &[
            ("look.section.game", &["*restart", "*quit"]),
            ("look.section.output", &["*console", "+display_mode", "resolution", "frame_rate", "sync_interval"]),
            ("look.section.image", &["gamma", "exposure"]),
            ("look.section.language", &["language"]),
            ("look.section.output", &["+stretch"]),
            ("look.section.menu", &["*style", "*theme", "*see", "*text", "*export", "*import"]),
        ],
    ),
    (
        "look.tab.controls",
        &[
            ("look.section.mouse", &["+sensitivity", "+invert_y", "+wheel_invert"]),
            ("look.section.camera", &["first_person", "+vehicle_auto_center"]),
            ("look.section.vehicle", &["*keyboard_driving"]),
            ("look.section.keybinds", &["*controls_profile", "*binds", "*controls_reset"]),
            ("look.section.pad", &["+controls", "+prompts", "+ds_triggers", "+ds_trigger_strength", "+ds_lightbar", "+ds_haptics", "+haptics_gain"]),
        ],
    ),
    (
        "look.tab.hud",
        &[
            ("look.section.indicators", &["+advisor"]),
            (
                "look.section.panels",
                &["+panel_shown", "+perf_overlay", "+panel_corner", "+panel_scale", "+panel_opacity", "+panel_color"],
            ),
            ("look.section.panel_small", &["+panel_small_detail"]),
        ],
    ),
    (
        "look.tab.memory",
        &[("look.section.memory", &["+stream_budget", "+card_budget", "*heap", "nvapi_cvv"])],
    ),
    (
        "look.tab.upscaling",
        &[
            ("look.section.upscaler", &["upscaler", "scaling_mode", "upscaler_mode", "upscaler_sharpening"]),
            ("look.section.detail", &["taa", "texture_detail", "+graphics_preset"]),
        ],
    ),
    (
        "look.tab.frames",
        &[
            ("look.section.generation", &["frame_generation", "frame_generator", "+fg_backend"]),
            ("look.section.compat", &["+mfg_unlocker"]),
            ("look.section.latency", &["reflex"]),
            ("look.section.blur", &["motion_blur", "motion_blur_limit", "motion_blur_scale"]),
        ],
    ),
];

/// The untested options' tabs, by their keys.
const UNTESTED_TABS: [&str; 4] = ["look.tab.quality", "look.tab.shadows", "look.tab.textures", "look.tab.water"];

fn untested_tab(key: &str) -> usize {
    if key.contains("shadow") || key.starts_with("rt_") {
        1
    } else if key.starts_with("water") || key.starts_with("volumetrics") {
        3
    } else if key.starts_with("tex_")
        || key.contains("lod")
        || key.contains("texture")
        || key.contains("mip")
        || key.contains("cull")
        || key.contains("decoration")
        || key == "object_detail_distance"
    {
        2
    } else {
        0
    }
}

/// The tabs with the options there are, every option in one of them.
fn tabs(s: &State) -> Vec<Tab> {
    let find = |key: &str| s.opts.iter().position(|o| o.def.key == key);
    let mut placed = vec![false; s.opts.len()];
    let mut tabs: Vec<Tab> = LAYOUT
        .iter()
        .map(|(name, sections)| Tab {
            name,
            sections: sections
                .iter()
                .map(|(title, keys)| Section {
                    title,
                    items: keys
                        .iter()
                        .flat_map(|&k| -> Vec<Item> {
                            if k == "*style" {
                                return vec![Item::Style];
                            }
                            if k == "*see" {
                                return vec![Item::See];
                            }
                            if k == "*text" {
                                return vec![Item::Text];
                            }
                            if k == "*theme" {
                                return vec![Item::Theme];
                            }
                            if k == "*heap" {
                                return vec![Item::Heap];
                            }
                            if k == "*restart" {
                                return vec![Item::Restart];
                            }
                            if k == "*quit" {
                                return vec![Item::Quit];
                            }
                            if k == "*export" {
                                return vec![Item::Export];
                            }
                            if k == "*import" {
                                return vec![Item::Import];
                            }
                            if k == "*keyboard_driving" {
                                return vec![Item::KeyboardDriving];
                            }
                            if k == "*controls_profile" {
                                return vec![Item::ControlProfile];
                            }
                            if k == "*binds" {
                                return (0..mouse::CONTROLS.len()).map(Item::ControlBind).collect();
                            }
                            if k == "*controls_reset" {
                                return vec![Item::ControlReset];
                            }
                            if let Some(key) = k.strip_prefix('+') {
                                return super::extra::start(key).map(Item::Start).into_iter().collect();
                            }
                            if k == "*console" {
                                return vec![Item::Console];
                            }
                            let Some(o) = find(k).filter(|&o| s.opts[o].def.page == Page::Picture) else {
                                return Vec::new();
                            };
                            placed[o] = true;
                            vec![Item::Opt(o)]
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    // Tested options this layout does not name: under "Other" in the first tab.
    let other: Vec<Item> = (0..s.opts.len())
        .filter(|&o| !placed[o] && s.opts[o].def.page == Page::Picture)
        .map(Item::Opt)
        .collect();
    tabs[0].sections.push(Section { title: "look.section.other", items: other });
    let mut untested: Vec<Vec<Item>> = vec![Vec::new(); UNTESTED_TABS.len()];
    for (o, opt) in s.opts.iter().enumerate() {
        if opt.def.page == Page::Untested {
            untested[untested_tab(opt.def.key)].push(Item::Opt(o));
        }
    }
    for (name, items) in UNTESTED_TABS.iter().zip(untested) {
        tabs.push(Tab { name, sections: vec![Section { title: "look.section.untested", items }] });
    }
    for t in &mut tabs {
        t.sections.retain(|s| !s.items.is_empty());
    }
    tabs.retain(|t| !t.sections.is_empty());
    tabs
}

fn rows(tab: &Tab) -> Vec<Item> {
    tab.sections.iter().flat_map(|s| s.items.iter().copied()).collect()
}

fn t(key: &str) -> &str {
    larp_core::i18n::text(key)
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
/// How many values a row has and the index of the one it has, in the order
/// the help lists them; none for a row whose value is not chosen here.
fn values_of(s: &State, item: &Item) -> Option<(usize, usize)> {
    match *item {
        Item::Opt(o) if s.opts[o].env.is_none() => Some((s.opts[o].def.choices.len() + 1, menu::index(s.opts[o].wanted))),
        Item::Style => Some((2, usize::from(menu::classic(s)))),
        Item::Text => Some((TEXTS.len(), TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0))),
        Item::Theme => Some((THEMES.len(), THEMES.iter().position(|t| t.0 == theme_choice(s).0).unwrap_or(0))),
        Item::Heap => {
            let now = super::extra::asked().or(super::extra::heap().flatten());
            Some((super::extra::HEAPS.len(), super::extra::HEAPS.iter().position(|&mb| Some(mb) == now).unwrap_or(0)))
        }
        Item::Start(i) if !super::extra::fixed(i) => Some((super::extra::STARTS[i].values.len(), super::extra::current(s, i))),
        Item::See => Some((menu::SEES.len(), menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(0))),
        Item::Console if !menu::console_fixed() => Some((2, usize::from(menu::series_s(s)))),
        Item::KeyboardDriving => Some((2, usize::from(mouse::keyboard_driving_wanted()))),
        Item::ControlProfile => Some((
            mouse::Profile::ALL.len(),
            mouse::Profile::ALL.iter().position(|&p| p == mouse::profile()).unwrap_or(0),
        )),
        _ => None,
    }
}

/// Whether a change of the row has the title make its renderer's resources
/// again: a stop of seconds, so it is chosen from the row's list and taken
/// with a press of its own, never by a press to the side alone.
fn resets(s: &State, item: &Item) -> bool {
    matches!(*item, Item::Opt(o) if s.opts[o].env.is_none() && s.opts[o].when(s.live) == When::Reset)
}

/// The row given its value `to`, an index as [`values_of`] counts.
fn set_to(s: &mut State, item: Item, to: usize) {
    match item {
        Item::Opt(o) => {
            if menu::index(s.opts[o].wanted) != to {
                menu::change(s, o, menu::pick(to));
            }
        }
        Item::Style => {
            if (to == 1) != menu::classic(s) {
                menu::switch_style(s);
            }
        }
        Item::Text => menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0)),
        Item::Theme => menu::set_value(s, "theme", (to != 0).then_some(THEMES[to].0)),
        Item::Heap => {
            let mb = super::extra::HEAPS[to];
            let now = super::extra::asked().or(super::extra::heap().flatten());
            if Some(mb) != now && !super::extra::set_heap(mb) {
                s.menu.note = Some(t("look.heap.refused").to_owned());
            }
        }
        Item::Start(i) => {
            if super::extra::current(s, i) != to {
                super::extra::set(s, i, to);
            }
        }
        Item::See => menu::set_see(s, menu::SEES[to]),
        Item::Console => {
            if (to == 1) != menu::series_s(s) {
                menu::switch_console(s);
            }
        }
        Item::KeyboardDriving => menu::set_keyboard_driving(s, to != 0),
        Item::ControlProfile => menu::set_profile(s, to),
        Item::Restart | Item::Quit | Item::Export | Item::Import | Item::ControlBind(_) | Item::ControlReset => {}
    }
}

/// The new look's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    let tabs = tabs(s);
    let n = tabs.len();
    s.menu.look.row.resize(n, 0);
    s.menu.look.tab = s.menu.look.tab.min(n - 1);
    let tab = s.menu.look.tab;
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row[tab].min(list.len().saturating_sub(1));
    s.menu.note = None;
    // Reset the tab? Yes or no, nothing else.
    if s.menu.look.ask_reset {
        if act & CONFIRM != 0 {
            for item in &list {
                if let Item::Opt(o) = *item
                    && s.opts[o].env.is_none()
                {
                    menu::change(s, o, None);
                }
            }
            s.menu.look.ask_reset = false;
        } else if act & BACK != 0 {
            s.menu.look.ask_reset = false;
        }
        return;
    }
    // Choosing from the row's list: up and down move, Enter takes, back leaves.
    if let Some(k) = s.menu.look.choosing {
        let Some((n, _)) = list.get(at).and_then(|i| values_of(s, i)) else {
            s.menu.look.choosing = None;
            return;
        };
        // (Where a press to the side opened the list, the next ones go on in it.)
        let side = if resets(s, &list[at]) { (LEFT, RIGHT) } else { (0, 0) };
        if act & (UP | side.0) != 0 {
            s.menu.look.choosing = Some((k + n - 1) % n);
        } else if act & (DOWN | side.1) != 0 {
            s.menu.look.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.look.choosing = None;
            set_to(s, list[at], k);
        } else if act & BACK != 0 {
            s.menu.look.choosing = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.look.row[tab] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.look.row[tab] = (at + 1) % list.len();
    } else if act & PREV_PAGE != 0 {
        s.menu.look.tab = (tab + n - 1) % n;
    } else if act & NEXT_PAGE != 0 {
        s.menu.look.tab = (tab + 1) % n;
    } else if act & RESET_ALL != 0 {
        s.menu.look.ask_reset = true;
    } else if act & CONFIRM != 0
        && let Some((n, now)) = list.get(at).and_then(|i| values_of(s, i))
        && n > 2
    {
        s.menu.look.choosing = Some(now);
    } else if act & (LEFT | RIGHT | CONFIRM | RESET) != 0
        && let Some((n, now)) = list.get(at).filter(|i| resets(s, i)).and_then(|i| values_of(s, i))
    {
        let to = if act & RESET != 0 {
            0
        } else if act & LEFT != 0 {
            (now + n - 1) % n
        } else {
            (now + 1) % n
        };
        s.menu.look.choosing = Some(to);
    } else if act & (LEFT | RIGHT | CONFIRM | RESET) != 0 {
        let back = act & LEFT != 0;
        match list.get(at) {
            Some(Item::Export) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::export(s));
                }
            }
            Some(Item::Import) => {
                if act & CONFIRM != 0 {
                    s.menu.note = Some(super::share::start_import(s));
                }
            }
            Some(Item::Restart) if act & CONFIRM != 0 => menu::ask_exit(s, 1),
            Some(Item::Quit) if act & CONFIRM != 0 => menu::ask_exit(s, 2),
            Some(Item::Restart | Item::Quit) => {}
            Some(Item::Style) => {
                if act & RESET == 0 || menu::classic(s) {
                    menu::switch_style(s);
                }
            }
            Some(Item::Text) => {
                let now = TEXTS.iter().position(|t| t.0 == text_size(s).0).unwrap_or(0);
                let n = TEXTS.len();
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                menu::set_value(s, "text", (to != 0).then_some(TEXTS[to].0));
            }
            Some(Item::Theme) => {
                let now = THEMES.iter().position(|t| t.0 == theme_choice(s).0).unwrap_or(0);
                let n = THEMES.len();
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                menu::set_value(s, "theme", (to != 0).then_some(THEMES[to].0));
            }
            Some(Item::Heap) => {
                if act & RESET == 0 {
                    let now = super::extra::asked().or(super::extra::heap().flatten());
                    let to = match now {
                        Some(1024) if !back => 2048,
                        Some(2048) if back => 1024,
                        Some(mb @ (1024 | 2048)) => mb,
                        _ => if back { 2048 } else { 1024 },
                    };
                    if Some(to) != now && !super::extra::set_heap(to) {
                        s.menu.note = Some(t("look.heap.refused").to_owned());
                    }
                }
            }
            Some(&Item::Start(i)) if super::extra::STARTS[i].key == "graphics_preset" => {
                if act & CONFIRM != 0 {
                    super::extra::toggle_performance_preset(s);
                } else if act & RIGHT != 0 {
                    super::extra::apply_performance_preset(s);
                } else if act & (RESET | LEFT) != 0 {
                    super::extra::restore_performance_preset(s);
                }
            }
            Some(&Item::Start(i)) if super::extra::fixed(i) => {
                s.menu.note = Some(t("look.start.fixed").to_owned());
            }
            Some(&Item::Start(i)) => {
                let n = super::extra::STARTS[i].values.len();
                let now = super::extra::current(s, i);
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                super::extra::set(s, i, to);
            }
            Some(Item::See) => {
                let now = menu::SEES.iter().position(|&v| v == menu::see(s)).unwrap_or(2);
                let count = menu::SEES.len();
                let to = if act & RESET != 0 {
                    menu::SEE_DEFAULT
                } else {
                    menu::SEES[if back { (now + count - 1) % count } else { (now + 1) % count }]
                };
                menu::set_see(s, to);
            }
            Some(Item::Console) if menu::console_fixed() => {
                s.menu.note = Some(t("look.console.cli").to_owned());
            }
            Some(Item::Console) => {
                if act & RESET == 0 || menu::series_s(s) {
                    menu::switch_console(s);
                }
            }
            Some(Item::KeyboardDriving) => {
                let now = usize::from(mouse::keyboard_driving_wanted());
                let to = if act & RESET != 0 { 0 } else { 1 - now };
                if to != now {
                    menu::set_keyboard_driving(s, to != 0);
                }
            }
            Some(Item::ControlProfile) => {
                let n = mouse::Profile::ALL.len();
                let now = mouse::Profile::ALL.iter().position(|&p| p == mouse::profile()).unwrap_or(0);
                let to = if act & RESET != 0 { 0 } else if back { (now + n - 1) % n } else { (now + 1) % n };
                if to != now {
                    menu::set_profile(s, to);
                }
            }
            Some(&Item::ControlBind(idx)) => {
                if act & CONFIRM != 0 {
                    menu::start_rebind(s, idx);
                } else if act & RESET != 0 {
                    menu::clear_bind(s, idx);
                }
            }
            Some(Item::ControlReset) => {
                if act & CONFIRM != 0 {
                    menu::reset_controls_defaults(s);
                }
            }
            Some(&Item::Opt(o)) => match s.opts[o].def.env.filter(|_| s.opts[o].env.is_some()) {
                Some(var) => s.menu.note = Some(larp_core::i18n::format("menu.note.fixed_by_env", &[&var])),
                None if act & RESET != 0 => menu::change(s, o, None),
                None => {
                    let count = s.opts[o].def.choices.len() + 1;
                    let now = menu::index(s.opts[o].wanted);
                    let next = if back { (now + count - 1) % count } else { (now + 1) % count };
                    menu::change(s, o, menu::pick(next));
                }
            },
            None => {}
        }
    } else if act & BACK != 0 {
        menu::close(s);
    }
}

/// A row's control at the right of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Control {
    /// Off or on, as a switch.
    Switch(bool),
    /// One of a list: the value, its place ("2 / 5") and both arrows.
    Choice,
}

/// A line of the list as it is laid out.
#[derive(Clone)]
enum Line {
    Heading(String),
    Row { label: String, value: String, values: Vec<String>, control: Control, dim: bool, pending: bool },
}

/// What the picture shows, read from the state under its lock, so that the
/// painting (at the present) needs nothing of it.
#[derive(Clone)]
struct View {
    chinese: bool,
    title: String,
    tabs: Vec<String>,
    tab: usize,
    lines: Vec<Line>,
    picked: usize,
    help_title: String,
    help_text: String,
    options: Vec<(String, bool)>,
    /// The option the cursor is on while a value is chosen from the list.
    pub(super) choosing: Option<usize>,
    notes: Vec<String>,
    foot_note: Option<String>,
    pad: bool,
    ask_reset: bool,
    see: u8,
    /// The text's own scale (letters and button prompts, not the layout).
    text: f32,
    palette: Palette,
    words: Words,
}

/// The look's own words in the language shown.
#[derive(Clone)]
struct Words {
    buttons: [(String, char); 5],
    /// The window that asks before leaving.
    leave: String,
    reset_title: String,
    reset_text: String,
    yes: String,
    no: String,
}

/// The sizes of the new look's text: kept value, message key, scale (as Darner's).
const TEXTS: [(&str, &str, f32); 4] =
    [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

/// Visual themes for the modern F10 menu (applied live, kept in `menu_style.ini`).
const THEMES: [(&str, &str, Palette); 3] = [
    ("vespera", "look.theme.vespera", PALETTE_VESPERA),
    ("obsidian", "look.theme.obsidian", PALETTE_OBSIDIAN),
    ("plum", "look.theme.plum", PALETTE_PLUM),
];

mod wait;

/// Registers the startup painter independently of the settings menu theme.
pub(super) fn register_wait() {
    wait::register();
}

fn theme_choice(s: &State) -> (&'static str, &'static str, Palette) {
    let kept = menu::value(s, "theme");
    THEMES.iter().copied().find(|t| Some(t.0) == kept.as_deref()).unwrap_or(THEMES[0])
}

fn text_size(s: &State) -> (&'static str, &'static str, f32) {
    let kept = menu::value(s, "text");
    TEXTS.iter().copied().find(|t| Some(t.0) == kept.as_deref()).unwrap_or(TEXTS[0])
}

/// The text size kept in the menu's file, by its name (`small` when none).
pub(super) fn text_name(s: &State) -> &'static str {
    text_size(s).0
}

/// The names of the text sizes, the default first.
pub(super) fn text_names() -> Vec<&'static str> {
    TEXTS.iter().map(|t| t.0).collect()
}

fn heap_name(mb: Option<u32>) -> String {
    match mb {
        Some(mb) => format!("{mb} MiB"),
        None => format!("512 MiB ({})", t("look.heap.driver_default")),
    }
}

fn console_name(series_s: bool) -> &'static str {
    if series_s { "Xbox Series S" } else { "Xbox Series X" }
}

fn view(s: &State) -> View {
    let chinese = larp_core::i18n::language().starts_with("zh");
    let tabs = tabs(s);
    let tab = s.menu.look.tab.min(tabs.len() - 1);
    let list = rows(&tabs[tab]);
    let at = s.menu.look.row.get(tab).copied().unwrap_or(0).min(list.len().saturating_sub(1));
    let style_words = [t("look.menu_style.new").to_owned(), t("look.menu_style.classic").to_owned()];
    let console_words = [console_name(false).to_owned(), console_name(true).to_owned()];
    let mut lines = Vec::new();
    let mut picked = 0;
    let mut n = 0;
    let mut pending_any = false;
    for section in &tabs[tab].sections {
        lines.push(Line::Heading(t(section.title).to_owned()));
        for item in &section.items {
            if n == at {
                picked = lines.len();
            }
            n += 1;
            lines.push(match *item {
                Item::Style => Line::Row {
                    label: t("look.menu_style.label").to_owned(),
                    value: style_words[usize::from(menu::classic(s))].clone(),
                    values: style_words.to_vec(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Export => Line::Row {
                    label: t("look.share.export.label").to_owned(),
                    value: t("look.share.export.value").to_owned(),
                    values: vec![t("look.share.export.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Import => Line::Row {
                    label: t("look.share.import.label").to_owned(),
                    value: t("look.share.import.value").to_owned(),
                    values: vec![t("look.share.import.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Restart => Line::Row {
                    label: t("look.restart.label").to_owned(),
                    value: t("look.restart.value").to_owned(),
                    values: vec![t("look.restart.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Quit => Line::Row {
                    label: t("look.quit.label").to_owned(),
                    value: t("look.quit.value").to_owned(),
                    values: vec![t("look.quit.value").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::KeyboardDriving => {
                    let on = mouse::keyboard_driving_wanted();
                    let pending = !crate::vehicle::keyboard_driving_live() && on != crate::vehicle::keyboard_driving();
                    pending_any |= pending;
                    Line::Row {
                        label: t("controls.keyboard_driving.label").to_owned(),
                        value: t(if on { "menu.choice.on" } else { "menu.choice.off" }).to_owned(),
                        values: vec![t("menu.choice.off").to_owned(), t("menu.choice.on").to_owned()],
                        control: Control::Switch(on),
                        dim: false,
                        pending,
                    }
                }
                Item::ControlProfile => {
                    let cur = mouse::profile();
                    let values: Vec<String> = mouse::Profile::ALL.iter().map(|&p| mouse::profile_label(p).to_owned()).collect();
                    Line::Row {
                        label: t("controls.opt.profile.label").to_owned(),
                        value: mouse::profile_label(cur).to_owned(),
                        values,
                        control: Control::Choice,
                        dim: false,
                        pending: false,
                    }
                }
                Item::ControlBind(idx) => {
                    let meta = mouse::CONTROLS[idx];
                    let listening = menu::rebinding_control(s) == Some(idx);
                    let value = if listening {
                        t("controls.listening_value").to_owned()
                    } else {
                        mouse::format_binding_display(meta.key)
                    };
                    Line::Row {
                        label: mouse::control_label(&meta).to_owned(),
                        value: value.clone(),
                        values: vec![value],
                        control: Control::Choice,
                        dim: false,
                        pending: listening,
                    }
                }
                Item::ControlReset => Line::Row {
                    label: t("controls.opt.reset.label").to_owned(),
                    value: t("controls.reset.confirm").to_owned(),
                    values: vec![t("controls.reset.confirm").to_owned()],
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Text => Line::Row {
                    label: t("look.text.label").to_owned(),
                    value: t(text_size(s).1).to_owned(),
                    values: TEXTS.iter().map(|x| t(x.1).to_owned()).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Theme => Line::Row {
                    label: t("look.theme.label").to_owned(),
                    value: t(theme_choice(s).1).to_owned(),
                    values: THEMES.iter().map(|x| t(x.1).to_owned()).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Heap => {
                    let read = super::extra::heap();
                    let pending = super::extra::asked().is_some_and(|a| Some(Some(a)) != read);
                    pending_any |= pending;
                    let shown = super::extra::asked().map(Some).or(read);
                    Line::Row {
                        label: t("look.heap.label").to_owned(),
                        value: shown.map_or_else(|| t("look.heap.unknown").to_owned(), heap_name),
                        values: super::extra::HEAPS.iter().map(|&mb| heap_name(Some(mb))).collect(),
                        control: Control::Choice,
                        dim: read.is_none(),
                        pending,
                    }
                }
                Item::Start(i) => {
                    let o = &super::extra::STARTS[i];
                    let at = super::extra::current(s, i);
                    let fixed = super::extra::fixed(i);
                    let values: Vec<String> = o.values.iter().map(|v| super::extra::name(v.1).to_owned()).collect();
                    let off_on = o.values.len() == 2 && o.values.iter().all(|v| v.1.starts_with("menu.choice.o"));
                    Line::Row {
                        label: t(&format!("look.start.{}.label", o.key)).to_owned(),
                        value: values[at].clone(),
                        control: if off_on { Control::Switch(o.values[at].0 == "1") } else { Control::Choice },
                        values,
                        dim: fixed,
                        pending: false,
                    }
                }
                Item::See => Line::Row {
                    label: t("look.see.label").to_owned(),
                    value: format!("{} %", menu::see(s)),
                    values: menu::SEES.iter().map(|v| format!("{v} %")).collect(),
                    control: Control::Choice,
                    dim: false,
                    pending: false,
                },
                Item::Console => {
                    let chosen = menu::series_s(s);
                    let running = crate::console::current() == crate::console::Console::SeriesS;
                    let pending = !menu::console_fixed() && chosen != running;
                    pending_any |= pending;
                    Line::Row {
                        label: t("look.console.label").to_owned(),
                        value: console_words[usize::from(chosen)].clone(),
                        values: console_words.to_vec(),
                        control: Control::Choice,
                        dim: menu::console_fixed(),
                        pending,
                    }
                }
                Item::Opt(o) => {
                    let opt = &s.opts[o];
                    let label = menu::setting_label(opt.def).to_owned();
                    match &opt.env {
                        Some((text, _)) => Line::Row {
                            label,
                            value: text.clone(),
                            values: vec![text.clone()],
                            control: Control::Choice,
                            dim: true,
                            pending: false,
                        },
                        None => {
                            let values: Vec<String> = std::iter::once(opt.display_text(None))
                                .chain((0..opt.def.choices.len()).map(|i| opt.display_text(Some(i))))
                                .collect();
                            let texts: Vec<&str> = opt.def.choices.iter().map(|c| c.text).collect();
                            let control = match opt.wanted {
                                Some(i) if texts == ["off", "on"] => Control::Switch(i == 1),
                                _ => Control::Choice,
                            };
                            let pending = opt.wanted != opt.running && matches!(opt.when(s.live), When::Start(_));
                            pending_any |= pending;
                            let values: Vec<String> = values.into_iter().enumerate().map(|(j, v)| with_size(s, opt, j.checked_sub(1), v)).collect();
                            let value = with_size(s, opt, opt.wanted, opt.display_text(opt.wanted));
                            Line::Row { label, value, values, control, dim: unused(s, opt), pending }
                        }
                    }
                }
            });
        }
    }
    let (help_title, help_text, options, mut notes) = match list.get(at) {
        Some(Item::Style) => (
            t("look.menu_style.label").to_owned(),
            t("look.menu_style.about").to_owned(),
            vec![(style_words[0].clone(), !menu::classic(s)), (style_words[1].clone(), menu::classic(s))],
            Vec::new(),
        ),
        Some(Item::Export) => (
            t("look.share.export.label").to_owned(),
            larp_core::i18n::format("look.share.export.about", &[&super::share::FILE_NAME]),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Import) => (
            t("look.share.import.label").to_owned(),
            t("look.share.import.about").to_owned(),
            Vec::new(),
            vec![t("look.share.effect").to_owned()],
        ),
        Some(Item::Restart) => (
            t("look.restart.label").to_owned(),
            t("look.restart.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::Quit) => (
            t("look.quit.label").to_owned(),
            t("look.quit.about").to_owned(),
            Vec::new(),
            Vec::new(),
        ),
        Some(Item::KeyboardDriving) => {
            let on = mouse::keyboard_driving_wanted();
            let live = crate::vehicle::keyboard_driving_live() || on == crate::vehicle::keyboard_driving();
            (
                t("controls.keyboard_driving.label").to_owned(),
                t("controls.about.keyboard_driving").to_owned(),
                vec![
                    (t("menu.choice.off").to_owned(), !on),
                    (t("menu.choice.on").to_owned(), on),
                ],
                vec![t(if live { "menu.effect.now" } else { "look.console.next" }).to_owned()],
            )
        }
        Some(Item::ControlProfile) => {
            let cur = mouse::profile();
            (
                t("controls.opt.profile.label").to_owned(),
                t("controls.opt.profile.about").to_owned(),
                mouse::Profile::ALL.iter().map(|&p| (mouse::profile_label(p).to_owned(), p == cur)).collect(),
                vec![t("menu.effect.now").to_owned()],
            )
        }
        Some(&Item::ControlBind(idx)) => {
            let meta = mouse::CONTROLS[idx];
            let listening = menu::rebinding_control(s) == Some(idx);
            let def = if meta.default_text == "none" {
                t("controls.unbound")
            } else {
                meta.default_text
            };
            let note = if listening {
                t("controls.effect.listening").to_owned()
            } else {
                larp_core::i18n::format("controls.effect.bind", &[&def])
            };
            (
                mouse::control_label(&meta).to_owned(),
                mouse::control_about(&meta).to_owned(),
                Vec::new(),
                vec![note],
            )
        }
        Some(Item::ControlReset) => (
            t("controls.opt.reset.label").to_owned(),
            t("controls.opt.reset.about").to_owned(),
            Vec::new(),
            vec![t("menu.effect.now").to_owned()],
        ),
        Some(Item::Text) => (
            t("look.text.label").to_owned(),
            t("look.text.about").to_owned(),
            TEXTS.iter().map(|x| (t(x.1).to_owned(), x.0 == text_size(s).0)).collect(),
            Vec::new(),
        ),
        Some(Item::Theme) => (
            t("look.theme.label").to_owned(),
            t("look.theme.about").to_owned(),
            THEMES.iter().map(|x| (t(x.1).to_owned(), x.0 == theme_choice(s).0)).collect(),
            vec![t("menu.effect.now").to_owned()],
        ),
        Some(Item::Heap) => {
            let read = super::extra::heap();
            let mut notes = vec![t("look.heap.admin").to_owned()];
            if read.is_none() {
                notes.push(t("look.heap.unknown").to_owned());
            }
            if let Some(a) = super::extra::asked() {
                notes.push(format!("\t{}", larp_core::i18n::format("look.heap.asked", &[&heap_name(Some(a))])));
            }
            (
                t("look.heap.label").to_owned(),
                t("look.heap.about").to_owned(),
                super::extra::HEAPS.iter().map(|&mb| (heap_name(Some(mb)), read == Some(Some(mb)))).collect(),
                notes,
            )
        }
        Some(&Item::Start(i)) => {
            let o = &super::extra::STARTS[i];
            let at = super::extra::current(s, i);
            let mut notes = if matches!(
                o.key,
                "display_mode"
                    | "graphics_preset"
                    | "ds_trigger_strength"
                    | "ds_lightbar"
                    | "haptics_gain"
                    | "sensitivity"
                    | "invert_y"
                    | "wheel_invert"
            ) || o.key.starts_with("panel_")
                || (o.key == "ds_haptics" && crate::modules::gameinput::dualsense_haptics_live())
                || (o.key == "vehicle_auto_center" && crate::vehicle::auto_center_hook_active())
            {
                if matches!(o.key, "sensitivity" | "invert_y" | "wheel_invert" | "vehicle_auto_center") {
                    vec![t("menu.effect.now").to_owned()]
                } else {
                    Vec::new()
                }
            } else {
                vec![t("look.console.next").to_owned()]
            };
            if super::extra::fixed(i) {
                notes.push(larp_core::i18n::format("look.start.fixed_by", &[&o.first.unwrap_or("")]));
            }
            (
                t(&format!("look.start.{}.label", o.key)).to_owned(),
                t(&format!("look.start.{}.about", o.key)).to_owned(),
                o.values.iter().enumerate().map(|(j, v)| (super::extra::name(v.1).to_owned(), j == at)).collect(),
                notes,
            )
        }
        Some(Item::See) => (
            t("look.see.label").to_owned(),
            t("look.see.about").to_owned(),
            menu::SEES.iter().map(|&v| (format!("{v} %"), v == menu::see(s))).collect(),
            Vec::new(),
        ),
        Some(Item::Console) => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            let mut notes = vec![t("look.console.next").to_owned()];
            if menu::console_fixed() {
                notes.push(t("look.console.cli").to_owned());
            }
            notes.push(format!("\t{}", larp_core::i18n::format("menu.status.this_run", &[&console_name(running)])));
            (
                t("look.console.label").to_owned(),
                t("look.console.about").to_owned(),
                vec![(console_words[0].clone(), !chosen), (console_words[1].clone(), chosen)],
                notes,
            )
        }
        Some(&Item::Opt(o)) => {
            let opt = &s.opts[o];
            // The default named for whose it is: the game's or the layer's.
            let layer = opt.def.target.layer_default().is_some();
            let short = larp_core::i18n::text(if layer { "menu.value.default" } else { "menu.value.title" });
            let shown = opt.display_text(None);
            let whose = t(if layer { "look.default.layer_name" } else { "look.default.title_name" });
            // "Default (Larp): DLSS ...", the value known after a colon.
            let detail = shown.strip_prefix(short).map(str::trim).and_then(|d| d.strip_prefix('(')).and_then(|d| d.strip_suffix(')'));
            let default_text = match detail {
                Some(d) if !d.is_empty() => format!("{whose}: {d}"),
                _ => whose.to_owned(),
            };
            let mut options = vec![(with_size(s, opt, None, default_text), opt.wanted.is_none())];
            options.extend((0..opt.def.choices.len()).map(|i| (with_size(s, opt, Some(i), opt.display_text(Some(i))), opt.wanted == Some(i))));
            let mut notes = Vec::new();
            if matches!(opt.def.key, "scaling_mode" | "upscaler_mode") {
                let (w, h) = output_size(s);
                notes.push(larp_core::i18n::format("look.res.output", &[&format!("{w} × {h}")]));
                if unused(s, opt) {
                    notes.push(t(if opt.def.key == "scaling_mode" { "look.res.unused_upscaler" } else { "look.res.needs_upscaler" }).to_owned());
                }
            }
            match (&opt.env, opt.def.env) {
                (Some((text, _)), Some(var)) => notes.push(larp_core::i18n::format("menu.effect.env", &[&var, text])),
                _ => {
                    let when = opt.when(s.live);
                    let soon = matches!(when, When::Now | When::Reset);
                    let running = if opt.wanted != opt.running && !soon {
                        larp_core::i18n::format("menu.status.this_run", &[&opt.display_text(opt.running)])
                    } else {
                        super::ours_status(opt.def.target)
                    };
                    // A line after a tab: plain help under the pink note, in white.
                    notes.push(format!("{}\t{running}", super::file::when_localized(when)));
                }
            }
            if opt.env.is_none() {
                // What the first value, the default, is.
                let key = if opt.def.target.layer_default().is_some() { "look.default.layer" } else { "look.default.title" };
                notes.push(format!("	{}", t(key)));
            }
            if s.manager.is_none() && opt.def.target.in_block() {
                notes.push(t("menu.status.no_hooks").to_owned());
            }
            (menu::setting_label(opt.def).to_owned(), menu::setting_about(opt.def).to_owned(), options, notes)
        }
        None => (String::new(), String::new(), Vec::new(), Vec::new()),
    };
    if tabs[tab].sections.iter().any(|s| s.title == "look.section.untested") {
        notes.push(format!("\t{}", t("menu.page_about.untested")));
    }
    let picked_resets = rows(&tabs[tab]).get(at).is_some_and(|i| resets(s, i));
    let foot_note = match &s.menu.note {
        Some(note) => Some(note.clone()),
        None if s.menu.look.choosing.is_some() && picked_resets => Some(t("look.resets.ask").to_owned()),
        None if pending_any => Some(t("look.pending_restart").to_owned()),
        None => None,
    };
    View {
        chinese,
        title: t("look.title").to_owned(),
        tabs: tabs.iter().map(|t_| t(t_.name).to_owned()).collect(),
        tab,
        lines,
        picked,
        help_title,
        help_text,
        options,
        choosing: s.menu.look.choosing,
        notes,
        foot_note,
        pad: s.menu.look.pad,
        ask_reset: s.menu.look.ask_reset,
        see: menu::see(s),
        text: text_size(s).2,
        palette: theme_choice(s).2,
        words: Words {
            buttons: [
                (t("look.foot.reset_all").to_owned(), 'Y'),
                (t("look.foot.reset_default").to_owned(), 'X'),
                (t("look.foot.switch_tab").to_owned(), 'T'),
                (t("look.foot.select").to_owned(), 'A'),
                (t("look.foot.back").to_owned(), 'B'),
            ],
            leave: t("look.exit.title").to_owned(),
            reset_title: t("look.reset.title").to_owned(),
            reset_text: t("look.reset.text").to_owned(),
            yes: t("look.reset.yes").to_owned(),
            no: t("look.reset.no").to_owned(),
        },
    }
}

fn opt_of<'a>(s: &'a State, key: &str) -> Option<&'a super::Opt> {
    s.opts.iter().find(|o| o.def.key == key)
}

/// The value an option has in the file (the environment's first), if any.
fn value_of(opt: &super::Opt) -> Option<f64> {
    match &opt.env {
        Some((_, v)) => Some(*v),
        None => opt.wanted.map(|i| opt.def.choices[i].value),
    }
}

/// The output size chosen (at the next start), else the console's default.
fn output_size(s: &State) -> (u32, u32) {
    match opt_of(s, "resolution").and_then(value_of) {
        Some(v) => larp_game::settings::size_of(v),
        None if crate::console::current() == crate::console::Console::SeriesS => (1920, 1080),
        None => (3840, 2160),
    }
}

/// Whether DLSS or FSR upscales (the default is the layer's DLSS or FSR).
fn upscaler_on(s: &State) -> bool {
    opt_of(s, "upscaler").and_then(value_of).is_none_or(|v| v != 0.0)
}

/// Whether the option does nothing as the others stand.
fn unused(s: &State, opt: &super::Opt) -> bool {
    match opt.def.key {
        "scaling_mode" => upscaler_on(s),
        "upscaler_mode" => !upscaler_on(s),
        _ => false,
    }
}

/// The render size of a value of the render scale or of the upscaler's mode,
/// after its name: "2/3 · 1280 × 720".
fn with_size(s: &State, opt: &super::Opt, pick: Option<usize>, text: String) -> String {
    let (w, h) = output_size(s);
    let size = match opt.def.key {
        "scaling_mode" => {
            let i = match pick {
                Some(i) => Some(i),
                None => opt.title.map(|v| v as usize),
            };
            i.and_then(|i| opt.def.choices.get(i)).and_then(|c| {
                let (a, b) = c.text.split_once('/')?;
                let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
                Some(((w as f64 * a / b).round() as u32, (h as f64 * a / b).round() as u32))
            })
        }
        "upscaler_mode" => {
            let r = match &opt.env {
                Some((_, v)) => *v,
                None => pick.map_or(0.5, |i| opt.def.choices[i].value),
            };
            let side = |x: u32| (((x as f64 * r) / 16.0).round() as u32 * 16).max(16);
            Some((side(w), side(h)))
        }
        _ => None,
    };
    match size {
        Some((a, b)) => format!("{text} · {a} × {b}"),
        None => text,
    }
}

/// Shows the menu as it stands in the new look, from the next present on.
/// False if it cannot be (the caller shows the classic panel).
pub(super) fn show(s: &State) -> bool {
    if s.opts.is_empty() {
        return false;
    }
    let v = view(s);
    larp_gpu::overlay::letters();
    // A first painting here, small, tells whether GDI paints at all.
    if paint(&v, 320, 180).is_none() {
        return false;
    }
    let glass = larp_gpu::overlay::Glass { ground: larp_gpu::overlay::ground(solid(v.see)), right: true };
    larp_gpu::overlay::show_painted(Arc::new(move |w, h| paint(&v, w, h)), glass);
    true
}

/// How solid the background is at a see-through of `see` percent.
fn solid(see: u8) -> f32 {
    1.0 - f32::from(see) / 100.0
}

/// What the window that asks before leaving offers, in its order.
pub(super) const EXITS: [&str; 4] = ["resume", "restart", "launcher", "all"];

/// Shows that window in the middle of the picture: the choice `at`, held for `held` (0 to 1) of
/// the time it takes. False if it cannot be painted.
pub(super) fn show_exit(s: &State, at: usize, held: f32) -> bool {
    let v = ExitView {
        chinese: larp_core::i18n::language().starts_with("zh"),
        at,
        held,
        palette: theme_choice(s).2,
        text: text_size(s).2,
        // (A question: a little more solid than the menu.)
        solid: (solid(menu::see(s)) + 0.12).min(1.0),
    };
    larp_gpu::overlay::letters();
    if paint_exit(&v, 320, 180).is_none() {
        return false;
    }
    let glass = larp_gpu::overlay::Glass { ground: larp_gpu::overlay::ground(v.solid), right: false };
    larp_gpu::overlay::show_painted(Arc::new(move |w, h| paint_exit(&v, w, h)), glass);
    true
}

// ---------------------------------------------------------------- painting

type Rgb = (u8, u8, u8);

#[derive(Clone, Copy)]
struct Palette {
    bg_tl: Rgb,
    bg_bl: Rgb,
    bg_tr: Rgb,
    bg_br: Rgb,
    accent: Rgb,
    accent_alt: Rgb,
    dim: Rgb,
    switch_off: Rgb,
    modal: Rgb,
}

const WHITE: Rgb = (0xFF, 0xFF, 0xFF);
const IVORY: Rgb = (0xF6, 0xFB, 0xFF);

/// Vespera's evening, as the launcher's: a violet night, amber and coral.
const PALETTE_VESPERA: Palette = Palette {
    bg_tl: (0x26, 0x21, 0x36),
    bg_bl: (0x14, 0x13, 0x24),
    bg_tr: (0x22, 0x1D, 0x32),
    bg_br: (0x0F, 0x0F, 0x1C),
    accent: (0xFF, 0xBC, 0x8D),
    accent_alt: (0xFF, 0x97, 0x90),
    dim: (0xD0, 0xCA, 0xD8),
    switch_off: (0x6A, 0x62, 0x7A),
    modal: (0x1A, 0x17, 0x28),
};

/// Minimalist dark graphite / ice-blue theme.
const PALETTE_OBSIDIAN: Palette = Palette {
    bg_tl: (0x14, 0x17, 0x1E),
    bg_bl: (0x0C, 0x0E, 0x13),
    bg_tr: (0x22, 0x27, 0x33),
    bg_br: (0x16, 0x19, 0x22),
    accent: (0x6C, 0xB4, 0xFF),
    accent_alt: (0x9C, 0xD2, 0xFF),
    dim: (0x98, 0xA2, 0xB3),
    switch_off: (0x52, 0x5A, 0x68),
    modal: (0x1A, 0x1E, 0x28),
};

/// Original plum / pink theme preserved as a live option.
const PALETTE_PLUM: Palette = Palette {
    bg_tl: (0x5A, 0x2E, 0x63),
    bg_bl: (0x45, 0x24, 0x56),
    bg_tr: (0x92, 0x4D, 0x8A),
    bg_br: (0x5B, 0x25, 0x65),
    accent: (0xFD, 0x74, 0xAF),
    accent_alt: (0xFD, 0x74, 0xAF),
    dim: (0xB8, 0x9C, 0xC0),
    switch_off: (0x8F, 0x7B, 0x96),
    modal: (0x72, 0x3A, 0x60),
};

/// The menu's own faces: titles and labels of weight, and what is read.
const SORA: &str = larp_gpu::overlay::SORA_FACE;
const TEXT_FACE: &str = "Segoe UI";
const BODY_FACE: &str = "Verdana";
const CHINESE_FACE: &str = "Microsoft YaHei UI";

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_pels_per_meter: i32,
    y_pels_per_meter: i32,
    clr_used: u32,
    clr_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct GdiSize {
    cx: i32,
    cy: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
    fn DeleteDC(hdc: *mut c_void) -> i32;
    fn CreateDIBSection(
        hdc: *mut c_void,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: *mut c_void,
        offset: u32,
    ) -> *mut c_void;
    fn SelectObject(hdc: *mut c_void, object: *mut c_void) -> *mut c_void;
    fn DeleteObject(object: *mut c_void) -> i32;
    #[allow(clippy::too_many_arguments)]
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> *mut c_void;
    fn SetBkMode(hdc: *mut c_void, mode: i32) -> i32;
    fn SetTextColor(hdc: *mut c_void, color: u32) -> u32;
    fn TextOutW(hdc: *mut c_void, x: i32, y: i32, text: *const u16, count: i32) -> i32;
    fn GetTextExtentPoint32W(hdc: *mut c_void, text: *const u16, count: i32, size: *mut GdiSize) -> i32;
    fn GdiFlush() -> i32;
}

const TRANSPARENT: i32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;
const DEFAULT_CHARSET: u32 = 1;

type Font = (&'static str, u32, i32);

/// A DIB section to paint on: shapes into its pixels, text with GDI as it
/// comes (GDI leaves the alpha byte of the pixels it touched at 0, which
/// [`Canvas::finish`] makes solid).
struct Canvas {
    dc: *mut c_void,
    bitmap: *mut c_void,
    old: *mut c_void,
    bits: *mut u8,
    w: i32,
    h: i32,
    fonts: HashMap<Font, *mut c_void>,
    chinese: bool,
}

impl Canvas {
    fn new(w: u32, h: u32, chinese: bool) -> Option<Canvas> {
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: size_of::<BitmapInfoHeader>() as u32,
                width: w as i32,
                height: -(h as i32),
                planes: 1,
                bit_count: 32,
                compression: 0,
                size_image: 0,
                x_pels_per_meter: 0,
                y_pels_per_meter: 0,
                clr_used: 0,
                clr_important: 0,
            },
            colors: [0],
        };
        // SAFETY: a DC and a DIB section of our own, released in `drop`.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT);
            Some(Canvas { dc, bitmap, old, bits: bits.cast(), w: w as i32, h: h as i32, fonts: HashMap::new(), chinese })
        }
    }

    fn px(&mut self) -> &mut [u8] {
        // SAFETY: the DIB section's pixels, 4 bytes each, ours while the canvas lives; GDI's
        // drawing so far is finished first.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize)
        }
    }

    fn font(&mut self, (face, px, weight): Font) -> *mut c_void {
        let face = if self.chinese { CHINESE_FACE } else { face };
        *self.fonts.entry((face, px, weight)).or_insert_with(|| {
            let name: Vec<u16> = face.encode_utf16().chain([0]).collect();
            // SAFETY: a font of our own, deleted in `drop`.
            unsafe { CreateFontW(-(px as i32), 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, 0, 0, ANTIALIASED_QUALITY, 0, name.as_ptr()) }
        })
    }

    /// `font`, or Segoe UI as heavy for a `text` Sora has not the letters of.
    fn writes(text: &str, font: Font) -> Font {
        if font.0 == SORA && !larp_gpu::overlay::has_letters(text) { ("Segoe UI", font.1, 600) } else { font }
    }

    fn width(&mut self, text: &str, font: Font) -> f32 {
        let f = self.font(Self::writes(text, font));
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = GdiSize { cx: 0, cy: 0 };
        // SAFETY: our DC and font; the text and size are ours.
        unsafe {
            SelectObject(self.dc, f);
            GetTextExtentPoint32W(self.dc, wide.as_ptr(), wide.len() as i32, &mut size);
        }
        size.cx as f32
    }

    /// Text at `x` with its middle at `mid`.
    fn text(&mut self, x: f32, mid: f32, text: &str, font: Font, (r, g, b): Rgb) {
        let font = Self::writes(text, font);
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let top = mid - font.1 as f32 * if font.0 == BODY_FACE { 0.70 } else { 0.62 };
        // SAFETY: our DC and font; the text is ours.
        unsafe {
            SelectObject(self.dc, f);
            SetTextColor(self.dc, u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16);
            TextOutW(self.dc, x.round() as i32, top.round() as i32, wide.as_ptr(), wide.len() as i32);
        }
    }

    fn text_right(&mut self, right: f32, mid: f32, text: &str, font: Font, rgb: Rgb) {
        let w = self.width(text, font);
        self.text(right - w, mid, text, font, rgb);
    }

    /// `text` cut with "…" to fit `room`.
    fn fitted(&mut self, text: &str, font: Font, room: f32) -> String {
        if self.width(text, font) <= room {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        for n in (0..chars.len()).rev() {
            let cut = chars[..n].iter().collect::<String>().trim_end().to_owned() + "…";
            if self.width(&cut, font) <= room {
                return cut;
            }
        }
        String::new()
    }

    /// `text` broken into lines no wider than `room`.
    fn wrap(&mut self, text: &str, font: Font, room: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        let cjk = text.chars().any(|c| larp_core::i18n::char_width(c) > 1);
        let pieces: Vec<String> =
            if cjk { text.chars().map(String::from).collect() } else { text.split_whitespace().map(|w| format!("{w} ")).collect() };
        for p in pieces {
            let next = format!("{line}{p}");
            if !line.is_empty() && self.width(next.trim_end(), font) > room {
                lines.push(line.trim_end().to_owned());
                line = p;
            } else {
                line = next;
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    /// `rgb` over pixel `(x, y)` by `a`; `solid`: the pixel becomes as solid as that much of it.
    fn put(px: &mut [u8], w: i32, h: i32, x: i32, y: i32, (r, g, b): Rgb, a: f32, solid: bool) {
        if x < 0 || y < 0 || x >= w || y >= h || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * w + x) as usize * 4;
        let p = &mut px[i..i + 4];
        p[0] = mix(p[0], b, a);
        p[1] = mix(p[1], g, a);
        p[2] = mix(p[2], r, a);
        if solid {
            let old = if p[3] == 0 { 255.0 } else { f32::from(p[3]) };
            p[3] = (old + (255.0 - old) * a).round().clamp(1.0, 255.0) as u8;
        }
    }

    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb, a: f32, solid: bool) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                Self::put(px, w, h, x, y, rgb, a * cx * cy, solid);
            }
        }
    }

    fn outline(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, t: f32, rgb: Rgb, a: f32) {
        self.rect(x0, y0, x1, y0 + t, rgb, a, true);
        self.rect(x0, y1 - t, x1, y1, rgb, a, true);
        self.rect(x0, y0 + t, x0 + t, y1 - t, rgb, a, true);
        self.rect(x1 - t, y0 + t, x1, y1 - t, rgb, a, true);
    }

    /// A shape by its signed distance (negative inside) over its box, smoothed at the edge.
    fn shape(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), rgb: Rgb, a: f32, solid: bool, d: impl Fn(f32, f32) -> f32) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32 - 1).max(0)..(y1.ceil() as i32 + 1).min(h) {
            for x in (x0.floor() as i32 - 1).max(0)..(x1.ceil() as i32 + 1).min(w) {
                let cover = (0.5 - d(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    Self::put(px, w, h, x, y, rgb, a * cover, solid);
                }
            }
        }
    }

    fn capsule(&mut self, x: f32, y: f32, w: f32, h: f32, rgb: Rgb) {
        let r = h / 2.0;
        let (ax, bx, cy) = (x + r, x + w - r, y + r);
        self.shape((x, y, x + w, y + h), rgb, 1.0, true, |px, py| {
            let qx = px.clamp(ax, bx);
            ((px - qx).powi(2) + (py - cy).powi(2)).sqrt() - r
        });
    }

    fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb) {
        self.shape((cx - r, cy - r, cx + r, cy + r), rgb, 1.0, true, |px, py| ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r);
    }

    fn ring(&mut self, cx: f32, cy: f32, r: f32, t: f32, rgb: Rgb) {
        self.shape((cx - r - t, cy - r - t, cx + r + t, cy + r + t), rgb, 1.0, true, |px, py| {
            (((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r).abs() - t / 2.0
        });
    }

    fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = t / 2.0;
        let b = (ax.min(bx) - r, ay.min(by) - r, ax.max(bx) + r, ay.max(by) + r);
        self.shape(b, rgb, 1.0, true, |px, py| {
            let s = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
            ((px - ax - s * dx).powi(2) + (py - ay - s * dy).powi(2)).sqrt() - r
        });
    }

    /// A chevron pointing left or right, its middle at `(x, y)`, `h` high.
    fn chevron(&mut self, x: f32, y: f32, h: f32, right: bool, rgb: Rgb) {
        let w = h * 0.45 * if right { 1.0 } else { -1.0 };
        let t = (h * 0.13).max(1.4);
        self.line((x - w / 2.0, y - h / 2.0), (x + w / 2.0, y), t, rgb);
        self.line((x + w / 2.0, y), (x - w / 2.0, y + h / 2.0), t, rgb);
    }

    /// Letters laid over what is there by how much of each pixel they cover, their capitals'
    /// middle at `mid`: over a see-through ground GDI's own edges come out as dark rims.
    fn ink(&mut self, x: f32, mid: f32, text: &str, font: Font, rgb: Rgb) -> f32 {
        let font = Self::writes(text, font);
        let width = self.width(text, font);
        let em = font.1 as f32;
        // The capitals' middle under the cell's top, in ems: Sora's, Segoe UI's, YaHei's.
        let drop = if self.chinese || font.0 != SORA { 0.73 } else { 0.855 };
        let (x0, y0) = (x.round() as i32, (mid - em * drop).round() as i32);
        let (w, h) = (self.w, self.h);
        let (left, right) = ((x0 - 2).clamp(0, w), (x0 + width as i32 + 4).clamp(0, w));
        let (top, bottom) = ((y0 - 2).clamp(0, h), (y0 + (em * 1.6) as i32 + 2).clamp(0, h));
        if left >= right || top >= bottom {
            return width;
        }
        // Drawn white on black in the picture itself, whose pixels are put back under them.
        let row = |y: i32| ((y * w + left) * 4) as usize..((y * w + right) * 4) as usize;
        let px = self.px();
        let mut under = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
        for y in top..bottom {
            under.extend_from_slice(&px[row(y)]);
            px[row(y)].fill(0);
        }
        let f = self.font(font);
        let wide: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: our DC and font; the text is ours.
        unsafe {
            SelectObject(self.dc, f);
            SetTextColor(self.dc, 0x00FF_FFFF);
            TextOutW(self.dc, x0, y0, wide.as_ptr(), wide.len() as i32);
        }
        let px = self.px();
        for (y, old) in (top..bottom).zip(under.chunks_exact(((right - left) * 4) as usize)) {
            for (p, old) in px[row(y)].chunks_exact_mut(4).zip(old.chunks_exact(4)) {
                let cover = f32::from(p[0].max(p[1]).max(p[2])) / 255.0;
                p.copy_from_slice(old);
                over(p, rgb, cover);
            }
        }
        width
    }

    fn ink_right(&mut self, right: f32, mid: f32, text: &str, font: Font, rgb: Rgb) -> f32 {
        let w = self.width(text, font);
        self.ink(right - w, mid, text, font, rgb)
    }

    /// A box with corners of radius `r`, `left` turning into `right` across it.
    fn pill(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, left: (Rgb, f32), right: (Rgb, f32)) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
                let cover = inside((x as f32 + 0.5, y as f32 + 0.5), (x0, y0, x1, y1), r);
                let t = ((x as f32 + 0.5 - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
                let i = ((y * w + x) * 4) as usize;
                over(&mut px[i..i + 4], mix_rgb(left.0, right.0, t), (left.1 + (right.1 - left.1) * t) * cover);
            }
        }
    }

    /// The line `t` thick just inside such a box.
    fn rim(&mut self, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, t: f32, rgb: Rgb, a: f32) {
        let (w, h) = (self.w, self.h);
        let px = self.px();
        for y in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(h) {
            for x in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
                let at = (x as f32 + 0.5, y as f32 + 0.5);
                // Nothing of the line is this far in.
                let deep = r.max(t) + 1.0;
                if at.0 > x0 + deep && at.0 < x1 - deep && at.1 > y0 + t + 1.0 && at.1 < y1 - t - 1.0 {
                    continue;
                }
                let cover = inside(at, (x0, y0, x1, y1), r) - inside(at, (x0 + t, y0 + t, x1 - t, y1 - t), r - t);
                let i = ((y * w + x) * 4) as usize;
                over(&mut px[i..i + 4], rgb, a * cover.max(0.0));
            }
        }
    }

    /// The panel's glass: the palette's ground, `solid` of it, with round corners and a hair of
    /// light along the edge. Gives the ground's alpha.
    fn glass(&mut self, pal: Palette, solid: f32, r: f32) -> u8 {
        let ground = larp_gpu::overlay::ground(solid);
        let (w, h) = (self.w, self.h);
        let whole = (0.0, 0.0, w as f32, h as f32);
        let px = self.px();
        for y in 0..h {
            let t = y as f32 / (h.max(2) - 1) as f32;
            let (left, right) = (mix_rgb(pal.bg_tl, pal.bg_bl, t), mix_rgb(pal.bg_tr, pal.bg_br, t));
            let end = (y as f32) < r || (y + 1) as f32 > h as f32 - r;
            for x in 0..w {
                let col = mix_rgb(left, right, x as f32 / (w.max(2) - 1) as f32);
                // (Only the corners are anything but whole.)
                let corner = end && ((x as f32) < r || (x + 1) as f32 > w as f32 - r);
                let cover = if corner { inside((x as f32 + 0.5, y as f32 + 0.5), whole, r) } else { 1.0 };
                let a = f32::from(ground) * cover;
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[col.2, col.1, col.0, a.round() as u8]);
            }
        }
        self.rim(whole, r, (h as f32 / 900.0).clamp(1.0, 2.5), (0xFF, 0xEB, 0xE1), 0.17);
        ground
    }

    /// The picture as RGBA with its alpha as it is (nothing drawn by [`Canvas::text`]).
    fn finish_glass(mut self) -> Vec<[u8; 4]> {
        self.px().chunks_exact(4).map(|p| [p[2], p[1], p[0], p[3]]).collect()
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: objects created by `new` and `font`, deselected before deletion.
        unsafe {
            SelectObject(self.dc, self.old);
            for &f in self.fonts.values() {
                DeleteObject(f);
            }
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

/// `rgb` by `a` over a pixel (blue, green, red, alpha; not premultiplied).
fn over(p: &mut [u8], (r, g, b): Rgb, a: f32) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    let under = f32::from(p[3]) / 255.0 * (1.0 - a);
    let all = a + under;
    for (p, c) in p.iter_mut().zip([b, g, r]) {
        *p = ((f32::from(c) * a + f32::from(*p) * under) / all).round() as u8;
    }
    p[3] = (all * 255.0).round() as u8;
}

/// How much of the pixel with its middle at `(x, y)` is inside a box with corners of radius `r`.
fn inside((x, y): (f32, f32), (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) -> f32 {
    let r = r.min((x1 - x0) / 2.0).min((y1 - y0) / 2.0).max(0.0);
    let dx = (x - (x0 + x1) / 2.0).abs() - (x1 - x0) / 2.0 + r;
    let dy = (y - (y0 + y1) / 2.0).abs() - (y1 - y0) / 2.0 + r;
    let out = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r;
    (0.5 - out).clamp(0.0, 1.0)
}

fn mix(a: u8, b: u8, t: f32) -> u8 {
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8
}

fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    (mix(a.0, b.0, t), mix(a.1, b.1, t), mix(a.2, b.2, t))
}

/// The reference's measures scaled into the picture: `k` pixels to one of its own.
#[derive(Clone, Copy)]
struct Geo {
    k: f32,
    /// The text's own scale ([`TEXTS`]).
    text: f32,
}

impl Geo {
    fn of(w: u32, h: u32, text: f32) -> Geo {
        Geo { k: (w as f32 / 1920.0).min(h as f32 / 1080.0), text }
    }
    fn s(&self, v: f32) -> f32 {
        v * self.k
    }
    fn px(&self, v: f32) -> u32 {
        (v * self.k * self.text).round().max(6.0) as u32
    }
    fn strong(&self, v: f32) -> Font {
        // (Sora's file is its one heavier weight, called regular.)
        (SORA, self.px(v), 400)
    }
    fn plain(&self, v: f32) -> Font {
        (TEXT_FACE, self.px(v), 400)
    }
}

const PANEL_W: f32 = 720.0;
const PANEL_H: f32 = 1024.0;
/// The panel's margin, and its rows' own.
const EDGE: f32 = 30.0;
const INSET: f32 = 16.0;
/// Where the list starts and ends, and the help under it.
const LIST: (f32, f32) = (134.0, 706.0);
const HELP: (f32, f32) = (722.0, 902.0);
const ROW_H: f32 = 44.0;
const HEADING_H: f32 = 40.0;
/// The values shown at once while one is chosen.
const CHOICES: usize = 9;

/// A row's control at the right of the list, its middle at `mid`; gives where it begins.
fn draw_control(c: &mut Canvas, geo: Geo, pal: Palette, control: Control, value: &str, more: bool, mid: f32, picked: bool, dim: bool) -> f32 {
    let right = geo.s(PANEL_W - EDGE - INSET);
    let ink = if picked && !dim { IVORY } else { pal.dim };
    match control {
        Control::Switch(on) => {
            let (wd, ht) = (geo.s(46.0), geo.s(24.0));
            let track = if on { (pal.accent, 1.0) } else { (pal.switch_off, 0.85) };
            let end = if on { (pal.accent_alt, 1.0) } else { track };
            c.pill((right - wd, mid - ht / 2.0, right, mid + ht / 2.0), ht / 2.0, track, end);
            let r = ht / 2.0 - geo.s(3.5);
            let cx = if on { right - ht / 2.0 } else { right - wd + ht / 2.0 };
            c.pill((cx - r, mid - r, cx + r, mid + r), r, (IVORY, 1.0), (IVORY, 1.0));
            right - wd
        }
        Control::Choice => {
            let mut end = right;
            if more {
                let tint = if picked { pal.accent } else { pal.switch_off };
                c.chevron(right - geo.s(5.0), mid, geo.s(11.0), true, tint);
                end -= geo.s(20.0);
            }
            let font = geo.plain(19.0);
            let shown = c.fitted(value, font, geo.s(330.0));
            let mut start = end - c.ink_right(end, mid, &shown, font, ink);
            if more {
                start -= geo.s(15.0);
                c.chevron(start, mid, geo.s(11.0), false, if picked { pal.accent } else { pal.switch_off });
                start -= geo.s(5.0);
            }
            start
        }
    }
}

/// The keys the foot names, each with its word, in as many lines as they take (three at most);
/// what does not fit is left out.
fn foot_lines(c: &mut Canvas, geo: Geo, room: f32, keys: &[(&str, &str)]) -> Vec<(usize, f32, f32)> {
    let (cap, word) = (geo.strong(12.0), geo.plain(15.5));
    let mut out = Vec::new();
    let (mut line, mut x) = (0, 0.0);
    for (key, text) in keys {
        let kw = c.width(key, cap) + geo.s(14.0);
        let all = kw + geo.s(8.0) + c.width(text, word);
        if x > 0.0 && x + all > room {
            (line, x) = (line + 1, 0.0);
        }
        if line > 2 || all > room {
            break;
        }
        out.push((line, x, kw));
        x += all + geo.s(22.0);
    }
    out
}

/// A key's cap and its word.
fn draw_key(c: &mut Canvas, geo: Geo, pal: Palette, (x, mid, kw): (f32, f32, f32), key: &str, word: &str) {
    let half = geo.s(10.5) * geo.text.min(1.2);
    c.pill((x, mid - half, x + kw, mid + half), geo.s(6.0), (WHITE, 0.14), (WHITE, 0.14));
    c.ink(x + geo.s(7.0), mid, key, geo.strong(12.0), IVORY);
    c.ink(x + kw + geo.s(8.0), mid, word, geo.plain(15.5), pal.dim);
}

/// The tabs along the top, those that fit around the one shown, with an arrow where there are
/// more.
fn draw_tabs(c: &mut Canvas, geo: Geo, v: &View) {
    let pal = v.palette;
    let font = geo.strong(16.0);
    let gap = geo.s(22.0);
    let widths: Vec<f32> = v.tabs.iter().map(|n| c.width(n, font)).collect();
    let (left, right) = (geo.s(EDGE + INSET), geo.s(PANEL_W - EDGE - INSET));
    // From the tab shown outwards, the next one first.
    let (mut from, mut to) = (v.tab, v.tab);
    let mut used = widths[v.tab];
    loop {
        if to + 1 < widths.len() && used + gap + widths[to + 1] <= right - left {
            to += 1;
            used += gap + widths[to];
        } else if from > 0 && used + gap + widths[from - 1] <= right - left {
            from -= 1;
            used += gap + widths[from];
        } else {
            break;
        }
    }
    let mid = geo.s(96.0);
    let mut x = left;
    for i in from..=to {
        c.ink(x, mid, &v.tabs[i], font, if i == v.tab { IVORY } else { pal.dim });
        if i == v.tab {
            let y = geo.s(114.0);
            c.pill((x, y, x + widths[i], y + geo.s(3.0)), geo.s(1.5), (pal.accent, 1.0), (pal.accent_alt, 1.0));
        }
        x += widths[i] + gap;
    }
    if from > 0 {
        c.chevron(geo.s(EDGE), mid, geo.s(12.0), false, pal.accent);
    }
    if to + 1 < widths.len() {
        c.chevron(geo.s(PANEL_W - EDGE), mid, geo.s(12.0), true, pal.accent);
    }
}

/// What the row picked does; or, while a value is chosen, its values.
fn draw_help(c: &mut Canvas, geo: Geo, v: &View) {
    let pal = v.palette;
    let (x0, x1) = (geo.s(EDGE), geo.s(PANEL_W - EDGE));
    let left = x0 + geo.s(INSET);
    let room = x1 - x0 - geo.s(2.0 * INSET);
    let title = geo.strong(17.0);
    if let Some(at) = v.choosing.filter(|&n| n < v.options.len()) {
        // Over the list's end, as high as its values: solid, so that nothing under it is read.
        let shown = v.options.len().min(CHOICES);
        let first = at.saturating_sub(shown / 2).min(v.options.len() - shown);
        let top = HELP.1 - 56.0 - 36.0 * shown as f32;
        let part = (x0, geo.s(top), x1, geo.s(HELP.1));
        c.pill(part, geo.s(16.0), (pal.modal, 0.96), (pal.modal, 0.96));
        c.rim(part, geo.s(16.0), geo.s(1.5).max(1.0), pal.accent, 0.5);
        let name = c.fitted(&v.help_title, title, room);
        c.ink(left, geo.s(top + 27.0), &name, title, IVORY);
        if v.options.len() > shown {
            c.ink_right(x1 - geo.s(INSET), geo.s(top + 27.0), &format!("{} / {}", at + 1, v.options.len()), geo.plain(15.0), pal.dim);
        }
        for (n, (o, current)) in v.options.iter().enumerate().skip(first).take(shown) {
            let mid = geo.s(top + 66.0 + 36.0 * (n - first) as f32);
            if n == at {
                let row = (x0 + geo.s(8.0), mid - geo.s(17.0), x1 - geo.s(8.0), mid + geo.s(17.0));
                c.pill(row, geo.s(10.0), (pal.accent, 0.30), (pal.accent_alt, 0.14));
            }
            if *current {
                let (r, x) = (geo.s(3.5), x1 - geo.s(INSET + 8.0));
                c.pill((x - r, mid - r, x + r, mid + r), r, (pal.accent, 1.0), (pal.accent, 1.0));
            }
            let o = c.fitted(o, geo.plain(18.0), room - geo.s(24.0));
            c.ink(left, mid, &o, geo.plain(18.0), if n == at || *current { IVORY } else { pal.dim });
        }
        return;
    }
    c.pill((x0, geo.s(HELP.0), x1, geo.s(HELP.1)), geo.s(16.0), (WHITE, 0.055), (WHITE, 0.055));
    let name = c.fitted(&v.help_title, title, room);
    c.ink(left, geo.s(HELP.0 + 25.0), &name, title, IVORY);
    let step = 21.0 * geo.text;
    let mut y = HELP.0 + 34.0 + 0.9 * step;
    let last = HELP.1 - 12.0;
    let body = geo.plain(16.0);
    // The first note (when it takes effect) keeps a line of its own at the foot.
    let notes: Vec<(String, Rgb)> = v
        .notes
        .iter()
        .flat_map(|n| {
            let (warn, plain) = n.split_once('\t').unwrap_or((n.as_str(), ""));
            [(warn.trim().to_owned(), pal.accent), (plain.trim().to_owned(), pal.dim)]
        })
        .filter(|n| !n.0.is_empty())
        .collect();
    let kept = if notes.is_empty() { 0.0 } else { step };
    let text = c.wrap(&v.help_text, body, room);
    let fits = (((last - kept - y) / step).floor() + 1.0).max(1.0) as usize;
    for (i, l) in text.iter().take(fits).enumerate() {
        let l = if i + 1 == fits && text.len() > fits { c.fitted(&format!("{l} …"), body, room) } else { l.clone() };
        c.ink(left, geo.s(y), &l, body, pal.dim);
        y += step;
    }
    for (note, ink) in notes {
        for l in c.wrap(&note, body, room) {
            if y > last {
                return;
            }
            c.ink(left, geo.s(y), &l, body, ink);
            y += step;
        }
    }
}

/// The panel of `v` for an output `w` x `h`: its size and its pixels.
fn paint(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 || v.tabs.is_empty() {
        return None;
    }
    let geo = Geo::of(w, h, v.text);
    let (pw, ph) = (geo.s(PANEL_W).round() as u32, geo.s(PANEL_H).round() as u32);
    let mut c = Canvas::new(pw, ph, v.chinese)?;
    let pal = v.palette;
    c.glass(pal, solid(v.see), geo.s(26.0));
    let (x0, x1) = (geo.s(EDGE), geo.s(PANEL_W - EDGE));
    let left = x0 + geo.s(INSET);
    let hair = geo.s(1.0).max(1.0);

    c.ink(left, geo.s(46.0), &v.title, geo.strong(24.0), IVORY);
    draw_tabs(&mut c, geo, v);

    // The list, scrolled so that the row picked is in sight with its heading.
    let (top, bottom) = LIST;
    let mut ys: Vec<(f32, f32)> = Vec::with_capacity(v.lines.len());
    let mut y = top;
    for (i, l) in v.lines.iter().enumerate() {
        let tall = if matches!(l, Line::Heading(_)) {
            y += if i > 0 { 8.0 } else { 0.0 };
            HEADING_H
        } else {
            ROW_H
        };
        ys.push((y, y + tall));
        y += tall;
    }
    let end = y;
    let mut scroll: f32 = 0.0;
    if let Some(&(_, foot)) = ys.get(v.picked) {
        let at = v.picked;
        let first = if at > 0 && matches!(v.lines[at - 1], Line::Heading(_)) { at - 1 } else { at };
        scroll = (foot - bottom).max(0.0).min(ys[first].0 - top);
    }
    scroll = scroll.clamp(0.0, (end - bottom).max(0.0));
    let mut place = (0, 0);
    for (i, (l, &(y0, y1))) in v.lines.iter().zip(&ys).enumerate() {
        if matches!(l, Line::Row { .. }) {
            place.1 += 1;
            if i == v.picked {
                place.0 = place.1;
            }
        }
        let (y0, y1) = (y0 - scroll, y1 - scroll);
        if y0 < top - 0.5 || y1 > bottom + 0.5 {
            continue;
        }
        // A heading is not left at the foot without its first row.
        if matches!(l, Line::Heading(_)) && ys.get(i + 1).is_some_and(|&(_, next)| next - scroll > bottom + 0.5) {
            continue;
        }
        let mid = geo.s((y0 + y1) / 2.0);
        match l {
            Line::Heading(title) => {
                let font = geo.strong(14.0);
                let title = c.fitted(title, font, x1 - left);
                c.ink(left, mid + geo.s(4.0), &title, font, pal.accent);
            }
            Line::Row { label, value, values, control, dim, pending } => {
                let picked = i == v.picked;
                if picked {
                    let part = (x0, geo.s(y0 + 1.0), x1, geo.s(y1 - 1.0));
                    c.pill(part, geo.s(12.0), (pal.accent, 0.28), (pal.accent_alt, 0.12));
                    c.rim(part, geo.s(12.0), hair, pal.accent, 0.55);
                } else if !matches!(v.lines.get(i + 1), None | Some(Line::Heading(_))) && i + 1 != v.picked {
                    c.pill((left, geo.s(y1) - hair, x1 - geo.s(INSET), geo.s(y1)), 0.0, (WHITE, 0.07), (WHITE, 0.07));
                }
                if *pending {
                    let r = geo.s(3.0);
                    let x = x0 + geo.s(7.0);
                    c.pill((x - r, mid - r, x + r, mid + r), r, (pal.accent, 1.0), (pal.accent, 1.0));
                }
                let start = draw_control(&mut c, geo, pal, *control, value, values.len() > 1, mid, picked, *dim);
                let font = geo.plain(19.0);
                let label = c.fitted(label, font, start - left - geo.s(16.0));
                c.ink(left, mid, &label, font, if *dim { pal.dim } else { IVORY });
            }
        }
    }
    if place.0 > 0 {
        c.ink_right(x1 - geo.s(INSET), geo.s(46.0), &format!("{} / {}", place.0, place.1), geo.plain(16.0), pal.dim);
    }
    // More above or below: a thin bar at the panel's edge, as long as the part shown.
    if end - bottom > 0.5 {
        let shown = (bottom - top) / (end - top);
        let from = top + (bottom - top) * scroll / (end - top);
        let x = geo.s(PANEL_W - 14.0);
        c.pill((x, geo.s(from), x + geo.s(4.0), geo.s(from + (bottom - top) * shown)), geo.s(2.0), (WHITE, 0.32), (WHITE, 0.32));
    }

    draw_help(&mut c, geo, v);

    // The foot: what the menu says, and the keys.
    if let Some(note) = &v.foot_note {
        let font = geo.plain(16.0);
        let note = c.fitted(note, font, x1 - left);
        c.ink(left, geo.s(922.0), &note, font, pal.accent);
    }
    let names: [&str; 5] = if v.pad { ["Y", "X", "LB / RB", "A", "B"] } else { ["F", "SPACE", "Q / E", "ENTER", "ESC"] };
    let word = |k: char| {
        let i = v.words.buttons.iter().position(|b| b.1 == k).unwrap_or(0);
        (names["YXTAB".find(k).unwrap_or(0)], v.words.buttons[i].0.as_str())
    };
    let mut keys: Vec<(&str, &str)> = ['A', 'B', 'T', 'X', 'Y'].map(word).to_vec();
    if !v.pad {
        keys.push(("ALT + F4", &v.words.leave));
    }
    let foot = foot_lines(&mut c, geo, x1 - left, &keys);
    for (&(line, x, kw), &(key, text)) in foot.iter().zip(&keys) {
        draw_key(&mut c, geo, pal, (left + x, geo.s(947.0 + 27.0 * line as f32), kw), key, text);
    }

    // Reset the tab? Over all of it.
    if v.ask_reset {
        let whole = (geo.s(1.0), geo.s(1.0), pw as f32 - geo.s(1.0), ph as f32 - geo.s(1.0));
        c.pill(whole, geo.s(25.0), (pal.modal, 0.97), (pal.modal, 0.97));
        let mut y = 400.0;
        for l in c.wrap(&v.words.reset_title, geo.strong(32.0), x1 - left) {
            c.ink(left, geo.s(y), &l, geo.strong(32.0), IVORY);
            y += 42.0 * v.text;
        }
        for l in c.wrap(&v.words.reset_text, geo.plain(19.0), x1 - left) {
            c.ink(left, geo.s(y), &l, geo.plain(19.0), pal.dim);
            y += 27.0 * v.text;
        }
        let keys = [(names[3], v.words.yes.as_str()), (names[4], v.words.no.as_str())];
        for (&(line, x, kw), &(key, text)) in foot_lines(&mut c, geo, x1 - left, &keys).iter().zip(&keys) {
            draw_key(&mut c, geo, pal, (left + x, geo.s(y + 24.0 + 30.0 * line as f32), kw), key, text);
        }
    }
    Some((pw, ph, c.finish_glass()))
}

/// The window that asks before leaving, as it is painted.
#[derive(Clone)]
struct ExitView {
    chinese: bool,
    at: usize,
    held: f32,
    palette: Palette,
    text: f32,
    solid: f32,
}

fn paint_exit(v: &ExitView, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 {
        return None;
    }
    const ROW: f32 = 74.0;
    let geo = Geo::of(w, h, v.text);
    let wide = 600.0;
    let tall = 118.0 + ROW * EXITS.len() as f32 + 22.0;
    let (pw, ph) = (geo.s(wide).round() as u32, geo.s(tall).round() as u32);
    let mut c = Canvas::new(pw, ph, v.chinese)?;
    let pal = v.palette;
    c.glass(pal, v.solid, geo.s(26.0));
    let (x0, x1) = (geo.s(24.0), geo.s(wide - 24.0));
    let left = x0 + geo.s(INSET);
    c.ink(left, geo.s(46.0), t("look.exit.title"), geo.strong(26.0), IVORY);
    let hint = c.fitted(t("look.exit.hold"), geo.plain(17.0), x1 - left);
    c.ink(left, geo.s(82.0), &hint, geo.plain(17.0), pal.dim);
    for (i, name) in EXITS.iter().enumerate() {
        let y0 = 112.0 + ROW * i as f32;
        let part = (x0, geo.s(y0), x1, geo.s(y0 + ROW - 6.0));
        if i == v.at {
            c.pill(part, geo.s(15.0), (WHITE, 0.09), (WHITE, 0.09));
            if v.held > 0.0 {
                // As much of the row as of the time it is to be held.
                let end = part.0 + (part.2 - part.0) * v.held.clamp(0.06, 1.0);
                c.pill((part.0, part.1, end, part.3), geo.s(15.0), (pal.accent, 0.55), (pal.accent_alt, 0.55));
            }
            c.rim(part, geo.s(15.0), geo.s(1.5).max(1.0), pal.accent, 0.9);
        }
        let mid = y0 + (ROW - 6.0) / 2.0;
        draw_icon(&mut c, geo, name, (left + geo.s(13.0), geo.s(mid)), pal.accent);
        let x = left + geo.s(44.0);
        let (label, about) = (t(&format!("look.exit.{name}")).to_owned(), t(&format!("look.exit.{name}_about")).to_owned());
        let label = c.fitted(&label, geo.strong(18.0), x1 - x - geo.s(12.0));
        c.ink(x, geo.s(mid - 12.0), &label, geo.strong(18.0), IVORY);
        let about = c.fitted(&about, geo.plain(15.5), x1 - x - geo.s(12.0));
        c.ink(x, geo.s(mid + 13.0), &about, geo.plain(15.5), pal.dim);
    }
    Some((pw, ph, c.finish_glass()))
}

/// A choice's drawing around `(x, y)`: play, a turn, a house, a switch.
fn draw_icon(c: &mut Canvas, geo: Geo, name: &str, (x, y): (f32, f32), rgb: Rgb) {
    let u = geo.s(1.0);
    let t = 2.0 * u;
    let lines = |c: &mut Canvas, points: &[(f32, f32)]| {
        for p in points.windows(2) {
            c.line((x + p[0].0 * u, y + p[0].1 * u), (x + p[1].0 * u, y + p[1].1 * u), t, rgb);
        }
    };
    // Part of a circle, from one angle to another (degrees, clockwise from the right).
    let arc = |c: &mut Canvas, r: f32, from: f32, to: f32| {
        let at = |a: f32| (r * a.to_radians().cos(), r * a.to_radians().sin());
        let points: Vec<_> = (0..=24).map(|i| at(from + (to - from) * i as f32 / 24.0)).collect();
        lines(c, &points);
    };
    match name {
        "resume" => lines(c, &[(-5.0, -8.0), (8.0, 0.0), (-5.0, 8.0), (-5.0, -8.0)]),
        "restart" => {
            arc(c, 9.0, -20.0, -320.0);
            lines(c, &[(9.5, -9.0), (8.6, -3.0), (2.8, -4.4)]);
        }
        "launcher" => lines(c, &[(-10.0, -1.0), (0.0, -9.5), (10.0, -1.0), (7.0, -1.0), (7.0, 9.0), (-7.0, 9.0), (-7.0, -1.0), (-10.0, -1.0)]),
        _ => {
            arc(c, 9.0, -50.0, 230.0);
            lines(c, &[(0.0, -11.0), (0.0, -1.5)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untested_tabs() {
        assert_eq!(untested_tab("shadow_soft_shadows"), 1);
        assert_eq!(untested_tab("rt_local_shadows"), 1);
        assert_eq!(untested_tab("water_quality"), 3);
        assert_eq!(untested_tab("texture_distance_hd_models"), 2);
        assert_eq!(untested_tab("object_detail_distance"), 2);
        assert_eq!(untested_tab("lighting_quality"), 0);
    }

    #[test]
    fn controls_tab_includes_keyboard_driving_toggle() {
        let controls = LAYOUT
            .iter()
            .find(|(tab, _)| *tab == "look.tab.controls")
            .expect("controls tab");
        assert!(
            controls
                .1
                .iter()
                .any(|(_, items)| items.contains(&"*keyboard_driving"))
        );
        assert!(
            controls
                .1
                .iter()
                .any(|(_, items)| items.contains(&"*binds") && items.contains(&"*controls_profile"))
        );
    }

    #[test]
    fn every_control_bind_has_localized_label_and_about() {
        for required in [
            "map",
            "pause",
            "confirm",
            "cancel",
            "melee",
            "drive_cruise",
            "rs_up",
            "rs_left",
            "rs_down",
            "rs_right",
            "radio_wheel",
            "horn",
            "headlights",
        ] {
            assert!(
                mouse::CONTROLS.iter().any(|m| m.key == required),
                "missing control in CONTROLS: {required}"
            );
        }
        for m in mouse::CONTROLS {
            let label_key = format!("controls.bind.{}.label", m.key);
            let about_key = format!("controls.bind.{}.about", m.key);
            assert!(
                larp_core::i18n::lookup(&label_key).is_some(),
                "missing i18n key: {label_key}"
            );
            assert!(
                larp_core::i18n::lookup(&about_key).is_some(),
                "missing i18n key: {about_key}"
            );
        }
    }

    /// Test 61: a press to the side on such a row, by accident, stopped the
    /// game. It only opens the list; Enter takes the value, back leaves it.
    #[test]
    fn a_row_that_restarts_the_graphics_changes_only_when_taken() {
        let dir = std::env::temp_dir().join(format!("larp-look-resets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let opt = |def| super::super::Opt { def, wanted: None, running: None, queued: None, title: None, env: None };
        let mut s = State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: larp_game::settings::SETTINGS.iter().map(opt).collect(),
            menu: menu::Menu::default(),
            manager: None,
            live: true,
            applied: false,
        };
        let to = |s: &mut State, key: &str| {
            let o = s.opts.iter().position(|o| o.def.key == key).unwrap();
            for (n, tab) in tabs(s).iter().enumerate() {
                if let Some(at) = rows(tab).iter().position(|i| *i == Item::Opt(o)) {
                    s.menu.look.tab = n;
                    s.menu.look.row = vec![0; n + 1];
                    s.menu.look.row[n] = at;
                }
            }
            o
        };
        for key in ["water_simulation_quality", "motion_blur"] {
            let o = to(&mut s, key);
            assert!(resets(&s, &Item::Opt(o)), "{key}");
            for (act, at) in [(RIGHT, 1), (RESET, 0), (LEFT, s.opts[o].def.choices.len())] {
                act_on(&mut s, act);
                assert_eq!((s.menu.look.choosing, s.opts[o].wanted), (Some(at), None), "{key}");
                assert_eq!(view(&s).foot_note.as_deref(), Some(t("look.resets.ask")));
                act_on(&mut s, BACK);
                assert_eq!((s.menu.look.choosing, s.opts[o].wanted), (None, None), "{key}");
            }
            act_on(&mut s, RIGHT);
            act_on(&mut s, RIGHT);
            act_on(&mut s, LEFT);
            assert_eq!(s.opts[o].wanted, None);
            act_on(&mut s, CONFIRM);
            assert_eq!((s.menu.look.choosing, s.opts[o].wanted), (None, Some(0)), "{key}");
        }
        // One that does not is changed by the press itself, as before.
        let o = to(&mut s, "water_tessellation_quality");
        act_on(&mut s, RIGHT);
        assert_eq!((s.menu.look.choosing, s.opts[o].wanted), (None, Some(0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn sample(ask_reset: bool) -> View {
        let row = |label: &str, control| Line::Row {
            label: label.into(),
            value: "b".into(),
            values: vec!["a".into(), "b".into()],
            control,
            dim: false,
            pending: true,
        };
        View {
            chinese: false,
            title: "LARP SETTINGS".into(),
            tabs: (0..7).map(|i| format!("TAB NUMBER {i}")).collect(),
            tab: 5,
            lines: vec![Line::Heading("H".into()), row("one", Control::Choice), row("two", Control::Switch(true))],
            picked: 1,
            help_title: "T".into(),
            help_text: "some help text that wraps".into(),
            options: vec![("a".into(), true), ("b".into(), false)],
            choosing: None,
            notes: vec!["note\tplain".into()],
            foot_note: Some("pending".into()),
            pad: false,
            ask_reset,
            see: 20,
            text: 1.0,
            palette: PALETTE_VESPERA,
            words: Words {
                buttons: [('Y', "RESET ALL"), ('X', "RESET"), ('T', "TAB"), ('A', "SELECT"), ('B', "BACK")].map(|(k, w)| (w.to_owned(), k)),
                leave: "Restart or close".into(),
                reset_title: "RESET?".into(),
                reset_text: "text".into(),
                yes: "YES".into(),
                no: "NO".into(),
            },
        }
    }

    #[test]
    fn paints() {
        for ask in [false, true] {
            let (w, h, px) = paint(&sample(ask), 1280, 720).expect("painted");
            assert_eq!(px.len(), (w * h) as usize);
            assert!(px.iter().any(|p| p[3] == 255));
        }
        // Glass: the background as see-through as asked, nothing in the round corner, and the
        // panel leaves the greater part of the picture free.
        let (w, h, px) = paint(&sample(false), 1280, 720).unwrap();
        let ground = larp_gpu::overlay::ground(solid(20));
        assert!(px.iter().filter(|p| p[3] == ground).count() > px.len() / 3);
        assert_eq!(px[0][3], 0);
        assert!(w * 5 < 1280 * 2 && h <= 720, "{w}x{h}");
    }

    /// Every text of the panel and of the question in every size, at several screens' sizes and
    /// in every language: what does not fit is cut, and nothing panics.
    #[test]
    fn paints_the_largest_text_and_long_words() {
        let words = ["Restablecer al valor por defecto", "Restablecer todo", "Cambiar pestaña", "Seleccionar", "Volver"];
        for (w, h) in [(320, 180), (1280, 720), (1920, 1080), (3440, 1440), (1920, 1200)] {
            for text in [1.0, 1.4] {
                for pad in [false, true] {
                    let mut v = sample(false);
                    (v.text, v.pad) = (text, pad);
                    v.words.buttons = ['X', 'Y', 'T', 'A', 'B'].map(|k| (words["XYTAB".find(k).unwrap()].to_owned(), k));
                    v.help_text = "una frase larga que ocupa varias líneas ".repeat(20);
                    v.options = (0..30).map(|i| (format!("valor {i}"), i == 3)).collect();
                    for choosing in [None, Some(0), Some(29)] {
                        v.choosing = choosing;
                        assert!(paint(&v, w, h).is_some());
                    }
                }
                let v = ExitView { chinese: false, at: 1, held: 0.5, palette: PALETTE_VESPERA, text, solid: 0.6 };
                let (ew, eh, px) = paint_exit(&v, w, h).unwrap();
                assert_eq!(px.len(), (ew * eh) as usize);
                assert!(ew <= w && eh <= h);
            }
        }
    }

    #[test]
    fn letters_over_glass_leave_no_dark_rim() {
        larp_gpu::overlay::letters();
        let mut c = Canvas::new(200, 60, false).unwrap();
        c.glass(PALETTE_VESPERA, 0.3, 0.0);
        c.ink(20.0, 30.0, "Vespera", (SORA, 30, 400), WHITE);
        let ground = larp_gpu::overlay::ground(0.3);
        let px = c.finish_glass();
        let letters: Vec<_> = px.iter().filter(|p| p[3] > ground + 60 && p[3] < 200).collect();
        assert!(letters.len() > 20);
        // Half covered pixels are mostly the letters' white, not the ground's night.
        assert!(letters.iter().all(|p| p[1] > 120), "{letters:?}");
    }

    /// The panel and the question for `larp_gpu`'s `panels_over_frames`, in the folder
    /// `LARP_PANEL_PICTURES`.
    #[test]
    #[ignore = "writes pictures; run with LARP_PANEL_PICTURES"]
    fn panel_pictures() {
        let Some(dir) = std::env::var_os("LARP_PANEL_PICTURES") else { return };
        larp_core::i18n::set_language(Some(&std::env::var("LARP_LANGUAGE").unwrap_or_else(|_| "es".into())));
        larp_gpu::overlay::letters();
        let row = |label: &str, value: &str, control, pending| Line::Row {
            label: label.into(),
            value: value.into(),
            values: vec!["a".into(), value.into()],
            control,
            dim: false,
            pending,
        };
        let mut v = sample(false);
        v.title = t("look.title").to_owned();
        v.tabs = LAYOUT.iter().map(|l| t(l.0).to_owned()).chain(UNTESTED_TABS.iter().map(|k| t(k).to_owned())).collect();
        v.tab = 4;
        v.see = menu::SEE_DEFAULT;
        let choice = Control::Choice;
        v.lines = vec![
            Line::Heading(t("look.section.upscaler").to_owned()),
            row("Escalador", "NVIDIA DLSS", choice, false),
            row("Modo del escalador", "Equilibrado · 1120 × 624", choice, false),
            row("Nitidez del escalador", "Sin filtro", choice, false),
            Line::Heading(t("look.section.detail").to_owned()),
            row("Antialiasing temporal", "", Control::Switch(true), false),
            row("Detalle de texturas", "1 nivel menos", choice, true),
            row("Generación de fotogramas", "2×", choice, false),
            row("Desenfoque de movimiento", "", Control::Switch(false), false),
        ];
        v.picked = 2;
        v.help_title = "Modo del escalador".into();
        v.help_text = "A qué tamaño dibuja el juego antes de que el escalador reconstruya la imagen. Con el panel a un lado, ves el cambio al momento.".into();
        v.notes = vec!["Se aplica al momento.\tEn uso: Equilibrado".into()];
        v.foot_note = Some(t("look.pending_restart").to_owned());
        v.options = ["Por defecto", "Calidad · 1280 × 720", "Equilibrado · 1120 × 624", "Rendimiento · 960 × 544"].iter().enumerate().map(|(i, o)| ((*o).to_owned(), i == 2)).collect();
        v.words.buttons = [("reset_all", 'Y'), ("reset_default", 'X'), ("switch_tab", 'T'), ("select", 'A'), ("back", 'B')]
            .map(|(k, c)| (t(&format!("look.foot.{k}")).to_owned(), c));
        v.words.leave = t("look.exit.title").to_owned();
        let write = |name: &str, (w, h, px): (u32, u32, Vec<[u8; 4]>), right: bool, ground: u8| {
            let x = if right { 1920 - w - 28 } else { (1920 - w) / 2 };
            let mut out: Vec<u8> = [w, h, x, (1080 - h) / 2, u32::from(ground)].iter().flat_map(|v| v.to_le_bytes()).collect();
            out.extend(px.iter().flatten());
            std::fs::write(std::path::Path::new(&dir).join(name), out).unwrap();
        };
        let ground = larp_gpu::overlay::ground(solid(v.see));
        let start = std::time::Instant::now();
        let made = paint(&v, 1920, 1080).unwrap();
        println!("f10 painted in {:?}", start.elapsed());
        let start = std::time::Instant::now();
        for _ in 0..20 {
            paint(&v, 1920, 1080).unwrap();
        }
        println!("f10 painted again in {:?}", start.elapsed() / 20);
        write("f10.panel", made, true, ground);
        v.choosing = Some(3);
        v.foot_note = Some(t("look.resets.ask").to_owned());
        write("f10-lista.panel", paint(&v, 1920, 1080).unwrap(), true, ground);
        let e = ExitView { chinese: larp_core::i18n::language().starts_with("zh"), at: 1, held: 0.45, palette: PALETTE_VESPERA, text: 1.0, solid: solid(v.see) + 0.12 };
        let start = std::time::Instant::now();
        let made = paint_exit(&e, 1920, 1080).unwrap();
        println!("question painted in {:?}", start.elapsed());
        write("salida.panel", made, false, larp_gpu::overlay::ground(e.solid));
    }
}
