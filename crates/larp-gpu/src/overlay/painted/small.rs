//! The small performance panel: a pill of glass with one line, the frame rate (and with frame
//! generation the rate shown), then unless hidden the frame time, the 1 % low and the card's
//! memory.

use super::super::panels::{self, Part};
use super::canvas::{Align, Canvas};
use super::paint::{O_AMBER, O_CORAL, O_GLOW, O_LABEL, O_WHITE, Snapshot};

/// The reference's height: layouts are drawn for a screen of this many pixels and scaled to the
/// screen's own.
const REF_H: f32 = 941.0;

/// Reference units to pixels for a screen `height` high.
pub(super) fn scale(height: u32) -> f32 {
    (height as f32 / REF_H).max(0.5)
}

/// The colour of the card's memory in use, by its share of the budget.
fn memory(used: u64, budget: u64) -> [u8; 3] {
    match used as f64 / budget as f64 {
        r if r > 1.04 => O_CORAL,
        r if r > 0.94 => O_AMBER,
        _ => O_WHITE,
    }
}

pub(super) fn paint(s: &Snapshot, height: u32) -> Canvas {
    let k = scale(height) * panels::scale();
    // Groups of a figure and its unit; a wider gap between groups than inside them.
    let mut groups: Vec<Vec<(String, bool, [u8; 3])>> =
        vec![vec![(format!("{:.0}", s.fps), true, O_WHITE), ("FPS".into(), false, O_LABEL)]];
    if s.generation.0 > 1 {
        groups.push(vec![("FG".into(), false, O_LABEL), (format!("{:.0}", s.screen_fps), true, O_GLOW)]);
    }
    if panels::shows(Part::SmallDetail) {
        groups.push(vec![(format!("{:.1}", s.frame_ms), true, O_WHITE), ("ms".into(), false, O_LABEL)]);
        if s.counted {
            groups.push(vec![("1 %".into(), false, O_LABEL), (format!("{:.0}", s.low1_fps), true, O_WHITE)]);
        }
        if let Some((used, budget)) = s.vram
            && budget > 0
        {
            let gb = used as f64 / f64::from(1u32 << 30);
            groups.push(vec![
                ("VRAM".into(), false, O_LABEL),
                (format!("{gb:.1}"), true, memory(used, budget)),
                ("GB".into(), false, O_LABEL),
            ]);
        }
    }
    let (pad, h, base) = (15.0, 32.0, 21.5);
    // The first figure is the one looked for: larger than the rest.
    let size = |group: usize, figure: bool| match (group, figure) {
        (0, true) => 20.0,
        (_, true) => 15.0,
        _ => 13.5,
    };
    let mut c = Canvas::new(1, 1);
    let mut places = Vec::new();
    let mut x = pad * k;
    for (n, group) in groups.iter().enumerate() {
        x += if n > 0 { 15.0 * k } else { 0.0 };
        for (i, (text, figure, colour)) in group.iter().enumerate() {
            x += if i > 0 { 4.5 * k } else { 0.0 };
            let (size, weight) = (size(n, *figure) * k, if *figure { 600 } else { 400 });
            places.push((x, size, weight, *colour, text));
            // (A mask is four pixels wider than its letters.)
            x += c.measure(size, weight, text) - 4.0;
        }
    }
    c = Canvas::new((x + pad * k).ceil() as u32, (h * k).ceil() as u32);
    c.k = k;
    for (x, size, weight, colour, text) in places {
        c.write(x, base * k, size, weight, colour, Align::Left, text);
    }
    c
}
