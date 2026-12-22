//! WDDM video-memory residency priorities (`ID3D12Device1::SetResidencyPriority`).
//!
//! By default every D3D12 heap and committed resource receives
//! `D3D12_RESIDENCY_PRIORITY_NORMAL`. On 6–12 GiB GPUs under memory pressure,
//! WDDM's video memory manager (`VidMm`) treats render targets, depth-stencil
//! buffers, frame-generation surfaces, and GPU work heaps the same as cold
//! streamed textures or system-memory staging buffers, causing eviction stalls
//! when hot frame resources are paged out across PCIe.
//!
//! This module assigns a four-tier priority hierarchy strictly within D3D12's
//! guaranteed non-privileged range (`LOW`..=`HIGH`; `MAXIMUM` is avoided per
//! Microsoft's D3D12 guidance because it is not guaranteed on all systems):
//!
//! - [`Priority::Critical`] (`D3D12_RESIDENCY_PRIORITY_HIGH`, `0xA001_0000`):
//!   committed render targets, depth-stencil textures and depth twins, frame
//!   generation and sharpening surfaces, card-local buffer heaps (`heaps::Kind::Card`),
//!   and the alias pool's and the fed graphics heap's heaps ([`for_heap_pool`]).
//! - [`Priority::Elevated`] (`0x9000_0000`, midpoint between `NORMAL` and `HIGH`):
//!   committed unordered-access textures, shader-writable card buffers, and
//!   CPU-visible VRAM (`GPU_UPLOAD` / NVAPI CVV) allocations.
//! - *(Untouched WDDM default `NORMAL`, `0x7800_0000`)*: read-only streamed and
//!   sampled textures, so WDDM trims cold streamed textures before hot targets.
//! - [`Priority::Low`] (`D3D12_RESIDENCY_PRIORITY_LOW`, `0x5000_0000`):
//!   system-memory upload, read-back, and shared staging heaps/buffers.
//!
//! Note: D3D12 requires `SetResidencyPriority` to be called on committed
//! resources or on the owning `ID3D12Heap` (never on placed resources).
//!
//! Enabled by default; set `LARP_RESIDENCY_PRIORITY=0` (or `off`/`false`/`no`)
//! to disable for A/B testing.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Foundation::{E_NOINTERFACE, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESIDENCY_PRIORITY, D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_LOW,
    ID3D12Device, ID3D12Device1, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::core::Interface;

/// Midpoint between `D3D12_RESIDENCY_PRIORITY_NORMAL` (`0x7800_0000`) and
/// `D3D12_RESIDENCY_PRIORITY_HIGH` (`0xA001_0000`).
const PRIORITY_ELEVATED: D3D12_RESIDENCY_PRIORITY = D3D12_RESIDENCY_PRIORITY(0x9000_0000_u32 as i32);

/// Residency tier for a committed resource or `ID3D12Heap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Priority {
    /// Render targets, depth-stencil buffers, frame-gen/sharpening surfaces,
    /// and card-local buffer heaps (`D3D12_RESIDENCY_PRIORITY_HIGH`).
    Critical,
    /// Shader-writable UAV textures, card UAV buffers, and CPU-visible VRAM
    /// buffers (strictly above WDDM `NORMAL`, below `Critical`).
    Elevated,
    /// System-memory upload, read-back, and shared staging allocations
    /// (`D3D12_RESIDENCY_PRIORITY_LOW`).
    Low,
}

impl Priority {
    #[inline]
    pub(crate) const fn raw(self) -> D3D12_RESIDENCY_PRIORITY {
        match self {
            Self::Critical => D3D12_RESIDENCY_PRIORITY_HIGH,
            Self::Elevated => PRIORITY_ELEVATED,
            Self::Low => D3D12_RESIDENCY_PRIORITY_LOW,
        }
    }

    #[inline]
    const fn bucket(self) -> usize {
        match self {
            Self::Critical => 0,
            Self::Elevated => 1,
            Self::Low => 2,
        }
    }
}

/// Objects with applied residency priority by tier (`[Critical, Elevated, Low]`) plus failures.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Cleared once if the runtime reports `ID3D12Device1` / `SetResidencyPriority` unsupported.
static SUPPORTED: AtomicBool = AtomicBool::new(true);

fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| {
            v != "0"
                && !v.eq_ignore_ascii_case("off")
                && !v.eq_ignore_ascii_case("false")
                && !v.eq_ignore_ascii_case("no")
        })
}

/// Whether WDDM residency priority tagging is active (`LARP_RESIDENCY_PRIORITY`, default on).
#[inline]
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = flag_on(std::env::var_os("LARP_RESIDENCY_PRIORITY").as_deref());
        tracing::info!(on, "residency: WDDM tiered residency priorities (LARP_RESIDENCY_PRIORITY)");
        on
    })
}

/// Classifies a committed texture's `D3D12_RESOURCE_FLAGS` bitmask into a
/// residency tier, or `None` to leave read-only/streamed textures at WDDM's
/// default `NORMAL` priority.
///
/// Bit definitions match `D3D12_RESOURCE_FLAGS`:
/// `0x1` = `ALLOW_RENDER_TARGET`, `0x2` = `ALLOW_DEPTH_STENCIL`,
/// `0x4` = `ALLOW_UNORDERED_ACCESS`.
#[inline]
pub(crate) const fn for_texture_flags(flags: u32) -> Option<Priority> {
    const ALLOW_RENDER_TARGET: u32 = 1;
    const ALLOW_DEPTH_STENCIL: u32 = 2;
    const ALLOW_UNORDERED_ACCESS: u32 = 4;
    if flags & (ALLOW_RENDER_TARGET | ALLOW_DEPTH_STENCIL) != 0 {
        Some(Priority::Critical)
    } else if flags & ALLOW_UNORDERED_ACCESS != 0 {
        Some(Priority::Elevated)
    } else {
        None
    }
}

/// Sets the WDDM residency priority of a **committed** `ID3D12Resource`.
///
/// Must not be called on placed resources (call [`set_heap`] on their owning
/// `ID3D12Heap` instead).
pub(crate) fn set_resource(device: &ID3D12Device, resource: &ID3D12Resource, priority: Priority) {
    if !enabled() || !SUPPORTED.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(pageable) = resource.cast::<ID3D12Pageable>() {
        set_pageable(device, &pageable, priority);
    }
}

// GatherCopy alternates the same two full buffers in the trace. These
// are four-dword buffer descriptors, not the eight-dword atlas views.
pub(crate) fn gather_pair(hash: &str, used: &[larp_shader::UsedResource]) -> bool {
    use larp_shader::{ResourceType::{Srv, Uav}, RootType};
    hash == "c519f7a7946e3702" && [(16, Srv, 382), (56, Uav, 43)].iter().all(|&(off, kind, reg)| {
        used.iter().any(|u| u.root == RootType::Table && u.slot == 1 && u.kind == kind
            && u.dwords == 4 && u.stride == 4 && u.table_offset_dwords == off && u.lower_bound == reg)
    })
}

const GATHER_BYTES: u64 = 12 << 20;

pub(crate) fn gather_view(committed: bool, span: (u64, u64), at: u64, bytes: u64) -> bool {
    committed && bytes == GATHER_BYTES && span == (at, bytes)
}

// At most one pair per process, even across concurrent pipeline variants
// or resource recreation. Never grow the budget on failure or retain COM refs.
pub(crate) fn hint_pair(device: &ID3D12Device, a: &ID3D12Resource, b: &ID3D12Resource) -> bool {
    static ATTEMPTED: AtomicBool = AtomicBool::new(false);
    hint_pair_once(device, a, b, &ATTEMPTED)
}

// The same GatherCopy call alternates two dedicated buffers and two
// 100-page textures. Keep this lifetime cap separate from the atlas cap.
// Only the verified SRV/UAV pair can reach the one-shot request below.
pub(crate) fn gather_surface(committed: bool, shape: [u32; 3], flags: u32, bytes: u64) -> bool {
    committed && shape == [1, 1, 1] && bytes == 100 * 65536
        && for_texture_flags(flags) == Some(Priority::Elevated)
}

pub(crate) fn hint_gather_surfaces(device: &ID3D12Device, a: &ID3D12Resource, b: &ID3D12Resource) -> bool {
    static ATTEMPTED: AtomicBool = AtomicBool::new(false);
    hint_pair_once(device, a, b, &ATTEMPTED)
}

fn hint_pair_once(
    device: &ID3D12Device, a: &ID3D12Resource, b: &ID3D12Resource, attempted: &AtomicBool,
) -> bool {
    if a == b || !enabled() || !SUPPORTED.load(Ordering::Relaxed) {
        return false;
    }
    let (Ok(input), Ok(output)) = (a.cast::<ID3D12Pageable>(), b.cast::<ID3D12Pageable>()) else {
        return false;
    };
    !attempted.swap(true, Ordering::Relaxed)
        && set_pages(device, [Some(input), Some(output)], Priority::Critical)
}

/// Only the two lighting programs' named texture slots in table 1.
/// Validate the translated binding too. Buffer r339 is not an atlas.
pub(crate) fn atlas_entries(hash: &str, used: &[larp_shader::UsedResource]) -> u16 {
    use larp_shader::{ResourceType::{Srv, Uav}, RootType};
    let entries: &[(u32, _, u32)] = match hash {
        "d1644714f77a1cc1" => &[(1, Srv, 366), (2, Uav, 36)],
        "a53a7977fe762268" => &[(13, Uav, 36)],
        _ => return 0,
    };
    let mut mask = 0;
    for &(index, kind, register) in entries {
        if used.iter().any(|u| u.root == RootType::Table && u.slot == 1 && u.kind == kind
            && u.dwords == 8 && u.table_offset_dwords == index * 8 && u.lower_bound == register)
        {
            mask |= 1 << index;
        }
    }
    mask
}

// Bound the aggregate priority change, including overlapping generations.
// These are existing allocations. Never evict or make resident here.
const ATLAS_LIMIT: u64 = 32 << 20;
static ATLAS_BYTES: AtomicU64 = AtomicU64::new(0);

fn reserve_atlas(total: &AtomicU64, bytes: u64) -> bool {
    (1..=ATLAS_LIMIT / 2).contains(&bytes)
        && total.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |old| {
            old.checked_add(bytes).filter(|&sum| sum <= ATLAS_LIMIT)
        }).is_ok()
}

pub(crate) fn release_atlas(bytes: u64) {
    ATLAS_BYTES.fetch_sub(bytes, Ordering::Relaxed);
}

/// The caller has verified committed ownership, exact view and UAV tier.
pub(crate) fn raise_atlas(texture: &ID3D12Resource, bytes: u64) -> bool {
    let Some(device) = crate::host::host_if_initialized() else { return false };
    raise_atlas_on(&device.device, texture, bytes)
}

fn raise_atlas_on(device: &ID3D12Device, texture: &ID3D12Resource, bytes: u64) -> bool {
    if !enabled() || !SUPPORTED.load(Ordering::Relaxed) || !reserve_atlas(&ATLAS_BYTES, bytes) {
        return false;
    }
    if let Ok(pageable) = texture.cast::<ID3D12Pageable>()
        && set_pageable(device, &pageable, Priority::Critical)
    {
        return true;
    }
    release_atlas(bytes);
    false
}

/// Test 35: all 143421 sampled hair and pose dispatches shared the same
/// output. Restrict the hint to the measured hardware class. A priority
/// is not a guarantee that a resource stays resident.
pub(crate) fn animation_adapter(nvidia: bool, wine: bool, dedicated: u64) -> bool {
    cfg!(target_os = "windows") && nvidia && !wine && ((5 << 30)..=crate::texheap::SMALL_CARD).contains(&dedicated)
}

/// Only a full view of the observed committed workspace qualifies. In
/// particular, a placed resource cannot take SetResidencyPriority.
pub(crate) fn animation_view(committed: bool, span: (u64, u64), at: u64, bytes: u64) -> bool {
    committed && bytes == 45 << 20 && span == (at, bytes)
}

/// The tier of a heap of the layer's own made for `pool` and holding what the
/// frame reads or writes every frame, or `None` for the heaps no such rule
/// covers:
///
/// - the alias pool's heaps (`crate::poolheap`): the title's render targets,
///   depth buffers and pass-lifetime buffers, placed (so the heap is what a
///   priority is set on): [`Priority::Critical`], as a committed render
///   target is. They were left at `NORMAL`, the streamed textures' tier.
///   Test #18 (a 6 GB card): 511 MB of them, the use 5,810 to 5,922 MB of the
///   card's 5,920, and the frame at 280 to 335 ms on the card until a pause.
/// - the title's graphics heap fed (`crate::shadow` `fed_copy`): its
///   descriptors' and constants' bytes, read by every draw:
///   [`Priority::Critical`] (was [`Priority::Elevated`]).
pub(crate) const fn for_heap_pool(pool: crate::hostmem::Pool) -> Option<Priority> {
    match pool {
        crate::hostmem::Pool::AliasPool | crate::hostmem::Pool::FedHeap => Some(Priority::Critical),
        _ => None,
    }
}

/// Sets the WDDM residency priority of an `ID3D12Heap` (covering all resources
/// placed inside it).
pub(crate) fn set_heap(device: &ID3D12Device, heap: &ID3D12Heap, priority: Priority) {
    if !enabled() || !SUPPORTED.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(pageable) = heap.cast::<ID3D12Pageable>() {
        set_pageable(device, &pageable, priority);
    }
}

fn set_pageable(device: &ID3D12Device, pageable: &ID3D12Pageable, priority: Priority) -> bool {
    set_pages(device, [Some(pageable.clone())], priority)
}

fn set_pages<const N: usize>(
    device: &ID3D12Device, objects: [Option<ID3D12Pageable>; N], priority: Priority,
) -> bool {
    let Ok(device1) = device.cast::<ID3D12Device1>() else {
        if SUPPORTED.swap(false, Ordering::Relaxed) {
            tracing::info!("residency: ID3D12Device1 unavailable; leaving default residency priorities");
        }
        return false;
    };
    let priorities = [priority.raw(); N];
    // SAFETY: one or two live pageables, equal-length priorities, synchronous call.
    let result = unsafe { device1.SetResidencyPriority(N as u32, objects.as_ptr(), priorities.as_ptr()) };
    match result {
        Ok(()) => {
            COUNTS[priority.bucket()].fetch_add(N as u64, Ordering::Relaxed);
            return true;
        }
        Err(e) if e.code() == E_NOTIMPL || e.code() == E_NOINTERFACE => {
            if SUPPORTED.swap(false, Ordering::Relaxed) {
                tracing::info!(error = %e, "residency: SetResidencyPriority unsupported; leaving default priorities");
            }
        }
        Err(e) => {
            COUNTS[3].fetch_add(1, Ordering::Relaxed);
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Ordering::Relaxed) {
                tracing::debug!(error = %e, ?priority, "residency: SetResidencyPriority failed (said once)");
            }
        }
    }
    false
}

#[cfg(test)]
pub(crate) fn counts() -> [u64; 4] {
    [
        COUNTS[0].load(Ordering::Relaxed),
        COUNTS[1].load(Ordering::Relaxed),
        COUNTS[2].load(Ordering::Relaxed),
        COUNTS[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
        D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESIDENCY_PRIORITY_HIGH,
        D3D12_RESIDENCY_PRIORITY_LOW, D3D12_RESIDENCY_PRIORITY_MAXIMUM, D3D12_RESIDENCY_PRIORITY_MINIMUM,
        D3D12_RESIDENCY_PRIORITY_NORMAL, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12Device,
        ID3D12Heap, ID3D12Resource,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

    use super::{Priority, counts, flag_on, for_heap_pool, for_texture_flags, set_heap, set_resource};
    use crate::hostmem::Pool;

    #[test]
    fn the_alias_pool_and_the_fed_heap_are_critical_and_the_streamed_textures_untouched() {
        assert_eq!(for_heap_pool(Pool::AliasPool), Some(Priority::Critical));
        assert_eq!(for_heap_pool(Pool::FedHeap), Some(Priority::Critical));
        // Cold or title-bounded memory stays at WDDM's default, under them.
        for pool in [Pool::Streamed, Pool::Copies, Pool::Geometry, Pool::Textures, Pool::Upload, Pool::ReadBack] {
            assert_eq!(for_heap_pool(pool), None, "{pool:?}");
        }
    }

    #[test]
    fn gather_requires_both_typed_views_and_whole_dedicated_copies() {
        use larp_shader::{ResourceType::{Srv, Uav}, RootType, UsedResource};
        use super::{gather_pair, gather_view, GATHER_BYTES as size};
        let hash = "c519f7a7946e3702";
        let a = UsedResource {
            kind: Srv, root: RootType::Table, table_offset_dwords: 16, lower_bound: 382,
            stride: 4, dwords: 4, user_data: 0, slot: 1,
        };
        let b = UsedResource { kind: Uav, table_offset_dwords: 56, lower_bound: 43, ..a };
        assert!(gather_pair(hash, &[b, a]));
        assert!(!gather_pair("b58eb3ca6ee46427", &[a, b]));
        assert!(!gather_pair(hash, &[a]));
        for wrong in [UsedResource { slot: 0, ..b }, UsedResource { kind: Srv, ..b },
            UsedResource { dwords: 8, ..b }, UsedResource { stride: 8, ..b },
            UsedResource { table_offset_dwords: 57, ..b }, UsedResource { lower_bound: 36, ..b }] {
            assert!(!gather_pair(hash, &[a, wrong]));
        }
        assert!(gather_view(true, (64, size), 64, size));
        assert!(!gather_view(false, (64, size), 64, size));
        assert!(!gather_view(true, (64, size), 68, size));
        assert!(!gather_view(true, (64, size + 4), 64, size));
        assert!(!gather_view(true, (64, size - 4), 64, size - 4));
    }

    #[test]
    fn gather_surface_requires_the_observed_committed_uav() {
        use super::gather_surface;
        let bytes = 6_553_600;
        assert!(gather_surface(true, [1; 3], 4, bytes));
        assert!(!gather_surface(false, [1; 3], 4, bytes));
        assert!(!gather_surface(true, [2, 1, 1], 4, bytes));
        assert!(!gather_surface(true, [1; 3], 4, bytes + 65536));
        for flags in [0, 1, 2, 5, 6] {
            assert!(!gather_surface(true, [1; 3], flags, bytes));
        }
    }

    #[test]
    fn irradiance_priority_requires_exact_program_table_and_view() {
        use larp_shader::{ResourceType::{Srv, Uav}, RootType, UsedResource};
        let view = UsedResource {
            kind: Uav, root: RootType::Table, table_offset_dwords: 16, lower_bound: 36,
            stride: 8, dwords: 8, user_data: 0, slot: 1,
        };
        let source = UsedResource { kind: Srv, table_offset_dwords: 8, lower_bound: 366, ..view };
        let shade = UsedResource { table_offset_dwords: 104, ..view };
        let all = [view, source, shade];
        assert_eq!(super::atlas_entries("d1644714f77a1cc1", &all), 6);
        assert_eq!(super::atlas_entries("a53a7977fe762268", &all), 1 << 13);
        assert_eq!(super::atlas_entries("0e45e59e93b736e4", &all), 0);
        for wrong in [
            UsedResource { root: RootType::Constants, ..view }, UsedResource { slot: 0, ..view },
            UsedResource { kind: Srv, ..view }, UsedResource { dwords: 4, ..view },
            UsedResource { lower_bound: 339, ..view }, UsedResource { table_offset_dwords: 17, ..view },
        ] {
            assert_eq!(super::atlas_entries("d1644714f77a1cc1", &[wrong]), 0);
        }
    }

    #[test]
    fn atlas_reservations_never_cross_the_per_texture_or_live_budget() {
        use super::{ATLAS_LIMIT, reserve_atlas};
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        let total = AtomicU64::new(0);
        for invalid in [0, ATLAS_LIMIT / 2 + 1, u64::MAX] {
            assert!(!reserve_atlas(&total, invalid));
        }
        assert!(reserve_atlas(&total, ATLAS_LIMIT / 2));
        assert!(reserve_atlas(&total, ATLAS_LIMIT / 2));
        assert!(!reserve_atlas(&total, 1));
        assert_eq!(total.load(Relaxed), ATLAS_LIMIT);
        total.fetch_sub(4096, Relaxed);
        assert!(reserve_atlas(&total, 4096));
    }

    #[test]
    fn animation_hint_requires_native_small_nvidia_and_a_whole_committed_view() {
        let size = 45 << 20;
        let card = 5920 << 20;
        assert_eq!(super::animation_adapter(true, false, card), cfg!(target_os = "windows"));
        for (nv, wine, bytes) in [(false, false, card), (true, true, card), (true, false, 0),
            (true, false, 4 << 30), (true, false, 8 << 30)] {
            assert!(!super::animation_adapter(nv, wine, bytes));
        }
        assert!(super::animation_view(true, (32, size), 32, size));
        assert!(!super::animation_view(false, (32, size), 32, size));
        assert!(!super::animation_view(true, (32, size), 48, size));
        assert!(!super::animation_view(true, (32, size + 16), 32, size));
        assert!(!super::animation_view(true, (32, size - 1), 32, size - 1));
    }

    #[test]
    fn env_flag_defaults_on_and_respects_disable_values() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new(""))));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new("true"))));
        for off in ["0", "off", "OFF", "false", "FALSE", "no", "NO", " 0 ", "off\r\n", "\tfalse "] {
            assert!(!flag_on(Some(OsStr::new(off))), "{off:?} should disable residency priorities");
        }
    }

    #[test]
    fn priority_ordering_stays_within_d3d12_guaranteed_range() {
        let min = D3D12_RESIDENCY_PRIORITY_MINIMUM.0 as u32;
        let low = Priority::Low.raw().0 as u32;
        let normal = D3D12_RESIDENCY_PRIORITY_NORMAL.0 as u32;
        let elevated = Priority::Elevated.raw().0 as u32;
        let critical = Priority::Critical.raw().0 as u32;
        let max = D3D12_RESIDENCY_PRIORITY_MAXIMUM.0 as u32;

        assert_eq!(low, D3D12_RESIDENCY_PRIORITY_LOW.0 as u32);
        assert_eq!(critical, D3D12_RESIDENCY_PRIORITY_HIGH.0 as u32);
        assert!(min < low);
        assert!(low < normal);
        assert!(normal < elevated);
        assert!(elevated < critical);
        assert!(critical < max);
    }

    #[test]
    fn texture_flags_classify_targets_uavs_and_read_only_textures() {
        // Plain read-only / streamed texture -> untouched WDDM NORMAL.
        assert_eq!(for_texture_flags(0), None);
        // Deny-shader-resource (0x8) without RT/DS/UAV -> untouched NORMAL.
        assert_eq!(for_texture_flags(0x8), None);
        // Render target, depth-stencil, or combined with UAV -> Critical.
        assert_eq!(for_texture_flags(0x1), Some(Priority::Critical));
        assert_eq!(for_texture_flags(0x2), Some(Priority::Critical));
        assert_eq!(for_texture_flags(0x1 | 0x4), Some(Priority::Critical));
        assert_eq!(for_texture_flags(0x2 | 0x4), Some(Priority::Critical));
        // Compute UAV-only texture -> Elevated.
        assert_eq!(for_texture_flags(0x4), Some(Priority::Elevated));
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn atlas_hint_bounds_real_committed_uav_priority_on_hardware() {
        use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: default adapter and owned output pointers.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        let device = device.unwrap();
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 1280, Height: 640,
            DepthOrArraySize: 1, MipLevels: 1, Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut tex: Option<ID3D12Resource> = None;
        // SAFETY: the same valid texture description supplies both calls.
        let bytes = unsafe {
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON,
                None, &mut tex).unwrap();
            device.GetResourceAllocationInfo(0, &[desc]).SizeInBytes
        };
        let tex = tex.unwrap();
        let before = counts();
        assert!(!super::raise_atlas_on(&device, &tex, u64::MAX));
        assert!(super::raise_atlas_on(&device, &tex, bytes));
        assert_eq!(counts()[0], before[0] + 1);
        drop(tex);
        super::release_atlas(bytes);
        assert_eq!(super::ATLAS_BYTES.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn gather_priority_accepts_only_one_distinct_pair_on_hardware() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
            .expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device missing");

        let default_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let uav_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: super::GATHER_BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let make = || {
            let mut resource: Option<ID3D12Resource> = None;
            // SAFETY: committed UAV buffer, valid out pointer, no initial data.
            unsafe {
                device.CreateCommittedResource(&default_heap, D3D12_HEAP_FLAG_NONE, &uav_desc,
                    D3D12_RESOURCE_STATE_COMMON, None, &mut resource)
            }.unwrap();
            resource.unwrap()
        };
        let (a, b) = (make(), make());
        let before = counts();
        assert!(!super::hint_pair(&device, &a, &a));
        assert!(super::hint_pair(&device, &a, &b));
        assert!(!super::hint_pair(&device, &b, &a));
        assert_eq!(counts()[0] - before[0], 2);
        assert_eq!(counts()[3], before[3]);
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn set_residency_priority_succeeds_for_all_tiers_on_hardware() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
            .expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device missing");

        let before = counts();

        // 1. Committed DEFAULT UAV buffer -> Elevated.
        let default_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let uav_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 65536,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut uav_buf: Option<ID3D12Resource> = None;
        // SAFETY: plain committed buffer creation.
        unsafe {
            device.CreateCommittedResource(
                &default_heap,
                D3D12_HEAP_FLAG_NONE,
                &uav_desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut uav_buf,
            )
        }
        .expect("CreateCommittedResource (default) failed");
        set_resource(&device, uav_buf.as_ref().unwrap(), Priority::Elevated);
        set_resource(&device, uav_buf.as_ref().unwrap(), Priority::Critical);

        // 2. Committed UPLOAD buffer -> Low.
        let upload_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
        let upload_desc = D3D12_RESOURCE_DESC { Flags: Default::default(), ..uav_desc };
        let mut upload_buf: Option<ID3D12Resource> = None;
        // SAFETY: plain committed upload buffer creation.
        unsafe {
            device.CreateCommittedResource(
                &upload_heap,
                D3D12_HEAP_FLAG_NONE,
                &upload_desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut upload_buf,
            )
        }
        .expect("CreateCommittedResource (upload) failed");
        set_resource(&device, upload_buf.as_ref().unwrap(), Priority::Low);

        // 3. Card ID3D12Heap -> Critical.
        let heap_desc = D3D12_HEAP_DESC {
            SizeInBytes: 65536,
            Properties: default_heap,
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut card_heap: Option<ID3D12Heap> = None;
        // SAFETY: plain heap creation.
        unsafe { device.CreateHeap(&heap_desc, &mut card_heap) }.expect("CreateHeap failed");
        set_heap(&device, card_heap.as_ref().unwrap(), Priority::Critical);

        let after = counts();
        assert_eq!(after[0] - before[0], 2, "Critical heap and committed UAV promotion should succeed");
        assert_eq!(after[1] - before[1], 1, "Elevated resource priority should succeed");
        assert_eq!(after[2] - before[2], 1, "Low resource priority should succeed");
        assert_eq!(after[3] - before[3], 0, "no SetResidencyPriority errors expected");
    }
}
