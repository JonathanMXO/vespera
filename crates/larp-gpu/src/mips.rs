//! Streamed mip levels held on the card only, under handles.
//!
//! The title's mip streaming kept the address of a range of its memory in a
//! texture's memory field (+0x18) and in a job entry, read the levels' bytes
//! into that range and made its views at the address. Its functions that did
//! so are replaced whole (`apps/larp` `mips.rs`) and ask this module for a
//! handle where they asked the pager for a range: the levels' bytes pass
//! through a buffer of this module's for the time of their read, are detiled
//! into upload memory and copied into a host texture, and the title's views
//! of the texture are host views of the handle's texture.
//!
//! A mip handle is one range of the title's: a level set the title loads whole
//! into a range of its own ([`Kind::Whole`]: one handle per load), or a
//! texture's in-place memory from its first in-place residency to its
//! release ([`Kind::InPlace`]: the handle stays while the level set changes
//! under it, [`set_levels`]). A piece of a range is named by its offset from
//! the value the title's memory field held for the range; nothing is added
//! to a handle.
//!
//! Every function here may be called on any thread and takes no lock of the
//! title's; none calls into the title. The title's mip functions call them
//! on the stream tick's thread under `g_tex_mip_lock`, the view writers on
//! whatever thread makes or views a texture.
//!
//! **Handles.** Bit 62 ([`HANDLE`]), a generation of 16 bits and an index of
//! 24 bits (bits 24-39 and 0-23); the bits between are 0, as a view's
//! record carries the 40 below them where a placed view has its address
//! (`crate::descriptor` `MIP`). An index goes back to the end of a queue at
//! its handle's release and its generation moves on (never to 0), so a
//! handle used after its release names no record (counted), and generation
//! 0 names none ever: a value of another shape is recorded so.
//!
//! **Changes.** A handle's level set changes only through a change: the
//! hand-out's (the levels from `first`), or one [`set_levels`] opens. Each
//! has a host texture of its own (`crate::texevents::Hosted`, made by the
//! first that needs it) of the levels from its first on, and the new levels
//! (those the handle did not hold before it: all of a hand-out's). A read
//! of the change ([`read_into`]) gets a buffer of the read's size; when all
//! its bytes have landed, the levels of the change whose bytes lie whole in
//! it (by the class layout's offsets, slice after slice) are detiled into
//! upload memory and their uploads into the change's texture queued, on the
//! thread that landed the last bytes. A change is complete when it was
//! [`issued`] and all its buffers are detiled, and the changes of a handle
//! complete in the order they were opened (the first waits for none; a
//! later one for the one before): at completion the levels it keeps are
//! copied on the card from the texture the handle shows (the one before
//! it), its texture becomes the handle's (the registry's entry at the
//! handle, `crate::texevents::handle_shows`), and the slots showing the
//! handle are made again at the next drain, after its copies.
//!
//! A texture per change, where the console mapped pages into one range: a
//! host texture whose levels come and go in place would be a reserved
//! (tiled) one, which Direct3D 12 guarantees at this layer's floor only for
//! a single 2D texture (an array or cube with a full chain needs tier 4, a
//! volume tier 3; vkd3d-proton refuses the same). One path serves every
//! kind. The bytes are detiled on the CPU: detiling on the card would save
//! the CPU's second pass over them, not the buffer.
//!
//! **Completion.** A buffer's bytes land in pieces (a read is cut into
//! requests that finish on several workers in any order): each request
//! that names memory in a buffer says so when it ends ([`landed`], with the
//! bytes of its destination), and the buffer is complete when every byte of
//! it has landed. A byte two requests bring (requests that overlap, or one
//! said twice) counts once, and is said: the sizes said adding up to the
//! buffer's is no completion, as bytes no request has written yet would be
//! detiled. The storage queue writes a request's status entry after that
//! call, so a change is complete, and its copies queued, before the title's
//! poll can see its reads done.
//!
//! **Order.** The uploads, card copies and exchanges are one list in the
//! order they were queued (`Host::texture_send`, ahead of the submission's
//! lists): a change's uploads come before its completion, which comes after
//! the completion of the change before it, so a card copy follows its
//! source's uploads. Until the drain that sends a new texture's copies, a
//! making of a slot showing the handle finds the texture before it
//! (`crate::texevents::handle_shows`), whose copies are ahead of every list
//! sent since; a slot made again is held on its old texture until the
//! new one's copies run before every list that can read it
//! (`crate::texevents::hold`).
//!
//! **Locks.** One lock over the handles and their buffers, taken before the
//! registry's and the upload queue's, never under either. The detiling runs
//! with no lock; what it made is queued under the handles' lock, with the
//! completion that may follow.
//!
//! **Release.** The record goes, and the entry with it
//! (`crate::texevents::handle_released`): the slots showing its texture keep
//! it until their lists have finished (`crate::texevents::linger`), and the
//! texture is retired when no list, slot or queued copy holds it
//! (`crate::host::retire`). Buffers of a released handle are kept until
//! their bytes have landed, and dropped then.
//!
//! A buffer's memory is not dropped with the buffer: what holds it is the
//! buffer (until every byte has landed) and each storage request that names
//! memory in it, from the request's enqueue, where its destination is asked
//! ([`destination`], a [`Hold`]), to its end ([`landed`], or the request
//! dropped unrun). It is freed with the last of them, so a request still to
//! start or still writing never writes memory that is gone, whatever the
//! bytes said landed; and while a request holds it no other buffer is made
//! at its address, so a request's end names its own buffer.
//!
//! **Kept textures.** A mip handle's texture is named by its content
//! ([`Name`]): the hash of its mip file's path (the file record's +36), the
//! texinfo's index in that file, and the first title level it holds; what
//! names the bytes of a level set for the whole run.
//! Not the file's index or the texinfo's address (reused
//! after an unregister), not the texture's key alone (two files may hold
//! it). The name has no kind: a level's texels on the card are the same
//! whichever read brought them, whole or in place, shifted or not (the
//! host texture of a description and first level is one shape,
//! `crate::texevents::handle_shape`; the kind and `shifted` change only
//! where the read's bytes lie, which the detiling undoes). That is a
//! premise, checked by `LARP_KEPT_CHECK` ([`kept_check`]).
//!
//! The store ([`Store`], under the handles' lock) indexes every complete
//! such texture on the card by its name, with its users: the handles that
//! show it and the open changes that took it. A texture enters it when a
//! change that made it completes with every piece of its levels in it (its
//! own reads and the card copies of the levels it keeps, from a texture
//! that was whole too); one of a name whose texture a handle shows already
//! is shown, not indexed, and retired as before. A texture whose users are
//! gone is kept (the kept side): where it was retired before, at its
//! handle's release and when a completed change puts another texture in
//! its place. One the host never made is not kept; one the title's CPU
//! reads (`cpu_read`) is never named. Loaded handles have no name.
//!
//! Where a change is opened ([`hand_out`], [`set_levels`]) the store is
//! asked for the name at the change's first level. Found (shown, or kept:
//! the kept one goes back to the shown side), the change takes that
//! texture as a user: no buffer, no read, no detiling, no upload, no card
//! copy, and it is complete when it is [`issued`] (in its turn among the
//! handle's changes, as a drop in place is). The front end asks
//! ([`wants_reads`]) and makes no storage read for such a change; the
//! job's stamp, lists and the pool's count stay the title's. Not found, the
//! change is as before.
//!
//! The order that makes a found texture safe to show: a texture is in the
//! store only once the change that made it completed, and that change
//! queued every op that writes the texture (its uploads, the card copies
//! into it) before its own exchange, under the queue's lock; nothing writes
//! a texture after that. The found change's exchange is queued after them,
//! so the drain sends the texture's copies (if they are still queued: a
//! texture shown, or kept, before its first drain) ahead of the exchange
//! and of the slots it makes again; the texture's `sent` is its first
//! drain's, kept (`crate::texevents::Hosted::set_sent`), so a slot made
//! to show a texture drained long ago is not held, and one drained in the
//! same submission is held until that submission's lists are behind it, as
//! any new texture. A texture shown by two handles is two registry entries
//! of one `Hosted` (`crate::texevents::handle_shows`): the `Arc` is the
//! card resource and its drain state, shared; what is per entry (its
//! slots, their holds and lingers) is the registry's, by handle.
//!
//! **The limit.** The kept textures are a cache of the card's budget
//! (`crate::cardmem`): they may hold what the target leaves. While the
//! card's use is far under the target nothing is dropped, and the host
//! textures' heaps grow as they fill (`crate::texheap`). Near it they stop
//! growing, and the kept side is dropped least recently kept first until
//! the heaps' free space is the budget's reserve and what the use is past
//! the target less the reserve: `free >= use + reserve - target`, so that
//! what is in use and not free space fits under the target with the
//! reserve, which the next textures take. With the use past the target
//! from other pools that asks for more free space than the reserve, down
//! to nothing kept: a heap all of whose textures went is given back to the
//! system by the allocator. The measure is the heaps' free space and not
//! the system's figure alone, because a dropped texture's piece goes back
//! to its heap and the heap stays while a texture is in it: the memory in
//! use does not fall at once, and dropping while it is above a limit
//! emptied the store (in a driven run with a limit of 15 GB, 3.4 GB of kept
//! textures went in six seconds with the use unchanged, and nothing was
//! kept after). Looked
//! at once a frame, where a texture is kept or a submission is sent
//! ([`submission`]); the bytes dropped count as free until their textures
//! can have gone. Nothing a user holds is dropped. The title's pool count never holds a kept texture: the release
//! counts as before.
//!
//! **Heaps given back** (`crate::texheap::release_on`: by default on a card
//! of 6.5 GiB or less, `LARP_TEXHEAP_RELEASE`). Free space held past the
//! reserve lowers no use: on a card of 6 GB, as a Series S, the rule above
//! held the heaps' free space at what the use was past the target with the
//! reserve (1.2 GB at sea, 0.7 GB indoors) while the use stayed where it
//! was, since the least recently kept textures are spread over every heap
//! and almost none emptied. So past the target the heaps that kept textures
//! alone hold are given back first ([`Store::give_back_heaps`]: all their
//! kept textures dropped, and the allocator gives the heap back with the
//! last of them, past the spares, the heap empty the longest first), as
//! many as the use is past the target and no more than four a look. Free
//! space is then held at the reserve only, and the kept textures dropped
//! for it are those of nearly empty heaps first (a quarter or less taken,
//! least recently kept first among them): such a heap then empties when the
//! title lets its shown textures go. A heap a shown texture holds is never
//! chosen here, and nothing shown is dropped.
//!
//! **The ceiling shrinks near the wall.** The kept textures' ceiling
//! ([`kept_limit`], or `LARP_KEPT_MIPS_MB`) holds while the use is at or
//! under the budget, and shrinks with it past the budget to nothing at the
//! wall under the card's own memory (`crate::cardmem` `Figures::squeeze`,
//! [`squeezed_limit`]). Test #18 (a 6 GB card, the ceiling 160 MB): with
//! the use 1,000 MB past the target and the frame at 3 fps, 149 to 159 MB
//! were kept still: 5,163 kept textures dropped in 30 s (724 MB) and as
//! many kept again, the ceiling full all along.
//!
//! **Shown textures moved out** (`crate::texheap::Policy::compact`: by
//! default 96 MB a second on a card of 6.5 GiB or less,
//! `LARP_TEXHEAP_COMPACT_MB`, `0` turns it off). What the rule above leaves
//! is heaps a few shown textures hold: at the 3 fps wall of an 84-minute
//! run on a 6 GB card (Test #6) 691 MB of the heaps were free space in
//! heaps of 16 MiB held that way. Past the target, once a frame at the
//! first submission of it ([`evacuate`]), such a heap (a quarter or less taken) whose bytes are
//! all shown textures that can be moved and kept ones is emptied, the one
//! with the fewest bytes taken first: its kept textures are dropped, and
//! each shown one is moved as a change of the handle that keeps all its
//! levels is completed ([`complete`]): a texture of the same shape is made
//! in a fuller heap there is (`crate::texheap::evacuating`: never the heap
//! left, never one made for it, none made if there is no room), the levels
//! are copied on the card from the texture shown into it, and it is
//! exchanged ([`exchange`]). So every lifetime is the change's: the old
//! texture is the copy's source ahead of the submission, the slots showing
//! it are held on it until the new one's copies run before every list that
//! can read them (`crate::texevents::hold`), it lingers with them, and its
//! memory goes back when no list, slot or queued copy holds it and the
//! submissions running then have finished (`crate::host::retire`). The
//! allocator gives the emptied heap back past the spares, the one empty
//! the longest first (`OldestEmptyBlock`). A texture is moved only if its
//! handle is a mip handle with no change open, its texture is drained and
//! shown by that handle alone, and nothing has changed at the handle
//! between the choice and the exchange (all checked again under the
//! handles' lock); never a loaded handle's (resource objects at the handle
//! name it) nor one the CPU reads. The bytes moved are dosed by the rate,
//! at most [`MOVE_MOST`] textures a frame, and the pass is held to
//! [`PASS_BUDGET_US`] of the submitting thread's time: it runs inside a
//! submission's preparing (`Host::texture_send`), and once a submission it
//! took that preparing from 6 to 27-41 ms (Test #7, a 6 GB card past its
//! target for the whole session, a few thousand shown textures swept and
//! summed again at every one of a frame's submissions). With the heaps'
//! free space large past the target ([`HURRY_FROM`], until it is under
//! [`HURRY_UNTIL`]) the pass hurries ([`pace`]): more time, textures, rate
//! and slots swept, a new heap weighed at every pass, and heaps half taken
//! or less, so that a jump of free space as the title streams in a new
//! place comes down in seconds and not minutes.
//!
//! **Loaded handles.** A third kind beside the two above: a loaded
//! texture's (one whose place constructor is `tex_init_loaded_q`, replaced
//! whole in the front end), from its place to its release. Its bytes come
//! with its resource's physical chunk, read into the arena before the place,
//! so the handle is handed out with them ([`hand_out_loaded`]): they are
//! detiled there, on the placing thread, by the full layout of the
//! description, its upload queued with the handle's exchange, and the handle
//! is complete at once and never changes its level set (the mip handles'
//! calls refuse it, counted). Its views are the handle's as for the other
//! kinds. Its texture rests in the shader-read and copy-source states
//! (`crate::texevents::Hosted::for_loaded`): a view and a copy out of it
//! both read it there with no move.
//!
//! The handle lives while the texture's memory field or a resource object
//! of the layer's names it: the field by the front end's word
//! ([`field_names`]: once `tex_create_d3d_resource` returned, and at the
//! replaced `tex_release`), an object from its making at the handle
//! ([`object_asked`], `crate::resource` `at_handle`: its texture is the
//! handle's, which a list moves for a use its resting state does not hold
//! and back before it closes, `HostList::own_use`) to its last Release
//! ([`object_gone`]). One that nothing names when the field is first said
//! is released there, counted.
//!
//! A CPU reader's image of a level ([`level_image`]) is made when it
//! asks, since which textures are read is known only then: from the
//! upload memory while the upload has not gone to the queue, else by a copy
//! on the card into a read-back buffer that the asking thread waits for. A
//! texture with an object is refused there (said): its state between lists
//! is the title's lists' to change.
//!
//! The arena pages that hold nothing but loaded textures' bytes are given
//! up at the end of the place ([`placed_pages`], `crate::streamed::placed`):
//! the ranges handed out on the placing thread are noted until then.
//!
//! **Premises.** What the design takes from the title and could be wrong is
//! counted and said once per kind in every build, with the counts in the
//! periodic line ([`line`]): a handle not known, or used after its release;
//! a view or object of another description than the handle's; bytes
//! landing past a buffer, at a handle, or twice in a buffer (requests that
//! overlap); a buffer never completed (a view naming levels whose
//! reads have not landed, a release with reads still to land, a read that
//! failed); a level's place in the layout disagreeing with a read's or a
//! loaded texture's bytes or size; a read with no change open; a handle of
//! one kind used as the other; an object at a loaded handle in a layout
//! that writes, or mapped; a texture view or object in a resource's chunk
//! of the streaming arena;
//! a CPU reader's texture with an object; a level not read back; pages the
//! system would not take back; of the kept textures: a mip texture with no
//! name; a name found with another description than the change's (the name
//! does not name one texture); a read made for a change answered from the
//! store; levels detiled again that differ from what filled the found
//! texture (`LARP_KEPT_CHECK`); no budget reported for the card.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;

use crate::descriptor::View;
use crate::texevents::{Hosted, Shape};

mod ghosts;
mod ram;

/// The bit every handle has set and no address has.
pub const HANDLE: u64 = 1 << 62;

/// Whether `value`, read where the title keeps a texture's memory, is a
/// handle (of this module's making or not: [`view`] and the others count one
/// they do not know).
pub const fn is_handle(value: u64) -> bool {
    value & HANDLE != 0
}

/// Bits of a handle's index, and of its generation above it.
const INDEX_BITS: u32 = 24;
const GENERATION_BITS: u32 = 16;
/// The bits of a handle a view's record carries (`crate::descriptor`).
pub(crate) const RECORD_BITS: u32 = INDEX_BITS + GENERATION_BITS;
const RECORD_MASK: u64 = (1 << RECORD_BITS) - 1;

fn handle_of(index: u32, generation: u16) -> u64 {
    HANDLE | u64::from(generation) << INDEX_BITS | u64::from(index)
}

/// The index and generation of `value`, if it has a handle's shape.
fn parts(value: u64) -> Option<(u32, u16)> {
    if !is_handle(value) || value & !(HANDLE | RECORD_MASK) != 0 {
        return None;
    }
    Some(((value & ((1 << INDEX_BITS) - 1)) as u32, (value >> INDEX_BITS) as u16))
}

/// The bits a view's record carries for `value` (a handle where a view's
/// address was): a value of another shape is recorded with generation 0,
/// which no handle has.
pub(crate) fn to_record(value: u64) -> u64 {
    match parts(value) {
        Some(_) => value & RECORD_MASK,
        None => value & ((1 << INDEX_BITS) - 1),
    }
}

/// The handle a view's record names by [`to_record`]'s bits.
pub(crate) fn from_record(bits: u64) -> u64 {
    HANDLE | bits & RECORD_MASK
}

/// What a handle stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A level set read whole into a range of its own (the title's fresh
    /// range): the levels from `first` on, laid out from offset 0.
    Whole,
    /// A texture's in-place memory: every level at its place in the full
    /// layout, per slice, of which the levels from `first` on are resident.
    InPlace,
}

/// A range the title asks for.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub kind: Kind,
    /// The title's texinfo (its address: a name for the diagnostics).
    pub texinfo: usize,
    /// The class's key (the class table entry's first qword).
    pub class: u64,
    /// The console description of the class's full texture, as the title's
    /// `tex_desc_to_d3d_desc_thunk(class + 8, bind 8, allow_swizzle 1)`
    /// writes it and as the title's views of the texture carry it.
    pub desc: [u32; 14],
    /// The first title level (of `desc`'s levels) the range will hold when
    /// its reads have landed.
    pub first: u32,
    /// The bytes the title asked its allocator for.
    pub size: u64,
    /// The title's CPU reads this texture's finest level
    /// ([`cpu_image`]): a plain image of level 0 is kept when it is detiled.
    pub cpu_read: bool,
    /// A whole range whose bytes are the image of the description shifted
    /// to start at `first` (width and height halved `first` times, `first`
    /// levels fewer), not a prefix of the full description's image: the
    /// title's cube view of a whole range (`desc_rewrite_texture_srv_mip_range`
    /// 0x144ECC6C6), whose faces lie one such image apart.
    pub shifted: bool,
    /// What names its content but the first level ([`Name`]); none where
    /// the front end found no file record for the texinfo.
    pub content: Option<Content>,
}

/// A mip texture's content but its first level: the hash of its mip file's
/// path (the file record's +36) and the texinfo's index in that file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Content {
    pub path: u32,
    pub index: u32,
}

/// What names a mip handle's texture: its content and the first title level
/// it holds (module comment, "Kept textures").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Name {
    path: u32,
    index: u32,
    first: u32,
}

/// With [`kept_check`]: a hash of the detiled bytes of each (level, slice)
/// piece of a texture, with the kind and `shifted` of the handle whose read
/// brought it.
type Hashes = BTreeMap<(u32, u32), (u64, Kind, bool)>;

/// A change of a handle's level set ([`hand_out`], [`set_levels`]).
struct Change {
    /// Its number in the handle's changes.
    id: u64,
    /// The first title level the handle holds once it is complete.
    first: u32,
    /// The title levels it brings, `[from, to)`: those the handle did not
    /// hold before it (none for a drop).
    new: (u32, u32),
    /// The texture of its levels; none where the layout library does not
    /// know the description, or the host makes no such texture.
    shape: Option<Arc<Shape>>,
    hosted: Option<Arc<Hosted>>,
    /// Its buffers not yet landed and detiled.
    open: u32,
    issued: bool,
    /// The new levels' pieces detiled from its buffers, (level, slice).
    done: BTreeSet<(u32, u32)>,
    /// The name of its texture, if the handle's content has one.
    name: Option<Name>,
    /// Its texture was found in the store ([`Store::find`]): the change is
    /// one of its users and reads nothing (but with [`kept_check`]); with
    /// the texture's hashes.
    found: bool,
    found_hashes: Option<Arc<Hashes>>,
    /// Its texture is new and copied from a texture parked in the PC's
    /// memory (`ram`, `found` too: it reads nothing): it holds every level
    /// from `first` once that copy has run.
    restored: bool,
    /// With [`kept_check`]: the hashes of the pieces its reads brought.
    hashes: Hashes,
}

/// A handle's record.
struct Record {
    range: Range,
    /// `range.desc` as the views' descriptions are compared
    /// (`crate::resource::placed_desc_key`).
    key: [u32; 14],
    /// The texture the handle shows (the registry's entry at the handle):
    /// its first title level, shape and texture. None before the first
    /// change is complete.
    shown: Option<(u32, Arc<Shape>, Arc<Hosted>)>,
    /// The name under which the store has the texture shown, if it is the
    /// store's (the handle is one of its users); whether it holds every
    /// piece of its levels; with [`kept_check`], its pieces' hashes.
    shown_name: Option<Name>,
    shown_whole: bool,
    shown_hashes: Option<Arc<Hashes>>,
    /// The first level of the last change opened.
    target: u32,
    /// Changes not complete, oldest first.
    changes: VecDeque<Change>,
    next_change: u64,
    /// With `range.cpu_read`: level 0's slices detiled so far, and the
    /// image once they all are.
    cpu_slices: BTreeMap<u32, Vec<u8>>,
    cpu_image: Option<CpuImage>,
    /// A loaded handle's own ([`hand_out_loaded`]); none for a mip handle.
    /// A loaded handle's `range` is its texture as one load: the texture
    /// object for the texinfo, no class, kind [`Kind::Whole`] from level 0,
    /// its bytes' size; it has no changes, and shows its one texture from
    /// its hand-out on.
    loaded: Option<Box<Loading>>,
}

/// A transient buffer: the destination of one read of a handle.
struct Buffer {
    handle: u64,
    /// The change it was asked for; none: its bytes are dropped (a handle
    /// not known, or with no change open).
    change: Option<u64>,
    /// Its place in the range's image (from the value of the memory field).
    offset: u64,
    /// Its bytes: the map's reference, given up when every byte has landed
    /// (module comment, "Release").
    memory: Arc<Memory>,
    /// The pieces said landed ([`landed`]): disjoint ranges from its start,
    /// start to end, those that meet or touch joined; the bytes they cover;
    /// whether a request into it failed.
    landed: BTreeMap<usize, usize>,
    covered: usize,
    failed: bool,
    /// With [`kept_check`], a read of a change answered from the store:
    /// what its bytes are compared with.
    check: Option<Box<Check>>,
}

/// A transient buffer's bytes, freed with the last reference to them: the
/// map's, and one per storage request that names memory in them, from the
/// request's enqueue to its end ([`Hold`]).
struct Memory {
    at: *mut u8,
    len: usize,
}

// SAFETY: plain heap memory, written by the storage workers through their
// requests' destinations (each request its own bytes) and read by the
// detiling once every byte has landed.
unsafe impl Send for Memory {}
unsafe impl Sync for Memory {}

impl Memory {
    /// `len` zeroed bytes.
    fn zeroed(len: usize) -> Arc<Memory> {
        let at = Box::into_raw(vec![0u8; len].into_boxed_slice()).cast::<u8>();
        Arc::new(Memory { at, len })
    }

    /// The bytes, to read.
    ///
    /// # Safety
    /// Every byte has landed: no request writes them but one that brings
    /// bytes already landed again (said, [`OUTSIDE`]).
    unsafe fn bytes(&self) -> &[u8] {
        // SAFETY: `zeroed`'s allocation, live while `self` is; the caller's.
        unsafe { std::slice::from_raw_parts(self.at, self.len) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: the box `zeroed` made, freed only here.
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.at, self.len)) });
    }
}

/// What a storage request whose destination lies in a transient buffer
/// holds, from its enqueue ([`destination`]) to its end ([`landed`], or the
/// request dropped unrun): the buffer's memory, and the bytes of it the
/// request writes, `[from, from + len)` from its start.
pub struct Hold {
    memory: Arc<Memory>,
    from: usize,
    len: usize,
}

/// A read made only for [`kept_check`]: the found texture and what filled
/// it, and what the read brings had the change not been found.
struct Check {
    name: Name,
    key: [u32; 14],
    kind: Kind,
    shifted: bool,
    first: u32,
    new: (u32, u32),
    shape: Arc<Shape>,
    hosted: Arc<Hosted>,
    expected: Option<Arc<Hashes>>,
}

/// An index of handles: its next handle's generation and its record.
struct Slot {
    generation: u16,
    record: Option<Record>,
}

#[derive(Default)]
struct Mips {
    slots: Vec<Slot>,
    free: VecDeque<u32>,
    /// By the address of their bytes.
    buffers: BTreeMap<usize, Buffer>,
    store: Store,
    mover: Mover,
}

static MIPS: Mutex<Option<Mips>> = Mutex::new(None);

fn with_mips<R>(f: impl FnOnce(&mut Mips) -> R) -> R {
    let mut g = MIPS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Mips::default))
}

/// Buffers registered and not landed: with none, a request's destination
/// is title memory, with no look at the map ([`destination`]).
static BUFFERS: AtomicU64 = AtomicU64::new(0);

type Region = (u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT);

/// Detiles own their list. A slab keeps one immutable list for the park
/// and all restores, even if the entry expires while an op is queued.
#[derive(Clone)]
pub(crate) enum Copies {
    Owned(Vec<Region>),
    Parked(ram::Recorded),
}

impl std::ops::Deref for Copies {
    type Target = [Region];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(v) => v,
            Self::Parked(plan) => &plan.regions,
        }
    }
}

impl<'a> IntoIterator for &'a Copies {
    type Item = &'a Region;
    type IntoIter = std::slice::Iter<'a, Region>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// What a drain puts on the queue for the handles (`Host::texture_send`),
/// in the order queued.
pub(crate) enum Op {
    /// Detiled levels into a change's texture: per subresource, the
    /// footprint of its bytes in `buffer`. Only a RAM restore reads from
    /// a slab which may also be a park destination in this batch.
    Upload {
        into: Arc<Hosted>,
        buffer: ID3D12Resource,
        copies: Copies,
        from_slab: bool,
    },
    /// Levels a change keeps, from the texture the handle showed into the
    /// change's: (source subresource, destination subresource). moved:
    /// every level, of a move out of a nearly empty heap ([evacuate]).
    Copy { from: Arc<Hosted>, into: Arc<Hosted>, subresources: Vec<(u32, u32)>, moved: bool },
    /// `hosted` is the handle's texture from now on: the copies before
    /// this go ahead of the submission whose drain has it, and the slots
    /// showing the handle are made again after them.
    /// Only a loaded handle owns an unsent upload for CPU readback.
    /// The producer knows this for the lifetime of this generation.
    Shows { handle: u64, hosted: Arc<Hosted>, loaded: bool },
    /// A kept texture the card's budget dropped, copied into a slab of the
    /// PC's memory (`ram`): per subresource of `from`, its footprint in
    /// `buffer`; `recorded` takes the number of the submission that
    /// records it.
    Park {
        from: Arc<Hosted>,
        buffer: ID3D12Resource,
        copies: Copies,
        recorded: ram::Recorded,
    },
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Op {}

// Producers only append. Save the count of the waiting prefix under
// the same mutex, so repeated submissions over budget only count new work.
struct Pending<T> {
    ops: VecDeque<T>,
    // Profiling only. One stamp per enqueue frame, not per copy.
    stamps: VecDeque<(u64, usize)>,
    counted: usize,
    waiting: u64,
}

impl<T> Pending<T> {
    const fn new() -> Self {
        Self { ops: VecDeque::new(), stamps: VecDeque::new(), counted: 0, waiting: 0 }
    }

    fn append(&mut self, ops: impl IntoIterator<Item = T>) {
        let before = self.ops.len();
        self.ops.extend(ops);
        if crate::cardzones::times() && self.ops.len() != before {
            self.stamp(crate::frame::current(), self.ops.len() - before);
        }
    }

    fn stamp(&mut self, frame: u64, n: usize) {
        if let Some((last, count)) = self.stamps.back_mut() && *last == frame {
            *count += n;
        } else {
            self.stamps.push_back((frame, n));
        }
    }

    // Return the enqueue frame of the first view change in this prefix.
    fn retire_stamps(&mut self, n: usize, first_view: Option<usize>) -> Option<u64> {
        let mut done = 0;
        let mut view = None;
        while done < n {
            let (frame, count) = self.stamps.front_mut()?;
            let step = (*count).min(n - done);
            if first_view.is_some_and(|i| (done..done + step).contains(&i)) {
                view = Some(*frame);
            }
            *count -= step;
            done += step;
            if *count == 0 {
                self.stamps.pop_front();
            }
        }
        view
    }

    // A burst can arrive between the last drain and this frame's sweep.
    // Read just enough of the uncounted suffix to detect a full frame.
    // Do not mark it counted or change the drain's telemetry.
    fn reaches(&self, limit: u64, copies: impl Fn(&T) -> u64) -> bool {
        let mut left = limit.saturating_sub(self.waiting);
        left == 0 || self.ops.range(self.counted..).any(|op| {
            left = left.saturating_sub(copies(op));
            left == 0
        })
    }

    fn take(&mut self, copies: impl Fn(&T) -> u64, used: u64, most: u64) -> (Vec<T>, u64, u64) {
        let total = self.waiting + self.ops.range(self.counted..).map(&copies).sum::<u64>();
        let (n, spent, waiting) = drain_plan(self.ops.iter(), copies, total, used, most);
        self.counted = self.ops.len() - n;
        self.waiting = waiting;
        let taken = if n == self.ops.len() {
            Vec::from(std::mem::take(&mut self.ops))
        } else if n == 0 {
            Vec::new()
        } else if n <= self.counted {
            // A limited submission can retire very little of a burst.
            // Pop its prefix without moving the entire waiting suffix.
            self.ops.drain(..n).collect()
        } else {
            // Keep the smaller tail, returning the large backing store
            // with the ready operations as on a full drain.
            let later = self.ops.split_off(n);
            Vec::from(std::mem::replace(&mut self.ops, later))
        };
        (taken, spent, waiting)
    }
}

static OPS: Mutex<Pending<Op>> = Mutex::new(Pending::new());

/// A CPU-side snapshot before F12 readback. Never block a submission or
/// conflate a budget deferral with work arriving since the last drain.
/// Only count the prefix; a view here has not yet been submitted.
pub(crate) fn screenshot(frame: u64) {
    let token = crate::frame::current();
    let Ok(q) = OPS.try_lock() else {
        tracing::info!(frame, token, "screenshot: mip queue busy");
        return;
    };
    let ops = q.ops.len();
    let old_ops = q.counted;
    let deferred_copies = q.waiting;
    let oldest = q.stamps.front().map(|&(f, _)| f);
    let sampled = ops.min(256);
    let mut copies = 0u64;
    let mut views = 0;
    let mut loaded_views = 0;
    for op in q.ops.iter().take(sampled) {
        copies += op_copies(op);
        if let Op::Shows { loaded, .. } = op {
            views += 1;
            loaded_views += u32::from(*loaded);
        }
    }
    drop(q);
    tracing::info!(frame, token, ops, new_ops = ops - old_ops, deferred_copies,
        oldest_token = ?oldest, sampled, copies, views, loaded_views,
        "screenshot: mip queue before readback");
}

fn queue(ops: impl IntoIterator<Item = Op>) {
    OPS.lock().unwrap_or_else(|e| e.into_inner()).append(ops);
}

/// The texture copies (uploads, levels a change keeps, moves) the drains
/// record in a frame before the rest wait for the next submission, in the
/// order queued. In Test #19 a close-up cutscene at the card's wall had the
/// title let levels go and ask for them back every few frames: 1,800–2,240
/// copies a frame and 72 textures made a frame, the card busy copying at
/// 12 fps. A copy that waits leaves the handle showing its texture before
/// it (the new one waits behind the handle's entry until a drain sends its
/// ops, [`exchange`]), so what waits shows its new levels later, never a
/// texture not filled.
const COPIES_A_FRAME: u64 = 512;

/// The frame of the last drain and the copies its drains took.
static FRAME_COPIES: Mutex<(u64, u64)> = Mutex::new((u64::MAX, 0));
// Backlog left by the latest drain, in subresource copies. A pacing
// hint only: it never participates in accepting or retiring work.
static LEFT_AFTER_DRAIN: AtomicU64 = AtomicU64::new(0);

/// The texture copies `op` records.
fn op_copies(op: &Op) -> u64 {
    match op {
        Op::Upload { copies, .. } => copies.len() as u64,
        Op::Copy { subresources, .. } => subresources.len() as u64,
        Op::Shows { .. } => 0,
        // Bounded by the ring's own frame bound (`ram`): parks do not
        // take the uploads' share of the frame's copies.
        Op::Park { .. } => 0,
    }
}

/// How many of the ops (with `copies` each, in order) a drain takes, the
/// frame's drains having taken `used` copies: up to `most`, or a quarter of
/// those queued if more (a backlog shrinks at every frame), and always the
/// first op of a frame's first drain however large (no drain waits for
/// nothing). Ops of no copies go with those before them.
fn drain_plan<'a, T: 'a>(
    ops: impl ExactSizeIterator<Item = &'a T>, copies: impl Fn(&T) -> u64,
    total: u64, used: u64, most: u64,
) -> (usize, u64, u64) {
    let len = ops.len();
    let limit = most.max(total / 4);
    if used + total <= limit {
        return (len, total, 0);
    }
    let mut spent = 0;
    for (i, op) in ops.enumerate() {
        let c = copies(op);
        if c > 0 && used + spent + c > limit && !(i == 0 && used == 0) {
            return (i, spent, total - spent);
        }
        spent += c;
    }
    (len, spent, 0)
}

#[cfg(test)]
fn ops_within(copies: &[u64], used: u64, most: u64) -> usize {
    drain_plan(copies.iter(), |c| *c, copies.iter().sum(), used, most).0
}

/// What the submission about to start sends, in order: the ops queued, up
/// to the frame's copies ([`COPIES_A_FRAME`]); the rest stay at the front of
/// the queue for the next.
pub(crate) fn take() -> (Vec<Op>, Option<u64>) {
    let mut queued = OPS.lock().unwrap_or_else(|e| e.into_inner());
    if queued.ops.is_empty() {
        return (Vec::new(), None);
    }
    let frame = crate::frame::current();
    let mut taken = FRAME_COPIES.lock().unwrap_or_else(|e| e.into_inner());
    if taken.0 != frame {
        *taken = (frame, 0);
    }
    let previous = queued.waiting;
    let (ready, spent, waiting) = queued.take(op_copies, taken.1, COPIES_A_FRAME);
    if previous != waiting {
        LEFT_AFTER_DRAIN.store(waiting, Relaxed);
    }
    taken.1 += spent;
    if waiting != 0 {
        add(COPIES_WAITED, waiting);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!(
                most = COPIES_A_FRAME,
                "mip handles: past {COPIES_A_FRAME} texture copies in a frame the rest wait for the next submission \
                 (said once; the copies that waited are counted)"
            );
        });
    }
    let mut view = None;
    if crate::cardzones::times() {
        if let Some(&(oldest, _)) = queued.stamps.front() {
            HEAD_AGE.fetch_max(frame.saturating_sub(oldest), Relaxed);
        }
        view = queued.retire_stamps(ready.len(), ready.iter().position(|op| matches!(op, Op::Shows { .. })));
        BACKLOG.fetch_max(waiting, Relaxed);
        PLANNED.fetch_add(spent, Relaxed);
        // Frames whose drains left copies for later (the frame's limit).
        if waiting != 0 && LIMITED_AT.swap(frame, Relaxed) != frame {
            LIMITED_FRAMES.fetch_add(1, Relaxed);
        }
    }
    drop(taken);
    drop(queued);
    // A fresh burst can arrive after this frame spent its copy budget.
    // Hint once when a backlog first appears even if nothing fit. Further
    // drains of the same blocked head need no hint until they make progress.
    if waiting != 0 && (spent != 0 || previous == 0) {
        crate::texevents::prepare_mips();
    }
    (ready, view)
}

/// Only the submission records copies and publishes views. Look at a bounded
/// prefix of its frozen batch and work back towards the drain from the 64th
/// distinct pending destination. The first half stays with the drain.
// Test 50 control and candidate differ only in this compile-time choice.
const PREPARE_CURRENT_BATCH: bool = false;
const BURST_PENDING: usize = 64;
const BURST_SCAN: usize = 256;
static BURST_EPOCH: AtomicU64 = AtomicU64::new(0);
static BURST_SENT: AtomicU64 = AtomicU64::new(0);
static BURST_MADE: AtomicU64 = AtomicU64::new(0);

struct Burst {
    epoch: u64,
    sent_us: u64,
    destinations: Vec<std::sync::Weak<Hosted>>,
}

impl Burst {
    fn run(self) {
        let Burst { epoch, sent_us, destinations } = self;
        // Include dispatch latency. Even the first placement can expire.
        // An allocation already in D3D12 can overrun this soft limit.
        let current = || {
            BURST_EPOCH.load(Relaxed) == epoch
                && crate::host::now_us().saturating_sub(sent_us) < PASS_BUDGET_US
        };
        if !current() {
            return;
        }
        let mut made = 0;
        for destination in destinations.into_iter().rev() {
            let Some(hosted) = destination.upgrade() else { break };
            // Stop on meeting the drain, cancellation or the first failure.
            // Check the deadline inside the initializer in case another
            // thread was already trying this placement and failed.
            if hosted.asked() || !hosted.prepare_if(current) {
                break;
            }
            made += 1;
        }
        if made != 0 && crate::cardzones::times() {
            BURST_MADE.fetch_add(made, Relaxed);
        }
    }
}

/// Best effort only. One helper, one queued hint, no ownership of the ops,
/// upload buffers or textures while queued. Never join from the submit path.
pub(crate) fn prepare_burst(ops: &[Op]) {
    use std::sync::{OnceLock, mpsc};
    static WORKER: OnceLock<Option<mpsc::SyncSender<Burst>>> = OnceLock::new();

    if !PREPARE_CURRENT_BATCH {
        return;
    }
    // A new drain supersedes any previous hint, even for a small batch.
    if ops.len() < BURST_PENDING && WORKER.get().is_none() {
        return;
    }
    let epoch = BURST_EPOCH.fetch_add(1, Relaxed).wrapping_add(1);
    if ops.len() < BURST_PENDING || matches!(WORKER.get(), Some(None)) {
        return;
    }
    let mut seen = crate::host::FastSet::default();
    let mut destinations = Vec::new();
    for op in ops.iter().take(BURST_SCAN) {
        let into = match op {
            Op::Upload { into, copies, .. } if !copies.is_empty() => into,
            Op::Copy { into, subresources, moved: false, .. } if !subresources.is_empty() => into,
            _ => continue,
        };
        if into.asked() {
            continue;
        }
        // No allocation for an already prepared batch. Size each collection
        // once when it first has work, outside the allocator's D3D12 path.
        if seen.is_empty() {
            seen.reserve(BURST_PENDING);
        }
        if !seen.insert(Arc::as_ptr(into) as usize) {
            continue;
        }
        if seen.len() == BURST_PENDING / 2 + 1 {
            destinations.reserve_exact(BURST_PENDING / 2);
        }
        if seen.len() > BURST_PENDING / 2 {
            destinations.push(Arc::downgrade(into));
        }
        if seen.len() == BURST_PENDING {
            break;
        }
    }
    if seen.len() < BURST_PENDING {
        return;
    }
    let Some(worker) = WORKER.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel::<Burst>(1);
        let work = move || {
            crate::host::frame_thread();
            for burst in receive {
                burst.run();
            }
        };
        std::thread::Builder::new().name("larp-mip-burst".into()).spawn(work).ok().map(|_| send)
    }) else { return };
    let burst = Burst { epoch, sent_us: crate::host::now_us(), destinations };
    if worker.try_send(burst).is_ok() && crate::cardzones::times() {
        BURST_SENT.fetch_add(1, Relaxed);
    }
}

// A copy of retained levels and an upload can target the same OnceCell.
// Keep the old 32-candidate horizon, even when a pair collapses. Never
// deduplicate the actual operations or compare by handle or shape.
fn preparation_prefix<'a, T: 'a>(candidates: impl Iterator<Item = &'a Arc<T>>) -> [Option<Arc<T>>; 32] {
    // No allocator calls under OPS. Never extend the FIFO horizon
    // even if consecutive references collapse to a single placement.
    let mut batch: [Option<Arc<T>>; 32] = [const { None }; 32];
    let mut n = 0usize;
    for into in candidates.take(batch.len()) {
        if n == 0 || !batch[n - 1].as_ref().is_some_and(|last| Arc::ptr_eq(last, into)) {
            batch[n] = Some(Arc::clone(into));
            n += 1;
        }
    }
    batch
}

#[test]
fn preparation_keeps_fifo_identity_and_the_original_horizon() {
    let a = Arc::new(1);
    let b = Arc::new(1);
    let c = Arc::new(2);
    let ops = [&a, &a, &b, &a];
    let batch: Vec<_> = preparation_prefix(ops.into_iter()).into_iter().flatten().collect();
    assert_eq!(batch.len(), 3);
    assert!(Arc::ptr_eq(&batch[0], &a));
    assert!(Arc::ptr_eq(&batch[1], &b));
    assert!(Arc::ptr_eq(&batch[2], &a));
    let edge = std::iter::repeat_n(&a, 32).chain(std::iter::once(&c));
    assert_eq!(preparation_prefix(edge).into_iter().flatten().count(), 1);
    let full = preparation_prefix([&a, &b].into_iter().cycle());
    assert!(full.iter().all(Option::is_some));
    let empty = preparation_prefix::<usize>(std::iter::empty());
    assert!(empty[0].is_none());
}

/// RAM restores and changes that only drop levels have no storage worker
/// to make their destination in landed(). While the current batch is being
/// sent, make a bounded prefix of the next one on the texture thread.
/// The queue still owns every op. Never wait on it or hold it over D3D12.
pub(crate) fn prepare_waiting() {
    let Ok(queued) = OPS.try_lock() else { return };
    let batch = preparation_prefix(queued.ops.iter().take(64).filter_map(|op| match op {
        Op::Upload { into, .. } | Op::Copy { into, moved: false, .. } if !into.asked() => Some(into),
        _ => None,
    }));
    drop(queued);
    // Leave time for the thread's normal reads. A single placement can
    // overrun the budget, but then no more are started in this pass.
    if batch[0].is_none() { return; }
    let began = crate::host::now_us();
    for (i, hosted) in batch.into_iter().flatten().enumerate() {
        if !within_budget(began, crate::host::now_us(), i, PASS_BUDGET_US) {
            break;
        }
        // Only mips_send makes the copies visible. Stop at the first
        // allocation failure and leave it for the drain to retry.
        if !hosted.prepare() {
            break;
        }
    }
}

/// The frame last counted in [`LIMITED_FRAMES`], and the frames since the
/// last line whose drains left copies waiting ([`COPIES_A_FRAME`] or a
/// quarter of a backlog): how long the limit, not the card, held copies.
static LIMITED_AT: AtomicU64 = AtomicU64::new(u64::MAX);
static LIMITED_FRAMES: AtomicU64 = AtomicU64::new(0);

static HEAD_AGE: AtomicU64 = AtomicU64::new(0);
static VIEW_AGE: AtomicU64 = AtomicU64::new(0);
static BACKLOG: AtomicU64 = AtomicU64::new(0);
static PLANNED: AtomicU64 = AtomicU64::new(0);
static SENT: AtomicU64 = AtomicU64::new(0);
static VIEW_CHANGES: AtomicU64 = AtomicU64::new(0);

// CPU-side descriptor refresh, not GPU completion or first visible pixel.
pub(crate) fn refreshed(first_view: Option<u64>, sent: u64, views: u64) {
    SENT.fetch_add(sent, Relaxed);
    if let Some(frame) = first_view {
        VIEW_AGE.fetch_max(crate::frame::current().saturating_sub(frame), Relaxed);
        VIEW_CHANGES.fetch_add(views, Relaxed);
    }
}

#[cfg(test)]
mod copies_a_frame_tests {
    use super::ops_within;

    #[test]
    fn burst_before_drain_counts_only_new_copies_and_keeps_fifo() {
        let mut q = super::Pending::new();
        q.append([512u64, 250, 0]);
        assert_eq!(q.take(|x| *x, 0, 512), (vec![512], 512, 250));
        q.append([0, 261]);
        assert!(!q.reaches(512, |x| *x));
        q.append([1, 8]);
        assert!(q.reaches(512, |x| *x));
        assert_eq!(q.take(|x| *x, 0, 512), (vec![250, 0, 0, 261, 1], 512, 8));
        assert!(!q.reaches(512, |x| *x));
    }

    #[test]
    fn test40_protects_the_next_drain_before_optional_moves_fill_it() {
        let limit = super::move_pressure_threshold(144);
        assert_eq!(limit, 369);
        assert_eq!(super::move_pressure_threshold(0), 512);
        let mut q = super::Pending::new();
        q.append([512u64, 340]);
        assert_eq!(q.take(|x| *x, 0, 512).2, 340);
        q.append([28, 0]);
        assert!(!q.reaches(limit, |x| *x));
        q.append([32]);
        assert!(q.reaches(limit, |x| *x));
        assert!(!q.reaches(512, |x| *x));
        assert_eq!(q.take(|x| *x, 0, 512), (vec![340, 28, 0, 32], 400, 0));
    }

    #[test]
    fn plans_preserve_the_fifo_prefix_and_waiting_counts() {
        for bits in 0..4096usize {
            let q: [u64; 6] = std::array::from_fn(|i| [0, 1, 512, 2049][(bits >> (2 * i)) & 3]);
            for used in [0, 1, 511, 512, 2049] {
                let most = 512.max(q.iter().sum::<u64>() / 4);
                let mut spent = used;
                let mut n = 0;
                for c in q {
                    if c > 0 && spent + c > most && !(n == 0 && used == 0) {
                        break;
                    }
                    spent += c;
                    n += 1;
                }
                assert_eq!(super::drain_plan(q.iter(), |x| *x, q.iter().sum(), used, 512), (n, spent - used, q[n..].iter().sum()));
            }
        }
    }

    #[test]
    fn queued_age_tracks_partial_drains_and_view_boundaries() {
        let mut p = super::Pending::<u8>::new();
        p.stamp(1, 2);
        p.stamp(1, 3);
        p.stamp(7, 2);
        assert_eq!(p.stamps.len(), 2);
        assert_eq!(p.retire_stamps(0, None), None);
        assert_eq!(p.retire_stamps(3, Some(2)), Some(1));
        assert_eq!(p.stamps.front(), Some(&(1, 2)));
        assert_eq!(p.retire_stamps(3, Some(2)), Some(7));
        assert_eq!(p.retire_stamps(1, None), None);
        assert!(p.stamps.is_empty());
    }

    #[test]
    fn cached_prefix_survives_stalls_appends_and_frame_changes() {
        let mut pending = super::Pending::new();
        let mut reference = Vec::new();
        for i in 0..4096usize {
            let extra = [0, 1, 12, 72, 512, 0, 2049, 0, 0][i % 9];
            if i % 5 != 0 {
                pending.ops.push_back(extra);
                reference.push(extra);
            }
            let used = [512, 511, 0, 512, 1, 8192, 0][i % 7];
            let n = ops_within(&reference, used, 512);
            let expected: Vec<_> = reference.drain(..n).collect();
            let (sent, spent, left) = pending.take(|v| *v, used, 512);
            assert_eq!(sent, expected);
            assert_eq!(spent, sent.iter().sum::<u64>());
            assert_eq!(left, reference.iter().sum::<u64>());
            assert!(pending.ops.iter().eq(reference.iter()));
        }
    }

    #[test]
    fn a_drain_takes_ops_up_to_the_frame_s_copies_in_order() {
        // Under the most: all.
        assert_eq!(ops_within(&[100, 0, 200, 50], 0, 512), 4);
        // Past it: the ops before the one that would pass it, and the ops
        // of no copies right before that one.
        assert_eq!(ops_within(&[300, 0, 300, 0], 0, 512), 2);
        // A later drain of the frame gets what is left of the most.
        assert_eq!(ops_within(&[100, 100], 400, 512), 1);
        assert_eq!(ops_within(&[200], 400, 512), 0);
    }

    #[test]
    fn the_first_op_of_a_frame_goes_however_large() {
        assert_eq!(ops_within(&[2000, 10], 0, 512), 1);
        // But not past a frame's first drain.
        assert_eq!(ops_within(&[600], 1, 512), 0);
    }

    #[test]
    fn a_backlog_shrinks_by_a_quarter_at_least() {
        // 4,000 queued: 1,000 a frame rather than 512.
        let queued = [250u64; 16];
        assert_eq!(ops_within(&queued, 0, 512), 4);
        // Ops of no copies only: all.
        assert_eq!(ops_within(&[0, 0, 0], 512, 512), 3);
    }
}

/// The record of `handle`, or the premise its use breaks: not of a
/// handle's shape or never handed out ([`UNKNOWN`]), released ([`STALE`]).
fn record(m: &mut Mips, handle: u64) -> Result<&mut Record, usize> {
    record_in(&mut m.slots, handle)
}

/// [`record`], in the handles' slots alone (beside the store).
fn record_in(slots: &mut [Slot], handle: u64) -> Result<&mut Record, usize> {
    let (index, generation) = parts(handle).ok_or(UNKNOWN)?;
    let slot = slots.get_mut(index as usize).ok_or(UNKNOWN)?;
    if generation == 0 {
        return Err(UNKNOWN);
    }
    if slot.generation != generation {
        return Err(STALE);
    }
    slot.record.as_mut().ok_or(STALE)
}

/// Opens a change of `r` to the levels from `first` on, bringing `new`:
/// with the store's texture of its name if it has one (no read), else a
/// texture of its own.
fn open_change(store: &mut Store, r: &mut Record, first: u32, new: (u32, u32)) {
    let shape = crate::texevents::handle_shape(&r.key, first);
    let name = r.range.content.filter(|_| !r.range.cpu_read).map(|c| Name { path: c.path, index: c.index, first });
    let found = match (&shape, name) {
        (Some(_), Some(name)) => store.find(name, &r.key, r.range.texinfo),
        _ => None,
    };
    let (hosted, found, found_hashes) = match found {
        Some((hosted, hashes)) => (Some(hosted), true, hashes),
        None => (shape.as_deref().and_then(Hosted::for_handle), false, None),
    };
    // Not on the card: parked in the PC's memory, the new texture is copied
    // from there ahead of the change's exchange.
    let restore = match (found, name, &hosted) {
        (false, Some(name), Some(hosted)) => store.ram.take(name, &r.key, hosted),
        _ => None,
    };
    let restored = restore.is_some();
    let found = found || restored;
    if let Some(op) = restore {
        OPS.lock().unwrap_or_else(|e| e.into_inner()).append([op]);
    }
    if shape.is_none() {
        premise(PLACE, || {
            format!(
                "the layout library knows no console layout of texinfo {:#x}'s description (class {:#x}): its levels \
                 are not uploaded",
                r.range.texinfo, r.range.class
            )
        });
    }
    let id = r.next_change;
    r.next_change += 1;
    r.target = first;
    r.changes.push_back(Change {
        id,
        first,
        new,
        shape,
        hosted,
        open: 0,
        issued: false,
        done: BTreeSet::new(),
        name,
        found,
        found_hashes,
        restored,
        hashes: Hashes::new(),
    });
}

/// The levels of `r`'s description.
fn levels_of(r: &Record) -> u32 {
    crate::texevents::handle_shape(&r.key, 0).map_or(0, |s| s.layout().desc.mips)
}

/// A handle for `range`, with a host texture of its levels being filled: the
/// change is open until [`issued`]. Never 0.
pub fn hand_out(range: &Range) -> u64 {
    add(if range.kind == Kind::Whole { HANDED_WHOLE } else { HANDED_IN_PLACE }, 1);
    let key = crate::resource::placed_desc_key(&range.desc);
    if range.content.is_none() && !range.cpu_read {
        let texinfo = range.texinfo;
        premise(KEPT_UNNAMED, || format!("texinfo {texinfo:#x} handed out with no name: its textures are not kept"));
    }
    let mut record = Record {
        range: *range,
        key,
        shown: None,
        shown_name: None,
        shown_whole: false,
        shown_hashes: None,
        target: range.first,
        changes: VecDeque::new(),
        next_change: 0,
        cpu_slices: BTreeMap::new(),
        cpu_image: None,
        loaded: None,
    };
    let mips = levels_of(&record);
    with_mips(|m| {
        open_change(&mut m.store, &mut record, range.first, (range.first, mips.max(range.first)));
        insert(m, record)
    })
}

/// `record` under a handle of its own: [`HANDLE`] (no record's) when every
/// index is in use.
fn insert(m: &mut Mips, record: Record) -> u64 {
    let index = match m.free.pop_front() {
        Some(i) => i,
        None if m.slots.len() < 1 << INDEX_BITS => {
            m.slots.push(Slot { generation: 1, record: None });
            m.slots.len() as u32 - 1
        }
        None => {
            premise(UNKNOWN, || "every handle index is in use: a handle of no record is handed out".into());
            let_go(&mut m.store, &record);
            return HANDLE;
        }
    };
    let slot = &mut m.slots[index as usize];
    slot.record = Some(record);
    handle_of(index, slot.generation)
}

/// The record of a mip handle, or the premise its use breaks ([`record`]'s,
/// or [`OTHER_KIND`] for a loaded handle).
fn mip_record(m: &mut Mips, handle: u64) -> Result<&mut Record, usize> {
    record(m, handle).and_then(|r| if r.loaded.is_some() { Err(OTHER_KIND) } else { Ok(r) })
}

/// `handle`'s record goes and its index is free: a handle used from now on
/// names no record. Its registry entry leaves with it
/// (`crate::texevents::handle_released`, under the handles' lock: a change
/// that completes on a worker finds the record gone, and shows nothing at
/// the handle again).
fn free(m: &mut Mips, handle: u64) {
    if recycle_slot(m, handle) {
        crate::texevents::handle_released(handle);
    }
}

fn recycle_slot(m: &mut Mips, handle: u64) -> bool {
    let Some((index, generation)) = parts(handle) else { return false };
    let Some(slot) = m.slots.get_mut(index as usize) else { return false };
    if slot.generation != generation || slot.record.is_none() {
        return false;
    }
    m.mover.forget(index);
    slot.record = None;
    slot.generation = slot.generation.wrapping_add(1).max(1);
    m.free.push_back(index);
    true
}

/// The in-place handle's level set becomes the levels from `first` on
/// (fewer than it holds: a growth, whose new levels' reads follow; more: a
/// drop, with no read). The change is open until [`issued`]; the handle
/// shows its levels as before until the change is complete. A change may be
/// opened while an earlier one of the handle still waits for its reads: they
/// complete in the order they were opened.
pub fn set_levels(handle: u64, first: u32) {
    with_mips(|m| {
        if let Err(kind) = mip_record(m, handle).map(|_| ()) {
            return premise(kind, || format!("set_levels({handle:#x}, {first})"));
        }
        let Ok(r) = record_in(&mut m.slots, handle) else { return };
        let before = r.target;
        add(if first < before { GROWN } else { SHRUNK }, 1);
        // A pending change disqualifies the slot. Two exchanges before
        // the next sweep can reuse a Hosted address within one generation.
        if r.changes.is_empty() && let Some((index, _)) = parts(handle) {
            m.mover.forget(index);
        }
        open_change(&mut m.store, r, first, (first, before.max(first)));
    });
}

/// Whether the front end makes the storage reads of the handle's open
/// change: not for one whose texture was found in the store (but with
/// [`kept_check`], which reads it to compare). A handle not known reads, as
/// before ([`read_into`] counts it).
pub fn wants_reads(handle: u64) -> bool {
    with_mips(|m| match mip_record(m, handle) {
        Ok(r) => kept_check() || !r.changes.back().is_some_and(|c| !c.issued && c.found),
        Err(_) => true,
    })
}

/// The front end made no read of `len` bytes for a change answered from
/// the store (counted).
pub fn not_read(len: u64) {
    add(READS_SAVED, 1);
    add(READ_BYTES_SAVED, len);
}

/// The destination of one read of the handle's open change: real memory of
/// `len` bytes, for the bytes the title's memory held from `offset` (from
/// the value of the memory field) on. The title's read is issued with this
/// address; the bytes that land in it are this module's. Never null: for a
/// handle not known, or with no open change, the bytes are dropped when they
/// have landed (counted, said once).
pub fn read_into(handle: u64, offset: u64, len: u64) -> *mut u8 {
    if len == 0 {
        return std::ptr::NonNull::<u8>::dangling().as_ptr();
    }
    add(READS, 1);
    add(READ_BYTES, len);
    with_mips(|m| {
        let mut check = None;
        let change = match mip_record(m, handle) {
            Err(kind) => {
                premise(kind, || format!("read_into({handle:#x}, {offset:#x}, {len:#x})"));
                None
            }
            Ok(r) => {
                if offset.saturating_add(len) > r.range.size {
                    let size = r.range.size;
                    premise(PLACE, || {
                        format!("a read {offset:#x}+{len:#x} of handle {handle:#x} runs past its range of {size:#x} bytes")
                    });
                }
                let (key, kind, shifted) = (r.key, r.range.kind, r.range.shifted);
                match r.changes.back_mut().filter(|c| !c.issued) {
                    // A change answered from the store: read only for the
                    // check, which the change does not wait for.
                    Some(c) if c.found => {
                        if let (true, Some(name), Some(shape), Some(hosted)) =
                            (kept_check(), c.name, c.shape.clone(), c.hosted.clone())
                        {
                            check = Some(Box::new(Check {
                                name,
                                key,
                                kind,
                                shifted,
                                first: c.first,
                                new: c.new,
                                shape,
                                hosted,
                                expected: c.found_hashes.clone(),
                            }));
                        } else {
                            premise(KEPT_READ, || {
                                format!("read_into({handle:#x}, {offset:#x}, {len:#x}) of a change answered from the store")
                            });
                        }
                        None
                    }
                    Some(c) => {
                        c.open += 1;
                        Some(c.id)
                    }
                    None => {
                        premise(NO_CHANGE, || format!("read_into({handle:#x}, {offset:#x}, {len:#x}) with no change open"));
                        None
                    }
                }
            }
        };
        let memory = Memory::zeroed(len as usize);
        let at = memory.at;
        m.buffers.insert(
            at as usize,
            Buffer { handle, change, offset, memory, landed: BTreeMap::new(), covered: 0, failed: false, check },
        );
        BUFFERS.fetch_add(1, Relaxed);
        at
    })
}

/// Every read of the handle's open change has been asked for
/// ([`read_into`]): the change is complete when they have all landed, at
/// once if there is none.
pub fn issued(handle: u64) {
    with_mips(|m| {
        if let Err(kind) = mip_record(m, handle).map(|_| ()) {
            return premise(kind, || format!("issued({handle:#x})"));
        }
        let Ok(r) = record_in(&mut m.slots, handle) else { return };
        match r.changes.iter_mut().rev().find(|c| !c.issued) {
            Some(c) => c.issued = true,
            None => return premise(NO_CHANGE, || format!("issued({handle:#x}) with no change open")),
        }
        advance(&mut m.store, handle, r);
    });
}

/// Whether a read into the handle is still to land (the title's question
/// before it releases or drops: `tex_mip_release_ready_q`,
/// `tex_mip_drop_ready_q` are true when this is false).
pub fn reads_pending(handle: u64) -> bool {
    with_mips(|m| match mip_record(m, handle) {
        Ok(r) => r.changes.iter().any(|c| c.open > 0),
        Err(kind) => {
            premise(kind, || format!("reads_pending({handle:#x})"));
            false
        }
    })
}

/// The handle is the title's no longer. Its texture is freed when no
/// submission in flight can read it and no slot shows it.
pub fn release(handle: u64) {
    with_mips(|m| {
        let pending = match mip_record(m, handle) {
            Ok(r) => r.changes.iter().any(|c| c.open > 0),
            Err(kind) => return premise(kind, || format!("release({handle:#x})")),
        };
        if pending {
            premise(UNLANDED, || format!("handle {handle:#x} released with reads still to land (dropped as they land)"));
        }
        add(RELEASED, 1);
        if let Ok(r) = record_in(&mut m.slots, handle) {
            let_go(&mut m.store, r);
        }
        free(m, handle);
    });
}

/// The store's textures `r` uses (its found changes', the one it shows) are
/// let go: those no other user holds are kept ([`Store::release`]).
fn let_go(store: &mut Store, r: &Record) {
    for c in r.changes.iter().filter(|c| c.found) {
        if let (Some(name), Some(hosted)) = (c.name, &c.hosted) {
            store.release(name, hosted);
        }
    }
    if let (Some(name), Some((_, _, hosted))) = (r.shown_name, &r.shown) {
        store.release(name, hosted);
    }
}

/// The title's view write for a texture whose memory field is a handle: the
/// arguments of the console's device method 0x230 as the title's view writer
/// built them (`resource` the texture's description, `desc` the view's, with
/// the handle where the address was: words 10 and 11), and the slot. The
/// slot is made at the next submission after the texture's copies; a handle
/// with no texture yet, or not known, gets a null slot.
///
/// # Safety
/// `resource` and `desc` are readable for the call; `slot` is a descriptor
/// slot the title owns, or 0.
pub unsafe extern "system" fn view(resource: *const [u32; 14], desc: *const [u32; 16], slot: u64) {
    if resource.is_null() || desc.is_null() {
        premise(UNKNOWN, || "a view of a handle with no description".into());
        return;
    }
    // SAFETY: the caller's descriptions.
    let (resource, desc) = unsafe { (resource.read_unaligned(), desc.read_unaligned()) };
    view_of(&resource, &desc, slot, false);
}

/// [`view`], also for device method 0x230 called with a handle
/// (`via_device`: a view writer the front end does not replace; counted).
pub(crate) fn view_of(resource: &[u32; 14], desc: &[u32; 16], slot: u64, via_device: bool) {
    let _zone = larp_tracy::zone_fine!("mips: a view of a handle");
    let handle = u64::from(desc[10]) | u64::from(desc[11]) << 32;
    add(if via_device { VIEWS_DEVICE } else { VIEWS }, 1);
    let first = crate::resource::first_mip(desc);
    with_mips(|m| match record(m, handle) {
        Err(kind) => premise(kind, || format!("a view of {handle:#x} at slot {slot:#x}")),
        Ok(r) => {
            if crate::resource::placed_desc_key(resource) != r.key {
                let (texinfo, class) = (r.range.texinfo, r.range.class);
                premise(OTHER_DESC, || {
                    format!(
                        "a view of handle {handle:#x} (texinfo {texinfo:#x}, class {class:#x}) with description \
                         {resource:x?}, not the handle's {:x?}",
                        r.key
                    )
                });
            }
            // Levels below those shown that a change still on its way
            // brings: the title swapped them in before their reads landed.
            if let Some((shown, ..)) = r.shown
                && first < shown
                && r.changes.iter().any(|c| c.first <= first)
            {
                premise(UNLANDED, || {
                    format!("a view of handle {handle:#x} from level {first}, whose reads have not all landed (shown from {shown})")
                });
            }
        }
    });
    if slot != 0 {
        crate::descriptor::write_mip_view(slot, View::Placed(false, *resource, *desc));
    }
}


/// Where a storage request's destination `[at, at + len)` lies.
pub enum Destination {
    /// In title memory (none of this module's).
    Title,
    /// Inside a transient buffer ([`read_into`]): written there, in the
    /// memory the hold keeps until the request has ended ([`landed`]).
    Buffer(Hold),
    /// At a handle, or partly inside a buffer: no memory to write (counted,
    /// said once).
    Refused,
}

/// Where the storage queue writes a request's bytes, asked when the request
/// is enqueued and kept with it to its end (`larp_hle` dstorage
/// `enqueue_request`, `into_destination`, [`landed`]): from then on the
/// request names the memory, so a buffer's memory is held from then on.
pub fn destination(at: usize, len: usize) -> Destination {
    if is_handle(at as u64) {
        premise(OUTSIDE, || format!("a read names {at:#x}+{len:#x}: a handle, as its destination"));
        return Destination::Refused;
    }
    if BUFFERS.load(Relaxed) == 0 {
        return Destination::Title;
    }
    let end = at.saturating_add(len);
    let found = with_mips(|m| {
        let before = m.buffers.range(..=at).next_back().filter(|&(&a, b)| a + b.memory.len > at);
        let after = m.buffers.range(at..end).next().filter(|&(&a, _)| a > at);
        match (before, after) {
            (Some((&a, b)), None) if end <= a + b.memory.len => {
                Some(Destination::Buffer(Hold { memory: b.memory.clone(), from: at - a, len }))
            }
            (None, None) => Some(Destination::Title),
            _ => None,
        }
    });
    found.unwrap_or_else(|| {
        premise(OUTSIDE, || format!("a read into {at:#x}+{len:#x} runs past a mip handle's buffer"));
        Destination::Refused
    })
}

/// Adds `[from, to)` to `landed` (a buffer's pieces landed: disjoint ranges,
/// start to end), joined with those it meets or touches: the bytes it adds
/// to those covered, and whether it meets bytes already landed.
fn cover(landed: &mut BTreeMap<usize, usize>, from: usize, to: usize) -> (usize, bool) {
    let joined: Vec<(usize, usize)> =
        landed.range(..=to).rev().take_while(|&(_, &end)| end >= from).map(|(&s, &e)| (s, e)).collect();
    let (mut start, mut end, mut before, mut twice) = (from, to, 0, false);
    for (s, e) in joined {
        landed.remove(&s);
        twice |= s < to && e > from;
        before += e - s;
        start = start.min(s);
        end = end.max(e);
    }
    landed.insert(start, end);
    (end - start - before, twice)
}

/// A storage request into `into` ended, `ok` or failed (`larp_hle`
/// dstorage, on the worker, before the status entry after it is written).
/// If that lies in a transient buffer, the bytes it names are landed; the
/// buffer whose every byte has then landed is detiled here and its uploads
/// queued, and the changes this completes are completed here. The request's
/// hold on the buffer's memory goes at the end.
pub fn landed(into: Destination, ok: bool) {
    landed_request(into, ok, None);
}

/// The scheduler's process-local read sequence is diagnostic only. A final
/// piece can prepare more bytes than this particular request supplied.
pub fn landed_request(into: Destination, ok: bool, request_seq: Option<u64>) {
    let Destination::Buffer(hold) = into else { return };
    if hold.len == 0 {
        return;
    }
    // The buffer, once all its bytes have landed, with what its change
    // needs for the detiling (or, a read for the check, the found texture).
    enum Work {
        Change { id: u64, shape: Arc<Shape>, hosted: Arc<Hosted>, new: (u32, u32), cpu: bool, image: Image, origin: (Kind, bool) },
        Check(Box<Check>, Image),
    }
    type Image = Option<(Option<larp_formats::texture::Layout>, u32)>;
    // Time the two lock acquisitions separately from their critical sections.
    let mut last = crate::cardzones::times().then(std::time::Instant::now);
    let mut split = || last.as_mut().map_or(0, |t| {
        let now = std::time::Instant::now();
        let us = now.saturating_duration_since(*t).as_micros() as u64;
        *t = now;
        us
    });
    let mut phases = [0u64; 6];
    let complete = with_mips(|m| {
        phases[0] = split();
        // The hold keeps the memory, so no other buffer starts at its
        // address: the entry there, if any, is the hold's buffer. None: every
        // byte of it had landed before, all this request's among them.
        let start = hold.memory.at as usize;
        let (from, len) = (hold.from, hold.len);
        let Some(b) = m.buffers.get_mut(&start) else {
            premise(OUTSIDE, || {
                format!("a request of {len:#x} bytes at {from:#x} of a buffer at {start:#x} landed after all its bytes had")
            });
            return None;
        };
        let size = b.memory.len;
        if from + len > size {
            // (Not by `destination`, which refuses it: its bytes are not
            // counted.)
            let handle = b.handle;
            premise(OUTSIDE, || {
                format!("a request of {len:#x} bytes at {from:#x} of handle {handle:#x}'s buffer of {size:#x} runs past it")
            });
            return None;
        }
        let (added, twice) = cover(&mut b.landed, from, from + len);
        b.covered += added;
        b.failed |= !ok;
        if twice {
            let handle = b.handle;
            premise(OUTSIDE, || {
                format!(
                    "a request of {len:#x} bytes at {from:#x} of handle {handle:#x}'s buffer of {size:#x} brings bytes \
                     that had landed (requests that overlap): counted once"
                )
            });
        }
        if b.covered < size {
            return None;
        }
        let mut b = m.buffers.remove(&start)?;
        BUFFERS.fetch_sub(1, Relaxed);
        let handle = b.handle;
        if b.failed {
            premise(UNLANDED, || format!("a read into handle {handle:#x}'s buffer failed: its levels are not uploaded"));
        }
        // A read for the check alone: compared whether the handle lives or
        // not, with no change to wait for it.
        if let Some(check) = b.check.take() {
            if b.failed {
                return None;
            }
            let image = (check.shifted && check.first > 0).then(|| (shifted_layout(&check.key, check.first), check.first));
            return Some((b, Work::Check(check, image)));
        }
        let Ok(r) = record_in(&mut m.slots, handle) else { return None };
        let id = b.change?;
        // A completed CPU image is immutable for the life of the handle.
        let cpu = r.range.cpu_read && r.cpu_image.is_none();
        let origin = (r.range.kind, r.range.shifted);
        let c = r.changes.iter_mut().find(|c| c.id == id)?;
        if let (Some(shape), Some(hosted), false) = (c.shape.clone(), c.hosted.clone(), b.failed) {
            let image = (r.range.shifted && c.first > 0).then(|| (shifted_layout(&r.key, c.first), c.first));
            return Some((b, Work::Change { id, shape, hosted, new: c.new, cpu, image, origin }));
        }
        // (Nothing to detile: the change goes on without it.)
        c.open -= 1;
        advance(&mut m.store, handle, r);
        None
    });
    phases[1] = split();
    let Some((b, work)) = complete else {
        note_landing(phases, false, DetileSample { request_seq, ..Default::default() });
        return;
    };
    let handle = b.handle;
    let shifted_image = |image: Image| match image {
        Some((Some(layout), first)) => Some((layout, first)),
        Some((None, first)) => {
            premise(PLACE, || {
                format!(
                    "the layout library knows no console layout of handle {handle:#x}'s description shifted to level \
                     {first}: its read is detiled by the full one"
                )
            });
            None
        }
        None => None,
    };
    // SAFETY: every byte of it has landed.
    let bytes = unsafe { b.memory.bytes() };
    let mut detail = DetileSample { request_seq, ..Default::default() };
    let (id, d, shape, new, origin) = match work {
        Work::Check(check, image) => {
            let image = shifted_image(image);
            let d = detile(&check.shape, &check.hosted, check.new, b.offset, bytes, false, image.as_ref(), DETILED_BYTES, true, false, None);
            // (Its upload is not queued: the found texture stays as it is.)
            compare(&check, handle, &d.hashes);
            return;
        }
        Work::Change { id, shape, hosted, new, cpu, image, origin } => {
            let image = shifted_image(image);
            let timed = crate::cardzones::times();
            let before = timed.then(|| {
                detail.start_frame = crate::frame::current();
                detail.upload.request_seq = request_seq;
                worker_cpu_us()
            }).flatten();
            let d = detile(&shape, &hosted, new, b.offset, bytes, cpu, image.as_ref(), DETILED_BYTES,
                kept_check(), request_seq.is_some(), timed.then_some(&mut detail));
            if let Some(start) = before {
                detail.cpu_us = worker_cpu_us().and_then(|end| end.checked_sub(start));
            }
            phases[2] = split();
            make_early(&hosted, d.upload.is_some());
            (id, d, shape, new, origin)
        }
    };
    if d.misplaced {
        let (offset, size) = (b.offset, b.memory.len);
        premise(PLACE, || {
            format!(
                "a read {offset:#x}+{size:#x} of handle {handle:#x} does not hold whole the levels {}..{} it brings where \
                 the layout puts them (size {:#x}, slice size {:#x}, {} slices, {:?}, thick {}, {} samples): what it \
                 does not hold whole is not uploaded",
                new.0,
                new.1,
                shape.layout().size,
                shape.layout().slice_size,
                shape.layout().slices,
                shape.layout().desc.dimension,
                shape.layout().thick,
                shape.layout().desc.samples,
            )
        });
    }
    // The buffer goes here, its bytes in upload memory: the map's reference
    // to its memory with it, which the memory outlives while a request still
    // holds it.
    drop(b);
    phases[3] = split();
    with_mips(|m| {
        phases[4] = split();
        let Ok(r) = record_in(&mut m.slots, handle) else { return };
        // Queued under the handles' lock, before a completion it allows.
        if let Some(upload) = d.upload {
            queue([upload]);
            detail.upload_queued = true;
        }
        if r.range.cpu_read && r.cpu_image.is_none() {
            // A concurrent landing may already have assembled the image.
            for (slice, image) in d.cpu {
                r.cpu_slices.insert(slice, image);
            }
            r.cpu_image = cpu_image_of(r, &shape);
        }
        let Some(c) = r.changes.iter_mut().find(|c| c.id == id) else { return };
        c.done.extend(d.done);
        c.hashes.extend(d.hashes.into_iter().map(|(piece, hash)| (piece, (hash, origin.0, origin.1))));
        c.open -= 1;
        advance(&mut m.store, handle, r);
    });
    phases[5] = split();
    note_landing(phases, true, detail);
}

static REFILL_HITS: AtomicU64 = AtomicU64::new(0);
static REFILL_MISSES: AtomicU64 = AtomicU64::new(0);

// Lock wait, bookkeeping, prepare/detile, make/cleanup, lock wait, queue/advance.
static SLOW_LANDING: Mutex<Option<(u64, [u64; 6], bool, DetileSample)>> = Mutex::new(None);

#[derive(Default)]
struct DetileSample {
    request_seq: Option<u64>,
    upload_queued: bool,
    start_frame: u64,
    thread: u32,
    cpu_us: Option<u64>,
    source: u64,
    parts: usize,
    layout_us: u64,
    upload: crate::texevents::UploadSample,
    upload_us: u64,
    convert_us: u64,
    cpu_copy_us: u64,
    shared_slices: usize,
}

// Coarse thread CPU time, only for comparing large wall-time spikes.
// A failure is unknown; never treat it as a zero-cost landing.
fn worker_cpu_us() -> Option<u64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentThread, GetThreadTimes}};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: this live thread and four distinct, writable output slots.
    let ok = unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) };
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    (ok != 0).then(|| (ticks(user) + ticks(kernel)) / 10)
}

fn note_landing(us: [u64; 6], final_piece: bool, mut detail: DetileSample) {
    let total = us.iter().sum::<u64>();
    if total >= 10_000 && let Ok(mut peak) = SLOW_LANDING.try_lock()
        && peak.as_ref().is_none_or(|(_, p, _, _)| total > p.iter().sum::<u64>())
    {
        detail.thread = crate::host::thread_id();
        *peak = Some((crate::frame::current(), us, final_piece, detail));
    }
}

/// A change's host texture is made on the storage worker that detiled a
/// read of it ([`landed`]), with no lock of the handles' held, if the read
/// brought an upload into it. Otherwise the texture thread may prepare it
/// during a backlog ([`prepare_waiting`]). The drain makes any still needed
/// on the submitting thread (`Host::mips_send`), where placing
/// a texture can make a heap: Test #14's A/B had there 28 textures a frame
/// (median, 1.2 ms) without this and 8 (0.3 ms) with it, the textures phase's
/// 90th percentile 7.5 ms against 4.9. (Counted as the texture thread's
/// making, `crate::texevents::Maker::Thread`.)
fn make_early(hosted: &Hosted, upload: bool) {
    if made_early(upload) {
        let _ = hosted.texture(crate::texevents::Maker::Thread);
    }
}

/// Whether [`make_early`] makes the texture.
fn made_early(upload: bool) -> bool {
    upload
}

#[cfg(test)]
mod early_tests {
    use super::made_early;

    #[test]
    fn a_change_s_texture_is_made_early_only_for_an_upload() {
        assert!(made_early(true));
        // A read that brought nothing detiled into it: left to the drain.
        assert!(!made_early(false));
    }
}

/// `D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`.
const PLACEMENT: u64 = 512;

/// What a buffer's detiling made.
struct Detiled {
    upload: Option<Op>,
    /// The upload memory's mapping, from the start of its buffer (the
    /// footprints' offsets are from there): null with no upload.
    base: *const u8,
    /// The pieces detiled, (level, slice).
    done: Vec<(u32, u32)>,
    /// A level the change brings lies partly in the buffer, or none whole.
    misplaced: bool,
    /// Level 0's slices as plain images, for [`cpu_image`].
    cpu: Vec<(u32, Vec<u8>)>,
    /// Asked for ([`kept_check`]): a hash of each piece detiled, (level,
    /// slice).
    hashes: Vec<((u32, u32), u64)>,
}

/// A hash of a piece detiled into upload memory at `data` (its footprint's
/// offset from there): the bytes of its rows, not the rows' padding.
///
/// # Safety
/// `data` holds the footprint.
unsafe fn piece_hash(data: *const u8, f: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT, rows: u32, row_bytes: u64) -> u64 {
    let mut h = blake3::Hasher::new();
    let (rows, pitch) = (rows as usize, f.Footprint.RowPitch as usize);
    for row in 0..f.Footprint.Depth as usize * rows {
        // SAFETY: the caller's.
        h.update(unsafe { std::slice::from_raw_parts(data.add(f.Offset as usize + row * pitch), row_bytes as usize) });
    }
    let bytes = h.finalize();
    u64::from_le_bytes(bytes.as_bytes()[..8].try_into().expect("eight bytes"))
}

/// The console layout of the description `key` shifted to start at level
/// `first`, as the title shifts it (`desc_rewrite_texture_srv_mip_range`
/// 0x144ECC6C6: the width and the height shifted right by `first`, `first`
/// levels fewer).
fn shifted_layout(key: &[u32; 14], first: u32) -> Option<larp_formats::texture::Layout> {
    let mut k = *key;
    let width = ((u64::from(k[5]) << 32) | u64::from(k[4])) >> (first & 0x3F);
    k[4] = width as u32;
    k[5] = (width >> 32) as u32;
    k[6] >>= first & 0x1F;
    let levels = ((k[7] >> 16) as u16).wrapping_sub(first as u16);
    k[7] = (k[7] & 0xFFFF) | (u32::from(levels) << 16);
    crate::resource::placed_layout(&k)
}

/// Where the layout puts level `level` of slice `slice` in the range's
/// image: `[start, end)`.
fn place(layout: &larp_formats::texture::Layout, level: u32, slice: u32) -> (u64, u64) {
    let m = &layout.mips[level as usize];
    let start = u64::from(slice) * layout.slice_size + m.offset;
    let extent = match m.tail {
        Some(_) => layout.alignment,
        None => u64::from(m.pitch) * u64::from(m.rows) * u64::from(layout.desc.element_bytes),
    };
    (start, start + extent)
}

/// The subresource of `hosted` (of `shape`) that holds title level `level`
/// of slice `slice`, if it holds it.
fn subresource(shape: &Shape, hosted: &Hosted, level: u32, slice: u32) -> Option<u32> {
    let (base, held) = shape.levels();
    if level < held.max(base) {
        return None;
    }
    let d = hosted.desc();
    let mips = u32::from(d.MipLevels).max(1);
    let slices = if d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(d.DepthOrArraySize).max(1) };
    (level - base < mips && slice < slices).then_some(slice * mips + level - base)
}

/// The footprint of subresource `sub` of a texture of description `d`, its
/// rows, the bytes of a row with no padding, and its bytes.
fn footprint(d: &D3D12_RESOURCE_DESC, sub: u32) -> Option<(D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32, u64, u64)> {
    let host = crate::host::host()?;
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let (mut rows, mut row_bytes, mut bytes) = (0u32, 0u64, 0u64);
    // SAFETY: outputs for one subresource.
    unsafe {
        host.device.GetCopyableFootprints(
            d,
            sub,
            1,
            0,
            Some(&mut footprint),
            Some(&mut rows),
            Some(&mut row_bytes),
            Some(&mut bytes),
        );
    }
    (bytes != u64::MAX && bytes > 0).then_some((footprint, rows, row_bytes, bytes))
}

/// `layout` with the levels `pieces` names of slice `slice` placed where they
/// lie in a buffer that holds the range's image from `offset`, `len` bytes:
/// one slice of the buffer's size, those levels at their offsets in it (the
/// others at 0, never detiled from it). Its detiling of a level reads the
/// level's bytes where the full layout's would read them in the image.
fn relocate_slice(
    r: &mut larp_formats::texture::Layout,
    layout: &larp_formats::texture::Layout,
    slice: u32,
    offset: u64,
    len: u64,
    pieces: &[(u32, u32)],
    shift: u32,
) {
    r.slices = 1;
    r.slice_size = len;
    r.size = len;
    for (level, m) in r.mips.iter_mut().enumerate() {
        // Only parts is re-sorted. Pieces stay in (level, slice) order.
        m.offset = if pieces.binary_search(&(level as u32 + shift, slice)).is_ok() {
            place(layout, level as u32, slice).0 - offset
        } else {
            0
        };
    }
}

/// Detiles the levels of `new` whose bytes lie whole in a buffer holding the
/// range's image from `offset` (`bytes`) into upload memory, as uploads into
/// `hosted`, of `shape`. A buffer that holds the whole image is detiled by
/// the layout as it is, whatever its kind (a volume's one level set, read
/// whole). A buffer that holds a part of it is cut by the levels' places,
/// for which the layout's slices must be the title's: one after the other,
/// every level of a slice in it (not 3D, thick or several samples).
///
/// `image`: the layout the range's bytes are in and the title level its
/// level 0 is, where that is not the texture's own ([`Range::shifted`]).
/// The bytes detiled are counted in `count`. With `hashes`, each piece
/// detiled is hashed ([`Detiled::hashes`]).
#[allow(clippy::too_many_arguments)]
fn detile(
    shape: &Shape,
    hosted: &Arc<Hosted>,
    new: (u32, u32),
    offset: u64,
    bytes: &[u8],
    cpu: bool,
    image: Option<&(larp_formats::texture::Layout, u32)>,
    count: usize,
    hashes: bool,
    worker: bool,
    mut sample: Option<&mut DetileSample>,
) -> Detiled {
    let begin = sample.as_ref().map(|_| crate::host::now_us());
    let _zone = larp_tracy::zone!("mips: detile a read");
    let mut d = Detiled {
        upload: None,
        base: std::ptr::null(),
        done: Vec::new(),
        misplaced: false,
        cpu: Vec::new(),
        hashes: Vec::new(),
    };
    let (layout, shift) = match image {
        Some((layout, shift)) => (layout, *shift),
        None => (shape.layout(), 0),
    };
    let three_d = layout.desc.dimension == larp_formats::texture::Dimension::Tex3d;
    let len = bytes.len() as u64;
    let end = offset + len;
    let whole = offset == 0 && len >= layout.size;
    if !whole && (layout.thick || three_d || layout.desc.samples != 1) {
        d.misplaced = true;
        return d;
    }
    let slices = if three_d { 1 } else { layout.slices };
    let mut pieces = Vec::new();
    for level in new.0.max(shift)..new.1.min(layout.desc.mips + shift) {
        for slice in 0..slices {
            if whole {
                pieces.push((level, slice));
                continue;
            }
            let (a, b) = place(layout, level - shift, slice);
            if a >= offset && b <= end {
                pieces.push((level, slice));
            } else if a < end && b > offset {
                d.misplaced = true;
            }
        }
    }
    if pieces.is_empty() {
        d.misplaced = true;
        return d;
    }
    // Each piece's footprint in the upload memory, from its start.
    let mut parts = Vec::with_capacity(pieces.len());
    let mut total = 0u64;
    for &(level, slice) in &pieces {
        let Some(sub) = subresource(shape, hosted, level, slice) else {
            d.misplaced = true;
            continue;
        };
        let Some((mut f, rows, row_bytes, n)) = footprint(hosted.desc(), sub) else {
            d.misplaced = true;
            continue;
        };
        let Some(start) = total.checked_next_multiple_of(PLACEMENT) else {
            d.misplaced = true;
            return d;
        };
        let Some(end) = start.checked_add(n) else {
            d.misplaced = true;
            return d;
        };
        f.Offset = start;
        total = end;
        parts.push((level, slice, sub, f, rows, row_bytes));
    }
    if parts.is_empty() {
        return d;
    }
    let reserve = sample.as_deref_mut().map(|s| {
        let now = crate::host::now_us();
        s.source = len;
        s.parts = parts.len();
        s.layout_us = now.saturating_sub(begin.unwrap_or(now));
        now
    });
    let memory = crate::texevents::upload_memory(total, worker, sample.as_deref_mut().map(|s| &mut s.upload));
    if let (Some(s), Some(start)) = (sample.as_deref_mut(), reserve) {
        s.upload_us = crate::host::now_us().saturating_sub(start);
        if s.upload.refill_hit {
            REFILL_HITS.fetch_add(1, Relaxed);
        } else if s.upload.refill_waited {
            REFILL_MISSES.fetch_add(1, Relaxed);
        }
    }
    let Some((buffer, at, data)) = memory else {
        add(NO_UPLOAD, 1);
        return d;
    };
    let mut copies = Vec::with_capacity(parts.len());
    // The footprint offsets above stay in level-major order. Group only
    // the work by (slice, level), as the former ordered set + filters did.
    // One scratch vector per read, no per-slice scan of all footprints.
    if slices > 1 {
        parts.sort_unstable_by_key(|p| (p.1, p.0));
    }
    let mut detile_parts = Vec::new();
    // Partial reads rewrite every mip offset before reusing this layout.
    let mut scratch = (!whole).then(|| (*layout).clone());
    for these in parts.chunk_by(|a, b| a.1 == b.1) {
        let slice = these[0].1;
        // (The title's slice in the layout as it is; the one slice of a
        // relocated one.)
        // Whole reads already use the full layout. Borrow it instead of
        // cloning its mip metadata once per array/cube slice.
        let (r, in_layout) = if let Some(tmp) = scratch.as_mut() {
            relocate_slice(tmp, layout, slice, offset, len, &pieces, shift);
            (&*tmp, 0)
        } else {
            (layout, slice)
        };
        detile_parts.clear();
        detile_parts.extend(these.iter().map(|&(mip, _, _, footprint, rows, _)| {
            crate::texture::Part { mip: mip - shift, slice: in_layout, footprint, rows }
        }));
        // For a CPU-readable image, detile level zero into ordinary RAM
        // first. Its active rows can feed the upload without reading back
        // through write-combined memory or walking the tiled surface twice.
        let mut image = None;
        let mut reuse = false;
        if cpu && let Some(part) = these.iter().find(|p| p.0 == 0) {
            let copy = sample.as_ref().map(|_| crate::host::now_us());
            let m = &layout.mips[0];
            let row = m.width as usize * layout.desc.element_bytes as usize;
            if let Some(len) = row.checked_mul(m.height as usize).filter(|&n| n <= isize::MAX as usize) {
                let mut tight = vec![0u8; len];
                if r.detile(bytes, 0, in_layout, &mut tight, row, len).is_ok() {
                    reuse = m.depth == 1 && part.3.Footprint.Depth == 1
                        && part.4 == m.height && part.5 == row as u64
                        && row != 0 && row <= part.3.Footprint.RowPitch as usize;
                    image = Some(tight);
                }
            }
            if let (Some(s), Some(start)) = (sample.as_deref_mut(), copy) {
                s.cpu_copy_us += crate::host::now_us().saturating_sub(start);
            }
        }
        let convert = sample.as_ref().map(|_| crate::host::now_us());
        let tight = if reuse { image.as_deref() } else { None };
        let ok = crate::texture::detile_slice(r, bytes, data, total, &detile_parts, tight);
        if let (Some(s), Some(start)) = (sample.as_deref_mut(), convert) {
            s.convert_us += crate::host::now_us().saturating_sub(start);
            s.shared_slices += usize::from(ok && reuse);
        }
        if !ok {
            add(NOT_DETILED, 1);
            continue;
        }
        for &(level, slice, sub, f, rows, row_bytes) in these {
            d.done.push((level, slice));
            if hashes {
                // SAFETY: the upload memory holds the footprint, written by
                // the detiling just now.
                d.hashes.push(((level, slice), unsafe { piece_hash(data, &f, rows, row_bytes) }));
            }
            add(count, u64::from(f.Footprint.RowPitch) * u64::from(rows) * u64::from(f.Footprint.Depth));
            let mut f = f;
            f.Offset += at;
            copies.push((sub, f));
        }
        if let Some(image) = image {
            d.cpu.push((slice, image));
        }
    }
    if !copies.is_empty() {
        d.upload = Some(Op::Upload { into: hosted.clone(), buffer, copies: Copies::Owned(copies), from_slab: false });
        d.base = data.wrapping_sub(at as usize).cast_const();
    }
    d
}

/// The plain image of level 0 of `r` (of `shape`'s layout), once each of its
/// slices was detiled.
fn cpu_image_of(r: &mut Record, shape: &Shape) -> Option<CpuImage> {
    let layout = shape.layout();
    if (r.cpu_slices.len() as u32) < layout.slices {
        return None;
    }
    let m = layout.mips.first()?;
    let slices = std::mem::take(&mut r.cpu_slices);
    let bytes = if slices.len() == 1 {
        slices.into_values().next()?
    } else {
        slices.into_values().flatten().collect::<Vec<u8>>()
    };
    Some(CpuImage {
        bytes: bytes.into(),
        width: layout.desc.width,
        height: layout.desc.height,
        depth: layout.slices,
        row_bytes: m.width * layout.desc.element_bytes,
        rows: m.height,
    })
}

/// Completes `r`'s changes that are complete, oldest first: each only once
/// the one before it is.
fn advance(store: &mut Store, handle: u64, r: &mut Record) {
    while r.changes.front().is_some_and(|c| c.issued && c.open == 0) {
        let Some(c) = r.changes.pop_front() else { break };
        complete(store, handle, r, c);
    }
}

/// The change `c` of `handle` is complete: the levels it keeps are copied on
/// the card from the texture the handle shows into its own, which the
/// handle shows from now on, and the drain makes the slots showing the
/// handle again after those copies. Its texture enters the store if it
/// holds every piece of its levels; the texture shown before is let go
/// ([`Store::release`]). A change found in the store shows its texture with
/// no copy (module comment, "Kept textures": the order).
fn complete(store: &mut Store, handle: u64, r: &mut Record, c: Change) {
    let (Some(shape), Some(hosted)) = (c.shape, c.hosted) else { return };
    if c.restored {
        // Every level from its first, copied from the PC's memory: shown,
        // and the store's as a texture read whole.
        exchange(handle, r, c.first, shape.clone(), hosted.clone(), Vec::new());
        let indexed = c.name.filter(|&name| store.enter(name, r.key, &hosted, None));
        if let (Some(old_name), Some((_, _, old))) = (r.shown_name, &r.shown) {
            store.release(old_name, old);
        }
        r.shown = Some((c.first, shape, hosted));
        (r.shown_name, r.shown_whole, r.shown_hashes) = (indexed, true, None);
        return;
    }
    if c.found {
        let Some(name) = c.name else { return };
        // The texture it shows already: the change's hold is let go.
        if r.shown.as_ref().is_some_and(|(_, _, h)| Arc::ptr_eq(h, &hosted)) {
            store.release(name, &hosted);
            return;
        }
        exchange(handle, r, c.first, shape.clone(), hosted.clone(), Vec::new());
        if let (Some(old_name), Some((_, _, old))) = (r.shown_name, &r.shown) {
            store.release(old_name, old);
        }
        r.shown = Some((c.first, shape, hosted));
        (r.shown_name, r.shown_whole, r.shown_hashes) = (Some(name), true, c.found_hashes);
        return;
    }
    let layout = shape.layout();
    let slices = if layout.desc.dimension == larp_formats::texture::Dimension::Tex3d { 1 } else { layout.slices };
    let missing = (c.new.0..c.new.1.min(layout.desc.mips))
        .flat_map(|level| (0..slices).map(move |slice| (level, slice)))
        .filter(|p| !c.done.contains(p))
        .count();
    if missing > 0 {
        premise(PLACE, || {
            format!(
                "handle {handle:#x}: {missing} of the (level, slice) pieces of levels {}..{} it brings were in no read \
                 whole: not uploaded",
                c.new.0, c.new.1
            )
        });
    }
    // The levels it holds already, with nothing brought: no change.
    if c.new.0 == c.new.1 && r.shown.as_ref().is_some_and(|(first, ..)| *first == c.first) {
        return;
    }
    // Whether it will hold every piece of its levels, and their hashes.
    let mut whole = missing == 0;
    let mut hashes = c.hashes;
    let mut ops = Vec::new();
    let kept: Vec<u32> = (c.first..layout.desc.mips).filter(|l| !(c.new.0..c.new.1).contains(l)).collect();
    if !kept.is_empty() {
        match &r.shown {
            Some((_, old_shape, old)) => {
                whole &= r.shown_whole;
                let mut subresources = Vec::new();
                let mut lacking = 0;
                let mut bytes = 0;
                for &level in &kept {
                    for slice in 0..slices {
                        match (subresource(old_shape, old, level, slice), subresource(&shape, &hosted, level, slice)) {
                            (Some(from), Some(to)) => {
                                subresources.push((from, to));
                                bytes += footprint(hosted.desc(), to).map_or(0, |f| f.3);
                                if let Some(&h) = r.shown_hashes.as_ref().and_then(|h| h.get(&(level, slice))) {
                                    hashes.insert((level, slice), h);
                                }
                            }
                            _ => lacking += 1,
                        }
                    }
                }
                if lacking > 0 {
                    whole = false;
                    premise(PLACE, || format!("handle {handle:#x}: {lacking} pieces of the levels it keeps are not in its texture"));
                }
                add(CARD_COPIES, subresources.len() as u64);
                add(CARD_BYTES, bytes);
                if !subresources.is_empty() {
                    ops.push(Op::Copy { from: old.clone(), into: hosted.clone(), subresources, moved: false });
                }
            }
            None => {
                whole = false;
                premise(PLACE, || {
                    format!("handle {handle:#x} keeps levels {kept:?} it never held (its first change brought none): not uploaded")
                });
            }
        }
    }
    exchange(handle, r, c.first, shape.clone(), hosted.clone(), ops);
    let hashes = kept_check().then(|| Arc::new(hashes));
    let indexed = match c.name {
        Some(name) if whole => store.enter(name, r.key, &hosted, hashes.clone()).then_some(name),
        _ => None,
    };
    if let (Some(old_name), Some((_, _, old))) = (r.shown_name, &r.shown) {
        store.release(old_name, old);
    }
    r.shown = Some((c.first, shape, hosted));
    (r.shown_name, r.shown_whole, r.shown_hashes) = (indexed, whole, hashes);
}

/// `hosted` (of `shape`, from title level `first`) is `handle`'s texture
/// from now on, after `ops`: the registry's entry and the ops under the
/// queue's lock, so a drain takes both or neither (its making of the
/// handle's slots finds the new entry). A texture no drain has sent waits
/// behind the handle's entry until the drain that takes these ops has
/// sent them (`crate::texevents::handle_shows`, `handle_sent`): that drain
/// finds it waiting, as the registry has it before the ops are queued.
fn exchange(handle: u64, r: &Record, first: u32, shape: Arc<Shape>, hosted: Arc<Hosted>, mut ops: Vec<Op>) {
    ops.push(Op::Shows { handle, hosted: hosted.clone(), loaded: r.loaded.is_some() });
    add(EXCHANGED, 1);
    let mut queued = OPS.lock().unwrap_or_else(|e| e.into_inner());
    crate::texevents::handle_shows(handle, r.key, first, shape, hosted, None);
    queued.append(ops);
}

/// A plain image of a texture's level ([`cpu_image`]: level 0;
/// [`level_image`]: the level asked for): tight rows (of blocks for a
/// block-compressed format), slices in order.
#[derive(Clone, Debug)]
pub struct CpuImage {
    pub bytes: std::sync::Arc<[u8]>,
    /// The level's width and height in texels, and its depth (a volume's)
    /// or slices.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    /// The bytes of one row (of blocks) in `bytes`, and the rows of a slice.
    pub row_bytes: u32,
    pub rows: u32,
}

/// The plain image of level 0 kept for a handle handed out with
/// [`Range::cpu_read`]; none while level 0 has not been detiled for it.
pub fn cpu_image(handle: u64) -> Option<CpuImage> {
    with_mips(|m| match mip_record(m, handle) {
        Ok(r) => r.cpu_image.clone(),
        Err(kind) => {
            premise(kind, || format!("cpu_image({handle:#x})"));
            None
        }
    })
}

// ---------------------------------------------------------------------------
// Kept textures (module comment).

/// Frames after a drop when its bytes are taken to be free space of the
/// heaps by the allocator's own count: the slots that showed the texture keep it for up to
/// `crate::texevents`' two frames of linger, and its memory goes when the
/// submissions running at the drop have finished (`crate::host::retire`).
const GOING_FRAMES: u64 = 3;

/// A texture of the store.
struct Stored {
    hosted: Arc<Hosted>,
    /// The description it is of: a name found with another is not taken.
    key: [u32; 14],
    /// The handles that show it and the open changes that took it; none:
    /// kept, at `since` in [`Store::kept`], of `bytes`.
    users: u32,
    since: u64,
    bytes: u64,
    /// The frame it was kept at ([`in_grace`]).
    kept_frame: u64,
    /// Where its memory lies while it is kept, with the giving back
    /// (`crate::texheap::release_on`): the heap that goes back with it.
    piece: Option<crate::texheap::Piece>,
    /// With [`kept_check`]: its pieces' hashes.
    hashes: Option<Arc<Hashes>>,
}

fn sparse_victims(kept: &BTreeMap<u64, Name>, sparse: impl Fn(&Name) -> bool) -> Vec<(u64, Name)> {
    kept.iter().filter(|(_, name)| sparse(name)).map(|(&at, &name)| (at, name)).collect()
}

// Account together only drops that retire under the exact same two clocks.
fn record_drop(going: &mut VecDeque<(u64, u64, u64)>, started: u64, frame: u64, bytes: u64) {
    if let Some((last, at, total)) = going.back_mut()
        && (*last, *at) == (started, frame)
        && let Some(sum) = total.checked_add(bytes)
    {
        *total = sum;
        return;
    }
    going.push_back((started, frame, bytes));
}

#[test]
fn sparse_then_oldest_matches_full_order_and_retirement_boundaries() {
    let kept: BTreeMap<_, _> = (0..8).map(|i| (11 * i as u64, Name { path: 1, index: i, first: 0 })).collect();
    for mask in 0..256u32 {
        let sparse = |n: &Name| mask & (1 << n.index) != 0;
        let mut expected: Vec<_> = kept.iter().map(|(&k, &v)| (k, v)).collect();
        expected.sort_unstable_by_key(|(k, v)| (!sparse(v), *k));
        let mut actual = sparse_victims(&kept, sparse);
        let mut rest = kept.clone();
        for (k, _) in &actual {
            rest.remove(k);
        }
        actual.extend(rest);
        assert_eq!(actual, expected);
    }
    let mut q = VecDeque::new();
    for (started, frame, bytes) in [(4, 8, 1), (4, 8, 2), (5, 8, 4), (5, 9, 8)] {
        record_drop(&mut q, started, frame, bytes);
    }
    assert_eq!(q, [(4, 8, 3), (5, 8, 4), (5, 9, 8)]);
}

/// Counts change under the same lock as Store::kept. Occupancy, unlike
/// kept bytes, must be read from the allocator at each trim.
#[derive(Default)]
struct KeptHeaps {
    units: crate::host::FastMap<u64, Unit>,
    occupancy: HeapRead,
}

/// Scratch only. Every caller replaces the keys and reads fresh live bytes.
#[derive(Default)]
struct HeapRead {
    keys: Vec<u64>,
    live: Vec<u64>,
}

impl HeapRead {
    fn read(&mut self, keys: impl Iterator<Item = u64>) -> (&[u64], &[u64]) {
        self.keys.clear();
        self.keys.extend(keys);
        self.live.clear();
        self.live.resize(self.keys.len(), 0);
        if !self.keys.is_empty() {
            crate::texheap::live(&self.keys, &mut self.live);
        }
        (&self.keys, &self.live)
    }
}

impl KeptHeaps {
    fn add(&mut self, piece: Option<crate::texheap::Piece>) {
        let Some(p) = piece else { return };
        let u = self.units.entry(p.unit).or_insert(Unit { unit: p.unit, size: p.size, kept: 0, live: 0 });
        debug_assert_eq!(u.size, p.size);
        u.kept += p.bytes;
    }

    fn remove(&mut self, piece: Option<crate::texheap::Piece>) {
        let Some(p) = piece else { return };
        let std::collections::hash_map::Entry::Occupied(mut entry) = self.units.entry(p.unit) else {
            debug_assert!(false, "unindexed kept texture");
            return;
        };
        let u = entry.get_mut();
        debug_assert!(u.kept >= p.bytes);
        u.kept = u.kept.saturating_sub(p.bytes);
        if u.kept == 0 {
            // The allocator can reuse this address for a different heap.
            entry.remove();
        }
    }

    fn refresh(&mut self) {
        let (keys, live) = self.occupancy.read(self.units.keys().copied());
        for (key, &live) in keys.iter().zip(live) {
            if let Some(u) = self.units.get_mut(key) {
                u.live = live;
            }
        }
    }
}

#[test]
fn kept_heap_tracks_partial_reuse_and_forgets_recycled_addresses() {
    use crate::texheap::Piece;
    let mut heaps = KeptHeaps::default();
    let a = Some(Piece { unit: 3, size: 64, bytes: 8 });
    let b = Some(Piece { unit: 3, size: 64, bytes: 16 });
    heaps.add(None);
    heaps.add(a);
    heaps.add(b);
    heaps.remove(None);
    assert_eq!(heaps.units[&3].kept, 24);
    heaps.remove(a);
    assert_eq!(heaps.units[&3].kept, 16);
    heaps.remove(b);
    assert!(heaps.units.is_empty());
    heaps.add(Some(Piece { unit: 3, size: 32, bytes: 4 }));
    let u = heaps.units[&3];
    assert_eq!((u.kept, u.live, u.size), (4, 0, 32));
}

#[test]
fn repeated_release_and_stale_victims_cannot_charge_or_evict_a_reused_name() {
    let mut store = Store::default();
    let name = Name { path: 2, index: 3, first: 1 };
    let hosted = crate::texevents::test_hosted();
    let key = [0; 14];
    assert!(store.enter(name, key, &hosted, None));
    // Seed a kept stay without creating a device or asking for a budget.
    let s = store.by_name.get_mut(&name).unwrap();
    (s.users, s.since, s.bytes) = (0, 1, 8);
    s.piece = Some(crate::texheap::Piece { unit: 7, size: 64, bytes: 8 });
    store.heaps.add(s.piece);
    store.kept.insert(1, name);
    store.tick = 1;
    store.kept_bytes = 8;
    store.release(name, &hosted);
    assert_eq!((store.tick, store.kept.len(), store.kept_bytes), (1, 1, 8));
    assert_eq!(store.heaps.units[&7].kept, 8);
    // Even a stale LRU key for the same name must not evict a later stay.
    store.kept.insert(0, name);
    assert_eq!(store.drop_kept(0, name, 0, false), None);
    assert_eq!(store.kept.get(&1), Some(&name));
    assert_eq!(store.heaps.units[&7].kept, 8);
    assert!(store.find(name, &key, 0).is_some());
    assert!(store.heaps.units.is_empty() && store.kept.is_empty());
    assert_eq!(store.kept_bytes, 0);
    assert!(store.by_name[&name].piece.is_none());
    store.kept.insert(1, name);
    assert_eq!(store.drop_kept(1, name, 0, false), None);
    assert_eq!(store.by_name[&name].users, 1);
    store.release(name, &hosted); // Unmade, so the name is free again.
    let other = crate::texevents::test_hosted();
    assert!(store.enter(name, key, &other, None));
    store.release(name, &hosted);
    assert!(Arc::ptr_eq(&store.by_name[&name].hosted, &other));
}

/// Every complete mip texture on the card by its name (module comment,
/// "Kept textures"). Under the handles' lock.
#[derive(Default)]
struct Store {
    by_name: HashMap<Name, Stored>,
    /// The kept side, least recently kept first: by when, the name.
    kept: BTreeMap<u64, Name>,
    heaps: KeptHeaps,
    tick: u64,
    kept_bytes: u64,
    /// Bytes dropped that the system may count still: submissions started
    /// and the frame at the drop, the bytes.
    going: VecDeque<(u64, u64, u64)>,
    /// The frame of the last look at the card's memory ([`Store::trim`]).
    looked: Option<u64>,
    /// The kept-side ceiling at that look (zero without a budget).
    limit: u64,
    /// Kept textures dropped, parked in the PC's memory.
    ram: ram::Ram,
}

impl Store {
    /// The texture of `name` for a change of a handle of description `key`
    /// (texinfo `texinfo`, for the premise), now one of its users, with its
    /// hashes; none: not on the card (counted).
    fn find(&mut self, name: Name, key: &[u32; 14], texinfo: usize) -> Option<(Arc<Hosted>, Option<Arc<Hashes>>)> {
        let Some(s) = self.by_name.get_mut(&name) else {
            add(NOT_FOUND, 1);
            // Diagnostics only: whether it was a kept one dropped (`ghosts`).
            let _ = ghosts::missed(ghosts::hash(name.path, name.index, name.first), crate::frame::current());
            return None;
        };
        if s.key != *key {
            let other = s.key;
            premise(KEPT_OTHER_DESC, || {
                format!("{name:?} (texinfo {texinfo:#x}) asked for with description {key:x?}; the store's is of {other:x?}")
            });
            add(NOT_FOUND, 1);
            return None;
        }
        if s.hosted.unmade() {
            add(NOT_FOUND, 1);
            return None;
        }
        if s.users == 0 {
            self.kept.remove(&s.since);
            self.heaps.remove(s.piece.take());
            self.kept_bytes = self.kept_bytes.saturating_sub(s.bytes);
            add(FROM_KEPT, 1);
            ghosts::found_kept(s.bytes);
        } else {
            add(FROM_SHOWN, 1);
        }
        s.users += 1;
        Some((s.hosted.clone(), s.hashes.clone()))
    }

    /// `hosted`, a complete texture of `name` that a handle shows from now
    /// on, made by a change that was not found: the store's, with that
    /// handle its user, unless a texture of the name has users already (it
    /// was read again while another was on its way: shown, not indexed). A
    /// kept one of the name is dropped for it.
    fn enter(&mut self, name: Name, key: [u32; 14], hosted: &Arc<Hosted>, hashes: Option<Arc<Hashes>>) -> bool {
        if let Some(s) = self.by_name.get(&name) {
            if s.users > 0 {
                add(NOT_INDEXED, 1);
                return false;
            }
            self.kept.remove(&s.since);
            self.heaps.remove(s.piece);
            self.kept_bytes = self.kept_bytes.saturating_sub(s.bytes);
            add(SUPERSEDED, 1);
        }
        self.by_name.insert(name, Stored {
            hosted: hosted.clone(),
            key,
            users: 1,
            since: 0,
            bytes: 0,
            kept_frame: 0,
            piece: None,
            hashes,
        });
        true
    }

    /// One user of `name`'s texture `hosted` lets it go (a handle released,
    /// another texture shown in its place, a found change discarded). With
    /// none left it is kept, if the host made it; else it leaves the store.
    fn release(&mut self, name: Name, hosted: &Arc<Hosted>) {
        let Some(s) = self.by_name.get_mut(&name).filter(|s| Arc::ptr_eq(&s.hosted, hosted)) else { return };
        // Only the 1 -> 0 transition may create a kept entry. Repeating
        // it would orphan the previous LRU key and charge the piece twice.
        if s.users == 0 {
            return;
        }
        s.users -= 1;
        if s.users > 0 {
            return;
        }
        let Some(bytes) = s.hosted.bytes() else {
            self.by_name.remove(&name);
            return;
        };
        self.tick += 1;
        (s.since, s.bytes, s.kept_frame) = (self.tick, bytes, crate::frame::current());
        s.piece = if crate::texheap::release_on() { s.hosted.made().and_then(crate::texheap::piece_of) } else { None };
        self.kept.insert(self.tick, name);
        self.heaps.add(s.piece);
        self.kept_bytes += bytes;
        add(KEPT_ENTERED, 1);
        self.trim();
    }

    /// Drops kept textures, least recently kept first, until the host
    /// textures' heaps have the free space the card's budget asks for
    /// (module comment, "The limit"; the bytes dropped whose textures may
    /// not have gone yet count as free). With no budget reported, nothing
    /// is kept. The card is queried once a frame. The ceiling is enforced
    /// at every keep because a frame can release tens of textures.
    fn trim(&mut self) {
        if self.kept.is_empty() {
            return;
        }
        let frame = crate::frame::current();
        if self.looked == Some(frame) {
            self.trim_to_limit(frame);
            return;
        }
        self.looked = Some(frame);
        let finished = crate::host::finished();
        self.going.retain(|&(started, at, _)| finished < started || frame < at + GOING_FRAMES);
        let Some(f) = crate::cardmem::figures() else {
            premise(KEPT_NO_BUDGET, || {
                "the system reports no budget for the card's memory: nothing is kept, or up to LARP_KEPT_MIPS_MB if set"
                    .into()
            });
            self.limit = kept_limit(None, kept_cap());
            self.trim_to_limit(frame);
            return;
        };
        self.limit = squeezed_limit(kept_limit(Some(f.target()), kept_cap()), f.squeeze());
        self.trim_to_limit(frame);
        let going: u64 = self.going.iter().map(|g| g.2).sum();
        let asked = f.used.saturating_add(f.reserve()).saturating_sub(f.target());
        if asked == 0 {
            return;
        }
        let Some([heaps, taken]) = crate::texheap::bytes() else { return };
        let mut free = heaps.saturating_sub(taken) + going;
        if !crate::texheap::release_on() {
            while free < asked && !self.graced(frame) {
                let Some(bytes) = self.drop_oldest(frame) else { break };
                free += bytes;
            }
            return;
        }
        // With the giving back (module comment, "Heaps given back"): past
        // the target the heaps kept textures alone hold go back first; free
        // space is then held at the reserve only, and the kept textures
        // dropped for it are those of nearly empty heaps first.
        let over = f.used.saturating_sub(f.target());
        // Above target even abundant slack may hide an entire releasable
        // heap. Below target the reserve alone decides whether to scan.
        if over == 0 && free >= asked {
            return;
        }
        if over == 0 && self.graced(frame) {
            return;
        }
        self.heaps.refresh();
        if over > 0 {
            self.give_back_heaps(frame, over);
        }
        let asked = asked.min(f.reserve());
        if free >= asked || self.graced(frame) {
            return;
        }
        // The tree is already oldest first. Snapshot only the sparse
        // victims. If we run out, all survivors are in dense LRU order.
        let sparse = sparse_victims(&self.kept, |name| {
            self.by_name
                .get(name)
                .and_then(|s| s.piece)
                .and_then(|p| self.heaps.units.get(&p.unit))
                .is_some_and(|u| nearly_empty(u.live, u.size))
        });
        for (since, name) in sparse {
            if free >= asked || self.graced(frame) {
                return;
            }
            if let Some(bytes) = self.drop_kept(since, name, frame, true) {
                free += bytes;
                crate::cardmem::add(crate::cardmem::SPARSE_DROPPED, 1);
            }
        }
        while free < asked && !self.graced(frame) {
            let Some(bytes) = self.drop_oldest(frame) else { break };
            free += bytes;
        }
    }

    /// Past the target by `over` bytes: the kept textures that alone hold a
    /// heap are dropped, all of that heap's, so the allocator gives the heap
    /// back with the last of them (past the spares, the one empty the
    /// longest first). The heaps that keep the least of the cache for what
    /// they give back go first, until what they give back covers `over` or
    /// [`GIVE_BACK_MOST`] went at this look. A heap a shown texture holds is
    /// never chosen, and nothing shown is dropped. Their bytes do not count
    /// as free space of the heaps that stay.
    fn give_back_heaps(&mut self, frame: u64, over: u64) {
        let candidates = self.heaps.units.values().filter(|u| u.live > 0 && u.kept >= u.live);
        let chosen = units_to_give_back(candidates.copied().collect(), over, GIVE_BACK_MOST);
        if chosen.is_empty() {
            return;
        }
        let names: Vec<(u64, Name)> = self
            .kept
            .iter()
            .filter(|(_, name)| {
                self.by_name.get(name).and_then(|s| s.piece).is_some_and(|p| chosen.iter().any(|c| c.0 == p.unit))
            })
            .map(|(&since, &name)| (since, name))
            .collect();
        for (since, name) in names {
            self.drop_kept(since, name, frame, false);
        }
        crate::cardmem::add(crate::cardmem::HEAPS_GIVEN_BACK, chosen.len() as u64);
        crate::cardmem::add(crate::cardmem::HEAPS_GIVEN_BACK_BYTES, chosen.iter().map(|c| c.1).sum());
    }

    fn trim_to_limit(&mut self, frame: u64) {
        while (self.limit == 0 || self.kept_bytes > self.limit) && !self.graced(frame) {
            if self.drop_oldest(frame).is_none() {
                break;
            }
        }
    }

    /// Whether what is kept is all within the grace ([`in_grace`]): the
    /// least recently kept texture is recent enough, and all kept fit.
    fn graced(&self, frame: u64) -> bool {
        let oldest = self.kept.first_key_value().and_then(|(_, name)| self.by_name.get(name)).map(|s| s.kept_frame);
        in_grace(oldest, frame, self.kept_bytes, kept_cap())
    }

    /// The least recently kept texture leaves the store (counted): its
    /// bytes, none with nothing kept.
    fn drop_oldest(&mut self, frame: u64) -> Option<u64> {
        let (&since, &name) = self.kept.first_key_value()?;
        self.drop_kept(since, name, frame, true)
    }

    /// The kept texture of `name`, kept at `since`, leaves the store
    /// (counted): its bytes. With `as_free` they count as free space of the
    /// heaps until it can have gone.
    fn drop_kept(&mut self, since: u64, name: Name, frame: u64, as_free: bool) -> Option<u64> {
        // A victim must still be the same stay in the cache, even if its
        // name has since been taken by another texture.
        let std::collections::btree_map::Entry::Occupied(at) = self.kept.entry(since) else { return None };
        if *at.get() != name {
            return None;
        }
        at.remove();
        let std::collections::hash_map::Entry::Occupied(entry) = self.by_name.entry(name) else { return None };
        if entry.get().users != 0 || entry.get().since != since {
            return None;
        }
        let s = entry.remove();
        self.heaps.remove(s.piece);
        self.kept_bytes = self.kept_bytes.saturating_sub(s.bytes);
        if let Some(op) = self.ram.park(name, s.key, &s.hosted, frame) {
            OPS.lock().unwrap_or_else(|e| e.into_inner()).append([op]);
        }
        if as_free {
            record_drop(&mut self.going, crate::host::started(), frame, s.bytes);
        }
        add(DROPPED, 1);
        add(DROPPED_BYTES, s.bytes);
        ghosts::dropped(ghosts::hash(name.path, name.index, name.first), frame, s.bytes);
        crate::cardmem::add(crate::cardmem::KEPT_DROPPED, 1);
        crate::cardmem::add(crate::cardmem::KEPT_DROPPED_BYTES, s.bytes);
        Some(s.bytes)
    }
}

/// Frames a texture whose levels the title let go stays kept although the
/// ceiling asks it gone (it is nothing at the card's wall): a level set the
/// title asks back within them is found, not read, detiled and copied again.
/// In Test #19, at the wall in a close-up cutscene, the title let levels go
/// and asked for them back every few frames, and with nothing kept each came
/// back as a new texture (`COPIES_A_FRAME`).
///
/// Test #43 measured it (`ghosts`): the title's fit raises a level set again
/// as soon as its pool has room (+0x3E4_3EA0, no hysteresis), and of 2.94
/// million kept textures dropped 85 % were asked for again, 1.34 million of
/// them within 30 frames, with the card over its budget nearly all the time
/// and nothing kept. A second at 30 frames a second is the grace, holding
/// the newest of what was let go within [`GRACE_BYTES`].
const GRACE_FRAMES: u64 = 30;

/// The most bytes the grace keeps: past them the ceiling holds as before.
/// Twice the first grace's: the card stood 0.8–1.4 GB over its budget in
/// Test #43, so the grace stays a small part of that.
const GRACE_BYTES: u64 = 64 << 20;

/// Whether textures kept, the least recently at frame `oldest`, `kept`
/// bytes in all, stay at frame `frame` for the grace: kept no more than
/// [`GRACE_FRAMES`] ago, all within [`GRACE_BYTES`], and no explicit
/// ceiling of nothing (`LARP_KEPT_MIPS_MB=0` keeps nothing, as before).
fn in_grace(oldest: Option<u64>, frame: u64, kept: u64, cap: Option<u64>) -> bool {
    cap != Some(0) && kept <= GRACE_BYTES && oldest.is_some_and(|at| frame.saturating_sub(at) <= GRACE_FRAMES)
}

#[cfg(test)]
mod grace_tests {
    use super::{GRACE_BYTES, GRACE_FRAMES, in_grace};

    #[test]
    fn levels_let_go_a_few_frames_ago_stay_kept_within_the_grace() {
        assert!(in_grace(Some(100), 100, 1 << 20, None), "kept this frame");
        assert!(in_grace(Some(100), 100 + GRACE_FRAMES, GRACE_BYTES, None), "at the grace's ends");
        assert!(!in_grace(Some(100), 101 + GRACE_FRAMES, 1 << 20, None), "kept too long ago");
        assert!(!in_grace(Some(100), 100, GRACE_BYTES + 1, None), "more than the grace keeps");
        assert!(!in_grace(None, 100, 0, None), "nothing kept");
    }

    #[test]
    fn an_explicit_ceiling_of_nothing_keeps_nothing() {
        assert!(!in_grace(Some(100), 100, 1 << 20, Some(0)));
        assert!(in_grace(Some(100), 100, 1 << 20, Some(160 << 20)));
    }
}

/// An explicit launch limit takes precedence over the target-based ceiling,
/// with a budget for the card's memory (`target`) or without one (then
/// nothing is kept unless the limit asks for it).
fn kept_limit(target: Option<u64>, cap: Option<u64>) -> u64 {
    match (cap, target) {
        (Some(cap), _) => cap,
        (None, Some(target)) => (target / 24).clamp(128 << 20, 512 << 20),
        (None, None) => 0,
    }
}

/// The ceiling `limit` with the card's use `squeeze` of the way from the
/// budget to the wall (`crate::cardmem` `Figures::squeeze`): whole at or
/// under the budget, nothing at the wall (module comment, "The ceiling
/// shrinks near the wall").
fn squeezed_limit(limit: u64, squeeze: u64) -> u64 {
    use crate::cardmem::SQUEEZE_FULL;
    let left = SQUEEZE_FULL.saturating_sub(squeeze);
    // In MiB, so the product never overflows.
    ((limit >> 20) * left / SQUEEZE_FULL) << 20
}

/// `LARP_KEPT_MIPS_MB=<n>`: an optional override of [`kept_limit`], in MiB.
fn kept_cap() -> Option<u64> {
    static CAP: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        let cap = parse_kept_cap(std::env::var("LARP_KEPT_MIPS_MB").ok().as_deref());
        if let Some(bytes) = cap {
            tracing::info!(mb = bytes >> 20, "kept mip levels: no more than this kept (LARP_KEPT_MIPS_MB)");
        }
        cap
    })
}

fn parse_kept_cap(value: Option<&str>) -> Option<u64> {
    let mb: u64 = value?.trim().parse().ok()?;
    Some(mb.min(1 << 20) << 20)
}

#[cfg(test)]
mod kept_cap_tests {
    use super::{kept_limit, parse_kept_cap, squeezed_limit};
    use crate::cardmem::SQUEEZE_FULL;

    #[test]
    fn the_ceiling_shrinks_from_the_budget_to_nothing_at_the_wall() {
        const MB: u64 = 1 << 20;
        // Test #18's ceiling (LARP_KEPT_MIPS_MB=160).
        assert_eq!(squeezed_limit(160 * MB, 0), 160 * MB, "at or under the budget: whole");
        assert_eq!(squeezed_limit(160 * MB, SQUEEZE_FULL / 2), 80 * MB);
        assert_eq!(squeezed_limit(160 * MB, SQUEEZE_FULL / 4 * 3), 40 * MB);
        assert_eq!(squeezed_limit(160 * MB, SQUEEZE_FULL), 0, "at the wall: nothing kept");
        assert_eq!(squeezed_limit(160 * MB, 2 * SQUEEZE_FULL), 0);
        assert_eq!(squeezed_limit(0, 0), 0);
        // The largest ceiling never overflows.
        assert_eq!(squeezed_limit(1 << 40, 1), ((1u64 << 20) * (SQUEEZE_FULL - 1) / SQUEEZE_FULL) << 20);
    }

    #[test]
    fn the_mip_ceiling_scales_with_the_target_and_honours_explicit_limits() {
        assert_eq!(kept_limit(Some(0), None), 128 << 20);
        assert_eq!(kept_limit(Some(7680 << 20), None), 320 << 20);
        assert_eq!(kept_limit(Some(u64::MAX), None), 512 << 20);
        assert_eq!(kept_limit(Some(7680 << 20), Some(0)), 0);
        assert_eq!(kept_limit(Some(7680 << 20), Some(1024 << 20)), 1024 << 20);
    }

    #[test]
    fn with_no_card_budget_only_an_explicit_limit_keeps_anything() {
        assert_eq!(kept_limit(None, None), 0);
        // LARP_KEPT_MIPS_MB still takes precedence (#2470 item 7).
        assert_eq!(kept_limit(None, Some(256 << 20)), 256 << 20);
        assert_eq!(kept_limit(None, Some(0)), 0);
    }

    #[test]
    fn the_cap_is_megabytes_and_unset_or_unreadable_is_no_cap() {
        assert_eq!(parse_kept_cap(None), None);
        assert_eq!(parse_kept_cap(Some("")), None);
        assert_eq!(parse_kept_cap(Some("lots")), None);
        assert_eq!(parse_kept_cap(Some("-1")), None);
        assert_eq!(parse_kept_cap(Some(" 512 ")), Some(512 << 20));
        assert_eq!(parse_kept_cap(Some("0")), Some(0));
        // Never overflows.
        assert_eq!(parse_kept_cap(Some("18446744073709551615")), Some(1 << 40));
    }
}

/// The most heaps [`Store::give_back_heaps`] gives back at one look (once a
/// frame): what goes back at once the next textures may have to make again.
const GIVE_BACK_MOST: usize = 4;

/// A heap of the host textures' as the store weighs it: its bytes taken
/// now, of them the kept textures', and what goes back with it.
#[derive(Debug, Clone, Copy)]
struct Unit {
    unit: u64,
    live: u64,
    kept: u64,
    size: u64,
}

/// Whether a heap of `size` bytes with `live` taken is nearly empty: a
/// quarter or less taken. Its kept textures are dropped first, so that the
/// heap empties when the title lets its shown ones go.
fn nearly_empty(live: u64, size: u64) -> bool {
    size > 0 && live.saturating_mul(4) <= size
}

/// The heaps to give back for `need` bytes, at most `most`, as (heap, what
/// goes back): only those whose bytes taken are all kept textures', the
/// least kept for what goes back first.
fn units_to_give_back(mut units: Vec<Unit>, need: u64, most: usize) -> Vec<(u64, u64)> {
    units.retain(|u| u.live > 0 && u.kept >= u.live);
    let order = |a: &Unit, b: &Unit| {
        (u128::from(a.kept) * u128::from(b.size))
            .cmp(&(u128::from(b.kept) * u128::from(a.size)))
            .then(a.unit.cmp(&b.unit))
    };
    // At most four heaps in a frame. Rank only the winning prefix
    // when there are many candidates, using the same total order.
    if units.len() > most.max(16) {
        units.select_nth_unstable_by(most, order);
        units.truncate(most);
    }
    units.sort_unstable_by(order);
    let mut chosen = Vec::new();
    let mut back = 0u64;
    for u in units {
        if back >= need || chosen.len() >= most {
            break;
        }
        back = back.saturating_add(u.size);
        chosen.push((u.unit, u.size));
    }
    chosen
}

#[cfg(test)]
mod give_back_tests {
    use super::{Unit, nearly_empty, units_to_give_back};

    const MB: u64 = 1 << 20;

    fn unit(unit: u64, live: u64, kept: u64, size: u64) -> Unit {
        Unit { unit, live: live * MB, kept: kept * MB, size: size * MB }
    }

    #[test]
    fn partial_heap_ranking_matches_full_order_with_ties_and_shown_levels() {
        for count in [0, 4, 16, 17, 64, 255] {
            let candidates: Vec<_> = (0..count).rev().map(|i| unit(i, i % 5, i % 13, 16 + i % 3)).collect();
            for need in [0, 1, 43 * MB, u64::MAX] {
                let all = units_to_give_back(candidates.clone(), need, usize::MAX);
                for cap in [0, 1, 4, 16, 19] {
                    assert_eq!(units_to_give_back(candidates.clone(), need, cap), all[..cap.min(all.len())]);
                }
            }
        }
    }

    #[test]
    fn only_heaps_that_kept_textures_alone_hold_are_given_back() {
        let units = vec![
            unit(1, 10, 6, 16), // a shown texture holds it
            unit(2, 4, 4, 16),
            unit(3, 0, 0, 16), // gone already
        ];
        assert_eq!(units_to_give_back(units, 1 << 40, 8), vec![(2, 16 * MB)]);
    }

    #[test]
    fn the_least_kept_for_what_goes_back_first_until_the_need_is_met() {
        let units = vec![unit(1, 15, 15, 16), unit(2, 1, 1, 16), unit(3, 40, 40, 40), unit(4, 5, 5, 16)];
        assert_eq!(units_to_give_back(units.clone(), 20 * MB, 8), vec![(2, 16 * MB), (4, 16 * MB)]);
        assert_eq!(units_to_give_back(units.clone(), 1, 8), vec![(2, 16 * MB)]);
        // A texture's own heap gives back what it keeps: last.
        assert_eq!(
            units_to_give_back(units, 1 << 40, 8),
            vec![(2, 16 * MB), (4, 16 * MB), (1, 16 * MB), (3, 40 * MB)]
        );
    }

    #[test]
    fn no_more_than_the_most_at_one_look_and_nothing_without_need() {
        let units: Vec<Unit> = (1..=10).map(|i| unit(i, 1, 1, 16)).collect();
        assert_eq!(units_to_give_back(units.clone(), 1 << 40, 4).len(), 4);
        assert!(units_to_give_back(units, 0, 4).is_empty());
    }

    #[test]
    fn a_heap_a_quarter_or_less_taken_is_nearly_empty() {
        assert!(nearly_empty(0, 16 * MB));
        assert!(nearly_empty(4 * MB, 16 * MB));
        assert!(!nearly_empty(4 * MB + 1, 16 * MB));
        assert!(!nearly_empty(16 * MB, 16 * MB));
        assert!(!nearly_empty(0, 0));
    }
}

/// The bytes of the kept textures (`crate::hostmem`'s line), under the
/// handles' lock.
pub(crate) fn kept_bytes() -> u64 {
    with_mips(|m| m.store.kept_bytes)
}

/// The store's look at the card's memory once a submission
/// (`Host::mips_send`), and the shown textures moved out of nearly empty
/// heaps at the first submission of a frame ([`evacuate`]).
pub(crate) fn submission() {
    with_mips(|m| m.store.trim());
    let frame = crate::frame::current();
    if claims_pass(&EVACUATED_FRAME, frame) {
        // A slab of parked textures, where the PC is short of memory.
        let slab = with_mips(|m| m.store.ram.ease(frame));
        if let Some(slab) = slab {
            crate::host::retire_resource(slab);
        }
        evacuate(frame);
    }
}

/// The frame of the last pass of [`evacuate`], plus one (0: none yet).
static EVACUATED_FRAME: AtomicU64 = AtomicU64::new(0);

/// Whether the caller makes `frame`'s pass: the first to ask in a frame
/// does, with no lock taken (a frame has tens of submissions; the pass
/// sweeps and weighs every shown texture seen).
fn claims_pass(last: &AtomicU64, frame: u64) -> bool {
    let mark = frame.wrapping_add(1);
    let was = last.load(Relaxed);
    was != mark && last.compare_exchange(was, mark, Relaxed, Relaxed).is_ok()
}

/// Slots of handles looked at for where their texture lies, at most, a
/// frame past the target ([`Mover::sweep`]).
const SWEEP: usize = 256;
/// Shown textures moved out of a heap at most a frame: each is a host
/// texture placed on the submitting thread.
const MOVE_MOST: usize = 4;
/// The submitting thread's time a pass may take, in microseconds: no more
/// textures are placed past it ([`within_budget`]); what was planned and
/// not placed goes back to the rate.
const PASS_BUDGET_US: u64 = 500;
/// Frames between two weighings of every heap seen for a new one to empty
/// ([`Mover::choose`]); the heap being emptied is looked at every pass.
const CHOOSE_EVERY: u64 = 8;
/// Frames a heap a texture could not be moved out of is let be.
const COOL_FRAMES: u64 = 120;
/// The seconds of the rate a quiet stretch carries over ([`refill`]).
const BURST_SECONDS: u64 = 1;

/// Past the target, the heaps' free space from which the mover hurries
/// ([`pace`]), and under which it stops hurrying. At the paces above, Test
/// #9 (a 6 GB card, driving fast into new places) saw the free space go from
/// 149-195 MB to 468-769 MB and take minutes to come back to 312-363 MB,
/// the card's use at 5.6-5.8 GB of a 5.15 GB budget: one heap emptied at a
/// time, a new one weighed every eighth frame (0.4 s at 20 fps), four
/// textures a frame, and only heaps a quarter or less taken.
const HURRY_FROM: u64 = 300 << 20;
const HURRY_UNTIL: u64 = 240 << 20;
const _: () = assert!(HURRY_UNTIL < HURRY_FROM, "the hurry ends under where it begins");
/// The same with the card's use halfway or more from the budget to the wall
/// (`crate::cardmem` `Figures::squeeze`, [`HURRY_SQUEEZE`]). Test #18 (a
/// 6 GB card, the use at 5,810 to 5,922 MB of 5,920) had 155 to 273 MB of
/// free space in the heaps and the mover calm at most looks ("0 of them in
/// a hurry"): free space there is memory the frame's textures lose to the
/// PC's. These sit just over the small card's reserve (107 MB of a budget
/// of 5,152, `crate::cardmem` `Figures::reserve`), which the kept
/// textures' trim holds free.
const HURRY_FROM_TIGHT: u64 = 160 << 20;
const HURRY_UNTIL_TIGHT: u64 = 112 << 20;
const _: () = assert!(HURRY_UNTIL_TIGHT < HURRY_FROM_TIGHT && HURRY_FROM_TIGHT < HURRY_FROM);
/// The squeeze from which the tight marks hold: halfway to the wall.
const HURRY_SQUEEZE: u64 = crate::cardmem::SQUEEZE_FULL / 2;

/// How much a pass of the mover may do ([`pace`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pace {
    /// The submitting thread's time for placing ([`within_budget`]).
    budget_us: u64,
    /// Shown textures moved at most.
    move_most: usize,
    /// Bytes a second ([`refill`]).
    rate: u64,
    /// Frames between two weighings of the heaps for a new one to empty.
    choose_every: u64,
    /// Slots of handles a sweep looks at ([`Mover::sweep`]).
    sweep: usize,
    /// Texture copies the moves of a pass may take at most, every level of
    /// every slice of each ([`within_copies`]).
    copies_most: usize,
    /// A heap may be emptied with at most a `1 / part` of it taken
    /// ([`heap_to_empty`]).
    part: u64,
}

/// The pace of the pass past the target with the policy's `rate`, the
/// heaps' free space `free` (`None`: not known) and whether the last pass
/// hurried; and whether this one does. In a hurry (the free space from
/// [`HURRY_FROM`] until it is under [`HURRY_UNTIL`]): 1.2 ms of placing
/// (the mip handles' look and moves were 0.6-1.1 ms a frame with 0.5 ms of
/// it, so under 2 ms), twelve textures, three times the rate, a new heap
/// weighed at every pass, four times the slots swept, and heaps half taken
/// or less (the least taken still first: what the heaps a quarter taken
/// leave is free space spread over fuller ones). With the use near the
/// wall (`tight`) the marks are [`HURRY_FROM_TIGHT`] and
/// [`HURRY_UNTIL_TIGHT`].
///
/// At the wall use the same reserve as Store::trim. Start with two
/// complete heaps of slack and ease off below one. These are triggers,
/// not a guarantee that a racing allocation will leave that much free.
fn pace(
    rate: u64, free: Option<u64>, hurrying: bool, tight: bool, wall: Option<(u64, u64)>,
) -> (Pace, bool) {
    let from = if let Some((reserve, block)) = wall {
        reserve.saturating_add(block.saturating_mul(if hurrying { 1 } else { 2 }))
    } else {
        match (tight, hurrying) {
            (false, false) => HURRY_FROM,
            (false, true) => HURRY_UNTIL,
            (true, false) => HURRY_FROM_TIGHT,
            (true, true) => HURRY_UNTIL_TIGHT,
        }
    };
    let hurry = free.is_some_and(|free| free >= from);
    let pace = if hurry {
        Pace {
            budget_us: HURRY_BUDGET_US,
            move_most: HURRY_MOVE_MOST,
            rate: rate.saturating_mul(3),
            choose_every: 1,
            sweep: 4 * SWEEP,
            part: 2,
            copies_most: HURRY_MOVE_COPIES_MOST,
        }
    } else {
        Pace {
            budget_us: PASS_BUDGET_US,
            move_most: MOVE_MOST,
            rate,
            choose_every: CHOOSE_EVERY,
            sweep: SWEEP,
            part: 4,
            copies_most: MOVE_COPIES_MOST,
        }
    };
    (pace, hurry)
}

/// [`Pace::budget_us`] and [`Pace::move_most`] in a hurry.
const HURRY_BUDGET_US: u64 = 1_200;
const HURRY_MOVE_MOST: usize = 12;

/// [`Pace::copies_most`], calm and in a hurry. A move copies every level of
/// every slice of its texture (`exchange_moved`), each a `CopyTextureRegion`
/// on the submitting thread (`Host::mips_send`): some 12 for a plain
/// texture, but 72 for a cube of 12 levels, so twelve moves could be
/// 144 copies or 864. Test #12 had 308-569 texture copies a frame in the mip
/// handles' copies, 4.4-6.0 ms of them. These let four or twelve plain
/// textures move a pass as before; a pass of many-sliced ones stops
/// earlier, the rest of its bytes carried to the next pass
/// ([`refill`]'s tokens are not spent on them). Test #14 never met them
/// (10 move copies a frame at most), so they only bound a burst.
const MOVE_COPIES_MOST: usize = 64;
const HURRY_MOVE_COPIES_MOST: usize = 144;
const _: () = assert!(
    MOVE_MOST * 12 <= MOVE_COPIES_MOST && HURRY_MOVE_MOST * 12 <= HURRY_MOVE_COPIES_MOST,
    "as many plain textures of 12 levels move a pass as before"
);

/// Whether a move of `n` texture copies fits a pass that planned `planned`
/// with [`Pace::copies_most`] `most`; the first always does, so a pass
/// moves on.
fn within_copies(planned: usize, n: usize, most: usize) -> bool {
    planned == 0 || planned.saturating_add(n) <= most
}

// A sweep can occur between two submissions of the same frame. Copies
// already sent still consume its budget even if no backlog was left.
// Only advisory: never wait on the drain, never change its FIFO limit.
fn remaining_threshold(limit: u64, frame: u64, used: Option<(u64, u64)>) -> u64 {
    match used {
        Some((last, taken)) if last == frame => limit.saturating_sub(taken),
        _ => limit,
    }
}

#[test]
fn test40_compaction_accounts_for_earlier_submissions_but_not_previous_frames() {
    let limit = move_pressure_threshold(144);
    assert_eq!(limit, 369);
    for used in [0, 1, 240, 368, 369, 512, 2048, u64::MAX] {
        assert_eq!(remaining_threshold(limit, 8, Some((7, used))), limit);
        let bound = remaining_threshold(limit, 8, Some((8, used)));
        for queued in 0..=512u64 {
            assert_eq!(queued >= bound, used.saturating_add(queued).saturating_add(144) > COPIES_A_FRAME);
        }
    }
    assert_eq!(remaining_threshold(limit, 8, None), limit);
    // 320 sent, 64 queued, then another 64 requested after the sweep.
    // Compacting 144 would defer that request. With 64 it fits.
    let used = 320;
    let queued = 64;
    assert!(queued < limit && queued >= remaining_threshold(limit, 8, Some((8, used))));
    let plan = |n| drain_plan([queued, n, 64].iter(), |c| *c, queued + n + 64, used, COPIES_A_FRAME);
    assert_eq!(plan(144), (1, 64, 208));
    assert_eq!(plan(64), (3, 192, 0));
}

fn move_pressure_threshold(optional: usize) -> u64 {
    COPIES_A_FRAME.saturating_sub(optional as u64).saturating_add(1).min(COPIES_A_FRAME)
}

// An urgent compaction pass may add 144 copies behind a queue that
// already owes a full frame. In the adaptive policy keep normal progress
// instead until that pressure subsides. No reordering or extra uploads.
fn foreground_first(mut pace: Pace, waiting: u64) -> Pace {
    if waiting >= COPIES_A_FRAME {
        pace.copies_most = pace.copies_most.min(MOVE_COPIES_MOST);
        pace.move_most = pace.move_most.min(MOVE_MOST);
    }
    pace
}

fn resident_range((base, held): (u32, u32), end: u32) -> std::ops::Range<u32> {
    base.max(held)..end
}

fn move_layout(shape: &Shape) -> (std::ops::Range<u32>, u32) {
    let layout = shape.layout();
    let slices = if layout.desc.dimension == larp_formats::texture::Dimension::Tex3d { 1 } else { layout.slices };
    (resident_range(shape.levels(), layout.desc.mips), slices)
}

// Source and replacement have the same shape. A missing resident
// subresource invalidates the move, never the original visible texture.
fn complete_move(
    levels: std::ops::Range<u32>, slices: u32, mut pair: impl FnMut(u32, u32) -> Option<(u32, u32)>,
) -> Option<Vec<(u32, u32)>> {
    let copies = levels.len().checked_mul(slices as usize)?;
    if copies == 0 {
        return None;
    }
    let mut result = Vec::with_capacity(copies.min(HURRY_MOVE_COPIES_MOST));
    for level in levels {
        for slice in 0..slices {
            result.push(pair(level, slice)?);
        }
    }
    Some(result)
}

#[test]
fn compaction_only_exchanges_complete_resident_ranges() {
    for end in 0..=16 {
        for held in 0..=end + 1 {
            for base in [0, 1, held] {
                for slices in [1, 6, 12] {
                    let levels = resident_range((base, held), end);
                    let expected: Vec<_> = (0..end).filter(|&i| i >= held && i >= base)
                        .flat_map(|i| (0..slices).map(move |s| (i, s))).collect();
                    let copies = complete_move(levels.clone(), slices, |i, s| Some((i, s)));
                    assert_eq!(copies.is_none(), expected.is_empty());
                    assert_eq!(copies.unwrap_or_default(), expected);
                    if let Some(&missing) = expected.get(expected.len() / 2) {
                        assert!(complete_move(levels, slices, |i, s|
                            ((i, s) != missing).then_some((i, s))).is_none());
                    }
                }
            }
        }
    }
    assert!(complete_move(1..8, 0, |_, _| panic!()).is_none());
}

/// Where a shown texture a sweep saw lies: by its handle's slot index.
#[derive(Clone, Copy, Debug)]
struct Seen {
    handle: u64,
    /// The shown texture (its `Arc`'s address) the piece is of.
    hosted: usize,
    piece: crate::texheap::Piece,
}

/// A heap that could be emptied, as [`heap_to_empty`] weighs it: its size,
/// its bytes taken, and of them those of shown textures that can be moved
/// and of kept ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sparse {
    unit: u64,
    size: u64,
    live: u64,
    movable: u64,
}

/// The heap to empty: of the heaps of the pools' size (`block`; a heap of a
/// texture's own goes with that texture), those a `1 / part` or less taken
/// (a quarter but in a hurry, [`pace`]) all of whose bytes can be moved or
/// dropped, the one with the fewest bytes taken (the least to move for a
/// whole heap back).
fn best_heap(
    units: impl Iterator<Item = Sparse> + Clone, block: u64, part: u64, mut kept: impl FnMut(u64) -> u64,
) -> Option<(u64, u64)> {
    let candidates = units.filter(|u| u.size == block && u.live > 0 && u.live.saturating_mul(part) <= u.size);
    let rank = |u: &Sparse| (u.live, u.unit);
    let first = candidates.clone().min_by_key(rank)?;
    // Avoid consulting other heaps' kept counts when the sparsest
    // candidate is already eligible.
    let mut eligible = |u: &Sparse| u.movable >= u.live || kept(u.unit) >= u.live - u.movable;
    let chosen = if eligible(&first) {
        first
    } else {
        candidates.filter(|u| u.unit != first.unit && eligible(u)).min_by_key(rank)?
    };
    Some((chosen.unit, chosen.live))
}

#[cfg(test)]
fn heap_to_empty(units: &[Sparse], block: u64, part: u64) -> Option<u64> {
    best_heap(units.iter().copied(), block, part, |_| 0).map(|(unit, _)| unit)
}

/// The bytes the mover may move after `elapsed_ms` at `rate` bytes a
/// second with `tokens` left: at most [`BURST_SECONDS`] of the rate.
fn refill(tokens: u64, rate: u64, elapsed_ms: u64) -> u64 {
    let most = rate.saturating_mul(BURST_SECONDS);
    tokens.saturating_add(rate.saturating_mul(elapsed_ms) / 1000).min(most)
}

/// A shown texture to move: planned under the handles' lock, its new
/// texture made with none held, exchanged under it again ([`evacuate`]).
struct Move {
    handle: u64,
    unit: u64,
    floor: u64,
    first: u32,
    shape: Arc<Shape>,
    old: Arc<Hosted>,
    new: Arc<Hosted>,
    bytes: u64,
}

/// What moves shown textures out of nearly empty heaps (module comment,
/// "Shown textures moved out"). Under the handles' lock.
#[derive(Default)]
struct Mover {
    /// The next slot index a sweep looks at.
    cursor: usize,
    /// Where the shown textures seen lie, by slot index, and by heap what
    /// was seen in it ([`Seen`]'s, summed as they come and go: a pass
    /// weighs the heaps with no walk over the textures).
    at: crate::host::FastMap<u32, Seen>,
    by_unit: HashMap<u64, UnitSeen>,
    occupancy: HeapRead,
    /// The heap being emptied.
    current: Option<u64>,
    /// Heaps let be until a frame.
    cool: HashMap<u64, u64>,
    /// Bytes that may be moved now, and when they were last added to.
    tokens: u64,
    at_ms: Option<u64>,
    /// The frame from which a new heap to empty may be chosen
    /// ([`Pace::choose_every`]).
    choose_at: u64,
    /// Whether the last pass hurried ([`pace`]).
    hurrying: bool,
}

/// The shown textures seen in one heap: their slot indices, their bytes,
/// and the heap's size.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct UnitSeen {
    indices: BTreeSet<u32>,
    shown: u64,
    size: u64,
}

/// The shown texture of `r` and its shape and first level, if it may be
/// moved (module comment, "Shown textures moved out"): a mip handle's, with
/// no change open, drained and made, shown by this handle alone.
// Borrow under the handles lock. Only moves leaving the lock need owned
// references, not every eligible slot in every sweep.
fn movable<'a>(store: &Store, r: &'a Record) -> Option<(&'a Arc<Hosted>, &'a Arc<Shape>, u32)> {
    if r.loaded.is_some() || r.range.cpu_read || !r.changes.is_empty() {
        return None;
    }
    let (first, shape, hosted) = r.shown.as_ref()?;
    if !hosted.ready() || hosted.made().is_none() {
        return None;
    }
    let alone = match r.shown_name {
        Some(name) => store.by_name.get(&name).is_some_and(|s| s.users == 1 && Arc::ptr_eq(&s.hosted, hosted)),
        None => true,
    };
    alone.then_some((hosted, shape, *first))
}

// Visit indices in the original order without cloning a whole heap's
// tree. The callback may forget any visited slot, never a future one.
fn scan_unit(
    mover: &mut Mover, unit: u64, mut visit: impl FnMut(&mut Mover, u32) -> std::ops::ControlFlow<()>,
) {
    let Some(heap) = mover.by_unit.get(&unit) else { return };
    let mut first = [0; HURRY_MOVE_MOST];
    let n = heap.indices.len().min(first.len());
    for (slot, &index) in first.iter_mut().zip(&heap.indices) { *slot = index; }
    for &index in &first[..n] {
        if visit(mover, index).is_break() { return; }
    }
    // Stale candidates can make us walk past the normal move limit.
    // Snapshot the remaining suffix once instead of reseeking each chunk.
    if n == first.len() && let Some(heap) = mover.by_unit.get(&unit) {
        use std::ops::Bound::{Excluded, Unbounded};
        let rest: Vec<_> = heap.indices.range((Excluded(first[n - 1]), Unbounded)).copied().collect();
        for index in rest {
            if visit(mover, index).is_break() { break; }
        }
    }
}

impl Mover {
    fn forget(&mut self, index: u32) {
        let Some(seen) = self.at.remove(&index) else { return };
        if let Some(u) = self.by_unit.get_mut(&seen.piece.unit) {
            u.indices.remove(&index);
            u.shown = u.shown.saturating_sub(seen.piece.bytes);
            if u.indices.is_empty() {
                self.by_unit.remove(&seen.piece.unit);
            }
        }
    }

    fn note(&mut self, index: u32, seen: Seen) {
        self.forget(index);
        self.at.insert(index, seen);
        let u = self.by_unit.entry(seen.piece.unit).or_default();
        u.indices.insert(index);
        u.shown += seen.piece.bytes;
        u.size = seen.piece.size;
    }

    /// Looks at up to `most` slots from the cursor ([`Pace::sweep`]): where
    /// each movable shown texture lies (a texture's piece is asked once
    /// while it is shown; one seen as before is left as it is).
    fn sweep(&mut self, slots: &[Slot], store: &Store, most: usize) {
        if slots.is_empty() {
            return;
        }
        for _ in 0..most.min(slots.len()) {
            if self.cursor >= slots.len() {
                self.cursor = 0;
            }
            let index = self.cursor as u32;
            self.cursor += 1;
            let slot = &slots[index as usize];
            let handle = handle_of(index, slot.generation);
            let Some(hosted) = slot.record.as_ref().and_then(|r| movable(store, r)).map(|(hosted, ..)| hosted) else {
                self.forget(index);
                continue;
            };
            let ptr = Arc::as_ptr(hosted) as usize;
            if self.at.get(&index).is_some_and(|s| s.handle == handle && s.hosted == ptr) {
                continue;
            }
            match hosted.made().and_then(crate::texheap::piece_of) {
                Some(piece) => self.note(index, Seen { handle, hosted: ptr, piece }),
                None => self.forget(index),
            }
        }
    }

    /// The heap to empty now and its bytes taken: the one being emptied
    /// while all it holds can still be moved, else, every
    /// [`Pace::choose_every`] frames, a new one ([`heap_to_empty`], heaps
    /// a [`Pace::part`] or less taken) of the heaps seen, with the store's
    /// kept textures counted as movable.
    fn choose(&mut self, store: &Store, frame: u64, pace: Pace) -> Option<(u64, u64)> {
        if let Some(current) = self.current {
            let shown = self.by_unit.get(&current).map_or(0, |u| u.shown);
            let mut live = [0];
            crate::texheap::live(&[current], &mut live);
            if live[0] > 0 && shown >= live[0] {
                return Some((current, live[0]));
            }
            self.current = None;
        }
        if frame < self.choose_at {
            return None;
        }
        self.choose_at = frame + pace.choose_every;
        self.cool.retain(|_, until| *until > frame);
        let keys = self.by_unit.keys().copied().filter(|u| !self.cool.contains_key(u));
        let (keys, live) = self.occupancy.read(keys);
        if keys.is_empty() {
            return None;
        }
        let units = keys.iter().copied().zip(live.iter().copied()).map(|(unit, live)| {
            let seen = &self.by_unit[&unit];
            Sparse { unit, size: seen.size, live, movable: seen.shown }
        });
        // Use only the kept count here. Live bytes come from the reading above.
        best_heap(units, crate::texheap::block(), pace.part, |unit| {
            store.heaps.units.get(&unit).map_or(0, |k| k.kept)
        })
    }
}

/// Whether a pass begun at `began_us` may place another texture at `now_us`
/// with `budget_us` ([`Pace::budget_us`]); the first is always placed, so a
/// pass moves on.
fn within_budget(began_us: u64, now_us: u64, placed: usize, budget_us: u64) -> bool {
    placed == 0 || now_us.saturating_sub(began_us) < budget_us
}

/// Past the target, moves shown textures out of a nearly empty heap into
/// fuller ones (module comment, "Shown textures moved out"), with the
/// rate's bytes: planned under the handles' lock, the new textures made
/// with none held (the host's placement may take its own locks) while the
/// pass is within [`PASS_BUDGET_US`], the exchanges made under it again
/// with each handle checked anew. Once a frame ([`submission`]).
fn evacuate(frame: u64) {
    let policy = crate::texheap::policy();
    if policy.compact == 0 {
        return;
    }
    let began = crate::host::now_us();
    let figures = crate::cardmem::figures();
    let over = figures.is_some_and(|f| f.used > f.target());
    let squeeze = figures.map_or(0, |f| f.squeeze());
    let tight = squeeze >= HURRY_SQUEEZE;
    let wall = figures.filter(|_| policy.adaptive && squeeze == crate::cardmem::SQUEEZE_FULL)
        .map(|f| (f.reserve(), policy.block));
    let now = crate::host::now_ms();
    // The heaps' free space, for the pace (asked of the allocator with no
    // lock of the handles' held).
    let free = if over { crate::texheap::bytes().map(|[heaps, taken]| heaps.saturating_sub(taken)) } else { None };
    let (mut moves, pace) = with_mips(|m| {
        let mover = &mut m.mover;
        let (mut pace, hurry) = pace(policy.compact, free, mover.hurrying, tight, wall);
        if over && policy.adaptive && hurry {
            // Don't wait for producers or a drain. Only slow optional moves.
            let last = LEFT_AFTER_DRAIN.load(Relaxed);
            // A full urgent pass can push foreground copies into the next
            // frame. Reserve space for them before the burst is complete.
            let limit = move_pressure_threshold(pace.copies_most);
            let burst = last >= limit || OPS.try_lock().is_ok_and(|q| {
                // Same lock order as take(). A drain cannot change either
                // count while this snapshot is being inspected.
                let used = FRAME_COPIES.try_lock().ok().map(|taken| *taken);
                q.reaches(remaining_threshold(limit, frame, used), op_copies)
            });
            if burst { pace = foreground_first(pace, COPIES_A_FRAME); }
        }
        if !over {
            // Nothing carried into the next stretch past the target.
            (mover.tokens, mover.at_ms, mover.current, mover.hurrying) = (0, None, None, false);
            return (Vec::new(), pace);
        }
        if hurry {
            // A new heap is weighed at once as the hurry begins.
            if !mover.hurrying {
                mover.choose_at = mover.choose_at.min(frame);
            }
            crate::cardmem::add(crate::cardmem::EVACUATE_HURRIED, 1);
        }
        mover.hurrying = hurry;
        let elapsed = mover.at_ms.map_or(0, |at| now.saturating_sub(at));
        (mover.tokens, mover.at_ms) = (refill(mover.tokens, pace.rate, elapsed), Some(now));
        mover.sweep(&m.slots, &m.store, pace.sweep);
        let Some((unit, live)) = mover.choose(&m.store, frame, pace) else {
            return (Vec::new(), pace);
        };
        if mover.current != Some(unit) {
            mover.current = Some(unit);
            crate::cardmem::add(crate::cardmem::EVACUATE_HEAPS, 1);
            // Its kept textures are dropped: the heap goes back with them.
            let names: Vec<(u64, Name)> = m
                .store
                .kept
                .iter()
                .filter(|(_, n)| m.store.by_name.get(n).and_then(|s| s.piece).is_some_and(|p| p.unit == unit))
                .map(|(&since, &name)| (since, name))
                .collect();
            for (since, name) in names {
                m.store.drop_kept(since, name, frame, false);
            }
        }
        let mut moves = Vec::new();
        let mut copies = 0;
        use std::ops::ControlFlow::{Break, Continue};
        scan_unit(mover, unit, |mover, index| {
            if moves.len() >= pace.move_most { return Break(()); }
            let Some(seen) = mover.at.get(&index).copied() else { return Continue(()) };
            if mover.tokens < seen.piece.bytes {
                return Break(());
            }
            let Ok(r) = record_in(&mut m.slots, seen.handle) else {
                mover.forget(index);
                return Continue(());
            };
            let Some((old, shape, first)) = movable(&m.store, r).filter(|(h, ..)| Arc::as_ptr(h) as usize == seen.hosted)
            else {
                mover.forget(index);
                return Continue(());
            };
            // (Still seen: the next pass may move it.)
            let (levels, slices) = move_layout(shape);
            let n = levels.len() * slices as usize;
            if n == 0 { return Continue(()); }
            if !within_copies(copies, n, pace.copies_most) {
                return Break(());
            }
            let Some(new) = Hosted::for_handle(shape) else { return Continue(()) };
            let (old, shape) = (old.clone(), shape.clone());
            copies += n;
            mover.tokens -= seen.piece.bytes;
            // Seen again by the next sweep, where it lies then.
            mover.forget(index);
            moves.push(Move { handle: seen.handle, unit, floor: live, first, shape, old, new, bytes: seen.piece.bytes });
            if moves.len() >= pace.move_most { Break(()) } else { Continue(()) }
        });
        (moves, pace)
    });
    if moves.is_empty() {
        crate::cardmem::add(crate::cardmem::EVACUATE_US, crate::host::now_us().saturating_sub(began));
        return;
    }
    let _zone = larp_tracy::zone!("mips: shown textures moved out of a nearly empty heap");
    // Made with no lock of the handles' held while the pass is within its
    // time; a texture with no room for it is not made, and the heap is let
    // be for a while. What is left unplaced goes back to the rate.
    let (mut placed, mut no_room, mut unplaced) = (0usize, false, 0u64);
    moves.retain(|mv| {
        if no_room || !within_budget(began, crate::host::now_us(), placed, pace.budget_us) {
            unplaced += mv.bytes;
            return false;
        }
        let made = crate::texheap::evacuating(mv.unit, mv.floor, || {
            mv.new.texture(crate::texevents::Maker::Drain).is_some()
        });
        if made {
            placed += 1;
        } else {
            crate::cardmem::add(crate::cardmem::EVACUATE_NO_ROOM, 1);
            no_room = true;
            unplaced += mv.bytes;
        }
        made
    });
    with_mips(|m| {
        m.mover.tokens = m.mover.tokens.saturating_add(unplaced);
        if no_room && let Some(unit) = m.mover.current.take() {
            m.mover.cool.insert(unit, frame + COOL_FRAMES);
        }
        for mv in moves {
            if !exchange_moved(&mut m.slots, &mut m.store, &mv) {
                continue;
            }
            crate::cardmem::add(crate::cardmem::EVACUATED, 1);
            crate::cardmem::add(crate::cardmem::EVACUATED_BYTES, mv.bytes);
        }
    });
    crate::cardmem::add(crate::cardmem::EVACUATE_US, crate::host::now_us().saturating_sub(began));
}

/// The moved texture `mv.new` (made) is its handle's from now on, after a
/// card copy of every level from the texture shown: if the handle still
/// shows `mv.old` alone with no change open (checked again). The store's
/// entry, if the texture is the store's, names the new texture; its
/// users, hashes and whether it is whole are the old one's. False: nothing
/// is done, and the new texture goes unused.
fn exchange_moved(slots: &mut [Slot], store: &mut Store, mv: &Move) -> bool {
    let Ok(r) = record_in(slots, mv.handle) else { return false };
    if !movable(store, r).is_some_and(|(h, ..)| Arc::ptr_eq(h, &mv.old)) {
        return false;
    }
    let (levels, slices) = move_layout(&mv.shape);
    let Some(subresources) = complete_move(levels, slices, |level, slice| {
        Some((subresource(&mv.shape, &mv.old, level, slice)?, subresource(&mv.shape, &mv.new, level, slice)?))
    }) else { return false };
    add(CARD_COPIES, subresources.len() as u64);
    add(CARD_BYTES, mv.bytes);
    let ops = vec![Op::Copy { from: mv.old.clone(), into: mv.new.clone(), subresources, moved: true }];
    exchange(mv.handle, r, mv.first, mv.shape.clone(), mv.new.clone(), ops);
    if let Some(s) = r.shown_name.and_then(|name| store.by_name.get_mut(&name))
        && Arc::ptr_eq(&s.hosted, &mv.old)
    {
        s.hosted = mv.new.clone();
    }
    r.shown = Some((mv.first, mv.shape.clone(), mv.new.clone()));
    true
}

#[cfg(test)]
mod mover_tests {
    use super::{
        BURST_SECONDS, CHOOSE_EVERY, HURRY_FROM, HURRY_FROM_TIGHT, HURRY_MOVE_COPIES_MOST, HURRY_UNTIL,
        HURRY_UNTIL_TIGHT, MOVE_COPIES_MOST, MOVE_MOST, Mover,
        PASS_BUDGET_US, Pace, SWEEP, Seen, Sparse, UnitSeen, claims_pass, heap_to_empty, refill, scan_unit, within_budget,
        within_copies,
    };
    use std::sync::atomic::AtomicU64;

    const MB: u64 = 1 << 20;
    const BLOCK: u64 = 16 * MB;

    fn pace(rate: u64, free: Option<u64>, hurrying: bool, tight: bool) -> (Pace, bool) {
        super::pace(rate, free, hurrying, tight, None)
    }

    fn sparse(unit: u64, live: u64, movable: u64) -> Sparse {
        Sparse { unit, size: BLOCK, live, movable }
    }

    #[test]
    fn the_pass_hurries_from_300_mb_of_free_space_until_it_is_under_240() {
        let rate = 96 * MB;
        let calm = Pace {
            budget_us: PASS_BUDGET_US,
            move_most: MOVE_MOST,
            rate,
            choose_every: CHOOSE_EVERY,
            sweep: SWEEP,
            part: 4,
            copies_most: MOVE_COPIES_MOST,
        };
        assert_eq!(pace(rate, None, false, false), (calm, false), "no figure, no hurry");
        assert_eq!(pace(rate, None, true, false), (calm, false));
        assert_eq!(pace(rate, Some(HURRY_FROM - 1), false, false), (calm, false));
        let (hurried, hurry) = pace(rate, Some(HURRY_FROM), false, false);
        assert!(hurry);
        assert_eq!(hurried.rate, 3 * rate);
        assert_eq!((hurried.choose_every, hurried.part), (1, 2));
        assert!(hurried.move_most >= 8 && hurried.move_most <= 12, "{hurried:?}");
        assert!(hurried.sweep > SWEEP);
        // Under 2 ms a frame with what the look and the moves took besides
        // (Test #9: 0.6-1.1 ms with 0.5 ms of placing).
        assert!(hurried.budget_us > PASS_BUDGET_US && hurried.budget_us <= 1_500, "{hurried:?}");
        // Held between the two marks once begun; not begun between them.
        assert_eq!(pace(rate, Some(HURRY_UNTIL), true, false), (hurried, true));
        assert_eq!(pace(rate, Some(HURRY_UNTIL), false, false), (calm, false));
        assert_eq!(pace(rate, Some(HURRY_UNTIL - 1), true, false), (calm, false));
    }

    #[test]
    fn near_the_wall_the_pass_hurries_from_160_mb_until_it_is_under_112() {
        let rate = 96 * MB;
        let (hurried, _) = pace(rate, Some(HURRY_FROM), false, false);
        let (calm, _) = pace(rate, None, false, false);
        // Test #18's free space at the collapse: 233 MB, calm then; tight now.
        assert_eq!(pace(rate, Some(233 * MB), false, false), (calm, false));
        assert_eq!(pace(rate, Some(233 * MB), false, true), (hurried, true));
        assert_eq!(pace(rate, Some(HURRY_FROM_TIGHT - 1), false, true), (calm, false));
        assert_eq!(pace(rate, Some(HURRY_FROM_TIGHT), false, true), (hurried, true));
        assert_eq!(pace(rate, Some(HURRY_UNTIL_TIGHT), true, true), (hurried, true));
        assert_eq!(pace(rate, Some(HURRY_UNTIL_TIGHT - 1), true, true), (calm, false));
        assert_eq!(pace(rate, None, true, true), (calm, false), "no figure, no hurry");
        // Over the reserve of the small card's budget (107 MB of 5,152): the
        // hurry never empties what the next textures take.
        let reserve = crate::cardmem::reserve_for(5152 * MB, true);
        assert!(HURRY_UNTIL_TIGHT > reserve, "{reserve}");
    }

    #[test]
    fn full_pressure_compaction_tracks_the_reserve_without_raising_move_limits() {
        let rate = 96 * MB;
        for budget in [3456, 5152, 6000] {
            let reserve = crate::cardmem::reserve_for(budget * MB, true);
            let at = |free, active| super::pace(rate, free, active, true, Some((reserve, BLOCK)));
            let hurried = pace(rate, Some(HURRY_FROM), false, true);
            let calm = pace(rate, None, false, true);
            assert_eq!(at(Some(reserve + 2 * BLOCK), false), hurried);
            assert_eq!(at(Some(reserve + 2 * BLOCK - 1), false), calm);
            assert_eq!(at(Some(reserve + BLOCK), true), hurried);
            assert_eq!(at(Some(reserve + BLOCK - 1), true), calm);
            assert_eq!(at(None, true), calm);
        }
    }

    #[test]
    fn a_full_copy_backlog_bounds_optional_moves_but_keeps_progress() {
        let (normal, _) = pace(1, None, false, false);
        let (urgent, _) = pace(1, Some(HURRY_FROM), false, true);
        assert_eq!(super::foreground_first(urgent, 511), urgent);
        assert_eq!(super::foreground_first(normal, u64::MAX), normal);
        let limited = super::foreground_first(urgent, 512);
        assert_eq!((limited.copies_most, limited.move_most), (MOVE_COPIES_MOST, MOVE_MOST));
        assert!(within_copies(0, 72, limited.copies_most));
        assert!(!within_copies(72, 1, limited.copies_most));
        let copies = |p: Pace| (0..p.move_most).take_while(|i| within_copies(i * 12, 12, p.copies_most)).count() * 12;
        assert_eq!((copies(urgent), copies(limited)), (144, 48));
        assert_eq!(super::foreground_first(urgent, 0), urgent);
    }

    #[test]
    fn a_pass_s_moves_stop_at_its_copies_and_the_first_always_moves() {
        assert!(within_copies(0, 500, MOVE_COPIES_MOST), "the first moves the pass on");
        assert!(within_copies(48, 12, MOVE_COPIES_MOST));
        assert!(!within_copies(60, 12, MOVE_COPIES_MOST));
        // A cube of 12 levels (72 copies): one a calm pass, two in a hurry.
        assert!(!within_copies(72, 72, MOVE_COPIES_MOST));
        assert!(within_copies(72, 72, HURRY_MOVE_COPIES_MOST));
        assert!(!within_copies(144, 72, HURRY_MOVE_COPIES_MOST));
        // The sum of copies does not overflow past the bound.
        assert!(!within_copies(usize::MAX - 1, 1000, MOVE_COPIES_MOST));
        let (hurried, _) = pace(1, Some(HURRY_FROM), false, false);
        assert_eq!(hurried.copies_most, HURRY_MOVE_COPIES_MOST);
    }

    #[test]
    fn mover_preserves_the_occupancy_floor_and_tie_break_in_one_pass() {
        let units = [sparse(3, MB, MB), sparse(1, MB, MB), sparse(4, MB / 2, 0)];
        for part in [2, 4] {
            assert_eq!(super::best_heap(units.into_iter(), BLOCK, part, |_| 0), Some((1, MB)));
            assert_eq!(super::best_heap(units.into_iter().rev(), BLOCK, part, |_| 0), Some((1, MB)));
        }
    }

    #[test]
    fn mover_skips_cache_for_a_clear_winner_and_matches_full_ranking() {
        let ready = [sparse(1, 3 * MB, MB), sparse(2, MB, MB)];
        assert_eq!(super::best_heap(ready.into_iter(), BLOCK, 2, |_| panic!()), Some((2, MB)));
        let mut seed = 41u32;
        for n in 0..=128 {
            let mut units = Vec::new();
            for id in 0..n {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let live = u64::from((seed >> 16) % 17) * MB;
                let movable = (u64::from(seed % 11) * MB).min(live);
                units.push(sparse(id, live, movable));
            }
            for part in [2, 4] {
                let kept = |id: u64| (id % 4) * MB;
                let expected = units.iter()
                    .filter(|u| u.live > 0 && u.live * part <= BLOCK && u.movable + kept(u.unit) >= u.live)
                    .min_by_key(|u| (u.live, u.unit)).map(|u| (u.unit, u.live));
                assert_eq!(super::best_heap(units.iter().copied(), BLOCK, part, kept), expected);
                assert_eq!(super::best_heap(units.iter().rev().copied(), BLOCK, part, kept), expected);
            }
        }
    }

    #[test]
    fn only_sparse_heaps_with_missing_bytes_need_the_cache_index() {
        let units = [sparse(0, 0, 0), sparse(1, 9 * MB, 0), sparse(2, MB, MB)];
        assert_eq!(super::best_heap(units.into_iter(), BLOCK, 2, |_| panic!()), Some((2, MB)));
        let units = [sparse(3, 3 * MB, MB), sparse(4, 2 * MB, MB)];
        let best = super::best_heap(units.into_iter(), BLOCK, 2, |id| if id == 3 { 2 * MB } else { MB - 1 });
        assert_eq!(best, Some((3, 3 * MB)));
    }

    #[test]
    fn in_a_hurry_heaps_half_taken_are_emptied_the_least_taken_first() {
        let units = [sparse(1, 8 * MB, 8 * MB), sparse(2, 6 * MB, 6 * MB), sparse(3, 8 * MB + 1, 8 * MB + 1)];
        assert_eq!(heap_to_empty(&units, BLOCK, 4), None, "none a quarter taken");
        assert_eq!(heap_to_empty(&units, BLOCK, 2), Some(2));
        assert_eq!(heap_to_empty(&units[..1], BLOCK, 2), Some(1));
        assert_eq!(heap_to_empty(&units[2..], BLOCK, 2), None, "past half is never emptied");
        // Bytes that cannot be moved still keep a heap.
        assert_eq!(heap_to_empty(&[sparse(4, 6 * MB, 5 * MB)], BLOCK, 2), None);
    }

    #[test]
    fn the_nearly_empty_heap_with_the_least_taken_is_emptied_first() {
        let units = [sparse(1, 3 * MB, 3 * MB), sparse(2, MB, MB), sparse(3, 2 * MB, 2 * MB)];
        assert_eq!(heap_to_empty(&units, BLOCK, 4), Some(2));
    }

    #[test]
    fn a_heap_past_a_quarter_taken_is_not_emptied() {
        let units = [sparse(1, 4 * MB + 1, 4 * MB + 1), sparse(2, 4 * MB, 4 * MB)];
        assert_eq!(heap_to_empty(&units, BLOCK, 4), Some(2));
        assert_eq!(heap_to_empty(&units[..1], BLOCK, 4), None);
    }

    #[test]
    fn a_heap_with_bytes_that_cannot_be_moved_is_not_emptied() {
        // Textures of another owner (a loaded handle's, the registry's) or
        // shown by several handles hold it: moving the rest frees nothing.
        let units = [sparse(1, 2 * MB, MB), sparse(2, 3 * MB, 3 * MB)];
        assert_eq!(heap_to_empty(&units, BLOCK, 4), Some(2));
        assert_eq!(heap_to_empty(&units[..1], BLOCK, 4), None);
    }

    #[test]
    fn only_the_pools_heaps_and_none_already_empty() {
        let own = Sparse { unit: 1, size: 40 * MB, live: MB, movable: MB };
        let gone = sparse(2, 0, 0);
        assert_eq!(heap_to_empty(&[own, gone], BLOCK, 4), None);
        assert_eq!(heap_to_empty(&[], BLOCK, 4), None);
    }

    #[test]
    fn the_rate_is_dosed_and_a_quiet_stretch_carries_one_second_at_most() {
        let rate = 96 * MB;
        // 30 fps: about 3.2 MB a submission.
        assert_eq!(refill(0, rate, 33), rate * 33 / 1000);
        assert_eq!(refill(0, rate, 60_000), rate * BURST_SECONDS);
        assert_eq!(refill(rate, rate, 1000), rate * BURST_SECONDS);
        assert_eq!(refill(5, 0, 1000), 0, "a rate of 0 moves nothing");
    }

    #[test]
    fn one_pass_a_frame_however_many_submissions_it_has() {
        // Test #7: the pass at every submission of a frame took preparing
        // from 6 to 27-41 ms.
        let last = AtomicU64::new(0);
        assert!(claims_pass(&last, 0), "frame 0 has its pass");
        for _ in 0..40 {
            assert!(!claims_pass(&last, 0));
        }
        assert!(claims_pass(&last, 1));
        assert!(!claims_pass(&last, 1));
        assert!(claims_pass(&last, 7), "frames skipped are no matter");
        assert!(claims_pass(&last, u64::MAX), "no frame is taken for none");
    }

    #[test]
    fn a_pass_places_no_more_once_its_time_is_spent_but_always_one() {
        assert!(within_budget(1_000, 1_000, 0, PASS_BUDGET_US));
        assert!(within_budget(1_000, 1_000 + PASS_BUDGET_US - 1, 3, PASS_BUDGET_US));
        assert!(!within_budget(1_000, 1_000 + PASS_BUDGET_US, 1, PASS_BUDGET_US));
        assert!(within_budget(1_000, 1_000 + 10 * PASS_BUDGET_US, 0, PASS_BUDGET_US), "the first moves the pass on");
        assert!(within_budget(5_000, 1_000, 2, PASS_BUDGET_US), "a clock read out of order takes none of the time");
    }

    fn seen(handle: u64, unit: u64, bytes: u64) -> Seen {
        Seen { handle, hosted: handle as usize, piece: crate::texheap::Piece { unit, bytes, size: BLOCK } }
    }

    #[test]
    fn test40_unit_visit_matches_snapshot_after_stale_slots_and_removal() {
        use std::ops::ControlFlow::{Break, Continue};
        for n in [0, 1, 11, 12, 13, 100, 1024] {
            for stop in [1, 4, 12, 13, 900, 2048] {
                let mut m = Mover::default();
                let ids: Vec<_> = (0..n).map(|i| i * 3).collect();
                for &i in ids.iter().rev() { m.note(i, seen(i as u64, 7, MB)); }
                m.note(1, seen(1, 3, MB));
                let mut got = Vec::new();
                scan_unit(&mut m, 7, |m, i| {
                    got.push(i);
                    if i % 2 == 0 { m.forget(i); }
                    if got.len() == stop { Break(()) } else { Continue(()) }
                });
                assert_eq!(got, ids[..ids.len().min(stop)]);
                for (pos, id) in ids.iter().enumerate() {
                    assert_eq!(m.at.contains_key(id), pos >= stop || id % 2 != 0);
                }
                assert_eq!(m.by_unit[&3].shown, MB);
                scan_unit(&mut m, 7, |m, i| { m.forget(i); Continue(()) });
                assert!(!m.by_unit.contains_key(&7));
            }
        }
    }

    #[test]
    fn what_was_seen_in_a_heap_is_summed_as_it_comes_and_goes() {
        let mut m = Mover::default();
        m.note(1, seen(1, 10, MB));
        m.note(2, seen(2, 10, 2 * MB));
        m.note(3, seen(3, 20, MB));
        assert_eq!(m.by_unit[&10], UnitSeen { indices: [1, 2].into(), shown: 3 * MB, size: BLOCK });
        // Seen again elsewhere: it leaves the first heap.
        m.note(2, seen(2, 20, 2 * MB));
        assert_eq!(m.by_unit[&10].shown, MB);
        assert_eq!(m.by_unit[&20].shown, 3 * MB);
        m.forget(1);
        assert!(!m.by_unit.contains_key(&10), "a heap with nothing seen goes");
        m.forget(1);
        m.forget(3);
        m.forget(2);
        assert!(m.by_unit.is_empty() && m.at.is_empty());
    }
}

/// Diagnostics builds with `LARP_KEPT_CHECK=1` (read once): a change
/// answered from the store is still read and detiled as before, and the
/// hash of each piece it detiles is compared with the hash of what filled
/// the found texture there ([`Stored::hashes`], made at its fill and
/// carried through the card copies of the levels a change keeps). The
/// found texture is the one shown all the same.
fn kept_check() -> bool {
    #[cfg(feature = "diagnostics")]
    {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| std::env::var_os("LARP_KEPT_CHECK").is_some_and(|v| v == "1"))
    }
    #[cfg(not(feature = "diagnostics"))]
    false
}

/// How many differences [`compare`] says, each with its piece.
const DIFFERENCES_SAID: u64 = 8;
static DIFFERENCES: AtomicU64 = AtomicU64::new(0);

/// The pieces a read for the check detiled (`hashes`) against what filled
/// the found texture: counted compared and different, the first few said.
fn compare(check: &Check, handle: u64, hashes: &[((u32, u32), u64)]) {
    for &((level, slice), hash) in hashes {
        let Some(&(expected, kind, shifted)) = check.expected.as_ref().and_then(|e| e.get(&(level, slice))) else {
            add(CHECK_UNCOMPARED, 1);
            continue;
        };
        add(CHECK_COMPARED, 1);
        if expected == hash {
            continue;
        }
        add(CHECK_DIFFERENT, 1);
        let what = || {
            format!(
                "{:?}: level {level} slice {slice} read by handle {handle:#x} ({:?}, shifted {}) differs from what filled \
                 the found texture there (read by a handle {kind:?}, shifted {shifted})",
                check.name, check.kind, check.shifted
            )
        };
        if DIFFERENCES.fetch_add(1, Relaxed) < DIFFERENCES_SAID {
            tracing::debug!("kept mip textures: the check: {}", what());
        }
        premise(KEPT_DIFFERENT, what);
    }
}

// ---------------------------------------------------------------------------
// Loaded handles.

/// A loaded texture at its place (`tex_init_loaded_q`, replaced whole in
/// the front end): what [`hand_out_loaded`] takes.
#[derive(Clone, Copy, Debug)]
pub struct Loaded {
    /// The title's texture object (its address: a name for the
    /// diagnostics).
    pub texture: usize,
    /// The console description as it stands when the title creates the
    /// texture's resource (the level count cut to what its bytes hold).
    pub desc: [u32; 14],
    /// The texture's bytes in title memory, whole there (a resource's
    /// chunks are read before its place), and their size.
    pub memory: usize,
    pub size: u64,
    /// Maximum prefix the title's CPU row reader can address for this width.
    pub row_prefix_len: usize,
}

/// A loaded handle's own part of its record.
struct Loading {
    /// The texture's memory field names the handle ([`field_names`]), and
    /// whether the front end has said so once (before that the handle lives
    /// whatever names it: the title is creating its resource).
    field: bool,
    told: bool,
    /// The layer's resource objects at the handle that live
    /// (`crate::resource` `at_handle`).
    objects: u32,
    /// Original bytes, including tile padding that no GPU readback can supply.
    /// Discarded when a resource object can start changing the texture.
    row_prefix: Option<Arc<[u8]>>,
    /// Its upload while the drain has not sent it ([`sent`]): where
    /// [`level_image`] reads its levels; and whether the drain has sent its
    /// upload and exchange (its texture is in its resting state from then).
    unsent: Option<Unsent>,
    sent: bool,
}

/// A loaded handle's upload memory, kept until its upload is on the queue.
struct Unsent {
    /// Keeps the memory mapped.
    _buffer: ID3D12Resource,
    /// The mapping's start: the footprints' offsets are from there.
    base: *const u8,
    copies: Copies,
}
// SAFETY: the mapping of a live upload buffer the card only reads; it is
// read under the handles' lock.
unsafe impl Send for Unsent {}

thread_local! {
    /// The loaded textures handed out on this thread since its last place
    /// ended ([`placed_pages`]): handle, memory, bytes.
    static NOTES: std::cell::RefCell<Vec<(u64, usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A handle for loaded texture `l`, its texture complete at once: the bytes
/// at `l.memory` are detiled here, on the calling thread, into upload
/// memory by the full layout of `l.desc` (the levels and places the texture
/// events take for the description, `crate::texevents::handle_shape`), and
/// their upload is queued for the next submission's drain; the handle shows
/// that texture from now on, and its level set never changes. The texture
/// rests in the shader-read and copy-source states
/// (`crate::texevents::Hosted::for_loaded`). Its range is noted for this
/// thread's place ([`placed_pages`]). Never 0.
pub fn hand_out_loaded(l: &Loaded) -> u64 {
    let _zone = larp_tracy::zone!("mips: a loaded texture handed out");
    add(LOADED_HANDED, 1);
    let key = crate::resource::placed_desc_key(&l.desc);
    let shape = crate::texevents::handle_shape(&key, 0);
    let hosted = shape.as_deref().and_then(Hosted::for_loaded);
    let texture = l.texture;
    let ticket = crate::pager::late::loading_ticket();
    let mut complete_upload = false;
    let bytes: &[u8] = if l.memory == 0 || l.size == 0 {
        &[]
    } else {
        // SAFETY: the title's storage read filled this range before placement.
        unsafe { std::slice::from_raw_parts(l.memory as *const u8, l.size as usize) }
    };
    let prefix_len = l.row_prefix_len.min(bytes.len());
    let row_prefix = (prefix_len != 0).then(|| Arc::from(&bytes[..prefix_len]));
    let range = Range {
        kind: Kind::Whole,
        texinfo: l.texture,
        class: 0,
        desc: l.desc,
        first: 0,
        size: l.size,
        cpu_read: false,
        shifted: false,
        content: None,
    };
    let mut record = Record {
        range,
        key,
        shown: None,
        shown_name: None,
        shown_whole: false,
        shown_hashes: None,
        target: 0,
        changes: VecDeque::new(),
        next_change: 0,
        cpu_slices: BTreeMap::new(),
        cpu_image: None,
        loaded: Some(Box::new(Loading { field: false, told: false, objects: 0, row_prefix, unsent: None, sent: false })),
    };
    let mut ops = Vec::new();
    match (&shape, &hosted) {
        (Some(shape), Some(hosted)) if !bytes.is_empty() => {
            let mips = shape.layout().desc.mips;
            let d = detile(shape, hosted, (0, mips), 0, bytes, false, None, LOADED_BYTES, false, false, None);
            let layout = shape.layout();
            let slices = if layout.desc.dimension == larp_formats::texture::Dimension::Tex3d { 1 } else { layout.slices };
            let missing = (mips * slices) as usize - d.done.len().min((mips * slices) as usize);
            complete_upload = !d.misplaced && missing == 0 && d.upload.is_some();
            if d.misplaced || missing > 0 {
                premise(PLACE, || {
                    format!(
                        "loaded texture {texture:#x}: {missing} of its (level, slice) pieces are not in its {:#x} bytes \
                         where the layout puts them (size {:#x}): not uploaded",
                        l.size, layout.size
                    )
                });
            }
            if let Some(Op::Upload { buffer, copies, .. }) = &d.upload
                && let Some(loading) = record.loaded.as_mut()
            {
                loading.unsent = Some(Unsent { _buffer: buffer.clone(), base: d.base, copies: copies.clone() });
            }
            ops.extend(d.upload);
            ops.push(Op::Shows { handle: 0, hosted: hosted.clone(), loaded: true });
            record.shown = Some((0, shape.clone(), hosted.clone()));
        }
        _ => premise(PLACE, || {
            format!(
                "the layout library knows no console layout of loaded texture {texture:#x}'s description, or it has \
                 no bytes: it is not uploaded"
            )
        }),
    }
    let handle = with_mips(|m| {
        let handle = insert(m, record);
        if handle == HANDLE {
            return handle;
        }
        // The entry and the ops under the queue's lock, as at a change's
        // completion: a drain takes both or neither.
        if let (Some(shape), Some(hosted)) = (&shape, &hosted)
            && let Some(Op::Shows { handle: h, .. }) = ops.last_mut()
        {
            *h = handle;
            let mut queued = OPS.lock().unwrap_or_else(|e| e.into_inner());
            let generation = crate::pager::late::note_loaded(ticket, l.memory, l.size as usize, handle);
            crate::texevents::handle_shows(
                handle, key, 0, shape.clone(), hosted.clone(), generation.filter(|_| complete_upload),
            );
            queued.append(ops);
        }
        handle
    });
    if handle != HANDLE {
        NOTES.with(|n| n.borrow_mut().push((handle, l.memory, l.size as usize)));
    }
    handle
}

/// Whether `handle` is a loaded handle that lives.
pub fn is_loaded(handle: u64) -> bool {
    with_mips(|m| record(m, handle).is_ok_and(|r| r.loaded.is_some()))
}

/// Whether the texture's memory field names loaded handle `handle`: true
/// when `tex_create_d3d_resource` has returned and kept it there, false
/// when it has not (it kept 0, or took a committed way) and from the
/// replaced `tex_release`. The handle is released when neither the field
/// nor an object of the layer's names it any more; one that nothing names
/// when the front end first says is counted. Idempotent; a handle of the
/// other kind, or one not known, is left alone.
pub fn field_names(handle: u64, names: bool) {
    with_mips(|m| {
        let Ok(r) = record(m, handle) else { return };
        let Some(l) = r.loaded.as_mut() else { return };
        let first = !l.told;
        l.told = true;
        l.field = names;
        if l.field || l.objects > 0 {
            return;
        }
        if first {
            add(UNNAMED, 1);
        }
        add(LOADED_RELEASED, 1);
        free(m, handle);
    });
}

/// The answer to an object asked for at a handle (`crate::resource`
/// `create_at_address`, device method 0x428).
pub(crate) enum AtHandle {
    /// A mip handle, or one not known: success with no object, as before.
    Mip,
    /// A loaded handle: an object whose texture is this one, in this
    /// resting state (a host resource state).
    Loaded(ID3D12Resource, u32),
    /// Refused (said).
    Refused,
}

/// An object of description `words` in initial layout `layout` (the title's
/// barrier layout) asked for at `handle`. At a loaded handle the object
/// names the handle from here until [`object_gone`] (also when its texture
/// cannot be made: then it is gone here).
pub(crate) fn object_asked(handle: u64, words: &[u32; 14], layout: u32) -> AtHandle {
    let hosted = with_mips(|m| {
        let r = match record(m, handle) {
            Ok(r) => r,
            Err(kind) => {
                add(OBJECTS_ASKED, 1);
                premise(kind, || format!("a resource object asked for at {handle:#x}"));
                return Err(AtHandle::Mip);
            }
        };
        if r.loaded.is_none() {
            add(OBJECTS_ASKED, 1);
            return Err(AtHandle::Mip);
        }
        let texinfo = r.range.texinfo;
        // The description's layout word (11) names how the memory at the
        // address is tiled. The title leaves it 0 where the place named
        // one, in the place's own tracked path (`tex_create_d3d_resource`,
        // its description made with no swizzle allowed, 0x14193E066) and in
        // the promotion of a placed texture
        // (`tex_ensure_d3d_resource_at_address` 0x1456F7FC0): the object is
        // of the same texels, which the handle's texture holds detiled, so
        // a 0 there is the handle's own.
        let mut asked = crate::resource::placed_desc_key(words);
        if asked[11] == 0 {
            asked[11] = r.key[11];
        }
        if asked != r.key {
            premise(OTHER_DESC, || {
                format!(
                    "a resource object asked for at loaded handle {handle:#x} (texture {texinfo:#x}) with description \
                     {words:x?}, not the handle's {:x?}: refused",
                    r.key
                )
            });
            return Err(AtHandle::Refused);
        }
        // The layouts that write: render target, unordered access, depth
        // write, copy and resolve destination, and the queue-specific
        // unordered access and copy destination ones.
        const WRITES: [u32; 9] = [2, 3, 4, 8, 10, 20, 23, 26, 29];
        if WRITES.contains(&layout) {
            premise(LAYOUT, || {
                format!(
                    "a resource object asked for at loaded handle {handle:#x} (texture {texinfo:#x}) in layout {layout}, \
                     which writes"
                )
            });
        }
        let Some((_, _, hosted)) = r.shown.clone() else {
            premise(PLACE, || format!("a resource object asked for at loaded handle {handle:#x}, which has no texture: refused"));
            return Err(AtHandle::Refused);
        };
        if let Some(l) = r.loaded.as_mut() {
            l.objects += 1;
        }
        Ok(hosted)
    });
    let hosted = match hosted {
        Ok(hosted) => hosted,
        Err(answer) => return answer,
    };
    // Made outside the handles' lock (the object names the handle already,
    // so it lives meanwhile).
    match hosted.texture(crate::texevents::Maker::Slot) {
        Some(texture) => {
            // The reference acquired above pins the record. Invalidate before
            // publishing the object, even if it starts in a read-only layout.
            with_mips(|m| {
                if let Ok(r) = record(m, handle)
                    && let Some(l) = r.loaded.as_mut()
                {
                    l.row_prefix = None;
                }
            });
            add(OBJECTS_MADE, 1);
            AtHandle::Loaded(texture.clone(), hosted.rest().0 as u32)
        }
        None => {
            premise(PLACE, || format!("a resource object asked for at loaded handle {handle:#x}, whose texture the host did not make: refused"));
            object_gone(handle);
            AtHandle::Refused
        }
    }
}

/// The layer's object at loaded handle `handle` is gone (the title's last
/// Release landed, or the object was refused): it names the handle no
/// more.
pub(crate) fn object_gone(handle: u64) {
    with_mips(|m| {
        let Ok(r) = record(m, handle) else { return };
        let Some(l) = r.loaded.as_mut() else { return };
        l.objects = l.objects.saturating_sub(1);
        if !l.told || l.field || l.objects > 0 {
            return;
        }
        add(LOADED_RELEASED, 1);
        free(m, handle);
    });
}

/// The title mapped the layer's object at loaded handle `handle`: it is
/// given the handle, which faults where it is used as an address.
pub(crate) fn object_mapped(handle: u64) {
    premise(MAPPED, || format!("the resource object at loaded handle {handle:#x} was mapped: given the handle"));
}

/// A texture view (`view`) or object of the title's, of description `desc`,
/// at `address` in the streaming arena. A resource's texture there is a
/// loaded texture, at its handle; the title's kind-3 external allocations
/// are in the arena too and hold textures of their own at their address
/// (the video planes, the composed sets, the render targets made in them),
/// which no place
/// covers. So the premise is broken by a texture in a resource's physical
/// chunk: one already placed (a streamed final range,
/// `crate::streamed::placed`), or one this thread's place is making, which
/// is known only at its end ([`placed_arena_textures`]): the texture is
/// noted for this thread until then.
pub(crate) fn arena_texture(address: u64, view: bool, desc: &[u32; 14]) {
    if crate::finals::in_class(crate::finals::Class::Streamed, address as usize) {
        in_chunk(address, view, desc);
        return;
    }
    ARENA_NOTES.with(|n| {
        let mut n = n.borrow_mut();
        if n.len() == ARENA_NOTED {
            n.pop_front();
        }
        n.push_back((address, view, *desc));
    });
}

/// At the end of a place on this thread (`crate::streamed::placed`, with
/// the place's physical chunks): the arena textures noted on this thread
/// since its last place that lie in one of them break the premise; the
/// notes go, whatever they were.
pub(crate) fn placed_arena_textures(chunks: &[(usize, usize)]) {
    let notes = ARENA_NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()));
    for (address, view, desc) in notes {
        let at = address as usize;
        if chunks.iter().any(|&(c, n)| at >= c && at - c < n) {
            in_chunk(address, view, &desc);
        }
    }
}

/// A texture of the title's in a resource's chunk ([`arena_texture`]).
/// Beside the premise's count, each kind and description is said the first
/// time it is seen, so a run names what the title makes there (the first
/// [`ARENA_SAID`] of them).
fn in_chunk(address: u64, view: bool, desc: &[u32; 14]) {
    let kind = if view { "view" } else { "object" };
    premise(ARENA, || format!("a texture {kind} at {address:#x}, in a resource's chunk, of description {desc:x?}"));
    let mut seen = ARENA_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < ARENA_SAID && seen.insert((view, *desc)) {
        tracing::debug!(
            "mip handles: a texture {kind} in a resource's chunk of a description not seen there before \
             (number {} of at most {ARENA_SAID} said): at {address:#x}, description {desc:x?}",
            seen.len()
        );
    }
}

/// How many distinct textures in a resource's chunk [`in_chunk`] says.
const ARENA_SAID: usize = 64;
static ARENA_SEEN: Mutex<BTreeSet<(bool, [u32; 14])>> = Mutex::new(BTreeSet::new());

/// The arena textures a thread notes at most until its next place ends:
/// the oldest go first (a thread that never places, a view writer, holds
/// no more).
const ARENA_NOTED: usize = 256;

thread_local! {
    /// The arena textures not in a placed chunk made on this thread since
    /// its last place ended ([`arena_texture`]): address, view, description.
    static ARENA_NOTES: std::cell::RefCell<VecDeque<(u64, bool, [u32; 14])>> =
        const { std::cell::RefCell::new(VecDeque::new()) };
}

/// The drain sent the uploads queued ahead of `loaded_handles`' exchanges
/// (`Host::mips_send`, after its list is on the graphics queue): a loaded
/// handle's levels are read on the card from here on ([`level_image`]),
/// and its upload memory goes. Streamed level exchanges never own `Loading`,
/// so callers pass only loaded handles to avoid contending on `MIPS` for a no-op.
pub(crate) fn sent_batch(loaded_handles: &[u64]) {
    if !loaded_handles.is_empty() {
        with_mips(|m| {
            for &handle in loaded_handles {
                mark_sent(m, handle);
            }
        });
    }
}

fn mark_sent(m: &mut Mips, handle: u64) {
    // A load may have been released and its index reused since enqueue.
    if let Ok(r) = record(m, handle)
        && let Some(l) = r.loaded.as_mut()
    {
        l.unsent = None;
        l.sent = true;
    }
}

#[cfg(test)]
mod sent_tests {
    use super::*;

    fn fixture(loaded: bool) -> Record {
        Record {
            range: Range {
                kind: Kind::Whole, texinfo: 0, class: 0, desc: [0; 14], first: 0, size: 0,
                cpu_read: false, shifted: false, content: None,
            },
            key: [0; 14], shown: None, shown_name: None, shown_whole: false, shown_hashes: None,
            target: 0, changes: VecDeque::new(), next_change: 0, cpu_slices: BTreeMap::new(), cpu_image: None,
            loaded: loaded.then(|| Box::new(Loading {
                field: false, told: false, objects: 0, row_prefix: None, unsent: None, sent: false,
            })),
        }
    }

    #[test]
    fn recycled_mip_slot_forgets_its_heap_and_rejects_a_stale_free() {
        let mut m = Mips::default();
        let old = insert(&mut m, fixture(false));
        let (index, _) = parts(old).unwrap();
        let piece = crate::texheap::Piece { unit: 3, size: 64, bytes: 8 };
        m.mover.note(index, Seen { handle: old, hosted: 7, piece });
        assert!(recycle_slot(&mut m, old));
        assert!(!recycle_slot(&mut m, old));
        assert!(m.mover.at.is_empty() && m.mover.by_unit.is_empty());
        let new = insert(&mut m, fixture(false));
        assert_ne!(old, new);
        assert_eq!(parts(new).unwrap().0, index);
        m.mover.note(index, Seen { handle: new, hosted: 7, piece });
        assert!(!recycle_slot(&mut m, old));
        assert_eq!(m.mover.by_unit[&3].shown, 8);
        assert!(record(&mut m, new).is_ok());
        assert!(m.free.is_empty());
    }

    #[test]
    fn test40_only_the_live_loaded_generation_is_notified() {
        let mut m = Mips::default();
        let plain = insert(&mut m, fixture(false));
        let loaded = insert(&mut m, fixture(true));
        let (i, generation) = parts(loaded).unwrap();
        mark_sent(&mut m, handle_of(i, generation + 1));
        mark_sent(&mut m, plain);
        assert!(!record(&mut m, loaded).unwrap().loaded.as_ref().unwrap().sent);
        mark_sent(&mut m, loaded);
        assert!(record(&mut m, loaded).unwrap().loaded.as_ref().unwrap().sent);
        assert!(record(&mut m, plain).unwrap().loaded.is_none());

        // Also verify sent_batch on empty slice is a clean no-op.
        sent_batch(&[]);
    }

    #[test]
    #[ignore = "isolated CPU cost of sent notifications"]
    fn test40_bench_sent() {
        use std::hint::black_box;
        for every in [0, 16, 1] {
            let mut m = Mips::default();
            let items: Vec<_> = (0..4096).map(|i| {
                let loaded = every != 0 && i % every == 0;
                (insert(&mut m, fixture(loaded)), loaded)
            }).collect();
            let lock = Mutex::new(m);
            let mut samples = [Vec::new(), Vec::new()];
            for pass in 0..11 {
                for mode in [pass % 2, 1 - pass % 2] {
                    let now = std::time::Instant::now();
                    for _ in 0..32 {
                        for &(h, loaded) in black_box(&items) {
                            if mode == 0 || loaded {
                                mark_sent(&mut lock.lock().unwrap(), h);
                            }
                        }
                    }
                    samples[mode].push(now.elapsed().as_micros());
                    let mut m = lock.lock().unwrap();
                    for &(h, _) in &items {
                        if let Some(l) = record(&mut m, h).unwrap().loaded.as_mut() {
                            assert!(l.sent);
                            l.sent = false;
                        }
                    }
                }
            }
            for s in &mut samples { s.sort_unstable(); }
            println!("loaded every={every} us {} -> {}", samples[0][5], samples[1][5]);
        }
    }
}

/// A reader's plain image of title level `level` of loaded handle
/// `handle`'s texture: tight rows (of blocks), slices in order. From its
/// upload memory while the drain has not sent its upload; else copied on
/// the card into a read-back buffer by a list of the layer's own on the
/// graphics queue, behind the upload, with a fence of its own, which this
/// thread waits for (`Host::read_now`). The texture is in its resting
/// state, which a copy reads, as no list moves a texture with no object.
/// None, with the premise said: not a live loaded handle, a texture with a
/// resource object (its state is the title's lists'), a level not held.
pub fn level_image(handle: u64, level: u32) -> Option<CpuImage> {
    let _zone = larp_tracy::zone!("mips: a loaded level's image");
    enum Got {
        Image(CpuImage),
        Card(Arc<Hosted>, Plan),
    }
    let got = with_mips(|m| {
        let r = match record(m, handle) {
            Ok(r) => r,
            Err(kind) => {
                premise(kind, || format!("level_image({handle:#x}, {level})"));
                return None;
            }
        };
        let texinfo = r.range.texinfo;
        let Some(l) = r.loaded.as_ref() else {
            premise(OTHER_KIND, || format!("level_image({handle:#x}, {level}) of a mip handle"));
            return None;
        };
        if l.objects > 0 {
            premise(READ_OBJECT, || {
                format!("level {level} of loaded texture {texinfo:#x} (handle {handle:#x}) asked for: it has a resource object")
            });
            return None;
        }
        let Some((_, shape, hosted)) = r.shown.clone() else {
            premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} asked for: it has no texture"));
            return None;
        };
        let Some(plan) = plan(&shape, &hosted, level) else {
            premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} asked for: it does not hold it"));
            return None;
        };
        match &l.unsent {
            Some(u) => {
                // Each piece where the detiling put it.
                let mut at = Vec::with_capacity(plan.parts.len());
                for &(sub, _) in &plan.parts {
                    let Some(&(_, f)) = u.copies.iter().find(|c| c.0 == sub) else {
                        premise(NOT_READ, || {
                            format!("level {level} of loaded handle {handle:#x} asked for: subresource {sub} was not detiled")
                        });
                        return None;
                    };
                    at.push((sub, f));
                }
                // SAFETY: the upload memory's mapping holds each footprint
                // (the buffer is kept under the lock held here).
                let bytes = unsafe { tight(u.base, &at, plan.rows, plan.row_bytes) };
                add(IMAGES_UPLOAD, 1);
                Some(Got::Image(plan.image(bytes)))
            }
            None if l.sent => Some(Got::Card(hosted, plan)),
            None => {
                premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} asked for: it had no upload memory"));
                None
            }
        }
    })?;
    let (hosted, plan) = match got {
        Got::Image(image) => return Some(image),
        Got::Card(hosted, plan) => (hosted, plan),
    };
    let began = std::time::Instant::now();
    let read = crate::host::host()
        .zip(hosted.made())
        .and_then(|(host, texture)| host.read_now(texture, &plan.parts, plan.total));
    add(WAIT_US, began.elapsed().as_micros() as u64);
    let Some(bytes) = read else {
        premise(NOT_READ, || format!("level {level} of loaded handle {handle:#x} could not be read back from the card"));
        return None;
    };
    add(IMAGES_CARD, 1);
    // SAFETY: the read-back buffer's bytes hold each footprint.
    let bytes = unsafe { tight(bytes.as_ptr(), &plan.parts, plan.rows, plan.row_bytes) };
    Some(plan.image(bytes))
}

/// Share the original row prefix if it covers the request (or the entire
/// placement, for a short texture). A resource object permanently invalidates
/// this snapshot even after its last Release. Readers keep their own reference.
pub fn placed_row_prefix(handle: u64, len: usize) -> Option<Arc<[u8]>> {
    with_mips(|m| {
        let r = record(m, handle).ok()?;
        let bytes = r.loaded.as_ref()?.row_prefix.as_ref()?;
        (bytes.len() >= len.min(r.range.size as usize)).then(|| bytes.clone())
    })
}

/// The first `len` bytes of loaded handle `handle`'s memory as the title
/// placed them (fewer where the texture is smaller), for title code that
/// reads a texture's memory itself, with no layout object (`apps/larp`
/// `mips.rs` `rows_from_memory`): the plain images ([`level_image`]) of the
/// levels that begin there, each put back by the layout the bytes came in
/// (`larp_formats::texture::Layout::tile`). What the layout leaves
/// between levels is zero. None, with the premise said: not a live loaded
/// handle, a level's image not to be had, a layout with no address for an
/// element.
pub fn memory_start(handle: u64, len: usize) -> Option<Vec<u8>> {
    let _zone = larp_tracy::zone!("mips: a loaded texture's memory rebuilt");
    let layout = with_mips(|m| match record(m, handle) {
        Ok(r) if r.loaded.is_some() => r.shown.as_ref().map(|(_, shape, _)| shape.layout().clone()),
        _ => None,
    });
    let Some(layout) = layout else {
        premise(NOT_READ, || format!("the memory of loaded handle {handle:#x} asked for: it has no texture"));
        return None;
    };
    let len = len.min(layout.size as usize);
    let three_d = layout.desc.dimension == larp_formats::texture::Dimension::Tex3d;
    let slices = if three_d { 1 } else { layout.slices };
    let mut tiled = vec![0u8; layout.size as usize];
    for level in 0..layout.desc.mips.min(layout.mips.len() as u32) {
        let mut image = None;
        for slice in 0..slices {
            if place(&layout, level, slice).0 >= len as u64 {
                continue;
            }
            if image.is_none() {
                image = Some(level_image(handle, level)?);
            }
            let i = image.as_ref()?;
            let slice_bytes = i.row_bytes as usize * i.rows as usize;
            let rows = if three_d { i.bytes.get(..) } else { i.bytes.get(slice as usize * slice_bytes..) };
            let put = rows.map(|rows| layout.tile(&mut tiled, level, slice, rows, i.row_bytes as usize, slice_bytes));
            if !matches!(put, Some(Ok(()))) {
                premise(NOT_READ, || {
                    format!("the memory of loaded handle {handle:#x} asked for: level {level} of slice {slice} is not put back by its layout ({put:?})")
                });
                return None;
            }
        }
    }
    tiled.truncate(len);
    Some(tiled)
}

/// A level's subresources, one per slice, and their footprints packed in a
/// read-back buffer of `total` bytes; the rows of each depth slice of a
/// subresource and the bytes of a row with no padding; the level's size.
struct Plan {
    parts: Vec<(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
    total: u64,
    rows: u32,
    row_bytes: u32,
    width: u32,
    height: u32,
    depth: u32,
}

impl Plan {
    fn image(&self, bytes: Vec<u8>) -> CpuImage {
        CpuImage {
            bytes: bytes.into(),
            width: self.width,
            height: self.height,
            depth: self.depth,
            row_bytes: self.row_bytes,
            rows: self.rows,
        }
    }
}

/// The [`Plan`] of title level `level` of `hosted` (of `shape`).
fn plan(shape: &Shape, hosted: &Hosted, level: u32) -> Option<Plan> {
    let host = crate::host::host()?;
    let d = hosted.desc();
    let three_d = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    let slices = if three_d { 1 } else { u32::from(d.DepthOrArraySize).max(1) };
    let (base, _) = shape.levels();
    let mut parts = Vec::with_capacity(slices as usize);
    let (mut total, mut rows, mut row_bytes) = (0u64, 0u32, 0u64);
    for slice in 0..slices {
        let sub = subresource(shape, hosted, level, slice)?;
        let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut bytes = 0u64;
        total = total.next_multiple_of(PLACEMENT);
        // SAFETY: outputs for one subresource.
        unsafe {
            host.device.GetCopyableFootprints(d, sub, 1, total, Some(&mut f), Some(&mut rows), Some(&mut row_bytes), Some(&mut bytes));
        }
        if bytes == u64::MAX || bytes == 0 {
            return None;
        }
        total += bytes;
        parts.push((sub, f));
    }
    let host_level = level.checked_sub(base)?;
    let depth = if three_d { (u32::from(d.DepthOrArraySize) >> host_level).max(1) } else { slices };
    Some(Plan {
        parts,
        total,
        rows,
        row_bytes: u32::try_from(row_bytes).ok()?,
        width: u32::try_from((d.Width >> host_level).max(1)).ok()?,
        height: (d.Height >> host_level).max(1),
        depth,
    })
}

/// The pieces `parts` (footprints from `base`) as one plain image: per
/// piece, per depth slice, `rows` rows of `row_bytes`.
///
/// # Safety
/// `base` holds every footprint.
unsafe fn tight(base: *const u8, parts: &[(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)], rows: u32, row_bytes: u32) -> Vec<u8> {
    let (rows, row_bytes) = (rows as usize, row_bytes as usize);
    let mut out = Vec::with_capacity(parts.iter().map(|(_, f)| f.Footprint.Depth as usize * rows * row_bytes).sum());
    for (_, f) in parts {
        let pitch = f.Footprint.RowPitch as usize;
        for row in 0..f.Footprint.Depth as usize * rows {
            // SAFETY: the caller's.
            let from = unsafe { std::slice::from_raw_parts(base.add(f.Offset as usize + row * pitch), row_bytes) };
            out.extend_from_slice(from);
        }
    }
    out
}

/// At the end of a place on this thread (`crate::streamed::placed`, with
/// the place's chunks, title addresses and bytes): the 4 KiB pages of the
/// streaming arena that lie wholly inside the ranges of the loaded
/// textures handed out on this thread since its last place, ranges that
/// touch taken as one, sorted and apart. A range is taken only while its
/// handle lives and when it lies inside one of the chunks and the arena;
/// the thread's notes go here whatever they were.
pub(crate) fn placed_pages(chunks: &[(usize, usize)]) -> Vec<(usize, usize)> {
    const SMALL: usize = 4096;
    let notes = NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()));
    if notes.is_empty() {
        return Vec::new();
    }
    let live: Vec<bool> = with_mips(|m| notes.iter().map(|&(h, ..)| record(m, h).is_ok_and(|r| r.loaded.is_some())).collect());
    let mut ranges = Vec::with_capacity(notes.len());
    for (&(_, at, len), live) in notes.iter().zip(live) {
        if !crate::pager::in_arena(at, len.max(1)) {
            add(OUTSIDE_ARENA, 1);
            add(OUTSIDE_BYTES, len as u64);
            continue;
        }
        if !live || !chunks.iter().any(|&(c, n)| at >= c && at + len <= c + n) {
            add(NOTES_UNUSED, 1);
            continue;
        }
        ranges.push((at, at + len));
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let noted: usize = merged.iter().map(|&(a, b)| b - a).sum();
    let pages: Vec<(usize, usize)> = merged
        .into_iter()
        .filter_map(|(a, b)| {
            let (a, b) = (a.next_multiple_of(SMALL), b / SMALL * SMALL);
            (a < b).then_some((a, b))
        })
        .collect();
    let given: usize = pages.iter().map(|&(a, b)| b - a).sum();
    add(SHARED_BYTES, (noted - given) as u64);
    pages
}

/// Bytes of loaded textures' pages given up since the start ([`given_up`]),
/// in every build.
static GIVEN_UP: AtomicU64 = AtomicU64::new(0);

/// The pages [`placed_pages`] gave were given up to the system: `discarded`
/// bytes by `DiscardVirtualMemory`, `reset` by `MEM_RESET`, `refused` by
/// neither (said once).
pub(crate) fn given_up(discarded: u64, reset: u64, refused: u64) {
    GIVEN_UP.fetch_add(discarded + reset, Relaxed);
    add(DISCARDED_BYTES, discarded);
    add(RESET_BYTES, reset);
    if refused > 0 {
        premise(NOT_GIVEN, || format!("{refused:#x} bytes of loaded textures' pages the system would not take back"));
    }
}

/// [`GIVEN_UP`].
pub(crate) fn given_up_bytes() -> u64 {
    GIVEN_UP.load(Relaxed)
}

/// The premises ([`premise`]): a handle not known (not of a handle's
/// shape, or never handed out); used after its release; a view or object
/// of another description than the handle's; bytes landing past a
/// buffer, at a handle, or twice in a buffer (requests that overlap); a
/// buffer never completed; a level's place in the layout disagreeing with a read
/// or a loaded texture's bytes; a read or issue with no change open; a
/// handle of one kind used as the other; an object at a loaded handle in a
/// layout that writes; a loaded handle's object mapped; a texture view or
/// object in the streaming arena; a CPU reader's texture with an object; a
/// level not read back; pages the system would not take back; of the kept
/// textures (module comment): a mip texture with no name; a name found
/// with another description; a read of a change answered from the store; a
/// piece detiled again that differs from what filled the found texture; no
/// budget reported for the card.
const UNKNOWN: usize = 0;
const STALE: usize = 1;
const OTHER_DESC: usize = 2;
const OUTSIDE: usize = 3;
const UNLANDED: usize = 4;
const PLACE: usize = 5;
const NO_CHANGE: usize = 6;
const OTHER_KIND: usize = 7;
const LAYOUT: usize = 8;
const MAPPED: usize = 9;
const ARENA: usize = 10;
const READ_OBJECT: usize = 11;
const NOT_READ: usize = 12;
const NOT_GIVEN: usize = 13;
const KEPT_UNNAMED: usize = 14;
const KEPT_OTHER_DESC: usize = 15;
const KEPT_READ: usize = 16;
const KEPT_DIFFERENT: usize = 17;
const KEPT_NO_BUDGET: usize = 18;
const PREMISES: usize = 19;
const PREMISE_NAMES: [&str; PREMISES] = [
    "a handle not known",
    "a handle used after its release",
    "a view or an object of another description than the handle's",
    "bytes landing past a transient buffer, at a handle, or twice in a buffer",
    "a buffer never completed (a view of levels whose reads have not landed, a release with reads to land, a failed read)",
    "a level's place in the layout disagreeing with a read's or a loaded texture's bytes or size",
    "a read or an issue with no change open",
    "a handle of one kind used as the other (a mip handle's call with a loaded handle, or the reverse)",
    "a resource object at a loaded handle asked for in a layout that writes",
    "a loaded handle's resource object mapped",
    "a texture view or object in a resource's chunk of the streaming arena (must be none: loaded textures are at their handles)",
    "a CPU reader's loaded texture with a resource object (its state is the title's lists')",
    "a loaded texture's level not read back",
    "loaded textures' pages the system would not take back",
    "a mip texture with no name (no file record for its texinfo, or the texinfo before its file's table): never kept",
    "a name found in the store with another description than the change's (the name does not name one texture)",
    "a read made for a change answered from the store",
    "a piece of a found texture detiled again differs from what filled it (LARP_KEPT_CHECK; expected 0)",
    "no budget reported for the card's memory (nothing is kept)",
];
/// Since the start, in every build.
static WRONG: [AtomicU64; PREMISES] = [const { AtomicU64::new(0) }; PREMISES];

/// A premise of the design found wrong: counted, said once per kind (with
/// `what`), in every build.
fn premise(kind: usize, what: impl FnOnce() -> String) {
    if WRONG[kind].fetch_add(1, Relaxed) == 0 {
        tracing::warn!(
            "mip handles: a premise is wrong: {}: {} (said once; counted in the line \"mip handles: premises\")",
            PREMISE_NAMES[kind],
            what()
        );
    }
}

// Per-frame counts (diagnostics builds).
const HANDED_WHOLE: usize = 0;
const HANDED_IN_PLACE: usize = 1;
const GROWN: usize = 2;
const SHRUNK: usize = 3;
const RELEASED: usize = 4;
const READS: usize = 5;
const READ_BYTES: usize = 6;
const DETILED_BYTES: usize = 7;
const CARD_COPIES: usize = 8;
const CARD_BYTES: usize = 9;
const VIEWS: usize = 10;
const VIEWS_DEVICE: usize = 11;
const EXCHANGED: usize = 12;
const SLOTS_REMADE: usize = 13;
const OBJECTS_ASKED: usize = 14;
const NO_UPLOAD: usize = 15;
const NOT_DETILED: usize = 16;
const LOADED_HANDED: usize = 17;
const LOADED_RELEASED: usize = 18;
const LOADED_BYTES: usize = 19;
const UNNAMED: usize = 20;
const OBJECTS_MADE: usize = 21;
const IMAGES_UPLOAD: usize = 22;
const IMAGES_CARD: usize = 23;
const WAIT_US: usize = 24;
const DISCARDED_BYTES: usize = 25;
const RESET_BYTES: usize = 26;
const SHARED_BYTES: usize = 27;
const OUTSIDE_ARENA: usize = 28;
const OUTSIDE_BYTES: usize = 29;
const NOTES_UNUSED: usize = 30;
const FROM_SHOWN: usize = 31;
const FROM_KEPT: usize = 32;
const NOT_FOUND: usize = 33;
const READS_SAVED: usize = 34;
const READ_BYTES_SAVED: usize = 35;
const KEPT_ENTERED: usize = 36;
const DROPPED: usize = 37;
const DROPPED_BYTES: usize = 38;
const SUPERSEDED: usize = 39;
const NOT_INDEXED: usize = 40;
const CHECK_COMPARED: usize = 41;
const CHECK_DIFFERENT: usize = 42;
const CHECK_UNCOMPARED: usize = 43;
const COPIES_WAITED: usize = 44;
const COUNTS: usize = 45;

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

#[inline]
fn add(i: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    FRAME[i].fetch_add(n, Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (i, n, &FRAME);
}

/// The drain made `n` slots showing a handle again (`Host::texture_send`).
pub(crate) fn remade(n: u64) {
    add(SLOTS_REMADE, n);
}

/// The periodic line, beside the allocator's (`crate::host`): in a
/// diagnostics build the handles' counts per frame; in every build the
/// premises found wrong since the start, when one of the counts moved since
/// the line last said them.
pub(crate) fn line(frames: f64) {
    if crate::cardzones::times() {
        let peak = SLOW_LANDING.try_lock().ok().and_then(|mut p| p.take());
        if let Some((frame, us, final_piece, detail)) = peak {
            let u = detail.upload;
            tracing::info!(frame, final_piece, thread = detail.thread, start_frame = detail.start_frame,
                request_seq = ?detail.request_seq, upload_queued = detail.upload_queued,
                source_bytes = detail.source, parts = detail.parts, worker_cpu_us = ?detail.cpu_us,
                layout_us = detail.layout_us, upload_us = detail.upload_us, upload_bytes = u.bytes,
                upload_lock_us = u.lock_us, upload_new_bytes = u.new_bytes, upload_create_us = u.create_us,
                upload_relock_us = u.relock_us, upload_release_us = u.release_us, unused_arena = u.unused_arena,
                upload_failed = u.failed, upload_recovered = u.recovered,
                refill_wait_us = u.refill_wait_us, refill_hit = u.refill_hit,
                convert_us = detail.convert_us, cpu_copy_us = detail.cpu_copy_us, shared_slices = detail.shared_slices,
                lock_us = us[0], cover_us = us[1],
                detile_us = us[2], create_cleanup_us = us[3], relock_us = us[4], queue_us = us[5],
                "slow mip landing: peak worker sample >=10ms");
            if u.new_bytes != 0 || u.release_us != 0 || u.promoted_id != 0 {
                tracing::info!(frame, thread = detail.thread, request_seq = ?detail.request_seq,
                    retained_arena = u.retained_arena, create_at_us = u.create_at_us, release_at_us = u.release_at_us,
                    arena_id = u.arena_id, promoted_id = u.promoted_id, released_id = u.released_id,
                    "mip peak upload timeline");
            }
        }
        let head_frames = HEAD_AGE.swap(0, Relaxed);
        let refresh_frames = VIEW_AGE.swap(0, Relaxed);
        let max_waiting = BACKLOG.swap(0, Relaxed);
        let planned = PLANNED.swap(0, Relaxed);
        let sent = SENT.swap(0, Relaxed);
        let views = VIEW_CHANGES.swap(0, Relaxed);
        let limited_frames = LIMITED_FRAMES.swap(0, Relaxed);
        let burst_sent = BURST_SENT.swap(0, Relaxed);
        let burst_made = BURST_MADE.swap(0, Relaxed);
        let refill_hits = REFILL_HITS.swap(0, Relaxed);
        let refill_misses = REFILL_MISSES.swap(0, Relaxed);
        let (standby_saved, standby_used) = crate::texevents::standby_counts();
        if standby_saved | standby_used | refill_hits | refill_misses | planned | sent | views | max_waiting | head_frames | refresh_frames | limited_frames | burst_sent | burst_made != 0 {
            tracing::info!(head_frames, refresh_frames, max_waiting, planned, sent, views, limited_frames,
                refill_hits, refill_misses, standby_saved, standby_used, burst_enabled = PREPARE_CURRENT_BATCH, burst_sent, burst_made,
                "mip queue: peak ages, peak copies left, copies planned/sent and view changes this interval");
        }
        let g = ghosts::window();
        if g != ghosts::Window::default() {
            let [within_1s, within_10s, within_60s, later] = g.again;
            tracing::info!(not_found = g.missed, kept_dropped = g.dropped, kept_dropped_mb = g.dropped_kib >> 10,
                asked_again_1s = within_1s, asked_again_10s = within_10s, asked_again_60s = within_60s,
                asked_again_later = later, asked_again_mb = g.again_kib >> 10,
                found_kept = g.found_kept, found_kept_mb = g.found_kept_kib >> 10,
                "mip kept textures: names not found this interval, kept ones dropped for the card's memory, \
                 dropped ones asked for again (read, detiled and copied again) by how long after, and kept ones \
                 found again");
        }
        let [parked, parked_mb, skipped, restored, restored_mb, forgotten, not_yet, ring_mb, no_pc_room, pc_free_mb] =
            ram::window();
        let given_back = ram::given_back();
        if parked | skipped | restored | forgotten | not_yet | no_pc_room | given_back != 0 {
            tracing::info!(parked, parked_mb, skipped, restored, restored_mb, forgotten, not_yet, ring_mb, no_pc_room,
                pc_free_mb, given_back,
                "mip kept textures in the PC's memory: dropped ones parked there (skipped past the frame's bound), \
                 asked for again and copied back instead of read, forgotten as the ring went round, asked for \
                 before their park had run; the ring's size; given up with no ring for want of the PC's free \
                 memory, and that memory when last looked");
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        let c: [f64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed) as f64 / frames);
        let mb = |i: usize| c[i] / 1e6;
        if c.iter().any(|&n| n > 0.0) {
            let (live, buffers) = with_mips(|m| (m.slots.iter().filter(|s| s.record.is_some()).count(), m.buffers.len()));
            tracing::debug!(
                "mip handles per frame: handed out {:.2} whole, {:.2} in place; level sets grown {:.2}, shrunk {:.2}; \
                 released {:.2}; reads into transient buffers {:.2}, {:.2} MB; detiled {:.2} MB (reads with no upload \
                 memory {:.2}, slices not detiled {:.2}); card copies {:.1} subresources, {:.2} MB; views of handles \
                 {:.1}, through device 0x230 {:.2}; textures exchanged {:.2}, slots made again {:.1}; texture \
                 copies left for a later submission {:.1} (past the frame's most); resource objects asked for at a \
                 handle {:.2}; now {live} handles, {buffers} buffers waiting for bytes",
                c[HANDED_WHOLE],
                c[HANDED_IN_PLACE],
                c[GROWN],
                c[SHRUNK],
                c[RELEASED],
                c[READS],
                mb(READ_BYTES),
                mb(DETILED_BYTES),
                c[NO_UPLOAD],
                c[NOT_DETILED],
                c[CARD_COPIES],
                mb(CARD_BYTES),
                c[VIEWS],
                c[VIEWS_DEVICE],
                c[EXCHANGED],
                c[SLOTS_REMADE],
                c[COPIES_WAITED],
                c[OBJECTS_ASKED],
            );
            let images = c[IMAGES_CARD].max(f64::MIN_POSITIVE);
            tracing::debug!(
                "loaded handles per frame: handed out {:.2}, released {:.2} ({:.2} named by nothing when made); detiled at the place {:.2} MB; resource objects made at a handle {:.2}; level images from upload memory {:.2}, read back from the card {:.2} (waited {:.3} ms each); pages given up {:.3} MB (discarded {:.3}, reset {:.3}); texture bytes on shared pages {:.3} MB; textures outside the arena {:.2} ({:.3} MB); noted textures not taken (released, or outside the place's chunks) {:.2}",
                c[LOADED_HANDED],
                c[LOADED_RELEASED],
                c[UNNAMED],
                mb(LOADED_BYTES),
                c[OBJECTS_MADE],
                c[IMAGES_UPLOAD],
                c[IMAGES_CARD],
                c[WAIT_US] / 1e3 / images,
                mb(DISCARDED_BYTES) + mb(RESET_BYTES),
                mb(DISCARDED_BYTES),
                mb(RESET_BYTES),
                mb(SHARED_BYTES),
                c[OUTSIDE_ARENA],
                mb(OUTSIDE_BYTES),
                c[NOTES_UNUSED],
            );
        }
        let (kept, kept_bytes, stored) = with_mips(|m| (m.store.kept.len(), m.store.kept_bytes, m.store.by_name.len()));
        let found = [FROM_SHOWN, FROM_KEPT, NOT_FOUND, KEPT_ENTERED, DROPPED, CHECK_COMPARED, CHECK_UNCOMPARED];
        if kept > 0 || found.iter().any(|&i| c[i] > 0.0) {
            let card = crate::cardmem::figures().map_or("not reported".to_owned(), |f| {
                let heaps = crate::texheap::bytes().map_or(String::new(), |[heaps, taken]| {
                    format!(
                        "; the host textures' heaps: {} MB, {} MB of them free ({} MB asked free by the budget now)",
                        heaps >> 20,
                        heaps.saturating_sub(taken) >> 20,
                        (f.used + f.reserve()).saturating_sub(f.target()) >> 20
                    )
                });
                format!(
                    "{} MB in use against a target of {} MB (a budget of {} MB, the reserve {} MB){heaps}",
                    f.used >> 20,
                    f.target() >> 20,
                    f.budget >> 20,
                    f.reserve() >> 20
                )
            });
            tracing::debug!(
                "kept mip textures per frame: changes answered from a shown texture {:.2}, from a kept one {:.2}, not \
                 found {:.2}; reads not made {:.2}, {:.2} MB; textures kept {:.2}, dropped for the limit {:.2} ({:.2} \
                 MB), kept ones replaced by a new texture of their name {:.2}, new textures of a name shown elsewhere \
                 (not indexed) {:.2}; the check: pieces compared {:.1}, different {:.2} (expected 0), with nothing to \
                 compare {:.1}; now {kept} kept textures, {:.1} MB, {} shown; the card: {card}",
                c[FROM_SHOWN],
                c[FROM_KEPT],
                c[NOT_FOUND],
                c[READS_SAVED],
                mb(READ_BYTES_SAVED),
                c[KEPT_ENTERED],
                c[DROPPED],
                mb(DROPPED_BYTES),
                c[SUPERSEDED],
                c[NOT_INDEXED],
                c[CHECK_COMPARED],
                c[CHECK_DIFFERENT],
                c[CHECK_UNCOMPARED],
                kept_bytes as f64 / 1e6,
                stored - kept,
            );
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = frames;
    // Said when a count moved since the line last said them: the counts
    // only rise, so their sum tells.
    static SAID: AtomicU64 = AtomicU64::new(0);
    let wrong: [u64; PREMISES] = std::array::from_fn(|i| WRONG[i].load(Relaxed));
    let sum: u64 = wrong.iter().sum();
    if sum != SAID.swap(sum, Relaxed) {
        let all: Vec<String> =
            wrong.iter().zip(PREMISE_NAMES).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{name} {n}")).collect();
        tracing::warn!("mip handles: premises found wrong since the start (each said once): {}", all.join("; "));
    }
}
