//! The lighting programs' working buffers, each over card memory of its own.
//!
//! They are copies of memory the GPU owns (`crate::shadow`'s owned copies)
//! and lay in the 16 MB heaps such copies share (`crate::ownedslab`). In
//! tests 62 and 63 every measured dispatch over one of those heaps went from
//! 0.03 to 2.4 ms at some point and stayed there for the rest of the run,
//! and none over the heap beside it. A higher priority for the heaps
//! (test 63) did not keep it from happening. Why is not known; the card was
//! over its budget nearly all the time, so that the heap went to the PC's
//! memory and never came back is the likely reason, not a measured one.
//!
//! **Apart.** A copy of one of [`SIZES`] is a reserved buffer (as
//! `crate::sparse`'s) mapped whole over a heap of just its size, asked for
//! at the highest priority before it is first made resident. A run has
//! thirteen or so of them, made once. Below tiled resources tier 2 (or where Wine
//! leaves them out), or past [`MOST`] alive, the caller places the copy as
//! before: an upload still queued for a copy let go before its first mapping
//! writes to no memory, which only tier 2 discards.
//!
//! **Moved once.** The copy is the only holder of its bytes, and lists
//! recorded already name its address, so it cannot be made again elsewhere.
//! Its memory can: when a dispatch over one is measured slow
//! ([`slow`]; measured only with `LARP_CARD_TIMES`), each of them not moved
//! before gets a new heap, its bytes are copied there on the graphics queue
//! and its tiles mapped to it behind the copy ([`send`]). Address, views and
//! bytes stay. One move a buffer for the run: if the memory was the reason
//! the next measured dispatch is fast again, and if not, no more is tried.
//!
//! **Order** (as `crate::sparse`, module comment there). A buffer made is
//! mapped at the start of the next submission, and again behind each taking
//! of the copies' uploads, so ahead of the first list or copy that can name
//! it; the copy queue and every later compute submission go behind the
//! mappings. A move goes behind the copy queue's copies and every compute
//! flight in the air, only at the start of a submission, before any of that
//! submission's sends.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use crate::sparse::{Op, TILE};

/// The exact lengths of the copies kept apart: what the slowed programs
/// (`14264103296aa43a`, `2f03a2df10503cef`, `cb6adcc6da2613ff`) read and
/// write by turns, and the ones `cb6adcc6da2613ff` (192 bytes) and
/// `ffdb43445541c981` (32,772, two of them) write in the shared heap: in
/// test 67 those two went 14 to 50 times slower while the programs whose
/// buffers were here already did not. The ones of 88 and 16 bytes stay with
/// the others: tests 63 and 67 had the one of 88 there in the fast turns too.
const SIZES: [u64; 5] = [192, 32_772, 33_600, 163_840, 655_360];
/// Buffers alive at most: past it a copy is placed as any other. (A run has
/// 13 or so, twice that for a moment as the title makes them anew.)
const MOST: usize = 32;

/// A buffer alive. `T` is its objects (a stand-in in the tests).
struct Entry<T> {
    token: u64,
    /// The copy's number (`Shadow::id`), 0 until it is told.
    copy: u64,
    objects: T,
    mapped: bool,
    moved: bool,
}

#[derive(Clone)]
struct Objects {
    buffer: ID3D12Resource,
    heap: ID3D12Heap,
    size: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Objects {}

struct Registry<T> {
    entries: Vec<Entry<T>>,
    /// A slow one was measured: those not moved yet are to move.
    wanted: bool,
}

impl<T: Clone> Registry<T> {
    const fn new() -> Self {
        Registry { entries: Vec::new(), wanted: false }
    }

    /// Copy `copy` was measured slow: whether a move is asked for.
    fn slow(&mut self, copy: u64) -> bool {
        let movable = copy != 0 && self.entries.iter().any(|e| e.copy == copy && !e.moved);
        self.wanted |= movable;
        movable
    }

    /// The buffers to move now, each only once in its life. One not mapped
    /// yet has its first memory still to come, and is left.
    fn take_moves(&mut self) -> Vec<(u64, T)> {
        if !std::mem::take(&mut self.wanted) {
            return Vec::new();
        }
        self.entries
            .iter_mut()
            .filter(|e| e.mapped && !e.moved)
            .map(|e| {
                e.moved = true;
                (e.token, e.objects.clone())
            })
            .collect()
    }

    /// The buffers whose first mapping is to be sent now.
    fn take_maps(&mut self) -> Vec<T> {
        self.entries
            .iter_mut()
            .filter(|e| !e.mapped)
            .map(|e| {
                e.mapped = true;
                e.objects.clone()
            })
            .collect()
    }
}

static HOT: Mutex<Registry<Objects>> = Mutex::new(Registry::new());
/// Whether [`send`] has work: set under [`HOT`]'s lock, read without it.
static PENDING: AtomicBool = AtomicBool::new(false);

fn registry() -> MutexGuard<'static, Registry<Objects>> {
    HOT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Kept with the copy: its buffer is known here until the copy is let go.
/// (The buffer holds its heap itself, `crate::poolheap::hold`.)
pub(crate) struct Hot(u64);

impl Hot {
    /// The number the copy's dispatches are measured under.
    pub(crate) fn named(&self, copy: u64) {
        if let Some(e) = registry().entries.iter_mut().find(|e| e.token == self.0) {
            e.copy = copy;
        }
    }
}

impl Drop for Hot {
    fn drop(&mut self) {
        let gone = {
            let mut r = registry();
            r.entries.iter().position(|e| e.token == self.0).map(|i| r.entries.swap_remove(i))
        };
        drop(gone);
    }
}

/// The buffer for a copy of `len` bytes, zeroed, if it is one of those kept
/// apart; `None` for a copy to place as any other.
pub(crate) fn make(len: u64) -> Option<(ID3D12Resource, Hot)> {
    if !SIZES.contains(&len) {
        return None;
    }
    let host = crate::host::host()?;
    if crate::sparse::tier(&host.device) < D3D12_TILED_RESOURCES_TIER_2.0 || registry().entries.len() >= MOST {
        return None;
    }
    let size = len.next_multiple_of(TILE);
    let heap = own_heap(&host.device, size)?;
    let buffer = reserved(&host.device, size)?;
    if !crate::poolheap::hold(&buffer, &heap) {
        return None;
    }
    static TOKEN: AtomicU64 = AtomicU64::new(1);
    let token = TOKEN.fetch_add(1, Relaxed);
    let mut r = registry();
    let objects = Objects { buffer: buffer.clone(), heap, size };
    r.entries.push(Entry { token, copy: 0, objects, mapped: false, moved: false });
    PENDING.store(true, Release);
    tracing::info!(frame = crate::frame::current(), len, alive = r.entries.len(), "lighting buffer over memory of its own");
    drop(r);
    Some((buffer, Hot(token)))
}

/// A zeroed heap of `size` bytes in the card's memory, resident, its
/// priority asked for before it first was.
fn own_heap(device: &ID3D12Device, size: u64) -> Option<ID3D12Heap> {
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateHeap(&desc, &mut heap) }.ok()?;
    let heap = heap?;
    crate::residency::set_heap(device, &heap, crate::residency::Priority::Critical);
    // SAFETY: a live heap of ours, not resident yet.
    unsafe { device.MakeResident(&[Some(heap.cast().ok()?)]) }.ok()?;
    crate::hostmem::heap(crate::hostmem::Pool::Copies, &heap);
    crate::host::name(&heap, || "a lighting buffer's own memory".into());
    Some(heap)
}

/// A reserved buffer in the barrier model of `Host::owned_title_buffer`.
fn reserved(device: &ID3D12Device, size: u64) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let device: ID3D12Device10 = device.cast().ok()?;
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer.
    unsafe { device.CreateReservedResource2(&desc, D3D12_BARRIER_LAYOUT_UNDEFINED, None, None, None, &mut buffer) }.ok()?;
    buffer
}

/// All of `buffer` mapped to `heap`.
fn whole(buffer: &ID3D12Resource, heap: &ID3D12Heap, size: u64) -> Op {
    Op { resource: buffer.clone(), tile: 0, tiles: (size / TILE) as u32, heap: Some((heap.clone(), 0)) }
}

/// The dispatch over copy `copy` was measured slow: whether the buffers not
/// moved before are to move (at the next submission).
pub(crate) fn slow(copy: u64) -> bool {
    let mut r = registry();
    let asked = r.slow(copy);
    if asked {
        PENDING.store(true, Release);
    }
    asked
}

/// A move recorded: the copies' list (closed) and what it needs alive.
struct Move {
    list: ID3D12GraphicsCommandList,
    allocator: ID3D12CommandAllocator,
    /// Per buffer: its token, its objects before, its new heap, the buffer
    /// over the new heap the bytes are copied into.
    each: Vec<(u64, Objects, ID3D12Heap, ID3D12Resource)>,
}

/// New memory for each of `buffers` and the copies into it. One whose memory
/// cannot be made stays where it is.
fn record(device: &ID3D12Device, buffers: Vec<(u64, Objects)>) -> Option<Move> {
    let each: Vec<_> = buffers
        .into_iter()
        .filter_map(|(token, o)| {
            let heap = own_heap(device, o.size)?;
            let into = crate::sparse::placed(device, &heap, 0, o.size)?;
            Some((token, o, heap, into))
        })
        .collect();
    if each.is_empty() {
        return None;
    }
    // SAFETY: plain creations; an open list of ours over live buffers of the
    // same size.
    unsafe {
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
        crate::host::name(&list, || "lighting buffers moved".into());
        for (_, o, _, into) in &each {
            list.CopyBufferRegion(into, 0, &o.buffer, 0, o.size);
        }
        list.Close().ok()?;
        Some(Move { list, allocator, each })
    }
}

/// `m` on `queue`: the copies, then the buffers' tiles over the new memory.
fn run(queue: &ID3D12CommandQueue, m: &Move) {
    let Ok(list) = m.list.cast::<ID3D12CommandList>() else { return };
    // SAFETY: a closed list of ours over live buffers.
    unsafe { queue.ExecuteCommandLists(&[Some(list)]) };
    let mut ops: Vec<Op> = m.each.iter().map(|(_, o, heap, _)| whole(&o.buffer, heap, o.size)).collect();
    crate::sparse::update(queue, &mut ops);
}

/// Under the submission lock: the buffers made since are mapped and, at the
/// start of a submission (`starting`), those asked to move do (module
/// comment, "Order").
pub(crate) fn send(host: &crate::host::Host, starting: bool) {
    if !PENDING.load(Acquire) {
        return;
    }
    let (moves, maps) = {
        let mut r = registry();
        let moves = if starting { r.take_moves() } else { Vec::new() };
        let maps = r.take_maps();
        PENDING.store(r.wanted, Release);
        (moves, maps)
    };
    let mut sent = false;
    if !moves.is_empty() {
        let began = std::time::Instant::now();
        let asked = moves.len();
        if let Some(m) = record(&host.device, moves) {
            host.behind_copies(crate::queues::GRAPHICS);
            host.tiles_send(true, |queue| run(queue, &m));
            host.tiles_send(false, |_| {});
            sent = true;
            let bytes: u64 = m.each.iter().map(|e| e.1.size).sum();
            tracing::info!(frame = crate::frame::current(), asked, moved = m.each.len(), kb = bytes >> 10,
                us = began.elapsed().as_micros() as u64,
                card_mb = crate::cardmem::figures().map_or(0, |f| f.used >> 20),
                "lighting buffers moved to new memory, once");
            for (token, o, heap, _) in &m.each {
                // Its buffer holds the new heap from here on. The old one is
                // held by `m`, until this submission has finished.
                if !crate::poolheap::hold(&o.buffer, heap) {
                    std::mem::forget(heap.clone());
                }
                if let Some(e) = registry().entries.iter_mut().find(|e| e.token == *token) {
                    e.objects.heap = heap.clone();
                }
            }
            crate::host::retire((m.list, m.allocator, m.each));
        } else {
            tracing::warn!(asked, "lighting buffers: no new memory to move them to; they stay");
        }
    }
    if !maps.is_empty() {
        let mut ops: Vec<Op> = maps.iter().map(|o| whole(&o.buffer, &o.heap, o.size)).collect();
        host.tiles_send(false, |queue| crate::sparse::update(queue, &mut ops));
        sent = true;
        // (One let go already may be named by a copy still queued.)
        crate::host::retire(maps);
    }
    if sent {
        host.geometry_tiles_sent();
        host.copies_behind_tiles();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(token: u64, copy: u64, mapped: bool) -> Entry<u64> {
        Entry { token, copy, objects: token * 10, mapped, moved: false }
    }

    #[test]
    fn a_slow_buffer_moves_all_that_are_mapped_once_and_no_more() {
        let mut r = Registry { entries: vec![entry(1, 691, true), entry(2, 705, true), entry(3, 0, false)], wanted: false };
        // Nothing asked, an unknown copy, or one with no number yet.
        assert!(r.take_moves().is_empty());
        assert!(!r.slow(12));
        assert!(!r.slow(0));
        assert!(r.take_moves().is_empty());
        assert!(r.slow(691));
        assert_eq!(r.take_moves(), [(1, 10), (2, 20)]);
        // Slow again, itself or the other: neither moves a second time.
        assert!(!r.slow(691));
        assert!(!r.slow(705));
        assert!(r.take_moves().is_empty());
        // One made since has its own move.
        assert_eq!(r.take_maps(), [30]);
        assert!(r.take_maps().is_empty());
        r.entries[2].copy = 900;
        assert!(r.slow(900));
        assert_eq!(r.take_moves(), [(3, 30)]);
    }

    #[test]
    fn only_the_lighting_buffers_lengths_are_kept_apart() {
        // (No device is asked for before the length is.)
        for len in [0, 16, 88, 191, 300, 32_768, 65_536, 163_839, 196_608, 1 << 20] {
            assert!(!SIZES.contains(&len));
            assert!(make(len).is_none());
        }
        assert!(SIZES.iter().all(|s| s.next_multiple_of(TILE) <= 1 << 20));
    }

    /// On the NVIDIA card: a buffer starts zeroed, keeps its address and its
    /// bytes over a move, and what is written after lands in the new memory.
    #[test]
    #[ignore = "a card"]
    fn a_move_keeps_the_address_and_the_bytes() {
        use windows::Win32::Graphics::{Direct3D::D3D_FEATURE_LEVEL_12_0, Dxgi::*};
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        // SAFETY: plain creations and calls, each object used while alive and
        // the queue drained before any goes.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let nvidia = |a: &IDXGIAdapter1| a.GetDesc1().is_ok_and(|d| d.VendorId == 0x10de);
            let adapter = (0..).map_while(|i| factory.EnumAdapters1(i).ok()).find(nvidia).expect("an NVIDIA card");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            let value = std::cell::Cell::new(0u64);
            let drain = || {
                value.set(value.get() + 1);
                queue.Signal(&fence, value.get()).unwrap();
                fence.SetEventOnCompletion(value.get(), event).unwrap();
                WaitForSingleObject(event, INFINITE);
            };
            let mapped = |kind, size: u64| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Width: size, Height: 1, DepthOrArraySize: 1, MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                };
                let mut r: Option<ID3D12Resource> = None;
                let state = if kind == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COPY_DEST };
                let props = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r).unwrap();
                let r = r.unwrap();
                let mut p = std::ptr::null_mut();
                r.Map(0, None, Some(&mut p)).unwrap();
                (r, std::slice::from_raw_parts_mut(p.cast::<u8>(), size as usize))
            };
            let copy = |to: &ID3D12Resource, at: u64, from: &ID3D12Resource, len: u64| {
                let a: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None).unwrap();
                l.CopyBufferRegion(to, at, from, 0, len);
                l.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(l.cast().unwrap())]);
                drain();
            };
            let buffers: Vec<(u64, Objects)> = SIZES.iter().enumerate().map(|(i, len)| {
                let size = len.next_multiple_of(TILE);
                let heap = own_heap(&device, size).unwrap();
                let buffer = reserved(&device, size).unwrap();
                assert!(crate::poolheap::hold(&buffer, &heap));
                crate::sparse::update(&queue, &mut [whole(&buffer, &heap, size)]);
                (i as u64 + 1, Objects { buffer, heap, size })
            }).collect();
            let mut addresses = Vec::new();
            for (token, o) in &buffers {
                let (back, bytes) = mapped(D3D12_HEAP_TYPE_READBACK, o.size);
                copy(&back, 0, &o.buffer, o.size);
                assert!(bytes.iter().all(|&b| b == 0), "starts zeroed");
                let (up, bytes) = mapped(D3D12_HEAP_TYPE_UPLOAD, o.size);
                bytes.iter_mut().enumerate().for_each(|(i, b)| *b = (i as u64 * 31 + token + (i as u64 >> 16)) as u8);
                copy(&o.buffer, 0, &up, o.size);
                addresses.push(o.buffer.GetGPUVirtualAddress());
            }
            let began = std::time::Instant::now();
            let m = record(&device, buffers.clone()).unwrap();
            run(&queue, &m);
            println!("moved {} buffers, CPU {:?}", m.each.len(), began.elapsed());
            assert_eq!(m.each.len(), SIZES.len());
            drain();
            let kept: Vec<ID3D12Heap> = m.each.iter().map(|e| {
                assert!(crate::poolheap::hold(&e.1.buffer, &e.2));
                e.2.clone()
            }).collect();
            drop(m);
            for (((token, o), address), heap) in buffers.iter().zip(addresses).zip(&kept) {
                assert_eq!(o.buffer.GetGPUVirtualAddress(), address);
                let (back, bytes) = mapped(D3D12_HEAP_TYPE_READBACK, o.size);
                copy(&back, 0, &o.buffer, o.size);
                assert!(bytes.iter().enumerate().all(|(i, &b)| b == (i as u64 * 31 + token + (i as u64 >> 16)) as u8));
                // A write after the move is seen over the new heap, not the old.
                let (up, bytes) = mapped(D3D12_HEAP_TYPE_UPLOAD, TILE);
                bytes.fill(0xa5);
                copy(&o.buffer, o.size - TILE, &up, TILE);
                for (heap, new) in [(heap, true), (&o.heap, false)] {
                    let over = crate::sparse::placed(&device, heap, 0, o.size).unwrap();
                    let (back, bytes) = mapped(D3D12_HEAP_TYPE_READBACK, o.size);
                    copy(&back, 0, &over, o.size);
                    assert_eq!(bytes[(o.size - TILE) as usize..].iter().all(|&b| b == 0xa5), new);
                }
            }
            device.GetDeviceRemovedReason().unwrap();
        }
    }
}
