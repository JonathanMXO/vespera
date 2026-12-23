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
//! **Two upload spares on a small card.** The PC's upload heaps are 64 MiB
//! there, and a burst of textures takes two or three more for a few frames.
//! With one spare they were made and let go over and over: test 64 had 186
//! makings of 50 ms or more (65 ms the median one), a quarter of its long
//! frames. So [`UPLOAD_SPARE`] bytes of empty upload heaps are kept: two such
//! heaps, or the one of 128 MiB as before on the other cards. Short of the
//! PC's memory only one is ([`trim_upload_spares`]).
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::{Condvar, Mutex};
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
fn heap_size(device: &ID3D12Device, kind: Kind, slot: usize, len: u64) -> u64 {
    static PROFILE: std::sync::OnceLock<(u64, bool)> = std::sync::OnceLock::new();
    let &(card, small_native) = PROFILE.get_or_init(|| {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        // SAFETY: plain queries.
        let (dedicated, vendor) = unsafe {
            CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter>(device.GetAdapterLuid()))
                .and_then(|a| a.GetDesc())
                .map_or((0, 0), |d| (d.DedicatedVideoMemory as u64, d.VendorId))
        };
        let size = card_heap_for(dedicated, vendor == 0x1002);
        let compact = size == SMALL_CARD_HEAP && vendor == 0x10de
            && cfg!(target_os = "windows") && !crate::host::on_wine();
        tracing::info!(dedicated_mb = dedicated >> 20, heap_mb = size >> 20, compact,
            "placed buffers: maximum card block and small-host policy");
        (size, compact)
    });
    growth_size(kind, slot, len, card, small_native)
}

// Only at growth, after trying every free range. Reduce the amount pinned
// by small long-lived pieces. Tiles keep their original alignment and size.
// Upload and shared pools see bursts; keep twice the largest legal piece.
fn growth_size(kind: Kind, slot: usize, len: u64, card: u64, small_native: bool) -> u64 {
    if !small_native {
        return if kind == Kind::Card { card } else { HEAP };
    }
    match kind {
        Kind::ReadBack => MOST,
        Kind::Shared | Kind::Upload => 2 * MOST,
        Kind::Card if slot != CARD_TILES && len <= MOST / 4 => MOST / 2,
        Kind::Card => card,
    }
}

#[test]
fn growth_never_strands_a_piece_or_changes_tile_size() {
    for len in (STEP..=MOST).step_by(STEP as usize) {
        for kind in [Kind::Card, Kind::ReadBack, Kind::Shared, Kind::Upload] {
            let slot = kind as usize;
            let bytes = growth_size(kind, slot, len, MOST, true);
            assert!(bytes >= len && bytes.is_multiple_of(STEP));
            assert_eq!(growth_size(kind, slot, len, HEAP, false), HEAP);
            assert_eq!(growth_size(kind, slot, len, MOST, false), if kind == Kind::Card { MOST } else { HEAP });
        }
        assert_eq!(growth_size(Kind::Card, CARD_TILES, len, MOST, true), MOST);
    }
    assert_eq!(growth_size(Kind::Card, 0, STEP, MOST, true), MOST / 2);
    assert_eq!(growth_size(Kind::ReadBack, 0, STEP, MOST, true), MOST);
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

/// Upper bound on how long a `Kind::Upload` take waits for an in-flight heap
/// creation before re-checking once more and returning `None` (so the caller
/// falls back to a committed buffer instead of stalling indefinitely).
const UPLOAD_GROW_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

struct UploadGrowthState {
    creating: bool,
    epoch: u64,
}

/// Coordinates `Kind::Upload` heap growth so at most one thread calls
/// `CreateHeap` at a time while peers wait and re-check for free room before
/// creating another heap. Never locked at the same time as `POOLS`, and never
/// held across `CreateHeap`.
struct UploadGrowth {
    state: Mutex<UploadGrowthState>,
    ready: Condvar,
}

enum UploadGrowTurn<'a> {
    Create(UploadCreatorGuard<'a>),
    Retry,
    TimedOut,
}

struct UploadCreatorGuard<'a> {
    growth: &'a UploadGrowth,
}

impl Drop for UploadCreatorGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.growth.state.lock().unwrap_or_else(|e| e.into_inner());
        st.creating = false;
        st.epoch = st.epoch.wrapping_add(1);
        self.growth.ready.notify_all();
    }
}

impl UploadGrowth {
    const fn new() -> Self {
        Self {
            state: Mutex::new(UploadGrowthState { creating: false, epoch: 0 }),
            ready: Condvar::new(),
        }
    }

    fn acquire_or_wait(&self, deadline: std::time::Instant) -> UploadGrowTurn<'_> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.creating {
            st.creating = true;
            return UploadGrowTurn::Create(UploadCreatorGuard { growth: self });
        }
        let seen = st.epoch;
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            return UploadGrowTurn::TimedOut;
        };
        if remaining.is_zero() {
            return UploadGrowTurn::TimedOut;
        }
        let (st, _) = self
            .ready
            .wait_timeout_while(st, remaining, |s| s.creating && s.epoch == seen)
            .unwrap_or_else(|e| e.into_inner());
        if !st.creating || st.epoch != seen {
            UploadGrowTurn::Retry
        } else {
            UploadGrowTurn::TimedOut
        }
    }
}

static UPLOAD_GROWTH: UploadGrowth = UploadGrowth::new();

enum TakeExisting<T> {
    Found(T),
    Denied,
    NeedGrow,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    Fullest,
    Tight,
    Upload,
    Slack,
}

fn fit_for(kind: Kind, slot: usize, len: u64, grow: bool, size: Option<u64>) -> Fit {
    // Only compact native NVIDIA upload pools grow in 64 MiB blocks.
    if kind == Kind::Upload && len < MOST && size == Some(2 * MOST) {
        Fit::Upload
    } else if !grow || (slot == Kind::Card as usize && size.is_some_and(|n| n <= SMALL_CARD_HEAP)) {
        Fit::Tight
    } else {
        Fit::Fullest
    }
}

// On small cards, preserve wide holes for the next large buffer. Tie
// break by occupancy, then heap number and offset. Never move live data.
fn choose_piece<'a>(
    heaps: impl Iterator<Item = (usize, u64, &'a BTreeMap<u64, u64>)>,
    len: u64,
    fit: Fit,
) -> Option<(usize, u64, u64)> {
    let mut choice = None;
    let mut score = (true, u64::MAX, u64::MAX);
    for (i, free, holes) in heaps {
        if free < len || (!score.0 && score.1 == len && free >= score.2) { continue; }
        for (&at, &n) in holes {
            if n < len { continue; }
            // A 36 MiB hole can give up 4 MiB without losing an arena.
            // A 32 MiB hole cannot. Still allow either if it is all we have.
            let loses_arena = matches!(fit, Fit::Upload | Fit::Slack) && n / MOST != (n - len) / MOST;
            if loses_arena && fit == Fit::Slack { continue; }
            let rank = (loses_arena, if fit == Fit::Fullest { len } else { n }, free);
            if rank < score {
                choice = Some((i, at, n));
                score = rank;
                if score == (false, len, len) { return choice; }
            }
            if fit == Fit::Fullest || n == len { break; }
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
    assert_eq!(choose_piece(pool.into_iter(), 4, Fit::Tight), Some((0, 0, 8)));
    assert_eq!(choose_piece(pool.into_iter(), 2, Fit::Tight), Some((2, 4, 2)));
    assert_eq!(choose_piece(pool[..2].iter().copied(), 2, Fit::Tight), Some((0, 12, 2)));
    assert_eq!(choose_piece(pool[..2].iter().copied(), 2, Fit::Fullest), Some((1, 0, 3)));
    assert_eq!(choose_piece(pool.into_iter(), 9, Fit::Tight), None);
}

#[test]
fn compact_upload_keeps_whole_arena_runs_when_possible() {
    let slot = Kind::Upload as usize;
    let len = MOST / 8;
    let fit = fit_for(Kind::Upload, slot, len, true, Some(2 * MOST));
    assert!(fit == Fit::Upload);
    assert!(fit_for(Kind::Upload, slot, len, true, Some(HEAP)) == Fit::Fullest);
    assert!(fit_for(Kind::Upload, slot, MOST, true, Some(2 * MOST)) == Fit::Fullest);
    assert!(fit_for(Kind::Shared, Kind::Shared as usize, len, true, Some(2 * MOST)) == Fit::Fullest);
    let a = BTreeMap::from([(0, MOST)]);
    let b = BTreeMap::from([(0, MOST + len)]);
    let c = BTreeMap::from([(0, 2 * MOST)]);
    let pool = [(0, MOST, &a), (1, MOST + len, &b), (2, 2 * MOST, &c)];
    assert_eq!(choose_piece(pool.into_iter(), len, fit), Some((1, 0, MOST + len)));
    assert_eq!(choose_piece(pool[..1].iter().copied(), len, fit), Some((0, 0, MOST)));
    assert_eq!(choose_piece(pool.into_iter(), len, Fit::Slack), Some((1, 0, MOST + len)));
    assert_eq!(choose_piece(pool[..1].iter().copied(), len, Fit::Slack), None);
    assert_eq!(choose_piece(pool[2..].iter().copied(), len, Fit::Slack), None);
}

#[allow(clippy::too_many_arguments)]
fn try_take_existing(
    kind: Kind,
    slot: usize,
    len: u64,
    use_kind: Use,
    frame: u64,
    grow: bool,
    slack: bool,
    now: std::time::Instant,
) -> TakeExisting<(ID3D12Heap, usize, u64, bool)> {
    let mut pools = pools();
    let pool = &mut pools[slot];
    // A small contested upload should not split a hole large enough
    // for the next arena when a tighter fit already exists.
    let size = if slot == Kind::Card as usize || (kind == Kind::Upload && len < MOST) {
        pool.heaps.iter().flatten().next().map(|h| h.state.size)
    } else {
        None
    };
    let fit = if slack { Fit::Slack } else { fit_for(kind, slot, len, grow, size) };
    let offers = pool.heaps.iter().enumerate().filter_map(|(i, h)| {
        let h = h.as_ref()?;
        Some((i, h.state.free_bytes, &h.state.free))
    });
    if let Some((i, at, n)) = choose_piece(offers, len, fit)
        && let Some(h) = pool.heaps[i].as_mut()
    {
        h.state.take_at(at, n, len, use_kind, frame, now);
        return TakeExisting::Found((h.heap.clone(), i, at, false));
    }
    if slack || !grow || pool.refused {
        return TakeExisting::Denied;
    }
    TakeExisting::NeedGrow
}

#[track_caller]
fn create_and_install_heap(
    device: &ID3D12Device,
    kind: Kind,
    slot: usize,
    len: u64,
    use_kind: Use,
    frame: u64,
) -> Option<(ID3D12Heap, usize, u64, bool)> {
    let size = heap_size(device, kind, slot, len);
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
    Some((heap, number, 0, true))
}

/// A piece of `len` bytes from this pool. If growth is allowed, make a heap
/// when none has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of 64 or 128 MiB) never holds up the buffers
/// the host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. For `Kind::Upload`, [`UPLOAD_GROWTH`] lets only one
/// creator call `CreateHeap` at a time while peers wait up to
/// [`UPLOAD_GROW_WAIT`] and re-check `POOLS` for room before creating another
/// heap; other kinds keep concurrent growth as before.
#[track_caller]
#[allow(clippy::too_many_arguments)]
fn take(device: &ID3D12Device, kind: Kind, slot: usize, len: u64, use_kind: Use, frame: u64, grow: bool, slack: bool) -> Option<(ID3D12Heap, usize, u64, bool)> {
    let now = std::time::Instant::now();
    match try_take_existing(kind, slot, len, use_kind, frame, grow, slack, now) {
        TakeExisting::Found(hit) => return Some(hit),
        TakeExisting::Denied => return None,
        TakeExisting::NeedGrow => {}
    }
    if kind != Kind::Upload {
        return create_and_install_heap(device, kind, slot, len, use_kind, frame);
    }
    let deadline = now + UPLOAD_GROW_WAIT;
    loop {
        match UPLOAD_GROWTH.acquire_or_wait(deadline) {
            UploadGrowTurn::Create(guard) => {
                // Re-check under POOLS after claiming creation: a just-finished
                // creator or concurrent put_back may already have opened room.
                let out = match try_take_existing(kind, slot, len, use_kind, frame, grow, slack, std::time::Instant::now()) {
                    TakeExisting::Found(hit) => Some(hit),
                    TakeExisting::Denied => None,
                    TakeExisting::NeedGrow => create_and_install_heap(device, kind, slot, len, use_kind, frame),
                };
                drop(guard);
                return out;
            }
            UploadGrowTurn::Retry => match try_take_existing(kind, slot, len, use_kind, frame, grow, slack, std::time::Instant::now()) {
                TakeExisting::Found(hit) => return Some(hit),
                TakeExisting::Denied => return None,
                TakeExisting::NeedGrow => {}
            },
            UploadGrowTurn::TimedOut => {
                return match try_take_existing(kind, slot, len, use_kind, frame, grow, slack, std::time::Instant::now()) {
                    TakeExisting::Found(hit) => Some(hit),
                    TakeExisting::Denied | TakeExisting::NeedGrow => None,
                };
            }
        }
    }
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
        let size = h.state.size;
        let others = || pool.heaps.iter().enumerate()
            .filter(|&(i, _)| i != heap)
            .filter_map(|(_, h)| h.as_ref().filter(|h| h.empty()).map(|h| h.state.size))
            .sum::<u64>();
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty)
            && !stays_empty(slot, size, others(), PC_SHORT.load(Ordering::Relaxed))
        {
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

/// Empty upload heaps kept, in bytes (module comment, "Two upload spares").
const UPLOAD_SPARE: u64 = HEAP;
/// The PC's free memory under which only one is kept: as the parked
/// textures' ring gives its own back (`crate::mips`).
const PC_SHORT_BELOW: u64 = 1 << 30;
/// Whether the PC had less than that at the last look, once a second.
static PC_SHORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a heap of `size` bytes of the pool `slot`, just emptied, stays,
/// with `others` bytes of heaps empty there already: the only one always.
fn stays_empty(slot: usize, size: u64, others: u64, pc_short: bool) -> bool {
    others == 0 || (slot == Kind::Upload as usize && !pc_short && others + size <= UPLOAD_SPARE)
}

/// Once a second, with the PC's memory free (`None`: not told): short of it,
/// the empty upload heaps but one go back.
pub(crate) fn trim_upload_spares(free: Option<u64>) {
    let short = free.is_some_and(|free| free < PC_SHORT_BELOW);
    PC_SHORT.store(short, Ordering::Relaxed);
    if !short {
        return;
    }
    let released: Vec<Heap> = {
        let mut pools = pools();
        let heaps = &mut pools[Kind::Upload as usize].heaps;
        let empty = |h: &Option<Heap>| h.as_ref().is_some_and(Heap::empty);
        let kept = heaps.iter().position(empty);
        heaps.iter_mut().enumerate()
            .filter(|(i, h)| Some(*i) != kept && empty(h))
            .filter_map(|(_, h)| h.take())
            .collect()
    };
    // Dropped outside the lock: the host's release of the heaps.
    for h in released {
        crate::hostmem::heap_of_pieces_gone(crate::hostmem::Place::Pc, h.state.size);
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
    place_buffer(device, kind, pool, use_kind, size, state, flags, true, false)
}

/// A contested upload may reuse space, but must not start an additional
/// 128 MiB heap while other workers are replenishing shared arenas.
#[track_caller]
pub(crate) fn existing_upload(
    device: &ID3D12Device, pool: crate::hostmem::Pool, size: u64, slack: bool,
) -> Option<ID3D12Resource> {
    place_buffer(device, Kind::Upload, pool, Use::Upload, size,
        D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_FLAG_NONE, false, slack)
}

#[track_caller]
#[allow(clippy::too_many_arguments)]
fn place_buffer(
    device: &ID3D12Device, kind: Kind, pool: crate::hostmem::Pool, use_kind: Use,
    size: u64, state: D3D12_RESOURCE_STATES, flags: D3D12_RESOURCE_FLAGS, grow: bool, slack: bool,
) -> Option<ID3D12Resource> {
    let len = size.max(1).next_multiple_of(STEP);
    if len > MOST {
        return None;
    }
    let frame = crate::frame::current();
    let timed = kind == Kind::Upload && size == MOST && crate::cardzones::times();
    let start = timed.then(crate::host::now_us);
    let (heap, number, at, grew) = take(device, kind, kind as usize, len, use_kind, frame, grow, slack)?;
    let taken = start.map(|_| crate::host::now_us());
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
    if let (Some(begin_us), Some(taken_us)) = (start, taken) {
        let end_us = crate::host::now_us();
        if end_us.saturating_sub(begin_us) >= 50_000 {
            tracing::info!(frame, thread = crate::host::thread_id(), begin_us, taken_us, end_us,
                number, at, grew, ok = placed.is_ok(), "slow 32 MiB upload heap acquisition and placement");
        }
    }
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
        if !grow {
            // This private upload has never escaped. Destroy it before
            // releasing our Piece reference, then let the caller fall
            // back to a committed buffer. Balance Piece::release below.
            crate::hostmem::piece(pool, kind.place(), len);
            COUNT[0].fetch_add(1, Ordering::Relaxed);
            drop(buffer);
            drop(unknown);
            return None;
        }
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
    let (heap, number, at, _) = take(device, kind, slot, len, use_kind, frame, true, false)?;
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
    fn a_second_upload_heap_stays_empty_only_on_a_small_card_with_memory_free() {
        use super::{MOST, stays_empty};
        let upload = Kind::Upload as usize;
        let small = 2 * MOST;
        // The only empty heap of any pool stays, short of memory or not.
        for slot in 0..SLOTS {
            assert!(stays_empty(slot, HEAP, 0, true) && stays_empty(slot, small, 0, false));
        }
        // A second one of 64 MiB, not a third, and none with the PC short.
        assert!(stays_empty(upload, small, small, false));
        assert!(!stays_empty(upload, small, 2 * small, false));
        assert!(!stays_empty(upload, small, small, true));
        // Heaps of 128 MiB (the other cards) and the other pools: one, as before.
        assert!(!stays_empty(upload, HEAP, HEAP, false));
        for slot in (0..SLOTS).filter(|&s| s != upload) {
            assert!(!stays_empty(slot, MOST, MOST, false));
        }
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

    struct FakeUploadPool {
        heaps: Vec<Option<super::HeapState>>,
        refused: bool,
    }

    impl FakeUploadPool {
        fn new() -> Self {
            Self { heaps: Vec::new(), refused: false }
        }

        fn try_take(&mut self, len: u64, grow: bool, slack: bool) -> super::TakeExisting<(usize, u64, bool)> {
            let offers = self.heaps.iter().enumerate().filter_map(|(i, h)| {
                let h = h.as_ref()?;
                Some((i, h.free_bytes, &h.free))
            });
            let fit = if slack { super::Fit::Slack } else { super::Fit::Fullest };
            if let Some((i, at, n)) = super::choose_piece(offers, len, fit)
                && let Some(h) = self.heaps[i].as_mut()
            {
                h.take_at(at, n, len, super::Use::Upload, 1, Instant::now());
                return super::TakeExisting::Found((i, at, false));
            }
            if slack || !grow || self.refused {
                return super::TakeExisting::Denied;
            }
            super::TakeExisting::NeedGrow
        }

        fn install(&mut self, heap_size: u64, len: u64) -> (usize, u64, bool) {
            let made = super::HeapState::new_with_first(heap_size, len, super::Use::Upload, 1, Instant::now());
            let number = match self.heaps.iter().position(Option::is_none) {
                Some(i) => {
                    self.heaps[i] = Some(made);
                    i
                }
                None => {
                    self.heaps.push(Some(made));
                    self.heaps.len() - 1
                }
            };
            (number, 0, true)
        }
    }

    fn run_upload_take(
        pool: &std::sync::Mutex<FakeUploadPool>,
        growth: &super::UploadGrowth,
        len: u64,
        grow: bool,
        slack: bool,
        wait_limit: Duration,
        mut create: impl FnMut() -> Option<(usize, u64, bool)>,
    ) -> Option<(usize, u64, bool)> {
        // The guard ends with the call, as in `try_take_existing`: `create` locks the pool too.
        let look = || pool.lock().unwrap().try_take(len, grow, slack);
        let now = Instant::now();
        match look() {
            super::TakeExisting::Found(hit) => return Some(hit),
            super::TakeExisting::Denied => return None,
            super::TakeExisting::NeedGrow => {}
        }
        let deadline = now + wait_limit;
        loop {
            match growth.acquire_or_wait(deadline) {
                super::UploadGrowTurn::Create(guard) => {
                    let out = match look() {
                        super::TakeExisting::Found(hit) => Some(hit),
                        super::TakeExisting::Denied => None,
                        super::TakeExisting::NeedGrow => create(),
                    };
                    drop(guard);
                    return out;
                }
                super::UploadGrowTurn::Retry => match look() {
                    super::TakeExisting::Found(hit) => return Some(hit),
                    super::TakeExisting::Denied => return None,
                    super::TakeExisting::NeedGrow => {}
                },
                super::UploadGrowTurn::TimedOut => {
                    return match look() {
                        super::TakeExisting::Found(hit) => Some(hit),
                        super::TakeExisting::Denied | super::TakeExisting::NeedGrow => None,
                    };
                }
            }
        }
    }

    #[test]
    fn upload_growth_fast_path_never_waits_when_a_hole_exists() {
        use std::sync::{Arc, Mutex};
        let pool = Arc::new(Mutex::new(FakeUploadPool::new()));
        let growth = Arc::new(super::UploadGrowth::new());
        // Pre-populate a 64 MiB heap with 32 MiB already used and 32 MiB free.
        pool.lock().unwrap().install(2 * super::MOST, super::MOST);
        // Hold the creator turn to simulate a stalled CreateHeap in another thread.
        let held = match growth.acquire_or_wait(Instant::now() + Duration::from_secs(1)) {
            super::UploadGrowTurn::Create(g) => g,
            _ => panic!("expected creator turn"),
        };
        let started = Instant::now();
        let hit = run_upload_take(&pool, &growth, super::MOST, true, false, Duration::from_secs(2), || {
            panic!("fast path with existing hole must not create a heap")
        });
        assert_eq!(hit, Some((0, super::MOST, false)));
        assert!(started.elapsed() < Duration::from_millis(200));
        drop(held);
    }

    #[test]
    fn upload_growth_two_waiters_share_one_64_mib_heap() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier, Mutex};
        let pool = Arc::new(Mutex::new(FakeUploadPool::new()));
        let growth = Arc::new(super::UploadGrowth::new());
        let creates = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(2));

        let mut handles = Vec::new();
        for _ in 0..2 {
            let (pool, growth, creates, start) = (Arc::clone(&pool), Arc::clone(&growth), Arc::clone(&creates), Arc::clone(&start));
            handles.push(std::thread::spawn(move || {
                start.wait();
                run_upload_take(&pool, &growth, super::MOST, true, false, Duration::from_secs(2), || {
                    creates.fetch_add(1, Ordering::SeqCst);
                    // Simulate driver latency with no pool lock held.
                    std::thread::sleep(Duration::from_millis(25));
                    Some(pool.lock().unwrap().install(2 * super::MOST, super::MOST))
                })
            }));
        }
        let mut results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap().unwrap()).collect();
        results.sort();
        assert_eq!(creates.load(Ordering::SeqCst), 1);
        assert_eq!(results, vec![(0, 0, true), (0, super::MOST, false)]);
        let p = pool.lock().unwrap();
        assert_eq!(p.heaps.len(), 1);
        assert_eq!(p.heaps[0].as_ref().unwrap().free_bytes, 0);
    }

    #[test]
    fn upload_growth_four_waiters_exceeding_one_heap_create_two_heaps_serially() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier, Mutex};
        let pool = Arc::new(Mutex::new(FakeUploadPool::new()));
        let growth = Arc::new(super::UploadGrowth::new());
        let creates = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(4));

        let mut handles = Vec::new();
        for _ in 0..4 {
            let (pool, growth, creates, in_flight, max_in_flight, start) = (
                Arc::clone(&pool),
                Arc::clone(&growth),
                Arc::clone(&creates),
                Arc::clone(&in_flight),
                Arc::clone(&max_in_flight),
                Arc::clone(&start),
            );
            handles.push(std::thread::spawn(move || {
                start.wait();
                run_upload_take(&pool, &growth, super::MOST, true, false, Duration::from_secs(2), || {
                    let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    max_in_flight.fetch_max(cur, Ordering::SeqCst);
                    creates.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    let out = pool.lock().unwrap().install(2 * super::MOST, super::MOST);
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    Some(out)
                })
            }));
        }
        let mut results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap().unwrap()).collect();
        results.sort();
        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
        assert_eq!(creates.load(Ordering::SeqCst), 2);
        assert_eq!(
            results,
            vec![(0, 0, true), (0, super::MOST, false), (1, 0, true), (1, super::MOST, false)]
        );
    }

    #[test]
    fn upload_growth_failure_marks_refused_and_stops_waiters() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier, Mutex};
        let pool = Arc::new(Mutex::new(FakeUploadPool::new()));
        let growth = Arc::new(super::UploadGrowth::new());
        let creates = Arc::new(AtomicUsize::new(0));
        let start = Arc::new(Barrier::new(2));

        let mut handles = Vec::new();
        for _ in 0..2 {
            let (pool, growth, creates, start) = (Arc::clone(&pool), Arc::clone(&growth), Arc::clone(&creates), Arc::clone(&start));
            handles.push(std::thread::spawn(move || {
                start.wait();
                run_upload_take(&pool, &growth, super::MOST, true, false, Duration::from_secs(2), || {
                    creates.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    pool.lock().unwrap().refused = true;
                    None
                })
            }));
        }
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(results, vec![None, None]);
        assert_eq!(creates.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn upload_growth_panic_in_creator_releases_turn_so_waiter_recovers() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Barrier, Mutex};
        let pool = Arc::new(Mutex::new(FakeUploadPool::new()));
        let growth = Arc::new(super::UploadGrowth::new());
        let entered = Arc::new(Barrier::new(2));
        let panicked_once = Arc::new(AtomicBool::new(false));

        let (p1, g1, e1, fl1) = (Arc::clone(&pool), Arc::clone(&growth), Arc::clone(&entered), Arc::clone(&panicked_once));
        let creator = std::thread::spawn(move || {
            run_upload_take(&p1, &g1, super::MOST, true, false, Duration::from_secs(2), || {
                e1.wait();
                std::thread::sleep(Duration::from_millis(15));
                fl1.store(true, Ordering::SeqCst);
                panic!("simulated creator panic");
            })
        });

        // Wait until the first thread holds the creator turn, then enter as waiter.
        entered.wait();
        let waiter_out = run_upload_take(&pool, &growth, super::MOST, true, false, Duration::from_secs(2), || {
            Some(pool.lock().unwrap().install(2 * super::MOST, super::MOST))
        });
        assert!(creator.join().is_err());
        assert!(panicked_once.load(Ordering::SeqCst));
        assert_eq!(waiter_out, Some((0, 0, true)));
    }

    #[test]
    fn upload_growth_bounded_wait_exits_safely_on_timeout() {
        use std::sync::Mutex;
        let pool = Mutex::new(FakeUploadPool::new());
        let growth = super::UploadGrowth::new();
        let held = match growth.acquire_or_wait(Instant::now() + Duration::from_secs(1)) {
            super::UploadGrowTurn::Create(g) => g,
            _ => panic!("expected creator turn"),
        };
        let started = Instant::now();
        let out = run_upload_take(&pool, &growth, super::MOST, true, false, Duration::from_millis(40), || {
            panic!("timed-out waiter must not create a heap")
        });
        assert_eq!(out, None);
        assert!(started.elapsed() >= Duration::from_millis(15));
        assert!(started.elapsed() < Duration::from_millis(500));
        drop(held);
    }

    #[test]
    fn upload_growth_double_check_skips_create_if_room_opens_before_turn() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;
        let pool = Mutex::new(FakeUploadPool::new());
        let growth = super::UploadGrowth::new();
        let creates = AtomicUsize::new(0);
        // Hold the turn briefly while simulating a hole being freed into pool.
        let held = match growth.acquire_or_wait(Instant::now() + Duration::from_secs(1)) {
            super::UploadGrowTurn::Create(g) => g,
            _ => panic!("expected creator turn"),
        };
        pool.lock().unwrap().install(2 * super::MOST, super::MOST);
        drop(held);
        // Fast path would immediately hit; instead exercise the post-turn double-check directly.
        let turn = growth.acquire_or_wait(Instant::now() + Duration::from_secs(1));
        let super::UploadGrowTurn::Create(guard) = turn else { panic!("expected creator turn") };
        let hit = match pool.lock().unwrap().try_take(super::MOST, true, false) {
            super::TakeExisting::Found(h) => Some(h),
            super::TakeExisting::Denied => None,
            super::TakeExisting::NeedGrow => {
                creates.fetch_add(1, Ordering::SeqCst);
                None
            }
        };
        drop(guard);
        assert_eq!(hit, Some((0, super::MOST, false)));
        assert_eq!(creates.load(Ordering::SeqCst), 0);
    }
}
