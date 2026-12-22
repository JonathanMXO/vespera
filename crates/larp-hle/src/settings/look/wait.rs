//! One opaque night view per output: the launcher's bay, whose windows light
//! up with the share made. Only they and the inset data area change.
//! The overlay still owns a complete RGBA image for each upload.

use super::{Canvas, Font, Rgb, SORA, mix_rgb};
use larp_core::i18n::{format, text as t};
use larp_gpu::overlay::{self, WAIT_MOTION_MS, WAIT_TIP_MS, Wait, WaitStyle};
use std::sync::Mutex;

const NIGHT: Rgb = (9, 9, 20);
const IVORY: Rgb = (255, 248, 241);
const AMBER: Rgb = (255, 188, 141);
const CORAL: Rgb = (255, 150, 151);
const TRACK: Rgb = (55, 54, 69);

pub(in crate::settings) fn register() {
    // Defer even the first allocation. The overlay has a native reserve panel.
    overlay::set_wait_release(release);
    overlay::set_wait_style(|| (!crate::modules::lifecycle::ending()).then(style));
    overlay::set_wait_painter(paint);
}

#[cfg(windows)]
fn style() -> WaitStyle {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SPI_GETDISABLEOVERLAPPEDCONTENT, SPI_GETHIGHCONTRAST, SystemParametersInfoW,
    };
    #[repr(C)]
    struct Contrast {
        size: u32,
        flags: u32,
        scheme: *mut u16,
    }
    let size = size_of::<Contrast>() as u32;
    let mut hc = Contrast {
        size,
        flags: 0,
        scheme: std::ptr::null_mut(),
    };
    let mut animation = 1i32;
    let mut simple = 0i32;
    // SAFETY: each query writes the documented structure or a Win32 BOOL.
    unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, (&raw mut hc).cast(), 0);
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animation).cast(), 0);
        SystemParametersInfoW(SPI_GETDISABLEOVERLAPPEDCONTENT, 0, (&raw mut simple).cast(), 0);
    }
    let contrast = hc.flags & 1 != 0;
    // Desktop transparency is independent of client-area animations.
    // Sample once per process, never open the registry on each redraw.
    static TRANSPARENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let glass = *TRANSPARENT.get_or_init(|| {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
        use windows_sys::core::w;
        let mut value = 1u32;
        let mut size = 4u32;
        // SAFETY: read-only DWORD query into the matching local storage.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("EnableTransparency"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut value).cast(),
                &mut size,
            )
        };
        status != 0 || value != 0
    });
    let solid = contrast || simple != 0 || !glass;
    WaitStyle {
        contrast,
        solid,
        motion: !contrast && simple == 0 && animation != 0,
    }
}

#[cfg(not(windows))]
fn style() -> WaitStyle {
    WaitStyle {
        contrast: false,
        solid: true,
        motion: false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct View {
    w: u32,
    h: u32,
    dpi: (u32, u32),
    style: WaitStyle,
    chinese: bool,
}

#[derive(Clone, Copy)]
struct Layout {
    s: f32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    foot: i32,
    pad: f32,
    /// The share's and the heading's letters, and the height of their row.
    share: f32,
    title: f32,
    head: f32,
}

impl View {
    fn layout(self) -> Option<Layout> {
        // Bound the DIB, its signed byte length and the retained surface.
        if self.w < 240
            || self.h < 135
            || self.w > 16384
            || self.h > 16384
            || u64::from(self.w) * u64::from(self.h) > 16_777_216
        {
            return None;
        }
        let (w, h) = (self.w as f32, self.h as f32);
        let (dpi, client) = self.dpi;
        let stretch = if client == 0 { 1.0 } else { h / client as f32 };
        let s = (dpi as f32 / 96.0 * stretch)
            .clamp(0.7, 4.0)
            .min(h / 470.0)
            .min(w / 420.0);
        let logical = w / s;
        let pad = (logical * 0.03).clamp(22.0, 44.0);
        let x = (w * 0.053).round() as i32;
        let width = (720.0 * s).round().min(w - 2.0 * x as f32) as i32;
        let inner = width as f32 / s - 2.0 * pad;
        let share = (inner * 0.146).clamp(40.0, 92.0);
        let title = (inner * 0.0555).clamp(22.0, 35.0);
        let head = share.max(title + 57.0);
        let height = ((148.0 + head + 2.0 * pad) * s).round() as i32;
        let foot = (60.0 * s).round() as i32;
        // Centre the card itself. The optional shortcut has reserved room
        // below it and never pushes the other fields up when it appears.
        let spare = self.h as i32 - height;
        let y = (spare / 2).min(spare - foot - (12.0 * s) as i32).max((73.0 * s).ceil() as i32);
        Some(Layout {
            s,
            x,
            y,
            w: width,
            h: height,
            foot,
            pad: pad * s,
            share: share * s,
            title: title * s,
            head: head * s,
        })
    }
}

fn cover(w: i32, h: i32) -> [i32; 4] {
    let factor = (w as f64 / 1280.0).max(h as f64 / 720.0);
    let sw = (1280.0 * factor).ceil() as i32;
    let sh = (720.0 * factor).ceil() as i32;
    [((w - sw) as f64 * 0.53).round() as i32, (h - sh) / 2, sw, sh]
}

// Only the trusted, embedded images enter the system decoder. No file
// lookup, user paths, external codecs or lifetime across presentations.
#[cfg(windows)]
mod art {
    use super::Canvas;
    use std::ffi::c_void;
    use windows::{Win32::System::Com::IStream, core::Interface};

    type Handle = *mut c_void;
    #[repr(C)]
    struct Startup {
        version: u32,
        callback: Handle,
        suppress_thread: i32,
        suppress_codecs: i32,
    }

    #[link(name = "shlwapi")]
    unsafe extern "system" {
        fn SHCreateMemStream(data: *const u8, bytes: u32) -> Handle;
    }
    #[link(name = "gdiplus")]
    unsafe extern "system" {
        fn GdiplusStartup(token: *mut usize, options: *const Startup, output: Handle) -> i32;
        fn GdiplusShutdown(token: usize);
        fn GdipLoadImageFromStream(stream: Handle, image: *mut Handle) -> i32;
        fn GdipDisposeImage(image: Handle) -> i32;
        fn GdipCreateFromHDC(dc: Handle, graphics: *mut Handle) -> i32;
        fn GdipDeleteGraphics(graphics: Handle) -> i32;
        fn GdipSetInterpolationMode(graphics: Handle, mode: i32) -> i32;
        fn GdipDrawImageRectI(graphics: Handle, image: Handle, x: i32, y: i32, w: i32, h: i32) -> i32;
    }

    pub(super) struct Session(usize);
    impl Session {
        pub(super) fn open() -> Option<Self> {
            let input = Startup {
                version: 1,
                callback: std::ptr::null_mut(),
                suppress_thread: 0,
                suppress_codecs: 1,
            };
            let mut token = 0;
            // SAFETY: version-one input, default thread, no startup output.
            let status = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
            (status == 0).then(|| Self(token))
        }
        pub(super) fn draw(&self, canvas: &mut Canvas, bytes: &'static [u8], [x, y, w, h]: [i32; 4]) -> bool {
            // SAFETY: the buffer is static. Adopt the returned COM reference
            // once. Keep it live through disposal of the source image. The
            // private DC is used exclusively until Graphics has been deleted.
            unsafe {
                let raw = SHCreateMemStream(bytes.as_ptr(), bytes.len() as u32);
                if raw.is_null() {
                    return false;
                }
                let stream = IStream::from_raw(raw);
                let mut image = std::ptr::null_mut();
                if GdipLoadImageFromStream(stream.as_raw(), &mut image) != 0 {
                    return false;
                }
                let mut graphics = std::ptr::null_mut();
                let ok = if GdipCreateFromHDC(canvas.dc, &mut graphics) == 0 {
                    GdipSetInterpolationMode(graphics, 7);
                    let result = GdipDrawImageRectI(graphics, image, x, y, w, h);
                    GdipDeleteGraphics(graphics);
                    result == 0
                } else {
                    false
                };
                GdipDisposeImage(image);
                ok
            }
        }
    }
    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: one successful startup, all local GDI+ objects disposed.
            unsafe { GdiplusShutdown(self.0) }
        }
    }
}

/// The bay at night with its windows lit or dark: the launcher's pictures,
/// framed alike to the pixel, and the palms it lays over both.
const LIT: &[u8] = include_bytes!("../../../../../launcher/art/noche.jpg");
const DARK: &[u8] = include_bytes!("../../../../../launcher/art/noche-off.jpg");

fn night(c: &mut Canvas, view: View, at: Layout, city: &'static [u8]) {
    let (w, h) = (c.w, c.h);
    let s = at.s;
    let mark = (38.0 * s).round() as i32;
    let x = (w as f32 * 0.053).round() as i32;
    let mid = if h as f32 / s <= 650.0 { 37.0 * s } else { 52.0 * s };
    #[cfg(windows)]
    let session = (!view.style.contrast).then(art::Session::open).flatten();
    #[cfg(windows)]
    let city = session.as_ref().is_some_and(|a| {
        let [x, y, sw, sh] = cover(w, h);
        let e = f64::from(sw) / 1344.0;
        let palms = [x + (1040.0 * e) as i32, y, (304.0 * e).ceil() as i32, sh];
        let shown = a.draw(c, city, [x, y, sw, sh]);
        a.draw(c, include_bytes!("../../../../../launcher/art/palmeras.png"), palms);
        shown
    });
    #[cfg(not(windows))]
    let city = false;
    // Keep the horizon clear. Fade to midnight on the left and below
    // the water. The same pass supplies an opaque gradient without art.
    let px = c.px();
    let shade: Vec<_> = (0..w).map(|i| (0.87 - 1.26 * i as f32 / w as f32).max(0.0)).collect();
    for (y, row) in px.chunks_exact_mut(4 * w as usize).enumerate() {
        let v = y as f32 / h as f32;
        let dusk = ((v - 0.42) * 1.75).clamp(0.0, 1.0);
        let tint = mix_rgb((20, 23, 46), (92, 61, 89), (1.0 - (v - 0.4).abs() * 2.5).max(0.0));
        for (p, &left) in row.chunks_exact_mut(4).zip(&shade) {
            let sky = if city { (p[2], p[1], p[0]) } else { tint };
            let (r, g, b) = if view.style.contrast {
                (0, 0, 0)
            } else {
                mix_rgb(sky, NIGHT, left.max(dusk))
            };
            p.copy_from_slice(&[b, g, r, 255]);
        }
    }
    #[cfg(windows)]
    let logo = session.as_ref().is_some_and(|a| {
        a.draw(
            c,
            include_bytes!("../../../../../assets/vespera-logo.png"),
            [x, mid.round() as i32 - mark / 2, mark, mark],
        )
    });
    #[cfg(not(windows))]
    let logo = false;
    let mut start = x as f32 + if logo { mark as f32 + 12.0 * s } else { 0.0 };
    let f = font(SORA, 15.0 * s, 600);
    for letter in ["V", "E", "S", "P", "E", "R", "A"] {
        c.ink(start, mid, letter, f, IVORY);
        start += c.width(letter, f) + 4.0 * s;
    }
}

// Average a sparse neighbourhood at each grid node before touching
// the card. Interpolate the blurred nodes only inside the rounded glass.
fn glass(c: &mut Canvas, a: Layout, style: WaitStyle) {
    let (w, h) = (c.w, c.h);
    let px = c.px();
    let step = (16.0 * a.s).round().max(4.0) as i32;
    let cols = (a.w / step + 2) as usize;
    let rows = (a.h / step + 2) as usize;
    let mut grid = Vec::new();
    if !style.solid {
        for j in 0..rows {
            for i in 0..cols {
                let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                for dy in -3..=3 {
                    for dx in -3..=3 {
                        let y = (a.y + j as i32 * step + dy * step / 2).clamp(0, h - 1);
                        let x = (a.x + i as i32 * step + dx * step / 2).clamp(0, w - 1);
                        let pos = ((y * w + x) * 4) as usize;
                        r += u32::from(px[pos + 2]);
                        g += u32::from(px[pos + 1]);
                        b += u32::from(px[pos]);
                    }
                }
                grid.push(((r / 49) as u8, (g / 49) as u8, (b / 49) as u8));
            }
        }
    }
    let radius = 24.0 * a.s;
    for j in 0..a.h {
        let v = j as f32 / a.h as f32;
        for i in 0..a.w {
            let dx = i.min(a.w - 1 - i) as f32 + 0.5;
            let dy = j.min(a.h - 1 - j) as f32 + 0.5;
            let edge = if dx < radius && dy < radius {
                radius - (radius - dx).hypot(radius - dy)
            } else {
                dx.min(dy)
            };
            if edge <= -0.5 {
                continue;
            }
            let mut col = if style.contrast {
                (0, 0, 0)
            } else if style.solid {
                (25, 25, 36)
            } else {
                let k = (j / step) as usize * cols + (i / step) as usize;
                let row = |k: usize| mix_rgb(grid[k], grid[k + 1], (i % step) as f32 / step as f32);
                let blur = mix_rgb(row(k), row(k + cols), (j % step) as f32 / step as f32);
                mix_rgb(blur, mix_rgb((30, 28, 43), (15, 16, 29), v), 0.73)
            };
            let u = i as f32 / a.w as f32;
            let line = if style.contrast {
                (255, 255, 255)
            } else if j == 0 && dx > radius {
                mix_rgb(AMBER, CORAL, u)
            } else {
                mix_rgb(col, IVORY, 0.16)
            };
            col = mix_rgb(line, col, (edge - 0.5).clamp(0.0, 1.0));
            Canvas::put(px, w, h, a.x + i, a.y + j, col, (edge + 0.5).min(1.0), true);
        }
    }
}

fn font(face: &'static str, px: f32, weight: i32) -> Font {
    (face, px.round().max(6.0) as u32, weight)
}

struct Backdrop {
    view: View,
    pixels: Vec<[u8; 4]>,
    lights: Vec<Light>,
    /// The share of the city lit so far: it never goes dark again, also
    /// where another batch begins.
    lit: f32,
}

/// A pixel the lit windows change: where, its colour lit, and the share made
/// from which its window is on, in 255ths.
type Light = (u32, [u8; 3], u8);

/// When the window at `(x, y)` of the picture goes on, windows being about
/// this far apart in it: scattered, the same at every start, and without an
/// edge from one to the next (the street's lights are one long glow).
fn window(x: f32, y: f32) -> u8 {
    let at = |i: u32, j: u32| {
        let mut n = (i.wrapping_mul(0x9E37_79B1) ^ j.wrapping_mul(0x85EB_CA77)).wrapping_mul(0xC2B2_AE3D);
        n ^= n >> 15;
        (n % 225) as f32
    };
    let (x, y) = (x.max(0.0) / 8.0, y.max(0.0) / 7.9);
    let (i, j) = (x as u32, y as u32);
    let ease = |v: f32| v * v * (3.0 - 2.0 * v);
    let (u, v) = (ease(x.fract()), ease(y.fract()));
    let row = |j| at(i, j) * (1.0 - u) + at(i + 1, j) * u;
    (row(j) * (1.0 - v) + row(j + 1) * v) as u8
}

/// What `lit` changes of `dark` outside the card.
fn lights(dark: &[u8], lit: &[u8], view: View, at: Layout) -> Vec<Light> {
    let [x0, y0, sw, _] = cover(view.w as i32, view.h as i32);
    let unit = sw as f32 / 1280.0;
    let mut out = Vec::new();
    for (i, (d, l)) in dark.chunks_exact(4).zip(lit.chunks_exact(4)).enumerate() {
        if (0..3).all(|k| l[k].abs_diff(d[k]) <= 5) {
            continue;
        }
        let (x, y) = ((i as u32 % view.w) as i32, (i as u32 / view.w) as i32);
        if x < at.x + at.w && y >= at.y && y < at.y + at.h + at.foot {
            continue;
        }
        out.push((i as u32, [l[2], l[1], l[0]], window((x - x0) as f32 / unit, (y - y0) as f32 / unit)));
    }
    out
}

/// The share of the city's windows lit for `w`: what is made, by the count.
fn lit(w: &Wait) -> f32 {
    if w.of > 0 && w.made <= w.of { (w.made as f64 / w.of as f64) as f32 } else { 0.0 }
}

static BACKDROP: Mutex<Option<Backdrop>> = Mutex::new(None);

pub(in crate::settings) fn release() {
    *BACKDROP.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn background(view: View, at: Layout) -> Option<Backdrop> {
    overlay::letters();
    let mut c = Canvas::new(view.w, view.h, view.chinese)?;
    night(&mut c, view, at, DARK);
    let mut windows = Vec::new();
    if !view.style.contrast
        && let Some(mut on) = Canvas::new(view.w, view.h, view.chinese)
    {
        night(&mut on, view, at, LIT);
        windows = lights(c.px(), on.px(), view, at);
    }
    glass(&mut c, at, view.style);
    let mut pixels = Vec::new();
    pixels.try_reserve_exact((view.w * view.h) as usize).ok()?;
    pixels.extend(c.px().chunks_exact(4).map(|p| [p[2], p[1], p[0], 255]));
    Some(Backdrop { view, pixels, lights: windows, lit: 0.0 })
}

pub(in crate::settings) fn paint(wait: &Wait, width: u32, height: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let view = View {
        w: width,
        h: height,
        dpi: overlay::wait_dpi(),
        style: style(),
        chinese: larp_core::i18n::language().starts_with("zh"),
    };
    render(wait, view, cfg!(test) || overlay::wait_shown())
}

fn render(wait: &Wait, view: View, keep: bool) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    let mut saved = BACKDROP.lock().unwrap_or_else(|e| e.into_inner());
    // Recheck under the same lock used by release, including late paints.
    let retain = keep && (cfg!(test) || overlay::wait_shown());
    let before = saved.as_ref().map_or(0.0, |b| b.lit);
    if saved.as_ref().is_some_and(|b| b.view != view) || !retain {
        *saved = None;
    }
    let a = view.layout()?;
    if a.y + a.h + a.foot > view.h as i32 || a.x + a.w > view.w as i32 {
        return None;
    }
    if !retain {
        return None;
    }
    let slot = &mut *saved;
    if slot.is_none() {
        *slot = Some(background(view, a)?);
    }
    let back = slot.as_mut()?;
    back.lit = back.lit.max(before).max(lit(wait));
    let mut out = Vec::new();
    out.try_reserve_exact(back.pixels.len()).ok()?;
    out.extend_from_slice(&back.pixels);
    let on = back.lit * 255.0;
    for &(i, [r, g, b], from) in &back.lights {
        // (Each comes up over the next 30 of 255.)
        let a = ((on - f32::from(from)) / 30.0).clamp(0.0, 1.0);
        if a > 0.0 {
            let p = &mut out[i as usize];
            let (r, g, b) = mix_rgb((p[0], p[1], p[2]), (r, g, b), a);
            *p = [r, g, b, 255];
        }
    }
    drop(saved);
    // Draw in a small local DIB, preserving all pixels outside its bounds.
    let x = a.x;
    let y = a.y;
    let w = a.w as usize;
    let h = (a.h + a.foot) as usize;
    let mut c = Canvas::new(w as u32, h as u32, view.chinese)?;
    let start = (y * view.w as i32 + x) as usize;
    for (row, dst) in c.px().chunks_exact_mut(4 * w).enumerate() {
        let offset = start + row * view.w as usize;
        for (p, &[r, g, b, _]) in dst.chunks_exact_mut(4).zip(&out[offset..offset + w]) {
            p.copy_from_slice(&[b, g, r, 255]);
        }
    }
    data(&mut c, wait, a, view.style);
    for (row, src) in c.px().chunks_exact(4 * w).enumerate() {
        let offset = start + row * view.w as usize;
        for (p, bgra) in out[offset..offset + w].iter_mut().zip(src.chunks_exact(4)) {
            *p = [bgra[2], bgra[1], bgra[0], 255];
        }
    }
    Some((view.w, view.h, out))
}

const TIPS: [(&str, &str); 3] = [("F9", "wait.tip.f9"), ("F12", "wait.tip.f12"), ("F10", "wait.tip.f10")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Pending,
    Cache,
    Initial,
    Update,
    Finish,
}

impl Phase {
    fn of(w: &Wait) -> Self {
        if w.of > 0 && w.made == w.of {
            Self::Finish
        } else if w.loading_cache {
            Self::Cache
        } else if w.made == 0 {
            Self::Pending
        } else if w.first_run {
            Self::Initial
        } else {
            Self::Update
        }
    }
    fn keys(self) -> [&'static str; 3] {
        match self {
            Self::Pending => ["wait.finish", "wait.preparing", "wait.auto_start"],
            Self::Cache => ["wait.cache", "wait.loading", "wait.loading_detail"],
            Self::Initial => ["wait.initial", "wait.preparing", "wait.prepare_detail"],
            Self::Update => ["wait.update", "wait.preparing", "wait.update_detail"],
            Self::Finish => ["wait.finish", "wait.finishing", "wait.auto_start"],
        }
    }
}

/// The three stages, and the one `w` is in: those before it are done.
const STAGES: [&str; 3] = ["wait.stage.recover", "wait.stage.compile", "wait.stage.finish"];

fn stage(w: &Wait) -> usize {
    match Phase::of(w) {
        Phase::Pending | Phase::Cache => 0,
        Phase::Initial | Phase::Update => 1,
        Phase::Finish => 2,
    }
}

fn shortcut(w: &Wait, motion: bool) -> Option<(&'static str, &'static str)> {
    if !motion || Phase::of(w) == Phase::Finish {
        return None;
    }
    let n = (w.ms / WAIT_TIP_MS).checked_sub(1)?;
    Some(TIPS[(n % TIPS.len() as u64) as usize])
}

/// The count, and the time left where it is known.
fn details(w: &Wait) -> (String, Option<String>) {
    if w.percent().is_none() {
        return (if w.made == 0 { String::new() } else { w.made.to_string() }, None);
    }
    let estimate = w
        .minutes_left
        .filter(|&m| m > 0 && !w.loading_cache && w.made > 0 && w.made < w.of)
        .map(|m| format("wait.eta", &[&m]));
    (format("wait.count", &[&w.made, &w.of]), estimate)
}

fn fit(c: &mut Canvas, text: &str, mut f: Font, room: f32) -> (Font, String) {
    let width = c.width(text, f);
    if width > room {
        f.1 = (f.1 as f32 * (room / width).max(0.68)).floor().max(6.0) as u32;
    }
    (f, c.fitted(text, f, room))
}

/// A stage's rule `width` long, `done` of it filled; with `head`, how bright
/// the point the work is at shows.
fn rail(c: &mut Canvas, (x, y, width): (f32, f32, f32), done: f32, head: Option<f32>, s: f32, contrast: bool) {
    let h = (3.0 * s).round().max(2.0);
    let y = y.round();
    c.capsule(x, y, width, h, if contrast { (93, 93, 93) } else { TRACK });
    // Never full by rounding up.
    let filled = (width * done).floor() as i32;
    let (cw, ch) = (c.w, c.h);
    let buf = c.px();
    for i in 0..filled {
        let col = if contrast { IVORY } else { mix_rgb(AMBER, CORAL, i as f32 / width) };
        for j in 0..h as i32 {
            let r = h / 2.0;
            let dx = (r - i as f32 - 0.5).max(0.0);
            let coverage = (r + 0.5 - dx.hypot(j as f32 + 0.5 - r)).clamp(0.0, 1.0);
            Canvas::put(buf, cw, ch, x.round() as i32 + i, y as i32 + j, col, coverage, true);
        }
    }
    if let Some(light) = head {
        let col = if contrast { IVORY } else { mix_rgb(CORAL, IVORY, light) };
        c.disc(x + (filled as f32).clamp(h, width - h), y + h / 2.0, 3.4 * s, col);
    }
}

fn data(c: &mut Canvas, w: &Wait, a: Layout, style: WaitStyle) {
    let s = a.s;
    let x = a.pad;
    let width = a.w as f32 - 2.0 * a.pad;
    let right = x + width;
    let accent = if style.contrast { IVORY } else { AMBER };
    let dim = if style.contrast { IVORY } else { (228, 223, 231) };
    let faint = if style.contrast { IVORY } else { (150, 146, 160) };
    let [label, heading, body] = Phase::of(w).keys();
    let (count, eta) = details(w);
    let body_font = font("Segoe UI", 15.5 * s, 400);

    // The share, and beside it what is being done. The text does not move as
    // the figures grow; without a total it has the row to itself.
    let top = a.pad;
    let mut left = x;
    if let Some(percent) = w.percent() {
        let (big, sign) = (font(SORA, a.share, 600), font(SORA, a.share * 0.38, 500));
        let mid = top + a.head / 2.0;
        let end = c.ink(x - a.share * 0.04, mid, &percent.to_string(), big, IVORY) + x;
        c.ink(end, mid + a.share * 0.21, "%", sign, accent);
        left += c.width("100", big) + c.width("%", sign) + 20.0 * s;
    }
    let room = right - left;
    let (title, head) = fit(c, t(heading), font(SORA, a.title, 600), room);
    let mut lines = c.wrap(t(body), body_font, room);
    let mut detail = body_font;
    if lines.len() > 2 {
        detail = font("Segoe UI", 13.5 * s, 400);
        lines = c.wrap(t(body), detail, room);
    }
    let shown = lines.len().min(2);
    let block = a.title + (13.0 + 20.0 * shown as f32) * s;
    let from = top + (a.head - block) / 2.0;
    c.ink(left, from + a.title / 2.0, &head, title, IVORY);
    for (i, line) in lines.iter().take(2).enumerate() {
        let line = if i == 1 && lines.len() > 2 { format!("{line}…") } else { line.clone() };
        let line = c.fitted(&line, detail, room);
        c.ink(left, from + a.title + (23.0 + i as f32 * 20.0) * s, &line, detail, dim);
    }

    // The stages: done, the one the work is in, to come.
    let gap = 16.0 * s;
    let each = (width - 2.0 * gap) / 3.0;
    let rule = top + a.head + 54.0 * s;
    let now = stage(w);
    let tick = w.ms / WAIT_MOTION_MS % 16;
    let pulse = if style.motion { (tick as f32 - 8.0).abs() / 8.0 } else { 1.0 };
    for (n, key) in STAGES.into_iter().enumerate() {
        let at = x + n as f32 * (each + gap);
        // The last has no count of its own: it is where the work is, no more.
        let done = if n < now {
            1.0
        } else if n == now && n < 2 {
            lit(w)
        } else {
            0.0
        };
        rail(c, (at, rule, each), done, (n == now).then_some(pulse), s, style.contrast);
        let (f, name) = fit(c, t(key), font("Segoe UI", 14.0 * s, if n == now { 600 } else { 400 }), each);
        c.ink(at, rule + 22.0 * s, &name, f, if n <= now { IVORY } else { faint });
    }

    let stat = a.h as f32 - a.pad - 9.0 * s;
    let small = font("Segoe UI", 14.5 * s, 400);
    let (f, side) = fit(c, &eta.unwrap_or_else(|| t(label).to_owned()), small, width * 0.48);
    c.ink_right(right, stat, &side, f, dim);
    let (f, count) = fit(c, &count, small, width * 0.48);
    c.ink(x, stat, &count, f, dim);

    let foot = a.h as f32 + 34.0 * s;
    if let Some((key, message)) = shortcut(w, style.motion) {
        let fw = font("Segoe UI", 13.0 * s, 600);
        let kw = c.width(key, fw) + 16.0 * s;
        c.outline(s, foot - 12.0 * s, s + kw, foot + 12.0 * s, s, (111, 105, 120), 0.85);
        c.ink(9.0 * s, foot, key, fw, IVORY);
        let offset = kw + 13.0 * s;
        let room = c.w as f32 - offset;
        let (f, msg) = fit(c, t(message), body_font, room);
        c.ink(offset, foot, &msg, f, dim);
    } else if Phase::of(w) == Phase::Cache {
        let (f, msg) = fit(c, t("wait.auto_start"), body_font, width);
        c.ink(s, foot, &msg, f, dim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: WaitStyle = WaitStyle {
        contrast: false,
        solid: false,
        motion: true,
    };
    static PAINTING: Mutex<()> = Mutex::new(());
    fn view(w: u32, h: u32) -> View {
        View {
            w,
            h,
            dpi: (96, h),
            style: NORMAL,
            chinese: false,
        }
    }

    #[test]
    fn every_phase_and_shortcut_has_text() {
        for phase in [
            Phase::Pending,
            Phase::Cache,
            Phase::Initial,
            Phase::Update,
            Phase::Finish,
        ] {
            for key in phase.keys() {
                assert_ne!(t(key), key);
            }
        }
        for (_, key) in TIPS {
            assert_ne!(t(key), key);
        }
        for key in ["wait.count", "wait.eta"].into_iter().chain(STAGES) {
            assert_ne!(t(key), key);
        }
    }

    #[test]
    fn changing_batches_and_unknown_times_are_not_completion() {
        assert_eq!(Phase::of(&Wait::default()), Phase::Pending);
        let first = Wait {
            made: 10,
            of: 20,
            first_run: true,
            minutes_left: Some(3),
            ..Wait::default()
        };
        assert_eq!(Phase::of(&first), Phase::Initial);
        assert_eq!((first.percent(), stage(&first)), (Some(50), 1));
        assert!(details(&first).1.unwrap().contains('3'));
        let update = Wait {
            first_run: false,
            minutes_left: None,
            ..first
        };
        assert_eq!(Phase::of(&update), Phase::Update);
        assert_eq!((details(&update).1, stage(&update)), (None, 1));
        let cache = Wait {
            loading_cache: true,
            ..first
        };
        assert_eq!(Phase::of(&cache), Phase::Cache);
        assert_eq!((details(&cache).1, stage(&cache)), (None, 0));
        for w in [
            Wait {
                minutes_left: Some(0),
                ..first
            },
            Wait { made: 0, ..first },
        ] {
            assert!(details(&w).1.is_none());
        }
        for of in [0, 9] {
            let w = Wait { of, ..first };
            assert_eq!((details(&w), lit(&w)), (("10".to_owned(), None), 0.0));
            assert_ne!(Phase::of(&w), Phase::Finish);
        }
        let end = Wait { made: 20, ..first };
        assert_eq!(Phase::of(&end), Phase::Finish);
        assert_eq!((details(&end).1, stage(&end)), (None, 2));
        let more = Wait { of: 50, ..end };
        assert_eq!(Phase::of(&more), Phase::Initial);
        assert_eq!(more.percent(), Some(40));
    }

    #[test]
    fn no_shortcuts_on_short_or_reduced_waits() {
        let at = |ms| Wait {
            ms,
            made: 4,
            of: 10,
            ..Wait::default()
        };
        for ms in [0, WAIT_TIP_MS - 1] {
            assert!(shortcut(&at(ms), true).is_none());
        }
        for (i, tip) in TIPS.into_iter().enumerate() {
            let w = at(WAIT_TIP_MS * (i as u64 + 1));
            assert_eq!(shortcut(&w, true), Some(tip));
            assert_eq!(shortcut(&w, false), None);
            assert_eq!(shortcut(&Wait { made: 10, ..w }, true), None);
        }
        assert_eq!(
            shortcut(&at((TIPS.len() as u64 + 1) * WAIT_TIP_MS), true),
            Some(TIPS[0])
        );
    }

    #[test]
    fn cover_and_card_stay_in_bounds() {
        for (w, h) in [
            (240, 135),
            (320, 180),
            (640, 360),
            (800, 600),
            (720, 1280),
            (1024, 650),
            (1440, 810),
            (1920, 1080),
            (2560, 1080),
            (3840, 2160),
            (5120, 1440),
            (7680, 2160),
        ] {
            let [x, y, sw, sh] = cover(w, h);
            assert!(x <= 0 && y <= 0 && x + sw >= w && y + sh >= h);
            assert!((x as f32 + (sw - w) as f32 * 0.53).abs() <= 0.51);
            for dpi in [96, 120, 144, 192] {
                for client in [0, h / 2, h, h * 2] {
                    let v = View {
                        dpi: (dpi, client as u32),
                        ..view(w as u32, h as u32)
                    };
                    let a = v.layout().unwrap();
                    assert!(a.x > 0 && a.y > 0 && a.x + a.w <= w && a.w as f32 <= 720.0 * a.s + 1.0);
                    assert!(a.y + a.h + a.foot <= h && a.w as f32 > 2.0 * a.pad + 100.0 * a.s);
                }
            }
        }
        for v in [view(0, 0), view(32, 24), view(16384, 16384), view(u32::MAX, 720)] {
            assert!(v.layout().is_none());
        }
    }

    #[test]
    fn paints_whole_and_solid() {
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        for (w, h) in [(320, 180), (1280, 720), (1920, 1080), (2560, 1080)] {
            for loading_cache in [false, true] {
                let state = Wait {
                    made: 74,
                    of: 245,
                    loading_cache,
                    first_run: !loading_cache,
                    ms: 10_000,
                    minutes_left: Some(4),
                };
                let (pw, ph, px) = render(&state, view(w, h), true).unwrap();
                assert_eq!((pw, ph, px.len()), (w, h, (w * h) as usize));
                assert!(px.iter().all(|p| p[3] == 255));
            }
            assert_eq!(BACKDROP.lock().unwrap().as_ref().unwrap().view, view(w, h));
        }
        release();
        assert!(BACKDROP.lock().unwrap().is_none());
    }

    #[test]
    fn updates_only_inset_and_motion_is_local() {
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        let v = view(1280, 720);
        let a = v.layout().unwrap();
        let state = Wait {
            made: 33,
            of: 100,
            first_run: true,
            ..Wait::default()
        };
        let look = |w| render(&w, v, true).unwrap().2;
        let one = look(state);
        let pointer = || BACKDROP.lock().unwrap().as_ref().unwrap().pixels.as_ptr();
        let base = pointer();
        assert_eq!(
            one,
            look(Wait {
                ms: WAIT_MOTION_MS - 1,
                ..state
            })
        );
        let pulse = look(Wait {
            ms: WAIT_MOTION_MS,
            ..state
        });
        let two = look(Wait {
            made: 98,
            loading_cache: true,
            ms: WAIT_TIP_MS,
            ..state
        });
        assert_eq!(pointer(), base);
        let windows: std::collections::HashSet<u32> =
            BACKDROP.lock().unwrap().as_ref().unwrap().lights.iter().map(|l| l.0).collect();
        assert!(!windows.is_empty() && windows.len() < one.len() / 10);
        // The city lit up with the share, and stays lit where a batch begins anew.
        let outside = |a: &[[u8; 4]], b: &[[u8; 4]]| windows.iter().filter(|&&i| a[i as usize] != b[i as usize]).count();
        assert!(outside(&one, &two) > windows.len() / 4);
        assert_eq!(outside(&two, &look(state)), 0);
        let mut motion = 0;
        let mut changes = 0;
        for (i, p) in one.iter().enumerate() {
            let (x, y) = ((i as u32 % v.w) as i32, (i as u32 / v.w) as i32);
            if *p != two[i] || *p != pulse[i] {
                let inset = (a.x..a.x + a.w).contains(&x) && (a.y..a.y + a.h + a.foot).contains(&y);
                assert!(inset || (*p == pulse[i] && windows.contains(&(i as u32))), "{x},{y}");
                changes += 1;
            }
            motion += usize::from(*p != pulse[i]);
        }
        assert!(motion > 0 && motion < one.len() / 100 && changes > motion);
        release();
    }

    #[test]
    fn no_motion_replacement_and_abort_do_not_keep_old_surfaces() {
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        let state = Wait {
            made: 32,
            of: 200,
            ..Wait::default()
        };
        let mut v = view(640, 360);
        for contrast in [false, true] {
            v.style = WaitStyle {
                motion: false,
                solid: true,
                contrast,
            };
            v.chinese = contrast;
            let one = render(&state, v, true).unwrap().2;
            assert_eq!(
                one,
                render(
                    &Wait {
                        ms: WAIT_TIP_MS * 3,
                        ..state
                    },
                    v,
                    true
                )
                .unwrap()
                .2
            );
            assert_eq!(BACKDROP.lock().unwrap().as_ref().unwrap().view, v);
        }
        assert!(render(&state, view(0, 0), true).is_none());
        assert!(BACKDROP.lock().unwrap().is_none());
        assert!(render(&state, v, false).is_none());
        assert!(BACKDROP.lock().unwrap().is_none());
        release();
        release();
    }

    #[test]
    fn lengthy_strings_fit_their_own_region() {
        for chinese in [false, true] {
            let mut c = Canvas::new(320, 80, chinese).unwrap();
            let line = if chinese {
                "正在準備圖形資料".repeat(4)
            } else {
                "Wczytywanie pamięci podręcznej ".repeat(3)
            };
            let (f, short) = fit(&mut c, &line, font("Segoe UI", 28.0, 600), 235.0);
            assert!(!short.is_empty() && c.width(&short, f) <= 235.0);
        }
    }
    /// Writes the screen as pictures to look at (`LARP_MENU_SHOT` names a folder), and what a
    /// look costs: the first (the backdrop painted) and the next ones (the data inset).
    #[test]
    #[ignore = "writes pictures; run with LARP_MENU_SHOT"]
    fn wait_pictures() {
        let Some(dir) = std::env::var_os("LARP_MENU_SHOT") else {
            return;
        };
        let _turn = PAINTING.lock().unwrap_or_else(|e| e.into_inner());
        // The language LARP_LANGUAGE names, as at a start.
        larp_core::i18n::initialize(None);
        let lang = larp_core::i18n::language().to_owned();
        let shots = [
            (
                "first-run",
                Wait {
                    made: 2873,
                    of: 7300,
                    loading_cache: false,
                    first_run: true,
                    minutes_left: Some(4),
                    ms: 3_100,
                },
            ),
            (
                "cache",
                Wait {
                    made: 6120,
                    of: 7841,
                    loading_cache: true,
                    first_run: false,
                    minutes_left: None,
                    ms: 13_000,
                },
            ),
        ];
        let write = |name: String, (w, h, px): (u32, u32, Vec<[u8; 4]>)| {
            let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in px {
                ppm.extend_from_slice(&p[..3]);
            }
            std::fs::write(
                std::path::Path::new(&dir).join(format!("wait-{lang}-{name}-{w}x{h}.ppm")),
                ppm,
            )
            .unwrap();
        };
        for (w, h) in [(1920, 1080), (2560, 1080)] {
            for (name, wait) in shots {
                write(name.to_owned(), paint(&wait, w, h).unwrap());
            }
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
            println!("wait {w}x{h}, first {first:.1} ms, next {next:.1} ms");
            release();
        }
    }
}
