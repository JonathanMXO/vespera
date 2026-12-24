//! Kept textures parked in the PC's memory (module comment of `crate::mips`,
//! "Kept textures"): where the card's budget drops a kept texture, its
//! levels are copied on the card into a buffer in the PC's memory, and a
//! change that asks its name again ([`Ram::take`]) gets a new texture
//! copied from there: no storage read, no decompression, no detiling, no
//! upload.
//!
//! Test #46 (a 6 GB card 1.0-1.3 GB over its budget): 140 GB of the run's
//! 321 GB of storage reads were kept textures dropped and asked for again,
//! 74-90 % of them within 10 s at the peaks, and the storage queue stood
//! 1-2.5 s behind at the yacht's late cutscene. A name's bytes never change
//! (the name is the file, the texinfo and the first level), so a parked
//! copy is good for the whole run.
//!
//! **The ring.** Slabs of [`SLAB`] bytes, committed buffers in the PC's
//! memory that the card reads and writes (custom heap, pool L0, write-back:
//! `crate::sysmem_probe` copies a texture there and back on the card bit
//! for bit), made as they are needed up to the ceiling ([`ceiling`]) while
//! the PC keeps [`KEEP_FREE`] of its memory free, and given back one by one
//! while it has less than [`GIVE_BACK`] ([`Ram::ease`]). Parks are written one
//! after another; entering a slab again forgets every texture parked in
//! it, the oldest first. A texture larger than a slab is not parked.
//!
//! **Order.** A park is an op of the mip queue ([`super::Op::Park`]) behind
//! the ops that wrote the texture, recorded after the drain's other copies
//! (`Host::mips_send`); its submission's number is kept with the entry,
//! and the entry is given out only once that submission has finished
//! (`crate::host::finished`), so a park and a restore of one place are
//! never in one list. A restore is an upload op
//! ([`super::Op::Upload`]) from the slab into the change's new texture,
//! queued where the change is opened, ahead of its exchange. A slab
//! entered again is written only by parks recorded after the restores of
//! the drain that holds them, behind a barrier on the same queue.
//!
//! **Bounds.** A frame parks at most [`PARK_BYTES_A_FRAME`] and
//! [`PARK_COPIES_A_FRAME`] subresources (each a copy recorded on the
//! submitting thread); what is dropped past them is lost as before.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use crate::texevents::Hosted;

use super::Name;

/// A slab's bytes.
pub(super) const SLAB: u64 = 64 << 20;
/// The ring's ceiling with no `LARP_KEPT_RAM_MB`.
/// (1,024 to test 63.)
const DEFAULT_MB: u64 = 512;
/// The PC's memory left free: no slab is made past it. It was 3 GB: a 16 GB
/// PC with the title running never had that in test 63 (half the time 1.8 GB
/// or less), so no slab was made, 1.8 million textures were dropped and half
/// of them asked for again within a second. 1.5 GB was free at 71 % of the
/// looks then, but at 5 % of those of test 68, where the ring stood at one
/// slab or none for 86 % of the run.
const KEEP_FREE: u64 = 1 << 30;
/// Under this much free a slab goes back to the PC, one every
/// [`EASE_FRAMES`]. Far enough under [`KEEP_FREE`] that a slab given back is
/// not made again at once.
const GIVE_BACK: u64 = 640 << 20;
const _: () = assert!(GIVE_BACK + 4 * SLAB <= KEEP_FREE);
/// Frames between two looks at the PC's free memory for [`Ram::ease`]: about
/// a second.
const EASE_FRAMES: u64 = 20;
/// A park's place in a slab is on this.
const ALIGN: u64 = D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as u64;
/// What a frame parks at most: bytes, and subresource copies.
pub(super) const PARK_BYTES_A_FRAME: u64 = 32 << 20;
/// (96 copies to test 65: half of what was dropped there was past the frame's
/// bounds, 1.1 million textures. Those parked had some 140 KB each.)
pub(super) const PARK_COPIES_A_FRAME: usize = 256;

/// Whether `len` bytes in `subs` copies more fit a frame that parked `bytes`
/// in `copies`.
fn fits_frame(bytes: u64, copies: usize, len: u64, subs: usize) -> bool {
    bytes + len <= PARK_BYTES_A_FRAME && copies + subs <= PARK_COPIES_A_FRAME
}

#[test]
fn a_frame_parks_up_to_either_bound() {
    assert!(fits_frame(0, 96, 4096, 8), "past the bound to test 65");
    assert!(fits_frame(0, PARK_COPIES_A_FRAME - 1, 4096, 1));
    assert!(!fits_frame(0, PARK_COPIES_A_FRAME, 4096, 1));
    assert!(!fits_frame(0, PARK_COPIES_A_FRAME - 1, 4096, 2));
    assert!(fits_frame(PARK_BYTES_A_FRAME - 4096, 0, 4096, 1));
    assert!(!fits_frame(PARK_BYTES_A_FRAME - 4095, 0, 4096, 1));
}

/// The ceiling in bytes: `LARP_KEPT_RAM_MB` (`0` parks nothing), else
/// [`DEFAULT_MB`]; whole slabs.
pub(super) fn ceiling(value: Option<&str>) -> u64 {
    let mb = match value.map(str::trim) {
        Some(v) => v.parse::<u64>().unwrap_or(DEFAULT_MB),
        None => DEFAULT_MB,
    };
    (mb << 20) / SLAB * SLAB
}

/// The submission number starts at zero. Only the number changes after
/// placement. All offsets have already been adjusted for the slab.
pub(crate) struct ParkPlan {
    number: AtomicU64,
    pub(super) regions: Vec<super::Region>,
}

impl ParkPlan {
    pub(crate) fn store(&self, number: u64, order: std::sync::atomic::Ordering) {
        self.number.store(number, order);
    }
}

pub(crate) type Recorded = Arc<ParkPlan>;

#[test]
fn queued_restores_keep_the_same_regions_after_retirement() {
    let plan = Arc::new(ParkPlan {
        number: AtomicU64::new(0),
        regions: vec![(7, Default::default()), (1, Default::default())],
    });
    let park = super::Copies::Parked(plan.clone());
    let restore = super::Copies::Parked(plan.clone());
    assert_eq!(park.as_ptr(), restore.as_ptr());
    assert_eq!(plan.number.load(Relaxed), 0);
    plan.store(9, Relaxed);
    assert_eq!(plan.number.load(Relaxed), 9);
    drop(plan);
    drop(park);
    assert_eq!((&restore).into_iter().map(|p| p.0).collect::<Vec<_>>(), [7, 1]);
}

/// A parked texture.
struct Entry {
    slab: usize,
    /// The slab's turn when it was written ([`Slab::turn`]).
    turn: u64,
    key: [u32; 14],
    desc: D3D12_RESOURCE_DESC,
    bytes: u64,
    recorded: Recorded,
}

struct Slab {
    buffer: ID3D12Resource,
    /// Times it was entered: an entry of another turn is gone.
    turn: u64,
}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Slab {}
// SAFETY: as above.
unsafe impl Send for Entry {}

/// The ring (module comment). Under the handles' lock, in the store.
#[derive(Default)]
pub(super) struct Ram {
    ceiling: Option<u64>,
    slabs: Vec<Slab>,
    /// Where the next park is written: slab and offset.
    at: (usize, u64),
    entries: HashMap<Name, Entry>,
    /// What this frame parked: the frame, bytes, copies.
    frame: (u64, u64, usize),
    /// Negative result only. A burst of drops shares one failed memory
    /// check under the handles' lock. Always recheck before allocating.
    no_room_frame: Option<u64>,
    /// A slab could not be made: no more are tried.
    refused: bool,
    /// The frame from which [`Ram::ease`] looks again.
    ease_at: u64,
}

/// Counts for the window line ([`window`]).
static PARKED: AtomicU64 = AtomicU64::new(0);
static PARKED_KIB: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static RESTORED: AtomicU64 = AtomicU64::new(0);
static RESTORED_KIB: AtomicU64 = AtomicU64::new(0);
static FORGOTTEN: AtomicU64 = AtomicU64::new(0);
static NOT_YET: AtomicU64 = AtomicU64::new(0);
/// Parks given up for want of a slab: the PC had no more than [`KEEP_FREE`] free (Test 47, 16 GB
/// with the title running: none was ever made), and the PC's free memory, MB, when last looked.
static NO_ROOM: AtomicU64 = AtomicU64::new(0);
static PC_FREE_MB: AtomicU64 = AtomicU64::new(0);
static SLAB_BYTES: AtomicU64 = AtomicU64::new(0);
static GIVEN_BACK: AtomicU64 = AtomicU64::new(0);

/// The window's counts: parked, parked MB, skipped past the frame's bound,
/// restored, restored MB, forgotten (a slab entered again), asked before
/// the park's submission finished, the ring's MB, given up for want of a
/// slab, and the PC's free memory (MB) when a slab was last looked for.
pub(crate) fn window() -> [u64; 10] {
    [
        PARKED.swap(0, Relaxed),
        PARKED_KIB.swap(0, Relaxed) >> 10,
        SKIPPED.swap(0, Relaxed),
        RESTORED.swap(0, Relaxed),
        RESTORED_KIB.swap(0, Relaxed) >> 10,
        FORGOTTEN.swap(0, Relaxed),
        NOT_YET.swap(0, Relaxed),
        SLAB_BYTES.load(Relaxed) >> 20,
        NO_ROOM.swap(0, Relaxed),
        PC_FREE_MB.load(Relaxed),
    ]
}

/// Layout relative to the start of the park and the bytes it spans.
fn footprints(d: &D3D12_RESOURCE_DESC) -> Option<(Vec<(u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>, u64)> {
    let host = crate::host::host()?;
    let slices = if d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(d.DepthOrArraySize).max(1) };
    let n = u32::from(d.MipLevels).max(1) * slices;
    let mut f = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n as usize];
    let mut total = 0u64;
    // SAFETY: outputs for `n` subresources.
    unsafe { host.device.GetCopyableFootprints(d, 0, n, 0, Some(f.as_mut_ptr()), None, None, Some(&mut total)) };
    (total != u64::MAX && total > 0).then(|| (f.into_iter().enumerate().map(|(i, f)| (i as u32, f)).collect(), total))
}

/// Where the next park goes with `made` slabs left: where it did if that slab
/// is still there, else past the end of the last, so that a slab is made or
/// the first entered again.
fn after_giving_back(at: (usize, u64), made: usize) -> (usize, u64) {
    match made {
        0 => (0, 0),
        _ if at.0 < made => at,
        _ => (made - 1, SLAB),
    }
}

/// Whether two descriptions make the same texture.
fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (a.Dimension, a.Width, a.Height, a.DepthOrArraySize, a.MipLevels, a.Format, a.Layout)
        == (b.Dimension, b.Width, b.Height, b.DepthOrArraySize, b.MipLevels, b.Format, b.Layout)
}

/// Where a park of `len` bytes goes in a ring of `slabs` slabs (of which
/// `made` exist, at most `most`) written up to `at`: the slab and offset,
/// whether a slab must be made for it, and whether the slab is entered
/// again (its parks forgotten). None: it does not fit a slab.
pub(super) fn place(at: (usize, u64), made: usize, most: usize, len: u64) -> Option<((usize, u64), bool, bool)> {
    if len > SLAB || most == 0 {
        return None;
    }
    let (slab, offset) = at;
    if made > 0 && slab < made && offset.next_multiple_of(ALIGN) + len <= SLAB {
        return Some(((slab, offset.next_multiple_of(ALIGN)), false, false));
    }
    // The next slab: a new one while the ceiling allows, else the oldest.
    let next = if made == 0 { 0 } else { slab + 1 };
    if next < most && next >= made {
        return Some(((next, 0), true, false));
    }
    let next = if next >= made.min(most) { 0 } else { next };
    Some(((next, 0), false, true))
}

impl Ram {
    /// Once a frame: with the PC short of memory ([`GIVE_BACK`]) the last
    /// slab goes back to it, and what was parked there is forgotten. The
    /// caller retires the buffer, outside the handles' lock.
    #[must_use]
    pub(super) fn ease(&mut self, frame: u64) -> Option<ID3D12Resource> {
        if self.slabs.is_empty() || frame < self.ease_at {
            return None;
        }
        self.ease_at = frame + EASE_FRAMES;
        if !pc_free().is_some_and(|free| free < GIVE_BACK) {
            return None;
        }
        let slab = self.slabs.pop()?;
        self.forget_last();
        SLAB_BYTES.fetch_sub(SLAB, Relaxed);
        GIVEN_BACK.fetch_add(1, Relaxed);
        Some(slab.buffer)
    }

    /// The slab after the last is gone: its entries too, and the next park
    /// goes round the slabs left.
    fn forget_last(&mut self) {
        let made = self.slabs.len();
        let before = self.entries.len();
        self.entries.retain(|_, e| e.slab < made);
        FORGOTTEN.fetch_add((before - self.entries.len()) as u64, Relaxed);
        self.at = after_giving_back(self.at, made);
    }

    fn ceiling(&mut self) -> u64 {
        *self.ceiling.get_or_insert_with(|| {
            let c = ceiling(std::env::var("LARP_KEPT_RAM_MB").ok().as_deref());
            tracing::info!(
                ceiling_mb = c >> 20,
                slab_mb = SLAB >> 20,
                keep_free_mb = KEEP_FREE >> 20,
                give_back_mb = GIVE_BACK >> 20,
                "mip kept textures: dropped ones are parked in the PC's memory up to this (LARP_KEPT_RAM_MB, 0 parks nothing)"
            );
            c
        })
    }

    fn room_for_slab(&mut self, frame: u64) -> bool {
        if self.refused || self.no_room_frame == Some(frame) {
            return false;
        }
        if !pc_has_room() {
            self.no_room_frame = Some(frame);
            return false;
        }
        true
    }

    /// Recheck just before allocating. Only negative probes are cached.
    fn make_slab(&mut self, frame: u64) -> bool {
        if !self.room_for_slab(frame) {
            return false;
        }
        let Some(host) = crate::host::host() else { return false };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: SLAB,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain creation.
        let made = unsafe {
            host.device.CreateCommittedResource(
                &props,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut buffer,
            )
        };
        let Some(buffer) = made.ok().and(buffer) else {
            self.refused = true;
            tracing::warn!("mip kept textures: no buffer in the PC's memory for parked textures; no more are parked");
            return false;
        };
        crate::host::name(&buffer, || "parked mip textures".into());
        crate::made::at("parked mip textures", SLAB);
        SLAB_BYTES.fetch_add(SLAB, Relaxed);
        self.slabs.push(Slab { buffer, turn: 0 });
        true
    }

    /// `hosted`, the kept texture of `name` (description key `key`) the
    /// card's budget drops at `frame`: an op that parks it, if it is parked.
    pub(super) fn park(&mut self, name: Name, key: [u32; 14], hosted: &Arc<Hosted>, frame: u64) -> Option<super::Op> {
        let most = (self.ceiling() / SLAB) as usize;
        if most == 0 || hosted.made().is_none() || self.entries.contains_key(&name) {
            return None;
        }
        // With no slab to wrap into, reject before allocating footprint
        // arrays or querying D3D12. Existing slabs stay usable under pressure.
        if self.slabs.is_empty() && !self.room_for_slab(frame) {
            NO_ROOM.fetch_add(1, Relaxed);
            return None;
        }
        if self.frame.0 != frame {
            self.frame = (frame, 0, 0);
        }
        if self.frame.1 >= PARK_BYTES_A_FRAME || self.frame.2 >= PARK_COPIES_A_FRAME {
            SKIPPED.fetch_add(1, Relaxed);
            return None;
        }
        let (mut copies, len) = footprints(hosted.desc())?;
        let subs = copies.len();
        if !fits_frame(self.frame.1, self.frame.2, len, subs) {
            SKIPPED.fetch_add(1, Relaxed);
            return None;
        }
        let (mut at, new, mut again) = place(self.at, self.slabs.len(), most, len)?;
        if new && !self.make_slab(frame) {
            // No slab more: go round the ones there are.
            if self.slabs.is_empty() {
                NO_ROOM.fetch_add(1, Relaxed);
                return None;
            }
            (at, _, again) = place((self.slabs.len() - 1, SLAB), self.slabs.len(), self.slabs.len(), len)?;
        }
        if again {
            self.slabs[at.0].turn += 1;
            let turn = self.slabs[at.0].turn;
            let before = self.entries.len();
            self.entries.retain(|_, e| e.slab != at.0 || e.turn == turn);
            FORGOTTEN.fetch_add((before - self.entries.len()) as u64, Relaxed);
        }
        // place() returns an aligned base. Use the same layout we measured,
        // as for the uploads in mips.rs, without a second device query.
        for (_, footprint) in &mut copies {
            footprint.Offset += at.1;
        }
        self.record_placement(at, len, copies.len());
        let recorded = Arc::new(ParkPlan { number: AtomicU64::new(0), regions: copies });
        let buffer = self.slabs[at.0].buffer.clone();
        self.entries.insert(name, Entry {
            slab: at.0,
            turn: self.slabs[at.0].turn,
            key,
            desc: *hosted.desc(),
            bytes: len,
            recorded: recorded.clone(),
        });
        PARKED.fetch_add(1, Relaxed);
        PARKED_KIB.fetch_add(len >> 10, Relaxed);
        Some(super::Op::Park {
            from: hosted.clone(), buffer, copies: super::Copies::Parked(recorded.clone()), recorded,
        })
    }

    fn record_placement(&mut self, at: (usize, u64), len: u64, subs: usize) {
        // GetCopyableFootprints returns a byte count, not the end offset.
        // place() has already aligned the start and checked that this fits.
        self.at = (at.0, at.1 + len);
        self.frame.1 += len;
        self.frame.2 += subs;
    }

    /// The parked texture of `name` for a change whose texture `into` is
    /// new (description key `key`): an op that copies it there, if it is
    /// parked and its park's submission has finished.
    pub(super) fn take(&mut self, name: Name, key: &[u32; 14], into: &Arc<Hosted>) -> Option<super::Op> {
        let e = self.entries.get(&name)?;
        if e.key != *key || !same(&e.desc, into.desc()) || self.slabs[e.slab].turn != e.turn {
            return None;
        }
        let recorded = e.recorded.number.load(Relaxed);
        if recorded == 0 || crate::host::finished() < recorded {
            NOT_YET.fetch_add(1, Relaxed);
            return None;
        }
        RESTORED.fetch_add(1, Relaxed);
        RESTORED_KIB.fetch_add(e.bytes >> 10, Relaxed);
        Some(super::Op::Upload {
            into: into.clone(), buffer: self.slabs[e.slab].buffer.clone(),
            copies: super::Copies::Parked(e.recorded.clone()), from_slab: true,
        })
    }
}

/// Slabs given back to the PC since the last asking.
pub(crate) fn given_back() -> u64 {
    GIVEN_BACK.swap(0, Relaxed)
}

/// Whether the PC has more than [`KEEP_FREE`] and a slab of its memory free.
fn pc_has_room() -> bool {
    pc_free().is_some_and(|free| free >= KEEP_FREE + SLAB)
}

/// The PC's memory free now, where the system tells.
fn pc_free() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut s = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..unsafe { std::mem::zeroed() } };
    // SAFETY: a sized structure.
    let known = unsafe { GlobalMemoryStatusEx(&mut s) } != 0;
    if known {
        PC_FREE_MB.store(s.ullAvailPhys >> 20, Relaxed);
    }
    known.then_some(s.ullAvailPhys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ceiling_is_whole_slabs_and_zero_parks_nothing() {
        assert_eq!(ceiling(None), 512 << 20);
        assert_eq!(ceiling(Some("0")), 0);
        assert_eq!(ceiling(Some("100")), 64 << 20);
        assert_eq!(ceiling(Some(" 512 ")), 512 << 20);
        assert_eq!(ceiling(Some("x")), 512 << 20);
    }

    #[test]
    fn a_slab_given_back_leaves_the_next_park_in_the_ring() {
        let most = 8;
        // Written in a slab still there: goes on there.
        assert_eq!(after_giving_back((1, 700), 3), (1, 700));
        // It was the one given back: the next is made in its place, by its
        // own number, or with no room the first is entered again.
        let at = after_giving_back((3, 700), 3);
        assert_eq!(place(at, 3, most, 4096), Some(((3, 0), true, false)));
        assert_eq!(place(at, 3, 3, 4096), Some(((0, 0), false, true)));
        // None left: as at the start.
        assert_eq!(after_giving_back((0, 700), 0), (0, 0));
        assert_eq!(place((0, 0), 0, most, 4096), Some(((0, 0), true, false)));
    }

    #[test]
    fn parks_fill_a_slab_then_the_next_then_go_round() {
        const MB: u64 = 1 << 20;
        // The first park makes the first slab.
        assert_eq!(place((0, 0), 0, 2, MB), Some(((0, 0), true, false)));
        // In the slab, aligned.
        assert_eq!(place((0, 100), 1, 2, MB), Some(((0, 512), false, false)));
        // Past its end: a new slab while the ceiling allows.
        assert_eq!(place((0, SLAB - 10), 1, 2, MB), Some(((1, 0), true, false)));
        // At the ceiling: the oldest is entered again.
        assert_eq!(place((1, SLAB - 10), 2, 2, MB), Some(((0, 0), false, true)));
        // Going round, the next one after it.
        assert_eq!(place((0, SLAB - 10), 2, 2, MB), Some(((1, 0), false, true)));
        // Larger than a slab, or no ceiling: not parked.
        assert_eq!(place((0, 0), 1, 2, SLAB + 1), None);
        assert_eq!(place((0, 0), 0, 0, MB), None);
    }

    #[test]
    fn consecutive_parks_do_not_overwrite_a_live_texture() {
        let mut ram = Ram::default();
        // Equal BC7 textures used to put the third park on top of the second.
        // A shorter texture must not move the cursor backwards either.
        let tex = 64 << 10;
        for (len, start) in [(tex, 0), (tex, tex), (tex, 2 * tex), (17, 3 * tex), (tex, 3 * tex + ALIGN)] {
            let (at, new, again) = place(ram.at, 1, 1, len).unwrap();
            assert_eq!((at, new, again), ((0, start), false, false));
            ram.record_placement(at, len, 1);
        }
        assert_eq!(ram.frame, (0, 4 * tex + 17, 5));
    }

    #[test]
    fn a_ring_of_one_slab_goes_round_itself() {
        assert_eq!(place((0, SLAB - 1), 1, 1, 4096), Some(((0, 0), false, true)));
    }
}
