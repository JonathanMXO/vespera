//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`), behind the functions here: heaps of [`block`]
//! bytes ([`Policy`]: 16 MiB on a card of 6.5 GiB or less, else 64 MiB) in
//! pools of the layer's, by what they may hold
//! (`d3d12ma/shim.cpp` has why the pools are the layer's and their heaps of
//! one size), and a piece taken back when the host destroys the texture
//! placed in it (the piece is the texture's private data).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! A heap that empties is kept, up to a count (`keep_spares`, which
//! `crate::cardmem` sets by the card's room, `crate::cardmem::spare_blocks`),
//! and goes back to the driver only past it; the heap that goes then is
//! the one empty the longest, never the one that just emptied while any
//! count is kept (`d3d12ma/D3D12MemAlloc.cpp`, `OldestEmptyBlock`). A heap given back the moment
//! its last texture went was followed, seconds later, by a read of the
//! title's inside the range given back and a device removal; the title on
//! the console cuts its textures from ranges it owns, where a late read of
//! a texture gone finds old data and never faults. Kept heaps are counted
//! with the budget's line.
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    fn larp_d3d12ma_create(device: *mut c_void, adapter: *mut c_void, block: u64, heaps: *mut *mut c_void) -> HRESULT;
    fn larp_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
    ) -> HRESULT;
    fn larp_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn larp_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64, spare: *mut u64);
    fn larp_d3d12ma_spares(heaps: *mut c_void, count: u64);
    fn larp_d3d12ma_piece(texture: *mut c_void, unit: *mut u64, bytes: *mut u64, size: *mut u64) -> i32;
    fn larp_d3d12ma_live(units: *const u64, live: *mut u64, count: usize);
}

/// The size of a heap of the pools' on a card with room: textures of up to
/// this are cut from such heaps (the allocator's own default size for its
/// heaps).
pub(crate) const DEFAULT_BLOCK: u64 = 64 << 20;

/// The size of a heap of the pools' on a small card ([`SMALL_CARD`]).
///
/// A heap goes back to the system only when its last texture does, and the
/// title streams textures in and out of every heap. On a card of 6 GB, as a
/// Series S, heaps of 64 MiB held 0.7 to 1.2 GB that no texture took
/// (Test #3), and heaps of 32 MiB still 0.7 to 1.2 GB with one or two shown
/// textures in each (Test #4): what a heap one texture holds keeps from the
/// card is the heap's size. A texture larger than a heap has a heap of its
/// own, sized to it, as before.
pub(crate) const SMALL_CARD_BLOCK: u64 = 16 << 20;

/// The most dedicated memory a card has for the small card's policy to be
/// the default: 6.5 GiB, so 6 GB cards (5,920 to 6,141 MiB) and below.
pub(crate) const SMALL_CARD: u64 = 6656 << 20;

/// The empty heaps a pool of a small card keeps while the use is at or under
/// the target, in bytes: [`crate::cardmem::SPARES_ROOM`] heaps of 64 MiB
/// would be 4 GiB a pool, more than such a card has.
pub(crate) const SMALL_CARD_ROOM_BYTES: u64 = 128 << 20;

/// How the heaps are cut, kept and given back, for the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Policy {
    /// The card is a small one ([`SMALL_CARD`]).
    pub(crate) small: bool,
    /// The size of a heap of the pools'.
    pub(crate) block: u64,
    /// Whether the kept mip textures that alone hold a heap are dropped
    /// first, to give that heap back, while the card's use is past the
    /// target, and those in heaps few bytes are taken of before the others
    /// (`crate::mips` `Store::trim`).
    pub(crate) release: bool,
    /// Empty heaps a pool keeps with the use past the target, and at or
    /// under it (`crate::cardmem::spare_blocks`).
    pub(crate) tight_spares: usize,
    pub(crate) room_spares: usize,
}

impl Default for Policy {
    /// As before the policy: a card with room.
    fn default() -> Self {
        Policy {
            small: false,
            block: DEFAULT_BLOCK,
            release: false,
            tight_spares: crate::cardmem::SPARES_TIGHT,
            room_spares: crate::cardmem::SPARES_ROOM,
        }
    }
}

/// The launch's word for the policy (`None`: unset or unreadable, and the
/// card decides).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Asked<'a> {
    /// `LARP_TEXHEAP_BLOCK_MB`: a power of two from 8 to 256.
    pub(crate) block_mb: Option<&'a str>,
    /// `LARP_TEXHEAP_RELEASE`: `1`/`on` or `0`/`off`.
    pub(crate) release: Option<&'a str>,
    /// `LARP_TEXHEAP_SPARES`: empty heaps a pool keeps past the target, 1 to
    /// 64 (never none: a heap given back the moment it empties may be read).
    pub(crate) spares: Option<&'a str>,
}

/// The policy for a card of `dedicated` bytes (0: not known) with what the
/// launch asked. A small card ([`SMALL_CARD`] or less) gets
/// [`SMALL_CARD_BLOCK`] heaps, the giving back, and its room's spares held
/// to [`SMALL_CARD_ROOM_BYTES`] a pool; any other card the defaults as
/// before. Past the target a pool keeps [`crate::cardmem::SPARES_TIGHT`]
/// empty heaps either way.
pub(crate) fn policy_for(dedicated: u64, asked: Asked<'_>) -> Policy {
    let small = dedicated != 0 && dedicated <= SMALL_CARD;
    let block = asked
        .block_mb
        .map(str::trim)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|mb| mb.is_power_of_two() && (8..=256).contains(mb))
        .map_or(if small { SMALL_CARD_BLOCK } else { DEFAULT_BLOCK }, |mb| mb << 20);
    let release = match asked.release.map(str::trim) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("on") => true,
        Some(v) if v == "0" || v.eq_ignore_ascii_case("off") => false,
        _ => small,
    };
    let tight_spares = asked
        .spares
        .map(str::trim)
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (1..=crate::cardmem::SPARES_ROOM).contains(n))
        .unwrap_or(crate::cardmem::SPARES_TIGHT);
    let room_spares = if small {
        ((SMALL_CARD_ROOM_BYTES / block) as usize).clamp(tight_spares, crate::cardmem::SPARES_ROOM)
    } else {
        crate::cardmem::SPARES_ROOM.max(tight_spares)
    };
    Policy { small, block, release, tight_spares, room_spares }
}

/// The policy chosen at the allocator's making.
static POLICY: OnceLock<Policy> = OnceLock::new();

/// The policy of the run; [`Policy::default`] before the allocator is made.
pub(crate) fn policy() -> Policy {
    POLICY.get().copied().unwrap_or_default()
}

/// The size of a heap of the pools'.
pub(crate) fn block() -> u64 {
    policy().block
}

/// Whether heaps only droppable textures hold are given back
/// ([`Policy::release`]).
pub(crate) fn release_on() -> bool {
    policy().release
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator(*mut c_void);
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

/// How many empty heaps each pool keeps, as last said by [`keep_spares`];
/// the allocator takes it at its making, which may come after the first
/// word.
static SPARES: AtomicU64 = AtomicU64::new(crate::cardmem::SPARES_TIGHT as u64);

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    let dedicated = adapter.GetDesc().map_or(0, |d| d.DedicatedVideoMemory as u64);
                    let policy = *POLICY.get_or_init(|| {
                        let (block_mb, release, spares) = (
                            std::env::var("LARP_TEXHEAP_BLOCK_MB").ok(),
                            std::env::var("LARP_TEXHEAP_RELEASE").ok(),
                            std::env::var("LARP_TEXHEAP_SPARES").ok(),
                        );
                        policy_for(
                            dedicated,
                            Asked {
                                block_mb: block_mb.as_deref(),
                                release: release.as_deref(),
                                spares: spares.as_deref(),
                            },
                        )
                    });
                    tracing::info!(
                        dedicated_mb = dedicated >> 20,
                        small = policy.small,
                        block_mb = policy.block >> 20,
                        release = policy.release,
                        tight_spares = policy.tight_spares,
                        room_spares = policy.room_spares,
                        "placed textures: heap policy (LARP_TEXHEAP_BLOCK_MB, LARP_TEXHEAP_RELEASE, LARP_TEXHEAP_SPARES; \
                         a card of {} MB or less: {} MB heaps, giving back, {} MB of empty heaps a pool under the \
                         target)",
                        SMALL_CARD >> 20,
                        SMALL_CARD_BLOCK >> 20,
                        SMALL_CARD_ROOM_BYTES >> 20
                    );
                    let mut allocator = std::ptr::null_mut();
                    larp_d3d12ma_create(host.device.as_raw(), adapter.as_raw(), policy.block, &mut allocator).ok()?;
                    larp_d3d12ma_spares(allocator, SPARES.load(Ordering::Relaxed));
                    Ok(Allocator(allocator))
                })()
            };
            match made {
                Ok(allocator) => {
                    tracing::info!(
                        "placed textures: host textures cut from D3D12 Memory Allocator's heaps of {} MB in the \
                         layer's pools, a heap made while the card's budget allows",
                        block() >> 20
                    );
                    Some(allocator)
                }
                Err(e) => {
                    tracing::error!(error = %e, "placed textures: no allocator for their host textures: none is made");
                    None
                }
            }
        })
        .as_ref()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let grow = crate::cardmem::may_grow(block());
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        larp_d3d12ma_texture(
            allocator.0,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
        )
    };
    if made.is_err() || texture.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    Some(unsafe { ID3D12Resource::from_raw(texture) })
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { larp_d3d12ma_bytes(allocator.0, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, the bytes of all the
/// allocator's heaps (the rest are heaps of one texture), and how many of
/// the pools' heaps are empty and kept; `None` before the first texture. A
/// pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 4]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut count, mut pooled, mut spare, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        larp_d3d12ma_blocks(allocator.0, &mut count, &mut pooled, &mut spare);
        larp_d3d12ma_bytes(allocator.0, &mut all, &mut taken);
    }
    Some([count, pooled, all, spare])
}

/// Says how many empty heaps each of the pools keeps; the empty ones past
/// it go back to the driver now, and the allocator gives back no heap of
/// the pools that empties while there are no more than that. The number is
/// `crate::cardmem::spare_blocks`'s. Said once a frame, and passed on to
/// the pools only when it changes: their locks are not taken every frame.
pub(crate) fn keep_spares(count: usize) {
    if SPARES.swap(count as u64, Ordering::Relaxed) == count as u64 {
        return;
    }
    let Some(allocator) = ALLOCATOR.get().and_then(Option::as_ref) else { return };
    // SAFETY: the allocator is live for the run.
    unsafe { larp_d3d12ma_spares(allocator.0, count as u64) };
}

/// Where a placed texture's memory lies ([`piece_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Piece {
    /// Its heap (the heap's address): it goes back to the system with its
    /// last piece, past the spares.
    pub(crate) unit: u64,
    /// The piece's bytes, and the heap's.
    pub(crate) bytes: u64,
    pub(crate) size: u64,
}

/// A texture these heaps placed: where its memory lies. `None` for a
/// texture placed otherwise, or before the allocator is made.
pub(crate) fn piece_of(texture: &ID3D12Resource) -> Option<Piece> {
    ALLOCATOR.get()?.as_ref()?;
    let (mut unit, mut bytes, mut size) = (0u64, 0u64, 0u64);
    // SAFETY: a live resource; the out pointers are ours. The shim reads
    // the resource's private data only.
    let found = unsafe { larp_d3d12ma_piece(texture.as_raw(), &mut unit, &mut bytes, &mut size) };
    (found != 0 && unit != 0).then_some(Piece { unit, bytes, size })
}

/// The bytes taken now in each of `units` (0: none, the heap has gone or
/// goes), into `live`, which has their length.
pub(crate) fn live(units: &[u64], live: &mut [u64]) {
    assert_eq!(units.len(), live.len());
    if ALLOCATOR.get().and_then(Option::as_ref).is_none() {
        live.fill(0);
        return;
    }
    // SAFETY: both slices have `units.len()` elements.
    unsafe { larp_d3d12ma_live(units.as_ptr(), live.as_mut_ptr(), units.len()) };
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    use crate::cardmem::{SPARES_ROOM, SPARES_TIGHT};

    const MIB: u64 = 1 << 20;
    /// The RTX 4050 Laptop's dedicated memory as DXGI reports it.
    const RTX_4050_LAPTOP: u64 = 5920 * MIB;

    fn ask<'a>(block_mb: Option<&'a str>, release: Option<&'a str>, spares: Option<&'a str>) -> Asked<'a> {
        Asked { block_mb, release, spares }
    }

    #[test]
    fn a_6_gb_card_gets_16_mib_heaps_the_giving_back_and_bounded_spares() {
        for dedicated in [RTX_4050_LAPTOP, 6141 * MIB, SMALL_CARD, 4096 * MIB] {
            let p = policy_for(dedicated, Asked::default());
            assert!(p.small, "{dedicated}");
            assert_eq!(p.block, 16 * MIB);
            assert!(p.release);
            assert_eq!(p.tight_spares, SPARES_TIGHT);
            assert_eq!(p.tight_spares, 2);
            // 128 MiB of empty heaps a pool under the target: 8 of 16 MiB.
            assert_eq!(p.room_spares, 8);
        }
    }

    #[test]
    fn a_card_with_room_or_unknown_keeps_the_defaults() {
        for dedicated in [SMALL_CARD + 1, 8188 * MIB, 24 * 1024 * MIB, 0] {
            assert_eq!(policy_for(dedicated, Asked::default()), Policy::default(), "{dedicated}");
        }
        assert_eq!(Policy::default().block, 64 * MIB);
        assert_eq!(Policy::default().room_spares, SPARES_ROOM);
    }

    #[test]
    fn the_launch_overrides_each_part() {
        let p = policy_for(RTX_4050_LAPTOP, ask(Some(" 32 "), Some("off"), Some("4")));
        assert_eq!((p.block, p.release, p.tight_spares, p.room_spares), (32 * MIB, false, 4, 4));
        let p = policy_for(8188 * MIB, ask(Some("16"), Some("1"), None));
        assert_eq!((p.small, p.block, p.release, p.room_spares), (false, 16 * MIB, true, SPARES_ROOM));
        // Spares past the target are never fewer than one, nor room spares
        // fewer than those.
        let p = policy_for(RTX_4050_LAPTOP, ask(Some("64"), None, Some("6")));
        assert_eq!((p.tight_spares, p.room_spares), (6, 6));
    }

    #[test]
    fn unreadable_values_are_ignored() {
        for bad in ["", "48", "4", "512", "lots", "-16"] {
            assert_eq!(policy_for(RTX_4050_LAPTOP, ask(Some(bad), None, None)).block, 16 * MIB, "{bad:?}");
        }
        assert!(policy_for(RTX_4050_LAPTOP, ask(None, Some("maybe"), None)).release);
        for bad in ["0", "65", "none", "-1"] {
            assert_eq!(policy_for(RTX_4050_LAPTOP, ask(None, None, Some(bad))).tight_spares, SPARES_TIGHT, "{bad:?}");
        }
    }
}
