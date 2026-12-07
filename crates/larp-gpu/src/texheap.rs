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
//! bytes ([`Policy`]: smaller on a card of 6.5 GiB or less) in pools of
//! the layer's, by what they may hold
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
    fn larp_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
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
/// title streams textures in and out of every heap: on a card of 6 GB, as a
/// Series S, the heaps held 0.7 to 1.2 GB that no texture took, most of it
/// in heaps one or two textures still held. A smaller heap empties sooner,
/// and what one held by a texture or two keeps is half as much. A texture
/// larger than a heap has a heap of its own, sized to it, as before.
pub(crate) const SMALL_CARD_BLOCK: u64 = 32 << 20;

/// The most dedicated memory a card has for [`SMALL_CARD_BLOCK`] and the
/// giving back of heaps only droppable textures hold (`crate::mips`) to be
/// the default: 6.5 GiB, so 6 GB cards (6,141 MiB) and below.
pub(crate) const SMALL_CARD: u64 = 6656 << 20;

/// How the heaps are cut and given back, for the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Policy {
    /// The size of a heap of the pools'.
    pub(crate) block: u64,
    /// Whether the kept mip textures that alone hold a heap are dropped
    /// first, to give that heap back, while the card's use is past the
    /// target (`crate::mips` `Store::trim`).
    pub(crate) release: bool,
}

/// The policy for a card of `dedicated` bytes (0: not known), with the
/// launch's `LARP_TEXHEAP_BLOCK_MB` (a power of two from 8 to 256) and
/// `LARP_TEXHEAP_RELEASE` (`1`/`on` or `0`/`off`) where they are set and
/// readable; each that is not goes by the card: small ([`SMALL_CARD`] or
/// less), [`SMALL_CARD_BLOCK`] and giving back; else the defaults as before.
pub(crate) fn policy_for(dedicated: u64, block: Option<&str>, release: Option<&str>) -> Policy {
    let small = dedicated != 0 && dedicated <= SMALL_CARD;
    let block = block
        .map(str::trim)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|mb| mb.is_power_of_two() && (8..=256).contains(mb))
        .map_or(if small { SMALL_CARD_BLOCK } else { DEFAULT_BLOCK }, |mb| mb << 20);
    let release = match release.map(str::trim) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("on") => true,
        Some(v) if v == "0" || v.eq_ignore_ascii_case("off") => false,
        _ => small,
    };
    Policy { block, release }
}

/// The policy chosen at the allocator's making.
static POLICY: OnceLock<Policy> = OnceLock::new();

/// The size of a heap of the pools': [`DEFAULT_BLOCK`] before the
/// allocator is made.
pub(crate) fn block() -> u64 {
    POLICY.get().map_or(DEFAULT_BLOCK, |p| p.block)
}

/// Whether heaps only droppable textures hold are given back
/// ([`Policy::release`]); not before the allocator is made.
pub(crate) fn release_on() -> bool {
    POLICY.get().is_some_and(|p| p.release)
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator(*mut c_void);
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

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
                        policy_for(
                            dedicated,
                            std::env::var("LARP_TEXHEAP_BLOCK_MB").ok().as_deref(),
                            std::env::var("LARP_TEXHEAP_RELEASE").ok().as_deref(),
                        )
                    });
                    let mut allocator = std::ptr::null_mut();
                    larp_d3d12ma_create(host.device.as_raw(), adapter.as_raw(), policy.block, &mut allocator).ok()?;
                    tracing::info!(
                        dedicated_mb = dedicated >> 20,
                        block_mb = policy.block >> 20,
                        release = policy.release,
                        "placed textures: heap policy (LARP_TEXHEAP_BLOCK_MB, LARP_TEXHEAP_RELEASE; by default \
                         {} MB heaps and giving back on cards of {} MB or less, else {} MB heaps)",
                        SMALL_CARD_BLOCK >> 20,
                        SMALL_CARD >> 20,
                        DEFAULT_BLOCK >> 20
                    );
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

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        larp_d3d12ma_blocks(allocator.0, &mut count, &mut pooled);
        larp_d3d12ma_bytes(allocator.0, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}

/// A texture these heaps placed: the unit its piece lies in (its heap's
/// address; the heap goes back to the system with its last piece), the
/// piece's bytes and the unit's (what goes back with it). `None` for a
/// texture placed otherwise, or before the allocator is made.
pub(crate) fn piece_of(texture: &ID3D12Resource) -> Option<Piece> {
    ALLOCATOR.get()?.as_ref()?;
    let (mut unit, mut bytes, mut size) = (0u64, 0u64, 0u64);
    // SAFETY: a live resource; the out pointers are ours. The shim reads
    // the resource's private data only.
    let found = unsafe { larp_d3d12ma_piece(texture.as_raw(), &mut unit, &mut bytes, &mut size) };
    (found != 0 && unit != 0).then_some(Piece { unit, bytes, size })
}

/// Where a placed texture's memory lies ([`piece_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Piece {
    pub(crate) unit: u64,
    pub(crate) bytes: u64,
    pub(crate) size: u64,
}

/// The bytes taken now in each of `units` (0: none, the unit has gone or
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

    #[test]
    fn a_small_card_gets_smaller_heaps_and_gives_them_back() {
        let six = 6141u64 << 20;
        assert_eq!(policy_for(six, None, None), Policy { block: SMALL_CARD_BLOCK, release: true });
        assert_eq!(policy_for(SMALL_CARD, None, None), Policy { block: SMALL_CARD_BLOCK, release: true });
    }

    #[test]
    fn a_card_with_room_or_unknown_keeps_the_defaults() {
        let eight = 8188u64 << 20;
        let before = Policy { block: DEFAULT_BLOCK, release: false };
        assert_eq!(policy_for(eight, None, None), before);
        assert_eq!(policy_for(SMALL_CARD + 1, None, None), before);
        assert_eq!(policy_for(0, None, None), before);
    }

    #[test]
    fn the_launch_overrides_each_part_and_unreadable_values_are_ignored() {
        let six = 6141u64 << 20;
        let eight = 8188u64 << 20;
        assert_eq!(policy_for(six, Some(" 16 "), None).block, 16 << 20);
        assert_eq!(policy_for(eight, Some("32"), None), Policy { block: 32 << 20, release: false });
        assert!(policy_for(eight, None, Some("1")).release);
        assert_eq!(policy_for(six, Some("64"), Some("off")), Policy { block: DEFAULT_BLOCK, release: false });
        for bad in ["", "48", "4", "512", "lots", "-32"] {
            assert_eq!(policy_for(six, Some(bad), None).block, SMALL_CARD_BLOCK, "{bad:?}");
        }
        assert!(policy_for(six, None, Some("maybe")).release);
    }
}
