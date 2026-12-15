//! What the title's pause reasons (`g_sys_pause_q`, [`super::STREAMING_PAUSE`]
//! one of its bits) were when the pool refused a hand-out and when a loan was
//! decided. Diagnostics only: no decision reads anything kept here.
//!
//! Test 42 had no line of a loan in a run of 86 minutes with the pool at its
//! lowered budget, so the streaming pause was never seen at a refusal. This
//! tells which: the byte never changing at all, its other bits only, or bit
//! 1 held at other times than the refusals.
//!
//! The byte is looked at where the pager settles the budget (every hand-out
//! and release, under the title's pager lock), so a change shows at the next
//! hand-out or release after it, not at the title's own write.
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};

/// A refusal's class by the pause byte at its time: none held, the streaming
/// pause held (with others or not), only other kinds held.
pub(super) const NONE: usize = 0;
pub(super) const STREAMING: usize = 1;
pub(super) const OTHER: usize = 2;

pub(super) fn class(byte: u8) -> usize {
    if byte & super::STREAMING_PAUSE != 0 {
        STREAMING
    } else if byte != 0 {
        OTHER
    } else {
        NONE
    }
}

/// What a call of `Locked::lend` found ([`lent`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lend {
    /// No streaming pause held, or no budget lowered.
    Off = 0,
    /// The pause held with no figures of the card.
    Blind = 1,
    /// The hand-out fit once the budget was settled.
    Fits = 2,
    /// The budget was raised for it.
    Lent = 3,
    /// The pause held, past its ceiling.
    OverCeiling = 4,
}

/// Budget refusals by [`class`] since the last window line.
static REFUSED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// `lend` calls by [`Lend`] since the last window line.
static LENDS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The byte as last seen, the frame it was first seen at, the budget
/// refusals since then, and the changes seen since the last window line
/// and since the start.
static LAST: AtomicU8 = AtomicU8::new(0);
static SINCE: AtomicU64 = AtomicU64::new(0);
static STRETCH_REFUSED: AtomicU64 = AtomicU64::new(0);
static CHANGES: AtomicU64 = AtomicU64::new(0);
static CHANGES_ALL: AtomicU64 = AtomicU64::new(0);
/// Changes said one by one at most: after them only the window line counts.
const SAY_AT_MOST: u64 = 256;

/// A budget refusal with the pause byte `byte` at its time.
pub(super) fn refused(byte: u8) {
    REFUSED[class(byte)].fetch_add(1, Relaxed);
    STRETCH_REFUSED.fetch_add(1, Relaxed);
}

pub(super) fn lent(outcome: Lend) {
    LENDS[outcome as usize].fetch_add(1, Relaxed);
}

/// A change of the byte from one value to another: the frame it was first
/// seen at, how long the old value was seen and the refusals in that time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Change {
    pub from: u8,
    pub to: u8,
    pub frame: u64,
    pub held_frames: u64,
    pub refusals: u64,
}

/// The byte seen at `frame` (under the title's pager lock): the change it is,
/// if it is one. Unchanged, a relaxed load only.
pub(super) fn seen(byte: u8, frame: u64) -> Option<Change> {
    if LAST.load(Relaxed) == byte {
        return None;
    }
    let from = LAST.swap(byte, Relaxed);
    if from == byte {
        return None;
    }
    let held_frames = frame.saturating_sub(SINCE.swap(frame, Relaxed));
    let refusals = STRETCH_REFUSED.swap(0, Relaxed);
    CHANGES.fetch_add(1, Relaxed);
    Some(Change { from, to: byte, frame, held_frames, refusals })
}

/// [`seen`], with the change said (at most [`SAY_AT_MOST`] of them).
pub(super) fn look(byte: u8, frame: u64) {
    let Some(c) = seen(byte, frame) else { return };
    if CHANGES_ALL.fetch_add(1, Relaxed) < SAY_AT_MOST {
        tracing::info!(
            frame = c.frame,
            from = %format_args!("{:#04x}", c.from),
            to = %format_args!("{:#04x}", c.to),
            held_frames = c.held_frames,
            budget_refusals = c.refusals,
            "streamed memory: the title's pause reasons changed (bit 1 is the streaming pause the loan goes by)"
        );
    }
}

/// The counts of one window, each taken back to zero, and the byte now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Window {
    pub refused: [u64; 3],
    pub lends: [u64; 5],
    pub changes: u64,
    pub now: u8,
}

pub(super) fn window() -> Window {
    Window {
        refused: REFUSED.each_ref().map(|c| c.swap(0, Relaxed)),
        lends: LENDS.each_ref().map(|c| c.swap(0, Relaxed)),
        changes: CHANGES.swap(0, Relaxed),
        now: LAST.load(Relaxed),
    }
}

impl Window {
    pub fn is_empty(&self) -> bool {
        self.refused.iter().chain(&self.lends).all(|&n| n == 0) && self.changes == 0 && self.now == 0
    }
}

/// The categories whose use stands at or over a budget not zero (bit `i` for
/// category `i`): those the title's fit thins (it marks one under its budget
/// with `used < budget`). Its own count adds loads not yet in and takes
/// releases not yet out, which the log cannot see.
pub(super) fn over_mask(used: &[u64], budget: &[u64]) -> u16 {
    used.iter()
        .zip(budget)
        .take(16)
        .enumerate()
        .filter(|&(_, (&u, &b))| b != 0 && u >= b)
        .fold(0, |m, (i, _)| m | 1 << i)
}

/// Each category's use as a percentage of its budget, `-` for a budget of
/// zero, comma separated.
pub(super) fn fill(used: &[u64], budget: &[u64]) -> String {
    used.iter()
        .zip(budget)
        .map(|(&u, &b)| if b == 0 { "-".to_owned() } else { (u128::from(u) * 100 / u128::from(b)).to_string() })
        .collect::<Vec<_>>()
        .join(",")
}

/// The frame of the latest refusal of each sampled shape (`super::RETRIES`'
/// slots), 0 once it was counted as given up.
///
/// A slot is no single request: the title hands its pager a resource map
/// that lives on the stack of the caller (`+0x501_4330`, `[rsp+0x20]`), the
/// same address for every request a thread makes from there. So a slot
/// follows requests of one call site and one shape (size, slots, chunks),
/// one after another: an open wait is the time since one of them was first
/// refused, and given up means none of that shape was refused again.
static LAST_REFUSED: [AtomicU32; 4096] = [const { AtomicU32::new(0) }; 4096];
/// The pause bytes seen at a sampled shape's refusals, or'ed from its first.
static SEEN_REFUSED: [AtomicU8; 4096] = [const { AtomicU8::new(0) }; 4096];

/// Silence after which a sampled shape refused and never admitted since is
/// counted as given up.
pub(super) const GIVEN_UP_FRAMES: u32 = 60;
/// The age from which a sampled map still refused counts as a long wait,
/// as the admissions line's (30 frames).
pub(super) const LONG_FRAMES: u32 = 30;

/// A sampled shape in `slot` refused at `frame` with the pause byte `byte`;
/// `first`: its first refusal (a new wait in the slot).
pub(super) fn sample_refused(slot: usize, frame: u32, byte: u8, first: bool) {
    LAST_REFUSED[slot].store(frame.max(1), Relaxed);
    if first {
        SEEN_REFUSED[slot].store(byte, Relaxed);
    } else {
        SEEN_REFUSED[slot].fetch_or(byte, Relaxed);
    }
}

/// The pause bytes seen at the refusals of the sampled shape in `slot`.
pub(super) fn sample_seen(slot: usize) -> u8 {
    SEEN_REFUSED[slot].load(Relaxed)
}

/// Sampled shapes whose wait is still open at `now`: refused within
/// [`GIVEN_UP_FRAMES`] and waiting [`LONG_FRAMES`] or more (`long`, with the
/// oldest's age `oldest`), and those silent longer and never admitted
/// (`given_up`, each counted once).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Open {
    pub long: u64,
    pub oldest: u32,
    pub given_up: u64,
    pub given_up_long: u64,
}

/// `stamps`: the sampled shapes' slots (`super::RETRIES`: the tag above, the
/// first refusal's frame below; 0 when none waits).
pub(super) fn open(stamps: &[AtomicU64], now: u32) -> Open {
    let mut o = Open::default();
    for (slot, stamp) in stamps.iter().enumerate() {
        let stamp = stamp.load(Relaxed);
        if stamp == 0 {
            continue;
        }
        let last = LAST_REFUSED[slot].load(Relaxed);
        if last == 0 {
            continue;
        }
        let age = now.wrapping_sub(stamp as u32);
        if now.wrapping_sub(last) > GIVEN_UP_FRAMES {
            // A refusal in between keeps its fresh frame.
            if LAST_REFUSED[slot].compare_exchange(last, 0, Relaxed, Relaxed).is_ok() {
                o.given_up += 1;
                if last.wrapping_sub(stamp as u32) >= LONG_FRAMES {
                    o.given_up_long += 1;
                }
            }
        } else if age >= LONG_FRAMES {
            o.long += 1;
            o.oldest = o.oldest.max(age);
        }
    }
    o
}

#[cfg(test)]
pub(super) fn reset() {
    LAST.store(0, Relaxed);
    SINCE.store(0, Relaxed);
    STRETCH_REFUSED.store(0, Relaxed);
    let _ = window();
    for c in &LAST_REFUSED {
        c.store(0, Relaxed);
    }
    for c in &SEEN_REFUSED {
        c.store(0, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_are_classed_by_the_pause_byte() {
        assert_eq!(class(0), NONE);
        assert_eq!(class(1), OTHER);
        assert_eq!(class(0x80), OTHER);
        assert_eq!(class(super::super::STREAMING_PAUSE), STREAMING);
        assert_eq!(class(super::super::STREAMING_PAUSE | 1), STREAMING);
    }

    #[test]
    fn categories_at_their_budget_are_marked_and_filled() {
        const M: u64 = 1 << 20;
        // B L62's lowered budgets (rounded) with uses around them.
        let budget = [672 * M, 62 * M, 65 * M, 52 * M, 65 * M, 10 * M, 5 * M, 10 * M, M / 2, 0];
        let used = [700 * M, 31 * M, 65 * M, 0, 64 * M, 10 * M, 6 * M, 0, M / 2, 3 * M];
        assert_eq!(over_mask(&used, &budget), 0b1_0110_0101);
        assert_eq!(fill(&used, &budget), "104,50,100,0,98,100,120,0,100,-");
        assert_eq!(over_mask(&[0; 10], &[0; 10]), 0);
    }

    #[test]
    fn a_change_carries_its_stretch_and_its_refusals() {
        let _serial = crate::pager::tests::serial();
        reset();
        assert_eq!(seen(0, 10), None);
        refused(0);
        refused(0);
        let c = seen(2, 110).expect("0 -> 2 is a change");
        assert_eq!((c.from, c.to, c.frame, c.held_frames, c.refusals), (0, 2, 110, 110, 2));
        assert_eq!(seen(2, 120), None);
        refused(2);
        let c = seen(0, 150).expect("2 -> 0 is a change");
        assert_eq!((c.held_frames, c.refusals), (40, 1));
        let w = window();
        assert_eq!(w.refused, [2, 1, 0]);
        assert_eq!(w.changes, 2);
        assert_eq!(w.now, 0);
        assert!(window().is_empty());
        reset();
    }

    #[test]
    fn open_waits_are_long_or_given_up_once() {
        let _serial = crate::pager::tests::serial();
        reset();
        let stamps: Vec<AtomicU64> = (0..4).map(|_| AtomicU64::new(0)).collect();
        let stamp = |slot: usize, tag: u64, first: u32| stamps[slot].store((tag << 32) | u64::from(first), Relaxed);
        // Slot 0: refused from 100 to 200, still refused: a long open wait.
        stamp(0, 7, 100);
        sample_refused(0, 100, 0, true);
        sample_refused(0, 200, 2, false);
        // Slot 1: refused from 100 to 140, then nothing: given up, long.
        stamp(1, 8, 100);
        sample_refused(1, 100, 0, true);
        sample_refused(1, 140, 0, false);
        // Slot 2: refused once at 180, ten frames: open, not long.
        stamp(2, 9, 180);
        sample_refused(2, 180, 1, true);
        // Slot 3: refused at 100 and admitted (its stamp back to zero).
        sample_refused(3, 100, 0, true);
        let o = open(&stamps, 205);
        assert_eq!(o, Open { long: 1, oldest: 105, given_up: 1, given_up_long: 1 });
        assert_eq!(sample_seen(0), 2);
        assert_eq!(sample_seen(2), 1);
        // A wait given up is counted once; a refusal again reopens it.
        assert_eq!(open(&stamps, 206).given_up, 0);
        sample_refused(1, 300, 0, false);
        // At 301 slot 1 waits again (201 frames); slots 0 and 2 are silent
        // past 60 frames, slot 0 after a long wait, slot 2 after one refusal.
        assert_eq!(open(&stamps, 301), Open { long: 1, oldest: 201, given_up: 2, given_up_long: 1 });
        reset();
    }
}
