//! Diagnostics only: the title's cutscenes as its own scene machine sees them,
//! read each frame with `LARP_CARD_TIMES` (no decision reads any of it).
//!
//! The title keeps the scenes it runs in a list (`[title+0xA9ECAC8]`: a count
//! at +0x1C, an array of pointers at +0x20, walked each frame at
//! +0x315607D) and steps each through ten states (`[scene+0x43C]`, the
//! dispatcher at +0x50F8CE0 takes `state - 1` under 10). Read from the
//! bytes of `larp-image-b99f876b74d4a77f.dll`, located by Antigravity:
//! - state 4 waits for what the scene needs to be loaded: `[scene+0x80B]` is
//!   set while one of its events still loads (+0x50FC770, `or [rsi+80Bh],
//!   al`). Its wait is timed by the title's clock in milliseconds
//!   (`[title+0xA943768]`) from `[scene+0xAE0]`, and past 10,000 ms
//!   (+0x23D5F8, `cmp eax, 2711h`) the scene sets bit 0x20 of
//!   `[scene+0x4C]` (+0x23D611) and **starts anyway** (state 5), loaded or
//!   not. State 4's entry clears that bit (+0x23D7C0, `and byte [rcx+4Ch],
//!   0DFh`), so the bit at the step out of 4 says which kind of start it was;
//! - in state 6 (playing) a scene whose data is late holds its time while
//!   `[scene+0x430]` holds the clock at the hold's start, and lets it run on
//!   past 5,000 ms (+0x50FA68E, `cmp rax, 1389h`) whatever it holds;
//! - state 8 (a step to another section) gives each step 5,000 ms
//!   (+0x24AED2) and the whole 30,000 ms (+0x24AFB3) from `[scene+0xAE0]`;
//! - state 10 ends the scene, played out or dropped (state 2's step there
//!   at +0x23D3FA is a scene whose dictionary did not resolve).
//!
//! These samples distinguish a forced start from a hold. Neither the scene
//! state nor the pool's state tells whether an individual actor animated.
//!
//! Scene memory is the title's heap: a scene may end and be freed while it
//! is read, so every read goes through [`crate::safecopy::copy_known`],
//! where a fault is a failed read, and a state outside 1..=10 is no scene.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

// Keep the entire original prefix. Only pointer words are scanned beyond
// the body budget. The reported lists of 252 and 289 fit in one snapshot.
const MOST: usize = 16;
const POINTERS: usize = 512;
const KEEP: usize = 8;
const ROTATE: usize = 4;

// Observed both playing and ending unresolved. Prefer continuity after
// focus scenes, without giving this hash a director or animation ticket.
const DICTIONARY: u32 = 0x7c6254b0;

// Seen across a camera hand-off. Retain context without arming an
// animation ticket or identifying this body as a camera.
const COMPANION: u32 = 0x5ce43e96;

fn focus(hash: u32) -> bool {
    matches!(hash, 0x5cac7127 | 0x48f96baf | 0x38a237c5 | 0x4d3987cb | 0x26832057)
}

#[derive(Default)]
struct Scan {
    listed: usize,
    addresses: Vec<usize>,
    selected: Vec<usize>,
    pinned: usize,
    rotated: usize,
}

impl Scan {
    fn select(&mut self, was: &[Followed], cursor: &mut usize) {
        let head = self.addresses.len().min(MOST);
        self.selected.extend_from_slice(&self.addresses[..head]);
        let tail = &self.addresses[head..];
        if tail.is_empty() {
            *cursor = 0;
            return;
        }
        // Hash orders reads only. Identity still requires address AND hash.
        for priority in [2, 1, 0] {
            for f in was {
                if self.pinned == KEEP { break; }
                let l = f.last;
                let rank = if focus(l.hash) { 2 } else { u8::from(matches!(l.hash, DICTIONARY | COMPANION)) };
                if l.state == 10 || rank != priority || self.selected.contains(&l.at) {
                    continue;
                }
                if tail.contains(&l.at) {
                    self.selected.push(l.at);
                    self.pinned += 1;
                }
            }
        }
        // Advance even over nulls and repeated pointers. Limit index probes
        // too, so a degenerate array cannot cause a quadratic walk.
        for _ in 0..tail.len().min(KEEP + ROTATE) {
            let at = tail[*cursor % tail.len()];
            *cursor = (*cursor % tail.len() + 1) % tail.len();
            if at != 0 && !self.selected.contains(&at) {
                self.selected.push(at);
                self.rotated += 1;
                if self.rotated == ROTATE { break; }
            }
        }
    }

    fn loss(&self, at: usize, now: &[Look]) -> &'static str {
        if now.iter().any(|l| l.at == at) { "replaced" }
        else if self.selected.contains(&at) { "invalid_entry" }
        else if self.addresses.contains(&at) { "sampling_gap" }
        else if self.addresses.len() < self.listed { "partial_list" }
        else { "missing" }
    }
}

/// The part of a scene read each frame: from +0x40 to +0xB00.
const FROM: usize = 0x40;
const LEN: usize = 0xB00 - FROM;

/// The title's figures, in milliseconds of its clock.
pub(super) const READY_WAIT_MS: u32 = 10_000;
pub(super) const HOLD_MS: u32 = 5_000;
pub(super) const SECTION_STEP_MS: u32 = 5_000;

/// What one read of a scene gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Look {
    pub at: usize,
    pub hash: u32,
    pub state: u32,
    /// `[scene+0x4C] & 0x20`: the ready wait ran out.
    pub forced: bool,
    /// `[scene+0x80B]`: an event still loads.
    pub loading: bool,
    /// `[scene+0xAE0]`: the clock at the start of state 4's or 8's wait.
    pub wait_from: u32,
    /// `[scene+0x430]`: the clock at the start of a hold in state 6, 0 if none.
    pub hold_from: u64,
}

impl Look {
    fn from_bytes(at: usize, b: &[u8; LEN]) -> Look {
        let u32_at = |o: usize| u32::from_le_bytes(b[o - FROM..o - FROM + 4].try_into().unwrap());
        let u64_at = |o: usize| u64::from_le_bytes(b[o - FROM..o - FROM + 8].try_into().unwrap());
        Look {
            at,
            hash: u32_at(0x5C),
            state: u32_at(0x43C),
            forced: b[0x4C - FROM] & 0x20 != 0,
            loading: b[0x80B - FROM] != 0,
            wait_from: u32_at(0xAE0),
            hold_from: u64_at(0x430),
        }
    }
}

/// What the log says of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// Last sample in 4 (`was_loading`) and first sample outside it
    /// (`loading`). A scene can go straight to 10 between samples.
    LeftWait { hash: u32, to: u32, waited: u32, forced: bool, was_loading: bool, loading: bool },
    /// A hold in state 6 of `held` ms ended (let go at 5 s, or the data came).
    Held { hash: u32, held: u32, loading: bool },
    /// Out of state 8 into `to` after `waited` ms.
    Sectioned { hash: u32, to: u32, waited: u32, loading: bool },
    /// Into state 10 from `from` (from 2: the scene did not resolve).
    Ended { hash: u32, from: u32 },
}

/// A span is consecutive positive samples, not a measured clip duration.
/// The end of a span may itself be unobserved.
#[derive(Clone, Copy, Debug, Default)]
struct Stamp {
    frame: u64,
    clock: u32,
}

#[derive(Clone, Copy, Debug)]
struct PlayLoad {
    start: Stamp,
    from: u32,
    partial: bool,
}

// Accept wrap at 2^32 ms but never turn a backwards clock into a 49-day wait.
fn elapsed(clock: u32, from: u32) -> Option<u32> {
    let ms = clock.wrapping_sub(from);
    (ms <= i32::MAX as u32).then_some(ms)
}

/// One scene followed: its last look.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Followed {
    last: Look,
    instance: u64,
    stamp: Stamp,
    // Start of the observed run, even if changes inside it were suppressed.
    state_since: Stamp,
    loading_since: Stamp,
    overlap: Option<PlayLoad>,
}

/// The steps between the last looks (`was`) and these (`now`), with the
/// title's clock `clock`; `was` becomes `now`. A scene gone from the list is
/// dropped with nothing said.
#[cfg(test)]
pub(super) fn step(was: &mut Vec<Followed>, now: &[Look], clock: u32, out: &mut Vec<Event>) {
    *was = advance(was, now, Stamp { frame: 0, clock }, false, |_, e| out.push(e));
}

fn advance(
    was: &[Followed], now: &[Look], stamp: Stamp, partial: bool, mut emit: impl FnMut(u64, Event),
) -> Vec<Followed> {
    static SERIAL: AtomicU64 = AtomicU64::new(1);
    let mut next = Vec::with_capacity(now.len());
    for l in now {
        // A terminal entry can linger, then the same storage and hash can be reused.
        let prev = was.iter().find(|f| f.last.at == l.at && f.last.hash == l.hash
            && (f.last.state != 10 || l.state == 10));
        let instance = prev.map_or_else(|| SERIAL.fetch_add(1, Relaxed), |f| f.instance);
        if let Some(p) = prev.map(|f| f.last) {
            if p.state != l.state {
                match (p.state, elapsed(stamp.clock, p.wait_from)) {
                    (4, Some(waited)) => emit(instance, Event::LeftWait {
                        hash: l.hash,
                        to: l.state,
                        waited,
                        forced: l.forced,
                        was_loading: p.loading,
                        loading: l.loading,
                    }),
                    (8, Some(waited)) => emit(instance, Event::Sectioned {
                        hash: l.hash, to: l.state, waited, loading: l.loading,
                    }),
                    _ => {}
                }
                if l.state == 10 {
                    emit(instance, Event::Ended { hash: l.hash, from: p.state });
                }
            }
            if p.state == 6 && p.hold_from != 0 && l.hold_from != p.hold_from
                && let Some(held) = elapsed(stamp.clock, p.hold_from as u32)
            {
                emit(instance, Event::Held { hash: l.hash, held, loading: p.loading });
            }
        }
        let overlap = (l.state == 6 && l.loading).then(|| {
            let mut span = prev.and_then(|f| f.overlap).unwrap_or(PlayLoad {
                start: stamp, from: prev.map_or(0, |f| f.last.state), partial: false,
            });
            span.partial |= partial;
            span
        });
        let state_since = prev.filter(|f| f.last.state == l.state).map_or(stamp, |f| f.state_since);
        let loading_since = prev.filter(|f| f.last.loading == l.loading).map_or(stamp, |f| f.loading_since);
        next.push(Followed { last: *l, instance, stamp, state_since, loading_since, overlap });
    }
    next
}

// Entry to 6, already in 6 when first seen, load resumed in 6, cleared
// while still playing, ended in 10, other exits, lost observations, muted lines.
static PLAY: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

pub(super) fn play_window() -> [u64; 8] {
    PLAY.each_ref().map(|c| c.swap(0, Relaxed))
}

/// Counts of a window of the log line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Window {
    pub starts: u64,
    pub forced_starts: u64,
    pub started_loading: u64,
    pub longest_ready_wait_ms: u64,
    pub holds: u64,
    pub holds_let_go: u64,
    pub longest_hold_ms: u64,
    pub section_steps: u64,
    pub section_steps_late: u64,
    pub ends: u64,
    pub ends_unresolved: u64,
}

impl Window {
    pub fn is_empty(&self) -> bool {
        *self == Window::default()
    }
}

static COUNTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];
const STARTS: usize = 0;
const FORCED: usize = 1;
const STARTED_LOADING: usize = 2;
const READY_WAIT: usize = 3;
const HOLDS: usize = 4;
const HOLDS_LET_GO: usize = 5;
const LONGEST_HOLD: usize = 6;
const SECTIONS: usize = 7;
const SECTIONS_LATE: usize = 8;
const ENDS: usize = 9;
const ENDS_UNRESOLVED: usize = 10;

/// Counts an event in the window.
pub(super) fn count(e: &Event) {
    let add = |i: usize| COUNTS[i].fetch_add(1, Relaxed);
    match *e {
        Event::LeftWait { to, waited, forced, loading, .. } => {
            // Count only observed starts. A 4 -> 10 also has an Ended event.
            if !matches!(to, 5 | 6) {
                return;
            }
            add(STARTS);
            if forced {
                add(FORCED);
            }
            if loading {
                add(STARTED_LOADING);
            }
            COUNTS[READY_WAIT].fetch_max(u64::from(waited), Relaxed);
        }
        Event::Held { held, .. } => {
            add(HOLDS);
            if held > HOLD_MS {
                add(HOLDS_LET_GO);
            }
            COUNTS[LONGEST_HOLD].fetch_max(u64::from(held), Relaxed);
        }
        Event::Sectioned { waited, .. } => {
            add(SECTIONS);
            if waited > SECTION_STEP_MS {
                add(SECTIONS_LATE);
            }
        }
        Event::Ended { from, .. } => {
            add(ENDS);
            if from == 2 {
                add(ENDS_UNRESOLVED);
            }
        }
    }
}

/// The window's counts, emptied.
pub(super) fn window() -> Window {
    let c = COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
    Window {
        starts: c[STARTS],
        forced_starts: c[FORCED],
        started_loading: c[STARTED_LOADING],
        longest_ready_wait_ms: c[READY_WAIT],
        holds: c[HOLDS],
        holds_let_go: c[HOLDS_LET_GO],
        longest_hold_ms: c[LONGEST_HOLD],
        section_steps: c[SECTIONS],
        section_steps_late: c[SECTIONS_LATE],
        ends: c[ENDS],
        ends_unresolved: c[ENDS_UNRESOLVED],
    }
}

/// Lines said of notable events ([`notable`]) in a run, at most.
const SAY_NOTABLE_AT_MOST: u64 = 4096;
/// Lines said of the other events a minute, at most. Test 46 spent a single
/// cap of 512 lines in its first four minutes, mostly on scenes ready in
/// 400 ms at a load, and said nothing of the yacht's or the hotel's scenes.
const SAY_ROUTINE_A_MINUTE: u32 = 32;
static SAID_NOTABLE: AtomicU64 = AtomicU64::new(0);
/// The minute of the run the routine lines count in (high 32 bits) and how
/// many were said in it (low 32).
static SAID_ROUTINE: AtomicU64 = AtomicU64::new(0);

/// Whether an event is worth a line past the routine quota: a start forced,
/// with an event still loading or after a second or more; a hold; a section
/// step past its 5 s; an end before the scene resolved.
fn notable(e: &Event) -> bool {
    match *e {
        Event::LeftWait { waited, forced, was_loading, loading, .. } => forced || was_loading || loading || waited >= 1_000,
        Event::Held { .. } => true,
        Event::Sectioned { waited, .. } => waited > SECTION_STEP_MS,
        Event::Ended { from, .. } => from == 2,
    }
}

/// Whether a routine line may be said in `minute`, given the quota's word
/// `was`; and the word after it.
fn routine_quota(was: u64, minute: u32) -> (bool, u64) {
    let (at, n) = ((was >> 32) as u32, was as u32);
    let n = if at == minute { n } else { 0 };
    (n < SAY_ROUTINE_A_MINUTE, (u64::from(minute) << 32) | u64::from(n.saturating_add(1)))
}

/// Whether event `e` gets its line (taking it from its quota).
fn may_say(e: &Event) -> bool {
    if notable(e) {
        return SAID_NOTABLE.fetch_add(1, Relaxed) < SAY_NOTABLE_AT_MOST;
    }
    routine_line(&SAID_ROUTINE)
}

fn routine_line(quota: &AtomicU64) -> bool {
    limited_line(quota, SAY_ROUTINE_A_MINUTE)
}

fn limited_line(quota: &AtomicU64, limit: u32) -> bool {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let minute = (START.get_or_init(std::time::Instant::now).elapsed().as_secs() / 60) as u32;
    let mut said = false;
    let _ = quota.fetch_update(Relaxed, Relaxed, |was| {
        let (_, next) = routine_quota(was, minute);
        let ok = next as u32 <= limit;
        said = ok;
        ok.then_some(next)
    });
    said
}

// Keep the last observed exit even when the next sample contains no scenes.
// Global marks remain context. Only a ticketed command can close as dispatch.
const EXIT_LIMIT: u64 = 180;
static EXIT_FRAME: AtomicU64 = AtomicU64::new(0);

// At most one additional observation per exit. An ordinary long wait
// always has priority, and expiry applies even if sampling stops.
pub(super) fn claim_loan(frame: u64) -> Option<u64> {
    claim(&EXIT_FRAME, frame)
}

fn claim(window: &AtomicU64, frame: u64) -> Option<u64> {
    let end = window.load(Relaxed);
    if end == 0 || frame.checked_sub(end)? >= EXIT_LIMIT { return None; }
    window.compare_exchange(end, 0, Relaxed, Relaxed).ok()
}

struct Exit {
    ended: Vec<(u64, u32)>,
    trace_id: u64,
    end_us: u64,
    end_thread: u32,
    start: Stamp,
    last: Stamp,
    baseline: [u64; 4],
    first: [Option<(u64, u32)>; 4],
}

impl Exit {
    fn observe(&mut self, stamp: Stamp, marks: [u64; 4], superseded: bool)
        -> Option<(&'static str, &'static str)>
    {
        let gap = !matches!(stamp.frame.checked_sub(self.last.frame), Some(0 | 1))
            || elapsed(stamp.clock, self.last.clock).is_none();
        if !gap {
            self.last = stamp;
            for (i, token) in marks.into_iter().enumerate() {
                if token > self.baseline[i] && token >= self.start.frame && token <= stamp.frame {
                    self.first[i].get_or_insert((token, stamp.clock));
                }
            }
        }
        let limit = stamp.frame.saturating_sub(self.start.frame) >= EXIT_LIMIT;
        let phase = crate::draw::animation::finish_return(self.trace_id, gap || limit || superseded)?;
        // A break in sampling prevents attribution even if a send was seen.
        let reason = match phase {
            _ if gap => "sample_gap",
            "sent" => "dispatch",
            "failed" | "zero" | "reset" | "replaced" => "incomplete_command",
            _ if limit => "limit",
            _ => "superseded",
        };
        Some((reason, phase))
    }
}

// Keep dominance separate from render/blend state. A cinematic
// director can be blending out while gameplay already owns the view.
// Store neither pointers nor scene ownership for these global slots.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Directors {
    dominant: &'static str,
    // Local equality only. Never emit the address or this process-specific key.
    key: u64,
    // Gameplay, cinematic, alternate cinematic. (render state, paused)
    states: [Option<(u32, bool)>; 3],
}

#[derive(Clone, Copy)]
struct DirectorSpan {
    camera: Directors,
    since: Stamp,
    last: Stamp,
    last_us: u64,
    from: Option<&'static str>,
}

struct Tracking {
    scenes: Vec<Followed>,
    exit: Option<Exit>,
    directors: Option<DirectorSpan>,
}
static FOLLOWED: Mutex<Tracking> = Mutex::new(Tracking {
    scenes: Vec::new(), exit: None, directors: None,
});

/// Reads `len` bytes of title memory at `at` into `dst`, false if a page
/// faulted.
fn read(at: usize, dst: &mut [u8]) -> bool {
    at != 0 && crate::safecopy::copy_known(at as *const u8, dst.as_mut_ptr(), dst.len())
}

/// The only installed StreamPager table (larp-game/hooks, b99f876b74d4a77f)
/// supplies both relocated globals after image hash and entry checks in
/// apps/larp/hooks. Require both to agree on that layout. Director slots,
/// pointer checks and fields follow larp-hle/vehicle.rs, build 1.0.2.1.
fn directors(list: usize, clock_at: usize) -> Option<Directors> {
    let base = list.checked_sub(0xA9E_CAC8)?;
    if base == 0 || base.checked_add(0xA94_3768)? != clock_at { return None }
    let slot = |offset| {
        let mut bytes = [0; 8];
        if !read(base.checked_add(offset)?, &mut bytes) { return None }
        let at = u64::from_le_bytes(bytes);
        (at >= 0x1_0000 && at >> 47 == 0 && at & 3 == 0).then_some(at as usize)
    };
    let dominant = slot(0x098c_14e8)?;
    let known = [0x099f_ece8, 0x098c_1470, 0x098c_1478].map(slot);
    let name = match known.iter().position(|&at| at == Some(dominant)) {
        Some(0) => "gameplay",
        Some(1) => "cinematic",
        Some(2) => "cinematic_alt",
        _ if known.iter().all(Option::is_some) => "other",
        _ => "unknown",
    };
    let states = known.map(|at| {
        let mut bytes = [0; 7];
        if !read(at?.checked_add(0x258)?, &mut bytes) { return None }
        let state = u32::from_le_bytes(bytes[..4].try_into().ok()?);
        (state <= 3).then_some((state, bytes[6] != 0))
    });
    // No atomic snapshot across title globals. Reject an observed handoff
    // during the copy rather than pairing the two different directors.
    if slot(0x098c_14e8)? != dominant { return None }
    // Different directors can both be "other" throughout a handoff.
    use std::hash::{BuildHasher, RandomState};
    static KEYS: std::sync::OnceLock<RandomState> = std::sync::OnceLock::new();
    let key = KEYS.get_or_init(RandomState::new).hash_one(dominant);
    Some(Directors { dominant: name, key, states })
}

/// The scenes in the title's list now, as read (`list`: the list's pointer
/// in the image).
fn looks(list: usize, losses: &mut [usize; 4], scan: &mut Scan, was: &[Followed], cursor: &mut usize) -> Vec<Look> {
    // Header/array unreadable, past cap, bad entry, duplicate pointer.
    losses[0] = 1;
    let mut head = [0u8; 8];
    if !read(list, &mut head) {
        return Vec::new();
    }
    let at = usize::from_le_bytes(head);
    let mut hdr = [0u8; 0x28];
    if !read(at, &mut hdr) {
        return Vec::new();
    }
    let listed = u32::from_le_bytes(hdr[0x1C..0x20].try_into().unwrap()) as usize;
    scan.listed = listed;
    let mut n = listed.min(POINTERS);
    let array = usize::from_le_bytes(hdr[0x20..0x28].try_into().unwrap());
    let mut ptrs = [0u8; POINTERS * 8];
    if n != 0 && !read(array, &mut ptrs[..n * 8]) {
        // A fault in the extension must not cost the original prefix.
        if n <= MOST || !read(array, &mut ptrs[..MOST * 8]) {
            return Vec::new();
        }
        n = MOST;
    }
    losses[0] = 0;
    scan.addresses = ptrs[..n * 8].chunks_exact(8)
        .map(|p| usize::from_le_bytes(p.try_into().unwrap())).collect();
    scan.select(was, cursor);
    losses[1] = listed - scan.selected.len();
    let mut out: Vec<Look> = Vec::with_capacity(scan.selected.len());
    let mut b = [0u8; LEN];
    for (i, &scene) in scan.selected.iter().enumerate() {
        if scene != 0 && scan.selected[..i].contains(&scene) {
            losses[3] += 1;
            continue;
        }
        if scene == 0 || scene.checked_add(0xB00).is_none() || !read(scene + FROM, &mut b) {
            losses[2] += 1;
            continue;
        }
        let l = Look::from_bytes(scene, &b);
        if (1..=10).contains(&l.state) {
            out.push(l);
        } else {
            losses[2] += 1;
        }
    }
    out
}

/// Each frame begun, with `LARP_CARD_TIMES`: the scenes' steps since the
/// last frame, counted for the window line and said one by one (the
/// notable ones up to [`SAY_NOTABLE_AT_MOST`] lines, the rest
/// [`SAY_ROUTINE_A_MINUTE`] a minute).
pub(super) fn sample(list: usize, clock_at: usize, pool: impl Fn() -> (u64, u64, u8)) {
    if list == 0 || clock_at == 0 {
        return;
    }
    static MISSED: AtomicU64 = AtomicU64::new(0);
    static HEALTH: AtomicU64 = AtomicU64::new(0);
    static CHANGES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    static SUPPRESSED: AtomicU64 = AtomicU64::new(0);
    let Ok(mut tracking) = FOLLOWED.try_lock() else {
        MISSED.fetch_add(1, Relaxed);
        return;
    };
    let Tracking { scenes: was, exit, directors: last_directors } = &mut *tracking;
    let frame = crate::frame::current();
    let mut clock = [0u8; 4];
    if !read(clock_at, &mut clock) {
        MISSED.fetch_add(1, Relaxed);
        return;
    }
    let clock = u32::from_le_bytes(clock);
    let mut losses = [0; 4];
    static CURSOR: AtomicU64 = AtomicU64::new(0);
    let mut cursor = CURSOR.load(Relaxed) as usize;
    let mut scan = Scan::default();
    let now = looks(list, &mut losses, &mut scan, was, &mut cursor);
    let camera = if exit.is_some() || now.iter().chain(was.iter().map(|f| &f.last))
        .any(|l| focus(l.hash) && matches!(l.state, 4..=6))
    {
        directors(list, clock_at)
    } else { None };
    if crate::frame::current() != frame {
        MISSED.fetch_add(1, Relaxed);
        return;
    }
    CURSOR.store(cursor as u64, Relaxed);
    let missed = MISSED.swap(0, Relaxed);
    if (losses != [0; 4] || missed != 0) && routine_line(&HEALTH) {
        tracing::info!(frame, missed, listed = scan.listed, scanned = scan.addresses.len(),
            pinned = scan.pinned, rotated = scan.rotated, cursor, unreadable = losses[0], truncated = losses[1],
            invalid = losses[2], duplicate = losses[3], "cutscene: incomplete sample");
    }
    if losses[0] != 0 {
        // An unreadable list is not evidence that every scene disappeared.
        MISSED.fetch_add(missed.saturating_add(1), Relaxed);
        return;
    }
    // Preserve the first sample of a new owner even when a context line
    // was suppressed. A blend change alone must not restart this clock.
    let stamp = Stamp { frame, clock };
    let prior_camera = last_directors.filter(|p| missed == 0
        && matches!(frame.checked_sub(p.last.frame), Some(0 | 1))
        && elapsed(clock, p.last.clock).is_some());
    // Frame-origin observations, after the controller snapshot. These
    // are not present timestamps. Keep only consecutive controller reads.
    let observed_us = camera.map(|_| crate::host::now_us());
    let origin_gap_us = prior_camera.and_then(|p| observed_us?.checked_sub(p.last_us));
    let changed = camera.is_some() && prior_camera.map(|p| p.camera) != camera;
    *last_directors = camera.map(|camera| {
        let same = prior_camera.filter(|p| p.camera.key == camera.key);
        DirectorSpan {
            camera, last: stamp, last_us: observed_us.unwrap_or_default(),
            since: same.map_or(stamp, |p| p.since),
            from: same.map_or_else(|| prior_camera.map(|p| p.camera.dominant), |p| p.from),
        }
    });
    let director_span = last_directors.map(|p| (p.since.frame, p.since.clock, p.from));
    let director = camera.map_or("unknown", |c| c.dominant);
    let director_states = camera.map(|c| c.states);
    if now.is_empty() && was.is_empty() && exit.is_none() {
        return;
    }
    // A scene can already be in 5 or 6 when first sampled. Leaving 4
    // does not date playback, and ending a different scene cannot date it
    // either. Keep these observations apart from the wait/timeout counts.
    static SAID_STATES: AtomicU64 = AtomicU64::new(0);
    static BOUNDARIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let partial = losses != [0; 4];
    // Do not infer transitions or continuous loading across unreadable frames.
    let gap = was.first().and_then(|f| {
        if !matches!(frame.checked_sub(f.stamp.frame), Some(0 | 1)) {
            Some("frame_gap")
        } else if elapsed(clock, f.stamp.clock).is_none() {
            Some("clock_reset")
        } else {
            None
        }
    });
    let mut events = Vec::new();
    let prior: &[Followed] = if gap.is_some() { &[] } else { was };
    let next = advance(prior, &now, stamp, partial, |id, e| events.push((id, e)));
    let previous = std::mem::replace(was, next);
    let mut changes = Vec::new();
    for f in was.iter() {
        let prev = previous.iter().find(|p| p.instance == f.instance);
        if prev.is_none_or(|p| p.last != f.last) {
            changes.push((*f, prev.copied(), None));
        }
    }
    for p in &previous {
        if p.last.state != 10 && !was.iter().any(|f| f.instance == p.instance) {
            // Missing means absent from a complete pointer snapshot, even
            // when only a subset of the bodies could be sampled.
            let reason = gap.unwrap_or_else(|| scan.loss(p.last.at, &now));
            changes.push((*p, Some(*p), Some(reason)));
        }
    }
    // Pose/matrix requests can stop and resume without a scene transition.
    // Snapshot only instances already read. These CPU tokens are global;
    // a request is not evidence of an individual actor's draw.
    static OPEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static EDGES: AtomicU64 = AtomicU64::new(0);
    let relevant = |f: &Followed| focus(f.last.hash) && matches!(f.last.state, 4..=6);
    let mut edges = [None; 2];
    if gap.is_some() || !was.iter().any(relevant) {
        for slot in &OPEN { slot.store(0, Relaxed); }
    } else {
        let asked = crate::draw::animation::pose_and_matrix_requests();
        for (i, &token) in asked.iter().enumerate() {
            let open = OPEN[i].load(Relaxed);
            if open != 0 && token > open {
                OPEN[i].store(0, Relaxed);
                edges[i] = Some(("resumed", open, token));
            } else if open == 0 && token != 0 && frame.saturating_sub(token) > 20 {
                OPEN[i].store(token, Relaxed);
                edges[i] = Some(("quiet", token, token));
            }
        }
    }
    let mut snapshots = Vec::new();
    if edges.iter().any(Option::is_some) {
        snapshots.extend(was.iter().filter(|f| relevant(f)).copied());
    }
    // One outstanding correlation, independent of OPEN and the scene log quota.
    // A lost sample or a different exit ends it explicitly, without attributing
    // a dispatch to the old instance. Keep the observation clock beside each token.
    static EXITS: AtomicU64 = AtomicU64::new(0);
    let ended: Vec<_> = changes.iter().filter_map(|(f, prev, loss)| {
        (loss.is_none() && f.last.state == 10 && prev.as_ref().is_some_and(relevant))
            .then_some((f.instance, f.last.hash))
    }).collect();
    let mut finished = None;
    let open = !ended.is_empty() && limited_line(&EXITS, 32);
    if exit.is_some() || open {
        let [asked, recorded, sent] = crate::draw::animation::last_tokens()[2];
        let marks = [crate::draw::animation::selection_tokens()[2], asked, recorded, sent];
        if let Some(old) = exit.as_mut()
            && let Some((reason, phase)) = old.observe(stamp, marks, !ended.is_empty())
        {
            EXIT_FRAME.store(0, Relaxed);
            finished = exit.take().map(|e| (e, reason, phase));
        }
        // The quota only gates new tickets. A later observed end always
        // cuts off the old correlation, even if it cannot open a new one.
        if open {
            let end_us = crate::host::now_us();
            let trace_id = crate::draw::animation::arm_return();
            EXIT_FRAME.store(frame, Relaxed);
            *exit = Some(Exit { ended, trace_id, end_us, end_thread: crate::host::thread_id(),
                start: stamp, last: stamp, baseline: marks, first: [None; 4] });
        }
    }
    // Date activity before silence, including periods with unchanged flags.
    // Reuse only the bodies already sampled, never a memory walk per dispatch.
    static CONTEXT: AtomicU64 = AtomicU64::new(0);
    // A long interval within the same director can hide a cut. Spend
    // at most four existing context slots per minute on those gaps.
    static LONG: AtomicU64 = AtomicU64::new(0);
    let context = (exit.is_some() || was.iter().any(relevant))
        && (changed || frame % 64 == 0
            || (origin_gap_us.is_some_and(|us| us >= 150_000) && limited_line(&LONG, 4)))
        && limited_line(&CONTEXT, 32);
    // Earliest continuously observed state 2 alongside a wait. This is
    // temporal context only: the scene list does not encode a dependency.
    let unresolved = (context || events.iter().any(|(_, e)| matches!(e, Event::LeftWait { .. })))
        .then(|| {
            let mut count = 0usize;
            let first = was.iter().filter(|f| f.last.state == 2).inspect(|_| count += 1)
                .min_by_key(|f| f.state_since.frame)
                .map(|f| (f.instance, f.last.hash, f.state_since.frame, f.state_since.clock));
            (count, first)
        });
    let active: Vec<_> = if context || finished.is_some() {
        was.iter().filter(|f| {
            relevant(f) || (f.last.hash == COMPANION && matches!(f.last.state, 2..=8))
        }).map(|f| {
            let l = f.last;
            (f.instance, l.hash, l.state, l.loading, l.forced, l.hold_from,
                (f.state_since.frame, f.state_since.clock), (f.loading_since.frame, f.loading_since.clock))
        }).collect()
    } else { Vec::new() };
    drop(tracking);
    if let Some((e, reason, command_phase)) = finished {
        tracing::info!(frame, title_clock_ms = clock, ended = ?e.ended, end_frame = e.start.frame,
            end_clock_ms = e.start.clock, end_us = e.end_us, end_thread = e.end_thread,
            sample_us = crate::host::now_us(), trace_id = e.trace_id, command_phase,
            reason, matrix_at_end = ?e.baseline, director, ?director_states, ?director_span,
            first_matrix_token_clock = ?e.first, ?active, partial, missed, ?losses,
            "cutscene: matrix activity after observed end");
    }
    if context {
        let (used, budget, starved) = pool();
        tracing::info!(frame, title_clock_ms = clock, sample_us = crate::host::now_us(),
            thread = crate::host::thread_id(), ?active, partial, missed, ?losses, director, ?director_states, ?director_span,
            ?observed_us, ?origin_gap_us, ?unresolved,
            pool_used_mb = used >> 20, pool_budget_mb = budget >> 20, pool_starved = starved,
            animation_tokens = ?crate::draw::animation::last_tokens(),
            selected_tokens = ?crate::draw::animation::selection_tokens(),
            late_map = ?super::late::context(), "cutscene: active scene sample");
    }
    if !snapshots.is_empty() {
        let activity = crate::draw::animation::last_tokens();
        let selected = crate::draw::animation::selection_tokens();
        let (used, budget, starved) = pool();
        for f in snapshots {
            if !limited_line(&EDGES, 32) { break; }
            let l = f.last;
            tracing::info!(frame, title_clock_ms = clock, pose_edge = ?edges[0], matrix_edge = ?edges[1],
                instance = f.instance, scene = %format_args!("{:#010x}", l.hash), director, ?director_states, ?director_span,
                state = l.state, loading = l.loading, forced = l.forced, hold_from = l.hold_from,
                state_since = ?(f.state_since.frame, f.state_since.clock),
                loading_since = ?(f.loading_since.frame, f.loading_since.clock),
                partial, missed, ?losses, pool_used_mb = used >> 20, pool_budget_mb = budget >> 20,
                pool_starved = starved, late_map = ?super::late::context(), animation_tokens = ?activity, selected_tokens = ?selected,
                "cutscene: animation request gap snapshot");
        }
    }
    // One observation for all changes in this snapshot. Keep the CPU
    // tokens separate from the title clock and any inferred scene timing.
    let animation = changes.iter().any(|(f, _, _)| focus(f.last.hash))
        .then(crate::draw::animation::last_tokens);
    let selected = animation.map(|_| crate::draw::animation::selection_tokens());
    for (f, prev, loss) in changes {
        let l = f.last;
        let instance = f.instance;
        // Reserve part of the existing quotas against churn in the tail.
        let priority = usize::from(focus(l.hash));
        let activity = animation.filter(|_| priority != 0);
        let from = prev.map_or(0, |p| p.last.state);
        let missing = loss.is_some();
        // Keep eight of the ordinary change slots for first observations
        // and entries into dictionary resolution. Tail churn can hide both.
        let change_slot = if l.hash == DICTIONARY && !missing && (from == 0 || (from != 2 && l.state == 2)) {
            2
        } else {
            priority
        };
        if !missing && matches!(l.state, 5 | 6) && from != l.state && routine_line(&SAID_STATES) {
            tracing::info!(frame, instance, scene = %format_args!("{:#010x}", l.hash),
                from, state = l.state, loading = l.loading, title_clock_ms = clock,
                "cutscene: state observed (from 0 means first seen, 6 is playing)");
        }
        let before = prev.and_then(|p| p.overlap);
        let after = if missing { None } else { f.overlap };
        let boundary = before.is_some() != after.is_some();
        let reason = loss.unwrap_or(if l.state == 10 { "ended" } else { "observed" });
        if boundary {
            let (span, last, phase, index) = if let Some(span) = after {
                let (phase, index) = match span.from {
                    0 => ("first_seen", 1),
                    6 => ("resumed", 2),
                    _ => ("entered", 0),
                };
                (span, stamp, phase, index)
            } else if let Some(p) = prev && let Some(span) = p.overlap {
                let (phase, index) = match loss {
                    Some(why) => (why, 6),
                    None if l.state == 6 => ("cleared", 3),
                    None if l.state == 10 => ("ended", 4),
                    None => ("left_play", 5),
                };
                (span, p.stamp, phase, index)
            } else {
                continue;
            };
            PLAY[index].fetch_add(1, Relaxed);
            if !limited_line(&BOUNDARIES[priority], [96, 32][priority]) {
                PLAY[7].fetch_add(1, Relaxed);
                continue;
            }
            // Only a sampled change provides a right boundary. On loss,
            // state/loading are last known, never a synthetic load completion.
            let until_ms = (!missing && before.is_some())
                .then(|| elapsed(clock, span.start.clock)).flatten();
            tracing::info!(frame, instance, scene = %format_args!("{:#010x}", l.hash),
                phase, from, state = l.state, loading = l.loading, forced = l.forced,
                title_clock_ms = clock, hold_from = l.hold_from, wait_from = l.wait_from,
                origin_state = span.from, start_frame = span.start.frame, start_clock_ms = span.start.clock,
                last_frame = last.frame, last_clock_ms = last.clock,
                observed_ms = ?elapsed(last.clock, span.start.clock), ?until_ms,
                missing, partial = span.from == 0 || span.partial || partial || missing, missed, ?losses,
                director, ?director_states, ?director_span, animation_tokens = ?activity, selected_tokens = ?selected.filter(|_| priority != 0),
                "cutscene: playing while loading");
        } else if limited_line(&CHANGES[change_slot], [184, 64, 8][change_slot]) {
            let suppressed = SUPPRESSED.swap(0, Relaxed);
            tracing::info!(frame, suppressed, instance, scene = %format_args!("{:#010x}", l.hash),
                from, state = l.state, loading = l.loading, forced = l.forced, hold_from = l.hold_from,
                wait_from = l.wait_from, title_clock_ms = clock, missing, reason, partial, missed, ?losses,
                previous_state_since = ?prev.map(|p| (p.state_since.frame, p.state_since.clock)),
                loading_since = ?(f.loading_since.frame, f.loading_since.clock),
                late_map = ?(if priority != 0 { super::late::context() } else { None }),
                director, ?director_states, ?director_span, animation_tokens = ?activity, selected_tokens = ?selected.filter(|_| priority != 0),
                "cutscene: instance change (missing carries last values)");
        } else {
            SUPPRESSED.fetch_add(1, Relaxed);
        }
    }
    for &(instance, ref e) in &events {
        count(e);
        if !may_say(e) {
            continue;
        }
        let (used, budget, starved) = pool();
        let mb = |b: u64| b >> 20;
        match *e {
            Event::LeftWait { hash, to, waited, forced, was_loading, loading } => tracing::info!(
                frame, instance, title_clock_ms = clock, scene = %format_args!("{hash:#010x}"), to, waited_ms = waited, forced, was_loading, loading,
                pool_used_mb = mb(used), pool_budget_mb = mb(budget), pool_starved = starved,
                ?observed_us, ?origin_gap_us, ?unresolved, partial, missed, ?losses,
                "cutscene: a scene left its wait for what it needs ({}; the title starts it anyway past {} ms)",
                if forced { "forced, the wait ran out" } else { "no timeout flag" }, READY_WAIT_MS
            ),
            Event::Held { hash, held, loading } => tracing::info!(
                frame, instance, title_clock_ms = clock, scene = %format_args!("{hash:#010x}"), held_ms = held, loading,
                pool_used_mb = mb(used), pool_budget_mb = mb(budget), pool_starved = starved,
                "cutscene: a playing scene's hold marker changed (title threshold {} ms)", HOLD_MS
            ),
            Event::Sectioned { hash, to, waited, loading } => tracing::info!(
                frame, instance, title_clock_ms = clock, scene = %format_args!("{hash:#010x}"), to, waited_ms = waited, loading,
                pool_used_mb = mb(used), pool_budget_mb = mb(budget), pool_starved = starved,
                "cutscene: a scene stepped to another section"
            ),
            Event::Ended { hash, from: 2 } => {
                let since = previous.iter().find(|f| f.instance == instance)
                    .map(|f| (f.state_since.frame, f.state_since.clock, f.stamp.frame, f.stamp.clock));
                let concurrent_wait = previous.iter().filter(|f| focus(f.last.hash) && f.last.state == 4)
                    .min_by_key(|f| f.state_since.frame)
                    .map(|f| (f.instance, f.last.hash, f.last.wait_from, f.last.loading));
                tracing::info!(frame, instance, title_clock_ms = clock, scene = %format_args!("{hash:#010x}"),
                    from = 2, unresolved_span = ?since, ?concurrent_wait, ?observed_us, ?origin_gap_us,
                    partial, missed, ?losses, director, ?director_span,
                    "cutscene: a scene ended before it loaded (it did not resolve)");
            }
            Event::Ended { hash, from } => tracing::info!(
                frame, instance, title_clock_ms = clock, scene = %format_args!("{hash:#010x}"), from,
                "cutscene: a scene ended"
            ),
        }
    }
}

#[cfg(test)]
pub(super) fn reset() {
    for c in COUNTS.iter().chain(&PLAY) {
        c.store(0, Relaxed);
    }
    let mut tracking = FOLLOWED.lock().unwrap();
    EXIT_FRAME.store(0, Relaxed);
    if let Some(exit) = tracking.exit.take() {
        let _ = crate::draw::animation::finish_return(exit.trace_id, true);
    }
    tracking.scenes.clear();
    tracking.directors = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_loan_is_single_use_and_expires_even_without_samples() {
        let window = AtomicU64::new(40);
        assert_eq!(claim(&window, 39), None);
        assert_eq!(claim(&window, 40 + EXIT_LIMIT - 1), Some(40));
        assert_eq!(claim(&window, 40 + EXIT_LIMIT - 1), None);
        window.store(80, Relaxed);
        assert_eq!(claim(&window, 80 + EXIT_LIMIT), None);
    }

    #[test]
    fn companion_keeps_context_without_opening_a_camera_ticket() {
        let mut scan = Scan { listed: 40, addresses: (1..=40).collect(), ..Default::default() };
        let mut was: Vec<_> = (17..=28).map(|at| Followed {
            last: Look { at, ..look(4) }, ..Default::default()
        }).collect();
        was[9].last.hash = COMPANION;
        was[10].last.hash = DICTIONARY;
        was[11].last.hash = 0x26832057;
        scan.select(&was, &mut 0);
        assert_eq!(&scan.selected[MOST..MOST + 3], &[28, 26, 27]);
        assert_eq!(scan.pinned, KEEP);
        assert!(!focus(COMPANION));
    }

    #[test]
    fn rotation_keeps_prefix_and_follows_moved_instances() {
        let a = Followed { last: Look { at: 35, hash: 0x48f96baf, ..look(6) },
            instance: 77, ..Default::default() };
        let mut cursor = 0;
        let mut seen = [false; 41];
        for _ in 0..8 {
            let mut scan = Scan { listed: 40, addresses: (1..=40).collect(), ..Default::default() };
            scan.select(&[a], &mut cursor);
            assert_eq!(&scan.selected[..MOST], &scan.addresses[..MOST]);
            assert_eq!(scan.selected[MOST], 35);
            assert!(scan.selected.len() <= MOST + KEEP + ROTATE);
            for i in scan.selected { seen[i] = true; }
        }
        assert!(seen[1..].iter().all(|&v| v));
        let mut moved = Scan { listed: 40, addresses: (1..=40).rev().collect(), ..Default::default() };
        moved.select(&[a], &mut cursor);
        assert_eq!(moved.selected.iter().filter(|&&v| v == 35).count(), 1);
        let next = advance(&[a], &[a.last], Stamp::default(), false, |_, _| unreachable!());
        assert_eq!(next[0].instance, 77);
    }

    #[test]
    fn tail_budget_and_loss_reasons_are_distinct() {
        let mut scan = Scan { listed: 40, addresses: (1..=40).collect(), ..Default::default() };
        let mut was: Vec<_> = (17..=28).map(|at| Followed {
            last: Look { at, ..look(6) }, ..Default::default()
        }).collect();
        was.last_mut().unwrap().last.hash = 0x38a237c5;
        let mut cursor = 0;
        scan.select(&was, &mut cursor);
        assert_eq!(scan.selected[MOST], 28);
        assert_eq!(scan.pinned, KEEP);
        assert_eq!(scan.rotated, ROTATE);
        assert_eq!(scan.loss(28, &[]), "invalid_entry");
        assert_eq!(scan.loss(40, &[]), "sampling_gap");
        assert_eq!(scan.loss(41, &[]), "missing");
        scan.listed = 41;
        assert_eq!(scan.loss(41, &[]), "partial_list");
        scan.addresses.clear();
        scan.selected.clear();
        scan.select(&was, &mut cursor);
        assert_eq!(cursor, 0);
    }

    fn look(state: u32) -> Look {
        Look { at: 0x1000, hash: 0xABCD, state, ..Look::default() }
    }

    #[test]
    fn a_scene_read_from_its_bytes() {
        let mut b = [0u8; LEN];
        let put = |b: &mut [u8; LEN], o: usize, v: &[u8]| b[o - FROM..o - FROM + v.len()].copy_from_slice(v);
        put(&mut b, 0x5C, &0x1234_5678u32.to_le_bytes());
        put(&mut b, 0x43C, &4u32.to_le_bytes());
        put(&mut b, 0x4C, &[0x21]);
        put(&mut b, 0x80B, &[1]);
        put(&mut b, 0xAE0, &777u32.to_le_bytes());
        put(&mut b, 0x430, &999u64.to_le_bytes());
        let l = Look::from_bytes(0x50, &b);
        assert_eq!(
            l,
            Look { at: 0x50, hash: 0x1234_5678, state: 4, forced: true, loading: true, wait_from: 777, hold_from: 999 }
        );
    }

    /// The step out of state 4 says how long it waited and whether the
    /// title's 10 s ran out with an event still loading.
    #[test]
    fn a_forced_start_is_told_from_a_ready_one() {
        let mut was = Vec::new();
        let mut out = Vec::new();
        let waiting = Look { wait_from: 1_000, loading: true, ..look(4) };
        step(&mut was, &[waiting], 5_000, &mut out);
        assert!(out.is_empty(), "a scene first seen says nothing");
        step(&mut was, &[Look { forced: true, loading: true, ..look(5) }], 11_002, &mut out);
        assert_eq!(out, [Event::LeftWait { hash: 0xABCD, to: 5, waited: 10_002, forced: true, was_loading: true, loading: true }]);

        out.clear();
        let mut was = Vec::new();
        step(&mut was, &[waiting], 1_500, &mut out);
        step(&mut was, &[look(5)], 3_000, &mut out);
        assert_eq!(out, [Event::LeftWait { hash: 0xABCD, to: 5, waited: 2_000, forced: false, was_loading: true, loading: false }]);
    }

    #[test]
    fn holds_sections_and_ends() {
        let mut was = Vec::new();
        let mut out = Vec::new();
        step(&mut was, &[Look { hold_from: 20_000, loading: true, ..look(6) }], 20_010, &mut out);
        step(&mut was, &[look(6)], 25_100, &mut out);
        assert_eq!(out, [Event::Held { hash: 0xABCD, held: 5_100, loading: true }]);
        out.clear();
        step(&mut was, &[Look { wait_from: 25_100, ..look(8) }], 25_200, &mut out);
        step(&mut was, &[look(6)], 31_000, &mut out);
        assert_eq!(out, [Event::Sectioned { hash: 0xABCD, to: 6, waited: 5_900, loading: false }]);
        out.clear();
        step(&mut was, &[look(10)], 31_100, &mut out);
        assert_eq!(out, [Event::Ended { hash: 0xABCD, from: 6 }]);

        out.clear();
        let mut was = Vec::new();
        step(&mut was, &[look(2)], 0, &mut out);
        step(&mut was, &[look(10)], 16, &mut out);
        assert_eq!(out, [Event::Ended { hash: 0xABCD, from: 2 }]);
    }

    /// Another scene at a freed scene's address is another scene; one gone
    /// from the list is dropped.
    #[test]
    fn playback_loading_tracks_the_instance_through_clock_wrap_and_reuse() {
        let first = Look { loading: true, ..look(6) };
        let prior = advance(&[], &[look(5)], Stamp { frame: 1, clock: u32::MAX - 3 }, false, |_, _| {});
        let entered = advance(&prior, &[first], Stamp { frame: 2, clock: u32::MAX - 1 }, false, |_, _| {});
        let again = advance(&entered, &[first], Stamp { frame: 3, clock: 3 }, true, |_, _| {});
        let span = again[0].overlap.unwrap();
        assert_eq!(span.from, 5);
        assert!(span.partial);
        assert_eq!(elapsed(again[0].stamp.clock, span.start.clock), Some(5));
        assert_eq!(elapsed(7, 8), None);
        let end = advance(&again, &[look(10)], Stamp { frame: 4, clock: 5 }, false, |_, _| {});
        assert!(end[0].overlap.is_none());
        assert_eq!(end[0].instance, prior[0].instance);
        let reused = advance(&end, &[first], Stamp { frame: 5, clock: 6 }, false, |_, _| {});
        assert_ne!(end[0].instance, reused[0].instance);
        assert_eq!(reused[0].overlap.unwrap().from, 0);
    }

    #[test]
    fn a_new_scene_at_the_same_address_starts_over() {
        let mut was = Vec::new();
        let mut out = Vec::new();
        step(&mut was, &[Look { wait_from: 0, ..look(4) }], 100, &mut out);
        step(&mut was, &[Look { hash: 0x9999, ..look(5) }], 200, &mut out);
        assert!(out.is_empty());
        step(&mut was, &[], 300, &mut out);
        assert!(was.is_empty() && out.is_empty());
    }

    #[test]
    fn the_window_counts_against_the_titles_figures() {
        reset();
        for e in [
            Event::LeftWait { hash: 1, to: 5, waited: 10_001, forced: true, was_loading: true, loading: true },
            Event::LeftWait { hash: 2, to: 5, waited: 300, forced: false, was_loading: true, loading: false },
            Event::LeftWait { hash: 3, to: 10, waited: 400, forced: false, was_loading: true, loading: false },
            Event::Held { hash: 1, held: 5_001, loading: true },
            Event::Held { hash: 1, held: 800, loading: false },
            Event::Sectioned { hash: 1, to: 6, waited: 5_001, loading: true },
            Event::Ended { hash: 3, from: 2 },
        ] {
            count(&e);
        }
        assert_eq!(
            window(),
            Window {
                starts: 2,
                forced_starts: 1,
                started_loading: 1,
                longest_ready_wait_ms: 10_001,
                holds: 2,
                holds_let_go: 1,
                longest_hold_ms: 5_001,
                section_steps: 1,
                section_steps_late: 1,
                ends: 1,
                ends_unresolved: 1,
            }
        );
        assert!(window().is_empty());
    }

    #[test]
    fn late_and_forced_scenes_keep_their_lines_past_the_routine_quota() {
        let start = |waited, forced, loading| Event::LeftWait { hash: 1, to: 5, waited, forced, was_loading: false, loading };
        assert!(!notable(&start(400, false, false)), "a scene ready in 400 ms is routine");
        assert!(notable(&start(400, false, true)));
        assert!(notable(&start(400, true, false)));
        assert!(notable(&start(2_452, false, false)));
        assert!(notable(&Event::Held { hash: 1, held: 100, loading: false }));
        assert!(!notable(&Event::Sectioned { hash: 1, to: 9, waited: 300, loading: false }));
        assert!(notable(&Event::Sectioned { hash: 1, to: 9, waited: 5_001, loading: false }));
        assert!(notable(&Event::Ended { hash: 1, from: 2 }));
        assert!(!notable(&Event::Ended { hash: 1, from: 9 }));
    }

    #[test]
    fn the_routine_quota_is_a_minutes_and_comes_back_the_next() {
        let mut word = 0u64;
        for _ in 0..SAY_ROUTINE_A_MINUTE {
            let (ok, next) = routine_quota(word, 3);
            assert!(ok);
            word = next;
        }
        assert!(!routine_quota(word, 3).0, "the minute's quota is spent");
        let (ok, next) = routine_quota(word, 4);
        assert!(ok, "a new minute has its own");
        assert_eq!(next, (4u64 << 32) | 1);
    }
}
