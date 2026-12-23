//! Buffers whose card memory follows their use: ray tracing's structure memory and positions'
//! pool (`crate::rt`) and the buffers of streamed geometry's pieces (`crate::pieces`), named by
//! addresses that must not change but used in a part of their size.
//!
//! A [`Sparse`] is a D3D12 reserved buffer (`CreateReservedResource`): its address range is its
//! whole size, and card memory is mapped into it chunk by chunk, a chunk a whole number of
//! 64 KiB tiles (`ID3D12CommandQueue::UpdateTileMappings`, whose ranges count "in tiles (not
//! bytes)"; a reserved resource may "have tiles from multiple heaps"). The memory of a chunk is
//! a piece of a heap of `crate::heaps` (kind `Card`, [`crate::heaps::Tiles`]), counted in the
//! memory account (`crate::hostmem`, the pool of the buffer's [`Class`]) while the chunk holds
//! it and back in the heaps when it does not. A buffer's layout is row-major, reserved or not, so its bytes
//! are where a whole buffer's are.
//!
//! Reserved resources need tiled resources tier 1 (`D3D12_FEATURE_D3D12_OPTIONS`); below it
//! they "cannot be used, not even for buffers". There, or where the creation fails,
//! [`Sparse::new`] makes nothing and the caller makes the buffer whole.
//!
//! "Mappings start off all NULL when a resource is initially created", and on tier 1 "GPU
//! reads or writes to NULL mappings are undefined": nothing may touch a chunk that is not
//! mapped. So what uses bytes of a buffer holds a [`Span`] of them ([`Sparse::span`]): each
//! chunk it touches counts one more user, and a chunk with no memory takes its piece then, at
//! the call, so that a want of heap memory is known where the work can still be refused. The
//! span's drop counts the users down. A chunk is unmapped (no memory), taken (its piece, the
//! mapping not yet on a queue) or mapped. A taken chunk whose users go to none gives its piece
//! back at once: nothing on a queue maps it. A mapped chunk with no user for [`IDLE_US`] is
//! unmapped: a structure freed and another built in its place a frame later costs no queue
//! operation.
//!
//! Acceleration structures (the ray-tracing specification, "Acceleration structure memory
//! restrictions"): "if a tile is ever mapped into an ASB and a non-ASB simultaneously ... this
//! is an error", so a piece is in one buffer at a time: it goes back to the heaps only after
//! its mapping to NULL has run ([`send`]), and a buffer that ends maps its chunks to NULL
//! before its pieces go. "Mapping a tile into or out of an acceleration structure invalidates
//! that tile's contents": a chunk is mapped before the first build into it, and unmapped only
//! with no user, so with no structure that lies in it.
//!
//! The queue operations ([`send`], from `Host::submit` beside the layer's other sends, ahead of
//! the submission's lists and under the submission lock): every taken chunk is mapped, on the
//! graphics queue, the send marked so that every compute submission from here on goes behind
//! it; every chunk to be unmapped is mapped to NULL there, behind every compute flight in the
//! air, and its piece goes back once the submission has finished (`crate::host::retire`). All
//! of a buffer's mappings go to the one queue, so they run in the order they were decided. A
//! span taken while a list is recorded has its chunks mapped at the start of the next
//! submission, whichever it is, ahead of that submission's lists; the list is submitted then or
//! later, behind the mapping in the graphics queue's order or by the compute queue's wait for
//! the sends.
//!
//! The pieces' buffers ([`Class::Geometry`]) are written from the copy queue (a piece's bytes
//! going up, `Host::pieces_send`), which nothing above orders against the graphics queue. So
//! every send that maps a chunk of theirs is followed by a signal of a fence of its own on the
//! graphics queue (`Host::geometry_tiles_sent`), and the copy queue waits for it before the
//! copies of that submission or any later one (`Host::copies_behind_tiles`): a copy into a
//! piece runs with the piece's chunks mapped. An unmapping needs no such wait: a chunk is
//! unmapped only when no piece holds it, and one a piece takes after that is mapped anew, behind
//! the unmapping on the same queue. A copy queued for a piece released since
//! may run with its chunk unmapped, and is dropped there: such a buffer is reserved only from
//! tier 2, where "writes to NULL mappings are discarded" and reads of them give zeros (a read
//! rounded up past a piece's end may reach a chunk with no memory).
//!
//! Lock order: [`SPARSE`] is taken under any of `crate::rt`'s locks (a span dropped with a
//! structure's record, a range of the positions' pool, what a top level holds or what a heap
//! slot shows, under the lock of what held it) and under `crate::pieces`' state (a piece's
//! span taken and dropped), never before one; under it only the heaps'
//! lock is taken (a chunk's piece taken or given back), and under that the list of what was
//! made (`crate::made`, a new heap). The submission lock is held around
//! [`send`] and never taken under [`SPARSE`]; nothing is retired under it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// D3D12's tile.
pub(crate) const TILE: u64 = D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES as u64;

/// How long a mapped chunk stands with no user before it is unmapped, in microseconds.
const IDLE_US: u64 = 2_000_000;

/// What a buffer is for, for the counts.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// The positions' pool.
    Positions = 0,
    /// The title's structure memory.
    Structures = 1,
    /// The buffers of streamed geometry's pieces.
    Geometry = 2,
}

/// How many [`Class`]es there are.
const CLASSES: usize = 3;

impl Class {
    /// The pool of the memory account its chunks' memory is counted in.
    fn pool(self) -> crate::hostmem::Pool {
        match self {
            Class::Positions | Class::Structures => crate::hostmem::Pool::RayTracing,
            Class::Geometry => crate::hostmem::Pool::Geometry,
        }
    }

    fn heap_use(self) -> crate::heaps::Use {
        match self {
            Class::Positions => crate::heaps::Use::TilesPositions,
            Class::Structures => crate::heaps::Use::TilesStructures,
            Class::Geometry => crate::heaps::Use::TilesGeometry,
        }
    }

    /// The least tiled resources tier a buffer of it is reserved at: where nothing touches a
    /// chunk that is not mapped, the first; where a read or a late write may (module comment,
    /// the pieces' buffers), the second.
    fn tier(self) -> i32 {
        match self {
            Class::Positions | Class::Structures => D3D12_TILED_RESOURCES_TIER_1.0,
            Class::Geometry => D3D12_TILED_RESOURCES_TIER_2.0,
        }
    }
}

/// A reserved buffer, mapped where it is used. Its memory is let go when the last holder drops
/// it: the owner and every [`Span`] of it.
pub(crate) struct Sparse {
    id: u64,
    resource: ID3D12Resource,
    width: u64,
    /// A chunk's bytes: whole tiles.
    chunk: u64,
    class: Class,
    /// Per chunk, the frame something last reached it ([`Sparse::stamps`];
    /// the pieces' buffers, for [`moves`]).
    stamps: Arc<[AtomicU32]>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Sparse {}
// SAFETY: as above.
unsafe impl Sync for Sparse {}

/// Chunks `first` to `last` of a [`Sparse`] in use: mapped from the next submission on, and not
/// unmapped while the span is held.
pub(crate) struct Span {
    sparse: Arc<Sparse>,
    first: u32,
    last: u32,
}

/// A chunk with memory: its users, its piece, whether its mapping was sent, and since when it
/// has had no user (the time its last user went, in [`crate::host::now_us`]'s microseconds).
struct Chunk {
    users: u32,
    tiles: crate::heaps::Tiles,
    mapped: bool,
    idle_at: Option<u64>,
    /// Its memory is in the PC's memory ([`moves`]).
    pc: bool,
}

/// A buffer alive, by its id: its chunks with memory, by index. `dead`: its owner and spans are
/// gone; its mapped chunks are mapped to NULL at the next [`send`], then it goes.
struct Entry {
    resource: ID3D12Resource,
    chunk: u64,
    width: u64,
    class: Class,
    chunks: BTreeMap<u32, Chunk>,
    dead: bool,
    stamps: Arc<[AtomicU32]>,
}

/// The buffers alive and the work for the next [`send`]: chunks taken (to be mapped), chunks
/// whose last user went (by that time, oldest first; one used again since is passed over), and
/// buffers ended with chunks mapped.
struct Registry {
    buffers: BTreeMap<u64, Entry>,
    next: u64,
    to_map: BTreeSet<(u64, u32)>,
    idle: VecDeque<(u64, u64, u32)>,
    dead: Vec<u64>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Registry {}

static SPARSE: Mutex<Registry> =
    Mutex::new(Registry { buffers: BTreeMap::new(), next: 0, to_map: BTreeSet::new(), idle: VecDeque::new(), dead: Vec::new() });

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    SPARSE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether [`send`] has work: set under [`SPARSE`]'s lock, read without it.
static PENDING: AtomicBool = AtomicBool::new(false);

/// The device's tiled resources tier, asked once (-1: not yet).
static TIER: AtomicI32 = AtomicI32::new(-1);

/// Per [`Class`]: reserved buffers alive, their bytes, bytes of chunks with memory, chunks
/// mapped; buffers made whole in place of reserved ones and spans refused for want of heap
/// memory, since the start; chunks mapped and unmapped since the last report.
static BUFFERS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static RESERVED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static HELD: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPPED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static WHOLE: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static REFUSED: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static MAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];
static UNMAPS: [AtomicU64; CLASSES] = [const { AtomicU64::new(0) }; CLASSES];

/// The device's tiled resources tier (0 where it is not known).
pub(crate) fn tier(device: &ID3D12Device) -> i32 {
    let known = TIER.load(Ordering::Relaxed);
    if known >= 0 {
        return known;
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut options).cast(), size_of_val(&options) as u32)
    };
    let mut tier = if asked.is_ok() { options.TiledResourcesTier.0 } else { 0 };
    // `LARP_RT_WHOLE`: the buffers are made whole whatever the device has, for a frame
    // capture: a replay builds the structures again in buffers it maps itself, and one of a
    // capture with reserved buffers stopped the card in a structure build (NVIDIA Nsight
    // Graphics 2026.4 under Proton; whether the mappings are why is not shown).
    // `LARP_WINE_NO_SPARSE` (on by default under Wine; `=0` turns it off): no reserved
    // buffers. A session on an RTX 5070 Ti (driver 620.73, Proton + vkd3d) ended with the
    // whole PC down, the kernel saying `intermapRegisterDmaMapping: Failed to insert new
    // mapping node` and `gpu_vaspace.c:1846/4155` asserts: the GPU virtual address space
    // map/unmap paths that vkd3d's sparse binding (UpdateTileMappings -> vkQueueBindSparse)
    // drives at every chunk map/unmap. Whole buffers take no such path.
    let no_sparse = match std::env::var("LARP_WINE_NO_SPARSE") {
        Ok(v) => v != "0",
        Err(_) => crate::host::on_wine(),
    };
    if tier >= D3D12_TILED_RESOURCES_TIER_1.0 && no_sparse {
        tracing::warn!(
            tier,
            "LARP_WINE_NO_SPARSE: no reserved buffers (NVIDIA GPU VA mapping crash under Wine); ray tracing's \
             structure memory, positions' pool and streamed geometry's buffers are made whole (LARP_WINE_NO_SPARSE=0 to undo)"
        );
        tier = 0;
        TIER.store(tier, Ordering::Relaxed);
        return tier;
    }
    if tier >= D3D12_TILED_RESOURCES_TIER_1.0 && larp_core::switch::on("LARP_RT_WHOLE") {
        tracing::info!(
            tier,
            "LARP_RT_WHOLE: ray tracing's structure memory and positions' pool are made whole although the host \
             device has tiled resources"
        );
        tier = 0;
        TIER.store(tier, Ordering::Relaxed);
        return tier;
    }
    TIER.store(tier, Ordering::Relaxed);
    if tier < D3D12_TILED_RESOURCES_TIER_1.0 {
        tracing::warn!(
            tier,
            "no tiled resources on the host device: ray tracing's structure memory and positions' pool and the buffers of \
             streamed geometry are made whole"
        );
    } else {
        tracing::info!(
            tier,
            "tiled resources on the host device: ray tracing's structure memory and positions' pool are reserved buffers, \
             mapped where they are used; the buffers of streamed geometry too from tier 2"
        );
    }
    tier
}

/// A buffer of `class` was made whole where a reserved one was asked for (counted).
pub(crate) fn whole(class: Class) {
    WHOLE[class as usize].fetch_add(1, Ordering::Relaxed);
}

/// Round a non-empty byte width up to whole chunks without overflowing.
fn round_up_to_chunk(size: u64, chunk: u64) -> Option<u64> {
    if chunk == 0 {
        return None;
    }
    let size = size.max(1);
    let remainder = size % chunk;
    if remainder == 0 {
        Some(size)
    } else {
        size.checked_add(chunk - remainder)
    }
}

/// The inclusive chunk range touched by a byte span, clamped to the buffer.
fn span_chunks(width: u64, chunk: u64, at: u64, len: u64) -> Option<(u32, u32)> {
    if chunk == 0 || at >= width {
        return None;
    }
    // A zero-length use still holds the byte at `at`. Saturation makes an
    // oversized range cover the remaining buffer instead of wrapping back
    // to an earlier chunk.
    let end = at.saturating_add(len.max(1)).min(width);
    Some(((at / chunk) as u32, ((end - 1) / chunk) as u32))
}

impl Sparse {
    /// A reserved buffer of `size` bytes (on `chunk`, whole tiles) starting in `state`, with
    /// unordered access, nothing mapped. `None` below the tiled resources tier its class needs
    /// ([`Class::tier`]) or where it cannot be made (said once): the caller makes the buffer
    /// whole.
    pub(crate) fn new(size: u64, chunk: u64, state: D3D12_RESOURCE_STATES, class: Class) -> Option<Arc<Sparse>> {
        let host = crate::host::host()?;
        if tier(&host.device) < class.tier() || chunk == 0 || !chunk.is_multiple_of(TILE) {
            return None;
        }
        let width = round_up_to_chunk(size, chunk)?;
        if width / chunk > u64::from(u32::MAX) {
            return None;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: width,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a buffer.
        let r = unsafe { host.device.CreateReservedResource(&desc, state, None, &mut made) };
        let Some(resource) = r.as_ref().ok().and(made) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(error = ?r.err(), size, "a reserved buffer could not be made: made whole instead (said once)");
            });
            return None;
        };
        let frame = crate::frame::current() as u32;
        let stamps: Arc<[AtomicU32]> = (0..width / chunk).map(|_| AtomicU32::new(frame)).collect();
        let id = {
            let mut r = registry();
            let id = r.next;
            r.next += 1;
            r.buffers.insert(
                id,
                Entry {
                    resource: resource.clone(),
                    chunk,
                    width,
                    class,
                    chunks: BTreeMap::new(),
                    dead: false,
                    stamps: stamps.clone(),
                },
            );
            id
        };
        BUFFERS[class as usize].fetch_add(1, Ordering::Relaxed);
        RESERVED[class as usize].fetch_add(width, Ordering::Relaxed);
        Some(Arc::new(Sparse { id, resource, width, chunk, class, stamps }))
    }

    /// Per chunk, the frame it was last reached: a bind of a piece in it
    /// stamps it (`crate::pieces::answer`), as does a span taken.
    pub(crate) fn stamps(&self) -> &Arc<[AtomicU32]> {
        &self.stamps
    }

    /// The buffer (its width the size asked for, on its chunk).
    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// A span of the `len` bytes at `at` (from its start): every chunk they touch counts a user
    /// more, and one with no memory takes a piece of a heap now. `None` (counted, said once)
    /// where a piece cannot be had: nothing is taken. `None` too for bytes past its end (not
    /// reached: its users' ranges lie in it).
    pub(crate) fn span(self: &Arc<Self>, at: u64, len: u64) -> Option<Span> {
        let (first, last) = span_chunks(self.width, self.chunk, at, len)?;
        let host = crate::host::host()?;
        let mut r = registry();
        let Registry { buffers, to_map, .. } = &mut *r;
        let entry = buffers.get_mut(&self.id)?;
        let frame = crate::frame::current() as u32;
        for c in first..=last {
            if let Some(stamp) = self.stamps.get(c as usize) {
                stamp.store(frame, Ordering::Relaxed);
            }
            if let Some(k) = entry.chunks.get_mut(&c) {
                k.users += 1;
                k.idle_at = None;
                continue;
            }
            match crate::heaps::tiles(&host.device, crate::heaps::Kind::Card, self.class.pool(), self.class.heap_use(), self.chunk) {
                Some(tiles) => {
                    entry.chunks.insert(c, Chunk { users: 1, tiles, mapped: false, idle_at: None, pc: false });
                    to_map.insert((self.id, c));
                    HELD[self.class as usize].fetch_add(self.chunk, Ordering::Relaxed);
                }
                None => {
                    if c > first {
                        release(&mut r, self.id, first, c - 1);
                    }
                    REFUSED[self.class as usize].fetch_add(1, Ordering::Relaxed);
                    static SAID: std::sync::Once = std::sync::Once::new();
                    SAID.call_once(|| {
                        tracing::warn!(
                            bytes = self.chunk,
                            "no heap memory for a chunk of a reserved buffer: what would use it is refused (said once, \
                             counted)"
                        );
                    });
                    return None;
                }
            }
        }
        if !r.to_map.is_empty() {
            PENDING.store(true, Ordering::Release);
        }
        Some(Span { sparse: self.clone(), first, last })
    }
}

impl Drop for Sparse {
    /// Its chunks that are not mapped give their pieces back now; those mapped are mapped to
    /// NULL at the next [`send`], and the buffer goes then. (No span of it is left: each holds
    /// it.)
    fn drop(&mut self) {
        let ended = {
            let mut r = registry();
            let Some(entry) = r.buffers.get_mut(&self.id) else { return };
            let before = entry.chunks.len() as u64;
            entry.chunks.retain(|_, k| k.mapped);
            let freed = before - entry.chunks.len() as u64;
            HELD[self.class as usize].fetch_sub(freed * self.chunk, Ordering::Relaxed);
            if entry.chunks.is_empty() {
                RESERVED[self.class as usize].fetch_sub(self.width, Ordering::Relaxed);
                BUFFERS[self.class as usize].fetch_sub(1, Ordering::Relaxed);
                r.buffers.remove(&self.id).map(|e| e.resource)
            } else {
                entry.dead = true;
                r.dead.push(self.id);
                PENDING.store(true, Ordering::Release);
                None
            }
        };
        // (a submission running now may have used it)
        if let Some(resource) = ended {
            crate::host::retire(resource);
        }
    }
}

impl Span {
    /// Its chunks: the buffer's id, the first and the last.
    pub(crate) fn chunks(&self) -> (u64, u32, u32) {
        (self.sparse.id, self.first, self.last)
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        release(&mut registry(), self.sparse.id, self.first, self.last);
    }
}

/// Chunks `first` to `last` of buffer `id` count a user less (under [`SPARSE`]'s lock). One
/// left with none gives its piece back if it is not mapped (nothing on a queue maps it), else
/// stands idle from now.
fn release(r: &mut Registry, id: u64, first: u32, last: u32) {
    let Registry { buffers, to_map, idle, .. } = r;
    let Some(entry) = buffers.get_mut(&id) else { return };
    let now = crate::host::now_us();
    for c in first..=last {
        let Some(k) = entry.chunks.get_mut(&c) else { continue };
        k.users = k.users.saturating_sub(1);
        if k.users > 0 {
            continue;
        }
        if k.mapped {
            k.idle_at = Some(now);
            idle.push_back((now, id, c));
            PENDING.store(true, Ordering::Release);
        } else {
            entry.chunks.remove(&c);
            to_map.remove(&(id, c));
            HELD[entry.class as usize].fetch_sub(entry.chunk, Ordering::Relaxed);
        }
    }
}

/// A mapping to send: tiles of `resource` from `tile`, `tiles` of them, to a heap's tiles from
/// the second of `heap`, or to NULL.
pub(crate) struct Op {
    pub(crate) resource: ID3D12Resource,
    pub(crate) tile: u32,
    pub(crate) tiles: u32,
    pub(crate) heap: Option<(ID3D12Heap, u32)>,
}

/// The buffers' queue operations, ahead of the lists of the submission being prepared
/// (`Host::submit`, under the submission lock): every taken chunk mapped; every chunk idle for
/// [`IDLE_US`], and every mapped chunk of a buffer that ended, mapped to NULL, its piece going
/// back once this submission has finished (and an ended buffer with it).
pub(crate) fn send(host: &crate::host::Host) {
    // Moves between the card and the PC's memory ([`plan_moves`]): looked
    // at every [`MOVE_EVERY`] frames, with the card over its target or
    // something in the PC's memory to bring back.
    let frame = crate::frame::current();
    let moving = (geometry_ram_most() > 0 && frame >= NEXT_LOOK.load(Ordering::Relaxed)).then(|| {
        NEXT_LOOK.store(frame + MOVE_EVERY, Ordering::Relaxed);
        crate::cardmem::figures().is_some_and(|f| f.used > f.target())
    });
    let moving = moving.filter(|&over| over || PC_BYTES.load(Ordering::Relaxed) > 0);
    if !PENDING.load(Ordering::Acquire) && moving.is_none() {
        return;
    }
    let mut moved: Option<Moved> = None;
    let now = crate::host::now_us();
    let (mut maps, mut unmaps) = (Vec::new(), Vec::new());
    // Whether a chunk of the pieces' buffers is among those mapped (module comment).
    let mut geometry = false;
    let mut back: Vec<crate::heaps::Tiles> = Vec::new();
    let mut ended: Vec<ID3D12Resource> = Vec::new();
    {
        let mut r = registry();
        let Registry { buffers, to_map, idle, dead, .. } = &mut *r;
        for (id, c) in std::mem::take(to_map) {
            let Some(e) = buffers.get_mut(&id) else { continue };
            let Some(k) = e.chunks.get_mut(&c) else { continue };
            if k.mapped {
                continue;
            }
            k.mapped = true;
            geometry |= e.class == Class::Geometry;
            let tiles = (e.chunk / TILE) as u32;
            maps.push(Op {
                resource: e.resource.clone(),
                tile: c * tiles,
                tiles,
                heap: Some((k.tiles.heap().clone(), (k.tiles.at() / TILE) as u32)),
            });
            MAPPED[e.class as usize].fetch_add(1, Ordering::Relaxed);
            MAPS[e.class as usize].fetch_add(1, Ordering::Relaxed);
        }
        while let Some(&(at, id, c)) = idle.front() {
            if at + IDLE_US > now {
                break;
            }
            idle.pop_front();
            let Some(e) = buffers.get_mut(&id).filter(|e| !e.dead) else { continue };
            if !e.chunks.get(&c).is_some_and(|k| k.mapped && k.users == 0 && k.idle_at == Some(at)) {
                continue;
            }
            let Some(k) = e.chunks.remove(&c) else { continue };
            let tiles = (e.chunk / TILE) as u32;
            unmaps.push(Op { resource: e.resource.clone(), tile: c * tiles, tiles, heap: None });
            if k.pc {
                left_pc(e.chunk);
            }
            back.push(k.tiles);
            let class = e.class as usize;
            MAPPED[class].fetch_sub(1, Ordering::Relaxed);
            UNMAPS[class].fetch_add(1, Ordering::Relaxed);
            HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
        }
        for id in std::mem::take(dead) {
            let Some(e) = buffers.remove(&id) else { continue };
            let (tiles, class) = ((e.chunk / TILE) as u32, e.class as usize);
            for (c, k) in e.chunks {
                unmaps.push(Op { resource: e.resource.clone(), tile: c * tiles, tiles, heap: None });
                if k.pc {
                    left_pc(e.chunk);
                }
                back.push(k.tiles);
                MAPPED[class].fetch_sub(1, Ordering::Relaxed);
                UNMAPS[class].fetch_add(1, Ordering::Relaxed);
                HELD[class].fetch_sub(e.chunk, Ordering::Relaxed);
            }
            RESERVED[class].fetch_sub(e.width, Ordering::Relaxed);
            BUFFERS[class].fetch_sub(1, Ordering::Relaxed);
            ended.push(e.resource);
        }
        if let Some(over) = moving {
            moved = plan_moves(&host.device, buffers, over, &mut back);
        }
        PENDING.store(!to_map.is_empty() || !idle.is_empty() || !dead.is_empty(), Ordering::Release);
    }
    if !unmaps.is_empty() {
        host.tiles_send(true, |queue| update(queue, &mut unmaps));
    }
    if let Some(mut m) = moved {
        // Behind every compute flight; the copies, then the chunks mapped to
        // their new memory, on the graphics queue in that order; every
        // compute submission from here on behind them, and the copy queue
        // behind the mappings' fence (below), as a mapping's.
        host.tiles_send(true, |queue| {
            if let Ok(list) = m.list.cast::<ID3D12CommandList>() {
                // SAFETY: a closed list of ours over live buffers.
                unsafe { queue.ExecuteCommandLists(&[Some(list)]) };
            }
            update(queue, &mut m.remaps);
        });
        host.tiles_send(false, |_| {});
        geometry = true;
        crate::host::retire((m.list, m.allocator, m.into));
    }
    if !maps.is_empty() {
        host.tiles_send(false, |queue| update(queue, &mut maps));
    }
    if geometry {
        host.geometry_tiles_sent();
    }
    // The buffers before their pieces: no buffer left maps a piece given back.
    if !back.is_empty() || !ended.is_empty() {
        crate::host::retire((ended, back));
    }
}

/// Frames between two looks for chunks of the pieces' buffers to move.
const MOVE_EVERY: u64 = 4;
/// Frames a chunk of the pieces' buffers stands unreached (no bind of a piece in it, no piece
/// made in it) before its memory may move to the PC's: some 30 s at 20 frames a second.
const COLD_FRAMES: u32 = 600;
/// A chunk in the PC's memory reached within these frames goes back to the card.
const HOT_FRAMES: u32 = 8;
/// Chunks moved at most at one look, each way (4 MB each: under a millisecond of copying).
const MOVES_A_LOOK: usize = 2;
/// The ceiling of the pieces' memory in the PC's with no `LARP_GEOMETRY_RAM_MB`.
const GEOMETRY_RAM_MB: u64 = 768;

/// The frame of the next look ([`MOVE_EVERY`]).
static NEXT_LOOK: AtomicU64 = AtomicU64::new(0);
/// The pieces' memory in the PC's now, and chunks moved there and back since the last line.
static PC_BYTES: AtomicU64 = AtomicU64::new(0);
static TO_PC: AtomicU64 = AtomicU64::new(0);
static TO_CARD: AtomicU64 = AtomicU64::new(0);

/// The ceiling of the pieces' memory in the PC's: `LARP_GEOMETRY_RAM_MB` (`0`: none moves),
/// else [`GEOMETRY_RAM_MB`]; read once.
fn geometry_ram_most() -> u64 {
    static MOST: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| {
        let mb = geometry_ram_mb(std::env::var("LARP_GEOMETRY_RAM_MB").ok().as_deref());
        tracing::info!(
            ceiling_mb = mb,
            cold_frames = COLD_FRAMES,
            "pieces: chunks of streamed geometry unreached for this many frames move to the PC's memory while the card \
             is over its target, up to this (LARP_GEOMETRY_RAM_MB, 0 moves none), and back when reached"
        );
        mb << 20
    })
}

fn geometry_ram_mb(value: Option<&str>) -> u64 {
    match value.map(str::trim) {
        Some(v) => v.parse().unwrap_or(GEOMETRY_RAM_MB),
        None => GEOMETRY_RAM_MB,
    }
}

/// A chunk of `bytes` in the PC's memory left it (moved back, unmapped, or its buffer ended).
fn left_pc(bytes: u64) {
    let _ = PC_BYTES.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| Some(b.saturating_sub(bytes)));
}

/// The window's counts: chunks moved to the PC's memory and back, and the MB there now.
pub(crate) fn moves_window() -> [u64; 3] {
    [TO_PC.swap(0, Ordering::Relaxed), TO_CARD.swap(0, Ordering::Relaxed), PC_BYTES.load(Ordering::Relaxed) >> 20]
}

/// The periodic line (`Host`'s report): chunks moved since the last, when any did.
pub(crate) fn line() {
    let [to_pc, to_card, pc_mb] = moves_window();
    if to_pc | to_card != 0 {
        tracing::info!(to_pc, to_card, pc_mb, chunk_mb = 4,
            "pieces: chunks of streamed geometry moved to the PC's memory (unreached) and back to the card (reached) \
             this interval; the pieces' memory in the PC's now");
    }
}

/// A chunk looked at for a move: its buffer, its index, whether its memory is in the PC's, and
/// the frame it was last reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    id: u64,
    c: u32,
    pc: bool,
    stamp: u32,
}

/// The chunks to move at `frame`: back to the card, those in the PC's memory reached within
/// [`HOT_FRAMES`]; to the PC's, with the card `over` its target and room under `pc_most`
/// (`pc_bytes` there now, chunks of `chunk` bytes), those unreached for [`COLD_FRAMES`], the
/// longest unreached first. At most [`MOVES_A_LOOK`] each way.
fn choose(seen: &[Seen], frame: u32, over: bool, pc_bytes: u64, pc_most: u64, chunk: u64) -> (Vec<Seen>, Vec<Seen>) {
    let to_card: Vec<Seen> =
        seen.iter().filter(|s| s.pc && frame.saturating_sub(s.stamp) < HOT_FRAMES).take(MOVES_A_LOOK).copied().collect();
    if !over || chunk == 0 {
        return (Vec::new(), to_card);
    }
    let room = (pc_most.saturating_sub(pc_bytes) / chunk) as usize;
    let mut cold: Vec<Seen> =
        seen.iter().filter(|s| !s.pc && frame.saturating_sub(s.stamp) >= COLD_FRAMES).copied().collect();
    cold.sort_by_key(|s| (s.stamp, s.id, s.c));
    cold.truncate(MOVES_A_LOOK.min(room));
    (cold, to_card)
}

/// What a look moves: the copies' list (closed) and allocator, the buffers over the new
/// memory, and the chunks' new mappings.
struct Moved {
    list: ID3D12GraphicsCommandList,
    allocator: ID3D12CommandAllocator,
    into: Vec<ID3D12Resource>,
    remaps: Vec<Op>,
}

/// A buffer of `len` bytes over the memory of `heap` at `at`.
pub(crate) fn placed(device: &ID3D12Device, heap: &ID3D12Heap, at: u64, len: u64) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: len,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut r: Option<ID3D12Resource> = None;
    // SAFETY: a buffer placed in a live heap of ours, inside it.
    unsafe { device.CreatePlacedResource(heap, at, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut r) }.ok()?;
    r
}

/// The chunks of the pieces' buffers whose memory moves (module comment of `crate::pieces`:
/// the card holds what is reached, the PC what stood unreached): each takes memory of the
/// other place, a copy from its buffer into a buffer over that memory is recorded, and it is
/// mapped there after the copy; its old memory goes back once this submission has finished
/// (in `back`). The copy queue writes a piece's bytes only behind the mappings' fence of the
/// send that holds this ([`send`] signals it), and every earlier copy of it ran before the
/// graphics queue's earlier submissions; a chunk with no user is not moved (it goes idle).
fn plan_moves(
    device: &ID3D12Device, buffers: &mut BTreeMap<u64, Entry>, over: bool, back: &mut Vec<crate::heaps::Tiles>,
) -> Option<Moved> {
    let frame = crate::frame::current() as u32;
    let seen: Vec<Seen> = buffers
        .iter()
        .filter(|(_, e)| e.class == Class::Geometry && !e.dead)
        .flat_map(|(&id, e)| {
            e.chunks.iter().filter(|(_, k)| k.mapped && k.users > 0).map(move |(&c, k)| Seen {
                id,
                c,
                pc: k.pc,
                stamp: e.stamps.get(c as usize).map_or(frame, |s| s.load(Ordering::Relaxed)),
            })
        })
        .collect();
    let chunk = buffers.values().find(|e| e.class == Class::Geometry).map_or(0, |e| e.chunk);
    let (to_pc, to_card) = choose(&seen, frame, over, PC_BYTES.load(Ordering::Relaxed), geometry_ram_most(), chunk);
    if to_pc.is_empty() && to_card.is_empty() {
        return None;
    }
    // SAFETY: plain creation.
    let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
    // SAFETY: as above, with the allocator just made.
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.ok()?;
    crate::host::name(&list, || "streamed geometry's chunks moved".into());
    let (mut into, mut remaps) = (Vec::new(), Vec::new());
    for (s, to_pc) in to_pc.iter().map(|s| (s, true)).chain(to_card.iter().map(|s| (s, false))) {
        let Some(e) = buffers.get_mut(&s.id) else { continue };
        let kind = if to_pc { crate::heaps::Kind::Shared } else { crate::heaps::Kind::Card };
        let Some(tiles) = crate::heaps::tiles(device, kind, e.class.pool(), e.class.heap_use(), e.chunk) else { continue };
        let Some(dest) = placed(device, tiles.heap(), tiles.at(), e.chunk) else { continue };
        let Some(k) = e.chunks.get_mut(&s.c) else { continue };
        // SAFETY: an open list of ours; both buffers live and the ranges in them.
        unsafe { list.CopyBufferRegion(&dest, 0, &e.resource, u64::from(s.c) * e.chunk, e.chunk) };
        let n = (e.chunk / TILE) as u32;
        remaps.push(Op {
            resource: e.resource.clone(),
            tile: s.c * n,
            tiles: n,
            heap: Some((tiles.heap().clone(), (tiles.at() / TILE) as u32)),
        });
        back.push(std::mem::replace(&mut k.tiles, tiles));
        k.pc = to_pc;
        into.push(dest);
        if to_pc {
            PC_BYTES.fetch_add(e.chunk, Ordering::Relaxed);
            TO_PC.fetch_add(1, Ordering::Relaxed);
        } else {
            left_pc(e.chunk);
            TO_CARD.fetch_add(1, Ordering::Relaxed);
        }
    }
    // SAFETY: our list.
    if unsafe { list.Close() }.is_err() || remaps.is_empty() {
        // Nothing recorded can run: what was swapped stays swapped only with its copy, so a
        // failed close with moves recorded is a lost device's (the queue's sends fail too).
        return None;
    }
    Some(Moved { list, allocator, into, remaps })
}

/// `ops` on `queue`: one `UpdateTileMappings` a buffer and heap (to NULL: a buffer).
pub(crate) fn update(queue: &ID3D12CommandQueue, ops: &mut [Op]) {
    let key = |o: &Op| (o.resource.as_raw() as usize, o.heap.as_ref().map_or(0, |h| h.0.as_raw() as usize));
    ops.sort_by_key(key);
    for group in ops.chunk_by(|a, b| key(a) == key(b)) {
        let coords: Vec<D3D12_TILED_RESOURCE_COORDINATE> =
            group.iter().map(|o| D3D12_TILED_RESOURCE_COORDINATE { X: o.tile, Y: 0, Z: 0, Subresource: 0 }).collect();
        let sizes: Vec<D3D12_TILE_REGION_SIZE> =
            group.iter().map(|o| D3D12_TILE_REGION_SIZE { NumTiles: o.tiles, UseBox: false.into(), ..Default::default() }).collect();
        let flags: Vec<D3D12_TILE_RANGE_FLAGS> = group
            .iter()
            .map(|o| if o.heap.is_some() { D3D12_TILE_RANGE_FLAG_NONE } else { D3D12_TILE_RANGE_FLAG_NULL })
            .collect();
        let offsets: Vec<u32> = group.iter().map(|o| o.heap.as_ref().map_or(0, |h| h.1)).collect();
        let counts: Vec<u32> = group.iter().map(|o| o.tiles).collect();
        let n = group.len() as u32;
        // SAFETY: our queue, a live reserved buffer and heap; arrays of `n` each; the regions lie
        // in the buffer and the heap ranges in the heap (pieces of it).
        unsafe {
            queue.UpdateTileMappings(
                &group[0].resource,
                n,
                Some(coords.as_ptr()),
                Some(sizes.as_ptr()),
                group[0].heap.as_ref().map(|h| &h.0),
                n,
                Some(flags.as_ptr()),
                Some(offsets.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }
}

/// A class's counts for the ray-tracing report.
#[cfg(feature = "diagnostics")]
pub(crate) struct Counts {
    /// The device's tiled resources tier (0: none, or not asked yet).
    pub(crate) tier: i32,
    /// Reserved buffers alive, their bytes, bytes with memory (chunks taken or mapped), chunks
    /// mapped.
    pub(crate) buffers: u64,
    pub(crate) reserved: u64,
    pub(crate) held: u64,
    pub(crate) mapped: u64,
    /// Since the start: buffers made whole in place of reserved ones, spans refused for want
    /// of heap memory.
    pub(crate) whole: u64,
    pub(crate) refused: u64,
    /// Since the last report: chunks mapped, unmapped.
    pub(crate) maps: u64,
    pub(crate) unmaps: u64,
}

/// [`Counts`] of `class` (the report takes those since the last).
#[cfg(feature = "diagnostics")]
pub(crate) fn counts(class: Class) -> Counts {
    let i = class as usize;
    let get = |a: &[AtomicU64; CLASSES]| a[i].load(Ordering::Relaxed);
    Counts {
        tier: TIER.load(Ordering::Relaxed).max(0),
        buffers: get(&BUFFERS),
        reserved: get(&RESERVED),
        held: get(&HELD),
        mapped: get(&MAPPED),
        whole: get(&WHOLE),
        refused: get(&REFUSED),
        maps: MAPS[i].swap(0, Ordering::Relaxed),
        unmaps: UNMAPS[i].swap(0, Ordering::Relaxed),
    }
}

#[cfg(test)]
mod move_tests {
    use super::*;

    fn seen(c: u32, pc: bool, stamp: u32) -> Seen {
        Seen { id: 1, c, pc, stamp }
    }

    #[test]
    fn the_longest_unreached_go_to_the_pc_only_over_the_target() {
        let all = [seen(0, false, 1000), seen(1, false, 10), seen(2, false, 300), seen(3, false, 5)];
        let (to_pc, back) = choose(&all, 1000, true, 0, 1 << 30, 4 << 20);
        assert_eq!(to_pc, vec![seen(3, false, 5), seen(1, false, 10)], "coldest first, two a look");
        assert!(back.is_empty());
        assert!(choose(&all, 1000, false, 0, 1 << 30, 4 << 20).0.is_empty(), "under the target nothing goes");
        // 300 is 700 frames ago: cold too, but past the look's two.
        let (to_pc, _) = choose(&[seen(2, false, 300)], 1000, true, 0, 1 << 30, 4 << 20);
        assert_eq!(to_pc, vec![seen(2, false, 300)]);
        assert!(choose(&[seen(2, false, 500)], 1000, true, 0, 1 << 30, 4 << 20).0.is_empty(), "500 frames: not cold");
    }

    #[test]
    fn the_ceiling_bounds_what_goes_and_a_reached_chunk_comes_back() {
        let all = [seen(0, false, 1), seen(1, false, 2), seen(2, true, 999), seen(3, true, 100)];
        // Room for one chunk only.
        let (to_pc, back) = choose(&all, 1000, true, 12 << 20, 16 << 20, 4 << 20);
        assert_eq!(to_pc, vec![seen(0, false, 1)]);
        assert_eq!(back, vec![seen(2, true, 999)], "reached a frame ago: back to the card");
        // Back to the card even under the target; nothing goes at the ceiling.
        let (to_pc, back) = choose(&all, 1000, false, 16 << 20, 16 << 20, 4 << 20);
        assert!(to_pc.is_empty());
        assert_eq!(back, vec![seen(2, true, 999)]);
        // A stamp newer than the frame read (a race) is taken as reached.
        assert_eq!(choose(&[seen(0, true, 1005)], 1000, false, 0, 0, 4 << 20).1.len(), 1);
    }

    #[test]
    fn the_ceiling_is_megabytes_and_zero_moves_none() {
        assert_eq!(geometry_ram_mb(None), 768);
        assert_eq!(geometry_ram_mb(Some("0")), 0);
        assert_eq!(geometry_ram_mb(Some(" 256 ")), 256);
        assert_eq!(geometry_ram_mb(Some("x")), 768);
    }
}

#[cfg(test)]
mod span_tests {
    use super::{round_up_to_chunk, span_chunks};

    #[test]
    fn rounds_nonempty_width_without_overflow() {
        assert_eq!(round_up_to_chunk(0, 4), Some(4));
        assert_eq!(round_up_to_chunk(4, 4), Some(4));
        assert_eq!(round_up_to_chunk(5, 4), Some(8));
        assert_eq!(round_up_to_chunk(u64::MAX, 4), None);
        assert_eq!(round_up_to_chunk(1, 0), None);
    }

    #[test]
    fn span_uses_one_byte_for_zero_length_and_clamps_to_width() {
        assert_eq!(span_chunks(16, 4, 3, 0), Some((0, 0)));
        assert_eq!(span_chunks(16, 4, 3, 2), Some((0, 1)));
        assert_eq!(span_chunks(16, 4, 12, 100), Some((3, 3)));
        assert_eq!(span_chunks(16, 4, 16, 1), None);
    }

    #[test]
    fn overflowing_span_end_saturates_at_buffer_end() {
        assert_eq!(span_chunks(16, 4, 15, u64::MAX), Some((3, 3)));
        assert_eq!(span_chunks(16, 4, 8, u64::MAX), Some((2, 3)));
    }
}
