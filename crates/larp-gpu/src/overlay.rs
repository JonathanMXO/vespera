//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`larp_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads.

mod blend;
mod font;
pub mod perf;
mod painted;
pub mod panels;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter { parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8 },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// The columns kept clear between a row's left text and a value held
/// against its right edge, by [`Panel::fit`].
const FIT_GAP: u16 = 2;

impl Panel {
    /// Widens the panel to what its rows need, at least `least` columns, and
    /// moves every span held against the right edge (its last column the
    /// edge's) out with it. A row needs a span that ends past the edge, and
    /// a value at the edge [`FIT_GAP`] columns clear of the text before it.
    /// The panels lay their values against a width their English labels fit
    /// in; translated labels run longer ("não nomeada por nenhum pool" is 27
    /// columns of a 30-column panel), and a fixed width drew them under their
    /// values. A head row's first span takes two columns a character.
    pub fn fit(mut self, least: u16) -> Self {
        let edge = self.columns;
        let width = |row: &Row, i: usize| {
            let big = if row.band == Band::Head && i == 0 { 2 } else { 1 };
            larp_core::i18n::display_width(&row.spans[i].text) as u16 * big
        };
        let mut wanted = edge.max(least);
        for row in &self.rows {
            if matches!(row.band, Band::Bars(_) | Band::Meter { .. } | Band::Rule) {
                continue;
            }
            let mut spans: Vec<(u16, u16)> =
                (0..row.spans.len()).map(|i| (row.spans[i].column, row.spans[i].column + width(row, i))).collect();
            spans.sort_unstable();
            let mut reach = 0u16;
            for (start, end) in spans {
                if end == edge && start > 0 && reach > 0 {
                    // Moved out by what it lacks, it ends that far past the edge.
                    wanted = wanted.max(edge + (reach + FIT_GAP).saturating_sub(start));
                } else {
                    wanted = wanted.max(end);
                }
                reach = reach.max(end);
            }
        }
        let moved = wanted - edge;
        if moved > 0 {
            for row in &mut self.rows {
                for i in 0..row.spans.len() {
                    if row.spans[i].column + width(row, i) == edge && row.spans[i].column > 0 {
                        row.spans[i].column += moved;
                    }
                }
            }
        }
        self.columns = wanted;
        self
    }
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]), the middle of its top ([`show_at_top`]) and the
/// whole output under all of them (the wait screen, [`show_wait`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
    Screenshot = 3,
    Backdrop = 4,
}

/// The places in the order they are drawn: the backdrop first, under the rest.
const PLACES: [Place; 5] = [Place::Backdrop, Place::Middle, Place::Corner, Place::Top, Place::Screenshot];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Content)>>,
}

/// Paints a picture for an output `width` x `height`: its size and its
/// pixels (RGBA in display values, rows top to bottom; the alpha is how
/// solid each pixel is over the frame), or none if it does not fit.
pub type Painter = std::sync::Arc<dyn Fn(u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)> + Send + Sync>;

/// What a place shows: a panel of text, or a picture painted by its owner.
#[derive(Clone)]
enum Content {
    Panel(Panel),
    Painted(Painter, Glass),
}

/// How a painted picture lies over the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Glass {
    /// The alpha of the picture's background: the frame under it shows through softened, and what
    /// is less solid is the picture's edge. 0: blended over the frame as it is.
    pub ground: u8,
    /// Against the right edge, so that the middle of the frame stays in sight; else in the middle.
    pub right: bool,
}

/// The alpha of a background `solid` (0 to 1): at least a trace, which keeps it glass.
pub fn ground(solid: f32) -> u8 {
    (solid * 255.0).round().clamp(1.0, 255.0) as u8
}

/// Sora in one weight, Vespera's letters (SIL Open Font License 1.1, `assets/fonts`).
static SORA: &[u8] = include_bytes!("../../../assets/fonts/VesperaSora.ttf");
/// The name Windows knows it by once [`letters`] ran.
pub const SORA_FACE: &str = "Vespera Sora";

/// Whether Sora writes all of `text`: it has the Latin letters and their marks, not the Cyrillic
/// or Chinese ones, which Windows would give as empty boxes. Such a text is for Segoe UI.
pub fn has_letters(text: &str) -> bool {
    text.chars().all(|c| match c {
        '\u{124}' | '\u{125}' | '\u{132}' | '\u{133}' | '\u{138}' | '\u{13f}' | '\u{140}' | '\u{149}' => false,
        '\0'..='\u{17e}' | '–' | '—' | '‘'..='‚' | '“'..='„' | '†'..='•' | '…' | '€' | '™' | '−' => true,
        _ => false,
    })
}

/// Makes Sora known to this process alone (nothing is installed); once.
pub fn letters() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        let mut fonts = 0u32;
        // SAFETY: the font's bytes, which live as long as the process, and their length.
        let handle = unsafe {
            windows_sys::Win32::Graphics::Gdi::AddFontMemResourceEx(
                SORA.as_ptr().cast(),
                SORA.len() as u32,
                std::ptr::null(),
                &mut fonts,
            )
        };
        if handle.is_null() || fonts == 0 {
            tracing::warn!("overlay: the panels' own letters could not be loaded, Windows' are used");
        }
    });
}

static SLOTS: [Slot; PLACES.len()] = [const { Slot { shown: AtomicBool::new(false), panel: Mutex::new(None) } }; PLACES.len()];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) {
    put_content(place, Content::Panel(panel));
}

fn put_content(place: Place, panel: Content) {
    let slot = &SLOTS[place as usize];
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    *slot.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel));
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    slot.shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)), Ordering::Release);
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

/// Shows in the middle, from the next present on, the picture `painter`
/// paints for the output (called again on each show and output change).
pub fn show_painted(painter: Painter, glass: Glass) {
    put_content(Place::Middle, Content::Painted(painter, glass));
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// What the title waits for on its first screen while it is held there
/// (`crate::pipeline` `HOLD`): the pipelines made or loaded so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wait {
    pub made: u64,
    pub of: u64,
    /// Read from the cache rather than made anew.
    pub loading_cache: bool,
    /// Initial preparation of this batch, with no prior use observed.
    /// False without loading_cache indicates a rebuild.
    pub first_run: bool,
    pub minutes_left: Option<u64>,
    /// Elapsed since the first picture. Never used to infer progress.
    pub ms: u64,
}

impl Wait {
    /// A changing total may briefly be inconsistent. Never announce
    /// completion by rounding up, saturating a product or assuming a total.
    pub fn percent(&self) -> Option<u64> {
        (self.of > 0 && self.made <= self.of)
            .then(|| (100 * u128::from(self.made) / u128::from(self.of)) as u64)
    }
}

pub const WAIT_TIP_MS: u64 = 9_000;
pub const WAIT_MOTION_MS: u64 = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitStyle {
    pub contrast: bool,
    pub solid: bool,
    pub motion: bool,
}

static WAIT_STYLE: std::sync::OnceLock<fn() -> Option<WaitStyle>> = std::sync::OnceLock::new();

/// The native painter can also tell the progress thread the title is exiting.
pub fn set_wait_style(style: fn() -> Option<WaitStyle>) {
    let _ = WAIT_STYLE.set(style);
}

pub(crate) fn wait_style() -> Option<WaitStyle> {
    match WAIT_STYLE.get() {
        Some(style) => style(),
        None => Some(WaitStyle { contrast: false, solid: true, motion: false }),
    }
}

pub fn wait_dpi() -> (u32, u32) {
    crate::host::shown_dpi().unwrap_or((96, 0))
}

/// Paints the wait screen for an output `width` x `height` (as a [`Painter`]).
pub type WaitPainter = fn(&Wait, u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)>;

static WAIT_PAINTER: std::sync::OnceLock<WaitPainter> = std::sync::OnceLock::new();
static WAIT_RELEASE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// The painter of the wait screen (the settings' look, `larp_hle`); without
/// one, the progress shows as the panel at the top.
pub fn set_wait_painter(painter: WaitPainter) {
    let _ = WAIT_PAINTER.set(painter);
}

/// What lets go of what the wait screen's painter keeps between its
/// pictures (one static background), called when the wait ends.
pub fn set_wait_release(release: fn()) {
    let _ = WAIT_RELEASE.set(release);
}

/// Shows the wait screen over the whole output, under every panel, from the
/// next present on; false without a painter.
pub(crate) fn show_wait(wait: Wait) -> bool {
    let Some(&paint) = WAIT_PAINTER.get() else { return false };
    put_content(Place::Backdrop, Content::Painted(std::sync::Arc::new(move |w, h| {
        paint(&wait, w, h).or_else(|| wait_reserve(wait, w, h))
    }), Glass::default()));
    true
}

/// A failed allocation or drawing surface can occur after registration.
fn wait_reserve(wait: Wait, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let key = match wait.percent() {
        Some(100) => "wait.finishing",
        _ if wait.loading_cache => "wait.loading",
        _ => "wait.preparing",
    };
    let count = match wait.percent() {
        Some(pct) => format!("{} / {}  {pct} %", wait.made, wait.of),
        None if wait.made > 0 => wait.made.to_string(),
        None => "…".to_owned(),
    };
    let line = |text, tone| Row { band: Band::Plain, spans: vec![Span { column: 0, text, tone }] };
    let panel = Panel {
        columns: 1,
        rows: vec![line(larp_core::i18n::text(key).to_owned(), Tone::Text), line(count, Tone::Value)],
    }.fit(1);
    let s = scale(&panel, w, h);
    if s == 0 { return None; }
    let p = raster(&panel, Look::menu(s));
    Some((p.width, p.height, p.pixels.into_iter().map(|[r, g, b]| [r, g, b, 255]).collect()))
}

/// [`has_letters`] promises only what the font file has, in every language's texts.
#[test]
fn sora_has_every_letter_promised() {
    use windows_sys::Win32::Graphics::Gdi::*;
    letters();
    assert!(has_letters("Przygotowywanie · Şağ ı: 100 % − 2×"));
    assert!(!has_letters("Загрузка") && !has_letters("正在准备") && !has_letters("a → b"));
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../locales");
    let mut all = std::collections::BTreeSet::new();
    for file in std::fs::read_dir(folder).unwrap().flatten() {
        all.extend(std::fs::read_to_string(file.path()).unwrap().chars().filter(|c| !c.is_control()));
    }
    let promised: Vec<u16> = all.iter().filter(|c| has_letters(&c.to_string())).map(|&c| c as u16).collect();
    assert!(promised.len() > 100);
    let name: Vec<u16> = SORA_FACE.encode_utf16().chain([0]).collect();
    let mut glyphs = vec![0u16; promised.len()];
    // SAFETY: a DC and a font of our own, both let go of; the buffers and their length.
    let n = unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let font = CreateFontW(-32, 0, 0, 0, 400, 0, 0, 0, u32::from(DEFAULT_CHARSET), 0, 0, 0, 0, name.as_ptr());
        let old = SelectObject(dc, font);
        let n = GetGlyphIndicesW(dc, promised.as_ptr(), promised.len() as i32, glyphs.as_mut_ptr(), GGI_MARK_NONEXISTING_GLYPHS);
        SelectObject(dc, old);
        DeleteObject(font);
        DeleteDC(dc);
        n
    };
    assert_eq!(n as usize, promised.len());
    let missing: Vec<_> = promised.iter().zip(&glyphs).filter(|(_, g)| **g == 0xFFFF).map(|(c, _)| char::from_u32(u32::from(*c))).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn wait_reserve_is_opaque_and_bounded_even_without_a_total() {
    for (made, of) in [(3, 0), (2, 2), (5, 3), (4, 8)] {
        let wait = Wait { made, of, ..Wait::default() };
        assert!(wait_reserve(wait, 1, 1).is_none());
        let (w, h, pixels) = wait_reserve(wait, 1280, 720).unwrap();
        assert!(w <= 1280 && h <= 720 && pixels.len() == (w * h) as usize);
        assert!(pixels.iter().all(|p| p[3] == 255));
    }
}

/// Whether the wait screen shows: its painter keeps what it paints once only
/// while it does, so that a picture painted as it hides is not kept.
pub fn wait_shown() -> bool {
    SLOTS[Place::Backdrop as usize].shown.load(Ordering::Acquire)
}

/// Shows no wait screen from the next present on, and lets go of what its
/// painter keeps: the screen is not painted again, and its picture is
/// dropped with the slot's.
pub(crate) fn hide_wait() {
    take_away(Place::Backdrop);
    *SLOTS[Place::Backdrop as usize].panel.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // No slot or painter lock held while a concurrent recording finishes.
    copy::release_wait();
    if let Some(release) = WAIT_RELEASE.get() {
        release();
    }
}

/// Shows in the corner, from the next present on, the picture `painter` paints.
pub(crate) fn show_painted_in_corner(painter: Painter, ground: u8) {
    put_content(Place::Corner, Content::Painted(painter, Glass { ground, right: false }));
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

static STARTUP_READY: AtomicBool = AtomicBool::new(false);

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    STARTUP_READY.store(false, Ordering::Release);
    put(Place::Top, panel);
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    STARTUP_READY.store(false, Ordering::Release);
    take_away(Place::Top);
}

/// Shows the Vespera startup-ready banner over the title's blank initial
/// screen (IIS) as soon as pipeline compilation finishes and input unlocks.
pub fn show_startup_ready() {
    let title = larp_core::i18n::text("overlay.ready_title").to_owned();
    let hint = larp_core::i18n::text("overlay.ready_hint").to_owned();
    let cols = (larp_core::i18n::display_width(&title).max(larp_core::i18n::display_width(&hint)) as u16).max(40);
    let panel = Panel {
        columns: cols,
        rows: vec![
            Row { band: Band::Title, spans: vec![Span { column: 0, text: title, tone: Tone::Value }] },
            Row { band: Band::Plain, spans: vec![Span { column: 0, text: hint, tone: Tone::Dim }] },
        ],
    };
    STARTUP_READY.store(true, Ordering::Release);
    put(Place::Top, panel);
}

/// Whether the startup-ready IIS banner is currently active.
pub fn startup_ready_shown() -> bool {
    STARTUP_READY.load(Ordering::Acquire)
}

/// Hides the startup-ready banner if it is showing, without disturbing a
/// later pipeline-compilation progress bar.
pub fn dismiss_startup_ready() {
    if STARTUP_READY.swap(false, Ordering::AcqRel) {
        take_away(Place::Top);
    }
}

#[derive(Default)]
struct ScreenshotNotice {
    until: Option<std::time::Instant>,
}

impl ScreenshotNotice {
    const TTL_MS: u64 = 1200;

    fn restart(&mut self, now: std::time::Instant) {
        self.restart_for(now, Self::TTL_MS);
    }

    fn restart_for(&mut self, now: std::time::Instant, ms: u64) {
        self.until = Some(now + std::time::Duration::from_millis(ms));
    }

    fn active(&self, now: std::time::Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }
}

static SCREENSHOT_NOTICE: Mutex<ScreenshotNotice> = Mutex::new(ScreenshotNotice { until: None });

/// Publish only after the PNG writer has closed the completed file.
pub(crate) fn screenshot_saved(filename: &str) {
    let label = if larp_core::i18n::language() == "es" { "[F12] Captura" } else { "[F12] Saved" };
    let text = format!("{label} · {filename}");
    let panel = Panel {
        columns: larp_core::i18n::display_width(&text) as u16,
        rows: vec![Row { band: Band::Plain, spans: vec![Span { column: 0, text, tone: Tone::Value }] }],
    };
    // Serialize publication with expiry so an old timeout cannot hide a new confirmation.
    let mut notice = SCREENSHOT_NOTICE.lock().unwrap_or_else(|e| e.into_inner());
    notice.restart(std::time::Instant::now());
    put(Place::Screenshot, panel);
}

/// A word for the player in the screenshot notice's place (top right) for
/// `ms`, then gone; like that notice, never in a screenshot. The first line
/// stands out, the others are dim. A later notice or screenshot takes its
/// place.
pub(crate) fn notice(lines: &[String], ms: u64) {
    let columns = lines.iter().map(|l| larp_core::i18n::display_width(l) as u16).max().unwrap_or(0);
    let rows = lines
        .iter()
        .enumerate()
        .map(|(i, text)| Row {
            band: Band::Plain,
            spans: vec![Span { column: 0, text: text.clone(), tone: if i == 0 { Tone::Value } else { Tone::Dim } }],
        })
        .collect();
    let mut notice = SCREENSHOT_NOTICE.lock().unwrap_or_else(|e| e.into_inner());
    notice.restart_for(std::time::Instant::now(), ms);
    put(Place::Screenshot, Panel { columns, rows });
}

fn visible_on(place: Place, screenshot_frame: bool) -> bool {
    if !SLOTS[place as usize].shown.load(Ordering::Acquire) {
        return false;
    }
    if place != Place::Screenshot {
        return true;
    }
    let notice = SCREENSHOT_NOTICE.lock().unwrap_or_else(|e| e.into_inner());
    if notice.active(std::time::Instant::now()) {
        return !screenshot_frame;
    }
    take_away(place);
    false
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
}

impl Look {
    /// The settings menu's, at a whole scale.
    fn menu(scale: u32) -> Look {
        Look { scale: scale as f32, margin: MARGIN, row: ROW_H, border: true }
    }

    /// The corner panel's: compact and closer set, with no line around it.
    fn corner(scale: f32) -> Look {
        Look { scale, margin: 8, row: 19, border: false }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

const BACKGROUND: [u8; 3] = [10, 9, 14];
const BORDER: [u8; 3] = [190, 58, 142];
const TITLE_BAND: [u8; 3] = [20, 14, 30];
const SELECTED_BAND: [u8; 3] = [56, 22, 68];
const RULE: [u8; 3] = [54, 38, 76];
const MARK: [u8; 3] = [248, 242, 252];

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => [248, 242, 252],
        Tone::Text => [224, 218, 234],
        Tone::Dim => [156, 138, 174],
        Tone::Value => [255, 118, 194],
        Tone::Fixed => [255, 184, 96],
        Tone::Now => [164, 230, 178],
        Tone::Later => [198, 128, 255],
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Plain | Band::Selected => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) { 1 } else { look.margin }
}

/// The panel's size in pixels before scaling.
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look) + look.margin + panel.rows.iter().map(|r| row_height(&r.band, look)).sum::<u32>();
    (width, height)
}

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 3]>,
    /// A painted picture's own pixels with their alpha: blended over the
    /// frame where the pass for it can be made (`blend`).
    pub(crate) rgba: Option<Vec<[u8; 4]>>,
    glass: Glass,
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![BACKGROUND; (width * height) as usize];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, BORDER);
        fill(0, height - one, width, height, BORDER);
        fill(0, 0, one, height, BORDER);
        fill(width - one, 0, width, height, BORDER);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, TITLE_BAND),
            Band::Selected => fill(px(look.margin / 2), y0, width - px(look.margin / 2), y1, SELECTED_BAND),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(px(look.margin), line, width - px(look.margin), line + one, RULE);
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, RULE);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, RULE);
                let along = |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, MARK);
                }
                y += rh;
                continue;
            }
            Band::Plain | Band::Head => {}
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            texts.push((u32::from(span.column), at, big, span.text.as_str(), tone(span.tone)));
        }
        y += rh;
    }
    let is_zh_tw = larp_core::i18n::language() == "zh-TW";
    for (column, top, big, text, colour) in texts {
        let mut col = column;
        for c in text.chars() {
            let cw = larp_core::i18n::char_width(c) as u32 * big;
            if col + cw > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                col += cw;
                continue;
            }
            if c.is_ascii() {
                let glyph = font::glyph(c);
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + glyph[0].len() as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                for y in y0..y1 {
                    let (v0, v1) = ((y - y0) as f32 / k, (y + 1 - y0) as f32 / k);
                    for x in x0..x1 {
                        let (u0, u1) = ((x - x0) as f32 / k, (x + 1 - x0) as f32 / k);
                        let mut cover = 0.0f32;
                        for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                            let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                            for gx in (u0 as usize)..glyph[gy].len().min(u1.ceil() as usize) {
                                if glyph[gy][gx] {
                                    cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                                }
                            }
                        }
                        let cover = (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0);
                        if cover > 0.0 {
                            let at = (y * width + x) as usize;
                            let under = pixels[at];
                            pixels[at] = std::array::from_fn(|n| {
                                (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round() as u8
                            });
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(c, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                let cover = f32::from(alpha) / 255.0;
                                let at = (y * width + x) as usize;
                                let under = pixels[at];
                                pixels[at] = std::array::from_fn(|n| {
                                    (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round()
                                        as u8
                                });
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    Picture {
        width,
        height,
        pixels,
        rgba: None,
        glass: Glass::default(),
    }
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [half(linear(r)), half(linear(g)), half(linear(b)), half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    place: Place,
    drawn: u64,
    output: (u32, u32),
    squeeze_by: (f32, f32),
    draw: impl FnOnce(&Panel) -> Option<(Picture, u32)>,
) -> Option<(u64, Picture, u32)> {
    let (number, panel) = {
        let panel = SLOTS[place as usize].panel.lock().unwrap_or_else(|e| e.into_inner());
        let (number, panel) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, panel.clone())
    };
    match panel {
        Content::Panel(panel) => {
            let (picture, inset) = draw(&panel)?;
            Some((number, picture, inset))
        }
        Content::Painted(paint, glass) => {
            let (width, height, pixels) = paint(output.0, output.1)?;
            if width == 0 || height == 0 || pixels.len() != (width * height) as usize {
                return None;
            }
            let rgb = pixels.iter().map(|&[r, g, b, _]| [r, g, b]).collect();
            let picture = Picture { width, height, pixels: rgb, rgba: Some(pixels), glass };
            Some((number, squeeze(picture, squeeze_by.0, squeeze_by.1), 0))
        }
    }
}

/// `picture` made `fx` as wide and `fy` as high, each pixel the mean of what it covers:
/// the window stretches the swap chain's buffer to another shape (a monitor wider than
/// 16:9), and the title's picture is drawn narrower to make up for it
/// (`planes::aspect_viewport`); so is a panel, or the window would stretch it.
fn squeeze(picture: Picture, fx: f32, fy: f32) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let nw = ((w as f32 * fx).round() as usize).clamp(1, w.max(1));
    let nh = ((h as f32 * fy).round() as usize).clamp(1, h.max(1));
    if nw == w && nh == h {
        return picture;
    }
    // Each of `to` taking the mean of the `from` it covers, along one axis.
    fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
        let step = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
                (a.floor() as usize..(b.ceil() as usize).min(from))
                    .map(|j| (j, ((j + 1) as f32).min(b) - (j as f32).max(a)))
                    .filter(|&(_, wt)| wt > 0.0)
                    .map(|(j, wt)| (j, wt / step))
                    .collect()
            })
            .collect()
    }
    // The pixels of `N` channels, `w` x `h`, made `nw` x `nh`.
    fn resample<const N: usize>(from: &[[u8; N]], (w, h): (usize, usize), (nw, nh): (usize, usize)) -> Vec<[u8; N]> {
        let (wx, wy) = (weights(w, nw), weights(h, nh));
        let mut across = vec![[0f32; N]; nw * h];
        for y in 0..h {
            for (x, taps) in wx.iter().enumerate() {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = from[y * w + j];
                    for n in 0..N {
                        sum[n] += f32::from(p[n]) * wt;
                    }
                }
                across[y * nw + x] = sum;
            }
        }
        let mut pixels = vec![[0u8; N]; nw * nh];
        for (y, taps) in wy.iter().enumerate() {
            for x in 0..nw {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = across[j * nw + x];
                    for n in 0..N {
                        sum[n] += p[n] * wt;
                    }
                }
                pixels[y * nw + x] = sum.map(|v| v.round().clamp(0.0, 255.0) as u8);
            }
        }
        pixels
    }
    let rgba = picture.rgba.as_deref().map(|p| resample(p, (w, h), (nw, nh)));
    let pixels = match &rgba {
        Some(rgba) => rgba.iter().map(|&[r, g, b, _]| [r, g, b]).collect(),
        None => resample(&picture.pixels, (w, h), (nw, nh)),
    };
    Picture { width: nw as u32, height: nh as u32, pixels, rgba, glass: picture.glass }
}

/// How much narrower (or lower) a panel is drawn on an output `width` x `height`, so that
/// the window's stretch gives it back its shape, in 4096ths: `(4096, 4096)` when the
/// window has the buffer's shape.
fn squeeze_of(width: u32, height: u32) -> (u32, u32) {
    match crate::planes::aspect_viewport([width, height]) {
        Some(vp) if width > 0 && height > 0 => (
            ((vp.Width / width as f32) * 4096.0).round().clamp(256.0, 4096.0) as u32,
            ((vp.Height / height as f32) * 4096.0).round().clamp(256.0, 4096.0) as u32,
        ),
        _ => (4096, 4096),
    }
}

pub(crate) use copy::{record, record_present};

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::blend::{Behind, Shown};
    use super::{Glass, Look, PLACES, Panel, Place, Texel, encode, picture, raster, scale, size, squeeze, squeeze_of};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it.
    struct Drawn {
        output: (u32, u32, i32, (u32, u32)),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// The buffer holds RGBA blended over the frame, not a texture copied.
        blend: bool,
        glass: Glass,
        /// What the frame under glass goes through, for the title's own presents and for frame
        /// generation's (which run on lists of their own).
        behind: [Behind; 2],
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 12;

    /// The scale the corner's panel is drawn at: compact and legible relative to
    /// the monitor's DPI and window stretch. At 96 DPI it is 5/8 (125 % DPI -> 3/4
    /// on 1080p), keeping the detailed F9 panel unobtrusive while staying sharp.
    /// Quantized in eighths so edges align identically across refreshes.
    fn corner_scale(back_height: u32) -> f32 {
        const AT_96_DPI: f32 = 0.625;
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, back_height));
        let stretch = if client_height > 0 { back_height as f32 / client_height as f32 } else { 1.0 };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; PLACES.len()] = [const { Mutex::new(None) }; PLACES.len()];

    /// Retire only the slot's own reference. Recorded lists keep theirs.
    pub(super) fn release_wait() {
        let old = DRAWN[Place::Backdrop as usize].lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(old);
    }

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`), drawing
    /// a panel first if it changed. Returns the buffers copied from, which
    /// the caller keeps until the list has run; `None` if nothing was
    /// recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        record_on(host, list, back, format, (width, height), false, 1)
    }

    pub(crate) fn record_present(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        screenshot_frame: bool,
    ) -> Option<Vec<ID3D12Resource>> {
        record_on(host, list, back, format, (width, height), screenshot_frame, 0)
    }

    fn record_on(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        screenshot_frame: bool,
        path: usize,
    ) -> Option<Vec<ID3D12Resource>> {
        let texel = texel(format)?;
        let buffers: Vec<ID3D12Resource> = PLACES
            .iter()
            .filter(|&&place| super::visible_on(place, screenshot_frame))
            .filter_map(|&place| record_one(host, list, back, format, texel, width, height, place, path))
            .flatten()
            .collect();
        (!buffers.is_empty()).then_some(buffers)
    }

    /// [`record`] for the panel at `place`.
    #[allow(clippy::too_many_arguments)]
    fn record_one(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
        path: usize,
    ) -> Option<Vec<ID3D12Resource>> {
        let mut drawn = DRAWN[place as usize].lock().unwrap_or_else(|e| e.into_inner());
        let sq = squeeze_of(width, height);
        let output = (width, height, format.0, sq);
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn { output, buffer: None, number: 0, inset: 0, blend: false, glass: Glass::default(), behind: Default::default() });
        let (fx, fy) = (sq.0 as f32 / 4096.0, sq.1 as f32 / 4096.0);
        let draw = |panel: &Panel| {
            let (picture, inset) = match place {
                Place::Middle | Place::Backdrop => {
                    let s = scale(panel, width, height);
                    (s > 0).then_some(())?;
                    (raster(panel, Look::menu(s)), 0)
                }
                Place::Top => {
                    let mut look = Look::corner(corner_scale(height));
                    look.margin = 10;
                    look.border = true;
                    let (w, h) = size(panel, &look);
                    (look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height).then_some(())?;
                    (raster(panel, look), look.px(CORNER_INSET))
                }
                Place::Corner | Place::Screenshot => {
                    let look = Look::corner(corner_scale(height));
                    let (w, h) = size(panel, &look);
                    (look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height).then_some(())?;
                    (raster(panel, look), look.px(CORNER_INSET))
                }
            };
            Some((squeeze(picture, fx, fy), inset))
        };
        if let Some((number, picture, inset)) = picture(place, d.number, (width, height), (fx, fy), draw) {
            if let Some(rgba) = picture.rgba.as_ref().filter(|_| super::blend::ready(host, format)) {
                let pitch = u64::from(picture.width) * 4;
                let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
                // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
                unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr().cast::<u8>(), data, rgba.len() * 4) };
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                d.buffer = Some((resource, footprint));
                d.number = number;
                d.inset = 0;
                d.blend = true;
                d.glass = picture.glass;
                return blended(host, list, back, format, (width, height), d, place, path);
            }
            d.blend = false;
            let pitch = (picture.width as u64 * texel.bytes() as u64)
                .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
            let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: picture.width,
                    Height: picture.height,
                    Depth: 1,
                    RowPitch: pitch as u32,
                },
            };
            // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
            // picture's rows, and nothing reads it yet.
            unsafe { encode(&picture, texel, data, pitch as usize) };
            d.buffer = Some((resource, footprint));
            d.number = number;
            d.inset = inset;
        }
        if d.blend {
            return blended(host, list, back, format, (width, height), d, place, path);
        }
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let inset = d.inset;
        if f.Width + inset > width || f.Height + inset > height {
            return None;
        }
        let (x, y) = match place {
            Place::Middle | Place::Backdrop => ((width - f.Width) / 2, (height - f.Height) / 2),
            Place::Corner => super::panels::place((f.Width, f.Height), (width, height), inset),
            Place::Top => ((width - f.Width) / 2, inset),
            Place::Screenshot => (width - f.Width - inset, inset),
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list; the back buffer is a copy destination and
        // holds the footprint at (x, y); the caller keeps the buffer until
        // the list has run.
        unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
        Some(vec![buffer.clone()])
    }

    /// The painted picture in `d`, blended over its place in the output.
    #[allow(clippy::too_many_arguments)]
    fn blended(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        d: &mut Drawn,
        place: Place,
        path: usize,
    ) -> Option<Vec<ID3D12Resource>> {
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        if f.Width > width || f.Height > height {
            return None;
        }
        let at = match place {
            Place::Corner => super::panels::place((f.Width, f.Height), (width, height), (14 * height).div_ceil(941)),
            _ if d.glass.right => (
                (width - f.Width).saturating_sub((28 * height).div_ceil(1080)),
                (height - f.Height) / 2,
            ),
            _ => ((width - f.Width) / 2, (height - f.Height) / 2),
        };
        let shown = Shown {
            format,
            output: (width, height),
            picture: buffer,
            pitch: f.RowPitch,
            at,
            size: (f.Width, f.Height),
            ground: d.glass.ground,
        };
        let mut used = super::blend::draw(host, list, back, shown, &mut d.behind[path])?;
        used.push(buffer.clone());
        Some(used)
    }

}

#[cfg(test)]
mod tests {
    use super::{Band, Panel, Row, Span, Tone};

    #[test]
    fn screenshot_notice_expires_and_a_new_save_renews_it() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut notice = super::ScreenshotNotice::default();
        assert!(!notice.active(start));
        notice.restart(start);
        assert!(notice.active(at(1199)));
        assert!(!notice.active(at(1200)));
        notice.restart(at(1000));
        assert!(notice.active(at(2199)));
        assert!(!notice.active(at(2200)));
    }

    #[test]
    fn screenshot_notice_is_visible_only_on_display_frames() {
        super::screenshot_saved("vespera-test.png");
        assert!(!super::visible_on(super::Place::Screenshot, true));
        assert!(super::visible_on(super::Place::Screenshot, false));
        super::take_away(super::Place::Screenshot);
    }

    #[test]
    fn startup_ready_banner_shows_and_dismisses_cleanly() {
        super::show_startup_ready();
        assert!(super::startup_ready_shown());
        assert!(super::visible_on(super::Place::Top, false));
        super::dismiss_startup_ready();
        assert!(!super::startup_ready_shown());
        assert!(!super::visible_on(super::Place::Top, false));
        // Dismissing when a pipeline progress bar occupies Top must not hide the progress bar.
        super::show_at_top(Panel { columns: 10, rows: vec![row(&[(0, "busy")])] });
        super::dismiss_startup_ready();
        assert!(super::visible_on(super::Place::Top, false));
        super::hide_top();
    }

    fn row(spans: &[(u16, &str)]) -> Row {
        Row {
            band: Band::Plain,
            spans: spans.iter().map(|&(column, text)| Span { column, text: text.into(), tone: Tone::Text }).collect(),
        }
    }

    fn columns(row: &Row) -> Vec<u16> {
        row.spans.iter().map(|s| s.column).collect()
    }

    #[test]
    fn a_panel_whose_labels_fit_keeps_its_width() {
        let panel = Panel { columns: 30, rows: vec![row(&[(0, "named by no pool"), (24, "504 MB")])] }.fit(0);
        assert_eq!(panel.columns, 30);
        assert_eq!(columns(&panel.rows[0]), [0, 24]);
    }

    #[test]
    fn a_long_label_widens_the_panel_and_moves_its_value_out() {
        let panel = Panel {
            columns: 30,
            rows: vec![row(&[(0, "não nomeada por nenhum pool"), (24, "504 MB")]), row(&[(0, "RAM"), (24, "6.3 GB")])],
        }
        .fit(0);
        // 27 columns of label, two clear, six of value.
        assert_eq!(panel.columns, 35);
        assert_eq!(columns(&panel.rows[0]), [0, 29]);
        assert_eq!(columns(&panel.rows[1]), [0, 29]);
    }

    #[test]
    fn a_title_past_the_edge_widens_the_panel() {
        let panel = Panel { columns: 40, rows: vec![row(&[(0, "Carregando cache de pipelines"), (27, "46016 / 84251")])] }
            .fit(0);
        assert_eq!(panel.columns, 44);
        assert_eq!(columns(&panel.rows[0]), [0, 31]);
    }

    #[test]
    fn the_width_does_not_fall_under_the_least_asked() {
        let panel = Panel { columns: 30, rows: vec![row(&[(0, "RAM"), (24, "6.3 GB")])] }.fit(33);
        assert_eq!(panel.columns, 33);
        assert_eq!(columns(&panel.rows[0]), [0, 27]);
    }

    #[test]
    fn a_head_rows_large_figure_counts_twice() {
        let head = Row {
            band: Band::Head,
            spans: vec![
                Span { column: 0, text: "144".into(), tone: Tone::Heading },
                Span { column: 7, text: "(288)".into(), tone: Tone::Text },
                Span { column: 13, text: "fps".into(), tone: Tone::Dim },
                Span { column: 23, text: "6.9 ms".into(), tone: Tone::Value },
            ],
        };
        let panel = Panel { columns: 29, rows: vec![head] }.fit(0);
        assert_eq!(panel.columns, 29);
    }
}
