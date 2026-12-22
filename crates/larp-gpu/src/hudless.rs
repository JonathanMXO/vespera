//! The colour of a presented frame without the title's interface, for
//! frame generation's UI exclusion (DLSS-G's `DLSSG.HUDLess`, FSR's
//! `hudless`): where the interface is drawn into the texture the title
//! presents by one triangle of the interface composite, the texture as it
//! is before that draw is copied into one of our textures in front of it,
//! and the present after the list's submission tags the frame with the
//! copy. Mirrors `victory-gpu`'s `streamline.rs` hudless capture.
//!
//! A copy is recorded by [`before_target_draw`], called from
//! `crate::draw` before a draw into a single colour target with no
//! depth, while frame generation is on ([`wanted`]): the target is one
//! the title presents ([`SHOWN`]) and the draw is the title's interface
//! composite ([`INTERFACE_COMPOSITE`]; `triangle`: one triangle, one
//! instance). One copy a list ([`crate::host::HostList::hudless`]); a
//! list that recorded one has it taken at its submission
//! ([`submitted`], from `crate::host`), and the present of its target
//! ([`presented`], from `crate::dlssfg`) takes the first copy submitted
//! for it since the target's last present.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    ID3D12Resource,
};
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::pipeline::host::HostPipeline;

/// The title's interface composite where the interface is no plane of the
/// present: one triangle that blends the interface target over the
/// frame's colour, the frame's last draw into the texture it presents.
/// The hashes are the shaders' content hashes (`pipeline.rs` `Shader::hash`,
/// blake3's first 16 hex digits), as `victory-gpu` names the same draw.
pub(crate) const INTERFACE_COMPOSITE: [&str; 2] = ["0602c2384acbb3b2", "a78d088fa55aa495"];

/// Whether draws are looked at for the colour without the interface:
/// frame generation is on (`crate::dlssfg`), and the capture has not been
/// switched off with `LARP_FG_HUDLESS=0` (the escape hatch if the composite
/// detection ever misbehaves on a machine: frame generation then works
/// exactly as it did before this capture existed).
#[inline]
pub(crate) fn wanted() -> bool {
    static OFF: AtomicBool = AtomicBool::new(false);
    static CHECKED: AtomicBool = AtomicBool::new(false);
    if !CHECKED.load(Ordering::Relaxed) {
        let off = std::env::var("LARP_FG_HUDLESS")
            .is_ok_and(|v| matches!(v.trim(), "0" | "off" | "false" | "no"));
        OFF.store(off, Ordering::Relaxed);
        CHECKED.store(true, Ordering::Relaxed);
        if off {
            tracing::info!("hudless: LARP_FG_HUDLESS=0, interface capture off");
        }
    }
    !OFF.load(Ordering::Relaxed) && crate::dlssfg::generated_each() != 0
}

/// The host textures of the last presents (their addresses): the textures
/// the title presents (it has two, in turn).
static SHOWN: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static SHOWN_NEXT: AtomicU32 = AtomicU32::new(0);

/// A copy of a presented texture taken in front of the interface composite.
struct Copied {
    id: u64,
    list_id: u64,
    recorded: u64,
    submitted: u64,
    serial: u64,
    // Unlike a raw resource address, this identity cannot be reused
    // while the entry exists. It does not pin the target or GPU memory.
    target: std::sync::Weak<crate::resource::HostTexture>,
    texture: ID3D12Resource,
}

/// The copies recorded in lists not submitted yet, and those submitted and
/// not presented yet, in submission order.
// Select/reserve and pending/submitted handoff must both be atomic with
// respect to another list choosing its copy destination.
struct Copies {
    pending: Vec<Copied>,
    submitted: Vec<Copied>,
}

static COPIES: Mutex<Copies> = Mutex::new(Copies { pending: Vec::new(), submitted: Vec::new() });

// Kept by the recording list. An abandoned recording never reaches
// submitted(), so release its reservation when the list lets go of it.
struct Reservation(u64);

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut copies = lock(&COPIES);
        if let Some(i) = copies.pending.iter().position(|c| c.id == self.0) {
            copies.pending.swap_remove(i);
            HUD_COUNTS[HUD_ABANDONED].fetch_add(1, Ordering::Relaxed);
        }
    }
}
static HUD_NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// The textures the copies go to in turn (a present reads one while later
/// lists may already be recorded), with their size and format.
struct HudlessTextures {
    size: [u32; 2],
    format: i32,
    textures: [ID3D12Resource; 4],
}

static HUD_TEXTURES: Mutex<Option<HudlessTextures>> = Mutex::new(None);

// Since the last line about it (every ten seconds): copies recorded,
// presents tagged with one, presents with frame generation on that had
// none, composite draws, those after a copy in their list, draws of other
// pipelines into a presented texture, copies with no free texture.
static HUD_COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
const HUD_COPIES: usize = 0;
const HUD_TAGGED: usize = 1;
const HUD_MISSING: usize = 2;
const HUD_COMPOSITES: usize = 3;
const HUD_AGAIN: usize = 4;
const HUD_OTHERS: usize = 5;
const HUD_BUSY: usize = 6;
const HUD_ABANDONED: usize = 7;
const HUD_SEPARATE: usize = 8;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the card's time in the copy [`before_target_draw`] records goes
/// under (`crate::cardzones`): the draw behind it takes a mark of its own.
pub(crate) const CARD_COPY: &str =
    "layer: frame generation's copy of the colour without the interface";

/// Before a draw of `pipeline` into `target` alone (no depth), with frame
/// generation: if `target` is a texture the title presents and the draw is
/// the title's interface composite ([`INTERFACE_COMPOSITE`]; `triangle`:
/// one triangle, one instance), the target as it is now, the frame
/// without the interface, is copied into a texture of ours, recorded into
/// `list` in front of the draw; the present after the list's submission
/// takes it as the colour without the interface. One copy a list. Other
/// pipelines that draw into a presented texture are named in the log once
/// each with their shader hashes: the interface is in the copy if one of
/// them draws it before the composite, and the hashes say whether the
/// composite's are [`INTERFACE_COMPOSITE`]'s.
pub(crate) fn before_target_draw(list: &HostList, target: This, pipeline: &HostPipeline, triangle: bool) {
    let Some(host_texture) = crate::resource::host_copy(target) else { return };
    let texture = &host_texture.texture;
    let shown = texture.as_raw() as usize;
    if !SHOWN.iter().any(|s| s.load(Ordering::Relaxed) == shown) {
        return;
    }
    let composite =
        triangle && INTERFACE_COMPOSITE.iter().all(|hash| pipeline.stages.iter().any(|s| s.shader.hash == *hash));
    if !composite {
        HUD_COUNTS[HUD_OTHERS].fetch_add(1, Ordering::Relaxed);
        static SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        let key = std::ptr::from_ref(pipeline) as usize;
        let mut seen = lock(&SEEN);
        if !seen.contains(&key) && seen.len() < 24 {
            seen.push(key);
            let hashes: Vec<&str> = pipeline.stages.iter().map(|s| s.shader.hash.as_str()).collect();
            tracing::info!(
                pipeline = %pipeline.name,
                state = %pipeline.state,
                triangle,
                hashes = ?hashes,
                after_the_copy_in_its_list = list.hudless() != 0,
                "frame generation: this pipeline draws into the texture the title presents (the scene's \
                 composite does; an interface drawn here before the interface composite would be in the \
                 colour without the interface)"
            );
        }
        return;
    }
    HUD_COUNTS[HUD_COMPOSITES].fetch_add(1, Ordering::Relaxed);
    if list.hudless() != 0 {
        HUD_COUNTS[HUD_AGAIN].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let id = HUD_NEXT_ID.fetch_add(1, Ordering::Relaxed) + 1;
    // The target's host copy and the layout it is in at this point of the
    // list's recording: the copy's barriers bracket from and back to it.
    let Some(layout) = list.layout_now(&host_texture) else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "frame generation: the presented texture has more than one subresource; no colour without \
                 the interface is copied for it (said once)"
            );
        }
        return;
    };
    let Some((copy, reservation)) = hudless_texture(&host_texture, id, list.id()) else { return };
    crate::cardzones::own(list, CARD_COPY);
    // To a layout that holds the copy's read, the copy, back to the layout
    // the draw's own preparation finds it in.
    let [to, back] = crate::barriers::around(texture, crate::barriers::WHOLE, layout, crate::barriers::ACCESS_COPY_SOURCE);
    crate::barriers::record_textures(&list.list, std::slice::from_ref(&to));
    // SAFETY: an open list; the source is in a copy-source layout in it,
    // ours is a copy's destination; same size, one level, formats of one
    // family.
    unsafe { list.list.CopyResource(&copy, texture) };
    crate::barriers::record_textures(&list.list, std::slice::from_ref(&back));
    list.keep(&copy);
    HUD_COUNTS[HUD_COPIES].fetch_add(1, Ordering::Relaxed);
    static ONCE: AtomicBool = AtomicBool::new(false);
    if !ONCE.swap(true, Ordering::Relaxed) {
        // SAFETY: a live texture.
        let desc = unsafe { texture.GetDesc() };
        tracing::info!(
            width = desc.Width,
            height = desc.Height,
            format = desc.Format.0,
            pipeline = %pipeline.name,
            state = %pipeline.state,
            "frame generation: the colour without the interface is copied in front of the title's \
             interface composite (first time)"
        );
    }
    // The host copy outlives the title's release of its resource until the
    // list has run.
    list.hold(Box::new((host_texture, reservation)));
    list.mark_hudless(id);
}

/// One of the four textures the colour without the interface is copied to
/// (the first of them, from `id` on, that no pending or submitted copy
/// still names), made like `target` in the swap chain's format; `None` if
/// `target` is no plain 2D texture of a format that is shown, or all four
/// are in use.
fn hudless_texture(host: &std::sync::Arc<crate::resource::HostTexture>, id: u64, list_id: u64) -> Option<(ID3D12Resource, Reservation)> {
    let target = &host.texture;
    // SAFETY: a live texture.
    let desc = unsafe { target.GetDesc() };
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.SampleDesc.Count == 1;
    let format = crate::host::swap_format(desc.Format).filter(|_| plain);
    let Some(format) = format else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                format = desc.Format.0,
                levels = desc.MipLevels,
                samples = desc.SampleDesc.Count,
                "frame generation: the presented texture cannot be copied for the colour without the \
                 interface; none is tagged (said once)"
            );
        }
        return None;
    };
    let size = [desc.Width as u32, desc.Height];
    let mut slot = lock(&HUD_TEXTURES);
    if slot.as_ref().is_none_or(|t| t.size != size || t.format != format.0) {
        let mut ours = desc;
        ours.Format = format;
        ours.Flags = D3D12_RESOURCE_FLAG_NONE;
        ours.Alignment = 0;
        let textures = (0..4)
            .map(|_| crate::dlssfg::texture(&ours, D3D12_RESOURCE_STATE_COPY_DEST))
            .collect::<Option<Vec<_>>>()?;
        let textures: [ID3D12Resource; 4] = textures.try_into().ok()?;
        *slot = Some(HudlessTextures { size, format: format.0, textures });
    }
    let textures = &slot.as_ref()?.textures;
    // A texture a copy still to be presented names is not written over.
    let mut copies = lock(&COPIES);
    // A destroyed target will never present its copy. Do not let stale
    // submissions occupy every destination in this ring.
    copies.submitted.retain(|c| c.target.strong_count() != 0);
    for i in 0..4 {
        let texture = &textures[(id as usize + i) % 4];
        if copies.pending.iter().chain(&copies.submitted).any(|c| c.texture.as_raw() == texture.as_raw()) {
            continue;
        }
        copies.pending.push(Copied {
            id, target: std::sync::Arc::downgrade(host), texture: texture.clone(), list_id,
            recorded: crate::frame::current(), submitted: 0, serial: 0,
        });
        return Some((texture.clone(), Reservation(id)));
    }
    HUD_COUNTS[HUD_BUSY].fetch_add(1, Ordering::Relaxed);
    None
}

// Recording IDs may arrive out of order. Only submission order delimits
// which HUD copies can belong to an already started presentation.
static SUBMIT_SERIAL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn submitted_through() -> u64 {
    SUBMIT_SERIAL.load(Ordering::Acquire)
}

/// A host list that recorded copy `id` of the colour without the interface
/// is submitted (in submission order, before the present that follows it).
pub(crate) fn submitted(id: u64) {
    if id == 0 {
        return;
    }
    let mut copies = lock(&COPIES);
    if let Some(i) = copies.pending.iter().position(|c| c.id == id) {
        let mut copied = copies.pending.swap_remove(i);
        copied.submitted = crate::frame::current();
        copied.serial = SUBMIT_SERIAL.fetch_add(1, Ordering::Release) + 1;
        let submitted = &mut copies.submitted;
        if submitted.len() >= 8 {
            submitted.remove(0);
        }
        submitted.push(copied);
    }
}

/// No correspondence can be established across a missed present. Keep
/// reservations for recordings that have not been submitted yet.
pub(crate) fn missed_present(until: u64) {
    let mut copies = lock(&COPIES);
    let count = copies.submitted.partition_point(|c| c.serial <= until);
    let stale: Vec<_> = copies.submitted.drain(..count).collect();
    drop(copies);
    drop(stale);
}

/// At a present of host texture `shown`: it is one the title presents
/// ([`SHOWN`]), and the first copy of it submitted since its last present,
/// if any, is the frame's colour without the interface. Called for every
/// present, frame generation or not: a copy is never left for a later
/// frame's present to take.
/// The copy id, recording list and CPU tokens at recording and submission
/// travel with the selected texture. No resource addresses in diagnostics.
pub(crate) fn presented(shown: &crate::resource::HostTexture, separate: bool, until: u64) -> Option<(ID3D12Resource, [u64; 4])> {
    let shown_addr = shown.texture.as_raw() as usize;
    if !SHOWN.iter().any(|s| s.load(Ordering::Relaxed) == shown_addr) {
        SHOWN[SHOWN_NEXT.fetch_add(1, Ordering::Relaxed) as usize % SHOWN.len()].store(shown_addr, Ordering::Relaxed);
    }
    let mut copies = lock(&COPIES);
    let submitted = &mut copies.submitted;
    let same = |c: &Copied| c.serial <= until && std::ptr::eq(c.target.as_ptr(), shown);
    let first = submitted.iter().position(same).map(|i| submitted.remove(i));
    submitted.retain(|c| !same(c) && c.target.strong_count() != 0);
    drop(copies);
    if separate && wanted() {
        // This route blends the extra planes after FG. No optional
        // pre-composite copy is handed to the generator.
        HUD_COUNTS[HUD_SEPARATE].fetch_add(1, Ordering::Relaxed);
    } else if first.is_some() {
        HUD_COUNTS[HUD_TAGGED].fetch_add(1, Ordering::Relaxed);
    } else if wanted() {
        HUD_COUNTS[HUD_MISSING].fetch_add(1, Ordering::Relaxed);
    }
    // Every ten seconds: where the copies stand.
    static REPORT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut report = lock(&REPORT);
    let now = std::time::Instant::now();
    if report.is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(10)) {
        *report = Some(now);
        drop(report);
        let take = |n: usize| HUD_COUNTS[n].swap(0, Ordering::Relaxed);
        let (copies, tagged, missing) = (take(HUD_COPIES), take(HUD_TAGGED), take(HUD_MISSING));
        let (composites, again, others) = (take(HUD_COMPOSITES), take(HUD_AGAIN), take(HUD_OTHERS));
        let (busy, abandoned) = (take(HUD_BUSY), take(HUD_ABANDONED));
        let separate_planes = take(HUD_SEPARATE);
        if crate::cardzones::times() && copies | missing | busy | abandoned | tagged | separate_planes != 0 {
            tracing::info!(frame = crate::frame::current(), route = "local", copies, tagged, missing,
                composites, again, others, busy, abandoned, separate_planes, "fg hudless sample");
        } else {
            tracing::debug!(copies, tagged, missing, composites, again, others, busy, abandoned, separate_planes,
                "frame generation: hudless copies, last ten seconds");
        }
    }
    first.map(|c| (c.texture, [c.id, c.list_id, c.recorded, c.submitted]))
}
