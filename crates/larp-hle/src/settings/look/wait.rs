//! The wait screen: what the output shows while the title is held at its first screen for the
//! pipelines (`larp_gpu::overlay::show_wait`). The title shows nothing there and is started for
//! the player when they are made, so the whole output is ours: an evening horizon in the menu's
//! colours (a striped sun and a floor grid that drift slowly), and over it a glass card with the
//! name, what is being done, how far it is, the time left, and a tip that changes every few
//! seconds. Painted anew at each look of the progress (four a second), only while the title is
//! held: nothing of it runs once the game plays.
//!
//! The sky, the floor and the grid are painted row by row into the pixels (a 4K output is eight
//! million of them); only the card's corners, the bar and the sun go through the canvas's shapes.

use super::{BODY_FACE, Canvas, Font, HEAD_FACE, PALETTE_VESPERA, Palette, Rgb, THEMES, TITLE_FACE, mix_rgb};
use larp_core::i18n::{format, text as t};
use std::sync::OnceLock;

/// The theme of the F10 menu at the start (`menu_style.ini`).
static PALETTE: OnceLock<Palette> = OnceLock::new();

/// Keeps the menu's theme `name` for the wait screen and gives the overlay its painter, if GDI
/// paints here at all.
pub(in crate::settings) fn register(name: Option<&str>) {
    let palette = THEMES.iter().find(|th| Some(th.0) == name).map_or(PALETTE_VESPERA, |th| th.2);
    let _ = PALETTE.set(palette);
    if paint(&larp_gpu::overlay::Wait::default(), 320, 180).is_some() {
        larp_gpu::overlay::set_wait_painter(paint);
    }
}

/// The tips shown in turn, by their messages' keys.
const TIPS: [&str; 5] = ["wait.tip.f10", "wait.tip.f9", "wait.tip.f12", "wait.tip.f8", "wait.tip.quit"];
/// How long each tip shows.
const TIP_MS: u64 = 6000;

/// The reference the layout is drawn in: a 1920 x 1080 output.
const REF_W: f32 = 1920.0;
const REF_H: f32 = 1080.0;
/// Where the horizon lies, of the reference's height.
const HORIZON: f32 = 0.74;

/// The part of the bar done, 0 to 1.
fn done(made: u64, of: u64) -> f32 {
    if of == 0 { 0.0 } else { (made as f32 / of as f32).clamp(0.0, 1.0) }
}

/// The tip shown at `ms`.
fn tip_at(ms: u64) -> usize {
    (ms / TIP_MS) as usize % TIPS.len()
}

/// Paints the wait screen for an output `width` x `height`.
pub(in crate::settings) fn paint(w: &larp_gpu::overlay::Wait, width: u32, height: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if width < 64 || height < 64 {
        return None;
    }
    let p = *PALETTE.get().unwrap_or(&PALETTE_VESPERA);
    let chinese = larp_core::i18n::language().starts_with("zh");
    let mut c = Canvas::new(width, height, chinese)?;
    let (fw, fh) = (width as f32, height as f32);
    // The reference scaled to fit, centred.
    let k = (fw / REF_W).min(fh / REF_H);
    let (ox, oy) = ((fw - REF_W * k) / 2.0, (fh - REF_H * k) / 2.0);
    let x = |v: f32| ox + v * k;
    let y = |v: f32| oy + v * k;
    let s = |v: f32| v * k;
    let secs = w.ms as f32 / 1000.0;
    let horizon = y(REF_H * HORIZON).round();

    sky_and_floor(&mut c, p, horizon);
    sun(&mut c, p, x(REF_W / 2.0), horizon, s(215.0), secs);
    grid(&mut c, p, x(REF_W / 2.0), horizon, k, secs);

    // The card.
    let (cx0, cy0, cx1, cy1) = (x(450.0), y(96.0), x(1470.0), y(640.0));
    let r = s(22.0);
    rounded(&mut c, (cx0, cy0, cx1, cy1), r, p.modal, 0.94);
    rounded_edge(&mut c, (cx0, cy0, cx1, cy1), r, s(1.6), p.accent, 0.55);
    // A line of light along the card's top.
    let glow = s(2.0);
    c.gradient(cx0 + r, cy0, cx1 - r, cy0 + glow, p.accent_alt, p.accent);

    let font = |face: &'static str, px: f32, weight: i32| -> Font { (face, px.round().max(6.0) as u32, weight) };
    let mid = x(REF_W / 2.0);
    let centred = |c: &mut Canvas, text: &str, f: Font, at: f32, rgb: Rgb| {
        let wd = c.width(text, f);
        c.text(mid - wd / 2.0, at, text, f, rgb);
    };

    // The name, spaced, with its rule.
    let name = if chinese { "VESPERA".to_owned() } else { "V E S P E R A".to_owned() };
    centred(&mut c, &name, font(TITLE_FACE, s(64.0), 600), y(170.0), (0xFF, 0xFF, 0xFF));
    c.gradient(mid - s(120.0), y(214.0), mid + s(120.0), y(216.5), p.accent_alt, p.accent);

    // What is done, with a dot that breathes.
    let head = t(if w.loading_cache { "overlay.loading_pipelines" } else { "overlay.compiling_pipelines" });
    let head_f = font(HEAD_FACE, s(34.0), 600);
    let hw = c.width(head, head_f);
    let dot_r = s(7.0);
    let gap = s(18.0);
    let hx = mid - (hw + gap + 2.0 * dot_r) / 2.0;
    let breathe = 0.55 + 0.45 * (secs * std::f32::consts::TAU / 2.4).sin();
    c.disc(hx + dot_r, y(268.0), dot_r * 1.9, mix_rgb(p.modal, p.accent, 0.35 * breathe));
    c.disc(hx + dot_r, y(268.0), dot_r, p.accent);
    c.text(hx + 2.0 * dot_r + gap, y(268.0), head, head_f, (0xF6, 0xF0, 0xFA));

    // How far: the share, then the bar.
    let part = done(w.made, w.of);
    let share = format!("{}%", (part * 100.0).floor() as u32);
    centred(&mut c, &share, font(TITLE_FACE, s(112.0), 600), y(372.0), (0xFF, 0xFF, 0xFF));
    let (bx0, bx1, by, bh) = (x(560.0), x(1360.0), y(452.0), s(14.0));
    c.capsule(bx0, by, bx1 - bx0, bh, mix_rgb(p.modal, (0, 0, 0), 0.45));
    let fill = (bx1 - bx0) * part;
    if fill >= bh {
        bar_fill(&mut c, (bx0, by, bx0 + fill, by + bh), p, secs);
    }

    // The count and the time left.
    let small = font(BODY_FACE, s(19.0), 400);
    let count = format("wait.count", &[&w.made, &w.of]);
    c.text(bx0, y(498.0), &count, small, p.dim);
    let left = if w.loading_cache {
        String::new()
    } else {
        match w.minutes_left {
            Some(m) => format("overlay.first_run_eta", &[&m]),
            None => t("overlay.first_run_eta_unknown").to_owned(),
        }
    };
    if !left.is_empty() {
        c.text_right(bx1, y(498.0), &left, small, p.accent_alt_light());
    }

    // What to know while it runs.
    let note_f = font(BODY_FACE, s(18.0), 400);
    let room = cx1 - cx0 - s(120.0);
    let notes: Vec<String> = if w.loading_cache {
        vec![t("wait.loading_detail").to_owned(), t("wait.auto_start").to_owned()]
    } else {
        vec![t("overlay.first_run").to_owned(), t("overlay.first_run_once").to_owned(), t("wait.auto_start").to_owned()]
    };
    let mut ny = y(552.0);
    for note in notes {
        for line in c.wrap(&note, note_f, room) {
            if ny > cy1 - s(18.0) {
                break;
            }
            centred(&mut c, &line, note_f, ny, (0xE4, 0xDA, 0xEC));
            ny += s(26.0);
        }
    }

    // The tip, on a strip of glass over the floor, with a dot for each.
    let (tx0, tx1, ty0, ty1) = (x(520.0), x(1400.0), y(930.0), y(1010.0));
    rounded(&mut c, (tx0, ty0, tx1, ty1), s(14.0), p.modal, 0.9);
    let i = tip_at(w.ms);
    let label = t("wait.tip");
    let label_f = font(HEAD_FACE, s(20.0), 600);
    let tip_f = font(BODY_FACE, s(18.0), 400);
    let lw = c.width(label, label_f);
    let tip = c.fitted(t(TIPS[i]), tip_f, tx1 - tx0 - lw - s(72.0));
    let tw = c.width(&tip, tip_f);
    let lx = mid - (lw + s(16.0) + tw) / 2.0;
    c.text(lx, y(958.0), label, label_f, p.accent);
    c.text(lx + lw + s(16.0), y(958.0), &tip, tip_f, (0xF2, 0xEC, 0xF6));
    for n in 0..TIPS.len() {
        let dx = mid + (n as f32 - (TIPS.len() as f32 - 1.0) / 2.0) * s(18.0);
        let on = n == i;
        c.disc(dx, y(990.0), s(if on { 4.0 } else { 3.0 }), if on { p.accent } else { p.switch_off });
    }
    Some((width, height, c.finish()))
}

impl Palette {
    /// The second accent lightened, for figures on the glass.
    fn accent_alt_light(&self) -> Rgb {
        mix_rgb(self.accent_alt, (0xFF, 0xFF, 0xFF), 0.35)
    }
}

/// Writes one solid pixel row from `x0` to `x1` (exclusive) in `rgb`, blended by `a` over what is there.
fn row(px: &mut [u8], w: i32, yy: i32, x0: i32, x1: i32, (r, g, b): Rgb, a: f32) {
    let (x0, x1) = (x0.max(0), x1.min(w));
    if x0 >= x1 || a <= 0.0 {
        return;
    }
    let start = (yy * w + x0) as usize * 4;
    let end = (yy * w + x1) as usize * 4;
    if a >= 1.0 {
        for p in px[start..end].chunks_exact_mut(4) {
            p.copy_from_slice(&[b, g, r, 255]);
        }
    } else {
        let blend = |d: u8, s: u8| (f32::from(d) + (f32::from(s) - f32::from(d)) * a) as u8;
        for p in px[start..end].chunks_exact_mut(4) {
            p[0] = blend(p[0], b);
            p[1] = blend(p[1], g);
            p[2] = blend(p[2], r);
            p[3] = 255;
        }
    }
}

/// The sky from night to a glow at the horizon, and the floor under it from the glow to dark.
fn sky_and_floor(c: &mut Canvas, p: Palette, horizon: f32) {
    let (w, h) = (c.w, c.h);
    let night = mix_rgb(p.bg_bl, (0, 0, 0), 0.25);
    let dusk = mix_rgb(p.bg_tr, p.accent_alt, 0.25);
    let glow = mix_rgb(p.accent, p.bg_tr, 0.45);
    let floor = mix_rgb(p.bg_bl, (0, 0, 0), 0.4);
    let px = c.px();
    for yy in 0..h {
        let fy = yy as f32 + 0.5;
        let rgb = if fy < horizon {
            let t = (fy / horizon.max(1.0)).clamp(0.0, 1.0);
            let base = mix_rgb(night, dusk, t.powf(1.6));
            mix_rgb(base, glow, ((t - 0.72) / 0.28).clamp(0.0, 1.0).powf(2.2) * 0.85)
        } else {
            let t = ((fy - horizon) / (h as f32 - horizon).max(1.0)).clamp(0.0, 1.0);
            mix_rgb(mix_rgb(glow, floor, 0.55), floor, t.powf(0.45))
        };
        row(px, w, yy, 0, w, rgb, 1.0);
    }
}

/// The sun on the horizon: light at its top to the accent at the horizon, cut by bands that
/// widen towards the horizon and drift down slowly.
fn sun(c: &mut Canvas, p: Palette, cx: f32, horizon: f32, r: f32, secs: f32) {
    let (w, h, top_y) = (c.w, c.h, (horizon - r).floor().max(0.0) as i32);
    let top = mix_rgb(p.sel_r, (0xFF, 0xE6, 0xC8), 0.35);
    let px = c.px();
    let drift = (secs * 0.12).fract();
    for yy in top_y..(horizon as i32).min(h) {
        let dy = horizon - (yy as f32 + 0.5);
        let half = (r * r - dy * dy).max(0.0).sqrt();
        if half < 0.5 {
            continue;
        }
        let t = 1.0 - dy / r;
        // Bands in the lower half: their place by `drift`, thicker near the horizon.
        if t > 0.45 {
            let u = (t - 0.45) / 0.55;
            let phase = (u * 6.0 + drift).fract();
            if phase < 0.18 + 0.42 * u {
                continue;
            }
        }
        let rgb = mix_rgb(top, p.accent, t.powf(0.9));
        let (x0, x1) = (cx - half, cx + half);
        row(px, w, yy, x0.ceil() as i32, x1.floor() as i32, rgb, 0.96);
        // The two edge pixels, by how much of them the disc covers.
        let edge = |xx: f32| xx.fract();
        row(px, w, yy, x0.floor() as i32, x0.ceil() as i32, rgb, 0.96 * (1.0 - edge(x0)));
        row(px, w, yy, x1.floor() as i32, x1.floor() as i32 + 1, rgb, 0.96 * edge(x1));
    }
}

/// The floor's grid in perspective: lines across that come closer slowly, and lines that run
/// to the sun's middle.
fn grid(c: &mut Canvas, p: Palette, cx: f32, horizon: f32, k: f32, secs: f32) {
    let (w, h) = (c.w, c.h);
    let depth = (h as f32 - horizon).max(1.0);
    let line = mix_rgb(p.accent_alt, p.accent, 0.35);
    let px = c.px();
    // Across: at depths z = n + drift, a row at horizon + depth * (1 / z) scaled.
    let drift = (secs * 0.25).fract();
    for n in 0..14 {
        let z = n as f32 + 1.0 - drift;
        let yy = horizon + depth * (0.9 / z).min(1.0) * 1.0;
        if yy >= h as f32 || yy <= horizon + 1.0 {
            continue;
        }
        let near = ((yy - horizon) / depth).clamp(0.0, 1.0);
        let a = 0.12 + 0.5 * near;
        let thick = (1.0 + 2.0 * near * k).max(1.0);
        for t in 0..thick.ceil() as i32 {
            let ry = yy as i32 + t;
            if ry < h {
                row(px, w, ry, 0, w, line, a * (thick - t as f32).clamp(0.0, 1.0));
            }
        }
    }
    // Towards the middle: on each row, a short span per line where it crosses.
    let lines = 22;
    let spread = w as f32 * 2.4;
    for yy in (horizon as i32 + 1)..h {
        let near = ((yy as f32 - horizon) / depth).clamp(0.0, 1.0);
        let a = 0.08 + 0.45 * near;
        let half = (0.6 + 1.6 * near * k).max(0.6);
        for n in 0..=lines {
            let at = (n as f32 / lines as f32 - 0.5) * spread;
            let xx = cx + at * near;
            let (x0, x1) = (xx - half, xx + half);
            row(px, w, yy, x0.round() as i32, x1.round().max(x0.round() + 1.0) as i32, line, a);
        }
    }
}

/// `rgb` at `a * cover` over pixel `(xx, yy)`, made solid.
fn blend_px(px: &mut [u8], w: i32, h: i32, xx: i32, yy: i32, (r, g, b): Rgb, a: f32) {
    if xx < 0 || yy < 0 || xx >= w || yy >= h || a <= 0.0 {
        return;
    }
    let i = (yy * w + xx) as usize * 4;
    let q = &mut px[i..i + 4];
    let mix = |d: u8, s: u8| (f32::from(d) + (f32::from(s) - f32::from(d)) * a.min(1.0)) as u8;
    q[0] = mix(q[0], b);
    q[1] = mix(q[1], g);
    q[2] = mix(q[2], r);
    q[3] = 255;
}

/// A rounded box's four corner boxes, each pixel with its distance to the box's rounded edge
/// (negative inside): `each(px, x, y, d)`. The rows between the corners are the caller's.
fn corners(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, mut each: impl FnMut(&mut [u8], i32, i32, f32)) {
    let (ix0, iy0, ix1, iy1) = (x0 + r, y0 + r, x1 - r, y1 - r);
    let xs = [(x0.round() as i32, ix0.round() as i32), (ix1.round() as i32, x1.round() as i32)];
    let ys = [(y0.round() as i32, iy0.round() as i32), (iy1.round() as i32, y1.round() as i32)];
    let px = c.px();
    for &(ya, yb) in &ys {
        for &(xa, xb) in &xs {
            for yy in ya..yb {
                for xx in xa..xb {
                    let (fx, fy) = (xx as f32 + 0.5, yy as f32 + 0.5);
                    let dx = (ix0 - fx).max(fx - ix1).max(0.0);
                    let dy = (iy0 - fy).max(fy - iy1).max(0.0);
                    each(px, xx, yy, (dx * dx + dy * dy).sqrt() - r);
                }
            }
        }
    }
}

/// A rounded box in `rgb` at `a` over what is there: the rows between the corners whole, the
/// corners by how much of each pixel the box covers.
fn rounded(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, rgb: Rgb, a: f32) {
    let (w, h) = (c.w, c.h);
    {
        let px = c.px();
        let (rx0, rx1) = ((x0 + r).round() as i32, (x1 - r).round() as i32);
        for yy in y0.round() as i32..y1.round() as i32 {
            let band = yy < (y0 + r).round() as i32 || yy >= (y1 - r).round() as i32;
            if band {
                row(px, w, yy, rx0, rx1, rgb, a);
            } else {
                row(px, w, yy, x0.round() as i32, x1.round() as i32, rgb, a);
            }
        }
    }
    corners(c, (x0, y0, x1, y1), r, |px, xx, yy, d| blend_px(px, w, h, xx, yy, rgb, a * (0.5 - d).clamp(0.0, 1.0)));
}

/// The inner edge of a rounded box, `t` thick: the straight parts by rows, the corners as rings.
fn rounded_edge(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32, t: f32, rgb: Rgb, a: f32) {
    let (w, h) = (c.w, c.h);
    {
        let px = c.px();
        let (rx0, rx1) = ((x0 + r).round() as i32, (x1 - r).round() as i32);
        let tt = t.round().max(1.0) as i32;
        let (top, bottom) = (y0.round() as i32, y1.round() as i32);
        for yy in top..top + tt {
            row(px, w, yy, rx0, rx1, rgb, a);
        }
        for yy in bottom - tt..bottom {
            row(px, w, yy, rx0, rx1, rgb, a);
        }
        let (left, right) = (x0.round() as i32, x1.round() as i32);
        for yy in (y0 + r).round() as i32..(y1 - r).round() as i32 {
            row(px, w, yy, left, left + tt, rgb, a);
            row(px, w, yy, right - tt, right, rgb, a);
        }
    }
    corners(c, (x0, y0, x1, y1), r, |px, xx, yy, d| {
        let ring = (d + t / 2.0).abs() - t / 2.0;
        blend_px(px, w, h, xx, yy, rgb, a * (0.5 - ring).clamp(0.0, 1.0));
    });
}

/// The bar's done part: the accents across it, with a sheen that runs along it.
fn bar_fill(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), p: Palette, secs: f32) {
    let h = y1 - y0;
    c.capsule(x0, y0, x1 - x0, h, p.accent);
    let r = h / 2.0;
    let (ax, bx, cy) = (x0 + r, x1 - r, y0 + r);
    let sheen = x0 + (x1 - x0 + 6.0 * h) * (secs / 1.8).fract() - 3.0 * h;
    let span = (x1 - x0).max(1.0);
    let (w, hh) = (c.w, c.h);
    let px = c.px();
    for yy in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(hh) {
        for xx in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
            let (fx, fy) = (xx as f32 + 0.5, yy as f32 + 0.5);
            let qx = fx.clamp(ax, bx);
            let d = ((fx - qx).powi(2) + (fy - cy).powi(2)).sqrt() - r;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let base = mix_rgb(p.accent_alt, p.accent, ((fx - x0) / span).clamp(0.0, 1.0));
            let shine = (1.0 - ((fx - sheen) / (2.5 * h)).abs()).clamp(0.0, 1.0) * 0.55;
            let rgb = mix_rgb(base, (0xFF, 0xFF, 0xFF), shine);
            let i = (yy * w + xx) as usize * 4;
            let q = &mut px[i..i + 4];
            let blend = |d: u8, s: u8| (f32::from(d) + (f32::from(s) - f32::from(d)) * cover) as u8;
            q[0] = blend(q[0], rgb.2);
            q[1] = blend(q[1], rgb.1);
            q[2] = blend(q[2], rgb.0);
            q[3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_and_the_tips_turn() {
        assert_eq!(done(0, 0), 0.0);
        assert_eq!(done(50, 200), 0.25);
        assert_eq!(done(300, 200), 1.0);
        assert_eq!(tip_at(0), 0);
        assert_eq!(tip_at(TIP_MS - 1), 0);
        assert_eq!(tip_at(TIP_MS), 1);
        assert_eq!(tip_at(TIP_MS * TIPS.len() as u64), 0);
    }

    /// Every tip has its text in every language (the catalogs are checked complete).
    #[test]
    fn every_tip_has_a_text() {
        for key in TIPS.iter().chain(["wait.tip", "wait.count", "wait.auto_start", "wait.loading_detail"].iter()) {
            assert_ne!(larp_core::i18n::text(key), *key, "{key} has no text");
        }
    }

    /// The screen paints whole at the outputs players use, first run or cache, and is solid.
    #[test]
    fn paints_whole_and_solid() {
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1080)] {
            for wait in [
                larp_gpu::overlay::Wait { made: 1234, of: 7300, loading_cache: false, first_run: true, minutes_left: Some(4), ms: 7_500 },
                larp_gpu::overlay::Wait { made: 7000, of: 7300, loading_cache: true, first_run: false, minutes_left: None, ms: 0 },
            ] {
                let Some((pw, ph, px)) = paint(&wait, w, h) else { panic!("{w}x{h} not painted") };
                assert_eq!((pw, ph, px.len()), (w, h, (w * h) as usize));
                assert!(px.iter().all(|p| p[3] == 255), "{w}x{h}: every pixel solid");
            }
        }
    }

    /// Writes the screen as pictures to look at (`LARP_MENU_SHOT` names a folder).
    #[test]
    #[ignore = "writes pictures; run with LARP_MENU_SHOT"]
    fn wait_pictures() {
        let Some(dir) = std::env::var_os("LARP_MENU_SHOT") else { return };
        // The language LARP_LANGUAGE names, as at a start.
        larp_core::i18n::initialize(None);
        let shots = [
            ("first-run", larp_gpu::overlay::Wait { made: 2873, of: 7300, loading_cache: false, first_run: true, minutes_left: Some(4), ms: 3_100 }),
            ("cache", larp_gpu::overlay::Wait { made: 6120, of: 7841, loading_cache: true, first_run: false, minutes_left: None, ms: 13_000 }),
        ];
        for (name, wait) in shots {
            let (w, h, px) = paint(&wait, 1920, 1080).unwrap();
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in px {
                ppm.extend_from_slice(&p[..3]);
            }
            std::fs::write(std::path::Path::new(&dir).join(format!("wait-{name}.ppm")), ppm).unwrap();
        }
        // What a look costs on the presenting thread, at the outputs players use.
        for (w, h) in [(1920, 1080), (2560, 1440), (3840, 2160)] {
            let wait = shots[0].1;
            let start = std::time::Instant::now();
            for _ in 0..8 {
                assert!(paint(&wait, w, h).is_some());
            }
            println!("wait screen {w}x{h}: {:.1} ms a look", start.elapsed().as_secs_f64() * 1000.0 / 8.0);
        }
    }
}
