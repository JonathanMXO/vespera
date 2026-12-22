//! The performance panels, painted: the frame thread only records frame times ([`frame`]); a
//! thread of its own paints the panel twice a second (GDI, Windows' own fonts) into a picture the
//! overlay blends over the output. The drawing is the author's own, ported from his panels for
//! VIctory and Darner (`painted/*`).

mod canvas;
mod medium;
mod paint;
mod small;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use paint::Snapshot;

/// How often the panel is painted anew.
const EVERY: Duration = Duration::from_millis(500);
/// What the 1 % low is of.
const MINUTE_MS: f64 = 60_000.0;
/// After the panel opens, frames are not counted for this long (the first frames after a load or
/// a switch are not the game's usual ones).
const WARM_MS: f64 = 2000.0;
/// The shortest while a rate is figured over.
const MIN_RATE_MS: f64 = 100.0;

/// The output's size the panel was last asked for, as `width << 32 | height` (0: not yet).
static OUTPUT: AtomicU64 = AtomicU64::new(0);

/// The frames recorded while the panel shows.
struct Recorder {
    start: Instant,
    /// The last minute's counted frames: when each ended (ms since `start`) and its time.
    minute: VecDeque<(f64, f32)>,
    /// The presents' count and the time at the last paint, and the title's frames since.
    counts: (u64, f64, u32),
    last_paint: f64,
    /// When the last frame was noted.
    last_frame: Option<Instant>,
    to_paint: Sender<Snapshot>,
}

static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);

/// One of the title's frames reached the host's present, while the small panel shows.
pub(super) fn frame(presents: u64) {
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    // The size is read again under the lock that hiding the panel takes: a present that read it
    // before F9 turned the panel off must not make a record (and a thread) anew.
    if super::perf::size() != super::perf::Size::Small {
        return;
    }
    let r = held.get_or_insert_with(|| Recorder {
        start: Instant::now(),
        minute: VecDeque::new(),
        counts: (presents, 0.0, 0),
        last_paint: -1e9,
        last_frame: None,
        to_paint: painter(),
    });
    let at = Instant::now();
    let now = at.duration_since(r.start).as_secs_f64() * 1000.0;
    // (The time since the last frame: none at the first.)
    let ms = r
        .last_frame
        .replace(at)
        .map_or(0.0, |last| at.duration_since(last).as_secs_f32() * 1000.0);
    r.counts.2 += 1;
    if ms > 0.0 && now >= WARM_MS {
        r.minute.push_back((now, ms));
        while r.minute.front().is_some_and(|f| now - f.0 > MINUTE_MS) {
            r.minute.pop_front();
        }
    }
    // (Not at the first frames: a rate over a few milliseconds is not one.)
    if now - r.last_paint < EVERY.as_secs_f64() * 1000.0 || now - r.counts.1 < MIN_RATE_MS {
        return;
    }
    r.last_paint = now;
    let snapshot = r.snapshot(now, presents);
    let _ = r.to_paint.send(snapshot);
}

/// The medium panel's painting thread, while that panel shows.
static MEDIUM: Mutex<Option<Sender<super::Panel>>> = Mutex::new(None);

/// The medium panel's rows as they stand: painted by a thread of its own, not by the one that
/// presents.
pub(super) fn medium(panel: super::Panel) {
    let mut held = MEDIUM.lock().unwrap_or_else(|e| e.into_inner());
    if super::perf::size() != super::perf::Size::Medium {
        return;
    }
    let to = held.get_or_insert_with(|| {
        let (to, from) = std::sync::mpsc::channel::<super::Panel>();
        let _ = std::thread::Builder::new().name("larp-perf-panel".into()).spawn(move || medium_loop(from));
        to
    });
    let _ = to.send(panel);
}

fn medium_loop(from: Receiver<super::Panel>) {
    let mut widest = (0, 0);
    while let Ok(mut panel) = from.recv() {
        while let Ok(newer) = from.try_recv() {
            panel = newer;
        }
        // The width holds for one size of the letters.
        let (_, height) = output();
        let letters = (height as f32 * super::panels::scale()).round() as u32;
        if widest.0 != letters {
            widest = (letters, 0);
        }
        let mut canvas = medium::paint(&panel, height, widest.1);
        widest.1 = canvas.w;
        let ground = glaze(&mut canvas, 20.0 * small::scale(height) * super::panels::scale());
        let strip = Arc::new((canvas.w, canvas.h, straight(&canvas.px)));
        // Under the lock a change of size takes: a picture made as the panel is hidden is not
        // shown after.
        let held = MEDIUM.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() && super::perf::size() == super::perf::Size::Medium {
            super::show_painted_in_corner(shows(strip), ground);
        }
    }
}

/// F9 or the menu changed the panel's size to `size`: the record goes with the panel.
pub(super) fn sized(size: super::perf::Size) {
    if size != super::perf::Size::Medium {
        *MEDIUM.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    // Under the record's lock, with the painting thread's showing the picture: what it paints for
    // the size left is not shown after this.
    let mut held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
    if size != super::perf::Size::Small {
        *held = None;
    }
    if size == super::perf::Size::Off {
        super::hide_corner();
    }
}

impl Recorder {
    fn snapshot(&mut self, now: f64, presents: u64) -> Snapshot {
        // Rates over the last paint's while.
        let (presents0, at0, frames) = self.counts;
        let secs = ((now - at0) / 1000.0).max(0.001);
        let title = f64::from(frames) / secs;
        let screen = (presents - presents0) as f64 / secs;
        self.counts = (presents, now, 0);
        let lows = super::perf::frame_lows(self.minute.iter().map(|f| f.1));
        let (times, _, amd, streamline) = super::perf::generation();
        let (_, height) = output();
        let vram = crate::host::host()
            .and_then(|h| h.video_memory_groups())
            .map(|g| (g[0][1], g[0][0]));
        Snapshot {
            fps: title,
            frame_ms: if title > 0.0 { 1000.0 / title } else { 0.0 },
            low1_fps: lows.map_or(0.0, |[ms, _, _]| 1000.0 / f64::from(ms)),
            generation: (times, amd),
            // (Through Streamline our presents are the title's: the generated ones are its own.)
            screen_fps: if times > 1 && streamline {
                title * f64::from(times)
            } else if times > 1 {
                screen
            } else {
                title
            },
            vram,
            counted: lows.is_some(),

            height,
        }
    }
}

fn output() -> (u32, u32) {
    match OUTPUT.load(Ordering::Relaxed) {
        0 => (1920, 1080),
        v => ((v >> 32) as u32, v as u32),
    }
}

/// A painted picture: its size and straight-alpha pixels.
type Strip = Arc<(u32, u32, Vec<[u8; 4]>)>;

/// Starts the painting thread; it ends when the recorder (the sender) goes.
fn painter() -> Sender<Snapshot> {
    let (to, from) = std::sync::mpsc::channel::<Snapshot>();
    let _ = std::thread::Builder::new()
        .name("larp-perf-panel".into())
        .spawn(move || paint_loop(from));
    to
}

fn paint_loop(from: Receiver<Snapshot>) {
    while let Ok(mut s) = from.recv() {
        // Only the newest.
        while let Ok(newer) = from.try_recv() {
            s = newer;
        }
        if RECORDER.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            continue;
        }
        let mut canvas = small::paint(&s, s.height);
        let round = canvas.h as f32 / 2.0;
        let ground = glaze(&mut canvas, round);
        let strip = Arc::new((canvas.w, canvas.h, straight(&canvas.px)));
        // Under the record's lock, which a change of size takes: a picture made as the panel is
        // hidden is not shown after.
        let held = RECORDER.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() && super::perf::size() == super::perf::Size::Small {
            super::show_painted_in_corner(shows(strip), ground);
        }
    }
}

/// The glass under a premultiplied picture: the colour chosen in the menu as strong as chosen
/// there, corners of radius `r`, and a hair of light along the edge. Gives the background's alpha.
fn glaze(canvas: &mut canvas::Canvas, r: f32) -> u8 {
    let ground = super::ground(0.9 * super::panels::opacity());
    let solid = f32::from(ground) / 255.0;
    // At the picture's corners: top left, top right, bottom left, bottom right.
    let colour = super::panels::background();
    let (w, h) = (canvas.w as usize, canvas.h as usize);
    let edge = (0.0, 0.0, w as f32, h as f32);
    let hair = (h as f32 / 400.0).clamp(1.0, 2.0);
    let within = (hair, hair, w as f32 - hair, h as f32 - hair);
    for (y, row) in canvas.px.chunks_exact_mut(w * 4).enumerate() {
        let fy = y as f32 / h.max(2).saturating_sub(1) as f32;
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let fx = x as f32 / w.max(2).saturating_sub(1) as f32;
            let mid = (x as f32 + 0.5, y as f32 + 0.5);
            let cover = canvas::inside(mid, edge, r);
            // (Brighter at the top, where light would fall.)
            let light = (cover - canvas::inside(mid, within, r - hair)).max(0.0) * (0.30 - 0.18 * fy);
            let a = f32::from(p[3]) / 255.0;
            for i in 0..3 {
                let top = colour[0][i] + (colour[1][i] - colour[0][i]) * fx;
                let bottom = colour[2][i] + (colour[3][i] - colour[2][i]) * fx;
                let under = (top + (bottom - top) * fy) * solid * cover;
                let lit = under * (1.0 - light) + 255.0 * light;
                p[i] = (f32::from(p[i]) + (1.0 - a) * lit).round().min(255.0) as u8;
            }
            let under = solid * cover;
            p[3] = ((a + (1.0 - a) * (under * (1.0 - light) + light)) * 255.0).round() as u8;
        }
    }
    ground
}

/// Premultiplied RGBA bytes as straight-alpha pixels.
fn straight(px: &[u8]) -> Vec<[u8; 4]> {
    px.chunks_exact(4)
        .map(|p| {
            let a = p[3];
            if a == 0 {
                [0, 0, 0, 0]
            } else {
                let un =
                    |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                [un(p[0]), un(p[1]), un(p[2]), a]
            }
        })
        .collect()
}

/// A painter for the overlay giving `strip`, if it was painted for that output.
fn shows(strip: Strip) -> super::Painter {
    let painted_for = output();
    Arc::new(move |w, h| {
        OUTPUT.store((u64::from(w) << 32) | u64::from(h), Ordering::Relaxed);
        // (Whether it fits is the overlay's to say, once squeezed as the picture is.)
        ((w, h) == painted_for && strip.1 > 0).then(|| (strip.0, strip.1, strip.2.clone()))
    })
}

/// The panels with the figures of a run, for pictures of them.
#[cfg(test)]
pub(super) fn samples(height: u32) -> Vec<(&'static str, u32, u32, Vec<[u8; 4]>, u8)> {
    use super::{Band, Panel, Row, Span, Tone};
    let s = Snapshot {
        fps: 17.0,
        frame_ms: 57.2,
        low1_fps: 9.0,
        generation: (2, false),
        screen_fps: 35.0,
        vram: Some((5047 << 20, 5120 << 20)),
        counted: true,
        height,
    };
    let span = |column, text: &str, tone| Span { column, text: text.into(), tone };
    let line = |label: &str, value: &str, tone| Row {
        band: Band::Plain,
        spans: vec![span(0, label, Tone::Dim), span(30 - value.chars().count() as u16, value, tone)],
    };
    let pool = |label: &str, value: &str, c| Row { band: Band::Plain, spans: vec![span(0, label, Tone::Rgb(c)), span(24, value, Tone::Text)] };
    let bars = (0..120).map(|i: u32| {
        let hitch = i % 41 == 23;
        (if hitch { 235 } else { (92 + i * 37 % 29) as u8 }, if hitch { Tone::Fixed } else { Tone::Value })
    });
    let colours = [[86, 156, 255], [255, 146, 72], [184, 124, 255], [255, 98, 124], [84, 92, 110]];
    let panel = Panel {
        columns: 30,
        rows: vec![
            Row {
                band: Band::Head,
                spans: vec![
                    span(0, "17", Tone::Heading),
                    span(5, "(35)", Tone::Rgb([132, 204, 148])),
                    span(10, "fps", Tone::Dim),
                    span(23, "57.2 ms", Tone::Value),
                ],
            },
            Row { band: Band::Bars(bars.collect()), spans: Vec::new() },
            line("1% más lento", "  9 fps    111 ms", Tone::Value),
            line("0.1% más lento", "  7 fps    149 ms", Tone::Value),
            line("Peor cuadro", "  7 fps    149 ms", Tone::Dim),
            line("GPU", "100%  48 MB/frame", Tone::Value),
            line("RAM", "7.5 GB", Tone::Value),
            line("VRAM", "4.9 / 4.8 / 5.0 GB", Tone::Fixed),
            Row {
                band: Band::Meter { parts: colours.iter().zip([13000, 11000, 9000, 2600, 27000]).map(|(&c, n)| (n, c)).collect(), mark: Some(65000), thick: 4 },
                spans: Vec::new(),
            },
            pool("Texturas en streaming", "927 MB", colours[0]),
            pool("Texturas", "813 MB", colours[1]),
            pool("Geometría", "692 MB", colours[2]),
            pool("Trazado de rayos", "197 MB", colours[3]),
            line("Pipelines", "4824", Tone::Value),
        ],
    };
    let mut made = vec![("f9-discreto", small::paint(&s, height), 0.5), ("f9-completo", medium::paint(&panel, height, 0), 0.0)];
    made.drain(..)
        .map(|(name, mut c, pill)| {
            let round = if pill > 0.0 { c.h as f32 / 2.0 } else { 20.0 * small::scale(height) };
            let ground = glaze(&mut c, round);
            (name, c.w, c.h, straight(&c.px), ground)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recorder with `frames` counted frames in its last minute, as 10 ms ones.
    fn recorder_with(frames: usize) -> Recorder {
        let (to_paint, _) = std::sync::mpsc::channel();
        Recorder {
            start: Instant::now(),
            minute: (0..frames).map(|i| (i as f64, 10.0)).collect(),
            counts: (0, 0.0, 0),
            last_paint: -1e9,
            last_frame: None,
            to_paint,
        }
    }

    /// The 1 % low is shown from 100 frames and includes the whole slow tail.
    #[test]
    fn low_needs_enough_frames() {
        assert!(!recorder_with(0).snapshot(1000.0, 0).counted);
        assert!(!recorder_with(1).snapshot(1000.0, 0).counted);
        assert!(!recorder_with(99).snapshot(1000.0, 0).counted);
        assert!(recorder_with(100).snapshot(1000.0, 0).counted);
        let mut r = recorder_with(200);
        r.minute[0].1 = 90.0;
        assert_eq!(r.snapshot(2000.0, 0).low1_fps, 20.0);
    }

    /// Both panels at several screens' sizes: glass inside, nothing in the round corners.
    #[test]
    fn the_panels_are_glass_with_round_corners() {
        for height in [720, 1080, 1440, 2160] {
            for (name, w, h, px, ground) in samples(height) {
                assert_eq!(px.len(), (w * h) as usize);
                assert_eq!(px[0][3], 0, "{name} at {height}: its corner");
                assert!(w < height * 16 / 9 / 2 && h < height * 3 / 4, "{name} at {height}: {w}x{h}");
                assert!(px.iter().filter(|p| p[3] == ground).count() > px.len() / 4, "{name} at {height}: its ground");
                assert!(px.iter().any(|p| p[3] > 250), "{name} at {height}: its letters");
            }
        }
    }
}
