//! The medium performance panel, painted: the rows [`super::super::perf`] makes, as the text
//! panel had them, in the small panel's letters on the same glass. A pool's own bar is left out:
//! the stacked one above the pools has every part in the same colours.

use super::super::{Band, Panel, Tone, panels};
use super::canvas::{Align, Canvas};
use super::paint::{O_AMBER, O_CORAL, O_GLOW, O_LABEL, O_WHITE};
use super::small::scale;

const PAD: f32 = 18.0;
const ROW: f32 = 19.5;
const HEAD: f32 = 46.0;
const GRAPH: f32 = 46.0;
const METER: f32 = 15.0;
const TEXT: f32 = 13.5;
/// Between a label and its value, and the least width of the rows.
const GAP: f32 = 18.0;
const LEAST: f32 = 268.0;

fn ink(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Dim => O_LABEL,
        Tone::Fixed => O_AMBER,
        Tone::Rgb(c) => c,
        _ => O_WHITE,
    }
}

/// Whether a thin line sets the row off from those before it: the card's rows and the pipelines'.
fn ruled(label: &str) -> bool {
    label == "GPU" || label == larp_core::i18n::text("perf.pipelines")
}

/// Paints `panel`, at least `widest` pixels wide (its width so far, so that it does not narrow
/// again as a figure loses a digit).
pub(super) fn paint(panel: &Panel, height: u32, widest: u32) -> Canvas {
    let k = scale(height) * panels::scale();
    let mut c = Canvas::new(1, 1);
    let mut room = LEAST * k;
    let mut tall = 2.0 * PAD;
    for row in &panel.rows {
        tall += match &row.band {
            Band::Head => HEAD,
            Band::Bars(_) => GRAPH,
            Band::Meter { thick, .. } if *thick > 2 => METER,
            Band::Meter { .. } => 0.0,
            Band::Rule => 9.0,
            _ => {
                let widths: f32 = row.spans.iter().map(|s| c.measure(TEXT * k, 400, &s.text)).sum();
                // (The dot before a pool's name.)
                room = room.max(widths + (GAP + 12.0) * k);
                ROW + if row.spans.first().is_some_and(|s| ruled(&s.text)) { 9.0 } else { 0.0 }
            }
        };
    }
    let w = ((room + 2.0 * PAD * k).ceil() as u32).max(widest);
    c = Canvas::new(w, (tall * k).ceil() as u32);
    c.k = k;
    let (left, right) = (PAD * k, w as f32 - PAD * k);
    let mut y = PAD * k;
    for row in &panel.rows {
        match &row.band {
            Band::Head => {
                let base = y + 32.0 * k;
                let mut x = left;
                for (i, span) in row.spans.iter().enumerate() {
                    if i > 0 && i + 1 == row.spans.len() && span.tone == Tone::Value {
                        c.write(right, base, 16.0 * k, 600, O_WHITE, Align::Right, &span.text);
                        continue;
                    }
                    let (size, weight, colour, text) = match span.tone {
                        Tone::Heading => (40.0, 600, O_WHITE, span.text.as_str()),
                        // The rate shown with frame generation: "(35)" beside the title's.
                        Tone::Rgb(_) => (18.0, 600, O_GLOW, span.text.trim_matches(['(', ')'])),
                        _ => (14.0, 400, O_LABEL, span.text.as_str()),
                    };
                    x += c.write(x, base, size * k, weight, colour, Align::Left, text) + 4.0 * k;
                }
                y += HEAD * k;
            }
            Band::Bars(bars) => {
                graph(&mut c, bars, (left, y, right, y + (GRAPH - 10.0) * k), k);
                y += GRAPH * k;
            }
            Band::Meter { parts, mark, thick } if *thick > 2 => {
                let (y0, y1) = (y + 2.0 * k, y + 8.0 * k);
                c.round(left, y0, right, y1, 3.0 * k, O_WHITE, 0.16);
                let along = |v: u64| left + (right - left) * v as f32 / f32::from(u16::MAX);
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    let (x0, x1) = (along(at), along(next));
                    if x1 - x0 > 1.5 {
                        c.round(x0, y0, x1 - 1.0, y1, 1.5 * k, colour, 0.95);
                    }
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - 1.5 * k);
                    c.round(x, y0 - 2.0 * k, x + 1.5 * k, y1 + 2.0 * k, 0.0, O_WHITE, 0.9);
                }
                y += METER * k;
            }
            Band::Meter { .. } => {}
            Band::Rule => {
                line(&mut c, left, right, y + 4.0 * k);
                y += 9.0 * k;
            }
            _ => {
                if row.spans.first().is_some_and(|s| ruled(&s.text)) {
                    line(&mut c, left, right, y + 3.0 * k);
                    y += 9.0 * k;
                }
                let base = y + 14.0 * k;
                for (i, span) in row.spans.iter().enumerate() {
                    if i > 0 {
                        c.write(right, base, TEXT * k, 400, ink(span.tone), Align::Right, &span.text);
                    } else if let Tone::Rgb(pool) = span.tone {
                        c.round(left, base - 8.0 * k, left + 7.0 * k, base - 1.0 * k, 3.5 * k, pool, 1.0);
                        c.write(left + 12.0 * k, base, TEXT * k, 400, O_LABEL, Align::Left, &span.text);
                    } else {
                        c.write(left, base, TEXT * k, 400, ink(span.tone), Align::Left, &span.text);
                    }
                }
                y += ROW * k;
            }
        }
    }
    c
}

fn line(c: &mut Canvas, x0: f32, x1: f32, y: f32) {
    for x in x0 as i32..x1 as i32 {
        c.put(x, y as i32, O_WHITE, 0.13);
    }
}

/// The frames' times as one line over a fading ground, the newest at the right; a frame that took
/// half as long again as the median in coral.
fn graph(c: &mut Canvas, bars: &[(u8, Tone)], (x0, y0, x1, y1): (f32, f32, f32, f32), k: f32) {
    if bars.len() < 2 {
        return;
    }
    let tall = y1 - y0;
    let last = bars.len() - 1;
    let half = 0.8 * k;
    let mut before: Option<f32> = None;
    for x in x0 as i32..x1 as i32 {
        let at = (x as f32 - x0) / (x1 - x0).max(1.0) * last as f32;
        let (i, f) = ((at as usize).min(last - 1), at.fract());
        let v = f32::from(bars[i].0) + (f32::from(bars[i + 1].0) - f32::from(bars[i].0)) * f;
        let top = y1 - v / 255.0 * tall;
        let slow = bars[if f < 0.5 { i } else { i + 1 }].1 == Tone::Fixed;
        let colour = if slow { O_CORAL } else { O_GLOW };
        // The line covers from the column before's height to this one's.
        let (a, b) = before.map_or((top, top), |p| (p.min(top), p.max(top)));
        before = Some(top);
        for y in y0 as i32 - 1..y1 as i32 {
            let mid = y as f32 + 0.5;
            let off = (a - mid).max(mid - b).max(0.0);
            let cover = (half + 0.5 - off).clamp(0.0, 1.0);
            let under = if mid > b { 0.34 * (1.0 - (mid - y0) / tall) } else { 0.0 };
            c.put(x, y, colour, under.max(0.0));
            c.put(x, y, colour, cover);
        }
    }
}
