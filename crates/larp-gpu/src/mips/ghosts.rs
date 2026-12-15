//! Kept textures dropped for the card's memory and asked for again: the
//! store forgets a dropped name ([`super::Store::drop_kept`]), so a change
//! that asks for it later reads, detiles and copies it again with nothing
//! said. Test 42's road after the yacht dropped 27,401 kept textures
//! (4,360 MB) in a minute with the card 1,298 MB over its target, and its
//! ground showed without its detail for about 3 s. This counts, per window,
//! the names the store did not find that it had dropped, by how long after.
//!
//! Diagnostics only, nothing reads it back. One word a slot, the slot and a
//! tag from a hash of the name: a later drop in the same slot replaces an
//! earlier one (that name is then not counted), and two names of one slot
//! and tag would be taken for each other. Under the handles' lock, as the
//! store; the window line reads the counts from another thread.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const SLOTS: usize = 1 << 16;
static RING: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

/// Ages, in frames, of the classes of a name asked for again: within a
/// second, ten seconds, a minute at 30 frames a second, and later.
const AGES: [u64; 3] = [30, 300, 1800];

/// Counts since the last window line: names not found, names dropped (and
/// their KiB), names asked for again by age class (and their KiB).
static MISSED: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static DROPPED_KIB: AtomicU64 = AtomicU64::new(0);
static AGAIN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static AGAIN_KIB: AtomicU64 = AtomicU64::new(0);
/// Kept textures found again by name (and their KiB): read from the card,
/// not read, detiled and copied again (the grace's gain).
static FOUND_KEPT: AtomicU64 = AtomicU64::new(0);
static FOUND_KEPT_KIB: AtomicU64 = AtomicU64::new(0);

/// A kept texture of `bytes` was found again by its name.
pub(super) fn found_kept(bytes: u64) {
    FOUND_KEPT.fetch_add(1, Relaxed);
    FOUND_KEPT_KIB.fetch_add(bytes.div_ceil(1024), Relaxed);
}

/// A name's hash, from its three words.
pub(super) fn hash(path: u32, index: u32, first: u32) -> u64 {
    let x = (u64::from(path) << 32 | u64::from(index)) ^ u64::from(first).rotate_left(17);
    (x ^ x >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ u64::from(first)
}

/// A slot's word: the tag (20 bits), the frame of the drop (28 bits), its
/// KiB (16 bits, at most 64 MiB said). 0: empty.
fn pack(tag: u64, frame: u64, kib: u64) -> u64 {
    (tag & 0xF_FFFF) << 44 | (frame & 0xFFF_FFFF) << 16 | kib.min(0xFFFF)
}

fn slot_tag(hash: u64) -> (usize, u64) {
    ((hash as usize) & (SLOTS - 1), (hash >> 44) | 1)
}

/// The kept texture of name hash `hash`, `bytes`, dropped at `frame`.
pub(super) fn dropped(hash: u64, frame: u64, bytes: u64) {
    let (slot, tag) = slot_tag(hash);
    let kib = bytes.div_ceil(1024);
    RING[slot].store(pack(tag, frame, kib), Relaxed);
    DROPPED.fetch_add(1, Relaxed);
    DROPPED_KIB.fetch_add(kib, Relaxed);
}

/// The store did not find the name of hash `hash` at `frame`: if it had
/// dropped it, counted by how long ago (and taken out of the ring).
pub(super) fn missed(hash: u64, frame: u64) -> Option<u64> {
    MISSED.fetch_add(1, Relaxed);
    let (slot, tag) = slot_tag(hash);
    let word = RING[slot].load(Relaxed);
    if word == 0 || word >> 44 != tag & 0xF_FFFF {
        return None;
    }
    RING[slot].store(0, Relaxed);
    let age = (frame & 0xFFF_FFFF).wrapping_sub(word >> 16 & 0xFFF_FFFF) & 0xFFF_FFFF;
    let class = AGES.iter().position(|&a| age <= a).unwrap_or(AGES.len());
    AGAIN[class].fetch_add(1, Relaxed);
    AGAIN_KIB.fetch_add(word & 0xFFFF, Relaxed);
    Some(age)
}

/// The counts of one window, each taken back to zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Window {
    pub missed: u64,
    pub dropped: u64,
    pub dropped_kib: u64,
    pub again: [u64; 4],
    pub again_kib: u64,
    pub found_kept: u64,
    pub found_kept_kib: u64,
}

pub(super) fn window() -> Window {
    Window {
        missed: MISSED.swap(0, Relaxed),
        dropped: DROPPED.swap(0, Relaxed),
        dropped_kib: DROPPED_KIB.swap(0, Relaxed),
        again: AGAIN.each_ref().map(|c| c.swap(0, Relaxed)),
        again_kib: AGAIN_KIB.swap(0, Relaxed),
        found_kept: FOUND_KEPT.swap(0, Relaxed),
        found_kept_kib: FOUND_KEPT_KIB.swap(0, Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn a_dropped_name_asked_for_again_is_counted_once_by_its_age() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _ = window();
        let a = hash(7, 3, 0);
        let b = hash(7, 3, 1);
        let c = hash(9, 0, 0);
        assert_ne!(a, b, "the first level is part of the name");
        dropped(a, 1000, 1 << 20);
        dropped(b, 1000, 4096);
        // A name never dropped: missed, not asked again.
        assert_eq!(missed(c, 1001), None);
        // Asked again after 20 frames and after 400.
        assert_eq!(missed(a, 1020), Some(20));
        assert_eq!(missed(b, 1400), Some(400));
        // Once only.
        assert_eq!(missed(a, 1030), None);
        let w = window();
        assert_eq!(w.missed, 4);
        assert_eq!((w.dropped, w.dropped_kib), (2, 1028));
        assert_eq!(w.again, [1, 0, 1, 0]);
        assert_eq!(w.again_kib, 1028);
        found_kept(1 << 20);
        found_kept(1);
        let w = window();
        assert_eq!((w.found_kept, w.found_kept_kib), (2, 1025));
        assert_eq!(window(), Window::default());
    }

    #[test]
    fn a_later_drop_in_the_slot_replaces_the_earlier() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _ = window();
        let a = hash(11, 1, 0);
        // Another hash of the same slot with another tag.
        let other = (a & (SLOTS as u64 - 1)) | ((a >> 44 ^ 0x5) << 44);
        dropped(a, 10, 1024);
        dropped(other, 20, 1024);
        assert_eq!(missed(a, 30), None);
        assert_eq!(missed(other, 30), Some(10));
        // Frames past 28 bits wrap within the field.
        dropped(a, (1 << 28) - 5, 1024);
        assert_eq!(missed(a, (1 << 28) + 5), Some(10));
        let _ = window();
    }
}
