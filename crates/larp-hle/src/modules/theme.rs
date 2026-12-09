//! A title bar that follows the Windows dark/light system theme.
//!
//! `LARP_DARK_TITLE`: unset or `auto` follows the system theme, `1` is always
//! dark, `0` leaves the window alone. Ported from Darner (`theme.rs`, GPL-3.0-or-later).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Auto,
    Dark,
    Off,
}

impl Mode {
    fn parse(text: Option<&str>) -> Mode {
        match text.map(str::trim) {
            Some("1") => Mode::Dark,
            Some("0") => Mode::Off,
            _ => Mode::Auto,
        }
    }
}

fn wants_dark(mode: Mode, apps_use_light_theme: Option<u32>) -> Option<bool> {
    match mode {
        Mode::Off => None,
        Mode::Dark => Some(true),
        Mode::Auto => Some(apps_use_light_theme == Some(0)),
    }
}

#[cfg(windows)]
pub(crate) use imp::{apply, apply_for_setting};

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi as gdi;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    use windows_sys::core::w;

    // Windows 11 DWM attributes (ignored safely on Windows 10).
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWA_TEXT_COLOR: u32 = 36;
    // Vice Noir COLORREFs (0x00BBGGRR): obsidian caption, electric purple border, crisp white title.
    const VICE_CAPTION: u32 = 0x000C_0809;
    const VICE_BORDER: u32 = 0x00DD_4E9D;
    const VICE_TEXT: u32 = 0x00FA_F1F5;

    fn apps_use_light_theme() -> Option<u32> {
        let mut value = 0u32;
        let mut size = 4u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                std::ptr::addr_of_mut!(value).cast(),
                &mut size,
            )
        };
        (status == 0).then_some(value)
    }

    fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
        (f32::from(a) + (f32::from(b) - f32::from(a)) * t).clamp(0.0, 255.0) as u8
    }

    fn dist_seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
        let (vx, vy) = (bx - ax, by - ay);
        let (wx, wy) = (px - ax, py - ay);
        let len2 = vx * vx + vy * vy;
        let t = if len2 > 0.0 { ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let (dx, dy) = (px - (ax + vx * t), py - (ay + vy * t));
        (dx * dx + dy * dy).sqrt()
    }

    /// Synthesizes a Vice Noir Kestrel "K" emblem HICON (process-lifetime handle, zero external files).
    fn make_kestrel_icon(size: i32) -> isize {
        let s = size as f32;
        let mut bgra = vec![0u8; (size * size * 4) as usize];
        let r = s * 0.22;
        let half = s * 0.5;
        for y in 0..size {
            for x in 0..size {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                // Rounded-square SDF centered at (half, half).
                let qx = (px - half).abs() - (half - 0.8 - r);
                let qy = (py - half).abs() - (half - 0.8 - r);
                let sd = (qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0)) - r;
                if sd > 0.7 {
                    continue;
                }
                let cov = (0.7 - sd).clamp(0.0, 1.0);
                let t = ((px + py) / (2.0 * s)).clamp(0.0, 1.0);
                let (mut red, mut grn, mut blu) = if sd > -s * 0.085 {
                    // Vice neon pink -> electric purple border.
                    (lerp_u8(255, 157, t), lerp_u8(46, 78, t), lerp_u8(147, 221, t))
                } else {
                    // Obsidian -> midnight violet badge fill.
                    (lerp_u8(12, 30, t), lerp_u8(9, 14, t), lerp_u8(18, 44, t))
                };
                // Crisp geometric white "K" monogram.
                let nx = px / s;
                let ny = py / s;
                let stroke = 0.088;
                let d_stem = dist_seg(nx, ny, 0.32, 0.24, 0.32, 0.76);
                let d_upper = dist_seg(nx, ny, 0.34, 0.50, 0.68, 0.24);
                let d_lower = dist_seg(nx, ny, 0.43, 0.46, 0.70, 0.76);
                let dk = d_stem.min(d_upper).min(d_lower);
                if dk < stroke {
                    let kcov = ((stroke - dk) / 0.035).clamp(0.0, 1.0);
                    red = lerp_u8(red, 255, kcov);
                    grn = lerp_u8(grn, 252, kcov);
                    blu = lerp_u8(blu, 255, kcov);
                }
                let a = (cov * 255.0).round() as u8;
                let idx = ((y * size + x) * 4) as usize;
                bgra[idx] = blu;
                bgra[idx + 1] = grn;
                bgra[idx + 2] = red;
                bgra[idx + 3] = a;
            }
        }
        unsafe {
            let bmi = gdi::BITMAPINFO {
                bmiHeader: gdi::BITMAPINFOHEADER {
                    biSize: size_of::<gdi::BITMAPINFOHEADER>() as u32,
                    biWidth: size,
                    biHeight: -size, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: gdi::BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [gdi::RGBQUAD { rgbBlue: 0, rgbGreen: 0, rgbRed: 0, rgbReserved: 0 }],
            };
            let mut bits = std::ptr::null_mut();
            let color = gdi::CreateDIBSection(
                std::ptr::null_mut(),
                &bmi,
                gdi::DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if color.is_null() || bits.is_null() {
                return 0;
            }
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());
            let mask = gdi::CreateBitmap(size, size, 1, 1, std::ptr::null());
            let info = wm::ICONINFO {
                fIcon: 1,
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            };
            let icon = wm::CreateIconIndirect(&info);
            gdi::DeleteObject(color);
            if !mask.is_null() {
                gdi::DeleteObject(mask);
            }
            icon as isize
        }
    }

    fn kestrel_icons() -> (isize, isize) {
        static ICONS: OnceLock<(isize, isize)> = OnceLock::new();
        *ICONS.get_or_init(|| (make_kestrel_icon(32), make_kestrel_icon(16)))
    }

    fn apply_icon(hwnd: HWND) {
        let (big, small) = kestrel_icons();
        unsafe {
            if big != 0 {
                wm::SendMessageW(hwnd, wm::WM_SETICON, wm::ICON_BIG as WPARAM, big as LPARAM);
            }
            if small != 0 {
                wm::SendMessageW(hwnd, wm::WM_SETICON, wm::ICON_SMALL as WPARAM, small as LPARAM);
            }
        }
    }

    pub(crate) fn apply(hwnd: HWND) {
        apply_icon(hwnd);
        let setting = std::env::var("LARP_DARK_TITLE")
            .or_else(|_| std::env::var("DARNER_DARK_TITLE"))
            .ok();
        let Some(dark) = wants_dark(Mode::parse(setting.as_deref()), apps_use_light_theme()) else {
            return;
        };
        let value = i32::from(dark);
        let ok = unsafe {
            let set = |attribute: u32, v: &u32| {
                DwmSetWindowAttribute(hwnd, attribute, std::ptr::from_ref(v).cast(), 4) >= 0
            };
            let v = value as u32;
            let dark_ok = set(DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &v) || set(19, &v);
            if dark {
                let _ = set(DWMWA_CAPTION_COLOR, &VICE_CAPTION);
                let _ = set(DWMWA_BORDER_COLOR, &VICE_BORDER);
                let _ = set(DWMWA_TEXT_COLOR, &VICE_TEXT);
            }
            dark_ok
        };
        if !ok {
            return;
        }
        unsafe {
            wm::SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                wm::SWP_FRAMECHANGED
                    | wm::SWP_NOMOVE
                    | wm::SWP_NOSIZE
                    | wm::SWP_NOZORDER
                    | wm::SWP_NOACTIVATE,
            );
        }
        tracing::debug!(dark, "title bar theme applied (Kestrel Vice Noir)");
    }

    pub(crate) fn apply_for_setting(hwnd: HWND, lparam: LPARAM) {
        if lparam == 0 {
            return;
        }
        let ptr = lparam as *const u16;
        let mut len = 0usize;
        unsafe {
            while len < 64 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            if slice.iter().copied().eq("ImmersiveColorSet".encode_utf16()) {
                apply(hwnd);
            }
        }
    }
}
