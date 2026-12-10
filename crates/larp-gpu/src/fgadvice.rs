//! A word on screen, once a session, when frame generation of 3x or more
//! runs from a low frame rate of the title's own.
//!
//! With 3 or more frames generated to each of the title's, every generated
//! frame bridges the time between two of the title's: at about 19 of them a
//! second (a player's RTX 5070 at 1440p with DLSS at native resolution and
//! 4x, 2026-12-10) that is about 52 ms, and thin moving things, leaves above
//! all, leave trails (ghosting, seen in their recording). The vsync they
//! asked for removes tearing, not that. The word says the title's frame rate
//! and suggests 2x or a lighter upscaling mode (both in F10).
//!
//! It is said after [`LINES`] periodic lines in a row (about 30 s) of play
//! under [`LOW_BASE_FPS`]: not in menus or loading screens (few draws), nor
//! while pipelines are being made (the first start's batches hold the frame
//! rate down for minutes).

use std::sync::Mutex;

/// The title's own frame rate under which 3x or more is advised against.
const LOW_BASE_FPS: f64 = 40.0;

/// Periodic lines (about 5 s each) in a row of play under it before the word.
const LINES: u32 = 6;

/// Draws a frame under which a line is taken for a menu or a loading screen.
const PLAY_DRAWS: f64 = 1_000.0;

/// How long the word shows.
const SHOW_MS: u64 = 12_000;

#[derive(Default)]
struct Watch {
    /// Lines in a row of play with 3x or more under the frame rate, and the
    /// sum of their frame rates.
    low: u32,
    sum: f64,
    said: bool,
}

/// What one periodic line tells the watch (`generated`: frames generated to
/// each of the title's, 0 with frame generation off): the title's mean frame
/// rate over the lines when the word is due now (once).
fn due(w: &mut Watch, fps: f64, generated: u32, draws: f64, making: u64) -> Option<f64> {
    if w.said {
        return None;
    }
    let playing = draws >= PLAY_DRAWS && making == 0;
    if !playing {
        // A menu or a loading screen between: no line of it counts, and
        // the run of low lines goes on after it.
        return None;
    }
    if generated < 2 || fps >= LOW_BASE_FPS {
        (w.low, w.sum) = (0, 0.0);
        return None;
    }
    w.low += 1;
    w.sum += fps;
    if w.low < LINES {
        return None;
    }
    w.said = true;
    Some(w.sum / f64::from(w.low))
}

static WATCH: Mutex<Watch> = Mutex::new(Watch { low: 0, sum: 0.0, said: false });

/// The periodic line's figures (`crate::host`): the title's frame rate, its
/// draws a frame and the pipelines being made. Says the word when it is due.
pub(crate) fn look(fps: f64, draws: f64, making: u64) {
    let generated = crate::dlssfg::generated_each();
    let base = {
        let mut w = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        due(&mut w, fps, generated, draws, making)
    };
    let Some(base) = base else { return };
    let times = generated + 1;
    let base = base.round() as u32;
    tracing::info!(
        times,
        base,
        "frame generation: {times}x from about {base} frames a second of the title's own; moving edges may leave trails \
         (said on screen once: 2x or a lighter upscaling mode)"
    );
    crate::overlay::notice(
        &[
            larp_core::i18n::format("overlay.fg_low_base", &[&times, &base]),
            larp_core::i18n::text("overlay.fg_low_base_hint").to_owned(),
        ],
        SHOW_MS,
    );
}

#[cfg(test)]
mod tests {
    use super::{LINES, Watch, due};

    /// Lines of play (2,000 draws, no pipelines being made).
    fn play(w: &mut Watch, fps: f64, generated: u32, lines: u32) -> Option<f64> {
        let mut said = None;
        for _ in 0..lines {
            said = said.or(due(w, fps, generated, 2_000.0, 0));
        }
        said
    }

    #[test]
    fn three_x_or_more_from_a_low_frame_rate_is_said_once_after_half_a_minute() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 19.0, 3, LINES - 1), None, "not before the lines");
        assert_eq!(due(&mut w, 21.0, 3, 2_000.0, 0), Some((19.0 * f64::from(LINES - 1) + 21.0) / f64::from(LINES)));
        assert_eq!(play(&mut w, 19.0, 3, LINES * 3), None, "once a session");
        let mut w = Watch::default();
        assert!(play(&mut w, 30.0, 2, LINES).is_some(), "3x counts as well as 4x");
    }

    #[test]
    fn two_x_or_off_or_a_high_frame_rate_is_not_said() {
        assert_eq!(play(&mut Watch::default(), 19.0, 1, LINES * 2), None, "2x is the advice");
        assert_eq!(play(&mut Watch::default(), 19.0, 0, LINES * 2), None, "off");
        assert_eq!(play(&mut Watch::default(), 45.0, 3, LINES * 2), None, "the title fast enough");
    }

    #[test]
    fn menus_loading_and_pipelines_being_made_do_not_count_and_a_fast_line_starts_again() {
        let mut w = Watch::default();
        assert_eq!(play(&mut w, 19.0, 3, LINES - 1), None);
        // A menu (few draws) and a first start's batch: not counted, not a break.
        assert_eq!(due(&mut w, 60.0, 3, 50.0, 0), None);
        assert_eq!(due(&mut w, 12.0, 3, 3_000.0, 40_000), None);
        assert!(due(&mut w, 19.0, 3, 2_000.0, 0).is_some(), "the run went on past them");
        // A line of play fast enough starts the count again.
        let mut w = Watch::default();
        play(&mut w, 19.0, 3, LINES - 1);
        assert_eq!(due(&mut w, 50.0, 3, 2_000.0, 0), None);
        assert_eq!(play(&mut w, 19.0, 3, LINES - 1), None);
        assert!(play(&mut w, 19.0, 3, 1).is_some());
    }
}
