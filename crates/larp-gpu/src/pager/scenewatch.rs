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

/// The scenes followed at once (the list held 1–3 in the bytes' callers).
const MOST: usize = 16;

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

/// One scene followed: its last look.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Followed {
    last: Look,
}

/// The steps between the last looks (`was`) and these (`now`), with the
/// title's clock `clock`; `was` becomes `now`. A scene gone from the list is
/// dropped with nothing said.
pub(super) fn step(was: &mut Vec<Followed>, now: &[Look], clock: u32, out: &mut Vec<Event>) {
    let mut next = Vec::with_capacity(now.len());
    for l in now {
        let prev = was.iter().find(|f| f.last.at == l.at && f.last.hash == l.hash).map(|f| f.last);
        if let Some(p) = prev {
            let since = |from: u64| clock.wrapping_sub(from as u32);
            if p.state != l.state {
                match p.state {
                    4 => out.push(Event::LeftWait {
                        hash: l.hash,
                        to: l.state,
                        waited: since(u64::from(p.wait_from)),
                        forced: l.forced,
                        was_loading: p.loading,
                        loading: l.loading,
                    }),
                    8 => out.push(Event::Sectioned {
                        hash: l.hash,
                        to: l.state,
                        waited: since(u64::from(p.wait_from)),
                        loading: p.loading,
                    }),
                    _ => {}
                }
                if l.state == 10 {
                    out.push(Event::Ended { hash: l.hash, from: p.state });
                }
            }
            if p.hold_from != 0 && l.hold_from != p.hold_from {
                out.push(Event::Held { hash: l.hash, held: since(p.hold_from), loading: p.loading });
            }
        }
        next.push(Followed { last: *l });
    }
    *was = next;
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
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let minute = (START.get_or_init(std::time::Instant::now).elapsed().as_secs() / 60) as u32;
    let mut said = false;
    let _ = quota.fetch_update(Relaxed, Relaxed, |was| {
        let (ok, next) = routine_quota(was, minute);
        said = ok;
        ok.then_some(next)
    });
    said
}

static FOLLOWED: Mutex<Vec<Followed>> = Mutex::new(Vec::new());

/// Reads `len` bytes of title memory at `at` into `dst`, false if a page
/// faulted.
fn read(at: usize, dst: &mut [u8]) -> bool {
    at != 0 && crate::safecopy::copy_known(at as *const u8, dst.as_mut_ptr(), dst.len())
}

/// The scenes in the title's list now, as read (`list`: the list's pointer
/// in the image).
fn looks(list: usize) -> Vec<Look> {
    let mut head = [0u8; 8];
    if !read(list, &mut head) {
        return Vec::new();
    }
    let at = usize::from_le_bytes(head);
    let mut hdr = [0u8; 0x28];
    if !read(at, &mut hdr) {
        return Vec::new();
    }
    let n = (u32::from_le_bytes(hdr[0x1C..0x20].try_into().unwrap()) as usize).min(MOST);
    let array = usize::from_le_bytes(hdr[0x20..0x28].try_into().unwrap());
    let mut ptrs = [0u8; MOST * 8];
    if n == 0 || !read(array, &mut ptrs[..n * 8]) {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n);
    let mut b = [0u8; LEN];
    for i in 0..n {
        let scene = usize::from_le_bytes(ptrs[i * 8..i * 8 + 8].try_into().unwrap());
        if scene == 0 || !read(scene + FROM, &mut b) {
            continue;
        }
        let l = Look::from_bytes(scene, &b);
        if (1..=10).contains(&l.state) {
            out.push(l);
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
    let Ok(mut was) = FOLLOWED.try_lock() else { return };
    let mut clock = [0u8; 4];
    if !read(clock_at, &mut clock) {
        return;
    }
    let clock = u32::from_le_bytes(clock);
    let now = looks(list);
    if now.is_empty() && was.is_empty() {
        return;
    }
    // A scene can already be in 5 or 6 when first sampled. Leaving 4
    // does not date playback, and ending a different scene cannot date it
    // either. Keep these observations apart from the wait/timeout counts.
    static SAID_STATES: AtomicU64 = AtomicU64::new(0);
    let mut states = Vec::new();
    for l in now.iter().filter(|l| matches!(l.state, 5 | 6)) {
        let from = was.iter().find(|f| f.last.at == l.at && f.last.hash == l.hash).map_or(0, |f| f.last.state);
        if from != l.state && routine_line(&SAID_STATES) {
            states.push((l.hash, from, l.state, l.loading));
        }
    }
    let mut events = Vec::new();
    step(&mut was, &now, clock, &mut events);
    drop(was);
    for (hash, from, state, loading) in states {
        tracing::info!(
            frame = crate::frame::current(), scene = %format_args!("{hash:#010x}"), from, state, loading,
            title_clock_ms = clock,
            "cutscene: state observed (from 0 means first seen, 6 is playing)"
        );
    }
    for e in &events {
        count(e);
        if !may_say(e) {
            continue;
        }
        let (used, budget, starved) = pool();
        let mb = |b: u64| b >> 20;
        let frame = crate::frame::current();
        match *e {
            Event::LeftWait { hash, to, waited, forced, was_loading, loading } => tracing::info!(
                frame, scene = %format_args!("{hash:#010x}"), to, waited_ms = waited, forced, was_loading, loading,
                pool_used_mb = mb(used), pool_budget_mb = mb(budget), pool_starved = starved,
                "cutscene: a scene left its wait for what it needs ({}; the title starts it anyway past {} ms)",
                if forced { "forced, the wait ran out" } else { "no timeout flag" }, READY_WAIT_MS
            ),
            Event::Held { hash, held, loading } => tracing::info!(
                frame, scene = %format_args!("{hash:#010x}"), held_ms = held, loading,
                pool_used_mb = mb(used), pool_budget_mb = mb(budget), pool_starved = starved,
                "cutscene: a playing scene held its time for late data ({}; the title lets it run past {} ms)",
                if held > HOLD_MS { "let go" } else { "the data came" }, HOLD_MS
            ),
            Event::Sectioned { hash, to, waited, loading } => tracing::info!(
                frame, scene = %format_args!("{hash:#010x}"), to, waited_ms = waited, loading,
                pool_used_mb = mb(used), pool_budget_mb = mb(budget), pool_starved = starved,
                "cutscene: a scene stepped to another section"
            ),
            Event::Ended { hash, from } => tracing::info!(
                frame, scene = %format_args!("{hash:#010x}"), from,
                "cutscene: a scene ended{}",
                if from == 2 { " before it loaded (it did not resolve)" } else { "" }
            ),
        }
    }
}

#[cfg(test)]
pub(super) fn reset() {
    for c in &COUNTS {
        c.store(0, Relaxed);
    }
    FOLLOWED.lock().unwrap().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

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
