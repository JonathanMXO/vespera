//! The wait screen: what the output shows while the title is held at its first screen for the
//! pipelines (`larp_gpu::overlay::show_wait`). The title shows nothing there and is started for
//! the player when they are made, so the whole output is ours: a coast drawn in flat layers (an
//! offset sun in banded clouds, a far headland, a calm bay with the sun's wake, a pier lit from
//! behind, palms framing the sides) cut by a dark diagonal band, the name and what is being done
//! at the top left, how far it is and a tip that changes every few seconds in the band. The
//! coast goes from golden hour to dusk to night and back ([`SCENES`]), each scene shown a while
//! and faded into the next (`larp_gpu::overlay::wait_scene_at`).
//!
//! A scene and the name are painted once for the output's size ([`Backdrop`]); each look copies
//! them (or, while a scene fades, mixes two) and paints only the two strips that do change (the
//! line under the name and the band's contents). Two at most are kept, only while the wait shows,
//! and let go when it ends ([`release`], from `larp_gpu::overlay::hide_wait`): nothing of them is
//! held once the game plays.

use super::{BODY_FACE, Canvas, Font, HEAD_FACE, Rgb, TITLE_FACE, mix_rgb};
use larp_core::i18n::{format, text as t};
use larp_gpu::overlay::Wait;
use std::sync::Mutex;

/// The scenes in turn: golden hour, dusk, night.
const SCENES: [Scene; 3] = [SCENE_VESPERA, SCENE_PLUM, SCENE_OBSIDIAN];

/// Gives the overlay its painter, if GDI paints here at all.
pub(in crate::settings) fn register() {
    if paint(&Wait::default(), 320, 180).is_some() {
        larp_gpu::overlay::set_wait_painter(paint);
        larp_gpu::overlay::set_wait_release(release);
    }
}

/// The tips shown in turn, by their messages' keys.
const TIPS: [&str; 5] = ["wait.tip.f10", "wait.tip.f9", "wait.tip.f12", "wait.tip.f8", "wait.tip.quit"];
/// How long each tip shows.
const TIP_MS: u64 = larp_gpu::overlay::WAIT_TIP_MS;

/// The reference the layout is drawn in: a 1920 x 1080 output.
const REF_W: f32 = 1920.0;
const REF_H: f32 = 1080.0;
/// The horizon, the band's top edge at the left and at the right, and the sun, in the reference.
const HORIZON: f32 = 722.0;
const BAND_LEFT: f32 = 846.0;
const BAND_RIGHT: f32 = 874.0;
const SUN: (f32, f32, f32) = (1190.0, 590.0, 88.0);
/// The strips painted at each look, in the reference's rows: the line under the name, and the
/// band's contents (all rows below the band's edge).
const STATUS_ROWS: (f32, f32) = (204.0, 290.0);
const BAND_ROWS: f32 = 882.0;

/// The part of the bar done, 0 to 1.
fn done(made: u64, of: u64) -> f32 {
    if of == 0 { 0.0 } else { (made as f32 / of as f32).clamp(0.0, 1.0) }
}

/// The tip shown at `ms`.
fn tip_at(ms: u64) -> usize {
    (ms / TIP_MS) as usize % TIPS.len()
}

/// A scene's colours.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scene {
    zenith: Rgb,
    mid: Rgb,
    low: Rgb,
    glow: Rgb,
    sun: Rgb,
    cloud: Rgb,
    cloud_far: Rgb,
    far: Rgb,
    sea_top: Rgb,
    sea_low: Rgb,
    shimmer: Rgb,
    plane: Rgb,
    rim: Rgb,
    front: Rgb,
    teal: Rgb,
    teal_light: Rgb,
    band: Rgb,
    line_a: Rgb,
    line_b: Rgb,
    text: Rgb,
    text_dim: Rgb,
    track: Rgb,
    eta: Rgb,
    dot_off: Rgb,
    divider: Rgb,
}

impl Scene {
    /// This scene `t` of the way to `o`.
    fn mix(self, o: Scene, t: f32) -> Scene {
        let m = |a: Rgb, b: Rgb| mix_rgb(a, b, t);
        Scene {
            zenith: m(self.zenith, o.zenith),
            mid: m(self.mid, o.mid),
            low: m(self.low, o.low),
            glow: m(self.glow, o.glow),
            sun: m(self.sun, o.sun),
            cloud: m(self.cloud, o.cloud),
            cloud_far: m(self.cloud_far, o.cloud_far),
            far: m(self.far, o.far),
            sea_top: m(self.sea_top, o.sea_top),
            sea_low: m(self.sea_low, o.sea_low),
            shimmer: m(self.shimmer, o.shimmer),
            plane: m(self.plane, o.plane),
            rim: m(self.rim, o.rim),
            front: m(self.front, o.front),
            teal: m(self.teal, o.teal),
            teal_light: m(self.teal_light, o.teal_light),
            band: m(self.band, o.band),
            line_a: m(self.line_a, o.line_a),
            line_b: m(self.line_b, o.line_b),
            text: m(self.text, o.text),
            text_dim: m(self.text_dim, o.text_dim),
            track: m(self.track, o.track),
            eta: m(self.eta, o.eta),
            dot_off: m(self.dot_off, o.dot_off),
            divider: m(self.divider, o.divider),
        }
    }
}

/// The scene at `ms`: the one shown and, while it fades into the next, that one and how far
/// (eased at both ends).
fn scene_at(ms: u64) -> (usize, Option<(usize, f32)>) {
    let (turns, fade) = larp_gpu::overlay::wait_scene_at(ms);
    let from = (turns % SCENES.len() as u64) as usize;
    (from, fade.map(|t| ((from + 1) % SCENES.len(), t * t * (3.0 - 2.0 * t))))
}

/// The warm coast at golden hour.
const SCENE_VESPERA: Scene = Scene {
    zenith: (0x6E, 0x48, 0x5D),
    mid: (0xB7, 0x6B, 0x62),
    low: (0xE0, 0xA1, 0x6A),
    glow: (0xED, 0xBA, 0x7C),
    sun: (0xF8, 0xD8, 0xA0),
    cloud: (0xEC, 0xAA, 0x80),
    cloud_far: (0xC4, 0x78, 0x6E),
    far: (0x8F, 0x58, 0x64),
    sea_top: (0x98, 0x5E, 0x66),
    sea_low: (0x4E, 0x36, 0x50),
    shimmer: (0xEE, 0xB4, 0x74),
    plane: (0x4B, 0x39, 0x52),
    rim: (0xD8, 0x91, 0x5E),
    front: (0x27, 0x22, 0x35),
    teal: (0x1E, 0x3A, 0x47),
    teal_light: (0x3E, 0x6D, 0x7A),
    band: (0x1B, 0x1C, 0x24),
    line_a: (0xE6, 0xA9, 0x6B),
    line_b: (0xC8, 0x6D, 0x63),
    text: (0xFA, 0xF3, 0xEA),
    text_dim: (0xC7, 0xB8, 0xC4),
    track: (0x2A, 0x27, 0x36),
    eta: (0xED, 0xBA, 0x7C),
    dot_off: (0x4A, 0x43, 0x58),
    divider: (0x3A, 0x34, 0x46),
};

/// The same coast by moonlight, graphite and ice.
const SCENE_OBSIDIAN: Scene = Scene {
    zenith: (0x10, 0x16, 0x24),
    mid: (0x22, 0x34, 0x52),
    low: (0x62, 0x8A, 0xB2),
    glow: (0x96, 0xBA, 0xDC),
    sun: (0xE2, 0xEE, 0xFA),
    cloud: (0x78, 0x9E, 0xC4),
    cloud_far: (0x3A, 0x50, 0x70),
    far: (0x28, 0x38, 0x52),
    sea_top: (0x34, 0x4A, 0x68),
    sea_low: (0x12, 0x1A, 0x28),
    shimmer: (0xB0, 0xCE, 0xEC),
    plane: (0x18, 0x1E, 0x2C),
    rim: (0x80, 0xAA, 0xD6),
    front: (0x0A, 0x0D, 0x14),
    teal: (0x12, 0x28, 0x34),
    teal_light: (0x34, 0x60, 0x76),
    band: (0x0E, 0x11, 0x18),
    line_a: (0x9C, 0xD2, 0xFF),
    line_b: (0x6C, 0xB4, 0xFF),
    text: (0xF4, 0xF6, 0xFA),
    text_dim: (0x98, 0xA2, 0xB3),
    track: (0x22, 0x28, 0x34),
    eta: (0x9C, 0xD2, 0xFF),
    dot_off: (0x3C, 0x44, 0x54),
    divider: (0x2C, 0x32, 0x40),
};

/// The same coast at dusk, plum and rose.
const SCENE_PLUM: Scene = Scene {
    zenith: (0x45, 0x24, 0x56),
    mid: (0x92, 0x4D, 0x8A),
    low: (0xF0, 0x96, 0xAA),
    glow: (0xFA, 0xBE, 0xC8),
    sun: (0xFF, 0xE2, 0xE4),
    cloud: (0xFA, 0xAA, 0xBE),
    cloud_far: (0xAA, 0x60, 0x96),
    far: (0x78, 0x40, 0x6E),
    sea_top: (0x82, 0x46, 0x78),
    sea_low: (0x3C, 0x1E, 0x4A),
    shimmer: (0xFF, 0xC4, 0xD6),
    plane: (0x46, 0x24, 0x52),
    rim: (0xFD, 0x8C, 0xB4),
    front: (0x24, 0x10, 0x30),
    teal: (0x28, 0x28, 0x50),
    teal_light: (0x5A, 0x5A, 0x96),
    band: (0x28, 0x14, 0x34),
    line_a: (0xFD, 0x96, 0xC8),
    line_b: (0xFD, 0x74, 0xAF),
    text: (0xFB, 0xF3, 0xED),
    text_dim: (0xD5, 0xBA, 0xD4),
    track: (0x46, 0x28, 0x54),
    eta: (0xFD, 0xAA, 0xCD),
    dot_off: (0x6E, 0x50, 0x7E),
    divider: (0x5A, 0x3C, 0x68),
};

/// The reference placed in an output: `k` reference pixels to one, the scene's middle centred,
/// what frames it held to the output's left and right edges, the rows centred.
#[derive(Clone, Copy)]
struct At {
    w: f32,
    k: f32,
    ox: f32,
    oy: f32,
}

impl At {
    fn new(width: u32, height: u32) -> At {
        let (w, h) = (width as f32, height as f32);
        let k = (w / REF_W).min(h / REF_H);
        At { w, k, ox: (w - REF_W * k) / 2.0, oy: (h - REF_H * k) / 2.0 }
    }
    /// From the output's left edge.
    fn l(&self, v: f32) -> f32 {
        v * self.k
    }
    /// From the output's right edge.
    fn r(&self, v: f32) -> f32 {
        self.w - (REF_W - v) * self.k
    }
    /// Centred.
    fn c(&self, v: f32) -> f32 {
        self.ox + v * self.k
    }
    fn y(&self, v: f32) -> f32 {
        self.oy + v * self.k
    }
    fn s(&self, v: f32) -> f32 {
        v * self.k
    }
}

/// A scene ([`SCENES`]) and the name for one output, as the overlay takes them (RGBA, rows top
/// to bottom).
struct Backdrop {
    width: u32,
    height: u32,
    chinese: bool,
    scene: usize,
    rgba: Vec<[u8; 4]>,
}

/// The backdrops of the wait being shown: its scene's, and the next one's while it fades into
/// it. Kept only while the wait shows (looked at under this lock, which [`release`] takes after
/// the wait stops showing), so that a picture painted as the wait ends is not kept after it.
static BACKDROPS: Mutex<Vec<Backdrop>> = Mutex::new(Vec::new());

/// Lets the backdrops go: the wait is over.
pub(in crate::settings) fn release() {
    *BACKDROPS.lock().unwrap_or_else(|e| e.into_inner()) = Vec::new();
}

/// Paints the wait screen for an output `width` x `height`.
pub(in crate::settings) fn paint(w: &Wait, width: u32, height: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if width < 64 || height < 64 {
        return None;
    }
    let chinese = larp_core::i18n::language().starts_with("zh");
    let at = At::new(width, height);
    let (from, fade) = scene_at(w.ms);
    let wanted = [Some(from), fade.map(|f| f.0)];
    let mut kept = BACKDROPS.lock().unwrap_or_else(|e| e.into_inner());
    let mut own = Vec::new();
    let store = if cfg!(test) || larp_gpu::overlay::wait_shown() { &mut *kept } else { &mut own };
    store.retain(|b| (b.width, b.height, b.chinese) == (width, height, chinese) && wanted.contains(&Some(b.scene)));
    for scene in wanted.into_iter().flatten() {
        if !store.iter().any(|b| b.scene == scene) {
            let rgba = backdrop(SCENES[scene], at, width, height, chinese)?;
            store.push(Backdrop { width, height, chinese, scene, rgba });
        }
    }
    let of = |scene: usize| store.iter().find(|b| b.scene == scene).map(|b| &b.rgba[..]);
    let (mut out, sc) = match fade {
        None => (of(from)?.to_vec(), SCENES[from]),
        Some((to, t)) => (crossfade(of(from)?, of(to)?, t), SCENES[from].mix(SCENES[to], t)),
    };
    drop(kept);
    let rows = |a: f32, b: f32| ((a.floor().max(0.0) as u32).min(height), (b.ceil().max(0.0) as u32).min(height));
    let (s0, s1) = rows(at.y(STATUS_ROWS.0), at.y(STATUS_ROWS.1));
    strip(&mut out, width, (s0, s1), chinese, |c, y0| status(c, w, sc, at, y0, chinese))?;
    let (b0, b1) = rows(at.y(BAND_ROWS), height as f32);
    strip(&mut out, width, (b0, b1), chinese, |c, y0| band_texts(c, w, sc, at, y0))?;
    Some((width, height, out))
}

/// `a` faded `t` of the way into `b`.
fn crossfade(a: &[[u8; 4]], b: &[[u8; 4]], t: f32) -> Vec<[u8; 4]> {
    let k = (t.clamp(0.0, 1.0) * 256.0).round() as u32;
    let mix = |x: u8, y: u8| ((u32::from(x) * (256 - k) + u32::from(y) * k) >> 8) as u8;
    a.iter().zip(b).map(|(p, q)| [mix(p[0], q[0]), mix(p[1], q[1]), mix(p[2], q[2]), 255]).collect()
}

/// Paints rows `y0..y1` of `out` anew: a canvas of them, `draw` given it and `y0`.
fn strip(
    out: &mut [[u8; 4]],
    width: u32,
    (y0, y1): (u32, u32),
    chinese: bool,
    draw: impl FnOnce(&mut Canvas, f32),
) -> Option<()> {
    if y1 <= y0 {
        return Some(());
    }
    let (a, b) = ((y0 * width) as usize, (y1 * width) as usize);
    let mut c = Canvas::new(width, y1 - y0, chinese)?;
    for (q, p) in c.px().chunks_exact_mut(4).zip(&out[a..b]) {
        q.copy_from_slice(&[p[2], p[1], p[0], 255]);
    }
    draw(&mut c, y0 as f32);
    out[a..b].copy_from_slice(&c.finish());
    Some(())
}

/// The scene, the band and the name.
fn backdrop(sc: Scene, at: At, width: u32, height: u32, chinese: bool) -> Option<Vec<[u8; 4]>> {
    let mut c = Canvas::new(width, height, chinese)?;
    let sun = (at.c(SUN.0), at.y(SUN.1), at.s(SUN.2));
    sky_and_sea(&mut c, sc, at, sun);
    sun_and_clouds(&mut c, sc, at, sun);
    headland(&mut c, sc, at);
    wake(&mut c, sc, at, sun);
    pier(&mut c, sc, at);
    bushes(&mut c, sc, at);
    // The palms: two at the left lit from the right, one over the top right corner lit from
    // the left. Each frond is (angle in degrees, y down; length; droop).
    let left = [(-172.0, 250.0, 0.9), (-138.0, 220.0, 0.7), (-100.0, 160.0, 0.45), (-62.0, 215.0, 0.6), (-24.0, 260.0, 0.85), (12.0, 240.0, 1.05), (42.0, 180.0, 1.2), (150.0, 210.0, 1.1)];
    palm(&mut c, sc, at, [(at.l(40.0), at.y(1110.0)), (at.l(70.0), at.y(820.0)), (at.l(160.0), at.y(530.0))], (20.0, 11.0), &left, 0.62, 1.0);
    palm(&mut c, sc, at, [(at.l(150.0), at.y(1110.0)), (at.l(118.0), at.y(760.0)), (at.l(280.0), at.y(430.0))], (36.0, 17.0), &left, 0.92, 1.0);
    let right = [(-8.0, 210.0, 1.1), (28.0, 200.0, 1.2), (62.0, 170.0, 1.0), (96.0, 150.0, 0.6), (140.0, 230.0, 0.9), (170.0, 260.0, 0.8), (-160.0, 220.0, 0.7), (-125.0, 150.0, 0.5)];
    palm(&mut c, sc, at, [(at.r(1985.0), at.y(560.0)), (at.r(1992.0), at.y(260.0)), (at.r(1868.0), at.y(96.0))], (30.0, 15.0), &right, 0.95, -1.0);
    band(&mut c, sc, at);

    // The name, large and spaced, at the top left: a warm glow behind it, a deeper shade under
    // it, and its rule from amber to coral the width of the name.
    let name = if chinese { "VESPERA" } else { "V E S P E R A" };
    let f = font(TITLE_FACE, at.s(92.0), 700);
    let (nx, ny) = (at.l(92.0), at.y(120.0));
    let wide = c.width(name, f);
    let r = at.s(70.0);
    let glow = (nx - r, ny - r, nx + wide + r, ny + r);
    // Fading from the name's line out to `r`: the cover is 1 - d / r.
    c.shape(glow, sc.glow, 0.18, true, |px, py| {
        let qx = px.clamp(nx, nx + wide);
        let d = ((px - qx).powi(2) + ((py - ny) * 1.8).powi(2)).sqrt();
        d / r - 0.5
    });
    let d = at.s(3.0).max(1.0);
    c.text(nx + d, ny + d, name, f, (0x1A, 0x12, 0x1E));
    c.text(nx, ny, name, f, sc.text);
    c.gradient(nx + at.s(4.0), at.y(178.0), nx + wide * 0.82, at.y(182.0), sc.line_a, sc.line_b);
    Some(c.finish())
}

fn font(face: &'static str, px: f32, weight: i32) -> Font {
    (face, px.round().max(6.0) as u32, weight)
}

/// `text` with a soft dark copy under it, for reading over the sky.
fn shadowed(c: &mut Canvas, x: f32, mid: f32, text: &str, f: Font, rgb: Rgb, at: At) {
    let d = at.s(2.0).max(1.0);
    c.text(x + d, mid + d, text, f, (0x1A, 0x12, 0x1E));
    c.text(x, mid, text, f, rgb);
}

/// What is done, at the top left under the name: a warm dot, the head, a line on what follows.
fn status(c: &mut Canvas, w: &Wait, sc: Scene, at: At, y0: f32, _chinese: bool) {
    let y = |v: f32| at.y(v) - y0;
    let head = t(if w.loading_cache { "overlay.loading_pipelines" } else { "overlay.compiling_pipelines" });
    let r = at.s(6.0);
    c.disc(at.l(96.0) + r, y(226.0), r * 1.9, mix_rgb(sc.mid, sc.line_a, 0.35));
    c.disc(at.l(96.0) + r, y(226.0), r, sc.line_a);
    shadowed(c, at.l(96.0) + 2.0 * r + at.s(14.0), y(226.0), head, font(HEAD_FACE, at.s(28.0), 600), sc.text, at);
    shadowed(c, at.l(96.0), y(264.0), t("wait.auto_start"), font(BODY_FACE, at.s(17.0), 400), sc.text, at);
}

/// The band's contents: how far at the left (share, count, time left, bar, notes), a tip at
/// the right.
fn band_texts(c: &mut Canvas, w: &Wait, sc: Scene, at: At, y0: f32) {
    let y = |v: f32| at.y(v) - y0;
    let (x0, divider, rx0, rx1) = (at.l(96.0), at.r(1112.0), at.r(1146.0), at.r(1824.0));
    let x1 = divider - at.s(52.0);

    // The share, with the count and the time left beside it.
    let part = done(w.made, w.of);
    let share = format!("{}%", (part * 100.0).floor() as u32);
    let big = font(TITLE_FACE, at.s(68.0), 600);
    c.text(x0, y(926.0), &share, big, sc.text);
    let sx = x0 + c.width(&share, big) + at.s(26.0);
    let small = font(BODY_FACE, at.s(18.0), 400);
    let count = format("wait.count", &[&w.made, &w.of]);
    let left = if w.loading_cache {
        String::new()
    } else {
        match w.minutes_left {
            Some(m) => format("overlay.first_run_eta", &[&m]),
            None => t("overlay.first_run_eta_unknown").to_owned(),
        }
    };
    if left.is_empty() {
        c.text(sx, y(926.0), &count, small, sc.text_dim);
    } else {
        c.text(sx, y(912.0), &count, small, sc.text_dim);
        c.text(sx, y(940.0), &left, small, sc.eta);
    }

    // The bar: a track, the part done from amber to coral, a light at its head.
    let (by, bh) = (y(966.0), at.s(10.0));
    c.capsule(x0, by, x1 - x0, bh, sc.track);
    let fill = (x1 - x0) * part;
    if fill >= bh {
        bar_fill(c, (x0, by, x0 + fill, by + bh), sc);
        c.disc(x0 + fill - bh / 2.0, by + bh / 2.0, bh * 0.95, mix_rgb(sc.line_a, sc.text, 0.5));
        c.disc(x0 + fill - bh / 2.0, by + bh / 2.0, bh * 0.55, sc.text);
    }

    // What to know while it runs: two lines at most.
    let note_f = font(BODY_FACE, at.s(16.0), 400);
    let notes: Vec<&str> = if w.loading_cache {
        vec![t("wait.loading_detail")]
    } else {
        vec![t("overlay.first_run"), t("overlay.first_run_once")]
    };
    let mut lines = Vec::new();
    for note in notes {
        lines.extend(c.wrap(note, note_f, x1 - x0));
    }
    for (n, line) in lines.iter().take(2).enumerate() {
        c.text(x0, y(1004.0 + 26.0 * n as f32), line, note_f, mix_rgb(sc.text, sc.text_dim, 0.4));
    }

    // A faint divider, then the tip with a dot for each.
    c.rect(divider, y(904.0), divider + at.s(1.0).max(1.0), y(1046.0), sc.divider, 1.0, true);
    let i = tip_at(w.ms);
    c.text(rx0, y(918.0), t("wait.tip"), font(HEAD_FACE, at.s(20.0), 600), sc.line_a);
    let tip_f = font(BODY_FACE, at.s(18.0), 400);
    let room = rx1 - rx0;
    let mut tip = c.wrap(t(TIPS[i]), tip_f, room);
    if tip.len() > 2 {
        let rest = tip[1..].join(" ");
        tip.truncate(1);
        tip.push(c.fitted(&rest, tip_f, room));
    }
    for (n, line) in tip.iter().enumerate() {
        c.text(rx0, y(954.0 + 27.0 * n as f32), line, tip_f, sc.text);
    }
    let dots = y(954.0 + 27.0 * tip.len() as f32 + 12.0);
    for n in 0..TIPS.len() {
        let on = n == i;
        c.disc(rx0 + at.s(5.0) + n as f32 * at.s(17.0), dots, at.s(if on { 4.5 } else { 3.2 }), if on { sc.line_a } else { sc.dot_off });
    }
}

/// Writes pixel `(x, y)` as `rgb`, solid.
fn set(px: &mut [u8], w: i32, x: i32, y: i32, (r, g, b): Rgb) {
    let i = (y * w + x) as usize * 4;
    px[i..i + 4].copy_from_slice(&[b, g, r, 255]);
}

/// `rgb` at `a` over pixel `(x, y)`, made solid.
fn blend(px: &mut [u8], w: i32, h: i32, x: i32, y: i32, (r, g, b): Rgb, a: f32) {
    if x < 0 || y < 0 || x >= w || y >= h || a <= 0.0 {
        return;
    }
    let i = (y * w + x) as usize * 4;
    let q = &mut px[i..i + 4];
    let a = a.min(1.0);
    let mix = |d: u8, s: u8| (f32::from(d) + (f32::from(s) - f32::from(d)) * a).round() as u8;
    q[0] = mix(q[0], b);
    q[1] = mix(q[1], g);
    q[2] = mix(q[2], r);
    q[3] = 255;
}

/// A stable number in 0..1 for `n`.
fn hash(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

/// The sky from the zenith to the low glow, warmed around the sun; under the horizon the bay,
/// light at the horizon to dark, warmed under the sun.
fn sky_and_sea(c: &mut Canvas, sc: Scene, at: At, (sx, sy, _): (f32, f32, f32)) {
    let (w, h) = (c.w, c.h);
    let (top, horizon, band) = (at.y(0.0), at.y(HORIZON), at.y(BAND_RIGHT));
    let reach = at.s(760.0);
    let px = c.px();
    for yy in 0..h {
        let fy = yy as f32 + 0.5;
        let (base, warm, gy) = if fy < horizon {
            let t = ((fy - top) / (horizon - top).max(1.0)).clamp(0.0, 1.0);
            let base = if t < 0.55 { mix_rgb(sc.zenith, sc.mid, (t / 0.55).powf(1.1)) } else { mix_rgb(sc.mid, sc.low, ((t - 0.55) / 0.45).powf(0.9)) };
            (base, 0.65, fy - sy)
        } else {
            let t = ((fy - horizon) / (band - horizon).max(1.0)).clamp(0.0, 1.0);
            (mix_rgb(sc.sea_top, sc.sea_low, t.powf(0.8)), 0.3 * (1.0 - t), (fy - horizon) * 3.0)
        };
        for xx in 0..w {
            let dx = xx as f32 + 0.5 - sx;
            let d = (dx * dx + gy * gy).sqrt() / reach;
            let g = (1.0 - d).max(0.0);
            set(px, w, xx, yy, mix_rgb(base, sc.glow, g * g * warm));
        }
    }
    // A thin haze along the horizon.
    let hy = horizon.round() as i32;
    for (dy, a) in [(-1, 0.25), (0, 0.45), (1, 0.2)] {
        if (0..h).contains(&(hy + dy)) {
            for xx in 0..w {
                blend(px, w, h, xx, hy + dy, sc.glow, a);
            }
        }
    }
}

/// A capsule from `x0` to `x1` around row `cy`, `thick` high, in `rgb` at `a`.
fn capsule_a(c: &mut Canvas, (x0, x1): (f32, f32), cy: f32, thick: f32, rgb: Rgb, a: f32) {
    let r = thick / 2.0;
    let (ax, bx) = (x0 + r, x1 - r);
    c.shape((x0, cy - r, x1, cy + r), rgb, a, true, |px, py| {
        let qx = px.clamp(ax, bx);
        ((px - qx).powi(2) + (py - cy).powi(2)).sqrt() - r
    });
}

/// The sun with its soft halo, and flat bands of cloud, some across it.
fn sun_and_clouds(c: &mut Canvas, sc: Scene, at: At, (sx, sy, r): (f32, f32, f32)) {
    for (k, a) in [(2.1, 0.10), (1.55, 0.16), (1.22, 0.28)] {
        let rr = r * k;
        c.shape((sx - rr, sy - rr, sx + rr, sy + rr), sc.glow, a, true, |px, py| ((px - sx).powi(2) + (py - sy).powi(2)).sqrt() - rr);
    }
    c.disc(sx, sy, r, sc.sun);
    // (left, right, row, thickness) in the reference, centred; near ones warm, far ones dusky.
    let near = [(940.0, 1490.0, 612.0, 24.0, 0.62), (1240.0, 1760.0, 650.0, 16.0, 0.5), (1020.0, 1300.0, 560.0, 12.0, 0.45), (700.0, 1080.0, 664.0, 14.0, 0.4)];
    let far = [(320.0, 960.0, 300.0, 30.0, 0.34), (540.0, 1150.0, 346.0, 18.0, 0.3), (1380.0, 1960.0, 236.0, 26.0, 0.3), (1500.0, 1900.0, 282.0, 14.0, 0.26), (-60.0, 420.0, 420.0, 20.0, 0.28)];
    for (x0, x1, y, th, a) in far {
        capsule_a(c, (at.c(x0), at.c(x1)), at.y(y), at.s(th), sc.cloud_far, a);
    }
    for (x0, x1, y, th, a) in near {
        capsule_a(c, (at.c(x0), at.c(x1)), at.y(y), at.s(th), sc.cloud, a);
    }
}

/// The far shore: a low headland at the left and an island at the right, on the horizon.
fn headland(c: &mut Canvas, sc: Scene, at: At) {
    let (w, h) = (c.w, c.h);
    let horizon = at.y(HORIZON);
    let colour = mix_rgb(sc.far, sc.low, 0.12);
    let px = c.px();
    let mut column = |xx: i32, top: f32| {
        if xx < 0 || xx >= w || top >= horizon {
            return;
        }
        let t0 = top.floor() as i32;
        blend(px, w, h, xx, t0, colour, 1.0 - top.fract());
        for yy in (t0 + 1).max(0)..(horizon.round() as i32).min(h) {
            set(px, w, xx, yy, colour);
        }
    };
    let reach = at.l(900.0).ceil() as i32;
    for xx in 0..reach.min(w) {
        let u = xx as f32 / at.k;
        let fall = (1.0 - u / 900.0).max(0.0).powf(0.6);
        let lift = 46.0 * fall + 7.0 * (u / 37.0).sin() * fall + 4.0 * (u / 13.0 + 1.0).sin() * fall;
        column(xx, horizon - at.s(lift));
    }
    let (i0, i1) = (at.c(1480.0), at.c(1760.0));
    for xx in i0.floor() as i32..i1.ceil() as i32 {
        let u = ((xx as f32 - i0) / (i1 - i0)).clamp(0.0, 1.0);
        let lift = 16.0 * (std::f32::consts::PI * u).sin().powf(0.7) + 3.0 * (u * 23.0).sin();
        column(xx, horizon - at.s(lift.max(0.0)));
    }
}

/// The sun's wake on the bay: short strokes under it, wider and fainter nearer.
fn wake(c: &mut Canvas, sc: Scene, at: At, (sx, _, _): (f32, f32, f32)) {
    let (horizon, band) = (at.y(HORIZON), at.y(BAND_LEFT));
    for j in 0..30u32 {
        let y = horizon + at.s(5.0 + 4.2 * j as f32 + 0.06 * (j * j) as f32);
        if y > band {
            break;
        }
        let near = (y - horizon) / (band - horizon).max(1.0);
        let half = at.s(14.0 + 120.0 * near) * (0.45 + 0.55 * hash(j));
        let x = sx + at.s((hash(j + 97) - 0.5) * 60.0 * (0.4 + near));
        let th = at.s(1.6 + 1.8 * near).max(1.0);
        capsule_a(c, (x - half, x + half), y, th, sc.shimmer, 0.6 * (1.0 - 0.75 * near));
    }
}

/// A plain pier into the bay at the left: a deck on posts with a railing, its tops and the
/// faces towards the sun lit.
fn pier(c: &mut Canvas, sc: Scene, at: At) {
    let (x0, x1) = (at.l(150.0), at.l(720.0));
    let rim = at.s(2.0).max(1.0);
    // Posts under the deck and of the railing, every 48 reference pixels.
    let mut x = at.l(166.0);
    while x < x1 {
        let wd = at.s(7.0);
        c.rect(x, at.y(752.0), x + wd, at.y(806.0), sc.plane, 1.0, true);
        c.rect(x + wd - rim, at.y(752.0), x + wd, at.y(806.0), sc.rim, 0.8, true);
        c.rect(x, at.y(716.0), x + at.s(4.5), at.y(744.0), sc.plane, 1.0, true);
        c.rect(x + at.s(4.5) - rim * 0.7, at.y(716.0), x + at.s(4.5), at.y(744.0), sc.rim, 0.7, true);
        x += at.s(48.0);
    }
    // The posts' reflections, faint.
    let mut x = at.l(166.0);
    while x < x1 {
        c.rect(x, at.y(806.0), x + at.s(7.0), at.y(830.0), sc.plane, 0.35, true);
        x += at.s(48.0);
    }
    c.rect(x0, at.y(744.0), x1, at.y(754.0), sc.plane, 1.0, true);
    c.rect(x0, at.y(744.0), x1, at.y(744.0) + rim, sc.rim, 0.9, true);
    c.rect(x0, at.y(716.0), x1, at.y(720.0), sc.plane, 1.0, true);
    c.rect(x0, at.y(716.0), x1, at.y(716.0) + rim * 0.8, sc.rim, 0.85, true);
    // A lamp at its end.
    let lx = x1 - at.s(6.0);
    c.rect(lx, at.y(660.0), lx + at.s(4.0), at.y(744.0), sc.plane, 1.0, true);
    c.disc(lx + at.s(2.0), at.y(656.0), at.s(6.0), sc.plane);
    c.disc(lx + at.s(2.0), at.y(656.0), at.s(3.0), sc.glow);
}

/// Low growth in deep teal at the bottom right, lit at its upper left.
fn bushes(c: &mut Canvas, sc: Scene, at: At) {
    let lumps = [(1470.0, 892.0, 52.0), (1570.0, 872.0, 74.0), (1680.0, 852.0, 98.0), (1810.0, 842.0, 112.0), (1930.0, 860.0, 96.0)];
    for (x, y, r) in lumps {
        let (cx, cy, rr) = (at.r(x), at.y(y), at.s(r));
        c.disc(cx - rr * 0.16, cy - rr * 0.16, rr * 0.94, sc.teal_light);
    }
    for (x, y, r) in lumps {
        let (cx, cy, rr) = (at.r(x), at.y(y), at.s(r));
        c.disc(cx + rr * 0.05, cy + rr * 0.05, rr, sc.teal);
    }
}

/// A point of the quadratic curve `p` at `t`.
fn bezier([a, b, c]: [(f32, f32); 3], t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    (u * u * a.0 + 2.0 * u * t * b.0 + t * t * c.0, u * u * a.1 + 2.0 * u * t * b.1 + t * t * c.1)
}

/// A palm: its trunk along `trunk` (base, bend, crown), `widths` reference pixels at the base
/// and the crown, lit on the side `lit` points to (1 right, -1 left); its fronds from the crown,
/// each (angle, length, droop), the whole `scale` of the reference.
fn palm(c: &mut Canvas, sc: Scene, at: At, trunk: [(f32, f32); 3], widths: (f32, f32), fronds: &[(f32, f32, f32)], scale: f32, lit: f32) {
    let rim = (at.s(2.6) * lit, -at.s(1.0));
    let len = at.s(1000.0);
    let n = (len / at.s(2.0).max(1.0)) as u32;
    for pass in 0..2 {
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let (x, y) = bezier(trunk, t);
            let r = at.s(widths.0 + (widths.1 - widths.0) * t) / 2.0;
            // A ring of the bark every so often, a little darker.
            let ring = ((t * 34.0).fract() < 0.12) as u8 as f32;
            if pass == 0 {
                c.disc(x + rim.0, y + rim.1, r, sc.rim);
            } else {
                c.disc(x, y, r, mix_rgb(sc.front, (0, 0, 0), 0.25 * ring));
            }
        }
    }
    let crown = trunk[2];
    for (k, &(deg, length, droop)) in fronds.iter().enumerate() {
        let a = (deg as f32).to_radians();
        let (dx, dy) = (a.cos(), a.sin());
        let length = at.s(length * scale);
        let point = |u: f32| (crown.0 + dx * length * u, crown.1 + dy * length * u + droop * 0.6 * length * u * u);
        // The rib, then leaflets hanging from both sides.
        let steps = (length / at.s(2.0).max(1.0)) as u32;
        for i in 0..=steps {
            let u = i as f32 / steps.max(1) as f32;
            let (x, y) = point(u);
            c.disc(x, y, at.s((5.0 - 4.0 * u) * scale).max(0.8), sc.front);
        }
        let mut u = 0.1;
        while u < 0.97 {
            let (x, y) = point(u);
            let (x2, y2) = point(u + 0.01);
            let (tx, ty) = (x2 - x, y2 - y);
            let tl = (tx * tx + ty * ty).sqrt().max(1e-3);
            let (nx, ny) = (-ty / tl, tx / tl);
            let leaf = at.s(58.0 * scale) * (1.0 - 0.75 * u) * (0.85 + 0.3 * hash(k as u32 * 131 + (u * 100.0) as u32));
            for side in [1.0f32, -1.0] {
                let (lx, ly) = (nx * side + tx / tl * 0.55, ny * side + ty / tl * 0.55 + 0.9);
                let l = (lx * lx + ly * ly).sqrt().max(1e-3);
                let tip = (x + lx / l * leaf, y + ly / l * leaf);
                leaflet(c, (x, y), tip, at.s(7.0 * scale * (1.0 - 0.55 * u)).max(1.2), sc.front);
            }
            u += 0.05;
        }
    }
}

/// A leaflet from `a` to `b`: widest a third of the way, to a point at `b`.
fn leaflet(c: &mut Canvas, a: (f32, f32), b: (f32, f32), wide: f32, rgb: Rgb) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = (dx * dx + dy * dy).max(1e-6);
    let r = wide / 2.0;
    let bbox = (a.0.min(b.0) - r, a.1.min(b.1) - r, a.0.max(b.0) + r, a.1.max(b.1) + r);
    c.shape(bbox, rgb, 1.0, true, |px, py| {
        let s = (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0);
        let half = r * if s < 0.33 { 0.45 + 0.55 * s / 0.33 } else { (1.0 - s) / 0.67 };
        ((px - a.0 - s * dx).powi(2) + (py - a.1 - s * dy).powi(2)).sqrt() - half.max(0.25)
    });
}

/// The dark band across the bottom, its top edge sloping down to the right with a warm line
/// along it and a soft shade above it.
fn band(c: &mut Canvas, sc: Scene, at: At) {
    let (w, h) = (c.w, c.h);
    let (yl, yr) = (at.y(BAND_LEFT), at.y(BAND_RIGHT));
    let (line, shade) = (at.s(1.25).max(0.75), at.s(16.0));
    let px = c.px();
    let first = ((yl.min(yr) - shade).floor() as i32).max(0);
    for yy in first..h {
        let fy = yy as f32 + 0.5;
        if fy > yl.max(yr) + line + 1.0 {
            for xx in 0..w {
                set(px, w, xx, yy, sc.band);
            }
            continue;
        }
        for xx in 0..w {
            let fx = xx as f32 + 0.5;
            let edge = yl + (yr - yl) * fx / at.w;
            let d = fy - edge;
            if d < 0.0 {
                blend(px, w, h, xx, yy, sc.band, 0.32 * (1.0 + d / shade).clamp(0.0, 1.0));
            }
            blend(px, w, h, xx, yy, sc.band, (d + 0.5).clamp(0.0, 1.0));
            let lc = (line + 0.5 - d.abs()).clamp(0.0, 1.0);
            if lc > 0.0 {
                blend(px, w, h, xx, yy, mix_rgb(sc.line_a, sc.line_b, fx / at.w), lc);
            }
        }
    }
}

/// The bar's done part: amber to coral along it.
fn bar_fill(c: &mut Canvas, (x0, y0, x1, y1): (f32, f32, f32, f32), sc: Scene) {
    let h = y1 - y0;
    let r = h / 2.0;
    let (ax, bx, cy) = (x0 + r, x1 - r, y0 + r);
    let span = (x1 - x0).max(1.0);
    let (w, hh) = (c.w, c.h);
    let px = c.px();
    for yy in (y0.floor() as i32).max(0)..(y1.ceil() as i32).min(hh) {
        for xx in (x0.floor() as i32).max(0)..(x1.ceil() as i32).min(w) {
            let (fx, fy) = (xx as f32 + 0.5, yy as f32 + 0.5);
            let qx = fx.clamp(ax, bx);
            let d = ((fx - qx).powi(2) + (fy - cy).powi(2)).sqrt() - r;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            blend(px, w, hh, xx, yy, mix_rgb(sc.line_a, sc.line_b, ((fx - x0) / span).clamp(0.0, 1.0)), cover);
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

    /// The backdrop is one test-wide resource: the tests that paint take turns.
    static PAINTING: Mutex<()> = Mutex::new(());

    /// The screen paints whole at the outputs players use, first run or cache, and is solid.
    #[test]
    fn paints_whole_and_solid() {
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        for (w, h) in [(1280, 720), (1920, 1080), (2560, 1080)] {
            for wait in [
                Wait { made: 1234, of: 7300, loading_cache: false, first_run: true, minutes_left: Some(4), ms: 7_500 },
                Wait { made: 7000, of: 7300, loading_cache: true, first_run: false, minutes_left: None, ms: 0 },
            ] {
                let Some((pw, ph, px)) = paint(&wait, w, h) else { panic!("{w}x{h} not painted") };
                assert_eq!((pw, ph, px.len()), (w, h, (w * h) as usize));
                assert!(px.iter().all(|p| p[3] == 255), "{w}x{h}: every pixel solid");
            }
        }
        release();
    }

    /// A look paints only its two strips over the kept backdrop, and the end of the wait lets
    /// the backdrop go.
    #[test]
    fn a_look_changes_only_its_strips_and_the_end_lets_the_backdrop_go() {
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        let (w, h) = (1920u32, 1080u32);
        let one = Wait { made: 100, of: 7300, loading_cache: false, first_run: true, minutes_left: Some(9), ms: 0 };
        let two = Wait { made: 5100, of: 7300, loading_cache: true, first_run: false, minutes_left: None, ms: TIP_MS };
        let (_, _, a) = paint(&one, w, h).unwrap();
        assert_eq!(BACKDROPS.lock().unwrap().len(), 1);
        let (_, _, b) = paint(&two, w, h).unwrap();
        let at = At::new(w, h);
        let strips = [(at.y(STATUS_ROWS.0).floor() as u32, at.y(STATUS_ROWS.1).ceil() as u32), (at.y(BAND_ROWS).floor() as u32, h)];
        let in_strip = |y: u32| strips.iter().any(|&(a, b)| (a..b).contains(&y));
        let mut changed = 0;
        for y in 0..h {
            let row = (y * w) as usize..((y + 1) * w) as usize;
            if in_strip(y) {
                changed += usize::from(a[row.clone()] != b[row]);
            } else {
                assert_eq!(a[row.clone()], b[row], "row {y} lies outside the strips and must not change");
            }
        }
        assert!(changed > 0, "the share, the count and the tip changed");
        release();
        assert!(BACKDROPS.lock().unwrap().is_empty());
    }

    /// The scenes turn by themselves, golden hour to dusk to night and back, each faded into
    /// the next: two backdrops kept while it fades, one again after.
    #[test]
    fn the_scenes_turn_and_fade_into_each_other() {
        use larp_gpu::overlay::{WAIT_FADE_MS, WAIT_SCENE_MS};
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        let period = WAIT_SCENE_MS + WAIT_FADE_MS;
        assert_eq!(scene_at(0), (0, None));
        assert_eq!(scene_at(WAIT_SCENE_MS - 1), (0, None));
        assert_eq!(scene_at(WAIT_SCENE_MS + WAIT_FADE_MS / 2), (0, Some((1, 0.5))));
        assert_eq!(scene_at(period), (1, None));
        assert_eq!(scene_at(2 * period + WAIT_SCENE_MS).1.map(|f| f.0), Some(0), "night fades back into golden hour");
        assert_eq!(scene_at(3 * period), (0, None));
        assert_eq!(SCENES[0].mix(SCENES[1], 0.0), SCENES[0]);
        assert_eq!(SCENES[0].mix(SCENES[1], 1.0), SCENES[1]);

        let (w, h) = (640u32, 360u32);
        let wait = |ms| Wait { made: 100, of: 7300, ms, ..Wait::default() };
        let sky = |px: &[[u8; 4]]| px[(h / 3 * w + w / 2) as usize];
        let (_, _, gold) = paint(&wait(0), w, h).unwrap();
        let (_, _, half) = paint(&wait(WAIT_SCENE_MS + WAIT_FADE_MS / 2), w, h).unwrap();
        assert_eq!(BACKDROPS.lock().unwrap().len(), 2, "both scenes kept while it fades");
        let (_, _, dusk) = paint(&wait(period), w, h).unwrap();
        assert_eq!(BACKDROPS.lock().unwrap().len(), 1, "the faded one let go");
        let (g, m, d) = (sky(&gold), sky(&half), sky(&dusk));
        assert_ne!(g, d);
        for c in 0..3 {
            assert!(m[c] >= g[c].min(d[c]) && m[c] <= g[c].max(d[c]), "the fade lies between the two: {g:?} {m:?} {d:?}");
        }
        release();
    }

    /// Writes the screen as pictures to look at (`LARP_MENU_SHOT` names a folder), and what a
    /// look costs: the first (the backdrop painted) and the next ones (two strips).
    #[test]
    #[ignore = "writes pictures; run with LARP_MENU_SHOT"]
    fn wait_pictures() {
        let Some(dir) = std::env::var_os("LARP_MENU_SHOT") else { return };
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        // The language LARP_LANGUAGE names, as at a start.
        larp_core::i18n::initialize(None);
        let lang = larp_core::i18n::language().to_owned();
        let shots = [
            ("first-run", Wait { made: 2873, of: 7300, loading_cache: false, first_run: true, minutes_left: Some(4), ms: 3_100 }),
            ("cache", Wait { made: 6120, of: 7841, loading_cache: true, first_run: false, minutes_left: None, ms: 13_000 }),
        ];
        let write = |name: String, (w, h, px): (u32, u32, Vec<[u8; 4]>)| {
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in px {
                ppm.extend_from_slice(&p[..3]);
            }
            std::fs::write(std::path::Path::new(&dir).join(format!("wait-{lang}-{name}-{w}x{h}.ppm")), ppm).unwrap();
        };
        for (w, h) in [(1920, 1080), (2560, 1080)] {
            for (name, wait) in shots {
                write(name.to_owned(), paint(&wait, w, h).unwrap());
            }
        }
        release();
        // The scenes after the first, and the fades into them, halfway.
        use larp_gpu::overlay::{WAIT_FADE_MS, WAIT_SCENE_MS};
        let period = WAIT_SCENE_MS + WAIT_FADE_MS;
        for (name, ms) in [
            ("fade-to-dusk", WAIT_SCENE_MS + WAIT_FADE_MS / 2),
            ("dusk", period + 1000),
            ("fade-to-night", period + WAIT_SCENE_MS + WAIT_FADE_MS / 2),
            ("night", 2 * period + 1000),
        ] {
            write(format!("scene-{name}"), paint(&Wait { ms, ..shots[0].1 }, 1920, 1080).unwrap());
        }
        release();
        for (w, h) in [(1920, 1080), (2560, 1440), (3840, 2160)] {
            let mut wait = shots[0].1;
            let start = std::time::Instant::now();
            assert!(paint(&wait, w, h).is_some());
            let first = start.elapsed().as_secs_f64() * 1000.0;
            let start = std::time::Instant::now();
            for _ in 0..8 {
                wait.made += 40;
                wait.ms += 250;
                assert!(paint(&wait, w, h).is_some());
            }
            let next = start.elapsed().as_secs_f64() * 1000.0 / 8.0;
            // A fade: the next scene's backdrop painted once, then two mixed at each look.
            wait.ms = WAIT_SCENE_MS;
            let start = std::time::Instant::now();
            assert!(paint(&wait, w, h).is_some());
            let fade_first = start.elapsed().as_secs_f64() * 1000.0;
            let start = std::time::Instant::now();
            for _ in 0..8 {
                wait.ms += WAIT_FADE_MS / 12;
                assert!(paint(&wait, w, h).is_some());
            }
            let fade = start.elapsed().as_secs_f64() * 1000.0 / 8.0;
            println!("wait screen {w}x{h}: first look {first:.1} ms (the backdrop), then {next:.1} ms a look; a fade's first {fade_first:.1} ms, then {fade:.1} ms a look");
            release();
        }
    }
}
