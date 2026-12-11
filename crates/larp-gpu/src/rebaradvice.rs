//! A word on screen, once a session, when the title's graphics heap goes to
//! the card through the copy queue and that costs real time in play.
//!
//! Where the host has card memory the CPU maps (a D3D12 GPU upload heap,
//! which needs Resizable BAR, or NVIDIA's CPU-visible VRAM through NVAPI),
//! the fed heap is written in place (`crate::heapfeed`) and costs about
//! nothing. Without it every range the title announces is copied: on a
//! player's RTX 3060 with no upload heap (2026-12-11) 12,244 copies a frame
//! took 11.5 ms of the preparing thread, at 17.5 fps. The startup advisor
//! (`apps/larp/src/advisor.rs`) runs before the device exists and cannot
//! know this, so the word is said here, from what the frame lines measured:
//! after [`LINES`] lines in a row (about 30 s) of play where the fed heap
//! was copied and the copy queue's list took [`SLOW_MS`] a frame or more.
//! Not in menus or loading screens (few draws), nor while pipelines are
//! being made.
//!
//! What it says depends on why the memory was not there ([`Mapped`]): on a
//! discrete NVIDIA card with CVV not tried, that Resizable BAR is to be
//! turned on, and CVV in F10 if it already is (Windows before 24H2); with
//! CVV tried and a small BAR1, that Resizable BAR is off; otherwise
//! Resizable BAR / Smart Access Memory and Windows 11 24H2. Native Windows
//! only, on a card with memory of its own; `LARP_NO_ADVISOR=1` silences it.

use std::sync::{Mutex, OnceLock};

/// The copy queue's list, in ms a frame, from which the copies count.
const SLOW_MS: f64 = 3.0;

/// Fed heap copies a frame from which the list is taken for theirs.
const HEAP_COPIES: f64 = 500.0;

/// Periodic lines (about 5 s each) in a row of slow play before the word.
const LINES: u32 = 6;

/// Draws a frame under which a line is taken for a menu or a loading screen.
const PLAY_DRAWS: f64 = 1_000.0;

/// Dedicated card memory under which the adapter is taken for an
/// integrated one (no BAR to resize).
const DISCRETE_BYTES: u64 = 2 << 30;

/// How long the word shows.
const SHOW_MS: u64 = 15_000;

/// How the host came to have, or not have, card memory the CPU maps
/// (`Host::card_mapped_buffer_as`, decided once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mapped {
    /// A D3D12 GPU upload heap.
    GpuUpload,
    /// NVIDIA's CPU-visible VRAM (NVAPI) over an expanded BAR1.
    Cvv,
    /// CVV asked for, BAR1 no larger than 256 MiB.
    SmallBar { mib: u64 },
    /// Neither. `nvidia`: a discrete NVIDIA card; `cvv_tried`: CVV was
    /// asked for (F10 or `LARP_CVV`) and NVAPI could not tell its size.
    Neither { nvidia: bool, cvv_tried: bool },
}

static MAPPED: OnceLock<Mapped> = OnceLock::new();

/// Whether the adapter may have a BAR to resize (`dedicated`: its own
/// memory in bytes) under native Windows (`wine`).
static ELIGIBLE: OnceLock<bool> = OnceLock::new();

/// What the host decided (once; later calls are ignored), with the
/// adapter's own memory and whether the layer runs under Wine.
pub(crate) fn note(mapped: Mapped, dedicated: u64, wine: bool) {
    let _ = MAPPED.set(mapped);
    let _ = ELIGIBLE.set(!wine && dedicated >= DISCRETE_BYTES);
}

/// The hint's lines for `mapped` (each a locale key and its argument), or
/// none where the heap is written in place.
fn hint(mapped: Mapped) -> &'static [&'static str] {
    match mapped {
        Mapped::GpuUpload | Mapped::Cvv => &[],
        Mapped::SmallBar { .. } => &["overlay.rebar_small_bar"],
        Mapped::Neither { nvidia: true, cvv_tried: false } => &["overlay.rebar_hint", "overlay.rebar_hint_cvv"],
        Mapped::Neither { .. } => &["overlay.rebar_hint"],
    }
}

#[derive(Default)]
struct Watch {
    /// Lines in a row of slow play, and the sum of their list times.
    slow: u32,
    sum: f64,
    said: bool,
}

/// What one periodic line tells the watch (`list_ms`: the copy queue's list,
/// ms a frame; `heap_copies`: the fed heap's copies a frame): the mean list
/// time over the lines when the word is due now (once).
fn due(w: &mut Watch, list_ms: f64, heap_copies: f64, draws: f64, making: u64) -> Option<f64> {
    if w.said {
        return None;
    }
    if draws < PLAY_DRAWS || making != 0 {
        // A menu, a loading screen or a batch of pipelines between: not
        // counted, and the run goes on after it.
        return None;
    }
    if list_ms < SLOW_MS || heap_copies < HEAP_COPIES {
        (w.slow, w.sum) = (0, 0.0);
        return None;
    }
    w.slow += 1;
    w.sum += list_ms;
    if w.slow < LINES {
        return None;
    }
    w.said = true;
    Some(w.sum / f64::from(w.slow))
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { slow: 0, sum: 0.0, said: false });

fn silenced() -> bool {
    std::env::var("LARP_NO_ADVISOR").is_ok_and(|v| v.trim() == "1")
}

/// The periodic line's figures (`crate::host`): the copy queue's list in ms a
/// frame, the fed heap's copies a frame, the draws a frame and the pipelines
/// being made. Says the word when it is due.
pub(crate) fn look(list_ms: f64, heap_copies: f64, draws: f64, making: u64) {
    let Some(&mapped) = MAPPED.get() else { return };
    let keys = hint(mapped);
    if keys.is_empty() || !ELIGIBLE.get().copied().unwrap_or(false) || crate::heapfeed::in_place_on() {
        return;
    }
    let mean = {
        let mut w = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        due(&mut w, list_ms, heap_copies, draws, making)
    };
    let Some(mean) = mean else { return };
    if silenced() {
        return;
    }
    let ms = format!("{mean:.0}");
    tracing::info!(
        ?mapped,
        ms = %ms,
        "the fed graphics heap goes up through the copy queue at about {ms} ms a frame of the preparing thread: no card \
         memory the CPU maps (said on screen once: Resizable BAR)"
    );
    let mut lines = vec![larp_core::i18n::format("overlay.rebar_copies", &[&ms])];
    lines.extend(keys.iter().map(|&key| match mapped {
        Mapped::SmallBar { mib } => larp_core::i18n::format(key, &[&mib]),
        _ => larp_core::i18n::text(key).to_owned(),
    }));
    crate::overlay::notice(&lines, SHOW_MS);
}

#[cfg(test)]
mod tests {
    use super::{LINES, Mapped, Watch, due, hint};

    /// Lines of play (2,000 draws, no pipelines being made) with the
    /// copy queue's list at `ms` and `copies` fed heap copies a frame.
    fn play(w: &mut Watch, ms: f64, copies: f64, lines: u32) -> Option<f64> {
        let mut said = None;
        for _ in 0..lines {
            said = said.or(due(w, ms, copies, 2_000.0, 0));
        }
        said
    }

    #[test]
    fn slow_copies_in_play_are_said_once_after_half_a_minute() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 11.5, 12_244.0, LINES - 1), None, "not before the lines");
        let mean = due(&mut w, 5.5, 8_000.0, 2_000.0, 0).expect("due on the last line");
        assert!((mean - (11.5 * f64::from(LINES - 1) + 5.5) / f64::from(LINES)).abs() < 1e-9);
        assert_eq!(play(&mut w, 11.5, 12_244.0, LINES * 3), None, "once a session");
    }

    #[test]
    fn fast_lists_or_few_heap_copies_are_not_said_and_start_the_count_again() {
        assert_eq!(play(&mut Watch::default(), 0.8, 0.0, LINES * 2), None, "written in place: no heap copies");
        assert_eq!(play(&mut Watch::default(), 2.0, 9_000.0, LINES * 2), None, "copies that cost little");
        assert_eq!(play(&mut Watch::default(), 6.0, 100.0, LINES * 2), None, "the list's time is other copies'");
        let mut w = Watch::default();
        play(&mut w, 11.5, 12_244.0, LINES - 1);
        assert_eq!(due(&mut w, 1.0, 12_244.0, 2_000.0, 0), None);
        assert_eq!(play(&mut w, 11.5, 12_244.0, LINES - 1), None, "the count started again");
        assert!(play(&mut w, 11.5, 12_244.0, 1).is_some());
    }

    #[test]
    fn menus_loading_and_pipelines_being_made_do_not_count_nor_break_the_run() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 11.5, 12_244.0, LINES - 1), None);
        assert_eq!(due(&mut w, 0.5, 0.0, 50.0, 0), None, "a menu");
        assert_eq!(due(&mut w, 0.5, 0.0, 3_000.0, 40_000), None, "a batch of pipelines");
        assert!(due(&mut w, 11.5, 12_244.0, 2_000.0, 0).is_some(), "the run went on past them");
    }

    #[test]
    fn the_hint_follows_why_there_is_no_mapped_memory() {
        assert!(hint(Mapped::GpuUpload).is_empty());
        assert!(hint(Mapped::Cvv).is_empty());
        assert_eq!(hint(Mapped::SmallBar { mib: 256 }), ["overlay.rebar_small_bar"]);
        assert_eq!(
            hint(Mapped::Neither { nvidia: true, cvv_tried: false }),
            ["overlay.rebar_hint", "overlay.rebar_hint_cvv"],
            "CVV in F10 is worth a try"
        );
        assert_eq!(hint(Mapped::Neither { nvidia: true, cvv_tried: true }), ["overlay.rebar_hint"]);
        assert_eq!(hint(Mapped::Neither { nvidia: false, cvv_tried: false }), ["overlay.rebar_hint"]);
    }
}
