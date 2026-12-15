//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), and a list's indirect arguments. Host copies of
//! title memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** Small-card buffers take the closest fitting hole,
//! preferring the fullest heap on ties. Other pools use the fullest
//! fitting heap so that pieces gather in few heaps. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap. A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **Smaller heaps on a small card.** A heap goes back only when its last
//! piece does, and a piece cannot move: ray tracing's structures and the
//! positions' tiles live long among the frame's buffers that come and go.
//! On a 6 GB card heaps of 128 MiB held 158 to 301 MB that no piece took,
//! in 9 or 10 heaps and none of them empty (Test #17). On a card of
//! [`crate::texheap::SMALL_CARD`] or less the card's heaps are
//! [`SMALL_CARD_HEAP`] ([`card_heap_for`]): what one long-lived piece keeps
//! from the card is a heap that size, and a heap empties four times as
//! easily. Pieces stay at most [`MOST`], a whole small heap: the buffers
//! placed are the same, more heaps hold them. The PC's heaps keep 128 MiB.
//!
//! **The card's tiles apart.** The [`Tiles`] of the card's memory (the
//! streamed geometry's chunks of 4 MiB, ray tracing's positions' and
//! structures') live as long as what is mapped to them; the buffers a frame
//! makes live a frame or two. In the same heaps a frame's buffer cut the
//! hole a chunk let go, and the next chunk found no hole whole: Test #18 (a
//! 6 GB card), entering the console minigame, went from 38 to 41 heaps of
//! 32 MiB with 58 to 241 MB free in them and none empty, the use at 5,810
//! to 5,922 MB of the card's 5,920. So the card's tiles are cut from heaps
//! of their own ([`CARD_TILES`], [`slot`]), which keep a spare of their own
//! by the same rules: a hole a chunk lets go is one the next chunk fits, and
//! the frame's heaps empty when the frame's buffers go.
//!
//! Past the layer's target the spare of the card's memory goes back too
//! once it has stayed empty [`SPARE_IDLE`] ([`trim_card_spare`], once a
//! second): on a 6 GB card the use stays past the target, and a spare heap
//! kept there is memory the textures the title shows lose to the
//! PC's (Test #16: the card's use from 5,890 to 6,018 MB of 5,920 at a heap
//! made, the frame from 24 to 305 ms on the card). Empty that long, it is
//! no boundary a frame's buffers cross every frame.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size, and the largest buffer cut from one (larger ones are
/// committed, as before).
const HEAP: u64 = 128 << 20;
const MOST: u64 = 32 << 20;
/// The size of the card's heaps on a small card (module comment, "Smaller
/// heaps on a small card"): the largest piece, so every piece still fits.
const SMALL_CARD_HEAP: u64 = MOST;
// The largest piece a buffer is cut from fits a small heap whole: the same
// buffers are placed.
const _: () = assert!(MOST <= SMALL_CARD_HEAP);

/// The size of the card's heaps on a card of `dedicated` bytes (0: not
/// known, as on a large card), `amd` or not: an 8 GB Radeon's too
/// (`crate::texheap::AMD_EIGHT_GB_CARD`: 957 MB free in 15 heaps of 128 MiB).
fn card_heap_for(dedicated: u64, amd: bool) -> u64 {
    if dedicated != 0
        && (dedicated <= crate::texheap::SMALL_CARD || crate::texheap::amd_eight_gb(dedicated, amd))
    {
        SMALL_CARD_HEAP
    } else {
        HEAP
    }
}

/// The size of a heap of `kind` on `device`'s card: the card's chosen once,
/// from its dedicated memory, and said in the log.
fn heap_size(device: &ID3D12Device, kind: Kind) -> u64 {
    static CARD: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    if kind != Kind::Card {
        return HEAP;
    }
    *CARD.get_or_init(|| {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain queries.
        let (dedicated, amd) = unsafe {
            CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter>(device.GetAdapterLuid()))
                .and_then(|a| a.GetDesc())
                .map_or((0, false), |d| (d.DedicatedVideoMemory as u64, d.VendorId == 0x1002))
        };
        let size = card_heap_for(dedicated, amd);
        tracing::info!(
            dedicated_mb = dedicated >> 20,
            heap_mb = size >> 20,
            "placed buffers: the card's heaps are {} MB ({} MB on a card of {} MB or less)",
            size >> 20,
            SMALL_CARD_HEAP >> 20,
            crate::texheap::SMALL_CARD >> 20,
        );
        size
    })
}
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// Where a buffer's memory is and how it is reached.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
}

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self == Kind::Card { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc }
    }
}

/// What a placed-buffer or tile piece is used for (stored as a `u8` with the
/// piece; zero cost on the draw path).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Use {
    Upload = 0,
    ReadBack = 1,
    RtStructure = 2,
    RtScratch = 3,
    RtCompactedSizes = 4,
    RtInstances = 5,
    RtDecodedInputs = 6,
    IndirectArgs = 7,
    TilesGeometry = 8,
    TilesPositions = 9,
    TilesStructures = 10,
}

const USES: usize = 11;

impl Use {
    const fn name(self) -> &'static str {
        match self {
            Use::Upload => "upload",
            Use::ReadBack => "readback",
            Use::RtStructure => "rt_structure",
            Use::RtScratch => "rt_scratch",
            Use::RtCompactedSizes => "rt_compacted_sizes",
            Use::RtInstances => "rt_instances",
            Use::RtDecodedInputs => "rt_decoded_inputs",
            Use::IndirectArgs => "indirect_args",
            Use::TilesGeometry => "tiles_geometry",
            Use::TilesPositions => "tiles_positions",
            Use::TilesStructures => "tiles_structures",
        }
    }

    const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Use::Upload),
            1 => Some(Use::ReadBack),
            2 => Some(Use::RtStructure),
            3 => Some(Use::RtScratch),
            4 => Some(Use::RtCompactedSizes),
            5 => Some(Use::RtInstances),
            6 => Some(Use::RtDecodedInputs),
            7 => Some(Use::IndirectArgs),
            8 => Some(Use::TilesGeometry),
            9 => Some(Use::TilesPositions),
            10 => Some(Use::TilesStructures),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LivePiece {
    len: u64,
    use_kind: u8,
    frame: u64,
    taken_at: std::time::Instant,
}

struct HeapState {
    /// Its bytes ([`heap_size`]).
    size: u64,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    /// Their bytes.
    free_bytes: u64,
    /// Taken pieces: offset to use, frame and timestamp (touched only on
    /// `take` and `put_back`, never on the draw path).
    live: BTreeMap<u64, LivePiece>,
    /// Since when it is empty, kept as its kind's spare.
    empty_since: Option<std::time::Instant>,
}

impl HeapState {
    fn new_with_first(size: u64, len: u64, use_kind: Use, frame: u64, now: std::time::Instant) -> Self {
        let mut free = BTreeMap::new();
        if size > len {
            free.insert(len, size - len);
        }
        let mut live = BTreeMap::new();
        live.insert(0, LivePiece { len, use_kind: use_kind as u8, frame, taken_at: now });
        Self { size, free, free_bytes: size - len, live, empty_since: None }
    }

    fn take_at(&mut self, at: u64, hole_len: u64, len: u64, use_kind: Use, frame: u64, now: std::time::Instant) {
        self.free.remove(&at);
        if hole_len > len {
            self.free.insert(at + len, hole_len - len);
        }
        self.free_bytes -= len;
        self.live.insert(at, LivePiece { len, use_kind: use_kind as u8, frame, taken_at: now });
        self.empty_since = None;
    }

    fn put_back(&mut self, mut at: u64, mut len: u64) -> Option<LivePiece> {
        let removed = self.live.remove(&at);
        self.free_bytes += len;
        if let Some((&before, &n)) = self.free.range(..at).next_back()
            && before + n == at
        {
            self.free.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = self.free.get(&(at + len)) {
            self.free.remove(&(at + len));
            len += n;
        }
        self.free.insert(at, len);
        removed
    }

    fn empty(&self) -> bool {
        self.free_bytes == self.size
    }

    fn used_bytes(&self) -> u64 {
        self.size - self.free_bytes
    }

    /// True when non-empty and at most 25 % occupied (`used * 4 <= size`).
    fn low_occupancy(&self) -> bool {
        !self.empty() && self.used_bytes().saturating_mul(4) <= self.size
    }
}

struct Heap {
    heap: ID3D12Heap,
    state: HeapState,
}

impl Heap {
    fn empty(&self) -> bool {
        self.state.empty()
    }
}

#[derive(Default)]
struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    /// Said once: no more heaps of this kind can be made.
    refused: bool,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

/// The pools: one a [`Kind`], at its number, and the card's tiles'
/// ([`CARD_TILES`]).
const SLOTS: usize = 5;
/// The pool of the card's [`Tiles`] (module comment, "The card's tiles
/// apart").
const CARD_TILES: usize = 4;

/// The pool a piece of `kind` is cut from, a [`Tiles`] (`tiles`) or a
/// buffer's.
fn slot(kind: Kind, tiles: bool) -> usize {
    if tiles && kind == Kind::Card { CARD_TILES } else { kind as usize }
}

/// Whether the pool `slot` is of the card's memory.
fn of_card(slot: usize) -> bool {
    slot == Kind::Card as usize || slot == CARD_TILES
}

fn slot_name(slot: usize) -> &'static str {
    match slot {
        0 => "card",
        1 => "upload",
        2 => "readback",
        3 => "shared",
        CARD_TILES => "card_tiles",
        _ => "other",
    }
}

static POOLS: Mutex<[Pool; SLOTS]> = Mutex::new([const { Pool { heaps: Vec::new(), refused: false } }; SLOTS]);

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; SLOTS]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

// On small cards, preserve wide holes for the next large buffer. Tie
// break by occupancy, then heap number and offset. Never move live data.
fn choose_piece<'a>(
    heaps: impl Iterator<Item = (usize, u64, &'a BTreeMap<u64, u64>)>,
    len: u64,
    pack: bool,
) -> Option<(usize, u64, u64)> {
    let mut choice = None;
    let mut score = (u64::MAX, u64::MAX);
    for (i, free, holes) in heaps {
        if free < len || (score.0 == len && free >= score.1) { continue; }
        for (&at, &n) in holes {
            if n < len { continue; }
            let rank = (if pack { n } else { len }, free);
            if rank < score {
                choice = Some((i, at, n));
                score = rank;
                if score == (len, len) { return choice; }
            }
            if !pack || n == len { break; }
        }
    }
    choice
}

#[test]
fn buffer_packing_preserves_a_wide_run_and_ignores_fragmented_totals() {
    let a = BTreeMap::from([(0, 8), (12, 2)]);
    let b = BTreeMap::from([(0, 3), (8, 3)]);
    let c = BTreeMap::from([(4, 2), (10, 2)]);
    let pool = [(0, 10, &a), (1, 6, &b), (2, 4, &c)];
    assert_eq!(choose_piece(pool.into_iter(), 4, true), Some((0, 0, 8)));
    assert_eq!(choose_piece(pool.into_iter(), 2, true), Some((2, 4, 2)));
    assert_eq!(choose_piece(pool[..2].iter().copied(), 2, true), Some((0, 12, 2)));
    assert_eq!(choose_piece(pool[..2].iter().copied(), 2, false), Some((1, 0, 3)));
    assert_eq!(choose_piece(pool.into_iter(), 9, true), None);
}

/// A piece of `len` bytes from this pool. A heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. Two takes short of room at once make a heap each; one
/// that empties goes by the rule for empty heaps, as any other.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, slot: usize, len: u64, use_kind: Use, frame: u64) -> Option<(ID3D12Heap, usize, u64)> {
    let now = std::time::Instant::now();
    {
        let mut pools = pools();
        let pool = &mut pools[slot];
        let pack = slot == Kind::Card as usize
            && pool.heaps.iter().flatten().next().is_some_and(|h| h.state.size == SMALL_CARD_HEAP);
        let offers = pool.heaps.iter().enumerate().filter_map(|(i, h)| {
            let h = h.as_ref()?;
            Some((i, h.state.free_bytes, &h.state.free))
        });
        if let Some((i, at, n)) = choose_piece(offers, len, pack)
            && let Some(h) = pool.heaps[i].as_mut()
        {
            h.state.take_at(at, n, len, use_kind, frame, now);
            return Some((h.heap.clone(), i, at));
        }
        if pool.refused {
            return None;
        }
    }
    let size = heap_size(device, kind);
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: match kind {
            Kind::Card => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Kind::Upload => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.ok().and(heap) else {
        let mut pools = pools();
        let pool = &mut pools[slot];
        if !pool.refused {
            pool.refused = true;
            tracing::warn!(
                kind = kind as usize,
                slot,
                "no heap for placed buffers: buffers of this kind are committed from now on"
            );
        }
        return None;
    };
    crate::made::at("heap of placed buffers", size);
    crate::hostmem::heap_of_pieces(kind.place(), size);
    crate::residency::set_heap(
        device,
        &heap,
        if kind == Kind::Card { crate::residency::Priority::Critical } else { crate::residency::Priority::Low },
    );
    crate::host::name(&heap, || "a heap of placed buffers".into());
    let made = Heap {
        heap: heap.clone(),
        state: HeapState::new_with_first(size, len, use_kind, frame, std::time::Instant::now()),
    };
    let mut pools = pools();
    let pool = &mut pools[slot];
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    Some((heap, number, 0))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(kind: usize, heap: usize, at: u64, len: u64, use_kind: u8, frame: u64) {
    put_back(kind, heap, at, len, use_kind, frame);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece of the pool `slot` ([`slot`]) free again: joined with the free
/// pieces beside it. A heap it leaves empty is released unless it is its
/// pool's spare (module comment, "Heaps go back").
fn put_back(slot: usize, heap: usize, at: u64, len: u64, use_kind: u8, frame: u64) {
    let released = {
        let mut pools = pools();
        let pool = &mut pools[slot];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else { return };
        let removed = h.state.put_back(at, len);
        debug_assert!(
            removed.is_none_or(|p| p.use_kind == use_kind && p.frame == frame && p.len == len),
            "piece metadata mismatch on put_back"
        );
        let other_empty = || pool.heaps.iter().enumerate().any(|(i, h)| i != heap && h.as_ref().is_some_and(Heap::empty));
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty) && other_empty() {
            pool.heaps[heap].take()
        } else {
            if let Some(h) = pool.heaps[heap].as_mut().filter(|h| h.empty()) {
                h.state.empty_since.get_or_insert_with(std::time::Instant::now);
            }
            None
        }
    };
    // Dropped outside the lock: the host's release of the heap.
    if let Some(h) = released {
        let place = if of_card(slot) { crate::hostmem::Place::Card } else { crate::hostmem::Place::Pc };
        crate::hostmem::heap_of_pieces_gone(place, h.state.size);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
}

/// How long the card's spare heap stays empty, past the target, before it
/// goes back ([`trim_card_spare`]).
const SPARE_IDLE: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether a spare empty since `since` goes back at `now`, the card's use
/// past the layer's target or not (`over`).
fn spare_goes_back(since: Option<std::time::Instant>, over: bool, now: std::time::Instant) -> bool {
    over && since.is_some_and(|t| now.saturating_duration_since(t) >= SPARE_IDLE)
}

/// Once a second: past the target (`over`), the card's empty heaps of
/// placed buffers and of its tiles kept as the spares go back once they
/// have stayed empty [`SPARE_IDLE`] (module comment, "Heaps go back"). True
/// if one went.
pub(crate) fn trim_card_spare(over: bool) -> bool {
    let now = std::time::Instant::now();
    let released: Vec<Heap> = {
        let mut pools = pools();
        [Kind::Card as usize, CARD_TILES]
            .into_iter()
            .filter_map(|slot| {
                let pool = &mut pools[slot];
                let at = pool
                    .heaps
                    .iter()
                    .position(|h| h.as_ref().is_some_and(|h| h.empty() && spare_goes_back(h.state.empty_since, over, now)));
                at.and_then(|i| pool.heaps[i].take())
            })
            .collect()
    };
    // Dropped outside the lock: the host's release of the heaps.
    let went = !released.is_empty();
    for h in released {
        crate::hostmem::heap_of_pieces_gone(crate::hostmem::Place::Card, h.state.size);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
    went
}

/// The card's heaps of placed buffers and of its tiles: how many, how many
/// empty, and their free bytes (for the account's line, `crate::hostmem`).
pub(crate) fn card_heaps() -> [u64; 3] {
    let pools = pools();
    let heaps = [Kind::Card as usize, CARD_TILES].into_iter().flat_map(|slot| pools[slot].heaps.iter().flatten());
    heaps.fold([0, 0, 0], |[n, empty, free], h| [n + 1, empty + u64::from(h.empty()), free + h.state.free_bytes])
}

#[derive(Clone, Copy, Default)]
struct UsePin {
    bytes: u64,
    pieces: usize,
    oldest_at: Option<std::time::Instant>,
    oldest_frame: u64,
}

struct PoolSummary {
    name: &'static str,
    is_card: bool,
    heaps: usize,
    empty: usize,
    free_bytes: u64,
}

struct HeapReport {
    pools: Vec<PoolSummary>,
    low_card_heaps: usize,
    low_card_free_bytes: u64,
    pinned: [UsePin; USES],
}

fn summarize_pools<'a>(iter: impl IntoIterator<Item = (&'static str, bool, Vec<&'a HeapState>)>) -> HeapReport {
    let mut pools = Vec::new();
    let mut low_card_heaps = 0usize;
    let mut low_card_free_bytes = 0u64;
    let mut pinned = [UsePin::default(); USES];
    for (name, is_card, heaps) in iter {
        let mut count = 0usize;
        let mut empty = 0usize;
        let mut free_bytes = 0u64;
        for h in heaps {
            count += 1;
            if h.empty() {
                empty += 1;
            }
            free_bytes += h.free_bytes;
            if is_card && h.low_occupancy() {
                low_card_heaps += 1;
                low_card_free_bytes += h.free_bytes;
                for piece in h.live.values() {
                    if let Some(u) = Use::from_u8(piece.use_kind) {
                        let slot = &mut pinned[u as usize];
                        slot.bytes += piece.len;
                        slot.pieces += 1;
                        if slot.oldest_at.is_none_or(|t| piece.taken_at < t) {
                            slot.oldest_at = Some(piece.taken_at);
                            slot.oldest_frame = piece.frame;
                        }
                    }
                }
            }
        }
        pools.push(PoolSummary { name, is_card, heaps: count, empty, free_bytes });
    }
    HeapReport { pools, low_card_heaps, low_card_free_bytes, pinned }
}

fn format_report(report: &HeapReport, now: std::time::Instant) -> String {
    let mb = |b: u64| b as f64 / (1u64 << 20) as f64;
    let pool_list: Vec<String> = report
        .pools
        .iter()
        .filter(|p| p.is_card || p.heaps > 0)
        .map(|p| format!("{}={} ({} empty, {:.1} MB free)", p.name, p.heaps, p.empty, mb(p.free_bytes)))
        .collect();
    let mut pins: Vec<(Use, UsePin)> = report
        .pinned
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| (p.pieces > 0).then(|| (Use::from_u8(i as u8).unwrap(), p)))
        .collect();
    pins.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes).then_with(|| b.1.pieces.cmp(&a.1.pieces)));
    let pin_str = if pins.is_empty() {
        "none".to_owned()
    } else {
        pins.into_iter()
            .map(|(u, p)| {
                let age = p.oldest_at.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64());
                format!("{} {:.2} MB ({} pcs, oldest {:.1}s f{})", u.name(), mb(p.bytes), p.pieces, age, p.oldest_frame)
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "placed buffer heaps: {}; card heaps <=25% used: {} ({:.1} MB free); pinned by: {}",
        pool_list.join(", "),
        report.low_card_heaps,
        mb(report.low_card_free_bytes),
        pin_str
    )
}

/// Formats the per-pool and low-occupancy card-heap pinning line when
/// `card_times` (`LARP_CARD_TIMES`) is active; returns `None` without locking
/// `POOLS` when disabled.
fn format_if_enabled(card_times: bool) -> Option<String> {
    if !card_times {
        return None;
    }
    let report = {
        let pools = pools();
        let rows: Vec<_> = (0..SLOTS)
            .map(|s| {
                let hs: Vec<&HeapState> = pools[s].heaps.iter().flatten().map(|h| &h.state).collect();
                (slot_name(s), of_card(s), hs)
            })
            .collect();
        summarize_pools(rows)
    };
    Some(format_report(&report, std::time::Instant::now()))
}

/// Logs one summary line per `hostmem` window when `LARP_CARD_TIMES` is active:
/// heap counts and free MB per pool, plus the uses pinning card heaps at <=25 %
/// occupancy (MB, piece count and age of the oldest piece in seconds).
pub(crate) fn log_heaps(card_times: bool) {
    if let Some(line) = format_if_enabled(card_times) {
        tracing::info!("{line}");
    }
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    use_kind: u8,
    frame: u64,
    heap: usize,
    at: u64,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods { query: Piece::query, add_ref: Piece::add_ref, release: Piece::release };

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.kind as usize, piece.heap, piece.at, piece.len, piece.use_kind, piece.frame);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    use_kind: Use,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = size.max(1).next_multiple_of(STEP);
    if len > MOST {
        return None;
    }
    let frame = crate::frame::current();
    let (heap, number, at) = take(device, kind, kind as usize, len, use_kind, frame)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed = unsafe { device.CreatePlacedResource(&heap, at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(kind as usize, number, at, len, use_kind as u8, frame);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        use_kind: use_kind as u8,
        frame,
        heap: number,
        at,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
    kind: Kind,
    use_kind: u8,
    frame: u64,
    /// Its pool ([`slot`]).
    slot: usize,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.slot, self.number, self.at, self.len, self.use_kind, self.frame);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    use_kind: Use,
    len: u64,
) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let slot = slot(kind, true);
    let frame = crate::frame::current();
    let (heap, number, at) = take(device, kind, slot, len, use_kind, frame)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles { heap, number, at, len, kind, use_kind: use_kind as u8, frame, slot, pool })
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools().iter().map(|p| p.heaps.iter().flatten().count() as u64).sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use super::{
        CARD_TILES, HEAP, Kind, SLOTS, SMALL_CARD_HEAP, SPARE_IDLE, card_heap_for, of_card, slot, spare_goes_back,
    };

    #[test]
    fn the_card_s_tiles_are_cut_from_heaps_apart_from_the_frame_s_buffers() {
        assert_eq!(slot(Kind::Card, true), CARD_TILES);
        assert_eq!(slot(Kind::Card, false), Kind::Card as usize);
        assert_ne!(slot(Kind::Card, true), slot(Kind::Card, false));
        // The PC's tiles (none are taken there now) stay with their kind.
        for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
            assert_eq!(slot(kind, true), kind as usize);
            assert_eq!(slot(kind, false), kind as usize);
            assert!(!of_card(kind as usize));
        }
        assert!(of_card(Kind::Card as usize) && of_card(CARD_TILES));
        // Every slot is a pool, none two kinds'.
        assert!(CARD_TILES < SLOTS && CARD_TILES > Kind::Shared as usize);
    }
    use std::time::{Duration, Instant};

    #[test]
    fn a_small_card_cuts_its_buffers_from_smaller_heaps_that_still_take_every_piece() {
        // 6 GB cards (5,920 to 6,141 MiB) and below: heaps of 32 MiB.
        assert_eq!(card_heap_for(5920 << 20, false), SMALL_CARD_HEAP);
        assert_eq!(card_heap_for(crate::texheap::SMALL_CARD, false), SMALL_CARD_HEAP);
        assert_eq!(SMALL_CARD_HEAP, 32 << 20);
        // An 8 GB Radeon too (JJ's RX 6650 XT); not an 8 GB NVIDIA card.
        assert_eq!(card_heap_for(8147 << 20, true), SMALL_CARD_HEAP);
        assert_eq!(card_heap_for(8188 << 20, false), HEAP);
        // Larger cards, and a card not known, as before.
        assert_eq!(card_heap_for(12 << 30, true), HEAP);
        assert_eq!(card_heap_for(0, true), HEAP);
    }

    #[test]
    fn the_card_spare_goes_back_past_the_target_once_empty_long_enough() {
        let t0 = Instant::now();
        let after = |d: Duration| t0 + d;
        // Under the target it is kept, however long it is empty.
        assert!(!spare_goes_back(Some(t0), false, after(Duration::from_secs(600))));
        // Past it, not while it may be the boundary a frame's buffers cross...
        assert!(!spare_goes_back(Some(t0), true, after(SPARE_IDLE - Duration::from_millis(1))));
        // ...but once it has stayed empty that long.
        assert!(spare_goes_back(Some(t0), true, after(SPARE_IDLE)));
        // A heap with a piece taken is not empty: never.
        assert!(!spare_goes_back(None, true, after(Duration::from_secs(600))));
    }

    #[test]
    fn use_and_age_survive_take_and_put_back() {
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(12);
        let t2 = t0 + Duration::from_secs(30);
        let mut h = super::HeapState::new_with_first(32 * MIB, 4 * MIB, super::Use::RtStructure, 100, t0);
        h.take_at(4 * MIB, 28 * MIB, 8 * MIB, super::Use::RtScratch, 150, t1);
        h.take_at(12 * MIB, 20 * MIB, 64 << 10, super::Use::IndirectArgs, 200, t2);
        assert_eq!(h.live.len(), 3);
        assert!(!h.low_occupancy()); // 12.06 MiB / 32 MiB = 37.7 %

        // Releasing the transient 8 MiB scratch keeps the older pieces and their metadata intact.
        let removed = h.put_back(4 * MIB, 8 * MIB).expect("scratch piece was live");
        assert_eq!((removed.use_kind, removed.frame, removed.taken_at), (super::Use::RtScratch as u8, 150, t1));
        assert_eq!(h.live.len(), 2);
        assert!(h.low_occupancy()); // 4.06 MiB / 32 MiB <= 25 %
        let rt = h.live.get(&0).expect("rt_structure survives");
        assert_eq!((rt.use_kind, rt.frame, rt.taken_at), (super::Use::RtStructure as u8, 100, t0));
        let ind = h.live.get(&(12 * MIB)).expect("indirect_args survives");
        assert_eq!((ind.use_kind, ind.frame, ind.taken_at), (super::Use::IndirectArgs as u8, 200, t2));

        // Returning the remaining pieces empties the heap and coalesces the whole 32 MiB hole.
        assert!(h.put_back(0, 4 * MIB).is_some());
        assert!(h.put_back(12 * MIB, 64 << 10).is_some());
        assert!(h.empty());
        assert!(h.live.is_empty());
        assert_eq!(h.free.get(&0), Some(&(32 * MIB)));
    }

    #[test]
    fn heap_report_groups_low_occupancy_card_heaps_and_skips_full_empty_and_pc() {
        const MIB: u64 = 1 << 20;
        let t0 = Instant::now();
        let now = t0 + Duration::from_secs(100);

        // Card heap #0 (low occupancy: 5 MiB / 32 MiB = 15.6%): 4 MiB RtStructure (age 100s) + 1 MiB IndirectArgs (age 40s).
        let mut c0 = super::HeapState::new_with_first(32 * MIB, 4 * MIB, super::Use::RtStructure, 10, t0);
        c0.take_at(4 * MIB, 28 * MIB, 1 * MIB, super::Use::IndirectArgs, 50, t0 + Duration::from_secs(60));
        // Card heap #1 (high occupancy: 16 MiB / 32 MiB = 50%): must NOT appear in low-occupancy pins.
        let c1 = super::HeapState::new_with_first(32 * MIB, 16 * MIB, super::Use::RtScratch, 90, t0 + Duration::from_secs(95));
        // Card heap #2 (empty spare): must NOT appear in low-occupancy pins, counts as 1 empty.
        let mut c2 = super::HeapState::new_with_first(32 * MIB, 1 * MIB, super::Use::RtScratch, 90, t0);
        c2.put_back(0, 1 * MIB);

        // Card tiles heap #0 (low occupancy: 5 MiB / 32 MiB): 4 MiB TilesGeometry (age 20s) + 1 MiB TilesStructures (age 80s).
        let mut t_heap = super::HeapState::new_with_first(32 * MIB, 4 * MIB, super::Use::TilesGeometry, 80, t0 + Duration::from_secs(80));
        t_heap.take_at(4 * MIB, 28 * MIB, 1 * MIB, super::Use::TilesStructures, 20, t0 + Duration::from_secs(20));

        // PC upload heap (low occupancy: 2 MiB / 128 MiB): must appear in pool list, NOT in card <=25% pins.
        let u0 = super::HeapState::new_with_first(128 * MIB, 2 * MIB, super::Use::Upload, 1, t0);

        let report = super::summarize_pools([
            ("card", true, vec![&c0, &c1, &c2]),
            ("card_tiles", true, vec![&t_heap]),
            ("upload", false, vec![&u0]),
        ]);
        assert_eq!(report.low_card_heaps, 2);
        assert_eq!(report.low_card_free_bytes, (27 + 27) * MIB);
        let line = super::format_report(&report, now);
        assert!(line.contains("card=3 (1 empty, 75.0 MB free)"), "got: {line}");
        assert!(line.contains("card_tiles=1 (0 empty, 27.0 MB free)"), "got: {line}");
        assert!(line.contains("upload=1 (0 empty, 126.0 MB free)"), "got: {line}");
        assert!(line.contains("card heaps <=25% used: 2 (54.0 MB free)"), "got: {line}");
        assert!(line.contains("rt_structure 4.00 MB (1 pcs, oldest 100.0s f10)"), "got: {line}");
        assert!(line.contains("tiles_geometry 4.00 MB (1 pcs, oldest 20.0s f80)"), "got: {line}");
        assert!(line.contains("indirect_args 1.00 MB (1 pcs, oldest 40.0s f50)"), "got: {line}");
        assert!(line.contains("tiles_structures 1.00 MB (1 pcs, oldest 80.0s f20)"), "got: {line}");
        assert!(!line.contains("rt_scratch"), "50%-used heap must not be in <=25% pins: {line}");
        assert!(!line.contains("upload 2.00 MB"), "PC upload heap must not be in card <=25% pins: {line}");
    }

    #[test]
    fn heap_report_is_silent_without_card_times() {
        assert_eq!(super::format_if_enabled(false), None);
    }
}
