//! The layer's allocator of streamed memory, in place of the title's pager.
//!
//! **What it replaces.** The title's pager hands streamed resources
//! address ranges in two windows (A for the CPU, B for the GPU) and
//! maps pool pages under them with page-mapping calls on its own copy
//! queue. Here the windows are one
//! arena of ordinary title memory, write-watched like any plain reservation
//! (`crate::watch`), and nothing is mapped or unmapped in it: the
//! front end replaces the pager's entry points whole (`apps/larp`
//! `hooks::stream_pager`) and they call this module. `xmem_pager_init`
//! publishes the arena as both windows, so every address the title derives
//! from them (window B to A and back) is the arena address itself; the
//! title's own windows stay reserved and idle.
//!
//! **The arena.** A reservation of the window's size in the title's own
//! window's address range, made by the runtime as the title's plain
//! reservations are (`larp_hle` xmem `XMemVirtualAlloc`, registered in
//! `crate::regions`). Its pages are committed where the title's pager
//! mapped pool pages and decommitted where it unmapped them: a block's
//! first pages, as many as its chunk's size rounded to 64 KiB (the title
//! maps no more of a block), and a small page, at the hand-out; all of them
//! when the block or the emptied small page goes back to the free ones
//! (one a storage read still writes: when it leaves its rest). So what the
//! process has committed of the arena is what is handed out, and a title
//! or layer access to memory given back faults as it would on the console
//! once the unmap ran, where it read whatever the next owner wrote. The
//! layer's own reads of title memory at an address it holds from before a
//! release go through the kernel and fail there (`crate::safecopy`). Two
//! of its accesses come after the recording. The rectangle expansion
//! (`crate::draw`) reads its vertices at the submission: a streamed
//! buffer's only where a pipeline got no rectangle stage and its vertex
//! buffer is a piece (the pieces' line counts those reads). It reads a
//! piece's system copy with a copy that fails instead of faulting
//! (`crate::safecopy` `copy_known`): a page decommitted by then leaves the
//! rectangles zeroed and not drawn (counted in the pieces' line), and one
//! handed out again holds the next owner's bytes, as on the console. A
//! read-back's rows (`crate::host` `read_backs`) are written to the
//! address of the title's buffer object, which for a streamed buffer is
//! its piece's and no memory at all (`crate::pieces`).
//!
//! **The shapes.** As the title's pager hands them out:
//! - A chunk of over 61441 bytes gets a block of its own: 64 KiB pages, a
//!   power of two of them, aligned to the block's size, from a buddy
//!   allocator over the arena's pages ([`Buddy`]); the lowest free address
//!   that fits is taken.
//! - A smaller chunk gets 4 KiB slots in a small page (one 64 KiB page of 16
//!   slots); a chunk of the CPU (a resource map's virtual chunk) and one of
//!   the GPU (a physical chunk) never share a page. Prefer an exact hole
//!   in the lowest page of the smallest fitting run class, then the
//!   narrowest fitting hole on that page on the 6 GB reuse profile
//!   (lowest slot for ties). Other profiles retain first fit after exact.
//! - A map with a page count (`small_pages`, the trim of its last virtual
//!   chunk) gives back all of that chunk but its first slots: its page
//!   becomes a small page whose first `small_pages` slots stay handed out.
//!
//! **The budget.** The title's counter `g_mem_stream_pool_used` is kept as
//! the title's pager keeps it, under the title's own lock
//! (`g_xmem_pager_lock`, through the title's lock functions): a block adds
//! its chunk's size rounded to 64 KiB at the map's success, a new small
//! page adds 64 KiB, a small page emptied takes it back. A map whose
//! estimate does not fit under `g_mem_stream_pool_budget` is refused and
//! sets `g_mem_stream_starved`, except when the new blocks fit and all small chunks fit
//! in already charged pages on the 6 GB NVIDIA profile. Two small chunks
//! may also share the remaining budget with one already charged page.
//! A new small page is refused when the
//! counter stands at the budget. The peak is kept. This module keeps its
//! own count from what it holds, for the frame line beside the title's.
//!
//! **The loan.** A budget [`lower_budget`] lowered holds the title to less
//! than its console gives it, and while the game runs the title copes by
//! its own means (its fit, its pressure levels). It cannot while it holds
//! the game until the streaming around a point is in (its streaming pause,
//! [`STREAMING_PAUSE`] of `g_sys_pause_q`): with the pool full of what it
//! may not give back, nothing it waits for comes in (Test 41: a 1.4 MB
//! chunk refused for 371 frames at the hotel, characters frozen, the pool
//! at its 2,600 MB). So in that pause a hand-out the lowered budget refuses
//! raises the budget instead ([`Locked::lend`]): by what it needs and
//! [`LOAN_STEP`] more, up to a ceiling of the pool's use and the card's
//! room under its target (at least [`LOAN_FLOOR`]: a 6 GB card stood over
//! its target nearly all of Test 41), at most the title's own budget ([`loan_ceiling`]),
//! which every new look at the card in the pause may lower. In the pause
//! the budget stands at most at that ceiling ([`Locked::settle`]), so all
//! the pool's growth is held to the card's room. A map refused after its
//! loans takes them back ([`Locked::unlend`]). Once the pause is over the
//! budget goes back to the lowered one, with the use where it lent past
//! ([`repaid`]). From larpcity/larp #2203 (jaxe v2026.12.14.1 carries it).
//!
//! **A stuck map.** Out of that pause the pool full at a lowered budget
//! starves its large hand-outs: every few KB the title frees go to the small
//! maps asking beside them, and a block's map never finds its room (Test 47,
//! the club to the hotel, no pause held: a 5 MB chunk refused for 360
//! frames with 4-40 KB free, the cutscene's characters frozen; a 128 KB one
//! for 84). A map whose blocks have been refused for [`STUCK_FRAMES`] is lent
//! what it needs ([`Locked::lend_stuck`]), no more, the budget held to the
//! lowered one and [`STUCK_ROOM`]; it is repaid as the pause's loans are, the
//! budget stepping down with the use ([`repaid`]).
//!
//! **The GPU side.** Nothing of the arena is on the card: a buffer whose
//! memory lies in it has a piece of the layer's buffers (`crate::pieces`),
//! made from its bytes there and released when the memory comes back here
//! (a block, a small page's slots), and the ray-tracing structures named
//! in that memory end with it (`crate::rt::released`). Mip levels hold no
//! range of the arena: they are held under handles (`crate::mips`). A
//! loaded texture's bytes come with its chunk and go to the card under a
//! handle at the place; the pages that hold nothing else stay handed out
//! and committed, their content given up (`crate::streamed::placed`). Where
//! the title's pager would have unmapped pages of window B, the texture
//! events hear it (`crate::texevents::unmapped`).
//!
//! **Reads in flight.** The title's pager counts a block's users: a storage
//! read into a block holds it from its enqueue to its batch's poll, so a
//! block released meanwhile is not handed out again until the read is done.
//! Here a block or an emptied small page that a read the layer serves still
//! writes ([`install`]'s question, answered by the storage queue) rests
//! until it does not, and is looked at again before the next block is taken.
//! The title's count leaves at the release, as the title's does.
//!
//! **Checks.** A wrong hand-out corrupts memory silently. Every hand-out is
//! taken from free space only, so two live ones cannot overlap; every
//! release is checked against what is live there (a block of that shape, or
//! slots all handed out), and one that does not match is refused and said
//! loudly ([`breach`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The pager's page and a small page's slot.
pub const PAGE: usize = 64 << 10;
const SLOT: usize = 4 << 10;
/// The smallest chunk that gets a block of its own (the title's
/// `xmem_pager_alloc_resource_map`: a chunk of 0 to 61441 bytes gets slots).
const BIG: u64 = 61442;
/// Orders of the buddy allocator: blocks of 1 to 2^MAX_ORDER pages.
const MAX_ORDER: usize = 20;

/// Where the title keeps what the allocator works with: offsets resolved to
/// addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Title {
    /// `g_xmem_pager_lock` and the title's functions that take and give
    /// it (`fn(&lock)`).
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    /// `g_mem_stream_pool_used`, `g_mem_stream_pool_budget` (eight bytes
    /// each), `g_mem_stream_starved` (a byte) and the peak of the used
    /// count (eight bytes).
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
    /// `g_mem_stream_category_budgets`: [`CATEGORIES`] budgets of eight
    /// bytes each.
    pub categories: usize,
    /// The use of each of those categories ([`CATEGORIES`] counts of eight
    /// bytes, the pair the title's fit compares with the budgets), read for
    /// the log only (`pausewatch`); 0: none known.
    pub category_used: usize,
    /// `g_sys_pause_q`, the title's pause reasons (a byte), of which
    /// [`STREAMING_PAUSE`] is the one the loan goes by; 0: none known (no
    /// loan).
    pub pause: usize,
    /// The title's list of running scenes (a pointer) and its clock in
    /// milliseconds (four bytes), read each frame for the log only
    /// (`scenewatch`); 0: none known.
    pub scenes: usize,
    pub clock_ms: usize,
}

/// The bit of `g_sys_pause_q` held while the title holds the game until
/// the streaming around a point is in (module comment, **The loan**).
/// `sys_pause_update_q` holds a bit for each kind of pause request held,
/// bit 1 for kind 2, and the title makes a request of kind 2 at one site
/// only: the wait for the streaming around a point.
pub const STREAMING_PAUSE: u8 = 1 << 1;

/// The least a loan raises the budget by past what its hand-out needs: room
/// for the next hand-outs of the same wait, and for the title's own
/// reservations from the pool, without a loan each.
const LOAN_STEP: u64 = 64 << 20;

/// The least room a look gives the loan ([`loan_ceiling`]) where the card has
/// figures but stands at or over its target. In Test 41 a 6 GB card (RTX 4050
/// Laptop) stood over its target in 118 of 120 lines, by 0.5-1.7 GB: with the
/// card's room alone the loan lent nothing there, and the title's wait held
/// for 371 frames for a 1.4 MB chunk. One step past the use, once per pause
/// (later looks only lower the ceiling, [`Locked::pause_ceiling`]) and repaid
/// after it, is a small part of what the card is over by already.
const LOAN_FLOOR: u64 = LOAN_STEP;

/// The frames a map's blocks are refused for, out of the streaming pause,
/// before it is lent their room ([`Locked::lend_stuck`]): about a second.
const STUCK_FRAMES: u64 = 20;

/// The most a stuck map's loans hold the budget past the lowered one: the
/// pause's floor ([`LOAN_FLOOR`]), a small part of what a 6 GB card is over by.
const STUCK_ROOM: u64 = LOAN_FLOOR;

/// A retry not seen for this many frames starts a map's wait anew.
const STUCK_GAP: u64 = 60;

/// Loans made to stuck maps since the start.
static STUCK_LOANS: AtomicU64 = AtomicU64::new(0);

/// The maps whose blocks are refused now, by their address and estimate:
/// the frames of their first and latest refusal ([`Waits::refused`]).
static STUCK: Mutex<Waits> = Mutex::new(Waits::new());

/// Keep both fields for lending. A mixed key may collide, particularly
/// once the estimate no longer fits in 32 bits.
type WaitKey = u128;

/// Eight active waits. The keys outside the array select a turn,
/// never an age. Zero is vacant (a map's address is nonzero).
struct Waits {
    maps: [(WaitKey, u64, u64); 8],
    round: u64,
    cursor: WaitKey,
    candidate: WaitKey,
    turn: WaitKey,
    retried: bool,
    deferred: bool,
    // Zero until full, then a conservative membership mask of the
    // eight occupied keys. A collision only costs the exact lookup.
    full_mask: u64,
    // Diagnostics only. A collision loses evidence, never grants credit.
    evicted: [(WaitKey, u64); 32],
}

#[derive(Clone, Copy, Debug)]
enum Excluded {
    OtherTurn,
    Protected, // chosen, but no occupant could yield yet
}

type LoanCheck = (u64, bool, Option<Excluded>);

impl Waits {
    const fn new() -> Self {
        Self {
            maps: [(0, 0, 0); 8], round: 0, cursor: 0, candidate: 0, turn: 0,
            retried: false, deferred: false, full_mask: 0,
            evicted: [(0, 0); 32],
        }
    }

    fn victim(&mut self, key: WaitKey) -> &mut (WaitKey, u64) {
        let mixed = key as u64 ^ ((key >> 64) as u64).rotate_left(32);
        let slot = mixed.wrapping_mul(0x9e3779b97f4a7c15) >> 59;
        &mut self.evicted[slot as usize]
    }

    fn take_eviction(&mut self, key: WaitKey, frame: u64) -> bool {
        let entry = self.victim(key);
        if entry.0 != key { return false }
        let (_, last) = std::mem::take(entry);
        frame.saturating_sub(last) <= STUCK_GAP
    }

    // A loan commonly succeeds exactly at STUCK_FRAMES. Its place then
    // becomes vacant without ever reaching the eviction path. Include
    // those vacancies in the cyclic order, even on repeated passes.
    fn advance(&mut self, frame: u64) {
        if self.round == frame { return }
        if frame.checked_sub(self.round) != Some(1) {
            self.turn = 0;
        } else if self.turn == 0 || !self.retried {
            // A missing winner can defer the last vacancy for one frame
            // only. Do not pass an unclaimed reservation to another key.
            self.turn = if self.deferred { 0 } else { self.candidate };
        }
        self.round = frame;
        self.retried = false;
        self.deferred = false;
        self.candidate = 0;
    }

    fn rotate(&mut self, key: WaitKey, frame: u64) -> Result<usize, Excluded> {
        if self.turn == key {
            if self.retried { return Err(Excluded::Protected) }
            self.retried = true;
            // Yield only after a real retry at loan age. The first
            // eligible frame itself is protected, including repeat passes.
            if let Some((slot, _)) = self.maps.iter().enumerate()
                .filter(|(_, m)| m.2.saturating_sub(m.1) >= STUCK_FRAMES
                    && frame.saturating_sub(m.1) > STUCK_FRAMES)
                .min_by_key(|(_, m)| m.1)
            {
                return Ok(slot);
            }
            return Err(Excluded::Protected);
        }
        Err(self.nominate(key))
    }

    fn nominate(&mut self, key: WaitKey) -> Excluded {
        // Rank even those arriving before this frame's winner from
        // the same point as those arriving after it.
        let after = if self.turn == 0 { self.cursor } else { self.turn };
        let rank = |k| (k <= after, k);
        if self.candidate == 0 || rank(key) < rank(self.candidate) {
            self.candidate = key;
        }
        Excluded::OtherTurn
    }

    /// A refused map starts at zero, including on rotation or after
    /// more than STUCK_GAP frames without a retry.
    #[cfg(test)]
    fn refused(&mut self, key: WaitKey, frame: u64) -> u64 {
        self.track(key, frame).unwrap_or(0)
    }

    fn key_bit(key: WaitKey) -> u64 {
        // Mix the map address and the size in pages, including aligned keys.
        let folded = (key as u64) ^ ((key >> 80) as u64);
        1u64 << (folded.wrapping_mul(0x9e3779b97f4a7c15) >> 58)
    }

    // Err: this retry was considered, but did not occupy a place.
    // Ok(0): an actual wait started or was revisited on its first frame.
    fn track(&mut self, key: WaitKey, frame: u64) -> Result<u64, Excluded> {
        if frame != self.round { self.full_mask = 0; }
        // Both identities were absent on the first miss. Insertion and
        // admission clear them, and a released slot clears the mask. Nothing
        // here remembers a budget decision or a failed page search.
        if self.full_mask != 0 && key != 0 {
            if self.turn == key && self.retried {
                return Err(Excluded::Protected);
            }
            if self.candidate == key && self.turn != key {
                return Err(Excluded::OtherTurn);
            }
        }
        if (self.full_mask == 0 || self.full_mask & Self::key_bit(key) != 0)
            && let Some(m) = self.maps.iter_mut().find(|m| m.0 == key)
        {
            if frame.saturating_sub(m.2) > STUCK_GAP {
                m.1 = frame;
            }
            m.2 = frame;
            return Ok(frame.saturating_sub(m.1));
        }
        self.advance(frame);
        let slot = self.place(key, frame)?;
        if self.candidate == key { self.candidate = 0; }
        if self.turn == key {
            self.cursor = key;
            self.turn = 0;
            self.deferred = false;
        }
        let (lost, _, last) = self.maps[slot];
        self.maps[slot] = (key, frame, frame);
        if self.full_mask != 0 {
            // Rotation may replace one key. Don't clear a shared bit.
            self.full_mask |= Self::key_bit(key);
        }
        if lost != 0 && crate::cardzones::times() && frame.saturating_sub(last) <= STUCK_GAP {
            *self.victim(lost) = (lost, last);
        }
        Ok(0)
    }

    fn place(&mut self, key: WaitKey, frame: u64) -> Result<usize, Excluded> {
        if self.full_mask != 0 { return self.rotate(key, frame); }
        let (slot, oldest) = self.maps.iter().enumerate()
            .min_by_key(|(_, m)| (m.0 != 0, m.2)).expect("eight places");
        // Protect the previous frame too: this key may simply have
        // arrived before the other eight this time.
        if oldest.0 != 0 && frame.saturating_sub(oldest.2) <= 1 {
            self.full_mask = self.maps.iter().fold(0, |mask, m| mask | Self::key_bit(m.0));
            return self.rotate(key, frame);
        } else if self.turn != 0 && self.turn != key && !self.maps.iter().enumerate()
            .any(|(i, m)| i != slot && (m.0 == 0 || frame.saturating_sub(m.2) > 1))
        {
            // Keep at most one opening for a retry. No credit, memory
            // or loan is given until the winning key actually returns.
            self.deferred = true;
            return Err(self.nominate(key));
        }
        Ok(slot)
    }

    /// A map admitted: its wait is over.
    fn admitted(&mut self, key: WaitKey) {
        if self.candidate == key { self.candidate = 0; }
        if self.turn == key {
            self.turn = 0;
            self.deferred = false;
        }
        if crate::cardzones::times() {
            let entry = self.victim(key);
            if entry.0 == key { *entry = (0, 0); }
        }
        if let Some(m) = self.maps.iter_mut().find(|m| m.0 == key) {
            *m = (0, 0, 0);
            self.full_mask = 0;
        }
    }
}

fn stuck_key(map: usize, total: u64) -> WaitKey {
    (u128::from(total) << 64) | map as u128
}

/// The budget a stuck map of `asked` bytes raises the pool's to, with `used`
/// in use: what it needs, in 64 KiB, never under `budget`; `None` past the
/// `lowered` budget and [`STUCK_ROOM`], or the title's `own`.
fn stuck_loan(used: u64, asked: u64, budget: u64, lowered: u64, own: u64) -> Option<u64> {
    let need = used.checked_add(asked)?.checked_add(0xFFFF)? & !0xFFFF;
    (need <= own.min(lowered.saturating_add(STUCK_ROOM))).then(|| need.max(budget))
}

/// The title's streaming categories, each with a budget of its own.
const CATEGORIES: usize = 10;

/// Where the title keeps the allocator's lock and counters ([`install`]).
static TITLE: OnceLock<Title> = OnceLock::new();
/// The pool budget the launch asked for, in bytes; 0 for the title's own
/// ([`install`], [`lower_budget`]).
static ASKED: AtomicU64 = AtomicU64::new(0);
/// The title's own pool budget and the one [`lower_budget`] lowered it to,
/// in bytes; both 0 while the title's stands (nothing is lent).
static OWN: AtomicU64 = AtomicU64::new(0);
static LOWERED: AtomicU64 = AtomicU64::new(0);
/// The most the pool may hold in the streaming pause held now
/// ([`Locked::pause_ceiling`]); 0 while none is set.
static CEILING: AtomicU64 = AtomicU64::new(0);
/// The count of looks at the card ([`crate::cardmem::room`]) that
/// [`CEILING`] was last set at.
static CEILING_LOOK: AtomicU64 = AtomicU64::new(0);
/// Loans made since the start ([`Locked::lend`]).
static LOANS: AtomicU64 = AtomicU64::new(0);
/// What was said in the streaming pause held now, each once a pause;
/// cleared as it ends.
static PAUSE_SAID: AtomicU8 = AtomicU8::new(0);
const SAID_LENT: u8 = 1;
const SAID_BLIND: u8 = 4;
/// Whether a storage read the layer serves, not finished, writes `[at, at +
/// len)` (`larp_hle` dstorage `destination_in_flight`).
static IN_FLIGHT: OnceLock<fn(usize, usize) -> bool> = OnceLock::new();
/// The arena's start and length, from [`open`].
static ARENA: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
/// The length of the reservation [`open`] was given, which the title is told as its windows'
/// size (the arena is its whole 64 KiB pages).
static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// Whether any of `[at, at + len)` lies in the address range of streamed memory: the
/// reservation published as the pager's windows, `[base, base + its size)` as the title tests
/// an address against them (false before [`open`]). No buffer of `crate::rt` that holds
/// ray-tracing structures has a card range that meets it, so a structure's card address is
/// never a prebuilt structure's title address, nor an address the title would rebase as one
/// of its windows'.
pub(crate) fn meets_window(at: u64, len: u64) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed) as u64, RESERVED.load(Relaxed) as u64);
    size != 0 && at < base + size && base < at.saturating_add(len.max(1))
}

/// Whether `[at, at + len)` lies in the arena (none before [`open`]).
pub(crate) fn in_arena(at: usize, len: usize) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    size != 0 && at >= base && at.checked_add(len).is_some_and(|end| end <= base + size)
}

/// The front end replaced the pager's entry points; `title` is where the
/// title keeps its lock and counters, `in_flight` whether a storage read
/// still writes a range, `budget` the pool budget the launch asked for in
/// place of the title's ([`lower_budget`]). Call before the title runs.
pub fn install(title: Title, in_flight: fn(usize, usize) -> bool, budget: Option<u64>) {
    let _ = TITLE.set(title);
    let _ = IN_FLIGHT.set(in_flight);
    ASKED.store(budget.unwrap_or(0), Relaxed);
}

/// The pool budget to lower the title's to: the launch's own where it asked
/// for one, else — on a card whose dedicated memory is under 10 GiB — a
/// third of the smaller of that and the process's current card budget,
/// else none (the title's stands). The classification is by the adapter's
/// physical memory, not the process budget (which moves with other
/// processes and `--card-budget`): a large card under pressure is not a
/// small card. The title's budgets are sized for a console's memory and
/// it asks the system nothing, so on an 8 GB card the unasked-for budget
/// streams past what the card can hold beside the title's other memory
/// and the layer's own heaps; a third leaves that memory its room while
/// staying near the 2500 MB the setup guide recommends there.
/// [`lower_budget`] still only ever lowers.
///
/// A 6 GB card ([`SIX_GB_CARD`]) gets [`SIX_GB_STREAM_BUDGET`] instead, the
/// launcher's 6 GB preset: a third of an RTX 4050 laptop's 5,152 MB was
/// 1,717 MB, and the package's first run there (the launcher at auto) ran
/// that pool full from the intro on, tens of millions of hand-outs refused
/// a minute, the title's people drawn at their lowest levels untextured and
/// parts of the world missing. 2,600 MB is what Tests #8 to #18 ran on that
/// card.
fn auto_stream_budget(asked: u64, process_budget: u64, physical: u64) -> u64 {
    if asked != 0 {
        return asked;
    }
    if physical == 0 || physical >= (10 << 30) {
        return 0;
    }
    if SIX_GB_CARD.contains(&physical) && process_budget != 0 {
        return SIX_GB_STREAM_BUDGET;
    }
    let card = process_budget.min(physical);
    // Above a 6 GB card (an 8 GB one): half its memory, the share the 6 GB
    // budget is of a 6 GB card's (2,600 of 5,152 MB), and never less than
    // that. A third gave an RTX 4060 (7,188 MB) 2,396 MB, less than a 6 GB
    // card's, and the city's roads at their lowest detail (a player's run,
    // 2026-12-10).
    if physical > *SIX_GB_CARD.end() && process_budget != 0 {
        return ((card / 2) & !0xFFFF).max(SIX_GB_STREAM_BUDGET);
    }
    (card / 3) & !0xFFFF
}

/// A 6 GB card's dedicated memory as the adapter reports it (5,920 MB for
/// an RTX 4050 laptop), up to the 6,656 MB the placed textures' policy
/// takes for 6 GB (`texheap`).
const SIX_GB_CARD: std::ops::RangeInclusive<u64> = (5 << 30)..=(6656 << 20);

/// [`auto_stream_budget`] on a [`SIX_GB_CARD`]: the launcher's 6 GB preset
/// (`Apply6GB`, `launcher/Launcher.cs`).
const SIX_GB_STREAM_BUDGET: u64 = 2600 << 20;
// Keep admission identical in the existing 2600/2800 MiB launcher A/B.
const TRIAL_BUDGET: u64 = 2800 << 20;
static REUSE_AT_LIMIT: AtomicBool = AtomicBool::new(false);
static REUSED_MAPS: AtomicU64 = AtomicU64::new(0);
static REUSED_PAIRS: AtomicU64 = AtomicU64::new(0);

/// Where the title's pool budget came from: [`BUDGET_TITLES`] until
/// [`lower_budget`] lowers it.
static BUDGET_FROM: AtomicU8 = AtomicU8::new(BUDGET_TITLES);
const BUDGET_TITLES: u8 = 0;
const BUDGET_ASKED: u8 = 1;
const BUDGET_AUTO: u8 = 2;

/// [`BUDGET_FROM`] in words, for the refusal line.
fn budget_from(from: u8) -> &'static str {
    match from {
        BUDGET_ASKED => "asked for at launch",
        BUDGET_AUTO => "automatic for this card's memory",
        _ => "the title's own",
    }
}

/// The budget the launch asked for (`larp run --stream-budget`) takes
/// the place of the title's, with the category budgets lowered in its
/// ratio. Where the launch asked for none and the adapter's dedicated
/// memory is under 10 GiB, a third of the smaller of that and the
/// process's card budget is asked for instead ([`auto_stream_budget`]).
///
/// The title's budgets are constants its graphics init sets by the console
/// it sees (`xmem_set_stream_budgets`: the pool's and one for each
/// category), sized for a console's memory; it asks the system nothing.
/// The card's memory the layer takes for streamed textures and buffers
/// follows what the title streams, so a card with less memory than the
/// console needs the title to stream less, and the budgets are the title's
/// own means for that: its fit lowers the level caps of the lowest
/// priority owners of a category that is over its budget, and a hand-out
/// past the pool's is refused. Lowering the pool's alone would refuse
/// loads without telling the fit what to thin, hence the categories.
///
/// Called from [`open`]: the title's init calls the pager's init right
/// after it has set the budgets and has read the pool's for nothing but
/// that call's arguments, and no hand-out comes before it. A budget is a
/// multiple of 64 KiB, as the title counts its use (a small page is
/// refused where the use equals the budget). Only lower: one at or above
/// the title's leaves the title's.
/// A category budget at or under this stays the title's when the pool's is
/// lowered ([`lowered_category`]).
const SMALL_CATEGORY: u64 = 16 << 20;

/// The budget of a category of the title's `budget` with the pool's lowered
/// from `own` to `asked`: in the pool's ratio (a multiple of 64 KiB), but a
/// small one ([`SMALL_CATEGORY`]) stays the title's. In Test #43 the title's
/// categories 5, 6, 7 and 8 (16, 8, 16 and 1 MB) were 26.6 MB lowered: 5,
/// one owner of fixed level, stood over its 10.4 MB 99.9 % of the time and
/// 7, the source layers of the title's composed textures, rose to 179 % as
/// scenes began. Over its budget a category keeps the title's fit lowering
/// and raising its owners' levels again and again (+0x3E4_3EA0, no
/// hysteresis). Kept, they cost 14.4 MB within the same pool's budget.
fn lowered_category(budget: u64, asked: u64, own: u64) -> u64 {
    if budget <= SMALL_CATEGORY || own == 0 {
        return budget;
    }
    ((u128::from(budget) * u128::from(asked) / u128::from(own)) as u64) & !0xFFFF
}

/// What category 4 keeps of its lowered budget when [`rebalanced`] moves
/// the rest to category 2. In Tests 43-45 category 4 never passed 52 % of
/// its 65.4 MB (34 MB; median 10-12 %, 90th percentile 18-31 %): 40 MB is
/// 1.18 times the most it held.
const CATEGORY_4_KEEPS: u64 = 40 << 20;

/// The lowered category budgets with what category 4 never uses moved to
/// category 2, the total unchanged. Category 2 stood over its lowered 65.4
/// MB in 12-22 % of the windows in play of Tests 43-45, up to 191 %, and at
/// 123-147 % on Test 45's race track, whose road showed untextured: over
/// its budget a category has the title's fit lower its owners' levels
/// again and again ([`lowered_category`]). Category 2 is given no more than
/// the title's own budget for it (`console`), and nothing moves where
/// either was not lowered.
fn rebalanced(mut lowered: [u64; CATEGORIES], console: [u64; CATEGORIES]) -> [u64; CATEGORIES] {
    let (from, to) = (4, 2);
    if lowered[from] >= console[from]
        || lowered[to] >= console[to]
        || lowered[from] <= CATEGORY_4_KEEPS
    {
        return lowered;
    }
    let moved = (lowered[from] - CATEGORY_4_KEEPS).min(console[to] - lowered[to]) & !0xFFFF;
    lowered[from] -= moved;
    lowered[to] += moved;
    lowered
}

fn lower_budget() {
    let asked = ASKED.load(Relaxed) & !0xFFFF;
    let from = if asked != 0 { BUDGET_ASKED } else { BUDGET_AUTO };
    let source = if asked != 0 { "--stream-budget" } else { "auto for this card's memory" };
    let physical = crate::host::host().map_or(0, |h| h.adapter_memory());
    let process = crate::cardmem::figures().map_or(0, |f| f.budget);
    let asked = auto_stream_budget(asked, process, physical);
    if asked == 0 {
        return;
    }
    let t = title();
    // SAFETY: the title's pool budget, eight bytes in its mapped image.
    let own = unsafe { (t.budget as *const u64).read_volatile() };
    if own == 0 || asked >= own {
        tracing::warn!(
            asked_mb = asked >> 20,
            title_mb = own >> 20,
            "streamed memory: the budget asked for ({}) is not below the title's, which stays",
            source
        );
        return;
    }
    let mut categories = [[0u64; 2]; CATEGORIES];
    let at = |i: usize| (t.categories + i * 8) as *mut u64;
    // SAFETY: the title's ten budgets, eight bytes each, in its mapped
    // image; its init thread is in the pager's init and nothing reads them
    // before a hand-out.
    let console: [u64; CATEGORIES] = std::array::from_fn(|i| unsafe { at(i).read_volatile() });
    let lowered = rebalanced(console.map(|b| lowered_category(b, asked, own)), console);
    for (i, c) in categories.iter_mut().enumerate() {
        *c = [console[i], lowered[i]];
        // SAFETY: as above.
        unsafe { at(i).write_volatile(lowered[i]) };
    }
    // SAFETY: the title's pool budget, as above.
    unsafe { (t.budget as *mut u64).write_volatile(asked) };
    OWN.store(own, Relaxed);
    LOWERED.store(asked, Relaxed);
    BUDGET_FROM.store(from, Relaxed);
    let reuse = matches!(asked, SIX_GB_STREAM_BUDGET | TRIAL_BUDGET)
        && cfg!(target_os = "windows")
        && SIX_GB_CARD.contains(&physical)
        && crate::host::host().is_some_and(|h| h.is_discrete_nvidia())
        && !crate::host::on_wine();
    REUSE_AT_LIMIT.store(reuse, Relaxed);
    let mb = |i: usize| categories.iter().map(|c| format!("{:.1}", c[i] as f64 / 1048576.0)).collect::<Vec<_>>().join(", ");
    tracing::info!(
        "streamed memory: the title's pool budget lowered from {} MB to {} MB ({}), its category budgets from {} MB to {} MB",
        own >> 20,
        asked >> 20,
        source,
        mb(0),
        mb(1)
    );
}

/// The arena `[base, base + len)` was reserved (in place of
/// `xmem_pager_init`): hand-outs come from it from now on.
pub fn open(base: usize, len: usize) {
    let pages = (len / PAGE) as u32;
    RESERVED.store(len, Relaxed);
    ARENA[0].store(base, Relaxed);
    ARENA[1].store(pages as usize * PAGE, Relaxed);
    *state() = Some(State::new(base, pages));
    POPULATED[0].store(0, Relaxed);
    POPULATED[1].store(0, Relaxed);
    REUSE_AT_LIMIT.store(false, Relaxed);
    lower_budget();
    tracing::debug!(
        base = format_args!("{base:#x}"),
        len = format_args!("{:#x}", pages as usize * PAGE),
        "streamed memory: the layer's allocator serves the pager's hand-outs from this arena (both of the pager's \
         windows)"
    );
    // A structure buffer made before the range was known may meet it (counted).
    crate::rt::window_opened(base as u64, len as u64);
}

/// The arena of `len` bytes could not be reserved: the pager's windows
/// stay unset (said).
pub fn not_reserved(len: usize) {
    tracing::error!(
        len = format_args!("{len:#x}"),
        "streamed memory: the arena could not be reserved; the pager's windows stay unset"
    );
}

fn title() -> &'static Title {
    TITLE.get().expect("the allocator is installed before the title runs")
}

/// The title's lock, held while this lives.
struct Locked(&'static Title);

impl Locked {
    fn take() -> Locked {
        let t = title();
        // SAFETY: the title's lock function on its lock, as its pager calls it.
        let lock: extern "system" fn(usize) = unsafe { std::mem::transmute(t.lock_fn) };
        lock(t.lock);
        Locked(t)
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: as above.
        let unlock: extern "system" fn(usize) = unsafe { std::mem::transmute(self.0.unlock_fn) };
        unlock(self.0.lock);
    }
}

impl Locked {
    fn used(&self) -> u64 {
        // SAFETY: the title's counter, eight bytes in its image; written
        // under the lock this holds.
        unsafe { (self.0.used as *const u64).read_volatile() }
    }
    fn set_used(&self, v: u64) {
        // SAFETY: as above.
        unsafe { (self.0.used as *mut u64).write_volatile(v) }
    }
    fn budget(&self) -> u64 {
        // SAFETY: as above.
        unsafe { (self.0.budget as *const u64).read_volatile() }
    }
    fn starve(&self) {
        // SAFETY: the title's flag, a byte in its image.
        unsafe { (self.0.starved as *mut u8).write_volatile(1) }
    }
    fn peak(&self) {
        let used = self.used();
        // SAFETY: the title's peak, eight bytes in its image.
        unsafe {
            let peak = self.0.peak as *mut u64;
            if peak.read_volatile() < used {
                peak.write_volatile(used);
            }
        }
    }
    fn set_budget(&self, v: u64) {
        // SAFETY: the title's pool budget, eight bytes in its image; the
        // title reads it under the lock this holds.
        unsafe { (self.0.budget as *mut u64).write_volatile(v) }
    }
    /// The title's pause reasons (`g_sys_pause_q`), 0 where unknown.
    fn pause_byte(&self) -> u8 {
        if self.0.pause == 0 {
            return 0;
        }
        // SAFETY: the title's pause reasons, a byte in its image, written
        // under the title's own lock of its pause requests: a read without
        // it sees the byte before or after a change, both states the title
        // was in.
        unsafe { (self.0.pause as *const u8).read_volatile() }
    }

    /// Whether the title holds its streaming pause ([`STREAMING_PAUSE`]).
    fn streaming_pause(&self) -> bool {
        self.pause_byte() & STREAMING_PAUSE != 0
    }

    /// A hand-out of `asked` bytes does not fit under the budget. The
    /// budget is settled first ([`Locked::settle`]), so a loan is decided
    /// against the very ceiling the budget was just held to. True where the
    /// hand-out then fits; in the title's streaming pause, true where the
    /// budget is raised to fit it ([`loan`]); false outside the pause,
    /// where no budget was lowered, with no figures of the card, or past
    /// the pause's ceiling ([`Locked::pause_ceiling`]).
    fn lend(&self, asked: u64) -> bool {
        let pause = self.settle();
        let Some(need) = self.used().checked_add(asked) else {
            return false;
        };
        if need <= self.budget() {
            pausewatch::lent(pausewatch::Lend::Fits);
            return true;
        }
        let mb = |b: u64| b >> 20;
        let (ceiling, room) = match pause {
            Pause::Off => {
                pausewatch::lent(pausewatch::Lend::Off);
                return false;
            }
            Pause::Blind => {
                pausewatch::lent(pausewatch::Lend::Blind);
                if PAUSE_SAID.fetch_or(SAID_BLIND, Relaxed) & SAID_BLIND == 0 {
                    tracing::info!(
                        "streamed memory: the title holds the game for the streaming around a point and its pool is \
                         full at {} MB, with no figures of the card's memory: nothing is lent in this pause",
                        mb(self.used())
                    );
                }
                return false;
            }
            Pause::Held { ceiling, room } => (ceiling, room),
            Pause::Ready { look, room } => (self.pause_ceiling(look, room), room),
        };
        let Some(to) = loan(self.used(), asked, self.budget(), ceiling) else {
            pausewatch::lent(pausewatch::Lend::OverCeiling);
            return false;
        };
        pausewatch::lent(pausewatch::Lend::Lent);
        if PAUSE_SAID.fetch_or(SAID_LENT, Relaxed) & SAID_LENT == 0 {
            tracing::info!(
                budget_mb = mb(self.budget()),
                own_mb = mb(OWN.load(Relaxed)),
                card_room_mb = mb(room),
                "streamed memory: the title holds the game for the streaming around a point and its pool is full at \
                 {} MB: hand-outs past the budget are lent in this pause up to {} MB, its use and the card's room",
                mb(self.used()),
                mb(ceiling)
            );
        }
        self.set_budget(to);
        LOANS.fetch_add(1, Relaxed);
        true
    }

    /// A map of `asked` bytes whose blocks do not fit, out of the streaming
    /// pause: true where it has been refused for [`STUCK_FRAMES`] and the
    /// budget is raised to fit it ([`stuck_loan`]). Nothing with the title's
    /// own budget standing, or in the pause (its own loan, [`Locked::lend`]).
    fn lend_stuck(&self, map: usize, asked: u64, frame: u64, check: &mut Option<LoanCheck>) -> bool {
        let lowered = LOWERED.load(Relaxed);
        if lowered == 0 || self.streaming_pause() {
            return false;
        }
        let key = stuck_key(map, asked);
        let mut waits = STUCK.lock().unwrap_or_else(|e| e.into_inner());
        let evicted = crate::cardzones::times() && waits.take_eviction(key, frame);
        let tracked = waits.track(key, frame);
        let waited = tracked.unwrap_or(0);
        drop(waits);
        *check = Some((waited, evicted, tracked.err()));
        if waited < STUCK_FRAMES {
            return false;
        }
        let (used, budget) = (self.used(), self.budget());
        let Some(to) = stuck_loan(used, asked, budget, lowered, OWN.load(Relaxed)) else {
            return false;
        };
        self.set_budget(to);
        let loans = STUCK_LOANS.fetch_add(1, Relaxed) + 1;
        tracing::info!(
            frame, sample_us = crate::host::now_us(),
            waited_frames = waited,
            asked_kb = asked >> 10,
            budget_mb = to >> 20,
            lowered_mb = lowered >> 20,
            loans,
            "streamed memory: a map refused for its blocks out of the streaming pause is lent their room past the \
             budget; repaid as the use falls"
        );
        true
    }

    /// The most the pool may hold in the streaming pause ([`loan_ceiling`])
    /// by the card's `room` at the `look` a settle took: set at the pause's
    /// first hand-out or release, then at every new look lowered to what it
    /// gives with the use then, never raised and never under the use. Only
    /// a new look moves it: the pool's own loads, once on the card, take
    /// from the room what they add to the use.
    fn pause_ceiling(&self, look: u64, room: u64) -> u64 {
        let ceiling = CEILING.load(Relaxed);
        if ceiling != 0 && CEILING_LOOK.load(Relaxed) == look {
            return ceiling;
        }
        let used = self.used();
        let fresh = loan_ceiling(used, OWN.load(Relaxed), Some(room));
        let ceiling = if ceiling == 0 { fresh } else { ceiling.min(fresh).max(used) };
        CEILING.store(ceiling, Relaxed);
        CEILING_LOOK.store(look, Relaxed);
        ceiling
    }

    /// The budget and the count of loans now, for [`Locked::unlend`].
    fn loans(&self) -> (u64, u64) {
        (self.budget(), LOANS.load(Relaxed))
    }

    /// A hand-out refused after loans made for it leaves nothing handed
    /// out: the budget and the count of loans go back to `before`
    /// ([`Locked::loans`], under the same hold of the lock), never under
    /// the use.
    fn unlend(&self, before: (u64, u64)) {
        LOANS.store(before.1, Relaxed);
        if self.budget() != before.0 {
            self.set_budget(before.0.max(self.used().saturating_add(0xFFFF) & !0xFFFF));
        }
    }

    /// The budget the title sees, kept to its streaming pause, at every
    /// hand-out and release. In the pause, with a lowered budget and
    /// figures of the card, an active loan past `lowered` is kept at most
    /// at the pause's ceiling and never under `lowered` or the use; the
    /// configured lowered budget (`--stream-budget`) is never slashed
    /// below itself (a save load or scene transition can enter the pause
    /// with a low pool use while VRAM is over target). With no figures it
    /// is left as it stands. Once the pause is over a lent budget steps
    /// back to the lowered one with the use ([`repaid`]).
    fn settle(&self) -> Pause {
        // Diagnostics only: where the pause byte changes (`pausewatch`).
        if pausewatch::enabled() {
            pausewatch::look(self.pause_byte(), crate::frame::current());
        }
        let lowered = LOWERED.load(Relaxed);
        if lowered == 0 {
            return Pause::Off;
        }
        let budget = self.budget();
        let mb = |b: u64| b >> 20;
        if !self.streaming_pause() {
            if CEILING.load(Relaxed) == 0 && budget == lowered && PAUSE_SAID.load(Relaxed) == 0 {
                return Pause::Off;
            }
            CEILING.store(0, Relaxed);
            if PAUSE_SAID.swap(0, Relaxed) != 0 {
                tracing::info!(
                    loans = LOANS.load(Relaxed),
                    "streamed memory: the title's streaming pause is over with the budget at {} MB (in use {} MB); \
                     it goes back to {} MB{}",
                    mb(budget),
                    mb(self.used()),
                    mb(lowered),
                    if budget > lowered { " as the use falls" } else { "" }
                );
            }
            let to = if budget < lowered { lowered } else { repaid(budget, lowered, self.used()) };
            if to != budget {
                self.set_budget(to);
            }
            return Pause::Off;
        }
        let (look, room) = crate::cardmem::room();
        let Some(room) = room else {
            return Pause::Blind;
        };
        if budget > lowered {
            let ceiling = self.pause_ceiling(look, room);
            let used = self.used();
            // In 64 KiB, as every budget: the ceiling down to one, the use up,
            // never below the lowered budget floor.
            let held = (ceiling & !0xFFFF)
                .max(lowered)
                .max(used.saturating_add(0xFFFF) & !0xFFFF);
            if budget > held {
                self.set_budget(held);
            }
            return Pause::Held { ceiling, room };
        }
        Pause::Ready { look, room }
    }
}

/// The title's streaming pause as a settle found it ([`Locked::settle`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pause {
    /// No budget lowered, or no streaming pause held: nothing is lent.
    Off,
    /// The pause held, with no figures of the card: nothing is lent or held.
    Blind,
    /// The pause held, with no active loan past `lowered` yet: `lend()` computes
    /// the ceiling from `used` only if a hand-out actually exceeds `lowered`.
    Ready { look: u64, room: u64 },
    /// The pause held with an active loan past `lowered`, bounded by `ceiling`
    /// and the card's `room` at its look.
    Held { ceiling: u64, room: u64 },
}

/// The budget a hand-out of `asked` bytes raises the pool's to in the
/// streaming pause, with `used` in use: enough for it and [`LOAN_STEP`]
/// more, never under `budget`, never over `ceiling` (taken down to 64 KiB
/// first, so a loan is never rounded under what it lends for); `None` where
/// the hand-out would not fit under `ceiling`.
fn loan(used: u64, asked: u64, budget: u64, ceiling: u64) -> Option<u64> {
    let ceiling = ceiling & !0xFFFF;
    let need = used.checked_add(asked)?;
    (need <= ceiling).then(|| (need.saturating_add(LOAN_STEP) & !0xFFFF).max(budget).min(ceiling))
}

/// The most the pool may hold in a streaming pause, at a look at the card:
/// what it holds and as much more as the card has `room` for under its
/// target, and at least [`LOAN_FLOOR`], at most the title's `own` budget,
/// never under `used`. The room is added to the use, never to the budget:
/// the part of the budget over the use holds nothing. With no figures
/// (`None`) nothing past `used`.
fn loan_ceiling(used: u64, own: u64, room: Option<u64>) -> u64 {
    let Some(room) = room else { return used };
    (own.min(used.saturating_add(room.max(LOAN_FLOOR))) & !0xFFFF).max(used)
}

/// The budget once the streaming pause is over, with `used` in use: down
/// to the use (in 64 KiB) or to the `lowered` one, whichever is more, and
/// never up.
fn repaid(budget: u64, lowered: u64, used: u64) -> u64 {
    budget.min(lowered.max(used.saturating_add(0xFFFF) & !0xFFFF))
}

/// What a block was handed out for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A resource map's virtual chunk: the CPU's.
    Cpu,
    /// A physical chunk: the GPU's.
    Gpu,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    order: u8,
    kind: Kind,
    /// Its first pages that are committed: its chunk's.
    committed: u32,
}

/// A small page: whether it holds GPU chunks, and which of its 16 slots are
/// handed out.
#[derive(Clone, Copy, Debug)]
struct Small {
    gpu: bool,
    used: u16,
}

/// Each intersection removes the last bit of every surviving free run.
/// A page has only 16 slots. No table or mutable summary per page.
fn longest_free(used: u16) -> usize {
    let mut free = !used;
    let mut n = 0;
    while free != 0 {
        n += 1;
        free &= free >> 1;
    }
    n
}

/// Start positions for runs of exactly the requested minimum width.
/// Double the tested width up to n, overlapping the last pair as needed.
fn run_starts(used: u16, n: u32) -> u16 {
    debug_assert!((1..=16).contains(&n));
    let mut starts = !used;
    let mut width = 1;
    while width < n {
        let step = width.min(n - width);
        starts &= starts >> step;
        width += step;
    }
    starts
}

fn first_fit(used: u16, n: u32) -> Option<u32> {
    let starts = run_starts(used, n);
    (starts != 0).then(|| starts.trailing_zeros())
}

// A run of exactly n has a single valid start, with no neighbouring
// start on either side. Consume it before cutting up a wider hole.
fn fit_slot(used: u16, n: u32) -> Option<u32> {
    choose_slot(used, n, true)
}

fn choose_slot(used: u16, n: u32, compact: bool) -> Option<u32> {
    let starts = run_starts(used, n);
    let exact = starts & !(starts << 1 | starts >> 1);
    if exact != 0 { return Some(exact.trailing_zeros()); }
    if !compact || (starts & !(starts << 1)).count_ones() <= 1 {
        return (starts != 0).then(|| starts.trailing_zeros());
    }
    // Each group of k starts represents a hole of width n+k-1.
    // Only inspect this page. Widen before skipping a full 16-bit group.
    let mut groups = u32::from(starts);
    let mut best = None;
    let mut shortest = u32::MAX;
    while groups != 0 {
        let at = groups.trailing_zeros();
        let len = (groups >> at).trailing_ones();
        if len < shortest {
            best = Some(at);
            shortest = len;
            if len == 2 { break; }
        }
        groups &= u32::MAX << (at + len);
    }
    best
}
#[test]
fn bitmap_runs_match_first_fit_for_every_small_page() {
    for used in 0..=u16::MAX {
        let mut best = 0;
        for n in 1..=16 {
            let mask = ((1u32 << n) - 1) as u16;
            let expected = (0..=16 - n).find(|&at| used & (mask << at) == 0);
            assert_eq!(first_fit(used, n), expected);
            let narrowest = (0..=16 - n)
                .filter(|&at| used & (mask << at) == 0
                    && (at == 0 || used & (1 << (at - 1)) != 0))
                .min_by_key(|&at| (used >> at).trailing_zeros().min(16 - at));
            assert_eq!(fit_slot(used, n), narrowest);
            if expected.is_some() { best = n as usize; }
        }
        assert_eq!(longest_free(used), best);
    }
}

/// The buddy allocator over the arena's pages: free blocks by order, each
/// at a page aligned to its size.
struct Buddy {
    free: Vec<BTreeSet<u32>>,
}

impl Buddy {
    fn new(pages: u32) -> Buddy {
        let mut free = vec![BTreeSet::new(); MAX_ORDER + 1];
        let mut at = 0u32;
        while at < pages {
            let order = (0..=MAX_ORDER as u32)
                .rev()
                .find(|&k| at % (1 << k) == 0 && at as u64 + (1u64 << k) <= pages as u64)
                .unwrap_or(0);
            free[order as usize].insert(at);
            at += 1 << order;
        }
        Buddy { free }
    }

    /// A block of 2^`order` pages: the lowest free one that fits.
    fn take(&mut self, order: usize) -> Option<u32> {
        let (mut k, at) =
            (order..=MAX_ORDER).filter_map(|k| Some((k, *self.free[k].first()?))).min_by_key(|&(_, at)| at)?;
        self.free[k].remove(&at);
        while k > order {
            k -= 1;
            self.free[k].insert(at + (1 << k));
        }
        Some(at)
    }

    fn give(&mut self, mut at: u32, mut order: usize) {
        while order < MAX_ORDER {
            let buddy = at ^ (1 << order);
            if !self.free[order].remove(&buddy) {
                break;
            }
            at = at.min(buddy);
            order += 1;
        }
        self.free[order].insert(at);
    }
}

/// The order of the block for `bytes`: the power of two of pages that holds
/// them.
fn order_for(bytes: u64) -> usize {
    let pages = bytes.div_ceil(PAGE as u64).max(1);
    pages.next_power_of_two().trailing_zeros() as usize
}

fn round64k(bytes: u64) -> u64 {
    bytes.wrapping_add(0xFFFF) & !0xFFFF
}

struct State {
    base: usize,
    pages: u32,
    buddy: Buddy,
    /// Live blocks by first page.
    blocks: BTreeMap<u32, Block>,
    /// Small pages by page, and per class (CPU 0, GPU 1) and longest free
    /// run (1 to 16) the pages that have it.
    // Page IDs are internal. Ordering belongs to runs, never this lookup.
    small: crate::host::FastMap<u32, Small>,
    runs: [[BTreeSet<u32>; 17]; 2],
    /// Bit n means the class has pages whose longest free run is n.
    populated: [u32; 2],
    /// Blocks given back while a storage read still wrote them (first
    /// page, order and committed pages): free again once it does not
    /// ([`State::settle`]).
    resting: Vec<(u32, usize, u32)>,
    /// What is handed out, by the allocator's own count: blocks of chunks
    /// (their chunks' bytes rounded to 64 KiB), small pages (64 KiB each).
    counted: u64,
}

/// Settles resting blocks in place, keeping the vector's allocation for later waits.
fn settle_resting(
    resting: &mut Vec<(u32, usize, u32)>,
    mut written: impl FnMut(u32, usize) -> bool,
    mut release: impl FnMut(u32, usize, u32),
) {
    let mut i = 0;
    while i < resting.len() {
        let (page, order, committed) = resting[i];
        if written(page, order) {
            i += 1;
        } else {
            // Resting ranges are independent; their order does not affect release.
            resting.swap_remove(i);
            release(page, order, committed);
        }
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn new(base: usize, pages: u32) -> State {
        State {
            base,
            pages,
            buddy: Buddy::new(pages),
            blocks: BTreeMap::new(),
            small: crate::host::FastMap::default(),
            runs: std::array::from_fn(|_| std::array::from_fn(|_| BTreeSet::new())),
            populated: [0; 2],
            resting: Vec::new(),
            counted: 0,
        }
    }

    fn address(&self, page: u32) -> usize {
        self.base + page as usize * PAGE
    }

    /// The arena page of `address`, if it lies in the arena.
    fn page_of(&self, address: usize) -> Option<u32> {
        let off = address.checked_sub(self.base)?;
        let page = (off / PAGE) as u32;
        (page < self.pages).then_some(page)
    }

    /// Whether a storage read still writes the block of 2^`order` pages at
    /// `page`. Asks the scheduler's destination index with the allocator's
    /// lock held: counted, with its time.
    fn written(&self, page: u32, order: usize) -> bool {
        Self::written_at(self.base, page, order)
    }

    fn written_at(base: usize, page: u32, order: usize) -> bool {
        let Some(f) = IN_FLIGHT.get() else { return false };
        let started = std::time::Instant::now();
        let written = f(base + page as usize * PAGE, PAGE << order);
        add(IN_FLIGHT_ASKS, 1);
        add(IN_FLIGHT_NS, started.elapsed().as_nanos() as u64);
        written
    }

    /// A block nothing holds any more, its first `committed` pages
    /// committed, goes back to the free ones and its pages to the system,
    /// unless a storage read still writes it: then it rests as it is.
    fn give(&mut self, page: u32, order: usize, committed: u32) {
        if self.written(page, order) {
            self.resting.push((page, order, committed));
            add(RESTED, 1);
        } else {
            self.decommit(page, committed);
            self.buddy.give(page, order);
        }
    }

    /// The resting blocks whose reads are done go back to the free ones.
    fn settle(&mut self) {
        let base = self.base;
        let (resting, buddy) = (&mut self.resting, &mut self.buddy);
        settle_resting(
            resting,
            |page, order| Self::written_at(base, page, order),
            |page, order, committed| {
                Self::decommit_at(base, page, committed);
                buddy.give(page, order);
            },
        );
    }

    /// Commits `pages` pages from `page`, which a hand-out takes from the
    /// free ones (none of them committed); false if the host refused.
    fn commit(&self, page: u32, pages: u32) -> bool {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
        let _zone = larp_tracy::zone_fine!("streamed: arena pages committed");
        let started = std::time::Instant::now();
        let (at, len) = (self.address(page), pages as usize * PAGE);
        // SAFETY: inside the arena's reservation, which is ours.
        let done = unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE) };
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if done.is_null() {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to commit pages of the arena; the hand-out is refused"
            );
            return false;
        }
        add(COMMITS, 1);
        COMMITTED.fetch_add(len as u64, Relaxed);
        true
    }

    /// The `pages` committed pages from `page`, of a block that goes back
    /// to the free ones, go back to the system. Refused (said): they stay
    /// committed and counted, a later hand-out's commit finds them so, and
    /// the count of committed bytes runs high by them from then on.
    fn decommit(&self, page: u32, pages: u32) {
        Self::decommit_at(self.base, page, pages);
    }

    fn decommit_at(base: usize, page: u32, pages: u32) {
        use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
        let _zone = larp_tracy::zone_fine!("streamed: arena pages decommitted");
        let started = std::time::Instant::now();
        let (at, len) = (base + page as usize * PAGE, pages as usize * PAGE);
        // SAFETY: pages of the arena's reservation that nothing is handed
        // out in and no storage read writes (`give`, `settle`).
        let done = unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) } != 0;
        add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
        if !done {
            tracing::error!(
                at = format_args!("{at:#x}"),
                len = format_args!("{len:#x}"),
                error = std::io::Error::last_os_error().to_string(),
                "streamed memory: the host refused to decommit pages of the arena; they stay committed"
            );
            return;
        }
        add(DECOMMITS, 1);
        COMMITTED.fetch_sub(len as u64, Relaxed);
    }

    /// A block that holds `bytes`, handed out as `kind`: it counts `bytes`
    /// (a multiple of 64 KiB).
    fn block(&mut self, bytes: u64, kind: Kind) -> Option<usize> {
        let order = order_for(bytes);
        self.settle();
        let Some(page) = self.buddy.take(order) else {
            refuse(REFUSED_ROOM, round64k(bytes));
            return None;
        };
        let committed = (round64k(bytes) / PAGE as u64) as u32;
        if !self.commit(page, committed) {
            self.buddy.give(page, order);
            refuse(REFUSED_ROOM, round64k(bytes));
            return None;
        }
        self.blocks.insert(page, Block { order: order as u8, kind, committed });
        self.counted += round64k(bytes);
        Some(self.address(page))
    }

    /// Gives back the block at `address` that was handed out as `kind` for
    /// `bytes`: its bytes counted, or None (said) if no such block is live.
    fn unblock(&mut self, address: usize, bytes: u64, kind: Kind, what: &str) -> Option<Block> {
        let page = self.page_of(address).filter(|&p| self.address(p) == address);
        let Some((page, b)) = page.and_then(|p| Some((p, *self.blocks.get(&p)?))) else {
            breach(format_args!("{what}: {address:#x}+{bytes:#x} is no block handed out; nothing is given back"));
            return None;
        };
        if b.kind != kind || (PAGE << b.order) < round64k(bytes) as usize {
            breach(format_args!(
                "{what}: {address:#x}+{bytes:#x} does not match the block handed out there ({:?}, {:#x} bytes); \
                 nothing is given back",
                b.kind,
                PAGE << b.order
            ));
            return None;
        }
        self.blocks.remove(&page);
        self.give(page, b.order as usize, b.committed);
        self.counted = self.counted.saturating_sub(round64k(bytes));
        // The buffers whose memory lies in it have their pieces released, and the
        // ray-tracing structures named in it end.
        crate::pieces::released(address, PAGE << b.order);
        crate::rt::released(address, PAGE << b.order);
        Some(b)
    }

    fn index(&mut self, page: u32, s: Small, on: bool) {
        self.index_run(page, s.gpu, longest_free(s.used), on);
    }

    fn index_run(&mut self, page: u32, gpu: bool, run: usize, on: bool) {
        if run == 0 {
            return;
        }
        let class = usize::from(gpu);
        let set = &mut self.runs[class][run];
        if on {
            set.insert(page);
            self.populated[class] |= 1 << run;
        } else {
            set.remove(&page);
            if set.is_empty() {
                self.populated[class] &= !(1 << run);
            }
        }
    }

    fn set_small(&mut self, page: u32, s: Small) {
        let run = longest_free(s.used);
        if let Some(old) = self.small.insert(page, s) {
            let prior = longest_free(old.used);
            // The detailed bitmap above changed, but this index only
            // stores the page number under its class and longest run.
            if old.gpu == s.gpu && prior == run { return; }
            self.index_run(page, old.gpu, prior, false);
        }
        self.index_run(page, s.gpu, run, true);
    }

    /// The lowest page in the smallest fitting free-run bucket (best fit),
    /// preserving larger contiguous runs for bigger small chunks and letting
    /// nearly-empty pages empty back into the budget.
    fn existing_page(&self, n: u32, gpu: bool) -> Option<u32> {
        let class = usize::from(gpu);
        let runs = self.populated[class] & (u32::MAX << n);
        if runs == 0 {
            return None;
        }
        let run = runs.trailing_zeros() as usize;
        self.runs[class][run].first().copied()
    }

    /// For independent chunks, admission needs no page number. The real
    /// hand-out below uses the same page and hole policy as the preflight.
    fn has_run(&self, n: u32, gpu: bool) -> bool {
        self.populated[usize::from(gpu)] >> n != 0
    }

    /// The same lock covers this preflight and both hand-outs. A second
    /// chunk in the same class may only use what the first actually leaves.
    fn fits_charged(&self, virtuals: usize, physicals: usize, size: impl Fn(usize) -> u64) -> bool {
        let count = virtuals + physicals;
        if !(1..=2).contains(&count) {
            return false;
        }
        let slots = |bytes| (1..=15 * SLOT as u64).contains(&bytes).then(|| slots_for(bytes));
        let Some(n) = slots(size(0)) else { return false };
        let gpu = virtuals == 0;
        if !self.has_run(n, gpu) {
            return false;
        }
        if count == 1 {
            return true;
        }
        let Some(m) = slots(size(1)) else { return false };
        if virtuals == 1 {
            return self.has_run(m, true);
        }
        let Some(page) = self.existing_page(n, gpu) else { return false };
        let Some(other) = self.existing_page(m, gpu) else { return false };
        if page != other {
            return true;
        }
        let used = self.small[&page].used;
        let Some(at) = fit_slot(used, n) else { return false };
        let after = used | ((((1u32 << n) - 1) as u16) << at);
        first_fit(after, m).is_some()
            || self.runs[usize::from(gpu)][m as usize..].iter()
                .any(|set| set.last().is_some_and(|&p| p != page))
    }

    /// `n` slots (1 to 16) in a small page of the class, from an existing
    /// page if one has them; a new page adds 64 KiB to the title's count,
    /// unless it stands at the budget; in the streaming pause a new page is
    /// lent for, with room for the map's `blocks`, charged as it succeeds.
    fn slots(&mut self, t: &Locked, n: u32, gpu: bool, blocks: u64) -> Option<usize> {
        if n <= 15 {
            if let Some(page) = self.existing_page(n, gpu) {
                let mut s = self.small[&page];
                let slot = choose_slot(s.used, n, REUSE_AT_LIMIT.load(Relaxed))
                    .expect("a page indexed by its longest free run has it");
                s.used |= (((1u32 << n) - 1) as u16) << slot;
                self.set_small(page, s);
                return Some(self.address(page) + slot as usize * SLOT);
            }
        }
        let asked = u64::from(n) * SLOT as u64;
        // The estimate can share a page between the CPU's and the GPU's
        // slots; the pages cannot. Each new page is charged with the map's
        // still uncharged blocks (larpcity/larp #6584); only a lowered
        // budget may be lent for it.
        let lowered = LOWERED.load(Relaxed) != 0;
        let fits = blocks.checked_add(PAGE as u64).is_some_and(|charge| {
            t.used().checked_add(charge).is_some_and(|next| next <= t.budget()) || (lowered && t.lend(charge))
        });
        if !fits {
            refuse(REFUSED_BUDGET, asked);
            pausewatch::refused(t.pause_byte());
            return None;
        }
        self.settle();
        let Some(page) = self.buddy.take(0) else {
            refuse(REFUSED_ROOM, asked);
            return None;
        };
        if !self.commit(page, 1) {
            self.buddy.give(page, 0);
            refuse(REFUSED_ROOM, asked);
            return None;
        }
        t.set_used(t.used() + PAGE as u64);
        self.counted += PAGE as u64;
        self.set_small(page, Small { gpu, used: ((1u32 << n) - 1) as u16 });
        add(SMALL_PAGES, 1);
        Some(self.address(page))
    }

    /// Gives back `n` slots from `address` (the title's
    /// `xmem_pager_free_small`): a page handed out as a one-page block
    /// becomes a small page first, all of its slots handed out; a small page
    /// emptied goes back, and takes 64 KiB from the title's count.
    fn unslot(&mut self, t: &Locked, address: usize, n: u32, what: &str) {
        let Some(page) = self.page_of(address) else {
            breach(format_args!("{what}: {address:#x} is outside the arena; nothing is given back"));
            return;
        };
        let slot = ((address - self.address(page)) / SLOT) as u32;
        if n == 0 || slot + n > 16 || address % SLOT != 0 {
            breach(format_args!(
                "{what}: {n} slots from {address:#x} do not lie in one small page; nothing is given back"
            ));
            return;
        }
        if !self.small.contains_key(&page) {
            match self.blocks.get(&page) {
                Some(b) if b.order == 0 => {
                    let gpu = b.kind == Kind::Gpu;
                    self.blocks.remove(&page);
                    // Its 64 KiB stay counted, as the small page's.
                    self.set_small(page, Small { gpu, used: u16::MAX });
                    add(MADE_SMALL, 1);
                }
                _ => {
                    breach(format_args!(
                        "{what}: {n} slots from {address:#x}, a page that is no small page; nothing is given back"
                    ));
                    return;
                }
            }
        }
        let mut s = self.small[&page];
        let mask = (((1u32 << n) - 1) as u16) << slot;
        if s.used & mask != mask {
            breach(format_args!(
                "{what}: {n} slots from {address:#x}, of which some were not handed out (page {:#06x}); nothing is \
                 given back",
                s.used
            ));
            return;
        }
        s.used &= !mask;
        // The buffers whose memory lies in the slots have their pieces
        // released, and the ray-tracing structures named in them end.
        crate::pieces::released(address, (n as usize) << 12);
        crate::rt::released(address, (n as usize) << 12);
        if s.used != 0 {
            self.set_small(page, s);
            return;
        }
        let old = self.small.remove(&page).expect("a live page was just validated");
        self.index(page, old, false);
        self.give(page, 0, 1);
        t.set_used(t.used().wrapping_sub(PAGE as u64));
        self.counted = self.counted.saturating_sub(PAGE as u64);
        add(SMALL_EMPTIED, 1);
        // The title's pager unmaps it for both processors.
        let at = self.address(page);
        crate::texevents::unmapped(at, PAGE);
    }
}

// The estimate charges a whole page even for a small header that fits
// into a live CPU page. Only admit a single header + one GPU block when
// that block consumes exactly the remaining budget. No trim prefix.
fn header_map(virtuals: usize, physicals: usize, cpu: u64, gpu: u64, room: u64) -> bool {
    virtuals == 1 && physicals == 1 && (1..=15 * SLOT as u64).contains(&cpu)
        && gpu >= BIG && gpu <= room && round64k(gpu) == room
}

/// A chunk of a resource map, 24 bytes from +16: `{source, destination,
/// size}`; the virtual chunks first.
///
/// # Safety
/// `map` is a live resource map with at least `i + 1` chunks.
unsafe fn chunk(map: *mut u8, i: usize) -> *mut u64 {
    // SAFETY: by the contract.
    unsafe { map.add(16 + 24 * i).cast::<u64>() }
}

// Sample by map and shape, not by attempt: a repeatedly refused request
// must remain visible through admission. This is a correlation, not an
// asset ID: the title may recycle an address. No addresses leave the pager.
// Calls already hold the title lock. Each slot stores a tag and first frame.
static RETRIES: [AtomicU64; 4096] = [const { AtomicU64::new(0) }; 4096];
// Paired with RETRIES under Locked. A recycled slot gets a new context
// only on rejection. A direct admission with a different tag leaves it intact.
static INITIAL: [AtomicU32; RETRIES.len()] = [const { AtomicU32::new(0) }; RETRIES.len()];
static PROGRESS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
// Under Locked. Only read after retry_stamp matched the current sample.
static LAST_RETRY_FRAME: [AtomicU32; RETRIES.len()] = [const { AtomicU32::new(0) }; RETRIES.len()];
// The reason of a sampled map's latest refusal ([`refusal_code`]), beside
// RETRIES under Locked; read when the map is admitted after a long wait.
static LAST_REFUSAL: [AtomicU8; RETRIES.len()] = [const { AtomicU8::new(0) }; RETRIES.len()];
// Only touched for the same sampled slot under the pager lock.
static LOAN_PEAK: [AtomicU64; RETRIES.len()] = [const { AtomicU64::new(0) }; RETRIES.len()];
// Same sample and lock as LOAN_PEAK. Last eligible rejection frame (low
// 32 bits), distinct frames and short resets (16 bits each). The sample
// lasts at most 1800 frames. Never consulted for admission or lending.
static LOAN_HISTORY: [AtomicU64; RETRIES.len()] = [const { AtomicU64::new(0) }; RETRIES.len()];
// Count first eligible attempts without a place separately. Repeated
// passes in a frame are not more waiting frames. Low half: all
// exclusions. High half: subset chosen but unable to rotate.
static OUTSIDE: [AtomicU32; RETRIES.len()] = [const { AtomicU32::new(0) }; RETRIES.len()];
// Under Locked, only for the current sampled refusal history.
const EVICTED: u8 = 1;
const HANDOUT_FAILED: u8 = 2;
static RETRY_FLAGS: [AtomicU8; RETRIES.len()] = [const { AtomicU8::new(0) }; RETRIES.len()];

fn loan_history(old: u64, frame: u32, waited: Option<u64>) -> u64 {
    let Some(waited) = waited else { return old };
    let frames = (old >> 32) as u16;
    let gap = frame.wrapping_sub(old as u32);
    if frames != 0 && gap == 0 {
        return old;
    }
    let reset = frames != 0 && u64::from(gap) <= STUCK_GAP && waited == 0;
    let resets = ((old >> 48) as u16).saturating_add(u16::from(reset));
    (u64::from(resets) << 48) | (u64::from(frames.saturating_add(1)) << 32) | u64::from(frame)
}

#[test]
fn loan_history_separates_silence_from_a_short_reset() {
    let first = loan_history(0, 0, Some(0));
    assert_eq!(first >> 32, 1);
    assert_eq!(loan_history(first, 0, Some(0)), first);
    assert_eq!(loan_history(first, 8, None), first);
    let reset = loan_history(first, 60, Some(0));
    assert_eq!(reset >> 32, (1 << 16) | 2);
    assert_eq!(loan_history(reset, 121, Some(0)) >> 32, (1 << 16) | 3);
    let wrap = loan_history(0, u32::MAX, Some(0));
    assert_eq!(loan_history(wrap, 0, Some(1)) >> 32, 2);
}

static SHORT: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
// Lock-free mirror of the global `State::populated` bitmasks, initialized to
// all-ones (conservative: falls through to `STATE`) until synced under `Locked`.
static POPULATED: [AtomicU32; 2] = [const { AtomicU32::new(u32::MAX) }; 2];

#[inline]
fn sync_populated(st: &State) {
    POPULATED[0].store(st.populated[0], Relaxed);
    POPULATED[1].store(st.populated[1], Relaxed);
}

#[inline]
fn populated_fits(virtuals: usize, physicals: usize, size: impl Fn(usize) -> u64) -> bool {
    let count = virtuals + physicals;
    if !(1..=2).contains(&count) {
        return false;
    }
    let slots = |bytes| (1..=15 * SLOT as u64).contains(&bytes).then(|| slots_for(bytes));
    let Some(n) = slots(size(0)) else { return false };
    if POPULATED[usize::from(virtuals == 0)].load(Relaxed) >> n == 0 {
        return false;
    }
    if count == 1 {
        return true;
    }
    let Some(m) = slots(size(1)) else { return false };
    POPULATED[usize::from(virtuals <= 1)].load(Relaxed) >> m != 0
}

// A pair estimated at two pages with room for just one. If the first
// chunk already fits, the second can cost at most one page. Otherwise
// a fresh page for the first leaves the second's existing run intact.
// The mirror is only a filter. Repeat with the locked occupancy before
// allocating anything. Never count a retained prefix or a block here.
fn fits_one_page(
    virtuals: usize, bytes: [u64; 2], has: impl Fn(u32, bool) -> bool,
) -> bool {
    if bytes.iter().any(|&s| !(1..=15 * SLOT as u64).contains(&s)) {
        return false;
    }
    has(slots_for(bytes[0]), virtuals == 0) || has(slots_for(bytes[1]), virtuals <= 1)
}

fn single_run(count: usize, blocks: u64, slots: u32) -> Option<u32> {
    (count == 1 && blocks == 0 && (1..=15 * SLOT as u32).contains(&slots))
        .then_some(slots / SLOT as u32)
}

// Shortfall of the title's conservative estimate at first observed
// rejection. Neither physical VRAM nor a prediction of later success.
fn shortage(bytes: u64) -> usize {
    match bytes {
        0..=65536 => 0,
        65537..=1048576 => 1,
        1048577..=8388608 => 2,
        8388609..=209715200 => 3,
        _ => 4,
    }
}

// Round up to 64 KiB pages and saturate each count independently.
// Rank by age first, then initial shortfall, then estimated request size.
// One atomic maximum keeps all three values tied to the same sample.
fn initial_pages(gap: u64, estimate: u64) -> u32 {
    let pages = |bytes: u64| bytes.div_ceil(PAGE as u64).min(u64::from(u16::MAX)) as u32;
    (pages(gap) << 16) | pages(estimate)
}

fn delay_peak(age: u32, initial: u32) -> u64 {
    (u64::from(age) << 32) | u64::from(initial)
}

fn delay_fields(peak: u64) -> (u32, u16, u16) {
    ((peak >> 32) as u32, (peak >> 16) as u16, peak as u16)
}

/// A refusal's reason ([`OVER_BLOCK`] to [`OVER_RUN`]) as one byte, 0 for
/// none, and back to the name the budget line gives its count.
fn refusal_code(reason: usize) -> u8 {
    if (OVER_BLOCK..=OVER_RUN).contains(&reason) { (reason - OVER_BLOCK + 1) as u8 } else { 0 }
}

pub(crate) fn refusal_name(code: u8) -> &'static str {
    match code {
        1 => "block_64k",
        2 => "block_to_1m",
        3 => "block_above_1m",
        4 => "policy",
        5 => "busy",
        6 => "no_run",
        _ => "none",
    }
}

fn retry_stamp(previous: u64, tag: u32, frame: u32, accepted: bool) -> (u64, Option<u32>) {
    let age = frame.wrapping_sub(previous as u32);
    let same = previous != 0 && (previous >> 32) as u32 == tag && age <= 1800;
    let next = match (same, accepted) {
        (true, true) => 0,
        (_, true) | (true, false) => previous,
        (false, false) => (u64::from(tag) << 32) | u64::from(frame),
    };
    (next, same.then_some(age))
}

pub(crate) mod late;
mod pausewatch;
mod scenewatch;

/// Each frame begun, with `LARP_CARD_TIMES`: the title's cutscenes' steps
/// (`scenewatch`), for the log only.
pub(crate) fn scenes_frame() {
    let Some(t) = TITLE.get() else { return };
    scenewatch::sample(t.scenes, t.clock_ms, || {
        // SAFETY: the pool's counts and its starved byte, in the title's
        // image; read without its lock, for the log.
        unsafe {
            ((t.used as *const u64).read_volatile(), (t.budget as *const u64).read_volatile(), (t.starved as *const u8).read_volatile())
        }
    });
}

/// Successful address-based storage reads only. A read may cover just
/// part of the sampled chunk; this is not a whole-resource ready signal.
pub fn read_completed(at: usize, len: usize, lane: u64, seq: u64) {
    late::read(at, len, lane, seq);
}

/// First published status covering the sampled read on this lane.
pub fn read_status(lane: u64, seq: u64, ok: bool) {
    late::status(lane, seq, ok);
}

fn retry_slot(map: usize, total: u64, slots: u32, counts: (usize, usize)) -> Option<(usize, u32)> {
    if !crate::cardzones::times() { return None; }
    let shape = total.rotate_left(23) ^ u64::from(slots).rotate_left(9)
        ^ ((counts.0 as u64) << 48) ^ ((counts.1 as u64) << 56);
    let hash = ((map as u64) ^ shape).wrapping_mul(0x9e3779b97f4a7c15);
    if hash >> 58 != 0 { return None; }
    Some((((hash >> 46) & 4095) as usize, ((hash >> 14) as u32).max(1)))
}

#[inline]
/// `refusal`: the bytes over the budget and the reason, for a refused map.
/// For an admitted one sampled after 30 frames or more of refusals: the
/// frames waited, its latest refusal's [`refusal_code`] and the pause bytes
/// seen at its refusals ([`pausewatch`]). `pause`: the pause byte now.
fn progress(
    map: usize,
    total: u64,
    slots: u32,
    counts: (usize, usize),
    refusal: Option<(u64, usize)>,
    pause: u8,
    loan_check: Option<LoanCheck>,
) -> Option<(u32, u8, u8, Option<u64>, u64, u8, u32)> {
    let accepted = refusal.is_none();
    let (slot, tag) = retry_slot(map, total, slots, counts)?;
    let loan_age = loan_check.map(|c| c.0);
    let cell = &RETRIES[slot];
    let previous = cell.load(Relaxed);
    let frame = crate::frame::current() as u32;
    let (next, age) = retry_stamp(previous, tag, frame, accepted);
    if next != previous { cell.store(next, Relaxed); }
    if !accepted {
        if age.is_none() {
            RETRY_FLAGS[slot].store(0, Relaxed);
            OUTSIDE[slot].store(0, Relaxed);
        } else if matches!(loan_check, Some((0, true, _))) {
            RETRY_FLAGS[slot].fetch_or(EVICTED, Relaxed);
        }
        pausewatch::sample_refused(slot, frame, pause, age.is_none());
        let old = LOAN_HISTORY[slot].load(Relaxed);
        let history = loan_history(if age.is_none() { 0 } else { old }, frame, loan_age);
        if (age.is_none() || history != old) && let Some((_, _, Some(why))) = loan_check {
            // At most 1801 distinct tokens per history, under Locked.
            let delta = if matches!(why, Excluded::Protected) { 0x10001 } else { 1 };
            OUTSIDE[slot].store(OUTSIDE[slot].load(Relaxed).wrapping_add(delta), Relaxed);
        }
        if history != old {
            LOAN_HISTORY[slot].store(history, Relaxed);
        }
        // Encode age + 1 so a skipped loan check differs from frame zero.
        let value = loan_age.map_or(0, |n| n.saturating_add(1));
        if age.is_none() {
            LOAN_PEAK[slot].store(value, Relaxed);
        } else if value > LOAN_PEAK[slot].load(Relaxed) {
            LOAN_PEAK[slot].store(value, Relaxed);
        }
    }
    let counter = match (accepted, age) {
        (false, None) => 0,
        (false, Some(_)) if LAST_RETRY_FRAME[slot].load(Relaxed) == frame => 6,
        (false, Some(_)) => 1,
        (true, None) => 2,
        (true, Some(_)) => 3,
    };
    if let Some((_, reason)) = refusal {
        if counter != 6 { LAST_RETRY_FRAME[slot].store(frame, Relaxed); }
        LAST_REFUSAL[slot].store(refusal_code(reason), Relaxed);
    }
    if age.is_none() && let Some((bytes, _)) = refusal {
        INITIAL[slot].store(initial_pages(bytes, total), Relaxed);
        SHORT[shortage(bytes)].fetch_add(1, Relaxed);
    }
    PROGRESS[counter].fetch_add(1, Relaxed);
    if let Some(age) = age {
        let peak = delay_peak(age, INITIAL[slot].load(Relaxed));
        PROGRESS[4 + usize::from(accepted)].fetch_max(peak, Relaxed);
    }
    age.filter(|&frames| accepted && frames >= 30)
        .map(|frames| (frames, LAST_REFUSAL[slot].load(Relaxed), pausewatch::sample_seen(slot),
            LOAN_PEAK[slot].load(Relaxed).checked_sub(1), LOAN_HISTORY[slot].load(Relaxed),
            RETRY_FLAGS[slot].load(Relaxed), OUTSIDE[slot].load(Relaxed)))
}

/// In place of `xmem_pager_alloc_resource_map(cmds, map)`: every chunk of
/// the map gets its memory (the destination of each written in the map,
/// the map's base the first chunk's), or none does. True if they did.
///
/// # Safety
/// `map` is the title's resource map (`virtual_count` at +0,
/// `physical_count` at +1, the base at +8, the chunks from +16), alive and
/// the caller's for the call.
pub unsafe fn alloc_map(map: *mut u8) -> bool {
    let t = Locked::take();
    // SAFETY: the map's header and chunks, by the contract.
    let (virtuals, physicals) = unsafe { (usize::from(map.read()), usize::from(map.add(1).read())) };
    let count = virtuals + physicals;
    // SAFETY: as above.
    let size = |i: usize| unsafe { chunk(map, i).add(2).read_unaligned() };
    // The title's estimate before any hand-out: blocks by their 64 KiB, the
    // slots of the small chunks (4 KiB each, summed in 32 bits) by the 64
    // KiB pages they would fill together.
    let (mut slots, mut blocks) = (0u32, 0u64);
    for i in 0..count {
        let s = size(i);
        if s.wrapping_add(4095) < 0x10000 {
            slots = slots.wrapping_add((s.wrapping_add(4095) & 0xF000) as u32);
        } else {
            blocks = blocks.wrapping_add(round64k(s));
        }
    }
    let total = blocks.wrapping_add(u64::from(slots.wrapping_add(0xFFFF) & 0xFFFF_0000));
    // The budget kept to the title's streaming pause, then, as it stands
    // before any loan of this map's: a map refused after them takes them
    // back (module comment, **The loan**).
    let settled = t.settle();
    let before = t.loans();
    let (used, budget) = (t.used(), before.0);
    let mut over = used.wrapping_add(total) > budget;
    if over {
        // Under the pager lock nothing has changed the pool since settle.
        // The pause byte has its own lock: check it again before taking
        // the common no-loan path. A pause still gets a fresh card look.
        if settled == Pause::Off && !t.streaming_pause() {
            pausewatch::lent(pausewatch::Lend::Off);
        } else {
            over = !t.lend(total);
        }
    }
    // A map whose blocks find no room, refused long enough, is lent it
    // (module comment, **A stuck map**).
    let mut loan_check = None;
    if over && blocks > budget.saturating_sub(used)
        && t.lend_stuck(map as usize, total, crate::frame::current(), &mut loan_check)
    {
        over = false;
    }
    let budget = t.budget();
    // The pause byte as the budget was decided (diagnostics only, `pausewatch`).
    let pause = t.pause_byte();
    if crate::cardzones::times() {
        // Category 7's room as the title reckons it before it asks (diagnostics
        // only, `pausewatch::gate7_room`).
        let [used7, budget7] = category_at(7);
        let (room, bonus) = pausewatch::gate7_room(t.used(), budget, used7, budget7);
        pausewatch::sample_gate7(room, bonus);
    }
    let mut g = if over {
        // Never wait on STATE for a request that would otherwise fail.
        let reject = |reason| {
            t.starve();
            let _ = progress(map as usize, total, slots, (virtuals, physicals), Some((used.wrapping_add(total) - budget, reason)), pause, loan_check);
            count_rejection(reason, total, &REFUSALS_BY_SIZE, &FRAME);
            pausewatch::refused(pause);
            false
        };
        let room = budget.saturating_sub(used);
        if blocks > room {
            return reject(block_bucket(blocks));
        }
        if count > 2 || used > budget || !REUSE_AT_LIMIT.load(Relaxed) {
            return reject(OVER_POLICY);
        }
        let mixed = blocks != 0;
        if mixed && (count != 2 || !header_map(virtuals, physicals, size(0), size(1), room)) {
            return reject(OVER_POLICY);
        }
        // Do not extend reuse to maps with a retained prefix.
        // SAFETY: the header contains the small-page count at +2.
        if count == 2 && unsafe { map.add(2).cast::<u16>().read_unaligned() } != 0 {
            return reject(OVER_POLICY);
        }
        let check_physicals = if mixed { 0 } else { physicals };
        let one_page = !mixed && count == 2 && room >= PAGE as u64
            && total == 2 * PAGE as u64;
        // A single small chunk was already rounded under the title lock.
        // Reuse only its size. Read both live occupancy masks as before.
        let single = single_run(count, blocks, slots);
        let fits = if let Some(n) = single {
            POPULATED[usize::from(virtuals == 0)].load(Relaxed) >> n != 0
        } else if one_page {
            fits_one_page(virtuals, [size(0), size(1)], |n, gpu| POPULATED[usize::from(gpu)].load(Relaxed) >> n != 0)
        } else {
            populated_fits(virtuals, check_physicals, size)
        };
        if !fits {
            return reject(OVER_RUN);
        }
        let Ok(g) = STATE.try_lock() else { return reject(OVER_BUSY) };
        if !g.as_ref().is_some_and(|st| {
            if let Some(n) = single {
                st.has_run(n, virtuals == 0)
            } else if one_page {
                fits_one_page(virtuals, [size(0), size(1)], |n, gpu| st.has_run(n, gpu))
            } else {
                st.fits_charged(virtuals, check_physicals, size)
            }
        }) {
            return reject(OVER_RUN);
        }
        g
    } else {
        state()
    };
    let Some(st) = g.as_mut() else {
        t.unlend(before);
        breach(format_args!("a resource map's hand-out before the arena was opened; it is refused"));
        return false;
    };
    let mut done = 0;
    let mut pending_blocks = blocks;
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        let at = if s < BIG {
            // 61,441 bytes round to one block in the estimate but use
            // sixteen slots here. slots charges that page immediately.
            // Only reserve the remaining blocks, including any later
            // full-slot chunks, until their own hand-out.
            if s == BIG - 1 {
                let Some(remaining) = pending_blocks.checked_sub(PAGE as u64) else { break };
                pending_blocks = remaining;
            }
            st.slots(&t, slots_for(s), gpu, pending_blocks)
        } else {
            st.block(round64k(s), if gpu { Kind::Gpu } else { Kind::Cpu })
        };
        let Some(at) = at else { break };
        // SAFETY: as above.
        unsafe { chunk(map, i).add(1).write_unaligned(at as u64) };
        done += 1;
    }
    if done < count {
        // What was handed out goes back, the last first; the title's count
        // keeps only what its small pages did.
        for i in (0..done).rev() {
            let s = size(i);
            // SAFETY: as above.
            let at = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
            if s < BIG {
                st.unslot(&t, at, slots_for(s), "a refused map's hand-out back");
            } else {
                let kind = if i >= virtuals { Kind::Gpu } else { Kind::Cpu };
                let _ = st.unblock(at, round64k(s), kind, "a refused map's hand-out back");
            }
        }
        sync_populated(st);
        // Nothing of the map stays handed out, and nothing it was lent
        // stays lent.
        t.unlend(before);
        t.settle();
        // Keep allocation failures separate from budget refusals. Only
        // annotate a matching wait that had already started.
        if let Some((slot, tag)) = retry_slot(map as usize, total, slots, (virtuals, physicals))
            && (RETRIES[slot].load(Relaxed) >> 32) as u32 == tag
        {
            RETRY_FLAGS[slot].fetch_or(HANDOUT_FAILED, Relaxed);
        }
        add(REFUSED_MAPS, 1);
        return false;
    }
    sync_populated(st);
    if blocks != 0 && LOWERED.load(Relaxed) != 0 {
        STUCK.lock().unwrap_or_else(|e| e.into_inner()).admitted(stuck_key(map as usize, total));
    }
    for i in 0..count {
        let s = size(i);
        let gpu = i >= virtuals;
        if s >= BIG {
            t.set_used(t.used().wrapping_add(round64k(s)));
            add(if gpu { BLOCKS_GPU } else { BLOCKS_CPU }, 1);
        } else {
            add(if gpu { SLOTS_GPU } else { SLOTS_CPU }, 1);
        }
    }
    if over && blocks == 0 && t.used() != used {
        debug_assert_eq!(used + PAGE as u64, t.used());
        debug_assert!(t.used() <= budget);
        add(PAIR_ONE_PAGE, 1);
    } else if over {
        debug_assert_eq!(used + blocks, t.used());
        if blocks > 0 {
            add(HEADER_FITS, 1);
        }
        let counter = if virtuals == 2 || physicals == 2 { &REUSED_PAIRS } else { &REUSED_MAPS };
        counter.fetch_add(1, Relaxed);
    }
    t.peak();
    let watch = |waited: u32, mut shape: late::Shape| {
        let Some(i) = (0..count).max_by_key(|&i| size(i)) else { return };
        // SAFETY: the selected chunk is in this live map. All destination
        // fields have been initialized by the successful hand-out above.
        let start = unsafe { chunk(map, i).add(1).read_unaligned() } as usize;
        shape.virtuals = virtuals as u8;
        shape.physicals = physicals as u8;
        shape.gpu = i >= virtuals;
        shape.estimate = total;
        late::begin(start, size(i) as usize, waited, shape);
    };
    if let Some((waited, refusal, pause_refused, loan_peak, history, flags, outside)) =
        progress(map as usize, total, slots, (virtuals, physicals), None, pause, loan_check)
    {
        watch(waited, late::Shape {
            room: budget.saturating_sub(used),
            refusal,
            pause_refused,
            pause_admitted: pause,
            loan_peak,
            loan_granted_age: loan_check.map(|c| c.0),
            loan_evicted: flags & EVICTED != 0,
            handout_failed: flags & HANDOUT_FAILED != 0,
            loan_outside_frames: outside as u16,
            loan_protected_frames: (outside >> 16) as u16,
            loan_frames: (history >> 32) as u16,
            loan_short_resets: (history >> 48) as u16,
            ..Default::default()
        });
    } else if let Some((age, _, _)) = loan_check
        && age >= STUCK_FRAMES && total >= 1 << 20 && crate::cardzones::times()
        && late::active() == 0
        && let Some(end) = scenewatch::claim_loan(crate::frame::current())
    {
        // A loan can succeed before the sampled 30-frame threshold.
        watch(0, late::Shape {
            end_frame: Some(end), loan_granted_age: Some(age), ..Default::default()
        });
    }
    // SAFETY: as above; the title's map takes its first chunk's address as
    // its base (whatever +24 holds when the map is empty).
    unsafe { map.add(8).cast::<u64>().write_unaligned(map.add(24).cast::<u64>().read_unaligned()) };
    t.settle();
    true
}

/// The slots of a small chunk of `size` bytes; a chunk of no bytes takes
/// one, so that its address is its own.
fn slots_for(size: u64) -> u32 {
    (size.wrapping_add(4095) >> 12).clamp(1, 16) as u32
}

/// In place of `xmem_pager_free_resource_map(cmds, map)`: the map's chunks
/// go back, but with a page count at +2 (`small_pages`) the last virtual
/// chunk keeps its first `small_pages` slots (as a small page), and the
/// title's loop then walks one chunk fewer from the first.
///
/// # Safety
/// As [`alloc_map`].
pub unsafe fn free_map(map: *mut u8) {
    let t = Locked::take();
    // SAFETY: the map's header, by the contract.
    let (mut virtuals, physicals, kept) =
        unsafe { (usize::from(map.read()), usize::from(map.add(1).read()), map.add(2).cast::<u16>().read_unaligned()) };
    // SAFETY: the map's chunks.
    let field = |i: usize, f: usize| unsafe { chunk(map, i).add(f).read_unaligned() };
    let mut g = state();
    let Some(st) = g.as_mut() else {
        breach(format_args!("a resource map's release before the arena was opened; nothing is given back"));
        return;
    };
    // Forget before any address can be reused, including a kept prefix.
    let watched = late::active();
    if watched != 0 && (0..virtuals + physicals).any(|i| field(i, 1) as usize == watched) {
        late::release(watched);
    }
    // The first physical chunk, as the header says.
    let first_physical = virtuals;
    if kept != 0 && virtuals != 0 {
        let i = virtuals - 1;
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        trim(st, &t, at, size, kept);
        virtuals -= 1;
    } else if kept != 0 {
        breach(format_args!("a map with a page count and no virtual chunk; the count is not read"));
    }
    if kept != 0 && physicals != 0 {
        breach(format_args!(
            "a map with a page count and {physicals} physical chunks: the title's release walks its chunks from the \
             first to one before the last, as here"
        ));
    }
    for i in 0..virtuals + physicals {
        let (at, size) = (field(i, 1) as usize, field(i, 2));
        let gpu = i >= first_physical;
        if size < BIG {
            st.unslot(&t, at, slots_for(size), "a map's small chunk");
            add(if gpu { FREED_SLOTS_GPU } else { FREED_SLOTS_CPU }, 1);
            continue;
        }
        let bytes = round64k(size);
        if st.unblock(at, bytes, if gpu { Kind::Gpu } else { Kind::Cpu }, "a map's chunk").is_none() {
            continue;
        }
        t.set_used(t.used().wrapping_sub(bytes));
        add(if gpu { FREED_GPU } else { FREED_CPU }, 1);
        if gpu {
            crate::texevents::unmapped(at, bytes as usize);
        }
    }
    sync_populated(st);
    // A release in the pause holds the budget to the card's room; after it
    // a loan is repaid as the use falls.
    t.settle();
}

/// The trim of the chunk at `at`, `size` bytes, to its first `kept` slots
/// (the title's release of a map with a page count): the 64 KiB pages past
/// the kept slots' go back (and leave the title's count), and the kept
/// slots' last page becomes a small page whose slots past them go back.
fn trim(st: &mut State, t: &Locked, at: usize, size: u64, kept: u16) {
    add(TRIMS, 1);
    let keep = (u64::from(kept) << 12).wrapping_add(0xFFFF) & 0x1FFF_0000;
    let gone = (size.wrapping_add(4095) & !0xFFFF).wrapping_sub(keep);
    if size >= BIG {
        let Some(page) = st.page_of(at).filter(|&p| st.address(p) == at) else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return;
        };
        let Some(b) = st.blocks.get(&page).copied() else {
            breach(format_args!("a trim of {at:#x}+{size:#x}, which is no block; nothing is given back"));
            return;
        };
        if b.order != 0 || gone != 0 {
            // The title's trim writer trims chunks of at most 64 KiB, which
            // are one page.
            breach(format_args!(
                "a trim of {at:#x}+{size:#x} to {kept} slots, a block of {} pages: not a shape the title makes; the \
                 chunk is kept whole",
                1u32 << b.order
            ));
            return;
        }
        if kept & 0xF != 0 {
            st.unslot(t, at + (usize::from(kept) << 12), 16 - u32::from(kept & 0xF), "a trim");
        }
        return;
    }
    // A chunk of slots: the slots past the kept ones go back. Under 61441
    // bytes the title's own arithmetic would also give back a range of
    // pages that is not there (its 64 KiB rounding of the size is 0 and of
    // the kept slots is not).
    if gone != 0 {
        breach(format_args!(
            "a trim of the small chunk {at:#x}+{size:#x} to {kept} slots, which the title's release would mishandle; \
             its slots past those go back"
        ));
    }
    let n = slots_for(size);
    if u32::from(kept) < n {
        st.unslot(t, at + (usize::from(kept) << 12), n - u32::from(kept), "a trim of a small chunk");
    }
}

/// Something the allocator was asked that does not match what it holds:
/// said loudly (the first [`SAID`] of them), counted for the report.
fn breach(what: std::fmt::Arguments) {
    const SAID: u64 = 64;
    let n = BREACHES.fetch_add(1, Relaxed);
    if n < SAID {
        tracing::error!("streamed memory: {what} (an invariant of the allocator broken; {} so far)", n + 1);
    } else if n == SAID {
        tracing::error!("streamed memory: further broken invariants are counted in the report only");
    }
}

// Per-frame counts.
const BLOCKS_CPU: usize = 0;
const BLOCKS_GPU: usize = 1;
const SLOTS_CPU: usize = 2;
const SLOTS_GPU: usize = 3;
const FREED_CPU: usize = 5;
const FREED_GPU: usize = 6;
const FREED_SLOTS_CPU: usize = 7;
const FREED_SLOTS_GPU: usize = 8;
const SMALL_PAGES: usize = 10;
const SMALL_EMPTIED: usize = 11;
const MADE_SMALL: usize = 12;
const TRIMS: usize = 13;
const REFUSED_BUDGET: usize = 14;
const REFUSED_MAPS: usize = 15;
const REFUSED_ROOM: usize = 16;
const RESTED: usize = 21;
const COMMITS: usize = 22;
const DECOMMITS: usize = 23;
/// Nanoseconds in the system's commits and decommits.
const SYSTEM_NS: usize = 24;
/// Asks whether a storage read writes a block ([`State::written`]), and
/// the nanoseconds in them.
const IN_FLIGHT_ASKS: usize = 25;
const IN_FLIGHT_NS: usize = 26;
/// The bytes asked for by the hand-outs refused for the budget and for room
/// (a refused map's estimate; a refused chunk's blocks or slots).
const REFUSED_BUDGET_BYTES: usize = 27;
const REFUSED_ROOM_BYTES: usize = 28;
// Replacement for the map refusal counter, not an extra atomic per retry.
const OVER_BLOCK: usize = 29;
const OVER_MID: usize = 30;
const OVER_LARGE: usize = 31;
const OVER_POLICY: usize = 32;
const OVER_BUSY: usize = 33;
const OVER_RUN: usize = 34;
const HEADER_FITS: usize = 35;
const PAIR_ONE_PAGE: usize = 36;
const COUNTS: usize = 37;

// Sum of rounded large chunks in a single request, before the small
// header estimate. Retry counts are not counts of distinct textures.
fn block_bucket(blocks: u64) -> usize {
    match blocks {
        0..=65536 => OVER_BLOCK,
        65537..=1048576 => OVER_MID,
        _ => OVER_LARGE,
    }
}

// Over-limit maps are retried under the title lock. For the common
// 1..=16 page estimates the bin carries both the reason and the exact
// byte count. A single swap assigns both to the same reporting window.
const BIN_PAGES: usize = 16;
const BIN_COUNT: usize = (OVER_RUN - OVER_BLOCK + 1) * BIN_PAGES;
static REFUSALS_BY_SIZE: [AtomicU64; BIN_COUNT] = [const { AtomicU64::new(0) }; BIN_COUNT];

#[inline]
fn count_rejection(reason: usize, bytes: u64, bins: &[AtomicU64; BIN_COUNT], counts: &[AtomicU64; COUNTS]) {
    debug_assert!((OVER_BLOCK..=OVER_RUN).contains(&reason));
    let page = bytes / PAGE as u64;
    if bytes.is_multiple_of(PAGE as u64) && (1..=BIN_PAGES as u64).contains(&page) {
        let bin = (reason - OVER_BLOCK) * BIN_PAGES + page as usize - 1;
        bins[bin].fetch_add(1, Relaxed);
    } else {
        counts[reason].fetch_add(1, Relaxed);
        counts[REFUSED_BUDGET_BYTES].fetch_add(bytes, Relaxed);
    }
}

// Recover the one- and two-page no-run counts from existing bins. No
// extra increments on the refusal path. These are estimates, not gaps.
fn collect_rejections(bins: &[AtomicU64; BIN_COUNT], counts: &mut [u64; COUNTS]) -> [u64; 2] {
    let mut small = [0; 2];
    for (i, bin) in bins.iter().enumerate() {
        if bin.load(Relaxed) == 0 { continue; }
        let n = bin.swap(0, Relaxed);
        let bytes = (i % BIN_PAGES + 1) * PAGE;
        let reason = OVER_BLOCK + i / BIN_PAGES;
        counts[reason] += n;
        if reason == OVER_RUN && i % BIN_PAGES < 2 {
            small[i % BIN_PAGES] = n;
        }
        counts[REFUSED_BUDGET_BYTES] = counts[REFUSED_BUDGET_BYTES].wrapping_add(n.wrapping_mul(bytes as u64));
    }
    small
}

static FRAME: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
static BREACHES: AtomicU64 = AtomicU64::new(0);
/// Bytes of the arena committed now.
static COMMITTED: AtomicU64 = AtomicU64::new(0);

fn add(i: usize, n: u64) {
    FRAME[i].fetch_add(n, Relaxed);
}

/// A hand-out of `bytes` refused for the reason `i` ([`REFUSED_BUDGET`] or
/// [`REFUSED_ROOM`]): counted, and its bytes summed.
fn refuse(i: usize, bytes: u64) {
    add(i, 1);
    add(if i == REFUSED_BUDGET { REFUSED_BUDGET_BYTES } else { REFUSED_ROOM_BYTES }, bytes);
}

/// The shortest time between two INFO lines of refused hand-outs.
const REFUSALS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Hand-outs refused for the title's budget and for room in the arena: how
/// many, and the bytes they asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Refused {
    budget: u64,
    budget_bytes: u64,
    room: u64,
    room_bytes: u64,
}

/// Hand-outs refused since the last INFO line about them, so a pool held at
/// its budget shows in the log of every build (the frame line below is DEBUG
/// only) without a line each frame (#375).
struct Refusals {
    /// When the last line was said; `None` before the first.
    said: Option<std::time::Instant>,
    sum: Refused,
}

impl Refusals {
    const fn new() -> Self {
        Self {
            said: None,
            sum: Refused { budget: 0, budget_bytes: 0, room: 0, room_bytes: 0 },
        }
    }

    /// Adds the refusals of one report. Returns the refusals to say now and
    /// the time since the last line (`None` for the first), at most once a
    /// [`REFUSALS_EVERY`]; the sums start again from zero once said.
    fn note(
        &mut self,
        now: std::time::Instant,
        r: Refused,
    ) -> Option<(Refused, Option<std::time::Duration>)> {
        let sum = &mut self.sum;
        // Saturating: a garbage estimate must not panic a debug build.
        sum.budget = sum.budget.saturating_add(r.budget);
        sum.budget_bytes = sum.budget_bytes.saturating_add(r.budget_bytes);
        sum.room = sum.room.saturating_add(r.room);
        sum.room_bytes = sum.room_bytes.saturating_add(r.room_bytes);
        if sum.budget == 0 && sum.room == 0 {
            return None;
        }
        let since = self.said.map(|s| now.saturating_duration_since(s));
        if since.is_some_and(|d| d < REFUSALS_EVERY) {
            return None;
        }
        self.said = Some(now);
        Some((std::mem::take(&mut self.sum), since))
    }

    /// Whether refusals are summed but not said yet.
    fn held(&self) -> bool {
        self.sum != Refused::default()
    }
}

/// Whether a report must take [`REFUSALS`]' lock: it has refusals (or their
/// bytes) to add, or some are held for a later line.
fn must_note(r: Refused, held: bool) -> bool {
    held || r != Refused::default()
}

/// The INFO line of the refusals `r` said `since` the last (`None`: since
/// the start), with the title's pool's use and budget in bytes and where
/// the budget came from ([`budget_from`]).
fn refusals_line(
    r: Refused,
    since: Option<std::time::Duration>,
    used: u64,
    budget: u64,
    from: &str,
) -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let since = since.map_or_else(
        || "since the start".to_owned(),
        |d| format!("in the last {} s", d.as_secs()),
    );
    let refusals = if r.budget == 1 { "refusal" } else { "refusals" };
    format!(
        "streamed memory: {} {refusals} of {:.1} MB in all for the title's budget and {} of {:.1} MB \
         for room in the arena {since} (in use {:.1} MB of a {:.1} MB budget, {from}); while \
         refused, the title may show lower-detail or missing streamed models and textures",
        r.budget,
        mb(r.budget_bytes),
        r.room,
        mb(r.room_bytes),
        mb(used),
        mb(budget),
    )
}

static REFUSALS: Mutex<Refusals> = Mutex::new(Refusals::new());
/// [`Refusals::held`] as of the last report, so a report with nothing
/// refused and nothing held skips the lock.
static REFUSALS_HELD: AtomicBool = AtomicBool::new(false);

/// The title's streamed pool's use and budget, in bytes.
fn title_use() -> (u64, u64) {
    let t = title();
    // SAFETY: the title's counters, eight bytes each in its image; read
    // without its lock, for the log.
    unsafe {
        (
            (t.used as *const u64).read_volatile(),
            (t.budget as *const u64).read_volatile(),
        )
    }
}

/// The title's categories' use and budgets, in bytes, for the log (all zero
/// where their use is not known).
fn category_use() -> ([u64; CATEGORIES], [u64; CATEGORIES]) {
    let t = title();
    if t.category_used == 0 || t.categories == 0 {
        return ([0; CATEGORIES], [0; CATEGORIES]);
    }
    // SAFETY: the title's two arrays of ten counts, eight bytes each in its
    // image; read without its lock, for the log (an aligned word is read
    // whole).
    let read = |at: usize| std::array::from_fn(|i| unsafe { ((at + i * 8) as *const u64).read_volatile() });
    (read(t.category_used), read(t.categories))
}

/// The title's use and budget of category `i` (zero without its arrays).
fn category_at(i: usize) -> [u64; 2] {
    let t = title();
    if t.category_used == 0 || t.categories == 0 || i >= CATEGORIES {
        return [0; 2];
    }
    // SAFETY: as in `category_use`.
    [t.category_used, t.categories].map(|at| unsafe { ((at + i * 8) as *const u64).read_volatile() })
}

/// The allocator's frame line, in every build, beside the line of changes
/// of title memory's mapping (`crate::host`).
pub(crate) fn line(frames: f64) {
    if ARENA[1].load(Relaxed) == 0 {
        return;
    }
    let mut n: [u64; COUNTS] = std::array::from_fn(|i| FRAME[i].swap(0, Relaxed));
    let [no_run_64k, no_run_128k] = collect_rejections(&REFUSALS_BY_SIZE, &mut n);
    if crate::cardzones::times() {
        late::report();
        let [first, later_frame, direct, recovered, retry_peak, admit_peak, same_frame] =
            PROGRESS.each_ref().map(|c| c.swap(0, Relaxed));
        let repeat = later_frame + same_frame;
        let [short64k, short1m, short8m, short200m, larger] = SHORT.each_ref().map(|c| c.swap(0, Relaxed));
        if first | repeat | direct | recovered | short64k | short1m | short8m | short200m | larger | retry_peak | admit_peak != 0 {
            let (retry_age, retry_initial_gap_pages, retry_estimate_pages) = delay_fields(retry_peak);
            let (admit_age, admit_initial_gap_pages, admit_estimate_pages) = delay_fields(admit_peak);
            tracing::info!(frame = crate::frame::current(), first, repeat, same_frame, later_frame, direct, recovered,
                short64k, short1m, short8m, short200m, larger,
                retry_age, admit_age, retry_initial_gap_pages, retry_estimate_pages,
                admit_initial_gap_pages, admit_estimate_pages, "stream map progress, sampled 1/64 by address and shape, ages in frames");
        }
        let w = pausewatch::window();
        let open = pausewatch::open(&RETRIES, crate::frame::current() as u32);
        let (used, budgets) = category_use();
        let over_budget = pausewatch::over_mask(&used, &budgets);
        let (gate7_least, [gate7_handouts, gate7_under_1mb, gate7_bonus]) = pausewatch::gate7_window();
        let gate7_least_kib = gate7_least.map_or_else(|| "-".to_owned(), |k| k.to_string());
        if !w.is_empty() || open != pausewatch::Open::default() || over_budget != 0 || gate7_under_1mb != 0 {
            let [refused_no_pause, refused_streaming_pause, refused_other_pause] = w.refused;
            let [lend_off, lend_blind, lend_fits, lend_lent, lend_over_ceiling] = w.lends;
            tracing::info!(frame = crate::frame::current(),
                pause_now = %format_args!("{:#04x}", w.now), pause_changes = w.changes,
                refused_no_pause, refused_streaming_pause, refused_other_pause,
                lend_off, lend_blind, lend_fits, lend_lent, lend_over_ceiling,
                categories_over_budget = %format_args!("{over_budget:#05x}"),
                category_fill_pct = %pausewatch::fill(&used, &budgets),
                cat7_room_least_kib = %gate7_least_kib, cat7_handouts = gate7_handouts,
                cat7_room_under_1mb = gate7_under_1mb, cat7_bonus_16mb = gate7_bonus,
                sampled_shapes_open_long = open.long, sampled_shapes_open_oldest = open.oldest,
                sampled_shapes_given_up = open.given_up, sampled_shapes_given_up_long = open.given_up_long,
                "stream map pause per window: budget refusals by the title's pause reasons, loan decisions, \
                 categories over their budget, category 7's room as the title reckons it before asking (at each \
                 hand-out), sampled call-site shapes still refused after 30 frames or more and \
                 those with no refusal in 60 frames, never admitted");
        }
    }
    if crate::cardzones::times() {
        let s = scenewatch::window();
        let play = scenewatch::play_window();
        if !s.is_empty() || play != [0; 8] {
            tracing::info!(frame = crate::frame::current(), starts = s.starts, forced_starts = s.forced_starts,
                play_loading_entered = play[0], play_loading_first_seen = play[1], play_loading_resumed = play[2],
                play_loading_cleared = play[3], play_loading_ended = play[4], play_loading_left = play[5],
                play_loading_lost = play[6], play_loading_suppressed = play[7],
                started_loading = s.started_loading, longest_ready_wait_ms = s.longest_ready_wait_ms,
                holds = s.holds, holds_let_go = s.holds_let_go, longest_hold_ms = s.longest_hold_ms,
                section_steps = s.section_steps, section_steps_late = s.section_steps_late,
                ends = s.ends, ends_unresolved = s.ends_unresolved,
                "cutscenes per window: starts are exits from 4 to 5/6, play_loading tracks state 6 with the \
                 loading flag set, holds are changes of a playing scene's hold marker, ends are entries into 10");
        }
    }
    if crate::cardzones::times() && n[OVER_BLOCK..=PAIR_ONE_PAGE].iter().any(|&x| x != 0) {
        let blocks = n[OVER_BLOCK..=OVER_LARGE].iter().sum::<u64>();
        tracing::info!(frame = crate::frame::current(), blocks, policy = n[OVER_POLICY],
            block_64k = n[OVER_BLOCK], block_to_1m = n[OVER_MID], block_above_1m = n[OVER_LARGE],
            busy = n[OVER_BUSY], no_run = n[OVER_RUN], headers_served = n[HEADER_FITS],
            no_run_64k, no_run_128k, pair_one_page = n[PAIR_ONE_PAGE],
            "stream map budget per window");
    }
    n[REFUSED_BUDGET] += n[OVER_BLOCK..=OVER_RUN].iter().sum::<u64>();
    let c: [f64; COUNTS] = n.map(|n| n as f64 / frames);
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let refused = Refused {
        budget: n[REFUSED_BUDGET],
        budget_bytes: n[REFUSED_BUDGET_BYTES],
        room: n[REFUSED_ROOM],
        room_bytes: n[REFUSED_ROOM_BYTES],
    };
    let said = if must_note(refused, REFUSALS_HELD.load(Relaxed)) {
        let mut r = REFUSALS.lock().unwrap_or_else(|e| e.into_inner());
        let said = r.note(std::time::Instant::now(), refused);
        REFUSALS_HELD.store(r.held(), Relaxed);
        said
    } else {
        None
    };
    if let Some((r, since)) = said {
        let (used, budget) = title_use();
        let from = budget_from(BUDGET_FROM.load(Relaxed));
        tracing::info!("{}", refusals_line(r, since, used, budget, from));
        if REUSE_AT_LIMIT.load(Relaxed) {
            let same_class_pairs = REUSED_PAIRS.load(Relaxed);
            tracing::info!(
                maps = REUSED_MAPS.load(Relaxed) + same_class_pairs,
                same_class_pairs,
                "streamed memory: maps served at the limit since start"
            );
        }
    }
    // The registry walk and allocator lock below are only for the debug
    // line. Do not stop a title present or streaming worker for a hidden line.
    if !tracing::enabled!(tracing::Level::DEBUG) { return; }
    let (counted, resting) = state().as_ref().map_or((0, 0), |s| (s.counted, s.resting.len()));
    let (used, budget) = title_use();
    let (textures, texture_bytes, texture_pages) =
        crate::texevents::placed_in(ARENA[0].load(Relaxed) as u64, ARENA[1].load(Relaxed) as u64);
    tracing::debug!(
        "streamed memory per frame (the layer's allocator): handed out {:.1} CPU blocks, {:.1} GPU blocks, {:.1} CPU \
         slot runs, {:.1} GPU slot runs ({:.1} new small pages); given back {:.1} CPU blocks, {:.1} GPU blocks, \
         {:.1} CPU slot runs, {:.1} GPU slot runs ({:.1} small pages emptied, {:.2} trims, {:.2} blocks made small \
         pages); refused {:.2} for the budget, {:.2} maps undone, {:.2} for room in the arena; blocks given back \
         under a read {:.2} (resting now {}); now in use {:.1} MB by its count, {:.1} MB by the title's \
         (g_mem_stream_pool_used, budget {:.1} MB), arena committed {:.1} MB ({:.1} commits and {:.1} decommits a \
         frame, {:.3} ms in them); {:.1} asks whether a storage read writes a block, {:.3} ms in them; \
         textures placed in it now {} of \
         {:.1} MB, {:.1} MB of that on pages that hold nothing else; loaded textures' pages given up to the system \
         since the start {:.1} MB; broken invariants since the start {}",
        c[BLOCKS_CPU],
        c[BLOCKS_GPU],
        c[SLOTS_CPU],
        c[SLOTS_GPU],
        c[SMALL_PAGES],
        c[FREED_CPU],
        c[FREED_GPU],
        c[FREED_SLOTS_CPU],
        c[FREED_SLOTS_GPU],
        c[SMALL_EMPTIED],
        c[TRIMS],
        c[MADE_SMALL],
        c[REFUSED_BUDGET],
        c[REFUSED_MAPS],
        c[REFUSED_ROOM],
        c[RESTED],
        resting,
        mb(counted),
        mb(used),
        mb(budget),
        mb(COMMITTED.load(Relaxed)),
        c[COMMITS],
        c[DECOMMITS],
        c[SYSTEM_NS] / 1e6,
        c[IN_FLIGHT_ASKS],
        c[IN_FLIGHT_NS] / 1e6,
        textures,
        mb(texture_bytes),
        mb(texture_pages),
        mb(crate::mips::given_up_bytes()),
        BREACHES.load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn test40_lookup_preserves_best_fit_across_mutation_and_emptying() {
        let mut st = State::new(0, 512);
        let mut seed = 113u32;
        for step in 0..8192 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let page = (seed >> 19) & 255;
            if step % 7 == 0 {
                if let Some(old) = st.small.remove(&page) { st.index(page, old, false); }
            } else {
                st.set_small(page, Small { gpu: seed >> 31 != 0, used: seed as u16 });
            }
            for gpu in [true, false] {
                for n in 1..=16 {
                    let expected = st.runs[usize::from(gpu)][n..].iter()
                        .find_map(|set| set.first().copied());
                    assert_eq!(st.existing_page(n as u32, gpu), expected);
                    assert_eq!(st.has_run(n as u32, gpu), expected.is_some());
                }
            }
        }
    }

    #[test]
    fn test40_map_shortage_uses_disjoint_inclusive_buckets() {
        for (i, top) in [64 << 10, 1 << 20, 8 << 20, 200 << 20].into_iter().enumerate() {
            assert_eq!(shortage(top), i);
            assert_eq!(shortage(top + 1), i + 1);
        }
    }

    #[test]
    fn retry_peak_keeps_original_deficit_with_longest_admission() {
        let page = PAGE as u64;
        let late = delay_peak(468, initial_pages(page + 1, 3 * page));
        let short = delay_peak(422, initial_pages(u64::MAX, u64::MAX));
        assert_eq!(delay_fields(late.max(short)), (468, 2, 3));
        assert_eq!(delay_fields(short), (422, 65535, 65535));
        let tied = delay_peak(468, initial_pages(3 * page, 1));
        assert_eq!(delay_fields(tied.max(late)), (468, 3, 1));
        assert_eq!(delay_fields(delay_peak(0, initial_pages(1, page))), (0, 1, 1));
        assert_eq!(delay_fields(0), (0, 0, 0));
    }

    #[test]
    fn refusal_codes_name_every_budget_reason_once() {
        let names: Vec<_> = (OVER_BLOCK..=OVER_RUN).map(|r| refusal_name(refusal_code(r))).collect();
        assert_eq!(names, ["block_64k", "block_to_1m", "block_above_1m", "policy", "busy", "no_run"]);
        for other in [0, OVER_BLOCK - 1, HEADER_FITS, REFUSED_BUDGET] {
            assert_eq!(refusal_code(other), 0);
        }
        assert_eq!(refusal_name(0), "none");
        assert_eq!(refusal_name(7), "none");
    }

    #[test]
    fn test40_retry_tracks_a_late_admission_without_crossing_shapes() {
        let (a, age) = retry_stamp(0, 17, 100, false);
        assert_eq!(age, None);
        assert_eq!(retry_stamp(a, 17, 900, false), (a, Some(800)));
        assert_eq!(retry_stamp(a, 18, 901, true), (a, None));
        assert_eq!(retry_stamp(a, 17, 902, true), (0, Some(802)));
        assert_eq!(retry_stamp(a, 17, 1901, false).1, None);
        let b = retry_stamp(0, 8, u32::MAX, false).0;
        assert_eq!(retry_stamp(b, 8, 2, true), (0, Some(3)));
    }

    #[test]
    fn retry_bins_preserve_reasons_and_estimated_bytes_across_windows() {
        let bins = [const { AtomicU64::new(0) }; BIN_COUNT];
        let counts = [const { AtomicU64::new(0) }; COUNTS];
        for _ in 0..2 {
            let mut expected = [0u64; COUNTS];
            for reason in OVER_BLOCK..=OVER_RUN {
                for size in (0..=18).map(|n| n * PAGE as u64).chain([1, 65535, 65537, u64::MAX]) {
                    count_rejection(reason, size, &bins, &counts);
                    expected[reason] += 1;
                    expected[REFUSED_BUDGET_BYTES] = expected[REFUSED_BUDGET_BYTES].wrapping_add(size);
                }
            }
            let mut window = counts.each_ref().map(|a| a.swap(0, Relaxed));
            collect_rejections(&bins, &mut window);
            assert_eq!(window, expected);
            let mut empty = [0; COUNTS];
            collect_rejections(&bins, &mut empty);
            assert_eq!(empty, [0; COUNTS]);
        }
    }

    #[test]
    fn block_refusals_count_each_rounded_map_once() {
        let mut c = [0usize; COUNTS];
        for pages in [1, 2, 16, 17, 64] {
            c[block_bucket(pages << 16)] += 1;
        }
        assert_eq!(&c[OVER_BLOCK..=OVER_LARGE], &[1, 2, 2]);
        assert_eq!(c[OVER_BLOCK..=OVER_RUN].iter().sum::<usize>(), 5);
    }

    #[test]
    fn repeated_waits_see_a_release_in_the_same_frame_and_expire_on_a_gap() {
        let mut waits = Waits::new();
        for k in 1..=8 { assert!(matches!(waits.track(k, 42), Ok(0))); }
        assert!(waits.track(9, 42).is_err());
        assert!(waits.track(10, 42).is_err());
        waits.admitted(4);
        assert!(matches!(waits.track(10, 42), Ok(0)));
        assert!(waits.track(9, 42).is_err());
        assert!(matches!(waits.track(11, 44), Ok(0)));
    }

    #[test]
    fn membership_collisions_still_require_the_exact_occupant() {
        let mut w = Waits::new();
        for k in 1..=8 { assert!(matches!(w.track(k, 1), Ok(0))); }
        let colliding = (9u128..1024).find(|&k| Waits::key_bit(k) == Waits::key_bit(1)).unwrap();
        assert!(w.track(colliding, 1).is_err());
        assert_ne!(w.full_mask, 0);
        assert!(matches!(w.track(1, 1), Ok(0)));
        assert!(w.track(colliding, 1).is_err());
        w.admitted(1);
        assert_eq!(w.full_mask, 0);
        assert!(matches!(w.track(colliding, 1), Ok(0)));
        assert!(matches!(w.track(colliding, 2), Ok(1)));
    }

    #[test]
    fn rounded_single_run_never_reuses_a_page_decision() {
        for size in 1..=15 * SLOT as u64 {
            let rounded = ((size + 4095) & 0xf000) as u32;
            assert_eq!(single_run(1, 0, rounded), Some(slots_for(size)));
        }
        assert_eq!(single_run(1, 0, 0), None);
        assert_eq!(single_run(1, PAGE as u64, 0), None);
        assert_eq!(single_run(2, 0, SLOT as u32), None);
        let n = single_run(1, 0, SLOT as u32).unwrap();
        let mut state = State::new(0, 512);
        assert!(!state.has_run(n, true));
        state.index_run(3, true, 1, true);
        assert!(state.has_run(n, true));
        assert!(!state.has_run(n, false));
        state.index_run(3, true, 1, false);
        assert!(!state.has_run(n, true));
    }

    #[test]
    fn full_turn_retries_still_observe_admission_and_new_rounds() {
        let mut waits = Waits::new();
        for key in 1..=8 { assert!(matches!(waits.track(key, 20), Ok(0))); }
        for _ in 0..2 { assert!(matches!(waits.track(9, 20), Err(Excluded::OtherTurn))); }
        for _ in 0..2 { assert!(matches!(waits.track(9, 21), Err(Excluded::Protected))); }
        assert!(matches!(waits.track(10, 21), Err(Excluded::OtherTurn)));
        waits.admitted(4);
        assert!(matches!(waits.track(9, 21), Ok(0)));
        assert!(matches!(waits.track(9, 21), Ok(0)));
        assert!(matches!(waits.track(10, 21), Err(Excluded::OtherTurn)));
        waits.admitted(10);
        assert_eq!(waits.candidate, 0);
        assert!(matches!(waits.track(10, 24), Ok(0)));
    }

    #[test]
    fn one_page_pair_checks_the_correct_class_in_either_order() {
        let (a, b) = (9 * SLOT as u64, 12 * SLOT as u64);
        assert!(fits_one_page(1, [a, b], |n, gpu| gpu && n == 12));
        assert!(fits_one_page(1, [a, b], |n, gpu| !gpu && n == 9));
        assert!(!fits_one_page(1, [a, b], |n, gpu| gpu && n <= 9));
        assert!(!fits_one_page(2, [a, b], |_, gpu| gpu));
        assert!(!fits_one_page(0, [a, b], |_, gpu| !gpu));
        assert!(!fits_one_page(1, [a, BIG], |_, _| true));
    }

    #[test]
    fn header_admission_only_charges_the_real_block() {
        let page = PAGE as u64;
        for cpu in [0, 1, 4096, 61440, 61441, BIG, u64::MAX] {
            for gpu in [0, BIG - 1, BIG, page, page + 1, 2 * page, u64::MAX] {
                for room in [0, page, 2 * page] {
                    let expected = (1..=61440).contains(&cpu) && gpu >= BIG
                        && gpu <= room && room - gpu < page;
                    assert_eq!(header_map(1, 1, cpu, gpu, room), expected);
                    assert!(!header_map(2, 0, cpu, gpu, room));
                    assert!(!header_map(0, 2, cpu, gpu, room));
                }
            }
        }
    }

    #[test]
    #[ignore = "run alone: installs the process-wide pager with synthetic title counters"]
    fn charged_run_map_round_trip_at_limit() {
        extern "system" fn noop(_: usize) {}
        // The global title outlives this test. Keep its backing words alive.
        let word = |v: u64| Box::into_raw(Box::new(v)) as usize;
        let limit = SIX_GB_STREAM_BUDGET;
        TITLE.set(Title {
            lock: 0, lock_fn: noop as *const () as usize, unlock_fn: noop as *const () as usize,
            used: word(limit), budget: word(limit), starved: word(0), peak: word(limit), categories: 0, category_used: 0, pause: 0, scenes: 0, clock_ms: 0,
        }).unwrap();
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, MEM_RELEASE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        // SAFETY: a test-owned reservation, released after all real blocks.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_RESERVE, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let mut st = State::new(base, 4);
        for gpu in [false, true] {
            let page = st.buddy.take(0).unwrap();
            st.set_small(page, Small { gpu, used: 0x0fff });
        }
        st.counted = (2 * PAGE) as u64;
        let cpu = st.address(st.existing_page(4, false).unwrap()) + 12 * SLOT;
        let gpu = st.address(st.existing_page(4, true).unwrap()) + 12 * SLOT;
        *state() = Some(st);
        // Two header words, then two {source, destination, bytes} records.
        let bytes = (4 * SLOT) as u64;
        let original = [0x0101u64, 0, 0, 0, bytes, 0, 0, bytes];
        let mut map = original;
        // SAFETY: exactly two initialized chunks and live counters. The
        // single test thread owns this process's pager. No title data read.
        unsafe {
            REUSE_AT_LIMIT.store(false, Relaxed);
            assert!(!alloc_map(map.as_mut_ptr().cast()));
            assert_eq!(map, original);
            REUSE_AT_LIMIT.store(true, Relaxed);
            let mut retained_split = original;
            retained_split[0] |= 1 << 16;
            assert!(!alloc_map(retained_split.as_mut_ptr().cast()));
            assert_eq!((retained_split[1], retained_split[3], retained_split[6]), (0, 0, 0));
            map[7] += 1;
            assert!(!alloc_map(map.as_mut_ptr().cast()));
            assert_eq!((map[1], map[3], map[6]), (0, 0, 0));
            map = original;
            assert!(alloc_map(map.as_mut_ptr().cast()));
            assert_eq!((map[1], map[3], map[6]), (cpu as u64, cpu as u64, gpu as u64));
            assert_eq!(Locked::take().used(), limit);
            let mut other = original;
            assert!(!alloc_map(other.as_mut_ptr().cast()));
            free_map(map.as_mut_ptr().cast());
            assert_eq!(Locked::take().used(), limit);
            for (header, addr) in [(2, cpu), (0x0200, gpu)] {
                let mut pair = [header, 0, 0, 0, bytes / 2, 0, 0, bytes / 2];
                let mut retained = pair;
                retained[0] |= 1 << 16;
                assert!(!alloc_map(retained.as_mut_ptr().cast()));
                assert_eq!((retained[1], retained[3], retained[6]), (0, 0, 0));
                let mut too_large = pair;
                too_large[7] += 1;
                assert!(!alloc_map(too_large.as_mut_ptr().cast()));
                assert_eq!((too_large[1], too_large[3], too_large[6]), (0, 0, 0));
                assert!(alloc_map(pair.as_mut_ptr().cast()));
                assert_eq!((pair[3], pair[6]), (addr as u64, addr as u64 + bytes / 2));
                assert_eq!(Locked::take().used(), limit);
                free_map(pair.as_mut_ptr().cast());
                assert_eq!(Locked::take().used(), limit);
            }
        }
        let page = PAGE as u64;
        let header = [0x0101u64, 0, 0, 0, bytes, 0, 0, page];
        // SAFETY: two complete records, process-local counters and real reserved pages.
        unsafe {
            let mut mix = header;
            assert!(!alloc_map(mix.as_mut_ptr().cast()));
            Locked::take().set_used(limit - page);
            REUSE_AT_LIMIT.store(false, Relaxed);
            assert!(!alloc_map(mix.as_mut_ptr().cast()));
            REUSE_AT_LIMIT.store(true, Relaxed);
            mix[0] |= 1 << 16;
            assert!(!alloc_map(mix.as_mut_ptr().cast()));
            mix = header;
            mix[4] += 1;
            assert!(!alloc_map(mix.as_mut_ptr().cast()));
            assert_eq!(mix[3], 0);
            mix = header;
            assert!(alloc_map(mix.as_mut_ptr().cast()));
            assert_eq!(mix[3], cpu as u64);
            assert_eq!(Locked::take().used(), limit);
            assert_eq!(state().as_ref().unwrap().counted, 3 * page);
            free_map(mix.as_mut_ptr().cast());
            assert_eq!(Locked::take().used(), limit - page);
            // The boundary is estimated as one block but actually charged
            // as one small page. It must fit exactly once, in either class.
            for header in [1u64, 0x0100] {
                let mut full = [header, 0, 0, 0, BIG - 1];
                assert!(alloc_map(full.as_mut_ptr().cast()));
                assert_eq!(Locked::take().used(), limit);
                free_map(full.as_mut_ptr().cast());
                assert_eq!(Locked::take().used(), limit - page);
            }
            let mut pair = [0x0101u64, 0, 0, 0, BIG - 1, 0, 0, page];
            assert!(!alloc_map(pair.as_mut_ptr().cast()));
            Locked::take().set_used(limit - 2 * page);
            assert!(alloc_map(pair.as_mut_ptr().cast()));
            assert_eq!(Locked::take().used(), limit);
            free_map(pair.as_mut_ptr().cast());
            assert_eq!(Locked::take().used(), limit - 2 * page);
            Locked::take().set_used(limit - page);
        }
        // SAFETY: no outstanding access to the synthetic arena.
        assert_ne!(unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) }, 0);
        let guard = state();
        let st = guard.as_ref().unwrap();
        assert_eq!(st.counted, (2 * PAGE) as u64);
        assert_eq!(st.small.len(), 2);
        assert!(st.small.values().all(|s| s.used == 0x0fff));
        assert_eq!(REUSED_MAPS.load(Relaxed), 2);
        assert_eq!(REUSED_PAIRS.load(Relaxed), 2);
        assert_eq!(BREACHES.load(Relaxed), 0);
    }

    #[test]
    fn a_small_header_does_not_split_the_only_large_hole() {
        let mut st = State::new(0x100000, 8);
        // Seven free at 0 and four at 8. No exact hole for three.
        assert_eq!(choose_slot(0xf080, 3, false), Some(0));
        assert_eq!(choose_slot(0xf080, 3, true), Some(8));
        // Four free slots at 0, two at 8. Both requests fit without
        // committing a new page only if the header takes the latter.
        for gpu in [false, true] {
            let used = 0xfcf0;
            st.set_small(1, Small { gpu, used });
            assert_eq!(fit_slot(used, 2), Some(8));
            assert!(st.fits_charged(2 * usize::from(!gpu), 2 * usize::from(gpu),
                |i| [2, 4][i] * SLOT as u64));
            assert_eq!(st.small[&1].used, used);
        }
    }

    #[test]
    fn charged_pair_follows_actual_best_fit_without_mutating_either_class() {
        let mut st = State::new(0x100000, 8);
        for gpu in [false, true] {
            for used in [0xff01, 0xffff, 0x0001, 0x0f0f, 0x1111, 0xaaaa, 0xf0f1] {
                for next in [0xffff, 0x00ff, 0xf0f1] {
                    st.set_small(3, Small { gpu, used: next });
                    st.set_small(1, Small { gpu, used });
                    for n in 1..=15 {
                        let mut pages = [used, next];
                        let pick = [(0usize, 1u32, longest_free(used)), (1usize, 3u32, longest_free(next))]
                            .into_iter()
                            .filter(|&(_, _, run)| run >= n as usize)
                            .min_by_key(|&(_, p, run)| (run, p));
                        let first = pick.map(|(i, p, _)| {
                            let slot = fit_slot(pages[i], n).unwrap();
                            pages[i] |= (((1u32 << n) - 1) as u16) << slot;
                            p
                        });
                        assert_eq!(st.existing_page(n, gpu), first);
                        assert_eq!(st.has_run(n, gpu), first.is_some());
                        for m in 1..=15 {
                            let want = first.is_some() && pages.iter().any(|&v| first_fit(v, m).is_some());
                            let size = |i: usize| u64::from([n, m][i]) * SLOT as u64;
                            assert_eq!(st.fits_charged(2 * usize::from(!gpu), 2 * usize::from(gpu), size), want);
                        }
                    }
                }
            }
            assert!(!st.fits_charged(2, 1, |_| SLOT as u64));
        }
    }

    #[test]
    fn test41_best_fit_small_pages_reduce_fragmentation_and_fast_reject_matches() {
        // Compare lowest-page-first vs best-fit-run on mixed 1..12-slot churn at
        // ~90% small-page occupancy (simulating the 2600 MiB pressure limit).
        fn simulate(best_fit: bool) -> (usize, usize) {
            let mut st = State::new(0x100000, 128);
            for p in 0..16u32 {
                st.set_small(p, Small { gpu: true, used: 0x0001 }); // 15 free slots each = 240 slots
            }
            let mut live: Vec<(u32, u32, u32)> = Vec::new();
            let mut seed = 0x51a7_9e37u32;
            let mut no_runs = 0usize;
            let mut admitted = 0usize;
            for step in 0..8000 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if live.len() > 55 && (step & 1) == 0 {
                    let idx = (seed as usize) % live.len();
                    let (page, slot, n) = live.swap_remove(idx);
                    let mut s = st.small[&page];
                    s.used &= !((((1u32 << n) - 1) as u16) << slot);
                    st.set_small(page, s);
                } else {
                    // Mix of 1-2 slot headers and 4-12 slot small textures/chunks.
                    let n = match (seed >> 24) % 10 {
                        0..=5 => 1 + ((seed >> 16) % 2),
                        6..=8 => 4 + ((seed >> 16) % 4),
                        _ => 8 + ((seed >> 16) % 5),
                    };
                    let page = if best_fit {
                        st.existing_page(n, true)
                    } else {
                        st.runs[1][n as usize..].iter().filter_map(|set| set.first().copied()).min()
                    };
                    if let Some(page) = page {
                        let mut s = st.small[&page];
                        let slot = first_fit(s.used, n).unwrap();
                        s.used |= (((1u32 << n) - 1) as u16) << slot;
                        st.set_small(page, s);
                        live.push((page, slot, n));
                        admitted += 1;
                    } else {
                        no_runs += 1;
                    }
                }
            }
            (admitted, no_runs)
        }
        let (admit_low, fail_low) = simulate(false);
        let (admit_best, fail_best) = simulate(true);
        assert!(
            fail_best < fail_low && admit_best > admit_low,
            "best-fit should beat lowest-page-first under pressure: low=({admit_low},{fail_low}) best=({admit_best},{fail_best})"
        );

        // Verify lock-free `populated_fits` never falsely rejects when `fits_charged` accepts.
        let mut st = State::new(0x100000, 16);
        st.set_small(1, Small { gpu: false, used: 0x0fff }); // 4 free CPU slots
        st.set_small(2, Small { gpu: true, used: 0xf0ff });  // 4 free GPU slots
        let saved = [POPULATED[0].load(Relaxed), POPULATED[1].load(Relaxed)];
        sync_populated(&st);
        for (v, p) in [(1, 0), (0, 1), (1, 1), (2, 0), (0, 2)] {
            for s0 in [0, 4096, 16384, 20480, 61440, 61441] {
                for s1 in [0, 4096, 16384, 20480] {
                    let size = |i: usize| if i == 0 { s0 } else { s1 };
                    let exact = st.fits_charged(v, p, size);
                    let fast = populated_fits(v, p, size);
                    if exact {
                        assert!(fast, "populated_fits falsely rejected v={v} p={p} s0={s0} s1={s1}");
                    }
                }
            }
        }
        POPULATED[0].store(saved[0], Relaxed);
        POPULATED[1].store(saved[1], Relaxed);
    }

    #[test]
    #[ignore = "synthetic A/B benchmark for best-fit fragmentation and lock-free OVER_RUN reject"]
    fn test41_bench_pager_best_fit_and_fast_reject() {
        let mut st_low = State::new(0x100000, 128);
        let mut st_best = State::new(0x100000, 128);
        for p in 0..16u32 {
            st_low.set_small(p, Small { gpu: true, used: 0x0001 });
            st_best.set_small(p, Small { gpu: true, used: 0x0001 });
        }
        let run_churn = |st: &mut State, best_fit: bool| -> (usize, usize) {
            let mut live: Vec<(u32, u32, u32)> = Vec::new();
            let mut seed = 0x51a7_9e37u32;
            let (mut admitted, mut no_runs) = (0usize, 0usize);
            for step in 0..8000 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if live.len() > 55 && (step & 1) == 0 {
                    let idx = (seed as usize) % live.len();
                    let (page, slot, n) = live.swap_remove(idx);
                    let mut s = st.small[&page];
                    s.used &= !((((1u32 << n) - 1) as u16) << slot);
                    st.set_small(page, s);
                } else {
                    let n = match (seed >> 24) % 10 {
                        0..=5 => 1 + ((seed >> 16) % 2),
                        6..=8 => 4 + ((seed >> 16) % 4),
                        _ => 8 + ((seed >> 16) % 5),
                    };
                    let page = if best_fit {
                        st.existing_page(n, true)
                    } else {
                        st.runs[1][n as usize..].iter().filter_map(|set| set.first().copied()).min()
                    };
                    if let Some(page) = page {
                        let mut s = st.small[&page];
                        let slot = first_fit(s.used, n).unwrap();
                        s.used |= (((1u32 << n) - 1) as u16) << slot;
                        st.set_small(page, s);
                        live.push((page, slot, n));
                        admitted += 1;
                    } else {
                        no_runs += 1;
                    }
                }
            }
            (admitted, no_runs)
        };
        let (a_low, f_low) = run_churn(&mut st_low, false);
        let (a_best, f_best) = run_churn(&mut st_best, true);
        println!("churn_ab: lowest_first=({a_low} admit, {f_low} no_run) best_fit=({a_best} admit, {f_best} no_run)");

        // Alternating 13-round A/B microbenchmark: STATE.try_lock + fits_charged vs lock-free populated_fits
        let lock = Mutex::new(st_best);
        let saved = [POPULATED[0].load(Relaxed), POPULATED[1].load(Relaxed)];
        POPULATED[0].store(0b1110, Relaxed); // max run 3
        POPULATED[1].store(0b1110, Relaxed);
        let iters = 2_000_000usize;
        let mut t_old = Vec::new();
        let mut t_new = Vec::new();
        let size = |_i: usize| 8 * SLOT as u64; // asks 8 slots -> OVER_RUN
        for r in 0..13 {
            let run_old = || {
                let t0 = Instant::now();
                let mut rej = 0usize;
                for _ in 0..iters {
                    let g = lock.try_lock().unwrap();
                    if !g.fits_charged(1, 0, size) { rej += 1; }
                }
                std::hint::black_box(rej);
                t0.elapsed().as_micros() as u64
            };
            let run_new = || {
                let t0 = Instant::now();
                let mut rej = 0usize;
                for _ in 0..iters {
                    if !populated_fits(1, 0, size) { rej += 1; }
                }
                std::hint::black_box(rej);
                t0.elapsed().as_micros() as u64
            };
            if r % 2 == 0 { t_old.push(run_old()); t_new.push(run_new()); }
            else { t_new.push(run_new()); t_old.push(run_old()); }
        }
        POPULATED[0].store(saved[0], Relaxed);
        POPULATED[1].store(saved[1], Relaxed);
        t_old.sort_unstable();
        t_new.sort_unstable();
        println!("fast_reject_ab (2M OVER_RUN retries): try_lock+fits={} us -> populated_fits={} us", t_old[6], t_new[6]);
    }

    #[test]
    fn two_small_chunks_need_distinct_space_on_charged_pages() {
        let mut st = State::new(0x100000, 8);
        let chunk = 4 * SLOT as u64;
        let fits = |st: &State| st.fits_charged(1, 1, |_| chunk);
        st.set_small(3, Small { gpu: false, used: 0x0fff });
        st.set_small(1, Small { gpu: false, used: 0x0fff });
        assert!(!fits(&st)); // CPU runs cannot serve GPU chunks.
        st.set_small(2, Small { gpu: true, used: 0x7777 });
        assert!(!fits(&st)); // Four isolated slots.
        st.set_small(2, Small { gpu: true, used: 0x0fff });
        assert!(fits(&st));
        assert_eq!(st.existing_page(4, false), Some(1));
        assert_eq!(st.existing_page(4, true), Some(2));
        assert!(!st.fits_charged(1, 1, |i| chunk + i as u64));
        assert!(st.fits_charged(2, 0, |_| chunk)); // Two separate CPU pages.
        assert!(!st.fits_charged(0, 2, |_| chunk));
        assert!(st.fits_charged(0, 1, |_| chunk));
        assert!(st.fits_charged(1, 0, |_| chunk));
        assert!(!st.fits_charged(0, 0, |_| chunk));
        for bad in [0, 61441, BIG, PAGE as u64, u64::MAX] {
            assert!(!st.fits_charged(1, 0, |_| bad));
        }
        assert_eq!(st.small[&1].used, 0x0fff); // The checks never consume slots.
    }

    /// An RTX 4060's run (7,188 MB budget, 7,956 MB card): more than a 6 GB
    /// card's 2,600 MB, not the 2,396 MB a third gave it.
    #[test]
    fn an_8_gb_card_streams_more_than_a_6_gb_one() {
        const MIB: u64 = 1 << 20;
        let rtx_4060 = auto_stream_budget(0, 7188 * MIB, 7956 * MIB);
        assert_eq!(rtx_4060, (7188 * MIB / 2) & !0xFFFF);
        assert!(rtx_4060 > SIX_GB_STREAM_BUDGET);
        assert_eq!(auto_stream_budget(0, 5152 * MIB, 5920 * MIB), SIX_GB_STREAM_BUDGET);
    }

    #[test]
    fn auto_stream_budget_only_lowers_small_cards_without_an_asked_budget() {
        const MIB: u64 = 1 << 20;
        // An asked-for budget always stands, whatever the card.
        assert_eq!(auto_stream_budget(2000 * MIB, 8 << 30, 8 << 30), 2000 * MIB);
        assert_eq!(auto_stream_budget(2000 * MIB, 16 << 30, 16 << 30), 2000 * MIB);
        // No ask, a card above 6 GB and under 10 GiB: half the smaller of
        // process budget and the adapter's physical memory, never less than a
        // 6 GB card's budget.
        assert_eq!(auto_stream_budget(0, 8 << 30, 8 << 30), 4 << 30);
        assert_eq!(auto_stream_budget(0, 6 << 30, 8 << 30), 3 << 30);
        assert_eq!(auto_stream_budget(0, 4 << 30, 8 << 30), SIX_GB_STREAM_BUDGET);
        // Below a 6 GB card (4 GB): a third.
        assert_eq!(auto_stream_budget(0, 4 << 30, 4 << 30), ((4u64 << 30) / 3) & !0xFFFF);
        // A larger adapter whose process budget currently sits below the
        // gate (pressure, or a low --card-budget) is not a small card.
        assert_eq!(auto_stream_budget(0, 8 << 30, 16 << 30), 0);
        assert_eq!(auto_stream_budget(0, 4 << 30, 16 << 30), 0);
        // At and above the physical gate, and with either figure unknown,
        // nothing is asked for.
        assert_eq!(auto_stream_budget(0, 10 << 30, 10 << 30), 0);
        assert_eq!(auto_stream_budget(0, 16 << 30, 16 << 30), 0);
        assert_eq!(auto_stream_budget(0, 0, 0), 0);
        assert_eq!(auto_stream_budget(0, 8 << 30, 0), 0);
        // A 6 GB card: the launcher's 6 GB preset, not a third.
        assert_eq!(auto_stream_budget(0, 5152 * MIB, 5920 * MIB), 2600 * MIB);
        assert_eq!(auto_stream_budget(0, 4000 * MIB, 6144 * MIB), 2600 * MIB);
        assert_eq!(auto_stream_budget(0, 5152 * MIB, 6656 * MIB), 2600 * MIB);
        assert_eq!(auto_stream_budget(1800 * MIB, 5152 * MIB, 5920 * MIB), 1800 * MIB, "an ask still stands");
        // A 4 GB card keeps a third.
        assert_eq!(auto_stream_budget(0, 4 << 30, 4 << 30), ((4u64 << 30) / 3) & !0xFFFF);
        // Just above a 6 GB card: half, as an 8 GB one.
        assert_eq!(auto_stream_budget(0, 6656 * MIB, 6657 * MIB), ((6656 * MIB) / 2) & !0xFFFF);
    }

    fn refused(budget: u64, budget_bytes: u64, room: u64, room_bytes: u64) -> Refused {
        Refused { budget, budget_bytes, room, room_bytes }
    }

    #[test]
    fn settling_resting_entries_reuses_capacity_while_reads_remain_in_flight() {
        let mut resting = Vec::with_capacity(8);
        resting.extend([(1u32, 0usize, 1u32), (2, 0, 1), (3, 0, 1), (4, 0, 1)]);
        let capacity = resting.capacity();
        let mut released = [0u32; 2];
        let mut released_count = 0;

        settle_resting(
            &mut resting,
            |page, _| page % 2 == 0,
            |page, _, _| {
                released[released_count] = page;
                released_count += 1;
            },
        );

        released.sort_unstable();
        assert_eq!(released, [1, 3]);
        assert_eq!(resting.len(), 2);
        assert!(resting.iter().all(|(page, _, _)| page % 2 == 0));
        assert_eq!(resting.capacity(), capacity);

        for _ in 0..32 {
            settle_resting(
                &mut resting,
                |_, _| true,
                |_, _, _| panic!("in-flight entries must remain"),
            );
            assert_eq!(resting.capacity(), capacity);
        }
    }

    #[test]
    fn refusals_quiet_until_a_hand_out_is_refused() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert_eq!(r.note(t0, Refused::default()), None);
        assert_eq!(r.note(t0 + Duration::from_secs(600), Refused::default()), None);
    }

    #[test]
    fn first_refusal_said_at_once_then_at_most_once_a_period() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert_eq!(
            r.note(t0, refused(3, 3 << 20, 1, 64 << 10)),
            Some((refused(3, 3 << 20, 1, 64 << 10), None))
        );
        // Within the period: counted and summed, not said.
        assert_eq!(
            r.note(t0 + Duration::from_secs(1), refused(5, 5 << 20, 0, 0)),
            None
        );
        assert_eq!(
            r.note(
                t0 + REFUSALS_EVERY - Duration::from_millis(1),
                refused(2, 8 << 10, 4, 4 << 20)
            ),
            None
        );
        // At the period: the sums since the last line, per reason, and the time since it.
        assert_eq!(
            r.note(t0 + REFUSALS_EVERY, Refused::default()),
            Some((refused(7, (5 << 20) + (8 << 10), 4, 4 << 20), Some(REFUSALS_EVERY)))
        );
        // Counts and bytes start again from zero.
        assert_eq!(r.note(t0 + 3 * REFUSALS_EVERY, Refused::default()), None);
        assert_eq!(
            r.note(t0 + 3 * REFUSALS_EVERY, refused(0, 0, 2, 128 << 10)),
            Some((refused(0, 0, 2, 128 << 10), Some(2 * REFUSALS_EVERY)))
        );
    }

    #[test]
    fn refusals_line_says_the_bytes_refused_per_reason() {
        let line = refusals_line(
            refused(12, 48 << 20, 3, 1_258_291),
            Some(REFUSALS_EVERY),
            1998 << 20,
            2000 << 20,
            budget_from(BUDGET_AUTO),
        );
        assert_eq!(
            line,
            "streamed memory: 12 refusals of 48.0 MB in all for the title's budget and 3 of 1.2 MB \
             for room in the arena in the last 60 s (in use 1998.0 MB of a 2000.0 MB budget, \
             automatic for this card's memory); while refused, the title may show lower-detail or \
             missing streamed models and textures"
        );
        let first = refusals_line(
            refused(1, 64 << 10, 0, 0),
            None,
            0,
            0,
            budget_from(BUDGET_TITLES),
        );
        assert!(first.contains(
            "1 refusal of 0.1 MB in all for the title's budget and 0 of 0.0 MB for room in the \
             arena since the start (in use 0.0 MB of a 0.0 MB budget, the title's own)"
        ));
        assert_eq!(budget_from(BUDGET_ASKED), "asked for at launch");
    }

    #[test]
    fn the_lock_is_taken_only_with_refusals_new_or_held() {
        assert!(!must_note(Refused::default(), false));
        assert!(must_note(Refused::default(), true));
        assert!(must_note(refused(0, 0, 1, 0), false));
        // Bytes swapped in the report after their count still go in.
        assert!(must_note(refused(0, 64 << 10, 0, 0), false));
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert!(!r.held());
        assert!(r.note(t0, refused(1, 1, 0, 0)).is_some());
        assert!(!r.held());
        assert_eq!(r.note(t0, refused(0, 0, 1, 1)), None);
        assert!(r.held());
        assert!(r.note(t0 + REFUSALS_EVERY, Refused::default()).is_some());
        assert!(!r.held());
    }

    #[test]
    fn refusal_sums_saturate() {
        let mut r = Refusals::new();
        let t0 = Instant::now();
        assert!(r.note(t0, refused(1, 1, 0, 0)).is_some());
        assert_eq!(r.note(t0, refused(1, u64::MAX, 0, 0)), None);
        assert_eq!(
            r.note(t0 + REFUSALS_EVERY, Refused::default()),
            Some((refused(1, u64::MAX, 0, 0), Some(REFUSALS_EVERY)))
        );
    }

    const MIB: u64 = 1 << 20;

    #[test]
    fn a_loan_fits_the_hand_out_and_a_step_up_to_the_ceiling() {
        // The pool full at its budget: a hand-out of 4 MB raises it by what
        // it needs and the step.
        assert_eq!(loan(2600 * MIB, 4 * MIB, 2600 * MIB, 3977 * MIB), Some(2668 * MIB));
        // Near the ceiling: up to it and no further; past it, refused.
        assert_eq!(loan(3950 * MIB, 4 * MIB, 3950 * MIB, 3977 * MIB), Some(3977 * MIB));
        assert_eq!(loan(3975 * MIB, 4 * MIB, 3975 * MIB, 3977 * MIB), None);
        // Never under the budget, never over a ceiling a new look lowered.
        assert_eq!(loan(2000 * MIB, 4 * MIB, 3000 * MIB, 3977 * MIB), Some(3000 * MIB));
        assert_eq!(loan(2000 * MIB, 64 * MIB, 2164 * MIB, 2100 * MIB), Some(2100 * MIB));
        assert_eq!(loan(2000 * MIB, 200 * MIB, 2164 * MIB, 2100 * MIB), None);
        // An estimate that overflows is refused.
        assert_eq!(loan(u64::MAX, 1, 0, u64::MAX), None);
        // The ceiling is taken down to 64 KiB first: never a budget rounded
        // under the hand-out.
        let k64 = 64 << 10;
        assert_eq!(loan(2000 * MIB + k64 / 2, k64, 2000 * MIB, 2000 * MIB + 7 * k64 / 4), None);
        assert_eq!(loan(2000 * MIB, k64, 2000 * MIB, 2000 * MIB + k64 + 1), Some(2000 * MIB + k64));
    }

    #[test]
    fn the_ceiling_is_the_use_and_the_cards_room_never_the_budget() {
        assert_eq!(loan_ceiling(1500 * MIB, 3977 * MIB, Some(500 * MIB)), 2000 * MIB);
        assert_eq!(loan_ceiling(2600 * MIB, 3977 * MIB, Some(700 * MIB)), 3300 * MIB);
        // At most the title's own budget; a use past it is kept.
        assert_eq!(loan_ceiling(3000 * MIB, 3977 * MIB, Some(2000 * MIB)), 3977 * MIB);
        assert_eq!(loan_ceiling(4000 * MIB, 3977 * MIB, Some(0)), 4000 * MIB);
        // A card at or over its target: the floor, one step past what is held
        // (never past the own budget); no figures: nothing past it.
        assert_eq!(loan_ceiling(1500 * MIB, 3977 * MIB, Some(0)), 1500 * MIB + LOAN_FLOOR);
        assert_eq!(loan_ceiling(2600 * MIB, 3977 * MIB, Some(40 * MIB)), 2600 * MIB + LOAN_FLOOR);
        assert_eq!(loan_ceiling(3950 * MIB, 3977 * MIB, Some(0)), 3977 * MIB);
        assert_eq!(loan_ceiling(1500 * MIB, 3977 * MIB, None), 1500 * MIB);
    }

    #[test]
    fn a_budget_lent_steps_back_with_the_use_and_never_under_it() {
        assert_eq!(repaid(3000 * MIB, 2600 * MIB, 2800 * MIB), 2800 * MIB);
        assert_eq!(repaid(3000 * MIB, 2600 * MIB, 2800 * MIB + 1), 2800 * MIB + 0x10000);
        assert_eq!(repaid(3000 * MIB, 2600 * MIB, 1800 * MIB), 2600 * MIB);
        // Never up.
        assert_eq!(repaid(2700 * MIB, 2600 * MIB, 2900 * MIB), 2700 * MIB);
    }

    /// The loan's statics are the process's: its tests run one at a time.
    static LOAN_SERIAL: Mutex<()> = Mutex::new(());

    /// [`LOAN_SERIAL`], for the tests of the loan's diagnostics (`pausewatch`).
    pub(super) fn serial() -> std::sync::MutexGuard<'static, ()> {
        LOAN_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A title of its own words (pool `used` of a budget lowered to
    /// `lowered` from 3977 MB, out of any pause, nothing lent, a look at the
    /// card with `room`), held by a lock that does nothing, and the pause
    /// byte to set.
    fn loan_title(used: u64, lowered: u64, room: Option<u64>) -> (Locked, &'static AtomicU8, std::sync::MutexGuard<'static, ()>) {
        extern "system" fn noop(_: usize) {}
        let serial = serial();
        let word = |v: u64| Box::leak(Box::new(AtomicU64::new(v))).as_ptr() as usize;
        let pause: &'static AtomicU8 = Box::leak(Box::new(AtomicU8::new(0)));
        let title: &'static Title = Box::leak(Box::new(Title {
            lock: 0,
            lock_fn: noop as *const () as usize,
            unlock_fn: noop as *const () as usize,
            used: word(used),
            budget: word(lowered),
            starved: Box::leak(Box::new(AtomicU8::new(0))).as_ptr() as usize,
            peak: word(0),
            categories: 0,
            category_used: 0,
            pause: pause.as_ptr() as usize,
            scenes: 0,
            clock_ms: 0,
        }));
        OWN.store(3977 * MIB, Relaxed);
        LOWERED.store(lowered, Relaxed);
        CEILING.store(0, Relaxed);
        LOANS.store(0, Relaxed);
        PAUSE_SAID.store(0, Relaxed);
        crate::cardmem::set_room(room);
        (Locked(title), pause, serial)
    }

    fn end_loan_test() {
        LOWERED.store(0, Relaxed);
        OWN.store(0, Relaxed);
        CEILING.store(0, Relaxed);
        PAUSE_SAID.store(0, Relaxed);
    }

    /// Test 41's hotel: the pool at its lowered 2,600 MB refused a 1.4 MB
    /// chunk for 371 frames. Only the streaming pause lends; the loan is
    /// repaid as the use falls after it.
    #[test]
    fn only_the_streaming_pause_lends_and_the_loan_is_repaid_after_it() {
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, Some(1024 * MIB));
        let chunk = 1408 << 10;
        // While the game runs the lowered budget refuses, as before.
        assert!(!t.lend(chunk));
        assert_eq!(t.budget(), 2600 * MIB);
        // Another kind of pause alone lends nothing.
        pause.store(1, Relaxed);
        assert!(!t.lend(chunk));
        // The streaming pause, alone or with the other, lends.
        pause.store(STREAMING_PAUSE | 1, Relaxed);
        assert!(t.lend(chunk));
        assert_eq!(t.budget(), (2600 * MIB + chunk + LOAN_STEP) & !0xFFFF);
        assert_eq!(CEILING.load(Relaxed), 3624 * MIB);
        assert_eq!(LOANS.load(Relaxed), 1);
        t.set_used(2600 * MIB + (chunk + 0xFFFF & !0xFFFF));
        // In the pause nothing is repaid.
        let lent = t.budget();
        t.settle();
        assert_eq!(t.budget(), lent);
        // Over: down to the use, then to the lowered budget as it falls.
        pause.store(0, Relaxed);
        t.settle();
        assert_eq!(CEILING.load(Relaxed), 0);
        assert_eq!(t.budget(), t.used());
        t.set_used(2500 * MIB);
        t.settle();
        assert_eq!(t.budget(), 2600 * MIB);
        end_loan_test();
    }

    /// Test 47's club: a map's blocks refused out of the pause are lent their
    /// room once refused for STUCK_FRAMES, within STUCK_ROOM past the lowered
    /// budget; the loan is repaid as the use falls.
    #[test]
    fn a_stuck_map_is_lent_its_room_and_repays_it() {
        let mut w = Waits::new();
        assert_eq!(w.refused(7, 100), 0);
        assert_eq!(w.refused(7, 119), 19);
        assert_eq!(w.refused(7, 120), 20);
        // Another map's retries beside it keep their own count.
        assert_eq!(w.refused(9, 121), 0);
        assert_eq!(w.refused(7, 121), 21);
        // Admitted, or not retried for a while: a new wait.
        w.admitted(7);
        assert_eq!(w.refused(7, 122), 0);
        assert_eq!(w.refused(7, 122 + STUCK_GAP + 1), 0);
        // Nine keys in eight places. Check before expiry can hide eviction.
        let mut full = Waits::new();
        for k in 10..19 {
            full.refused(k as WaitKey, 300 + k);
        }
        assert_eq!(full.refused(11, 319), 8);
        assert_eq!(full.refused(10, 319), 0);

        // Repeated passes in one frame must not evict any of the eight
        // current waits. The overflow key earns no credit while outside.
        let mut crowded = Waits::new();
        for frame in 0..=STUCK_FRAMES {
            for _ in 0..2 {
                for key in 1..=8 {
                    assert_eq!(crowded.refused(key, frame), frame);
                }
                assert_eq!(crowded.refused(9, frame), 0);
            }
        }
        crowded.admitted(1);
        assert_eq!(crowded.refused(9, STUCK_FRAMES), 0);
        assert_eq!(crowded.refused(9, STUCK_FRAMES + 1), 1);

        // The loan: what the map needs, in 64 KiB, within the room.
        let chunk = 5184 << 10;
        assert_eq!(stuck_loan(2600 * MIB, chunk, 2600 * MIB, 2600 * MIB, 3977 * MIB), Some(2600 * MIB + chunk));
        assert_eq!(stuck_loan(2600 * MIB, 100 << 10, 2600 * MIB, 2600 * MIB, 3977 * MIB), Some(2600 * MIB + (128 << 10)));
        assert_eq!(stuck_loan(2600 * MIB + STUCK_ROOM - MIB, chunk, 2600 * MIB, 2600 * MIB, 3977 * MIB), None);
        assert_eq!(stuck_loan(2600 * MIB, chunk, 2600 * MIB, 2600 * MIB, 2602 * MIB), None);

        // Through the title's words: refused until STUCK_FRAMES, then lent;
        // repaid to the use, then to the lowered budget.
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, Some(0));
        let map = 0x1234_5000usize;
        STUCK.lock().unwrap().admitted(stuck_key(map, chunk));
        assert!(!t.lend_stuck(map, chunk, 1000, &mut None));
        assert!(!t.lend_stuck(map, chunk, 1000 + STUCK_FRAMES - 1, &mut None));
        assert_eq!(t.budget(), 2600 * MIB);
        assert!(t.lend_stuck(map, chunk, 1000 + STUCK_FRAMES, &mut None));
        assert_eq!(t.budget(), 2600 * MIB + chunk);
        t.set_used(2600 * MIB + chunk);
        t.settle();
        assert_eq!(t.budget(), 2600 * MIB + chunk);
        t.set_used(2500 * MIB);
        t.settle();
        assert_eq!(t.budget(), 2600 * MIB);
        // In the streaming pause the pause's own loan decides.
        pause.store(STREAMING_PAUSE, Relaxed);
        assert!(!t.lend_stuck(map, chunk, 1100 + STUCK_FRAMES, &mut None));
        pause.store(0, Relaxed);
        STUCK.lock().unwrap().admitted(stuck_key(map, chunk));
        end_loan_test();
    }

    /// The card's room bounds the pool in the pause: no room, no loan; with
    /// no figures, nothing lent nor held.
    #[test]
    fn the_cards_room_bounds_the_loan() {
        // A card over its target (Test 41's 6 GB laptop, 1.4 MB chunk): the
        // floor lends the chunk, and the pause's growth stops a step past the use.
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, Some(0));
        pause.store(STREAMING_PAUSE, Relaxed);
        assert!(t.lend(1408 * 1024));
        assert_eq!(t.budget(), 2600 * MIB + LOAN_FLOOR);
        assert!(!t.lend(LOAN_FLOOR + 0x10000));
        drop((t, _serial));
        // No figures: nothing lent.
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, None);
        pause.store(STREAMING_PAUSE, Relaxed);
        assert!(!t.lend(4 * MIB));
        assert_eq!(t.budget(), 2600 * MIB);
        // Room for 200 MB: a 256 MB hand-out is refused, a 4 MB one lent up
        // to the ceiling and no further.
        drop((t, _serial));
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, Some(200 * MIB));
        pause.store(STREAMING_PAUSE, Relaxed);
        assert!(!t.lend(256 * MIB));
        assert!(t.lend(4 * MIB));
        assert_eq!(t.budget(), 2600 * MIB + 4 * MIB + LOAN_STEP);
        assert!(t.lend(150 * MIB));
        assert_eq!(t.budget(), 2800 * MIB);
        assert!(!t.lend(201 * MIB));
        // A budget not lowered never lends.
        drop((t, _serial));
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, Some(1024 * MIB));
        LOWERED.store(0, Relaxed);
        pause.store(STREAMING_PAUSE, Relaxed);
        assert!(!t.lend(4 * MIB));
        end_loan_test();
    }

    /// A map refused after its loan gives it back, never under the use.
    #[test]
    fn a_map_refused_after_its_loan_gives_the_loan_back() {
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, Some(1024 * MIB));
        pause.store(STREAMING_PAUSE, Relaxed);
        let before = t.loans();
        assert!(t.lend(16 * MIB));
        assert!(t.budget() > 2600 * MIB);
        t.unlend(before);
        assert_eq!(t.budget(), 2600 * MIB);
        assert_eq!(LOANS.load(Relaxed), 0);
        end_loan_test();
    }

    /// Test 42 CAL save-load crash: entering `STREAMING_PAUSE` with a freshly
    /// emptied pool (672 MB used of 2,600 MB) while the card is over target
    /// (`room = Some(0)`) must never slash the budget below `lowered` (2,600 MB),
    /// and must still lend `LOAN_FLOOR` if the same pause later reaches 2,600 MB.
    #[test]
    fn streaming_pause_never_lowers_budget_below_configured_floor() {
        let (t, pause, _serial) = loan_title(672 * MIB, 2600 * MIB, Some(0));
        pause.store(STREAMING_PAUSE, Relaxed);
        t.settle();
        assert_eq!(t.budget(), 2600 * MIB, "budget must not be slashed to used + LOAN_FLOOR (736 MB)");
        assert_eq!(CEILING.load(Relaxed), 0, "ceiling must not latch prematurely while below lowered");

        // As the save loads up to the lowered floor in the same pause, lending past
        // 2,600 MB still grants LOAN_FLOOR when needed.
        t.set_used(2600 * MIB);
        assert!(t.lend(1408 * 1024));
        assert_eq!(t.budget(), 2600 * MIB + LOAN_FLOOR);

        // If a later look sees less room while an active loan is held, settle clamps
        // down no further than `lowered` (or `used`).
        t.set_used(2500 * MIB);
        crate::cardmem::set_room(Some(0));
        t.settle();
        assert_eq!(t.budget(), 2600 * MIB);
        end_loan_test();
    }

    /// Lowering the pool lowers the large categories in its ratio and keeps
    /// the small ones the title set (Test #43).
    #[test]
    fn small_categories_keep_the_titles_budget() {
        const M: u64 = 1 << 20;
        let (own, asked) = (3977 * M, 2600 * M);
        let console = [1029 * M, 96 * M, 100 * M, 80 * M, 100 * M, 16 * M, 8 * M, 16 * M, M, 0];
        let lowered = console.map(|b| super::lowered_category(b, asked, own));
        // The large ones in the pool's ratio, on 64 KiB (Test #43's line).
        assert_eq!(lowered[0], 672 * M + 704 * 1024);
        assert_eq!(lowered[1] & 0xFFFF, 0);
        assert!(lowered[1] < 63 * M && lowered[1] > 62 * M);
        // The small ones as the title set them.
        assert_eq!(&lowered[5..], &console[5..]);
        let kept: u64 = (5..9).map(|i| lowered[i]).sum::<u64>();
        assert_eq!(kept, 41 * M);
        // No title budget known: nothing changes.
        assert_eq!(super::lowered_category(100 * M, asked, 0), 100 * M);
    }

    /// Category 4's unused budget goes to category 2, the total the same,
    /// never past the title's own for 2 (Tests 43-45).
    #[test]
    fn category_4s_unused_budget_goes_to_category_2() {
        const M: u64 = 1 << 20;
        let (own, asked) = (3977 * M, 2600 * M);
        let console = [1029 * M, 96 * M, 100 * M, 80 * M, 100 * M, 16 * M, 8 * M, 16 * M, M, 0];
        let lowered = console.map(|b| super::lowered_category(b, asked, own));
        let moved = super::rebalanced(lowered, console);
        assert_eq!(moved.iter().sum::<u64>(), lowered.iter().sum::<u64>());
        assert_eq!(moved[4], super::CATEGORY_4_KEEPS + (lowered[4] - super::CATEGORY_4_KEEPS) % (64 * 1024));
        assert!(moved[2] > 90 * M && moved[2] <= console[2], "{}", moved[2] / M);
        assert_eq!(moved[2] & 0xFFFF, 0);
        for i in [0, 1, 3, 5, 6, 7, 8, 9] {
            assert_eq!(moved[i], lowered[i]);
        }
        // A budget lowered so little that 2 would pass the title's own: 2 stops there.
        let near = console.map(|b| super::lowered_category(b, 3900 * M, own));
        let capped = super::rebalanced(near, console);
        assert!(capped[2] <= console[2]);
        assert_eq!(capped.iter().sum::<u64>(), near.iter().sum::<u64>());
        // Nothing lowered (the title's own budgets): nothing moves.
        assert_eq!(super::rebalanced(console, console), console);
        // Category 4 lowered under what it keeps: nothing moves.
        let deep = console.map(|b| super::lowered_category(b, 1000 * M, own));
        assert!(deep[4] <= super::CATEGORY_4_KEEPS);
        assert_eq!(super::rebalanced(deep, console), deep);
    }

    /// Test 42 had no loan line: the probe counts every loan decision by
    /// what it found and every change of the pause byte, without changing a
    /// decision (the budgets are those of the tests above).
    #[test]
    fn the_probe_counts_loan_decisions_and_pause_changes() {
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, Some(1024 * MIB));
        pausewatch::reset();
        let chunk = 1408 << 10;
        // Out of any pause, and in another kind of pause alone: no loan.
        assert!(!t.lend(chunk));
        pause.store(1, Relaxed);
        assert!(!t.lend(chunk));
        // The streaming pause lends, as before.
        pause.store(STREAMING_PAUSE | 1, Relaxed);
        assert!(t.lend(chunk));
        // What fits under the lent budget needs no loan; past the ceiling none.
        assert!(t.lend(0x10000));
        assert!(!t.lend(2048 * MIB));
        let w = pausewatch::window();
        assert_eq!(w.lends, [2, 0, 1, 1, 1], "off, blind, fits, lent, over the ceiling");
        assert_eq!((w.changes, w.now), (2, STREAMING_PAUSE | 1));
        drop((t, _serial));
        // With no figures of the card: blind.
        let (t, pause, _serial) = loan_title(2600 * MIB, 2600 * MIB, None);
        pausewatch::reset();
        pause.store(STREAMING_PAUSE, Relaxed);
        assert!(!t.lend(chunk));
        assert_eq!(pausewatch::window().lends, [0, 1, 0, 0, 0]);
        pausewatch::reset();
        end_loan_test();
    }

    /// A refusal for a new small page is counted by the pause byte at it.
    #[test]
    fn a_small_page_refused_is_classed_by_the_pause() {
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let page = PAGE as u64;
        let (t, pause, _serial) = loan_title(page, page, Some(1024 * MIB));
        LOWERED.store(0, Relaxed);
        pausewatch::reset();
        // SAFETY: a test-owned reservation of two pages, released below.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 2 * PAGE, MEM_RESERVE, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let mut st = State::new(base, 2);
        assert_eq!(st.slots(&t, 1, false, 0), None, "the budget is the use");
        pause.store(STREAMING_PAUSE, Relaxed);
        assert_eq!(st.slots(&t, 1, false, 0), None, "a budget not lowered lends nothing");
        pause.store(1, Relaxed);
        assert_eq!(st.slots(&t, 1, false, 0), None);
        assert_eq!(pausewatch::window().refused, [1, 1, 1]);
        drop(st);
        // SAFETY: the reservation made above; nothing of it is used now.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
        pausewatch::reset();
        end_loan_test();
    }

    /// larpcity/larp #6584: the estimate may fit the CPU's and the GPU's
    /// small chunks in one page, but each takes a page of its own. A new
    /// small page is charged with the map's uncharged blocks, so a budget
    /// not lowered is never passed and never lent.
    #[test]
    fn a_new_small_page_counts_the_maps_uncharged_blocks() {
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let page = PAGE as u64;
        let (t, _pause, _serial) = loan_title(0, 2 * page, Some(1024 * MIB));
        LOWERED.store(0, Relaxed);
        // SAFETY: a test-owned reservation of four pages, released below.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_RESERVE, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let mut st = State::new(base, 4);
        // A map of a 64 KiB block and one small chunk on each side: its
        // estimate is two pages (the budget), its real charge three.
        let cpu = st.slots(&t, 1, false, page).expect("block + CPU page fit in two pages");
        assert_eq!(t.used(), page);
        assert_eq!(st.slots(&t, 1, true, page), None, "block + a second page would pass the budget");
        assert_eq!(t.used(), page);
        assert_eq!(t.budget(), 2 * page, "a budget not lowered is not lent");
        // Without the block both pages fit.
        let gpu = st.slots(&t, 1, true, 0).expect("the GPU's page fits without the block");
        assert_eq!(t.used(), 2 * page);
        st.unslot(&t, gpu, 1, "test");
        st.unslot(&t, cpu, 1, "test");
        assert_eq!(t.used(), 0);
        drop(st);
        // SAFETY: the reservation made above; nothing of it is used now.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
        end_loan_test();
    }
}
