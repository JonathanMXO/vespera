//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set LARP_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

/// The fed graphics heap in a GPU upload heap, written in place by the CPU
/// at each announcement instead of through the copy queue
/// (`crate::heapfeed`). `LARP_FED_IN_PLACE=0` keeps the copy queue's path,
/// for A/B against it.
#[inline]
pub(crate) fn opt_fed_in_place() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FED_IN_PLACE", "fed graphics heap written in place (GPU upload heap)")
}

/// The fed graphics heap's in-place writes made with the feed's lock let go
/// (`crate::heapfeed`, `write_unlocked`): announcements of other bytes do
/// not wait for them. `LARP_FED_UNLOCKED=0` writes under the lock as
/// before, for A/B.
#[inline]
pub(crate) fn opt_fed_unlocked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FED_UNLOCKED", "fed graphics heap written with its lock let go")
}

/// A mip handle's change has its host texture made on the storage worker
/// that detiles its read (`crate::mips` `landed`), not by the submitting
/// thread's drain that first records a copy into it (`Host::mips_send`).
/// `LARP_MIP_EARLY_TEXTURES=0` leaves it to the drain as before, for A/B.
/// To be removed once Test #13's A/B confirms the default.
#[inline]
pub(crate) fn opt_mip_early_textures() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_MIP_EARLY_TEXTURES", "mip handles' change textures made on the storage worker")
}

/// The moves out of nearly empty heaps (`crate::mips` `evacuate`) bounded
/// by the texture copies a pass records (`MOVE_COPIES_MOST`).
/// `LARP_MOVE_COPIES_CAP=0` bounds them by textures and bytes alone as
/// before, for A/B. To be removed once Test #13's A/B confirms the default.
#[inline]
pub(crate) fn opt_move_copies_cap() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_MOVE_COPIES_CAP", "moves out of nearly empty heaps bounded by their texture copies")
}

/// A slot the texture events' drain is given more than once to mirror, or
/// more than once to make again, is made once (`Host::texture_drain`).
/// `LARP_DRAIN_ONCE=0` makes it every time it is named as before, for A/B.
/// To be removed once Test #13's A/B confirms the default.
#[inline]
pub(crate) fn opt_drain_once() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_DRAIN_ONCE", "texture events' drain makes a slot named again once")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

#[cfg(test)]
mod tests {
    use super::flag_on;
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }
}
