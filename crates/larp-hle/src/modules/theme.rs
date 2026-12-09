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

/// `assets/vespera.ico`: the window's icon, 16 to 64 px as 32-bit DIB entries and 256 px as PNG.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const ICO: &[u8] = include_bytes!("../../../../assets/vespera.ico");

/// The image of the ICO entry best for a `size` px icon: the smallest at least that size, else the
/// largest; `None` for a file that is not an icon or whose directory points outside it.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn ico_entry(ico: &[u8], size: u32) -> Option<&[u8]> {
    if ico.len() < 6 || ico[..4] != [0, 0, 1, 0] {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let entry = ico.get(6 + 16 * i..6 + 16 * (i + 1))?;
        let side = if entry[0] == 0 { 256 } else { u32::from(entry[0]) };
        let len = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
        let at = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
        let image = ico.get(at..at.checked_add(len)?)?;
        let better = match best {
            None => true,
            Some((kept, _)) if kept >= size => side >= size && side < kept,
            Some((kept, _)) => side > kept,
        };
        if better {
            best = Some((side, image));
        }
    }
    best.map(|(_, image)| image)
}

#[cfg(windows)]
pub(crate) use imp::{apply, apply_for_setting};

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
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

    /// One size of the Vespera icon, for a `size` px icon (0 if it cannot be made).
    fn make_icon(size: i32) -> isize {
        let Some(bits) = super::ico_entry(super::ICO, size.max(1) as u32) else {
            return 0;
        };
        unsafe {
            wm::CreateIconFromResourceEx(bits.as_ptr(), bits.len() as u32, 1, 0x0003_0000, size, size, wm::LR_DEFAULTCOLOR)
                as isize
        }
    }

    /// The window's big and small icons, at the sizes Windows asks for (process-lifetime handles).
    fn vespera_icons() -> (isize, isize) {
        static ICONS: OnceLock<(isize, isize)> = OnceLock::new();
        *ICONS.get_or_init(|| {
            let metric = |index, fallback| match unsafe { wm::GetSystemMetrics(index) } {
                n if n > 0 => n,
                _ => fallback,
            };
            (make_icon(metric(wm::SM_CXICON, 32)), make_icon(metric(wm::SM_CXSMICON, 16)))
        })
    }

    fn apply_icon(hwnd: HWND) {
        let (big, small) = vespera_icons();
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
        tracing::debug!(dark, "title bar theme applied (Vespera Vice Noir)");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn side(image: &[u8]) -> u32 {
        if image.starts_with(b"\x89PNG") {
            u32::from_be_bytes(image[16..20].try_into().unwrap())
        } else {
            u32::from_le_bytes(image[4..8].try_into().unwrap())
        }
    }

    #[test]
    fn the_icon_has_every_size_the_taskbar_asks_for() {
        for size in [16, 20, 24, 32, 40, 48, 64, 256] {
            assert_eq!(side(ico_entry(ICO, size).unwrap()), size);
        }
    }

    #[test]
    fn a_size_between_entries_takes_the_next_larger_and_past_the_largest_the_largest() {
        assert_eq!(side(ico_entry(ICO, 36).unwrap()), 40);
        assert_eq!(side(ico_entry(ICO, 8).unwrap()), 16);
        assert_eq!(side(ico_entry(ICO, 512).unwrap()), 256);
    }

    #[test]
    fn a_file_that_is_not_an_icon_or_points_outside_itself_gives_none() {
        assert_eq!(ico_entry(b"\x89PNG\r\n", 32), None);
        let mut cut = ICO[..ICO.len() - 1].to_vec();
        cut.truncate(cut.len() - 4);
        assert_eq!(ico_entry(&cut, 256), None);
    }
}
