//! The title's alias pool on the host: its resources' host copies share
//! memory where the title has them share physical pages.
//!
//! The title's render targets, the other textures its passes write and its
//! pass-lifetime buffers lie in one reservation, the alias pool, whose
//! address pages show few physical pages: resources whose passes do not
//! overlap are given the same pages.
//! A drive as a Series S had 1,739 MiB of addresses over 360 MiB of pages.
//! A host copy of memory of its own for each resource holds what the
//! addresses come to, not what the pages do: 1,072 MiB for the 530
//! resources used in one run, 1,645 for all 644.
//!
//! Here the pool's resources are placed in one heap, and two of them
//! overlap in it only if the title has them share a physical page. That
//! restriction is what makes the title's own records enough: the title
//! takes a resource into use by a barrier from the undefined layout, with
//! the discard flag or a clear behind it for a texture, and at that barrier
//! puts every resource that shares a page with it back to undefined
//! (`crate::barriers` passes them unchanged), which is what D3D12 asks of
//! resources that share memory. Two resources the title does not have
//! share get no such barriers between them, however far apart their passes
//! are, so they never overlap here. The title's pages cannot be followed
//! page by page: it gives a resource pages that are not next to each
//! other, and a placed resource is one range of its heap. So the layer
//! packs them itself under the restriction, which came to 387 MiB for
//! those 530 resources and 476 for the 644.
//!
//! **The members** are the title's objects at addresses in the pool
//! ([`member`], at `crate::resource` `create_at_address`; [`gone`] at their
//! end). The title places the pool and creates every object of it before
//! any is used, at start-up and again at a frame reset, where it frees the
//! reservation and takes a new one.
//!
//! **The layout** of a reservation is made at the first host copy asked
//! for in it ([`texture`], [`buffer`]): each member's size and alignment
//! from the device, the physical pages under it from `larp_hle`
//! (`crate::regions::pool_pages`), the members packed largest first at the
//! lowest offset where everything they would overlap shares a page with
//! them, and a heap of what that comes to. A host whose heaps hold one kind
//! of resource gets a heap for targets, one for other textures and one for
//! buffers. A member made after the layout, or whose description is not
//! the one laid out, gets memory of its own as before (counted).
//!
//! A placed resource holds its heap (private data), so a layout whose
//! reservation the title freed is dropped here and its heap goes with the
//! last resource in it.
//!
//! Sharing is for a card that has no room for a host copy each
//! (`crate::cardmem::share_pool`); with room, nothing here is used.
//!
//! Lock order: [`STATE`] is taken under a texture's own lock
//! (`crate::resource` `hosted`); a buffer's copy asks for its place with no
//! lock of `crate::shadow`'s held. Under it only the reservations' lock
//! (`crate::regions`) is taken, and `larp_hle`'s table of pages is
//! asked without waiting for it. A place is fixed per member and nothing
//! is reserved by asking: a copy made and let go unused (another thread's
//! was stored first) leaves nothing behind.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_HEAP_TIER_2, ID3D12Heap,
    ID3D12Resource,
};

const PAGE: usize = 64 << 10;

/// A title object at an address of the pool.
struct Member {
    /// The object (several may be made at one address; the last is the
    /// member).
    object: usize,
    /// The end of its title memory.
    end: usize,
    /// Its host copy's description (a buffer's: its bytes on 64 KiB), and
    /// the formats a texture's host copy is made castable to
    /// (`crate::formatviews::casts_for`).
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
}

/// Where a member's host copy lies.
struct Place {
    probe: u8,
    heap: usize,
    offset: u64,
    desc: D3D12_RESOURCE_DESC,
}

/// A reservation's layout.
struct Layout {
    range: (usize, usize),
    /// Which placement of the pool it is of
    /// (`crate::regions::pool_placements`).
    placement: u64,
    heaps: Vec<ID3D12Heap>,
    places: HashMap<usize, Place>,
    /// Host copies placed in its heaps so far: textures, buffers.
    placed: [u64; 2],
}

#[derive(Default)]
struct State {
    /// By address.
    members: BTreeMap<usize, Member>,
    layouts: Vec<Layout>,
    /// Reservations (with their placement) no heap could be made for: not
    /// tried again.
    refused: Vec<(usize, usize, u64)>,
    /// The heaps of layouts dropped ([`place`]) that something placed in
    /// them still held at the last look ([`earlier`]).
    earlier: Vec<Earlier>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for State {}

/// A heap of a dropped layout, watched until nothing but this holds it: a
/// heap of the pool goes with the last resource placed in it, so one held
/// past its placement is the card's memory of a frame reset ago. Seen: a 6
/// GB card's pool at 499, 1011 and 1545 MB after two resets (2026-12-10).
struct Earlier {
    heap: ID3D12Heap,
    placement: u64,
    bytes: u64,
    /// What its layout placed in it: textures, buffers.
    placed: [u64; 2],
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the start.
const LAID_OUT: usize = 0;
const PLACED_TEXTURES: usize = 1;
const PLACED_BUFFERS: usize = 2;
/// A host copy asked for at a pool address that the layout does not have
/// (made after it), and one whose description is not the one laid out.
const LATE: usize = 3;
const UNLIKE: usize = 4;
/// The pages could not be asked without waiting; a heap was refused; a
/// placement was refused (the caller then makes the copy on its own).
const BUSY: usize = 5;
const NO_HEAP: usize = 6;
const REFUSED: usize = 7;
const COUNTS: usize = 8;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// Of the layout made last: members, the bytes of a host copy each, the
/// heaps' bytes.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title made `object`, of host description `desc`, at `[address,
/// end)` (a buffer's: its bytes on 64 KiB): a member, if the address is in
/// the pool.
/// `casts`: the formats a texture's host copy is made castable to.
pub(crate) fn member(object: usize, address: usize, end: usize, desc: D3D12_RESOURCE_DESC, casts: Box<[u32]>) {
    if crate::regions::pool_range_of(address).is_none() {
        return;
    }
    state().get_or_insert_with(State::default).members.insert(address, Member { object, end, desc, casts });
}

/// `object` at `address` ended.
pub(crate) fn gone(object: usize, address: usize) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    if s.members.get(&address).is_some_and(|m| m.object == object) {
        s.members.remove(&address);
    }
}

/// Where the host copy of the texture at `address`, of host description
/// `desc`, is placed: the heap and the offset. `None`: it is made with
/// memory of its own.
pub(crate) fn texture(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64, u8)> {
    let found = place(address, desc, 0);
    if found.is_some() {
        COUNT[PLACED_TEXTURES].fetch_add(1, Relaxed);
    }
    found
}

/// As [`texture`], for the host copy of the buffer at `address` of `size`
/// bytes (on 64 KiB).
pub(crate) fn buffer(address: usize, size: u64) -> Option<(ID3D12Heap, u64)> {
    let found = place(address, &buffer_desc(size), 1).map(|(heap, offset, _)| (heap, offset));
    if found.is_some() {
        COUNT[PLACED_BUFFERS].fetch_add(1, Relaxed);
    }
    found
}

/// A placement the host refused: the caller made the copy on its own.
pub(crate) fn refused() {
    COUNT[REFUSED].fetch_add(1, Relaxed);
}

/// `resource`, placed in `heap`, holds it until the host destroys it.
/// `false` where it cannot be made to (said once): the caller lets the
/// resource go and makes the copy on its own.
/// The private data a placed resource holds its heap by ([`hold`]).
// {8E0B2F64-6C1D-4E57-9A33-51D0C7A4E2B9}
const KEY: windows::core::GUID = windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);

pub(crate) fn hold(resource: &ID3D12Resource, heap: &ID3D12Heap) -> bool {
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the heap and releases it when it destroys the resource.
    match unsafe { resource.SetPrivateDataInterface(&KEY, heap) } {
        Ok(()) => {
            note_held(resource, heap);
            true
        }
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error = %e, "alias pool: a resource placed in its heap could not be made to hold the heap: made on its own (said once)"));
            false
        }
    }
}

/// A host copy placed in a heap of the pool, alive on our side: its
/// texture (`crate::resource` `HostTexture`) or buffer copy
/// (`crate::shadow`) keeps one until it drops. With [`earlier`]: what still
/// holds a heap of a placement before this one is ours or a reference held
/// elsewhere (the memory line names both).
pub(crate) struct Holder {
    id: u64,
}

impl Drop for Holder {
    fn drop(&mut self) {
        HOLDERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.id);
    }
}

/// The holders alive, by id: the placement of their heap, kind (0 a
/// texture, 1 a buffer) and what they are.
static HOLDERS: Mutex<BTreeMap<u64, (u64, usize, String)>> = Mutex::new(BTreeMap::new());

/// Resources [`hold`] made hold a heap of a layout, not yet taken by
/// [`holder`]: the resource (its address) and the layout's placement.
static JUST_HELD: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

fn note_held(resource: &ID3D12Resource, heap: &ID3D12Heap) {
    use windows::core::Interface;
    let placement = state().as_ref().and_then(|s| {
        s.layouts.iter().find(|l| l.heaps.iter().any(|h| h.as_raw() == heap.as_raw())).map(|l| l.placement)
    });
    if let Some(placement) = placement {
        let mut just = JUST_HELD.lock().unwrap_or_else(|e| e.into_inner());
        just.retain(|j| j.0 != resource.as_raw() as usize);
        // (Bounded: one is taken right after it is noted.)
        if just.len() >= 64 {
            just.remove(0);
        }
        just.push((resource.as_raw() as usize, placement));
    }
}

/// The holder for `resource` if [`hold`] just made it hold a heap of the
/// pool's layouts (`None` for a heap of `crate::ownedslab`'s, or one made
/// on its own). `kind`: 0 a texture, 1 a buffer.
pub(crate) fn holder(resource: &ID3D12Resource, kind: usize, what: impl FnOnce() -> String) -> Option<Holder> {
    use windows::core::Interface;
    let placement = {
        let mut just = JUST_HELD.lock().unwrap_or_else(|e| e.into_inner());
        let at = just.iter().position(|j| j.0 == resource.as_raw() as usize)?;
        just.remove(at).1
    };
    Some(register(placement, kind, what()))
}

fn register(placement: u64, kind: usize, what: String) -> Holder {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Relaxed);
    HOLDERS.lock().unwrap_or_else(|e| e.into_inner()).insert(id, (placement, kind, what));
    Holder { id }
}

/// Of the holders alive whose heap is of `placement`: textures, buffers
/// and the first few named.
fn holders_of(placement: u64) -> ([u64; 2], Vec<String>) {
    let holders = HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
    let mut n = [0u64; 2];
    let mut named = Vec::new();
    for (p, kind, what) in holders.values() {
        if *p == placement {
            n[*kind] += 1;
            if named.len() < 6 {
                named.push(what.clone());
            }
        }
    }
    (n, named)
}

/// The description of a host buffer of `size` bytes, as
/// `Host::uav_buffer_from` makes it.
pub(crate) fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (a.Dimension, a.Width, a.Height, a.DepthOrArraySize, a.MipLevels, a.Format, a.SampleDesc.Count, a.SampleDesc.Quality, a.Flags)
        == (b.Dimension, b.Width, b.Height, b.DepthOrArraySize, b.MipLevels, b.Format, b.SampleDesc.Count, b.SampleDesc.Quality, b.Flags)
}

/// The layouts of placements before `placement` go, and of reservations the
/// title freed (not in `live`): their heaps stay with what is still placed
/// in them (watched: [`earlier`]).
fn drop_layouts(s: &mut State, placement: u64, live: &[(usize, usize)]) {
    let (kept, gone): (Vec<Layout>, Vec<Layout>) =
        std::mem::take(&mut s.layouts).into_iter().partition(|l| l.placement == placement && live.contains(&l.range));
    s.layouts = kept;
    for l in gone {
        for heap in l.heaps {
            // SAFETY: a plain query of a live heap.
            let bytes = unsafe { heap.GetDesc() }.SizeInBytes;
            s.earlier.push(Earlier { heap, placement: l.placement, bytes, placed: l.placed });
        }
    }
}

/// The longest [`placed_anew`] waits, in all.
const ANEW_MOST: std::time::Duration = std::time::Duration::from_millis(300);

/// Waits until `done`, at most until `end`: whether it was.
fn by(end: std::time::Instant, mut done: impl FnMut() -> bool) -> bool {
    loop {
        if done() {
            return true;
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// The title has reserved its pool anew, the one before freed (a frame
/// reset): the heaps of the placement before go now, ahead of the next
/// one's ([`place`]). Made while the old one is there, the new heap finds a
/// full card and Windows puts it in the PC's memory: measured on an RTX
/// 4050 6 GB, 83 GB/s became 12, for as long as the old heap was held and
/// for seconds after (2026-12-22); lowering the old heap's residency
/// priority did not help. Tests 51 and 61 fell from 17 fps to under 4.
///
/// Called by `crate::regions::reserved` on the title's thread with no lock
/// of the layer's held. Waits for the submissions running, then for what
/// they hold, [`ANEW_MOST`] in all; what is still held then is left to
/// [`let_go_earlier`], as before.
pub(crate) fn placed_anew() {
    let held = |s: &mut State| {
        s.earlier.retain(|e| crate::host::references(&e.heap) > 1);
        s.earlier.len()
    };
    let (away, bytes) = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        drop_layouts(s, crate::regions::pool_placements(), &crate::regions::pool_ranges());
        if s.earlier.is_empty() {
            return;
        }
        let bytes: u64 = s.earlier.iter().map(|e| e.bytes).sum();
        held(s);
        (s.earlier.iter().filter_map(|e| identity(&e.heap)).collect::<Vec<_>>(), bytes)
    };
    let began = std::time::Instant::now();
    let end = began + ANEW_MOST;
    let idle = by(end, || crate::host::finished() >= crate::host::started());
    let done = crate::descriptor::host::let_go_stale(
        &|r: &ID3D12Resource| heap_of(r).is_some_and(|h| away.contains(&h)),
        idle,
    );
    STALE[0].fetch_add(done.slots, Relaxed);
    STALE[1].fetch_add(done.resources, Relaxed);
    let gone = by(end, || state().as_mut().is_none_or(|s| held(s) == 0));
    tracing::info!(
        mb = bytes >> 20,
        idle,
        gone,
        slots = done.slots,
        resources = done.resources,
        us = began.elapsed().as_micros() as u64,
        "alias pool: the title placed it anew: the heaps of the placement before let go ahead of the next"
    );
    if !gone {
        let held: Vec<(u64, u64)> = state().as_ref().map_or_else(Vec::new, holders_now);
        say_left(&held, &done);
    }
}

/// The heaps of earlier placements: each one's placement and its holders,
/// less this table's own reference.
fn holders_now(s: &State) -> Vec<(u64, u64)> {
    s.earlier.iter().map(|e| (e.placement, u64::from(crate::host::references(&e.heap)).saturating_sub(1))).collect()
}

/// `kind`: 0 a texture, 1 a buffer (for [`Layout::placed`]).
fn place(address: usize, desc: &D3D12_RESOURCE_DESC, kind: usize) -> Option<(ID3D12Heap, u64, u8)> {
    let range = crate::regions::pool_range_of(address)?;
    if !crate::cardmem::share_pool() {
        return None;
    }
    let placement = crate::regions::pool_placements();
    let mut g = state();
    let s = g.as_mut()?;
    if !s.layouts.iter().any(|l| l.range == range && l.placement == placement) {
        let live = crate::regions::pool_ranges();
        drop_layouts(s, placement, &live);
        s.refused.retain(|r| r.2 == placement && live.contains(&(r.0, r.1)));
        if s.refused.contains(&(range.0, range.1, placement)) {
            return None;
        }
        match lay_out(&s.members, range, placement) {
            Ok(layout) => s.layouts.push(layout),
            Err(Why::Busy) => {
                COUNT[BUSY].fetch_add(1, Relaxed);
                return None;
            }
            Err(Why::NoHeap) => {
                COUNT[NO_HEAP].fetch_add(1, Relaxed);
                s.refused.push((range.0, range.1, placement));
                return None;
            }
        }
    }
    let layout = s.layouts.iter_mut().find(|l| l.range == range && l.placement == placement)?;
    let Some(place) = layout.places.get(&address) else {
        COUNT[LATE].fetch_add(1, Relaxed);
        return None;
    };
    if !same(&place.desc, desc) {
        COUNT[UNLIKE].fetch_add(1, Relaxed);
        return None;
    }
    let found = (layout.heaps[place.heap].clone(), place.offset, place.probe);
    layout.placed[kind] += 1;
    Some(found)
}

/// Lets go of the heaps of dropped layouts nothing placed in them holds any
/// more (once a second: `crate::host` `sweep`), so that watching them keeps
/// none much past its last resource.
pub(crate) fn let_go_earlier() {
    let (away, held): (Vec<usize>, Vec<(u64, u64)>) = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        s.earlier.retain(|e| crate::host::references(&e.heap) > 1);
        (
            s.earlier.iter().filter_map(|e| identity(&e.heap)).collect(),
            holders_now(s),
        )
    };
    if away.is_empty() {
        return;
    }
    // At most every 5 s while a heap of an earlier placement is held: the
    // look goes through every slot of the title's view heaps.
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5)) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let done = crate::descriptor::host::let_go_stale(&|r: &ID3D12Resource| heap_of(r).is_some_and(|h| away.contains(&h)), false);
    let (slots, resources) = (done.slots, done.resources);
    if slots == 0 {
        say_left(&held, &done);
    }
    if slots > 0 {
        STALE[0].fetch_add(slots, Relaxed);
        STALE[1].fetch_add(resources, Relaxed);
        tracing::info!(
            slots,
            resources,
            "alias pool: slots of the title's view heaps whose views had ended still showed copies in heaps of \
             earlier placements: made null, so those copies and their heaps can go"
        );
    }
}

/// The holders of heaps of earlier placements that no view slot accounts
/// for: `held`, each heap's placement and holders (one for each resource
/// placed in it: [`hold`]), less the distinct resources the slots keep.
fn outside_slots(held: &[(u64, u64)], in_slots: u64) -> u64 {
    held.iter().map(|h| h.1).sum::<u64>().saturating_sub(in_slots)
}

/// Names what still holds the heaps of earlier placements after a look that
/// found no slot to make null; said again only when it changes.
fn say_left(held: &[(u64, u64)], done: &crate::descriptor::host::LetGo) {
    static SAID: Mutex<String> = Mutex::new(String::new());
    let outside = outside_slots(held, done.left_resources());
    let line = format!(
        "(placement, holders) {held:?}; by view slots left as they are: {}; by no view slot: {outside}",
        done.left()
    );
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == line {
        return;
    }
    let [ended, lists] = crate::descriptor::stage::waiting();
    tracing::info!(
        ended_views_waiting = ended,
        live_lists = lists,
        retired_waiting = crate::host::retired_waiting(),
        "alias pool: what still holds the heaps of earlier placements: {line}"
    );
    *said = line;
}

/// Since the start: the title's view slots [`let_go_earlier`] made null,
/// and the resources they kept.
static STALE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `object`'s identity: its `IUnknown` (the same for every interface of
/// one object).
fn identity(object: &impl windows::core::Interface) -> Option<usize> {
    use windows::core::Interface;
    object.cast::<windows::core::IUnknown>().ok().map(|u| u.as_raw() as usize)
}

/// The identity of the heap a placed resource holds ([`hold`]), if any.
fn heap_of(resource: &ID3D12Resource) -> Option<usize> {
    use windows::core::Interface;
    let mut size = size_of::<*mut std::ffi::c_void>() as u32;
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a pointer-sized buffer; data set as an interface comes back
    // as its pointer with a reference taken, released below.
    unsafe { resource.GetPrivateData(&KEY, &mut size, Some((&raw mut raw).cast())) }.ok()?;
    if raw.is_null() || size as usize != size_of::<*mut std::ffi::c_void>() {
        return None;
    }
    // SAFETY: the interface pointer just returned, with its reference.
    let unknown = unsafe { windows::core::IUnknown::from_raw(raw) };
    identity(&unknown)
}

/// The heaps of dropped layouts that something placed in them still holds:
/// those nothing else holds any more are let go here (each holder is one
/// reference: [`hold`]). Returns, for the memory line, how many are held,
/// their bytes and, for each, its placement, holders and what its layout
/// placed; nothing when none is.
pub(crate) fn earlier() -> Option<String> {
    let mut g = state();
    let s = g.as_mut()?;
    // The count less this table's own reference.
    s.earlier.retain(|e| crate::host::references(&e.heap) > 1);
    if s.earlier.is_empty() {
        return None;
    }
    let bytes: u64 = s.earlier.iter().map(|e| e.bytes).sum();
    let each: Vec<String> = s
        .earlier
        .iter()
        .map(|e| {
            let (ours, named) = holders_of(e.placement);
            format!(
                "placement {} {} MB held by {} (its layout placed {} textures, {} buffers; of the holders, our textures \
                 alive {} and buffer copies {}{})",
                e.placement,
                e.bytes >> 20,
                crate::host::references(&e.heap) - 1,
                e.placed[0],
                e.placed[1],
                ours[0],
                ours[1],
                if named.is_empty() { String::new() } else { format!(": {}", named.join(", ")) }
            )
        })
        .collect();
    Some(format!(
        "{} heap(s) of earlier placements still held, {} MB: {}; textures kept for the run at the pool's addresses \
         {} (with a host copy {}); view slots made null so far {} (keeping {} resources)",
        s.earlier.len(),
        bytes >> 20,
        each.join("; "),
        crate::resource::placed_in_pool()[0],
        crate::resource::placed_in_pool()[1],
        STALE[0].load(Relaxed),
        STALE[1].load(Relaxed),
    ))
}

enum Why {
    Busy,
    NoHeap,
}

/// Which heap a resource of `desc` goes in on a host whose heaps hold one
/// kind: targets, other textures, buffers.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        2
    } else if (desc.Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)).0 != 0 {
        0
    } else {
        1
    }
}

/// The layout of reservation `range`, the pool's `placement`th, for
/// `members` (module comment).
fn lay_out(members: &BTreeMap<usize, Member>, range: (usize, usize), placement: u64) -> Result<Layout, Why> {
    let host = crate::host::host().ok_or(Why::NoHeap)?;
    let pages = crate::regions::pool_pages(range.0, range.1).ok_or(Why::Busy)?;
    // (The pages come in address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..].iter().take_while(move |p| p.0 < to).map(|p| p.1)
    };
    struct One {
        address: usize,
        desc: D3D12_RESOURCE_DESC,
        size: u64,
        alignment: u64,
        heap: usize,
        /// The title's bytes of it, and per page of the pool under it the
        /// part it covers: the page and the range in it.
        bytes: u64,
        spans: Vec<Span>,
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a structure of the size given.
    let one_heap = unsafe {
        host.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    }
    .is_ok()
        && options.ResourceHeapTier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0;
    let mut ones: Vec<One> = Vec::new();
    let mut by_page: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (&address, m) in members.range(range.0..range.1) {
        // One the title gave no pages has no memory of the pool's.
        let mut any = false;
        for page in under(address, m.end) {
            by_page.entry(page).or_default().push(ones.len());
            any = true;
        }
        if !any {
            continue;
        }
        let (size, alignment) = if m.desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            (m.desc.Width.next_multiple_of(PAGE as u64), PAGE as u64)
        } else {
            // SAFETY: a plain query on a live device.
            let info = unsafe { host.device.GetResourceAllocationInfo(0, &[m.desc]) };
            if info.SizeInBytes == u64::MAX || info.Alignment == 0 {
                by_page.values_mut().for_each(|v| v.retain(|&i| i != ones.len()));
                continue;
            }
            // What it takes made castable, where the host says: no less
            // than that.
            let castable = castable_info(host, &m.desc, &m.casts);
            (
                info.SizeInBytes.max(castable.map_or(0, |c| c.0)),
                info.Alignment.max(castable.map_or(0, |c| c.1)).max(PAGE as u64),
            )
        };
        let first = pages.partition_point(|p| p.0 < address & !(PAGE - 1));
        let spans = pages[first..]
            .iter()
            .take_while(|p| p.0 < m.end)
            .map(|p| (p.1, address.max(p.0) - p.0, m.end.min(p.0 + PAGE) - p.0))
            .collect();
        ones.push(One {
            address,
            desc: m.desc,
            size,
            alignment,
            heap: if one_heap { 0 } else { kind(&m.desc) },
            bytes: (m.end - address) as u64,
            spans,
        });
    }
    let mut shares: Vec<Vec<bool>> = vec![vec![false; ones.len()]; ones.len()];
    for there in by_page.values() {
        for &i in there {
            for &j in there {
                shares[i][j] = i != j;
            }
        }
    }
    // Two that share a page of the title's mostly share only part of their
    // bytes, and the title reads what it left in the rest: their copies
    // overlap here by no more than the bytes they share, scaled to each
    // copy's size (larpcity/larp#1816). The shoreline pair overlaps not at
    // all unless it shares every byte (VODKA, rison1337, PR #443).
    let mut common = vec![vec![0u64; ones.len()]; ones.len()];
    let mut on_page: HashMap<[usize; 2], Vec<(usize, usize, usize)>> = HashMap::new();
    for (i, one) in ones.iter().enumerate() {
        for &(page, from, to) in &one.spans {
            on_page.entry(page).or_default().push((i, from, to));
        }
    }
    for there in on_page.values() {
        for &(i, a0, a1) in there {
            for &(j, b0, b1) in there {
                if i != j && a1.min(b1) > a0.max(b0) {
                    common[i][j] += (a1.min(b1) - a0.max(b0)) as u64;
                }
            }
        }
    }
    let placing: Vec<Placing> = ones
        .iter()
        .map(|o| Placing { size: o.size, alignment: o.alignment, heap: o.heap, address: o.address })
        .collect();
    let allow = |i: usize, j: usize| -> Option<u64> {
        let (a, b) = (&ones[i], &ones[j]);
        pair_overlap_allowance(
            shares[i][j],
            (&a.desc, a.bytes, a.size),
            (&b.desc, b.bytes, b.size),
            common[i][j],
        )
    };
    let heaps_n = if one_heap { 1 } else { 3 };
    let (offsets, placed) = pack(&placing, heaps_n, allow);
    let watch = crate::cardzones::times() && cfg!(target_os = "windows") && host.is_discrete_nvidia()
        && !crate::host::on_wine() && ((5 << 30)..=(6656 << 20)).contains(&host.adapter_memory());
    // Identify the actual, unique overlapping pair before any experiment.
    // Equal-size textures elsewhere, committed fallbacks and buffers stay unmarked.
    let mut subject = None;
    if watch {
        if let Ok(mut observed) = OBSERVED.try_lock() {
            *observed = [None; 4];
        }
        let mut matches = 0;
        for (heap, there) in placed.iter().enumerate() {
            for (k, &(from, to, i)) in there.iter().enumerate() {
                let a = &ones[i];
                if !half_surface(&a.desc) { continue; }
                for &(left, right, j) in there {
                    let b = &ones[j];
                    let overlap = to.min(right).saturating_sub(from.max(left));
                    if suspect_pair((&a.desc, a.bytes), (&b.desc, b.bytes), common[i][j], overlap) {
                        matches += 1;
                        subject = Some((heap, k, i, j));
                    }
                }
            }
        }
        if matches != 1 {
            subject = None;
        }
        if let Some((heap, k, i, j)) = subject {
            let tail = private_tail(&placed[heap], k, j, &placing);
            tracing::info!(matches, small_bytes = ones[i].size, large_bytes = ones[j].size,
                safe_tail = tail.is_some(), isolated = false, "float pair probe");
        } else {
            tracing::info!(matches, "float pair probe skipped");
        }
    }
    let flags: [D3D12_HEAP_FLAGS; 3] = if one_heap {
        [D3D12_HEAP_FLAG_NONE; 3]
    } else {
        [D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS]
    };
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut held = 0u64;
    for (n, there) in placed.iter().enumerate() {
        let top = there.iter().map(|p| p.1).max().unwrap_or(0).max(PAGE as u64).next_multiple_of(PAGE as u64);
        let alignment = there.iter().map(|p| ones[p.2].alignment).max().unwrap_or(PAGE as u64);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: top.next_multiple_of(alignment),
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: alignment,
            Flags: flags[n],
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
        let Some(heap) = made.as_ref().ok().and(heap) else {
            tracing::warn!(
                error = ?made.err(),
                bytes = desc.SizeInBytes,
                "alias pool: no heap for its host copies: each gets memory of its own"
            );
            return Err(Why::NoHeap);
        };
        crate::hostmem::heap(crate::hostmem::Pool::AliasPool, &heap);
        if let Some(priority) = crate::residency::for_heap_pool(crate::hostmem::Pool::AliasPool) {
            crate::residency::set_heap(&host.device, &heap, priority);
        }
        crate::host::name(&heap, || format!("the alias pool {:#x}+{:#x}, heap {n}", range.0, range.1 - range.0));
        held += desc.SizeInBytes;
        heaps.push(heap);
    }
    // Count only actual overlapping placements on a single heap. Shared
    // source pages alone are not evidence of an alias in the host layout.
    if watch {
        let mut pairs = 0u64;
        let mut peak = 0;
        for heap in &placed {
            for (k, &(from, to, i)) in heap.iter().enumerate() {
                for &(left, right, j) in &heap[..k] {
                    let overlap = to.min(right).saturating_sub(from.max(left));
                    let (a, b) = (&ones[i], &ones[j]);
                    if overlap == 0 || !partial_float_pair((&a.desc, a.bytes), (&b.desc, b.bytes), common[i][j]) {
                        continue;
                    }
                    pairs += 1;
                    peak = peak.max(overlap);
                    if pairs <= 8 {
                        tracing::info!(overlap, shared = common[i][j],
                            first = ?(a.desc.Format.0, a.desc.Width, a.desc.Height),
                            second = ?(b.desc.Format.0, b.desc.Width, b.desc.Height),
                            "partial float UAV placement (format, width, height)");
                    }
                }
            }
        }
        tracing::info!(pairs, peak, held, "partial float UAV overlap per layout, bytes");
    }
    let own: u64 = ones.iter().map(|o| o.size).sum();
    COUNT[LAID_OUT].fetch_add(1, Relaxed);
    LAST[0].store(ones.len() as u64, Relaxed);
    LAST[1].store(own, Relaxed);
    LAST[2].store(held, Relaxed);
    tracing::debug!(
        "alias pool: {:#x}+{:#x} laid out on the host: {} members of {} with pages under them, {} MB with memory of its \
         own each, {} MB in {} heap(s), members overlapping only where the title has them share a page",
        range.0,
        range.1 - range.0,
        ones.len(),
        members.range(range.0..range.1).count(),
        own >> 20,
        held >> 20,
        heaps.len(),
    );
    let places = ones
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let probe = subject.map_or(0, |(_, _, a, b)| u8::from(i == a) | (u8::from(i == b) << 1));
            (o.address, Place { probe, heap: o.heap, offset: offsets[i], desc: o.desc })
        })
        .collect();
    Ok(Layout { range, placement, heaps, places, placed: [0; 2] })
}

/// The size and alignment of a texture of `desc` made castable to `casts`,
/// where there are any and the host has the call that says.
fn castable_info(host: &crate::host::Host, desc: &D3D12_RESOURCE_DESC, casts: &[u32]) -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_MIP_REGION, D3D12_RESOURCE_DESC1, ID3D12Device12};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::Interface;
    if casts.is_empty() {
        return None;
    }
    let device: ID3D12Device12 = host.device.cast().ok()?;
    let desc1 = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: desc.Alignment,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    };
    let formats: Vec<DXGI_FORMAT> = casts.iter().map(|&f| DXGI_FORMAT(f as i32)).collect();
    let (count, list) = (formats.len() as u32, formats.as_ptr());
    // SAFETY: one description, its one list of `count` formats.
    let info = unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1, Some(&count), Some(&list), None) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0).then_some((info.SizeInBytes, info.Alignment))
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].load(Relaxed));
    let members = state().as_ref().map_or(0, |s| s.members.len());
    tracing::debug!(
        "memory of the alias pool, shared on the host (on: {}): {members} title objects in it now; layouts made {}, the last \
         of {} members, {} MB with memory of its own each, {} MB in its heaps; host copies placed in a heap since the start: \
         {} textures, {} buffers; made with memory of their own: {} not in the layout (made after it), {} of another \
         description than laid out, {} whose placement the host refused (each expected 0); layouts put off because the \
         pages' table was busy {}, heaps refused {}",
        u8::from(crate::cardmem::share_pool()),
        c[LAID_OUT],
        LAST[0].load(Relaxed),
        LAST[1].load(Relaxed) >> 20,
        LAST[2].load(Relaxed) >> 20,
        c[PLACED_TEXTURES],
        c[PLACED_BUFFERS],
        c[LATE],
        c[UNLIKE],
        c[REFUSED],
        c[BUSY],
        c[NO_HEAP],
    );
}

/// A page of the pool under a member, and the range of it the member covers.
type Span = ([usize; 2], usize, usize);

/// A member to place in the pool's heaps ([`pack`]).
struct Placing {
    size: u64,
    alignment: u64,
    heap: usize,
    address: usize,
}

/// Each member's offset in its heap, and per heap what was placed there
/// (from, to, member). Largest first, each at the lowest offset (0, or the
/// end of one placed) where it overlaps every member placed by no more
/// than `allow` gives for the pair (`None`: not at all).
fn pack(
    members: &[Placing],
    heaps_n: usize,
    allow: impl Fn(usize, usize) -> Option<u64>,
) -> (Vec<u64>, Vec<Vec<(u64, u64, usize)>>) {
    let mut order: Vec<usize> = (0..members.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(members[i].size), members[i].address));
    let mut placed: Vec<Vec<(u64, u64, usize)>> = vec![Vec::new(); heaps_n];
    let mut ends: Vec<Vec<u64>> = vec![vec![0]; heaps_n];
    let mut offsets = vec![0u64; members.len()];
    for &i in &order {
        let one = &members[i];
        let there = &mut placed[one.heap];
        // The furthest end always fits: nothing is placed past it.
        let at = ends[one.heap]
            .iter()
            .map(|&end| end.next_multiple_of(one.alignment))
            .find(|&at| {
                there.iter().all(|&(from, to, j)| {
                    to <= at
                        || from >= at + one.size
                        || allow(i, j).is_some_and(|most| to.min(at + one.size) - from.max(at) <= most)
                })
            })
            .unwrap_or(0);
        offsets[i] = at;
        there.push((at, at + one.size, i));
        let end = at + one.size;
        let ends = &mut ends[one.heap];
        if let Err(spot) = ends.binary_search(&end) {
            ends.insert(spot, end);
        }
    }
    (offsets, placed)
}

/// The most two members' host copies may overlap when they share `common`
/// of the title's bytes: that share of each copy's size, the smaller of
/// the two (larpcity/larp#1816, as VODKA 0.6.0 adapts it).
fn allowed_overlap(common: u64, bytes_a: u64, size_a: u64, bytes_b: u64, size_b: u64) -> u64 {
    let scaled = |bytes: u64, size: u64| (common.min(bytes) as u128 * size as u128 / bytes.max(1) as u128) as u64;
    scaled(bytes_a, size_a).min(scaled(bytes_b, size_b))
}

/// Overlap budget passed to [`pack`] for a pair of alias pool members:
/// `None` if they share no title page, `Some(0)` if they are an incompatible
/// partial float UAV alias pair, otherwise the scaled common-byte budget.
fn pair_overlap_allowance(
    shares: bool,
    (desc_a, bytes_a, size_a): (&D3D12_RESOURCE_DESC, u64, u64),
    (desc_b, bytes_b, size_b): (&D3D12_RESOURCE_DESC, u64, u64),
    common: u64,
) -> Option<u64> {
    if !shares {
        return None;
    }
    if incompatible_float_alias((desc_a, bytes_a), (desc_b, bytes_b), common) {
        return Some(0);
    }
    Some(allowed_overlap(common, bytes_a, size_a, bytes_b, size_b))
}

/// Two float UAV 2D textures of different formats that share only part of
/// their title bytes (including the shoreline RGBA32F + R11G11B10 pair from
/// VODKA #322 / PR #443 and the raymarch reflection R16G16B16A16F 128x128 +
/// RGBA32F 512x512 pair): their host layouts are opaque and differ, so partial
/// aliasing lets writes to one corrupt live texels in the other.
fn incompatible_float_alias(
    (a, bytes_a): (&D3D12_RESOURCE_DESC, u64),
    (b, bytes_b): (&D3D12_RESOURCE_DESC, u64),
    common: u64,
) -> bool {
    partial_float_pair((a, bytes_a), (b, bytes_b), common)
}

fn partial_float_pair(
    (a, bytes_a): (&D3D12_RESOURCE_DESC, u64),
    (b, bytes_b): (&D3D12_RESOURCE_DESC, u64),
    common: u64,
) -> bool {
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
    let color = |d: &D3D12_RESOURCE_DESC| {
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
            && matches!(d.Format, DXGI_FORMAT_R11G11B10_FLOAT | DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT)
    };
    common > 0 && common < bytes_a.max(bytes_b) && a.Format != b.Format && color(a) && color(b)
}

fn half_surface(d: &D3D12_RESOURCE_DESC) -> bool {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
    d.Format == DXGI_FORMAT_R16G16B16A16_FLOAT && (d.Width, d.Height) == (128, 128)
}

fn suspect_pair(a: (&D3D12_RESOURCE_DESC, u64), b: (&D3D12_RESOURCE_DESC, u64), shared: u64, overlap: u64) -> bool {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32A32_FLOAT;
    shared == 3 * PAGE as u64 && shared == overlap && half_surface(a.0)
        && b.0.Format == DXGI_FORMAT_R32G32B32A32_FLOAT && (b.0.Width, b.0.Height) == (512, 512)
        && partial_float_pair(a, b, shared)
}

// A possible A/B changes no other overlap. Refuse another neighbour,
// unusually large alignment or more than 1 MiB extra heap space.
fn private_tail(there: &[(u64, u64, usize)], k: usize, partner: usize, placing: &[Placing]) -> Option<u64> {
    let (from, to, i) = there[k];
    if there.iter().any(|&(l, r, j)| i != j && j != partner && l < to && from < r) {
        return None;
    }
    let high = there.iter().map(|p| p.1).max()?;
    let align = there.iter().map(|p| placing[p.2].alignment).max()?;
    if align != PAGE as u64 { return None; }
    let tail = high.checked_next_multiple_of(align)?;
    let end = tail.checked_add(placing[i].size)?.checked_next_multiple_of(align)?;
    (end - tail <= 1 << 20).then_some(tail)
}

// A bind is not proof of execution or a store. Report the last observed
// stage prefix and counts per view class; never expose object addresses.
static BINDS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static PROGRAM: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

// One coherent last observation for each view at screenshot time.
// Independent of the periodic counter reset. Bounded and nonblocking:
// if another thread owns the probe, a sample may be missed.
#[derive(Clone, Copy, Default)]
struct PairObservation {
    token: u64,
    stage: u64,
    mask: u8,
}

type PairHistory = [Option<PairObservation>; 4];
static OBSERVED: std::sync::Mutex<PairHistory> = std::sync::Mutex::new([None; 4]);

fn observe_pair(history: &mut PairHistory, sample: PairObservation) {
    for (i, slot) in history.iter_mut().enumerate() {
        if sample.mask & (1 << i) != 0 {
            *slot = Some(sample);
        }
    }
}

const PAIR_VIEWS: [&str; 4] = ["half_srv", "full_srv", "half_uav", "full_uav"];

pub(crate) fn screenshot_pair(frame: u64) {
    let Ok(history) = OBSERVED.try_lock().map(|h| *h) else { return };
    for (view, entry) in PAIR_VIEWS.into_iter().zip(history) {
        if let Some(PairObservation { token, stage, mask }) = entry {
            tracing::info!(frame, token, view, mask, last_stage = %format_args!("{stage:016x}"),
                "screenshot: float pair observation");
        }
    }
}

#[test]
fn test40_pair_observation_preserves_a_previous_writer_candidate() {
    let mut history = [None; 4];
    observe_pair(&mut history, PairObservation { token: 9, stage: 77, mask: 0b0110 });
    observe_pair(&mut history, PairObservation { token: 10, stage: 99, mask: 0b0011 });
    assert_eq!(history.map(|v| v.map(|x| (x.stage, x.token))),
        [Some((99,10)), Some((99,10)), Some((77,9)), None]);
    assert_eq!(history[2].unwrap().mask, 0b0110);
}

pub(crate) fn probe_bind(mask: u8, p: &crate::pipeline::host::HostPipeline) {
    let Some(stage) = p.stages.last() else { return };
    let Some(prefix) = stage.shader.hash.get(..16) else { return };
    let Ok(id) = u64::from_str_radix(prefix, 16) else { return };
    if let Ok(mut observed) = OBSERVED.try_lock() {
        observe_pair(&mut observed, PairObservation { token: crate::frame::current(), stage: id, mask });
    }
    for i in 0..4 {
        if mask & (1 << i) != 0 {
            PROGRAM[i].store(id, Relaxed);
            BINDS[i].fetch_add(1, Relaxed);
        }
    }
}

pub(crate) fn probe_report() {
    for (i, view) in PAIR_VIEWS.into_iter().enumerate() {
        let binds = BINDS[i].swap(0, Relaxed);
        if binds != 0 {
            let id = PROGRAM[i].load(Relaxed);
            tracing::info!(frame = crate::frame::current(), view, binds, last_stage = %format_args!("{id:016x}"), "float pair binds");
        }
    }
}

#[test]
fn test40_float_pair_requires_exact_real_overlap_and_no_collateral() {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    let a = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 128, Height: 128,
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let b = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R32G32B32A32_FLOAT, Width: 512, Height: 512, ..a };
    let n = 3 * PAGE as u64;
    assert!(suspect_pair((&a, n), (&b, 4 << 20), n, n));
    assert!(!suspect_pair((&a, n), (&b, n), n, n));
    assert!(!suspect_pair((&a, n), (&b, 4 << 20), n, 0));
    assert!(!suspect_pair((&a, n), (&b, 4 << 20), n - 1, n));
    let mut members = [n, 4 << 20, n].map(|size| Placing { size, alignment: PAGE as u64, heap: 0, address: 0 });
    let mut there = vec![(0, 4 << 20, 1), (0, n, 0)];
    assert_eq!(private_tail(&there, 1, 1, &members), Some(4 << 20));
    there.push((n - 1, 2 * n, 2));
    assert_eq!(private_tail(&there, 1, 1, &members), None);
    there[2].0 = n;
    members[0].size = 2 << 20;
    assert_eq!(private_tail(&there, 1, 1, &members), None);
}

#[test]
fn test42_partial_float_pair_disallows_overlap_without_affecting_other_pairs() {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    let small = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 128,
        Height: 128,
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let large = D3D12_RESOURCE_DESC {
        Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
        Width: 512,
        Height: 512,
        ..small
    };
    let small_bytes = 3 * PAGE as u64; // 196,608 B
    let large_bytes = 4 << 20; // 4 MiB

    // The observed raymarch reflection pair (R16G16B16A16F 128x128 + RGBA32F 512x512,
    // 192 KiB partial overlap) must not overlap in either order.
    assert_eq!(
        pair_overlap_allowance(true, (&small, small_bytes, small_bytes), (&large, large_bytes, large_bytes), small_bytes),
        Some(0)
    );
    assert_eq!(
        pair_overlap_allowance(true, (&large, large_bytes, large_bytes), (&small, small_bytes, small_bytes), small_bytes),
        Some(0)
    );

    // Packing the pair places them apart (0 overlap, +192 KiB heap growth).
    let descs = [(&large, large_bytes, large_bytes), (&small, small_bytes, small_bytes)];
    let placing = [
        Placing { size: large_bytes, alignment: PAGE as u64, heap: 0, address: 0 },
        Placing { size: small_bytes, alignment: PAGE as u64, heap: 0, address: 1 },
    ];
    let (offsets, placed) = pack(&placing, 1, |i, j| {
        pair_overlap_allowance(true, descs[i], descs[j], small_bytes)
    });
    assert_eq!(offsets, vec![0, large_bytes]);
    assert_eq!(placed[0].len(), 2);

    // Same-format partial overlap keeps its common-byte allowance unchanged.
    let same_fmt_large = D3D12_RESOURCE_DESC { Width: 512, Height: 512, ..small };
    assert_eq!(
        pair_overlap_allowance(true, (&small, small_bytes, small_bytes), (&same_fmt_large, large_bytes, large_bytes), small_bytes),
        Some(small_bytes)
    );

    // Full overlap of different float formats (every byte shared) keeps its allowance unchanged.
    assert_eq!(
        pair_overlap_allowance(true, (&small, large_bytes, large_bytes), (&large, large_bytes, large_bytes), large_bytes),
        Some(large_bytes)
    );

    // Non-float, non-UAV, and buffer pairs keep their allowance unchanged.
    let r8 = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R8_UNORM, ..small };
    let sampled = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..small };
    let buf = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, ..small };
    for other in [r8, sampled, buf] {
        assert_eq!(
            pair_overlap_allowance(true, (&other, small_bytes, small_bytes), (&large, large_bytes, large_bytes), small_bytes),
            Some(small_bytes)
        );
    }

    // Non-sharing pairs stay None.
    assert_eq!(
        pair_overlap_allowance(false, (&small, small_bytes, small_bytes), (&large, large_bytes, large_bytes), small_bytes),
        None
    );
}

#[cfg(test)]
mod overlap_tests {
    use super::{Placing, allowed_overlap, incompatible_float_alias, pack};

    #[test]
    fn allowed_overlap_scales_common_bytes_to_host_size() {
        // 1 MiB shared of a 4 MiB (host 4 MiB) and a 2 MiB (host 3 MiB) member.
        assert_eq!(allowed_overlap(1 << 20, 4 << 20, 4 << 20, 2 << 20, 3 << 20), 1 << 20);
        // Pages shared and no bytes: no overlap.
        assert_eq!(allowed_overlap(0, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 0);
        // All shared: at most the smaller copy.
        assert_eq!(allowed_overlap(2 << 20, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 2 << 20);
        // A member of no bytes divides by one, not zero.
        assert_eq!(allowed_overlap(0, 0, 1 << 16, 0, 1 << 16), 0);
    }

    #[test]
    fn the_shoreline_pair_shares_nothing_unless_it_shares_all() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let storage = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let target = D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R11G11B10_FLOAT,
            Flags: storage.Flags | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..storage
        };
        let (full, part) = (4 << 20, 960 << 10);
        assert!(incompatible_float_alias((&storage, full), (&target, part), part));
        assert!(incompatible_float_alias((&target, part), (&storage, full), part));
        assert!(!incompatible_float_alias((&storage, full), (&target, full), full));
        let mask = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R8_UNORM, ..target };
        assert!(!incompatible_float_alias((&storage, full), (&mask, part), part));
        let sampled = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..target };
        assert!(!incompatible_float_alias((&storage, full), (&sampled, part), part));
        let half = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R16G16B16A16_FLOAT, ..storage };
        assert!(super::partial_float_pair((&half, full), (&target, part), part));
        assert!(super::partial_float_pair((&target, part), (&half, full), part));
        assert!(!super::partial_float_pair((&half, full), (&target, full), full));
        assert!(!super::partial_float_pair((&half, full), (&target, part), 0));
        for other in [half, sampled, mask] {
            assert!(!super::partial_float_pair((&half, full), (&other, part), part));
        }
    }

    fn member(size: u64, address: usize) -> Placing {
        Placing { size, alignment: 1 << 16, heap: 0, address }
    }

    #[test]
    fn members_overlap_by_no_more_than_allowed() {
        let k = 1u64 << 16;
        let members = [member(8 * k, 0), member(4 * k, 1), member(4 * k, 2)];
        // 0 and 1 may overlap by 2 blocks, 0 and 2 entirely, 1 and 2 not at all.
        let allow = |i: usize, j: usize| match (i.min(j), i.max(j)) {
            (0, 1) => Some(2 * k),
            (0, 2) => Some(4 * k),
            _ => None,
        };
        let (offsets, _) = pack(&members, 1, allow);
        let overlap = |i: usize, j: usize| {
            let (a0, a1) = (offsets[i], offsets[i] + members[i].size);
            let (b0, b1) = (offsets[j], offsets[j] + members[j].size);
            a1.min(b1).saturating_sub(a0.max(b0))
        };
        assert!(overlap(0, 1) <= 2 * k, "{offsets:?}");
        assert_eq!(overlap(1, 2), 0, "{offsets:?}");
        assert!(overlap(0, 2) <= 4 * k);
        // Placing 2 over 0 saves memory where it may.
        assert_eq!(offsets[2], 0, "{offsets:?}");
    }

    #[test]
    fn members_that_share_nothing_are_placed_apart() {
        let k = 1u64 << 16;
        let members = [member(4 * k, 0), member(4 * k, 1)];
        let (offsets, placed) = pack(&members, 1, |_, _| None);
        assert_eq!(offsets, vec![0, 4 * k]);
        assert_eq!(placed[0].len(), 2);
    }
}

#[cfg(test)]
mod holder_tests {
    use super::*;

    /// The wait ends with what it waits for, or at its end.
    #[test]
    fn the_wait_for_the_old_heaps_is_bounded() {
        let now = std::time::Instant::now();
        let mut looks = 0;
        assert!(by(now + ANEW_MOST, || {
            looks += 1;
            looks == 3
        }));
        assert!(!by(now, || false));
        assert!(now.elapsed() < ANEW_MOST);
    }

    /// A placement of a real card: with nothing left in it its heap is gone
    /// when the next is asked for; one still held is waited for no longer
    /// than [`ANEW_MOST`] and goes with what held it.
    #[test]
    #[ignore = "a card"]
    fn the_heap_of_the_placement_before_goes_ahead_of_the_next() {
        use windows::Win32::Graphics::{Direct3D::D3D_FEATURE_LEVEL_12_0, Dxgi::*};
        use windows::Win32::Graphics::Direct3D12::*;
        // SAFETY: plain creations, each used while alive.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let nvidia = |a: &IDXGIAdapter1| a.GetDesc1().is_ok_and(|d| d.VendorId == 0x10de);
            let adapter = (0..).map_while(|i| factory.EnumAdapters1(i).ok()).find(nvidia).expect("an NVIDIA card");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let card: IDXGIAdapter3 = windows::core::Interface::cast(&adapter).unwrap();
            let used = || {
                let mut m = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                card.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut m).unwrap();
                m.CurrentUsage >> 20
            };
            let lay = |keep: bool| {
                let desc = D3D12_HEAP_DESC {
                    SizeInBytes: 512 << 20,
                    Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
                    ..Default::default()
                };
                let mut heap: Option<ID3D12Heap> = None;
                device.CreateHeap(&desc, &mut heap).unwrap();
                let heap = heap.unwrap();
                let mut made: Option<ID3D12Resource> = None;
                device.CreatePlacedResource(&heap, 0, &buffer_desc(1 << 20), D3D12_RESOURCE_STATE_COMMON, None, &mut made).unwrap();
                let made = made.unwrap();
                let layout = Layout { range: (0, 1), placement: u64::MAX, heaps: vec![heap.clone()], places: HashMap::new(), placed: [0, 1] };
                state().get_or_insert_with(State::default).layouts.push(layout);
                assert!(hold(&made, &heap));
                keep.then_some(made)
            };
            let before = used();
            assert!(lay(false).is_none());
            assert!(used() >= before + 512);
            let began = std::time::Instant::now();
            placed_anew();
            println!("free: {:?}, {} MB over", began.elapsed(), used() - before);
            assert!(began.elapsed() < ANEW_MOST && used() < before + 64);

            let held = lay(true);
            let began = std::time::Instant::now();
            placed_anew();
            println!("held: {:?}, {} MB over", began.elapsed(), used() - before);
            assert!(began.elapsed() < 2 * ANEW_MOST && used() >= before + 512);
            drop(held);
            let_go_earlier();
            assert!(used() < before + 64);
        }
    }

    /// The two holders of test 61's first placement: both in slots, one, or
    /// none; more resources in slots than holders counted before the look
    /// leave none outside.
    #[test]
    fn holders_outside_the_slots_are_what_the_slots_do_not_keep() {
        assert_eq!(outside_slots(&[(1, 2)], 2), 0);
        assert_eq!(outside_slots(&[(1, 2)], 0), 2);
        assert_eq!(outside_slots(&[(1, 2), (2, 40)], 41), 1);
        assert_eq!(outside_slots(&[(1, 2)], 3), 0);
    }

    /// A heap of an earlier placement names the holders still alive of that
    /// placement only, and a holder that drops leaves the count (the 6 GB
    /// card's first placement stayed held by 37 after three frame resets,
    /// Test #21, 2026-12-10).
    #[test]
    fn holders_count_by_placement_and_leave_when_dropped() {
        let (a, b) = (u64::MAX - 11, u64::MAX - 12);
        let t = register(a, 0, "texture 1920x1080".into());
        let u = register(a, 1, "buffer 0x10+0x20".into());
        let _other = register(b, 0, "texture of another".into());
        let (n, named) = holders_of(a);
        assert_eq!(n, [1, 1]);
        assert_eq!(named.len(), 2);
        drop(t);
        assert_eq!(holders_of(a).0, [0, 1]);
        drop(u);
        assert_eq!(holders_of(a).0, [0, 0]);
        assert_eq!(holders_of(b).0, [1, 0]);
    }
}

