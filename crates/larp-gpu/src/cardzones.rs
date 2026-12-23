//! Where the card's time goes: as zones in the profiler (builds that are
//! its client, `larp_tracy::ON`), and in any build with
//! `LARP_CARD_TIMES` set as sums by what ran, printed with the frame
//! line ([`report`]). Nothing otherwise.
//!
//! A host list recorded while a profiler is connected, or with the sums
//! on, takes a timestamp
//! of the card's clock at its start ([`START`]) and wherever the work
//! recorded into it becomes another kind ([`mark`]): draws into another set of targets, dispatches of
//! another program, work of the layer's own, the title's next render
//! phase ([`title_records`]). Each of these places ends the host's render
//! pass anyway, or follows a call that did. The list's close takes the last
//! one and copies them all into a buffer of the list's that stays mapped.
//!
//! Nothing waits for them. When the list's flight lands
//! ([`landed`], the thread that lands flights) the values are there, and
//! each stretch between two of them goes to the profiler as a zone on the
//! row of the host queue that ran the list, inside a zone for the title's
//! phase where one was named.
//!
//! What a zone's length is: the time between two timestamps on one queue.
//! The card runs both queues at once, so a zone holds whatever the other
//! queue's work took from it.
//! A list holds at most [`limit`] marks; what it records past them is in
//! the last zone.
//!
//! The layer's own lists, those no title list is recorded into, take
//! timestamps the same way ([`layer`]): each is one kind of work under a
//! name of its own, its first timestamp at its start, the last at its
//! close ([`layer_close`]). They are the sends ahead of a submission's
//! lists on the graphics queue (uploads into texture objects, the texture
//! events' uploads, readback objects' bytes,
//! card copies brought up to date, copies between card copies), and among
//! its lists on its queue the title's waits recorded again, the state
//! preludes, the copies back behind the lists, the compare of card copies,
//! and the present's copy. Their marks are kept on the thread that
//! prepares the submission ([`LAYERS`]) and go with its flight
//! ([`layers_sent`]), whose landing lands them in the order the queues ran
//! them ([`layers_landed`]). The time between two lists' zones on a queue
//! is the card idle, or lists that take no timestamps: the copy queue's
//! (below), the relay's fetch of card copies' pieces, which is no flight's,
//! and every list of a submission that was waited for at once, which lands
//! nothing.
//!
//! Frame generation's lists are no flight's either: with the sums on they
//! keep their marks themselves ([`OwnerLanded`]), and their owner lands each
//! once its fence says the list has run, when it next looks: at the title's
//! next present, before the next list it records, where its pacer wakes,
//! and when frame generation goes off. That is later than the flights
//! around it land, so a list that ran right before a report is summed in
//! the next one, and its time is in the time between lists of the first as
//! well: at most the lists of one of the title's frames.
//!
//! The copy queue's lists take none. Its timestamps are a query heap of
//! their own kind, and under vkd3d-proton the copy queue is the card's
//! transfer-only queue family where it has one (`device.c`,
//! `VKD3D_QUEUE_FAMILY_TRANSFER`), while the runtime resets and reads a
//! timestamp heap with `vkCmdResetQueryPool` and
//! `vkCmdCopyQueryPoolResults` in the list's own command buffer
//! (`command.c`, `d3d12_command_list_EndQuery`, `_ResolveQueryData`),
//! commands Vulkan allows on graphics and compute queues only. With them
//! on the copy queue's lists the card stopped at the third frame on the
//! NVIDIA driver. What the copy queue costs the host queues is in the time
//! their submissions stand behind a wait for it ([`behind`]).
//!
//! The sums (`LARP_CARD_TIMES`, [`times`]): each stretch between two
//! timestamps is added to its mark's name when the list lands, by queue, and
//! the frame line is followed by the heaviest forty. In named phases
//! release timing groups contiguous draws and contiguous non-focus
//! dispatches separately. Unscoped and profiler marks retain the original
//! per-pipeline detail. Under vkd3d-proton a pipeline timestamp
//! does not end its render pass: a timestamp whose index the list has not
//! used yet is written inside the open pass, its reset moved to the list's
//! start (`d3d12_command_list_EndQuery`). A stretch runs to the
//! next mark, so it holds what the title recorded after the work it is
//! named for (clears, copies, barriers) and the layer's own work there.
//! With timings active, sparse internal pairs around three fixed-size
//! dispatches subdivide their stretches without changing mark ownership.
//! The layer's upscaler is the exception: a mark behind it
//! ([`AFTER_UPSCALER`]) ends its stretch where its work ends.
//! Marks a full list could not take are counted ([`FULL`]): their work is
//! in the stretch of the list's last mark. With the sums on, the time
//! between the end of one list and the start of the next on a queue goes
//! there too ([`BETWEEN`], [`between`]): what no timestamp accounts for.
//! It is told apart by how the next list came to the queue ([`sending`]):
//! between two lists of one submission, which the queue had together;
//! before a submission's first list, the part before the submission was
//! sent, where the queue had nothing to run, and the part after, where it
//! had the list and did not begin it, by the waits the queue was told to
//! make ahead of the submission ([`behind`]: for the copy queue's fence,
//! the other queue's, the relay's fetch), with how long the submission
//! had been sent when the list ahead of it ended: one sent long before
//! did not stand for work that was sent just ahead of it. What else stands where the queue
//! had the list: lists that take no timestamps, the host's own step from
//! one list to the next, and the read-back of the list before, which is
//! behind its last timestamp. That last is measured: one
//! close in [`PROBE_EVERY`] timestamps the normal read-back. Only that
//! last timestamp needs a second resolve. The report scales the first.

pub(crate) mod irradiance;
pub(crate) mod detail;

use crate::host::HostList;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_QUERY_HEAP_DESC,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12GraphicsCommandList, ID3D12QueryHeap,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// The mark at the start of a list ([`own`]): what the title records before
/// its first draw or dispatch there (clears, copies, barriers).
pub(crate) const START: &str = "list start, before a draw or dispatch";

/// The mark behind the layer's answer to the title's upscaler dispatch
/// ([`own`]; `crate::dlss`, `crate::fsr`): what the title records from
/// there to its next draw or dispatch (copies, clears, barriers), which
/// the stretches of the upscaler and of the layer's work with it would
/// hold otherwise.
pub(crate) const AFTER_UPSCALER: &str = "the title's work behind its upscaler dispatch";

/// Whether the card's time is summed by what ran (`LARP_CARD_TIMES`
/// set and not 0).
pub fn times() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_CARD_TIMES").is_ok_and(|value| !value.is_empty() && value != "0"))
}

/// Whether lists take timestamps at all in this run.
#[inline(always)]
fn on() -> bool {
    larp_tracy::ON || times()
}

// The release timing run can have thousands of different graphics PSOs
// in a single frame. Do not insert a GPU query at each switch within
// a named phase. Keep compute, layer work and unscoped lists distinct.
fn merge_phase_work(scoped: bool, timings: bool, profiler: bool) -> bool {
    scoped && timings && !profiler
}

const GROUP_CS: &str = "other dispatches in named phases";
const GROUP_GRAPHICS: &str = "graphics in named phases";

#[inline]
pub(crate) fn tracking_graphics() -> bool {
    !larp_tracy::ON && times() && SCOPE.get() == Some(MIX_PHASES[1])
}

pub(crate) fn phase_work(
    list: &HostList, p: &crate::pipeline::host::HostPipeline, compute: bool,
    targets: impl Fn() -> detail::Targets,
) -> bool {
    if !merge_phase_work(SCOPE.get().is_some(), times(), larp_tracy::ON) {
        return false;
    }
    if compute {
        if p.stages.first().is_none_or(|s| focus_hash(&s.shader.hash).is_some()) {
            return false;
        }
        mark(list, u64::MAX - 2, || Cow::Borrowed(GROUP_CS));
    } else if SCOPE.get() == Some(MIX_PHASES[1]) {
        let (colors, depth, topology, shape, target_key, slots) = targets();
        let pixel = std::cell::LazyCell::new(|| p.stages.iter().find(|s| s.shader.stage == "pixel"));
        mark_with(list, u64::MAX, || Cow::Borrowed(GROUP_GRAPHICS), || GraphicsHead {
            colors: colors.try_into().unwrap_or(u8::MAX), depth: depth.try_into().unwrap_or(u8::MAX),
            topology: topology.try_into().unwrap_or(u8::MAX), mesh: p.mesh,
            samples: p.samples.try_into().unwrap_or(u8::MAX), shape, slots, masks: p.timing_masks,
            pixel: (*pixel).and_then(|s| u64::from_str_radix(&s.shader.hash, 16).ok()),
        });
        // Interned shader identity. Never dereference or log these addresses.
        let shader = || (*pixel).map_or(0, |s| s.shader.hash.as_ptr() as u64);
        list.zones.graphics.bind(shader, target_key, p.pso.as_raw() as u64, p.timing_masks, p.mesh);
    } else {
        mark(list, u64::MAX, || Cow::Borrowed(GROUP_GRAPHICS));
    }
    match list.zones.sampling.load(Ordering::Relaxed) {
        0 => {}
        4 => { list.zones.suffix.fetch_add(1, Ordering::Relaxed); }
        _ => detail::bind(list, p, if compute { Default::default() } else { targets() }),
    }
    true
}

#[test]
fn only_release_draws_inside_a_known_phase_are_grouped() {
    assert!(merge_phase_work(true, true, false));
    assert!(!merge_phase_work(false, true, false));
    assert!(!merge_phase_work(true, true, true));
    assert!(!merge_phase_work(true, false, false));
}

/// Whether a draw is marked by its pipeline and not by its targets.
#[inline(always)]
pub(crate) fn draws_by_pipeline() -> bool {
    times()
}

/// Marks a list keeps: one timestamp each and one at the close. By
/// pipeline a list marks far more often than for the profiler's zones.
fn limit() -> usize {
    if times() { 4095 } else { 255 }
}

/// Marks not taken since the last report because their list was full.
static FULL: AtomicU64 = AtomicU64::new(0);

/// Frames presented since the last report: what the sums are divided by.
/// (The frame line's own count is of its last second only, and the line
/// and the report come every five.)
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// At each frame presented.
#[inline(always)]
pub(crate) fn frame() {
    if times() {
        FRAMES.fetch_add(1, Ordering::Relaxed);
    }
}

thread_local! {
    /// What the title is recording on this thread ([`title_records`]).
    static SCOPE: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Says what the title records on this thread from here on (`None`:
/// nothing named), and what was said before: the name of a zone around
/// the work recorded meanwhile. For a hook around a stretch of the
/// title's recording, which puts back what it got.
pub fn title_records(what: Option<&'static str>) -> Option<&'static str> {
    SCOPE.replace(what)
}

/// The timestamps of a list and where they are read.
struct Stamps {
    heap: ID3D12QueryHeap,
    /// One regular prefix including the optional read-back timestamp,
    /// then irradiance data and, on grouped title lists, detail cuts.
    back: ID3D12Resource,
    /// `back`, mapped for as long as it lives.
    at: *const u64,
    /// Regular capacity including close and read-back probe, excluding both tails.
    count: u32,
    irradiance: irradiance::Queries,
    // One opening bind per recording, never one allocation per mark.
    first67: Option<(usize, GraphicsHead)>,
    detail: detail::Sample,
}

/// A place in a list where its work became another kind.
struct Mark {
    scope: Option<&'static str>,
    name: Cow<'static, str>,
    activity: Activity,
}

// Reuse the storage of the CS counts for the graphics sample.
#[derive(Clone, Copy)]
enum Activity {
    Dispatch(Work),
    Graphics(GraphicsHead, Composition),
}

impl Mark {
    fn work(&self) -> Work {
        match self.activity {
            Activity::Dispatch(w) => w,
            Activity::Graphics(..) => Work::NONE,
        }
    }

    fn lost_boundary(&mut self) {
        if matches!(self.activity, Activity::Graphics(..)) {
            self.activity = Activity::Dispatch(Work::NONE);
        }
    }

    fn dispatch(&mut self, groups: Option<u64>) {
        // A full list can spill a dispatch into the last graphics mark.
        let mut work = self.work();
        work.add(groups);
        self.activity = Activity::Dispatch(work);
    }
}

/// Dispatches recorded in a stretch, or summed over stretches of one kind:
/// how many, how many of them were indirect, and the thread groups of the
/// direct ones (an indirect dispatch's are in a buffer the card reads).
#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Work {
    dispatches: u64,
    indirect: u64,
    groups: u64,
}

impl Work {
    const NONE: Work = Work { dispatches: 0, indirect: 0, groups: 0 };

    /// One dispatch of `groups` thread groups; `None`: indirect.
    fn add(&mut self, groups: Option<u64>) {
        self.dispatches += 1;
        match groups {
            Some(groups) => self.groups = self.groups.saturating_add(groups),
            None => self.indirect += 1,
        }
    }

    fn sum(&mut self, other: Work) {
        self.dispatches += other.dispatches;
        self.indirect += other.indirect;
        self.groups = self.groups.saturating_add(other.groups);
    }
}

#[derive(Default)]
struct Marks {
    stamps: Option<Stamps>,
    /// Mark `i` is at timestamp `i`.
    marks: Vec<Mark>,
    /// Whether this recording takes timestamps: a profiler was connected
    /// at its first mark.
    on: bool,
    /// Timestamps the close copied out (0: none): one for each mark and
    /// the close's.
    closed: usize,
    /// The close measured its read-back ([`PROBE_EVERY`]): one more
    /// timestamp is behind those, taken after a read-back.
    probed: bool,
}

// SAFETY: the pointer is into a mapped buffer the struct owns.
unsafe impl Send for Marks {}

/// A host list's marks.
#[derive(Default)]
pub(crate) struct OnList {
    /// What the last mark was for (0: none since the reset).
    key: AtomicU64,
    graphics: ActiveGraphics,
    // See detail::pending_view. The recording thread owns transitions.
    sampling: AtomicU8,
    suffix: AtomicU32,
    marks: Mutex<Marks>,
}

impl OnList {
    fn marks(&self) -> std::sync::MutexGuard<'_, Marks> {
        self.marks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// For a list taken into use again.
    pub(crate) fn reset(&self) {
        if !on() {
            return;
        }
        self.key.store(0, Ordering::Relaxed);
        self.graphics.reset();
        self.sampling.store(0, Ordering::Relaxed);
        self.suffix.store(0, Ordering::Relaxed);
        let mut m = self.marks();
        m.marks.clear();
        if let Some(stamps) = m.stamps.as_mut() {
            stamps.irradiance.reset();
            stamps.first67 = None;
            stamps.detail.reset();
        }
        (m.on, m.closed, m.probed) = (false, 0, false);
    }
}

fn timestamp_bytes(count: u32) -> u64 {
    u64::from(count) * 8
}

/// A heap of `count` timestamps for a list and its read-back buffer: one
/// for each mark the list may take, the close's, and the one a close that
/// measures its read-back takes.
fn stamps(count: u32) -> Option<Stamps> {
    let device = &crate::host::host()?.device;
    let mut heap: Option<ID3D12QueryHeap> = None;
    let mut back: Option<ID3D12Resource> = None;
    let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let extra = if times() && !larp_tracy::ON && count == limit() as u32 + 2 { detail::TIMES } else { 0 };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: timestamp_bytes(count + extra) + if times() { irradiance::EXTRA_BYTES } else { 0 },
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut at = std::ptr::null_mut();
    let capacity = count + extra + if times() { irradiance::EXTRA_TIMES } else { 0 };
    // SAFETY: plain object creation; a read-back buffer may stay mapped.
    unsafe {
        device
            .CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: capacity, NodeMask: 0 },
                &mut heap,
            )
            .ok()?;
        device
            .CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
            .ok()?;
        back.as_ref()?.Map(0, None, Some(&mut at)).ok()?;
    }
    crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &readback, back.as_ref()?);
    Some(Stamps { heap: heap?, back: back?, at: at.cast(), count, irradiance: Default::default(), first67: None, detail: Default::default() })
}

/// Before work of kind `what` (not 0) is recorded into `list`: a mark
/// named by `name` if the last one was for another kind or under another
/// phase of the title's.
#[inline(always)]
pub(crate) fn mark(list: &HostList, what: u64, name: impl FnOnce() -> Cow<'static, str>) {
    mark_with(list, what, name, GraphicsHead::default);
}

#[inline(always)]
fn mark_with(
    list: &HostList, what: u64, name: impl FnOnce() -> Cow<'static, str>, head: impl FnOnce() -> GraphicsHead,
) {
    if !on() {
        return;
    }
    let scope = SCOPE.get();
    let key = (what ^ scope.map_or(0, |s| (s.as_ptr() as u64).rotate_left(32))) | 1;
    if list.zones.key.load(Ordering::Relaxed) != key {
        marked(&list.list, &list.zones, key, scope, name(), head);
    }
}

/// [`mark`] for work of the layer's own, by its name.
#[inline(always)]
pub(crate) fn own(list: &HostList, name: &'static str) {
    mark(list, name.as_ptr() as u64, || Cow::Borrowed(name));
}

/// A mark of `zones`, the marks of `list`, open.
fn marked(
    list: &ID3D12GraphicsCommandList,
    zones: &OnList,
    key: u64,
    scope: Option<&'static str>,
    name: Cow<'static, str>,
    head: impl FnOnce() -> GraphicsHead,
) {
    zones.key.store(key, Ordering::Relaxed);
    let mut m = zones.marks();
    if m.marks.is_empty() {
        m.on = times() || larp_tracy::connected();
        if m.on && m.stamps.is_none() {
            m.stamps = stamps(limit() as u32 + 2);
            m.on = m.stamps.is_some();
        }
    }
    if !m.on {
        return;
    }
    if zones.sampling.load(Ordering::Relaxed) != 0 {
        zones.sampling.store(0, Ordering::Relaxed);
        let full = m.marks.len() == limit();
        if let Some(s) = m.stamps.as_mut() { s.detail.finish(full, zones.suffix.load(Ordering::Relaxed)); }
    }
    if m.marks.len() == limit() {
        // The time still belongs to the last mark. A suppressed boundary
        // makes its graphics attribution unreliable even without dispatches.
        if let Some(last) = m.marks.last_mut() {
            last.lost_boundary();
        }
        FULL.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let at = m.marks.len() as u32;
    if let Some(stamps) = &m.stamps {
        // SAFETY: an open list and its own heap.
        unsafe { list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
    }
    zones.graphics.finish(&mut m.marks);
    let activity = if scope == Some(MIX_PHASES[1]) && name.as_ref() == GROUP_GRAPHICS {
        let head = head();
        if let Some(stamps) = m.stamps.as_mut() {
            stamps.first67.get_or_insert((at as usize, head));
        }
        zones.graphics.reset();
        Activity::Graphics(head, Composition::default())
    } else {
        Activity::Dispatch(Work::NONE)
    };
    if !larp_tracy::ON && times() && let Some(s) = m.stamps.as_mut()
        && s.count == limit() as u32 + 2 && s.detail.begin(at as usize, scope, &name)
    {
        zones.sampling.store(1, Ordering::Relaxed);
    }
    m.marks.push(Mark { scope, name, activity });
}

/// A dispatch recorded into `list` behind its last mark, with the sums on:
/// counted in that mark's stretch, which holds its time. `groups`: its
/// thread groups, x times y times z as run (`None`: an indirect one). A
/// dispatch past a full list's marks counts in its last stretch, as its
/// time does.
#[inline(always)]
pub(crate) fn dispatched(list: &HostList, groups: Option<u64>, cmd: detail::Command) {
    if !times() {
        return;
    }
    let mut marks = list.zones.marks();
    if detail::measuring(list)
        && let Some(s) = marks.stamps.as_mut()
    {
        s.detail.issue(cmd);
    }
    if let Some(last) = marks.marks.last_mut() {
        last.dispatch(groups);
    }
}

/// At the close of `list`, behind everything recorded into it: the last
/// timestamp, and all of them into the list's buffer.
pub(crate) fn close(list: &HostList) {
    if !on() {
        return;
    }
    close_on(&list.list, &list.zones);
}

/// [`close`] of `list`, whose marks are `zones`.
fn close_on(list: &ID3D12GraphicsCommandList, zones: &OnList) {
    let mut m = zones.marks();
    let count = m.marks.len() as u32;
    if !m.on || count == 0 {
        return;
    }
    zones.graphics.finish(&mut m.marks);
    if zones.sampling.load(Ordering::Relaxed) != 0 {
        zones.sampling.store(0, Ordering::Relaxed);
        if let Some(s) = m.stamps.as_mut() { s.detail.finish(false, zones.suffix.load(Ordering::Relaxed)); }
    }
    let Some(stamps) = &m.stamps else {
        return;
    };
    let probed = times() && PROBES.fetch_add(1, Ordering::Relaxed) % PROBE_EVERY == 0;
    close_ranges(count, probed, |first, len, offset| {
        // SAFETY: the list owns both objects. Only the last timestamp of
        // this range is outstanding. End it before resolving the range.
        unsafe {
            list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, first + len - 1);
            list.ResolveQueryData(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, first, len, &stamps.back, offset);
        }
    });
    irradiance::resolve(list, stamps);
    detail::resolve(list, stamps);
    (m.closed, m.probed) = (count as usize + 1, probed);
}

// Each timestamp goes to its own index exactly once. Measure the real
// prefix resolve, then append just its end time to the mapped prefix.
fn close_ranges(marks: u32, probed: bool, mut finish: impl FnMut(u32, u32, u64)) {
    finish(0, marks + 1, 0);
    if probed {
        finish(marks + 1, 1, timestamp_bytes(marks + 1));
    }
}

#[test]
fn readback_probe_appends_one_timestamp_without_resolving_the_prefix_again() {
    for marks in [1, OWNER_LANDED_MARKS as u32, 255, 4095] {
        for probed in [false, true] {
            let mut ranges = Vec::new();
            close_ranges(marks, probed, |first, len, offset| ranges.push((first, len, offset)));
            assert_eq!(ranges[0], (0, marks + 1, 0));
            assert_eq!(ranges.len(), 1 + usize::from(probed));
            if probed {
                assert_eq!(ranges[1], (marks + 1, 1, 8 * u64::from(marks + 1)));
            }
            let (first, len, offset) = *ranges.last().unwrap();
            assert_eq!(first + len, marks + 1 + u32::from(probed));
            assert!(offset + 8 * u64::from(len) <= timestamp_bytes(marks + 2));
        }
    }
}

/// A list's read-back of its timestamps is on the card behind its last
/// timestamp, in the time before the next list ([`between`]). One close in
/// this many measures it, on lists as they come.
const PROBE_EVERY: u64 = 8;

/// The closes since the start, for [`PROBE_EVERY`].
static PROBES: AtomicU64 = AtomicU64::new(0);

/// What the measured read-backs took since the last report, per host queue.
static READ_BACKS: [Mutex<Sum>; 2] =
    [const { Mutex::new(Sum { stretches: 0, ticks: 0, longest: 0, work: Work::NONE }) }; 2];

/// A list of the layer's own ([`layer`]), one recording of it: its one
/// mark, the host queue that runs it, and where among its submission's
/// lists it runs.
pub(crate) struct Layer {
    /// The list, for [`layer_close`] to find it by.
    list: usize,
    zones: OnList,
    queue: usize,
    /// Sent to the graphics queue at once, ahead of its submission's
    /// lists; else among them, on the submission's queue.
    ahead: bool,
    /// Among them: before the submission's title list of this place in
    /// the order they run (their number: behind all of them). Set by
    /// [`layers_before`].
    at: Option<usize>,
    /// Sent ahead: how it was sent, a submission of its own. Among the
    /// submission's lists, it is sent as they are.
    sent: Sending,
}

thread_local! {
    /// The layer's own lists recorded on this thread for the submission
    /// it prepares, in the order they were closed ([`layers_sent`] takes
    /// them).
    static LAYERS: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
}

/// Layers whose runs were read, or will not be: their timestamps are
/// used again by the next [`layer`].
static SPARE: Mutex<Vec<Layer>> = Mutex::new(Vec::new());

/// At the start of `list`, a list of the layer's own, open and recorded
/// while a submission is prepared on this thread (or, the present's copy,
/// right before it): its first timestamp, under `name`. `ahead`: the list
/// goes to the graphics queue at once, ahead of the submission's lists;
/// else it runs among them. [`layer_close`] takes its last.
pub(crate) fn layer(list: &ID3D12GraphicsCommandList, ahead: bool, name: &'static str) {
    if !on() || !(times() || larp_tracy::connected()) {
        return;
    }
    let spare = SPARE.lock().unwrap_or_else(|e| e.into_inner()).pop();
    let mut layer = match spare {
        Some(layer) => layer,
        None => {
            // One mark, the close's, and a measured read-back's.
            let Some(stamps) = stamps(3) else {
                return;
            };
            let zones = OnList::default();
            zones.marks().stamps = Some(stamps);
            Layer { list: 0, zones, queue: 0, ahead: false, at: None, sent: Sending::default() }
        }
    };
    layer.zones.reset();
    (layer.list, layer.queue, layer.ahead, layer.at) = (list.as_raw() as usize, crate::queues::GRAPHICS, ahead, None);
    layer.sent = Sending::default();
    marked(list, &layer.zones, key(name), None, Cow::Borrowed(name), GraphicsHead::default);
    LAYERS.with(|l| l.borrow_mut().push(layer));
}

/// Before `list`, a list of the layer's own that [`layer`] began, is
/// closed: [`close`] for it.
pub(crate) fn layer_close(list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    let at = list.as_raw() as usize;
    LAYERS.with(|layers| {
        if let Some(layer) = layers.borrow_mut().iter_mut().rev().find(|x| x.list == at && x.zones.marks().closed == 0) {
            close_on(list, &layer.zones);
            // (A send ahead goes to its queue right after its close.)
            if layer.ahead
                && times()
                && let Some(host) = crate::host::host()
            {
                layer.sent = Sending::now(host, crate::queues::GRAPHICS);
            }
        }
    });
}

/// What a mark of the layer's own work under `name` is told from the one
/// before it by ([`OnList::key`]).
fn key(name: &'static str) -> u64 {
    name.as_ptr() as u64 | 1
}

/// Marks a list its owner lands keeps ([`OwnerLanded`]): frame generation's
/// take two.
const OWNER_LANDED_MARKS: usize = 2;

/// The marks of a list of the layer's own that is no flight's (frame
/// generation's, `crate::dlssfg`): its owner sends it to the graphics
/// queue itself, and lands it once it knows the list has run. With the
/// sums on only; nothing otherwise.
#[derive(Default)]
pub(crate) struct OwnerLanded {
    zones: OnList,
    /// How the list was sent, a submission of its own.
    sent: Sending,
}

impl OwnerLanded {
    /// At the start of `list`, open: its first timestamp, under `name`.
    /// The marks of a run before it that did not land ([`Self::landed`])
    /// are dropped.
    pub(crate) fn begin(&mut self, list: &ID3D12GraphicsCommandList, name: &'static str) {
        if !times() {
            return;
        }
        self.zones.reset();
        {
            let mut m = self.zones.marks();
            if m.stamps.is_none() {
                // Its marks, the close's, and a measured read-back's.
                m.stamps = stamps(OWNER_LANDED_MARKS as u32 + 2);
            }
            if m.stamps.is_none() {
                return;
            }
        }
        marked(list, &self.zones, key(name), None, Cow::Borrowed(name), GraphicsHead::default);
    }

    /// Before work of another kind is recorded into `list`: a mark under
    /// `name`, if the last one was under another. Nothing if [`Self::begin`]
    /// took no timestamp; a mark past [`OWNER_LANDED_MARKS`] is not taken
    /// but counted ([`FULL`]).
    pub(crate) fn mark(&self, list: &ID3D12GraphicsCommandList, name: &'static str) {
        if !times() {
            return;
        }
        let key = key(name);
        if self.zones.key.load(Ordering::Relaxed) == key {
            return;
        }
        let taken = self.zones.marks().marks.len();
        if taken == 0 {
            return;
        }
        if taken == OWNER_LANDED_MARKS {
            FULL.fetch_add(1, Ordering::Relaxed);
            return;
        }
        marked(list, &self.zones, key, None, Cow::Borrowed(name), GraphicsHead::default);
    }

    /// Before `list` is closed and sent to the graphics queue, behind
    /// everything recorded into it: [`close`] for it, and how it is sent.
    pub(crate) fn close(&mut self, host: &crate::host::Host, list: &ID3D12GraphicsCommandList) {
        if !times() {
            return;
        }
        close_on(list, &self.zones);
        if self.zones.marks().closed != 0 {
            self.sent = Sending::now(host, crate::queues::GRAPHICS);
        }
    }

    /// The list was closed and not sent after all: nothing of it lands.
    pub(crate) fn not_sent(&mut self) {
        if times() {
            self.zones.reset();
        }
    }

    /// The card has run the list, which the caller knows by the fence it
    /// signalled behind it: [`landed`] for it, once for each run. Lists of
    /// one owner land in the order they ran.
    pub(crate) fn landed(&mut self) {
        if !times() {
            return;
        }
        landed_on(crate::queues::GRAPHICS, &self.zones, self.sent);
        self.zones.reset();
    }
}

/// A wait a host queue was told to make before it runs what is sent to it
/// from then on ([`behind`]): for the copy queue's fence.
pub(crate) const WAIT_COPY: u8 = 1;
/// For the other host queue's fence.
pub(crate) const WAIT_OTHER: u8 = 2;
/// The compute queue's, for the relay's fetch of card copies.
pub(crate) const WAIT_FETCH: u8 = 4;

/// The waits (`WAIT_`) put on each host queue since a submission's first
/// lists were last sent to it.
static WAITS: [AtomicU8; 2] = [const { AtomicU8::new(0) }; 2];

/// Host queue `queue` was told to make the wait `what` (a `WAIT_`): the
/// next submission sent to it stands behind it. With the sums on only.
pub(crate) fn behind(queue: usize, what: u8) {
    if times() {
        WAITS[queue].fetch_or(what, Ordering::Relaxed);
    }
}

/// What a submission stood behind, for the report: the waits `behind`
/// (`WAIT_` bits) put on its queue ahead of it.
fn behind_name(behind: u8) -> &'static str {
    match behind {
        0 => "no wait put on the queue",
        WAIT_COPY => "behind a wait for the copy queue",
        WAIT_OTHER => "behind a wait for the other queue",
        WAIT_FETCH => "behind a wait for the relay's fetch",
        _ => "behind waits of several kinds",
    }
}

/// How lists came to their queue: the submission they were sent as, by a
/// number of its own (0: none taken); what the queue's clock read before
/// the call that sent its first lists (0: not read); and the waits put on
/// the queue ahead of them (`WAIT_` bits).
#[derive(Clone, Copy, Default)]
pub(crate) struct Sending {
    submission: u64,
    clock: u64,
    behind: u8,
}

impl Sending {
    /// A submission about to go to host queue `queue`.
    fn now(host: &crate::host::Host, queue: usize) -> Self {
        static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);
        Sending {
            submission: SUBMISSIONS.fetch_add(1, Ordering::Relaxed) + 1,
            clock: host.queue_clock(queue).map_or(0, |(now, _)| now),
            behind: WAITS[queue].swap(0, Ordering::Relaxed),
        }
    }
}

thread_local! {
    /// How the submission this thread prepares was sent, from its first
    /// lists' send on.
    static SENT: Cell<Sending> = const { Cell::new(Sending { submission: 0, clock: 0, behind: 0 }) };
}

/// Before lists of the submission this thread prepares go to host queue
/// `queue`: noted at the first of them, for the time between lists
/// ([`between`]). With the sums on only.
pub(crate) fn sending(host: &crate::host::Host, queue: usize) {
    if !times() {
        return;
    }
    if SENT.get().submission == 0 {
        SENT.set(Sending::now(host, queue));
    } else {
        // A wait put between a submission's sends holds lists inside it,
        // not the next submission.
        WAITS[queue].store(0, Ordering::Relaxed);
    }
}

/// What [`sending`] noted for the submission this thread prepared, for its
/// flight, which lands its lists with it ([`landed`]).
pub(crate) fn sent_at() -> Sending {
    SENT.take()
}

/// In a submission's preparing on host queue `queue`, once the lists of
/// the layer's own that run before its title list of place `run` (in the
/// order they run) are recorded: those not placed yet are placed there.
pub(crate) fn layers_before(run: usize, queue: usize) {
    if !on() {
        return;
    }
    LAYERS.with(|layers| {
        for layer in layers.borrow_mut().iter_mut().filter(|x| !x.ahead && x.at.is_none()) {
            (layer.at, layer.queue) = (Some(run), queue);
        }
    });
}

/// At the end of a submission's preparing on host queue `queue`, with
/// `runs` title lists: the lists of the layer's own it recorded, those not
/// placed yet behind every title list, in the order the queues run them
/// (the sends ahead first). For its flight, which lands them
/// ([`layers_landed`]).
pub(crate) fn layers_sent(runs: usize, queue: usize) -> Vec<Layer> {
    if !on() {
        return Vec::new();
    }
    layers_before(runs, queue);
    let mut layers = LAYERS.with(|l| std::mem::take(&mut *l.borrow_mut()));
    layers.sort_by_key(|l| (l.at.unwrap_or(0), !l.ahead));
    layers
}

/// At the end of a submission waited for at once, once it has run: the
/// lists of the layer's own it recorded are not read, as its title lists
/// are not.
pub(crate) fn layers_unread() {
    if !on() {
        return;
    }
    SENT.take();
    let layers = LAYERS.with(|l| std::mem::take(&mut *l.borrow_mut()));
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).extend(layers);
}

/// As a flight lands, before its title list of place `run` in the order
/// they ran (`usize::MAX`: behind the last): its lists of the layer's own
/// that ran before it ([`layers_sent`]), each as [`landed`] lands a list.
/// `sent`: the flight's [`sent_at`].
pub(crate) fn layers_landed(layers: &mut Vec<Layer>, run: usize, sent: Sending) {
    if layers.is_empty() {
        return;
    }
    let n = layers.iter().take_while(|l| l.at.unwrap_or(0) <= run).count();
    let done: Vec<Layer> = layers.drain(..n).collect();
    for layer in &done {
        landed_on(layer.queue, &layer.zones, if layer.ahead { layer.sent } else { sent });
    }
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).extend(done);
}

/// A host queue's row in the profiler, and when the profiler was last told
/// what the queue's clock reads.
struct Row {
    row: larp_tracy::CardRow,
    synced: Mutex<std::time::Instant>,
}

/// Host queue `queue`'s row, made at its first use; the profiler is told
/// the clock's reading again every second.
fn row(queue: usize) -> Option<&'static larp_tracy::CardRow> {
    static ROWS: [OnceLock<Option<Row>>; 2] = [const { OnceLock::new() }; 2];
    let host = crate::host::host()?;
    let row = ROWS[queue]
        .get_or_init(|| {
            let made = host.queue_clock(queue).and_then(|(now, hz)| {
                let name = ["card: graphics queue", "card: compute queue"][queue];
                larp_tracy::CardRow::new(name, now as i64, (1e9 / hz.max(1) as f64) as f32)
            });
            if made.is_none() {
                tracing::warn!(queue, "card time zones: none for this queue; its clock could not be read against ours");
            }
            made.map(|row| Row { row, synced: Mutex::new(std::time::Instant::now()) })
        })
        .as_ref()?;
    let mut synced = row.synced.lock().unwrap_or_else(|e| e.into_inner());
    if synced.elapsed().as_secs() >= 1
        && let Some((now, _)) = host.queue_clock(queue)
    {
        row.row.sync(now as i64);
        *synced = std::time::Instant::now();
    }
    Some(&row.row)
}

/// After the card ran `list` on host queue `queue`, lists in the order it
/// ran them: the list's zones, to the profiler. `sent`: how the list's
/// submission was sent ([`sent_at`]).
pub(crate) fn landed(queue: usize, list: &HostList, sent: Sending) {
    if !on() {
        return;
    }
    landed_on(queue, &list.zones, sent);
}

/// [`landed`] for a list whose marks are `zones`.
fn landed_on(queue: usize, zones: &OnList, sent: Sending) {
    let m = zones.marks();
    let Some(stamps) = m.stamps.as_ref().filter(|_| m.closed == m.marks.len() + 1) else {
        return;
    };
    // SAFETY: the mapped buffer the list's run copied `closed` timestamps
    // into; the run is over.
    let t = unsafe { std::slice::from_raw_parts(stamps.at, m.closed + usize::from(m.probed)) };
    if times() {
        sum(queue, &m.marks, t, Some(stamps));
        // On sampled lists exclude the timed prefix resolve from the
        // following gap as before. That gap now includes only the probe's
        // one-timestamp resolve and any irradiance resolves at this close.
        let mut end = t[m.closed - 1];
        if m.probed {
            READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()).add(t[m.closed].saturating_sub(end));
            end = end.max(t[m.closed]);
        }
        SPANS[queue].lock().unwrap_or_else(|e| e.into_inner()).spans.push(Span {
            start: t[0],
            end,
            sent,
            last: m.marks[m.marks.len() - 1].name.clone(),
        });
    }
    if !larp_tracy::ON || !larp_tracy::connected() {
        return;
    }
    let Some(row) = row(queue) else {
        return;
    };
    let same = |a: Option<&str>, b: Option<&str>| a.map(str::as_ptr) == b.map(str::as_ptr);
    let mut i = 0;
    while i < m.marks.len() {
        let scope = m.marks[i].scope;
        let end = (i + 1..m.marks.len()).find(|&j| !same(m.marks[j].scope, scope)).unwrap_or(m.marks.len());
        if let Some(scope) = scope {
            row.begin(scope, t[i] as i64);
        }
        for k in i..end {
            row.begin(&m.marks[k].name, t[k] as i64);
            row.end(t[k + 1] as i64);
        }
        if scope.is_some() {
            row.end(t[end] as i64);
        }
        i = end;
    }
}

/// What the card's time by what ran holds of one kind of work on one queue
/// since the last report: its stretches, their ticks, the longest one's,
/// and the dispatches recorded in them. Time and dispatches are kept
/// together, so a report takes both of a landed list or neither.
#[derive(Default, Clone, Copy)]
struct Sum {
    stretches: u64,
    ticks: u64,
    longest: u64,
    work: Work,
}

impl Sum {
    fn stretch(&mut self, ticks: u64, work: Work) {
        self.stretches += 1;
        self.ticks += ticks;
        self.longest = self.longest.max(ticks);
        self.work.sum(work);
    }
}

#[test]
fn focused_cost_keeps_direct_groups_separate_from_indirect_work() {
    let mut s = Sum::default();
    let mut w = Work::default();
    w.add(Some(2560));
    s.stretch(7, w);
    let mut indirect = Work::default();
    indirect.add(None);
    s.stretch(13, indirect);
    assert_eq!((s.stretches, s.ticks, s.longest), (2, 20, 13));
    assert_eq!((s.work.dispatches, s.work.indirect, s.work.groups), (2, 1, 2560));
}

/// [`Sum`]s by mark name, per host queue.
#[derive(Default)]
struct Totals {
    by_name: std::collections::HashMap<String, Sum>,
    phases: PhaseTicks,
    mix: [PhaseMix; GROUPED_PHASES.len()],
    detail: [detail::Window; detail::LANES],
    focus: std::collections::HashMap<(Option<&'static str>, &'static str), (Sum, DispatchWindow)>,
    irradiance: [irradiance::Stats; irradiance::COUNT],
}
static SUMS: [Mutex<Option<Totals>>; 2] = [const { Mutex::new(None) }; 2];

// Phase names come from the fixed render phase table. Keep anonymous
// work separate (including layer lists), never impute it to a neighbour.
type PhaseTicks = std::collections::HashMap<Option<&'static str>, u64>;

// Only the grouped release markers have this attribution. Keep a mixed
// stretch intact: the timestamps cannot split its direct and indirect work.
const MIX_PHASES: [&str; 2] = ["phase 1: lighting", "phase 67"];
const GROUPED_PHASES: [&str; 5] = [
    MIX_PHASES[0], MIX_PHASES[1], detail::PHASES[0], detail::PHASES[2], detail::PHASES[3],
];

// CPU state at the opening bind, not a draw count or an attribution of
// the entire stretch to one pipeline. Never hold a resource for a sample.
#[derive(Default, Clone, Copy)]
struct GraphicsHead {
    pixel: Option<u64>,
    colors: u8,
    depth: u8,
    topology: u8,
    samples: u8,
    mesh: bool,
    shape: [u16; 3],
    slots: Option<u8>,
    masks: [u8; 2],
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Composition {
    binds: u16,
    direct: u16,
    indirect: u16,
    flags: u8,
}

// A single recorder per open list. Relaxed counters under that existing
// serialization. Only the frozen data travels to the fence consumer.
#[derive(Default)]
struct ActiveGraphics {
    shader: AtomicU64,
    targets: AtomicU64,
    pipeline: AtomicU64,
    binds: AtomicU32,
    direct: AtomicU32,
    indirect: AtomicU32,
    flags: AtomicU8,
}

impl ActiveGraphics {
    fn reset(&self) {
        self.binds.store(0, Ordering::Relaxed);
        self.direct.store(0, Ordering::Relaxed);
        self.indirect.store(0, Ordering::Relaxed);
        self.flags.store(0, Ordering::Relaxed);
    }

    fn bind(&self, shader: impl FnOnce() -> u64, targets: u64, pipeline: u64, masks: [u8; 2], mesh: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        let n = self.binds.load(Relaxed);
        let mut flags = self.flags.load(Relaxed);
        if n == 0 {
            self.shader.store(shader(), Relaxed);
            self.targets.store(targets, Relaxed);
            self.pipeline.store(pipeline, Relaxed);
        } else {
            // Changes stick until the next mark. Still account for every
            // bind, mask and geometry stage after a pixel change.
            if flags & 1 == 0 { flags |= u8::from(shader() != self.shader.load(Relaxed)); }
            if flags & 2 == 0 { flags |= u8::from(targets != self.targets.load(Relaxed)) << 1; }
            if flags & 4 == 0 { flags |= u8::from(pipeline != self.pipeline.load(Relaxed)) << 2; }
        }
        flags |= if masks[0] != 0 { 8 } else { 16 };
        flags |= if mesh { 32 } else { 64 };
        flags |= u8::from(masks[1] & 3 == 3) << 7;
        self.flags.store(flags, Relaxed);
        self.binds.store(n.saturating_add(1), Relaxed);
    }

    fn issued(&self, indirect: bool) {
        let n = if indirect { &self.indirect } else { &self.direct };
        n.store(n.load(Ordering::Relaxed).saturating_add(1), Ordering::Relaxed);
    }

    fn finish(&self, marks: &mut [Mark]) {
        if let Some(Mark { activity: Activity::Graphics(_, counts), .. }) = marks.last_mut() {
            let count = |n: &AtomicU32| n.load(Ordering::Relaxed).try_into().unwrap_or(u16::MAX);
            *counts = Composition { binds: count(&self.binds), direct: count(&self.direct),
                indirect: count(&self.indirect), flags: self.flags.load(Ordering::Relaxed) };
        }
    }
}

#[inline(always)]
pub(crate) fn drawn(list: &HostList, cmd: detail::Command) {
    if !times() { return; }
    detail::draw(list, cmd);
    let indirect = matches!(cmd, detail::Command::Indirect(_));
    if !larp_tracy::ON && SCOPE.get() == Some(MIX_PHASES[1]) {
        list.zones.graphics.issued(indirect);
    }
}

// Disjoint buckets (runs, ticks) within each axis. The invalid runs
// complete the partition on every axis. No map, per-draw query or lock.
#[derive(Default)]
struct GraphicsTotals {
    volume: [u64; 3], // binds / direct / indirect, valid runs only
    capped: u64,
    state: [(u64, u64); 3],   // unchanged, changed, invalid
    targets: [(u64, u64); 5], // six, other, null slots, changed, inherited
    geometry: [(u64, u64); 4], // none, direct, indirect, both
    stages: [(u64, u64); 4],   // neither, mesh, vertex, both
    depth: [(u64, u64); 4],    // absent, read, writable, writes enabled
}

impl GraphicsTotals {
    fn add(&mut self, activity: Activity, ticks: u64) {
        let count = |row: &mut (u64, u64)| {
            row.0 += 1;
            row.1 += ticks;
        };
        let Activity::Graphics(h, c) = activity else {
            return count(&mut self.state[2]);
        };
        if c.binds == 0 { return count(&mut self.state[2]); }
        let counts = [c.binds, c.direct, c.indirect];
        self.capped += u64::from(counts.contains(&u16::MAX));
        for (to, n) in self.volume.iter_mut().zip(counts) { *to += u64::from(n); }
        count(&mut self.state[usize::from(c.flags & 7 != 0)]);
        let targets = match h.slots {
            _ if c.flags & 2 != 0 => 3,
            None => 4,
            Some(slots) if slots != h.colors => 2,
            Some(6) => 0,
            _ => 1,
        };
        count(&mut self.targets[targets]);
        count(&mut self.geometry[usize::from(c.direct != 0) + 2 * usize::from(c.indirect != 0)]);
        count(&mut self.stages[usize::from((c.flags >> 5) & 3)]);
        // Opening DSV access and any bind enabling depth writes.
        count(&mut self.depth[match h.depth {
            0 => 0,
            0x20 => 1,
            _ if c.flags & 128 == 0 => 2,
            _ => 3,
        }]);
    }

    fn report(&self, frame: u64, queue: usize, ms: impl Fn(u64) -> f64) {
        let row = |(runs, ticks)| (runs, ms(ticks));
        tracing::info!(frame, queue, state = ?self.state.map(row), targets = ?self.targets.map(row),
            geometry = ?self.geometry.map(row), stages = ?self.stages.map(row), depth = ?self.depth.map(row),
            recorded_volume = ?self.volume, at_limit = self.capped,
            "gpu phase 67 composition");
    }
}

#[test]
fn graphics_partitions_include_every_run_and_exclude_unattributed_work() {
    let mut sums = GraphicsTotals::default();
    let h = GraphicsHead { slots: Some(6), colors: 6, depth: 16, ..Default::default() };
    let c = Composition { binds: 1, indirect: 7, flags: 32 | 128, ..Default::default() };
    sums.add(Activity::Graphics(h, c), 10);
    sums.add(Activity::Graphics(GraphicsHead { colors: 5, ..h },
        Composition { direct: 1, flags: 1 | 32 | 64, ..c }), 5);
    sums.add(Activity::Graphics(GraphicsHead { slots: None, ..h }, c), 1);
    sums.add(Activity::Graphics(h, Composition { flags: 2, ..c }), 2);
    sums.add(Activity::Dispatch(Work::NONE), 3);
    sums.add(Activity::Graphics(h, Composition::default()), 4);
    assert_eq!(sums.volume, [4, 1, 28]);
    assert_eq!(sums.capped, 0);
    assert_eq!(sums.state, [(2, 11), (2, 7), (2, 7)]);
    assert_eq!(sums.targets, [(1, 10), (0, 0), (1, 5), (1, 2), (1, 1)]);
    assert_eq!(sums.geometry[3], (1, 5));
    assert_eq!(sums.stages[3], (1, 5));
    assert_eq!(sums.depth[3], (2, 11));
    for axis in [&sums.targets[..], &sums.geometry[..], &sums.stages[..], &sums.depth[..]] {
        assert_eq!(axis.iter().map(|r| r.1).sum::<u64>() + sums.state[2].1, 25);
    }
}

#[derive(Default)]
struct PhaseMix {
    composition: GraphicsTotals,
    graphics_runs: u64,
    graphics_peak: u64,
    peak_detail: Option<(GraphicsHead, Composition)>,
    mixed_peak: (u64, Work),
    heads: u64,
    head_peak: (u64, GraphicsHead),
    focus: u64,
    graphics: u64,
    other: u64,
    direct: u64,
    indirect: u64,
    mixed: u64,
    cs: Sum,
}

impl PhaseMix {
    fn first_graphics(&mut self, marks: &[Mark], t: &[u64], k: usize, head: GraphicsHead) {
        // Same partition as add(). A full list can spill dispatches into
        // its last graphics mark. Do not label such a stretch as graphics.
        if k + 1 >= limit() {
            return;
        }
        let mark = &marks[k];
        if mark.scope == Some(MIX_PHASES[1]) && mark.name.as_ref() == GROUP_GRAPHICS && mark.work().dispatches == 0 {
            let ticks = t[k + 1].saturating_sub(t[k]);
            if self.heads == 0 || ticks > self.head_peak.0 {
                self.head_peak = (ticks, head);
            }
            self.heads += 1;
        }
    }

    fn add(&mut self, mark: &Mark, focused: bool, ticks: u64) {
        let w = mark.work();
        if focused {
            self.focus += ticks;
        } else if mark.name.as_ref() == GROUP_GRAPHICS && w.dispatches == 0 {
            self.graphics += ticks;
            self.graphics_runs += 1;
            if mark.scope == Some(MIX_PHASES[1]) {
                self.composition.add(mark.activity, ticks);
            }
            if self.graphics_runs == 1 || ticks > self.graphics_peak {
                self.graphics_peak = ticks;
                self.peak_detail = match mark.activity {
                    Activity::Graphics(head, counts) => Some((head, counts)),
                    Activity::Dispatch(_) => None,
                };
            }
        } else if mark.name.as_ref() == GROUP_CS && w.dispatches > 0 {
            self.cs.stretch(ticks, w);
            if w.indirect == 0 {
                self.direct += ticks;
            } else if w.indirect == w.dispatches {
                self.indirect += ticks;
            } else {
                self.mixed += ticks;
                if ticks > self.mixed_peak.0 {
                    self.mixed_peak = (ticks, w);
                }
            }
        } else {
            self.other += ticks;
        }
    }

    fn report(&self, frame: u64, queue: usize, phase: &str, frames: f64, ms: impl Fn(u64) -> f64) {
        let per = |t| ms(t) / frames;
        let (peak, work) = self.mixed_peak;
        let (first, head) = self.head_peak;
        if phase == MIX_PHASES[1] && self.graphics_runs > 0 {
            self.composition.report(frame, queue, &ms);
            let (opening, counts) = self.peak_detail.unwrap_or_default();
            let [width, height, format] = opening.shape;
            let [blend_slots, depth_flags] = opening.masks;
            tracing::info!(frame, queue, peak_ms = ms(self.graphics_peak), valid = self.peak_detail.is_some(),
                pixel = ?opening.pixel.map(|v| format!("{v:016x}")), width, height, format,
                colors = opening.colors, slots = ?opening.slots, dsv = opening.depth, blend_slots, depth_flags,
                mesh = opening.mesh, topology = opening.topology, samples = opening.samples,
                binds = counts.binds, direct = counts.direct, indirect = counts.indirect,
                pixel_changed = counts.flags & 1 != 0, targets_changed = counts.flags & 2 != 0,
                pipeline_changed = counts.flags & 4 != 0, blend_seen = counts.flags & 8 != 0,
                blend_off_seen = counts.flags & 16 != 0, mesh_seen = counts.flags & 32 != 0,
                vertex_seen = counts.flags & 64 != 0, depth_write_enabled = counts.flags & 128 != 0,
                "gpu phase 67 graphics peak");
        }
        if phase != MIX_PHASES[0] && phase != MIX_PHASES[1] {
            tracing::info!(frame, queue, phase, frames, graphics_runs = self.graphics_runs,
                max_graphics_ms = ms(self.graphics_peak), graphics_ms = per(self.graphics),
                focus_ms = per(self.focus), other_ms = per(self.other),
                direct_only_ms = per(self.direct), indirect_only_ms = per(self.indirect),
                mixed_ms = per(self.mixed), cs_stretches = self.cs.stretches,
                max_cs_ms = ms(self.cs.longest), cs_dispatches = self.cs.work.dispatches,
                cs_indirect = self.cs.work.indirect, cs_direct_groups = self.cs.work.groups,
                "gpu grouped pass");
            return;
        }
        tracing::info!(frame, queue, phase, frames,
            max_mixed_ms = ms(peak), peak_dispatches = work.dispatches,
            peak_indirect = work.indirect, peak_direct_groups = work.groups,
            graphics_runs = self.graphics_runs, max_graphics_ms = ms(self.graphics_peak),
            first67_samples = self.heads, max_first67_ms = ms(first),
            first67_pixel = ?head.pixel.map(|v| format!("{v:016x}")),
            first67_colors = head.colors, first67_depth = head.depth,
            first67_topology = head.topology, first67_mesh = head.mesh, first67_samples_per_pixel = head.samples,
            focus_ms = per(self.focus), graphics_ms = per(self.graphics), other_ms = per(self.other),
            direct_only_ms = per(self.direct), indirect_only_ms = per(self.indirect), mixed_ms = per(self.mixed),
            cs_stretches = self.cs.stretches, max_cs_ms = ms(self.cs.longest),
            cs_dispatches = self.cs.work.dispatches, cs_indirect = self.cs.work.indirect,
            cs_direct_groups = self.cs.work.groups, "gpu phase mix");
    }
}

#[test]
fn graphics_peak_follows_the_heaviest_run_and_freezes_its_composition() {
    if larp_tracy::ON { return; }
    let graphic = |pixel| Mark {
        scope: Some(MIX_PHASES[1]), name: Cow::Borrowed(GROUP_GRAPHICS),
        activity: Activity::Graphics(GraphicsHead { pixel: Some(pixel), ..Default::default() }, Composition::default()),
    };
    let mut marks = [graphic(1), Mark { scope: Some(MIX_PHASES[1]), name: Cow::Borrowed(GROUP_CS),
        activity: Activity::Dispatch(Work { dispatches: 2, indirect: 1, groups: 5 }) }, graphic(2)];
    let a = ActiveGraphics::default();
    a.bind(|| 1, 2, 3, [0, 0], false);
    a.issued(false);
    a.finish(&mut marks[..1]);
    a.reset();
    a.bind(|| 10, 20, 30, [1, 3], true);
    a.issued(true);
    a.bind(|| 11, 21, 31, [0, 0], false);
    a.bind(|| panic!("pixel changed already"), 20, 30, [1, 3], true);
    a.issued(false);
    a.finish(&mut marks);
    a.reset();
    let mut totals = Totals::default();
    add_stretches(&mut totals, &marks, &[0, 4, 9, 24, 999], None);
    let mix = &totals.mix[1];
    let (head, counts) = mix.peak_detail.unwrap();
    assert_eq!((mix.graphics, mix.graphics_peak, mix.mixed, head.pixel), (19, 15, 5, Some(2)));
    assert_eq!(counts, Composition { binds: 3, direct: 1, indirect: 1, flags: 255 });
    a.direct.store(u32::MAX, Ordering::Relaxed);
    a.issued(false);
    a.finish(&mut marks);
    let mut peaks = PhaseMix::default();
    peaks.add(&marks[2], false, 16);
    assert_eq!(peaks.peak_detail.unwrap().1.direct, u16::MAX);
    marks[2].lost_boundary();
    a.finish(&mut marks);
    peaks.add(&marks[2], false, 17);
    assert_eq!(peaks.graphics_peak, 17);
    assert!(peaks.peak_detail.is_none());
    marks[2].dispatch(None);
    marks[2].lost_boundary();
    assert_eq!(marks[2].work().indirect, 1);
    assert_eq!(a.binds.load(Ordering::Relaxed), 0);
}

#[test]
fn first_graphics_uses_the_close_and_excludes_spilled_dispatches() {
    let mut mix = PhaseMix::default();
    let mut marks = [Mark { scope: Some(MIX_PHASES[1]), name: Cow::Borrowed(GROUP_GRAPHICS), activity: Activity::Dispatch(Work::NONE) }];
    let head = GraphicsHead { colors: 3, ..Default::default() };
    mix.first_graphics(&marks, &[4, 13, 999], 0, head);
    mix.first_graphics(&marks, &[9, 8], 0, GraphicsHead::default());
    marks[0].dispatch(None);
    mix.first_graphics(&marks, &[0, 100], 0, GraphicsHead::default());
    assert_eq!((mix.heads, mix.head_peak.0, mix.head_peak.1.colors), (2, 9, 3));
}

#[test]
fn phase_ticks_partition_the_list_and_ignore_the_probe() {
    let marks = [None, Some("scene"), Some("scene"), Some("water"), None, Some("scene")]
        .map(|scope| Mark { scope, name: Cow::Borrowed("test"), activity: Activity::Dispatch(Work::NONE) });
    let mut totals = Totals::default();
    add_stretches(&mut totals, &marks, &[1, 4, 10, 11, 16, 20, 22, 999], None);
    let out = &totals.phases;
    assert_eq!(out[&None], 7);
    assert_eq!(out[&Some("scene")], 9);
    assert_eq!(out[&Some("water")], 5);
    add_stretches(&mut totals, &marks[..2], &[10, 10, 5], None);
    assert_eq!(totals.phases.values().sum::<u64>(), 21);
}

#[test]
fn nested_recording_restores_the_parent_and_unknown_scope() {
    let original = title_records(Some("phase 58"));
    let outer = title_records(Some("phase 67"));
    let inner = title_records(None);
    assert_eq!(title_records(inner), None);
    assert_eq!(title_records(outer), Some("phase 67"));
    assert_eq!(title_records(original), Some("phase 58"));
}

#[test]
fn sampled_scopes_keep_layer_gaps_and_lighting_separate() {
    let mut totals = Totals::default();
    let scopes = [2, 0, 2, 2, 3, 4];
    let marks = std::array::from_fn::<_, 6, _>(|i| {
        let mut m = Mark { scope: Some(GROUPED_PHASES[scopes[i]]),
            name: Cow::Borrowed(if i == 3 { START } else if i < 3 { GROUP_CS } else { GROUP_GRAPHICS }),
            activity: Activity::Dispatch(Work::NONE) };
        if i < 3 { m.dispatch(Some(8)); }
        if i == 2 { m.dispatch(None); }
        m
    });
    add_stretches(&mut totals, &marks, &[0, 2, 5, 9, 10, 17, 28, 999], None);
    assert_eq!(totals.phases[&Some("phase 58")], 7);
    if !larp_tracy::ON {
        let [light, _, pass, trees, grass] = &totals.mix;
        assert_eq!((pass.direct, pass.mixed, pass.other), (2, 4, 1));
        assert_eq!((pass.cs.work.groups, pass.cs.work.indirect), (16, 1));
        assert_eq!((light.direct, trees.graphics, grass.graphics), (3, 7, 11));
    }
}

#[test]
fn phase_mix_partitions_grouped_stretches_and_preserves_list_probe_index() {
    let one = Some(MIX_PHASES[0]);
    let other = Some(MIX_PHASES[1]);
    let hash = "14264103296aa43a";
    let mark = |scope: Option<&'static str>, name: &'static str, groups: &[Option<u64>]| {
        let mut work = Work::default();
        for &g in groups {
            work.add(g);
        }
        Mark { scope, name: Cow::Borrowed(name), activity: Activity::Dispatch(work) }
    };
    let marks = [
        mark(None, START, &[]),
        mark(one, GROUP_GRAPHICS, &[]),
        mark(one, "compute 14264103296aa43a", &[Some(2560)]),
        mark(one, GROUP_CS, &[Some(32), None]),
        mark(other, GROUP_CS, &[None]),
        mark(other, GROUP_CS, &[]),
        mark(one, GROUP_CS, &[Some(0)]),
        mark(Some("phase 10"), GROUP_CS, &[Some(256)]),
    ];
    let mut totals = Totals::default();
    add_stretches(&mut totals, &marks, &[0, 4, 6, 16, 21, 24, 31, 42, 60, 999], Some((2, hash, [7, 15], None)));
    assert_eq!((totals.phases[&one], totals.phases[&other]), (28, 10));
    let (cost, window) = &totals.focus[&(one, hash)];
    assert_eq!((cost.ticks, window.sampled, window.peak), (10, 1, [1, 8, 1]));
    assert_eq!((window.previous, window.next), ((1, 2), (1, 5)));
    assert_eq!(totals.by_name[GROUP_CS].ticks, 44);
    let [a, b, ..] = &totals.mix;
    if larp_tracy::ON {
        assert_eq!((a.cs.stretches, b.cs.stretches), (0, 0));
    } else {
        assert_eq!((a.focus, a.graphics, a.other, a.direct, a.indirect, a.mixed), (10, 2, 0, 11, 0, 5));
        assert_eq!((a.cs.ticks, a.cs.longest, a.cs.stretches), (16, 11, 2));
        assert_eq!(a.mixed_peak, (5, Work { dispatches: 2, indirect: 1, groups: 32 }));
        assert_eq!((a.graphics_runs, a.graphics_peak), (1, 2));
        assert_eq!(a.cs.work, Work { dispatches: 3, indirect: 1, groups: 32 });
        assert_eq!((b.focus, b.graphics, b.other, b.direct, b.indirect, b.mixed), (0, 0, 7, 0, 3, 0));
    }
}

// These are timing keys only. No shader or resource behavior depends
// on the hash. Accept both the normal and the user-named log formats.
fn focus_program(name: &str) -> Option<&'static str> {
    let hash = name.strip_prefix("compute ").or_else(|| name.strip_suffix(']')?.rsplit_once("[compute ").map(|p| p.1))?;
    focus_hash(hash)
}

fn focus_hash(hash: &str) -> Option<&'static str> {
    match hash {
        "cb6adcc6da2613ff" => Some("cb6adcc6da2613ff"),
        "14264103296aa43a" => Some("14264103296aa43a"),
        "2fe078146e7045ff" => Some("2fe078146e7045ff"),
        "2f03a2df10503cef" => Some("2f03a2df10503cef"),
        "4a1a6cda9de2974b" => Some("4a1a6cda9de2974b"),
        "3592426e3e9142d8" => Some("3592426e3e9142d8"),
        _ => None,
    }
}

#[test]
fn focus_is_exact_and_compute_only() {
    assert_eq!(focus_program("compute cb6adcc6da2613ff"), Some("cb6adcc6da2613ff"));
    assert_eq!(focus_program("pass [compute 14264103296aa43a]"), Some("14264103296aa43a"));
    assert_eq!(focus_hash("123456789abcdef0"), None);
    assert_eq!(focus_program("other dispatches in named phases"), None);
    assert_eq!(focus_program("pixel 14264103296aa43a"), None);
    assert_eq!(focus_program("compute 14264103296aa43a0"), None);
}

// Per queue, phase and program. Compare a bracketed Dispatch with its
// own outer mark, never with a different frame's average. Neighbours
// have independent denominators at phase and list boundaries.
#[derive(Default)]
struct DispatchWindow {
    sampled: u64,
    // First validated view/bracket this window and number eligible.
    linked: Option<(irradiance::Binding, u64)>,
    links: u64,
    rejected: u64,
    before: u64,
    inside: u64,
    after: u64,
    longest: u64,
    // Preserve the three parts of the same slowest sampled stretch.
    peak: [u64; 3],
    plain: (u64, u64),
    previous: (u64, u64),
    next: (u64, u64),
}

impl DispatchWindow {
    fn add(&mut self, marks: &[Mark], t: &[u64], k: usize, groups: u64, bracket: Option<[u64; 2]>) {
        let mark = &marks[k];
        let (start, end) = (t[k], t[k + 1]);
        // Consecutive dispatches may share a mark. A full list folds
        // subsequent work into the last mark. Neither is a matched pair.
        if mark.work() != (Work { dispatches: 1, indirect: 0, groups })
            || end < start || k + 1 == limit()
        {
            self.rejected += u64::from(bracket.is_some());
            return;
        }
        let Some([a, b]) = bracket else {
            self.plain.0 += 1;
            self.plain.1 += end - start;
            return;
        };
        if !(start <= a && a <= b && b <= end) {
            self.rejected += 1;
            return;
        }
        self.sampled += 1;
        self.before += a - start;
        self.inside += b - a;
        self.after += end - b;
        self.longest = self.longest.max(b - a);
        if end - start > self.peak.iter().sum::<u64>() {
            self.peak = [a - start, b - a, end - b];
        }
        if k > 0 && marks[k - 1].scope == mark.scope && t[k - 1] <= start {
            self.previous.0 += 1;
            self.previous.1 += start - t[k - 1];
        }
        // The optional readback probe behind the close is never a neighbour.
        if k + 1 < marks.len() && k + 2 < limit()
            && marks[k + 1].scope == mark.scope && end <= t[k + 2]
        {
            self.next.0 += 1;
            self.next.1 += t[k + 2] - end;
        }
    }

    fn report(&self, frame: u64, queue: usize, phase: &str, program: &str, ms: impl Fn(u64) -> f64) {
        if self.sampled == 0 && self.rejected == 0 && self.plain.0 == 0 {
            return;
        }
        let Some(groups) = irradiance::fixed_groups(program) else { return };
        if let Some((binding, ticks)) = self.linked {
            tracing::info!(frame, queue, phase, program, sample = binding.sample, id = binding.id,
                dispatch_ms = ms(ticks), matches = self.links, "gpu dispatch binding");
            // One line a change: which buffer a lighting program went slow over.
            static SLOW: Mutex<std::collections::BTreeSet<(String, u64)>> = Mutex::new(std::collections::BTreeSet::new());
            let mut held = SLOW.lock().unwrap_or_else(|e| e.into_inner());
            let key = (program.to_owned(), binding.id);
            if let Some(slow) = slow_change(held.contains(&key), ms(ticks)) {
                if slow { held.insert(key); } else { held.remove(&key); }
                tracing::info!(frame, program, id = binding.id, slow, dispatch_ms = ms(ticks),
                    slow_buffers = held.len(), "lighting buffer speed changed");
                if slow && crate::ownedhot::slow(binding.id) {
                    tracing::info!(frame, program, id = binding.id, "lighting buffers: a move to new memory asked for");
                }
            }
        }
        // Durations are totals in ms, except the peak. Keep the original
        // program window intact. Zero observations mean unavailable.
        tracing::info!(frame, queue, phase, program, groups, samples = self.sampled, rejected = self.rejected,
            before_ms = ms(self.before), dispatch_ms = ms(self.inside), after_ms = ms(self.after),
            peak_before_ms = ms(self.peak[0]), peak_dispatch_ms = ms(self.peak[1]), peak_after_ms = ms(self.peak[2]),
            max_dispatch_ms = ms(self.longest), plain_count = self.plain.0, plain_ms = ms(self.plain.1),
            prev_count = self.previous.0, prev_ms = ms(self.previous.1),
            next_count = self.next.0, next_ms = ms(self.next.1), "gpu dispatch window");
    }
}

/// Whether a buffer's measured dispatch turned slow or fast again, `None` for
/// no change. The programs linked to a buffer take 0.03 to 0.14 ms and, over a
/// buffer gone slow, 0.5 to 6 (test 62). Between the two bounds nothing changes.
fn slow_change(was: bool, ms: f64) -> Option<bool> {
    let now = if was { ms > 0.2 } else { ms > 0.4 };
    (now != was).then_some(now)
}

#[test]
fn a_buffer_changes_speed_once_and_not_between_the_bounds() {
    assert_eq!(slow_change(false, 0.14), None);
    assert_eq!(slow_change(false, 0.3), None);
    assert_eq!(slow_change(false, 0.51), Some(true));
    assert_eq!(slow_change(true, 0.51), None);
    assert_eq!(slow_change(true, 0.3), None);
    assert_eq!(slow_change(true, 0.08), Some(false));
}

#[test]
fn direct_binding_rejects_wrong_index_wrong_hash_and_crossing_brackets() {
    let hash = "14264103296aa43a";
    let scope = Some(MIX_PHASES[0]);
    let binding = irradiance::Binding::verified(hash, 7, 0, 91, larp_shader::ResourceType::Uav,
        42, Some(0), Some(163840), 163840).unwrap();
    let marks = [Mark { scope, name: Cow::Borrowed("compute 14264103296aa43a"),
        activity: Activity::Dispatch(Work { dispatches: 1, indirect: 0, groups: 2560 }) }];
    let mut totals = Totals::default();
    for (k, target, pair) in [(1, hash, [4, 9]), (0, "cb6adcc6da2613ff", [4, 9]), (0, hash, [4, 13])] {
        add_stretches(&mut totals, &marks, &[3, 10, 999], Some((k, target, pair, Some(binding))));
    }
    assert_eq!(totals.focus[&(scope, hash)].1.links, 0);
    add_stretches(&mut totals, &marks, &[3, 10, 999], Some((0, hash, [4, 9], Some(binding))));
    assert_eq!(totals.focus[&(scope, hash)].1.linked, Some((binding, 5)));
}

#[test]
fn direct_timing_partitions_only_the_same_single_dispatch_and_phase() {
    let work = Work { dispatches: 1, indirect: 0, groups: 2560 };
    let mut marks = [Some("a"), Some("a"), Some("b")].map(|scope| Mark {
        scope, name: Cow::Borrowed("compute 14264103296aa43a"), activity: Activity::Dispatch(work),
    });
    let t = [1, 5, 27, 60, 999]; // close at 60, probe at 999
    let mut w = DispatchWindow::default();
    w.add(&marks, &t, 1, 2560, Some([8, 21]));
    assert_eq!((w.before, w.inside, w.after, w.longest), (3, 13, 6, 13));
    assert_eq!((w.previous, w.next), ((1, 4), (0, 0)));
    w.add(&marks, &t, 0, 2560, Some([1, 5]));
    w.add(&marks, &t, 2, 2560, Some([30, 30]));
    assert_eq!((w.previous, w.next), ((1, 4), (1, 22)));
    assert_eq!(w.before + w.inside + w.after, 59);
    w.add(&marks, &t, 1, 2560, None);
    for invalid in [[4, 19], [12, 8], [25, 28]] {
        w.add(&marks, &t, 1, 2560, Some(invalid));
    }
    w.add(&marks, &t, 1, 2730, Some([8, 21]));
    marks[1].dispatch(None);
    w.add(&marks, &t, 1, 2560, Some([8, 21]));
    assert_eq!((w.sampled, w.rejected, w.plain), (3, 5, (1, 22)));
    assert_eq!((w.inside, w.longest), (17, 13));
    assert_eq!(w.peak, [3, 0, 30]);
}

/// Adds a landed list's stretches to the sums of `queue`.
fn sum(queue: usize, marks: &[Mark], t: &[u64], stamps: Option<&Stamps>) {
    let mut sums = SUMS[queue].lock().unwrap_or_else(|e| e.into_inner());
    let totals = sums.get_or_insert_with(Default::default);
    if let Some(stamps) = stamps {
        irradiance::collect(stamps, &mut totals.irradiance, marks, t);
        detail::collect(stamps, &mut totals.detail, marks, t);
        if let Some((k, head)) = stamps.first67 {
            totals.mix[1].first_graphics(marks, t, k, head);
        }
    }
    add_stretches(totals, marks, t, stamps.and_then(irradiance::bracket));
}

// One pass over the mapped timestamps for phase, program and name.
// Keep the original list index even across scope changes (direct probe).
fn add_stretches(
    totals: &mut Totals,
    marks: &[Mark],
    t: &[u64],
    probe: Option<(usize, &'static str, [u64; 2], Option<irradiance::Binding>)>,
) {
    let mut k = 0;
    for run in marks.chunk_by(|a, b| a.scope == b.scope) {
        let scope = run[0].scope;
        let mut mix = if !larp_tracy::ON && scope.is_some() {
            GROUPED_PHASES.iter().position(|&name| Some(name) == scope).map(|i| &mut totals.mix[i])
        } else {
            None
        };
        let mut phase_ticks = 0u64;
        for mark in run {
            let ticks = t[k + 1].saturating_sub(t[k]);
            phase_ticks += ticks;
            let focus = if mark.work().dispatches > 0 { focus_program(&mark.name) } else { None };
            if let Some(hash) = focus {
                let (cost, window) = totals.focus.entry((scope, hash)).or_default();
                cost.stretch(ticks, mark.work());
                if let Some(groups) = irradiance::fixed_groups(hash) {
                    let bracket = probe.filter(|&(index, target, ..)| index == k && target == hash);
                    let before = window.sampled;
                    window.add(marks, t, k, groups, bracket.map(|b| b.2));
                    if window.sampled != before && let Some((_, _, [start, end], Some(binding))) = bracket {
                        window.links += 1;
                        window.linked.get_or_insert((binding, end - start));
                    }
                }
            }
            if let Some(mix) = mix.as_deref_mut() {
                mix.add(mark, focus.is_some(), ticks);
            }
            let s = match totals.by_name.get_mut(mark.name.as_ref()) {
                Some(s) => s,
                None => totals.by_name.entry(mark.name.as_ref().to_owned()).or_default(),
            };
            s.stretch(ticks, mark.work());
            k += 1;
        }
        *totals.phases.entry(scope).or_default() += phase_ticks;
    }
}

/// The name of the time on a queue between its lists ([`between`]).
const BETWEEN: &str = "between lists";

/// A list landed on a host queue: its first and last timestamp, how it was
/// sent, and the name of its last mark.
struct Span {
    start: u64,
    end: u64,
    sent: Sending,
    last: Cow<'static, str>,
}

/// A host queue's lists landed since the last report, and of those before
/// the one that reached furthest: its last timestamp, its last mark and
/// its submission.
struct Spans {
    spans: Vec<Span>,
    reach: u64,
    last: Cow<'static, str>,
    submission: u64,
}

/// [`Spans`] per host queue.
static SPANS: [Mutex<Spans>; 2] =
    [const { Mutex::new(Spans { spans: Vec::new(), reach: 0, last: Cow::Borrowed(""), submission: 0 }) }; 2];

/// The time on a host queue that no landed list's timestamps cover
/// ([`between`]).
#[derive(Default)]
struct Gaps {
    all: Sum,
    /// Between two lists of one submission.
    inside: Sum,
    /// Before a submission's first list, until the submission was sent:
    /// the queue had nothing to run.
    unsent: Sum,
    /// Before a submission's first list, from when it was sent; and by the
    /// waits put on the queue ahead of the submission (`WAIT_` bits).
    sent: Sum,
    sent_behind: [Sum; 8],
    /// Of `sent_behind`, the stretches before a submission sent less than
    /// [`SENT_LATE_MS`] before the list ahead of it ended, or after: what
    /// the queue was told to wait for may still have been running.
    sent_late: [Sum; 8],
    /// By the same waits: how long a submission had been sent when the
    /// list ahead of it ended, of those sent before that.
    sent_lead: [Sum; 8],
    /// Before a submission's first list, when it was sent not read.
    unknown: Sum,
    /// `inside` and `sent`, by the last kind of work before the stretch.
    after: std::collections::HashMap<String, Sum>,
}

impl Sum {
    fn add(&mut self, ticks: u64) {
        if ticks > 0 {
            self.stretches += 1;
            self.ticks += ticks;
            self.longest = self.longest.max(ticks);
        }
    }
}

/// A submission sent less than this before the list ahead of it ended is
/// counted apart ([`Gaps`]): the copies and the other queue's work it was
/// put behind are sent just ahead of it, and take about this long or less.
const SENT_LATE_MS: u64 = 1;

/// The time on host queue `queue` since the last report that no landed
/// list's timestamps cover: each stretch from the end of one list to the
/// start of the next, in the order of their timestamps, by how the next
/// came to the queue ([`Gaps`]). The clock at a send is read on the
/// sending thread before the call that sends, so what the host's own
/// queueing of the call takes counts as time the queue had the list.
/// `late`: [`SENT_LATE_MS`] in the queue's ticks.
fn between(queue: usize, late: u64) -> Gaps {
    let mut spans = SPANS[queue].lock().unwrap_or_else(|e| e.into_inner());
    let mut landed = std::mem::take(&mut spans.spans);
    landed.sort_unstable_by_key(|s| s.start);
    let mut gaps = Gaps::default();
    for s in landed {
        if spans.reach != 0 && s.start > spans.reach {
            let gap = s.start - spans.reach;
            gaps.all.add(gap);
            let had = if s.sent.submission != 0 && s.sent.submission == spans.submission {
                gaps.inside.add(gap);
                gap
            } else if s.sent.clock == 0 {
                gaps.unknown.add(gap);
                0
            } else {
                let cut = s.sent.clock.clamp(spans.reach, s.start);
                gaps.unsent.add(cut - spans.reach);
                gaps.sent.add(s.start - cut);
                let behind = usize::from(s.sent.behind & 7);
                gaps.sent_behind[behind].add(s.start - cut);
                let lead = spans.reach.saturating_sub(s.sent.clock);
                gaps.sent_lead[behind].add(lead);
                if lead < late {
                    gaps.sent_late[behind].add(s.start - cut);
                }
                s.start - cut
            };
            if had > 0 {
                match gaps.after.get_mut(spans.last.as_ref()) {
                    Some(sum) => sum.add(had),
                    None => gaps.after.entry(spans.last.as_ref().to_owned()).or_default().add(had),
                }
            }
        }
        if s.end >= spans.reach {
            (spans.reach, spans.last, spans.submission) = (s.end, s.last, s.sent.submission);
        }
    }
    gaps
}

/// With `LARP_CARD_TIMES`, behind the frame line: the card's time since
/// the last report by what ran, over the frames presented since. Per queue the sum of all
/// stretches a frame and the marks full lists did not take; then the
/// heaviest forty kinds of both queues with their milliseconds a frame,
/// stretches a frame and longest stretch, the time between lists
/// ([`between`]) among them but not in the queue's sum (all of it, its
/// parts, what the lists' read-backs took by those measured, and on the
/// graphics queue the three heaviest kinds of work that the time a list
/// was the queue's and not begun followed); then the draws
/// summed over all pipelines by the program of their last stage, the
/// heaviest thirty.
pub(crate) fn report() {
    if !times() {
        return;
    }
    crate::texevents::view_ages();
    crate::poolheap::probe_report();
    irradiance::report_coverage(crate::frame::current());
    detail::coverage(crate::frame::current());
    let folded = crate::barriers::take_folded();
    if folded > 0 {
        tracing::info!(frame = crate::frame::current(), folded, "gpu duplicate global barriers");
    }
    let frames = FRAMES.swap(0, Ordering::Relaxed).max(1) as f64;
    let mut all: Vec<(f64, f64, f64, String)> = Vec::new();
    let mut queues = [(0.0, 0); 2];
    // The draws again by the program of their last stage: one pixel
    // program is in many pipelines, each too light for the forty.
    let mut last_stage: std::collections::HashMap<String, f64> = Default::default();
    // Per queue, by the waits put on it: how its submissions stood.
    let mut stood: Vec<String> = Vec::new();
    // The kinds that dispatched: their ms a frame and what they dispatched.
    let mut dispatching: Vec<(f64, Work, String)> = Vec::new();
    for queue in 0..2 {
        let hz = crate::host::host_if_initialized()
            .and_then(|h| h.queue_clock(queue))
            .map(|(_, hz)| hz)
            .filter(|&hz| hz != 0);
        let gaps = between(queue, hz.map_or(0, |hz| hz * SENT_LATE_MS / 1000));
        let Some(Totals { by_name: sums, irradiance, mut phases, focus, mix, detail }) = SUMS[queue].lock().unwrap_or_else(|e| e.into_inner()).take() else {
            continue;
        };
        let Some(hz) = hz else {
            continue;
        };
        let ms = |ticks: u64| ticks as f64 * 1e3 / hz as f64;
        irradiance::report(queue, &irradiance, ms);
        queues[queue] = (sums.values().map(|s| ms(s.ticks)).sum::<f64>() / frames, sums.len());
        // Report only once per existing window and queue. These are
        // subdivisions of the same timestamps as the by-program totals.
        let zones_per_frame = sums.values().map(|s| s.stretches).sum::<u64>() as f64 / frames;
        let frame = crate::frame::current();
        for ((scope, program), (cost, window)) in focus {
            window.report(frame, queue, scope.unwrap_or("unscoped"), program, ms);
            tracing::info!(frame, queue, program,
                phase = scope.unwrap_or("unscoped"), ms_per_frame = ms(cost.ticks) / frames,
                frames, dispatches = cost.work.dispatches, indirect = cost.work.indirect,
                direct_groups = cost.work.groups, stretches = cost.stretches,
                max_stretch_ms = ms(cost.longest),
                "gpu program window");
        }
        if !larp_tracy::ON {
            for (i, costs) in detail.iter().enumerate() {
                costs.report(frame, queue, i, ms);
            }
            for (phase, costs) in GROUPED_PHASES.into_iter().zip(&mix) {
                if phases.contains_key(&Some(phase)) {
                    costs.report(frame, queue, phase, frames, ms);
                }
            }
        }
        let outside = phases.remove(&None).unwrap_or(0);
        let mut named: Vec<_> = phases.into_iter().filter_map(|(name, ticks)| Some((name?, ticks))).collect();
        named.sort_unstable_by_key(|&(name, ticks)| (std::cmp::Reverse(ticks), name));
        let passes = named.iter().map(|(name, ticks)| format!("{name}={:.4}", ms(*ticks) / frames))
            .collect::<Vec<_>>().join("|");
        tracing::info!(frame, queue, frames, queue_ms = queues[queue].0,
            zones_per_frame, unscoped_ms = ms(outside) / frames, passes = passes.as_str(), "gpu phase window");

        let tag = ["", " (compute queue)"][queue];
        for (name, s) in &sums {
            if s.work.dispatches > 0 {
                dispatching.push((ms(s.ticks) / frames, s.work, format!("{name}{tag}")));
            }
            if let Some(programs) = name.strip_prefix(DRAWS) {
                let last = programs.rsplit(" + ").next().unwrap_or(programs);
                *last_stage.entry(last.to_owned()).or_default() += ms(s.ticks) / frames;
            }
        }
        all.extend(
            sums.into_iter()
                .map(|(name, s)| (ms(s.ticks) / frames, s.stretches as f64 / frames, ms(s.longest), format!("{name}{tag}"))),
        );
        let mut gap = |s: Sum, name: String| {
            if s.stretches > 0 {
                all.push((ms(s.ticks) / frames, s.stretches as f64 / frames, ms(s.longest), name));
            }
        };
        gap(gaps.all, format!("{BETWEEN}{tag}"));
        gap(gaps.inside, format!("{BETWEEN}: lists of one submission{tag}"));
        gap(gaps.unsent, format!("{BETWEEN}: a submission not yet sent{tag}"));
        gap(gaps.sent, format!("{BETWEEN}: a submission sent and not begun{tag}"));
        for (behind, s) in gaps.sent_behind.into_iter().enumerate() {
            if s.stretches > 0 {
                let (late, lead) = (gaps.sent_late[behind], gaps.sent_lead[behind]);
                stood.push(format!(
                    "{}{tag} {:.3} ms in {:.1} stretches, of them {:.3} ms in {:.1} before a submission sent under \
                     {SENT_LATE_MS} ms before the list ahead of it ended or after; {:.1} were sent before that, by {:.2} \
                     ms on average and {:.2} at most",
                    behind_name(behind as u8),
                    ms(s.ticks) / frames,
                    s.stretches as f64 / frames,
                    ms(late.ticks) / frames,
                    late.stretches as f64 / frames,
                    lead.stretches as f64 / frames,
                    ms(lead.ticks) / lead.stretches.max(1) as f64,
                    ms(lead.longest),
                ));
            }
            gap(s, format!("{BETWEEN}: a submission sent and not begun, {}{tag}", behind_name(behind as u8)));
        }
        gap(gaps.unknown, format!("{BETWEEN}: when a submission was sent not read{tag}"));
        // What the read-backs of all the lists took, by those measured.
        let mut read = std::mem::take(&mut *READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()));
        (read.ticks, read.stretches) = (read.ticks * PROBE_EVERY, read.stretches * PROBE_EVERY);
        gap(read, format!("{BETWEEN}: the lists' read-backs of their timestamps, by one in {PROBE_EVERY} measured{tag}"));
        if queue == crate::queues::GRAPHICS {
            let mut after: Vec<(String, Sum)> = gaps.after.into_iter().collect();
            after.sort_by_key(|(_, s)| std::cmp::Reverse(s.ticks));
            for (name, s) in after.into_iter().take(3) {
                gap(s, format!("{BETWEEN}: a list the queue had and not begun, after {name}"));
            }
        }
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let heaviest: Vec<String> =
        all.iter().take(40).map(|(ms, n, longest, name)| format!("{name} {ms:.3} ({n:.1}, {longest:.3})")).collect();
    let mut last_stage: Vec<(String, f64)> = last_stage.into_iter().collect();
    last_stage.sort_by(|a, b| b.1.total_cmp(&a.1));
    let draws: Vec<String> = last_stage.iter().take(30).map(|(name, ms)| format!("{name} {ms:.3}")).collect();
    tracing::info!(
        "the card's time by what ran (LARP_CARD_TIMES), per frame over {frames:.0} frames: graphics queue {:.2} ms in {} kinds, compute \
         queue {:.2} ms in {} kinds, {:.1} marks not taken (list full); the heaviest as ms a frame (stretches a \
         frame, the longest stretch in ms): {}; the draws of all pipelines by their last stage's program (the pixel \
         program where there is one), the heaviest thirty of {} as ms a frame: {}",
        queues[0].0,
        queues[0].1,
        queues[1].0,
        queues[1].1,
        FULL.swap(0, Ordering::Relaxed) as f64 / frames,
        heaviest.join("; "),
        last_stage.len(),
        draws.join("; ")
    );
    if !dispatching.is_empty() {
        // Animation work can fall below the top thirty during a cut.
        // Count it at report time, without inserting dispatch timestamps.
        let mut work = [0u64; 6];
        for (_, w, name) in &dispatching {
            if let Some(i) = animation_stage(name) {
                work[i * 2] += w.dispatches;
                work[i * 2 + 1] += w.groups;
            }
        }
        tracing::info!(frames, pose = work[0], pose_groups = work[1],
            style = work[2], style_groups = work[3], matrices = work[4], matrix_groups = work[5],
            "animation work per window, groups exclude indirect");
        dispatching.sort_by(|a, b| b.0.total_cmp(&a.0));
        let heaviest: Vec<String> =
            dispatching.iter().take(30).map(|(ms, w, name)| dispatch_entry(name, *ms, *w, frames)).collect();
        tracing::info!(
            "the dispatches by what ran (LARP_CARD_TIMES), per frame over {frames:.0} frames, the heaviest thirty of {} \
             kinds that dispatched as ms a frame (dispatches a frame, of them indirect, thread groups a frame of the \
             direct ones, and where none was indirect the microseconds a thread group): {}",
            dispatching.len(),
            heaviest.join("; ")
        );
    }
    crate::framewaits::report(frames);
    crate::submitgap::report(frames);
    crate::tablefill::report(frames);
    crate::descriptor::stage::ways::report(frames);
    if !stood.is_empty() {
        tracing::info!(
            "the time submissions stood sent and not begun (LARP_CARD_TIMES), per frame over {frames:.0} frames, by the \
             waits put on their queue ahead of them: {}",
            stood.join("; ")
        );
    }
}

fn animation_stage(name: &str) -> Option<usize> {
    let name = name.strip_suffix(" (compute queue)").unwrap_or(name);
    let key = name.strip_prefix("compute ").or_else(|| name.strip_suffix(']')?.rsplit_once(" [compute ").map(|(_, s)| s))?;
    ["da1656ad2910e4c7", "269b802f878c24e1", "f8425d3c03df62a0"].iter()
        .position(|&program| key == program)
}

#[test]
fn test40_animation_stages_require_the_whole_compute_name() {
    assert_eq!(animation_stage("compute da1656ad2910e4c7 (compute queue)"), Some(0));
    assert_eq!(animation_stage("compute f8425d3c03df62a0"), Some(2));
    assert_eq!(animation_stage("compute 269b802f878c24e1"), Some(1));
    assert_eq!(animation_stage("compute 269b802f878c24e10"), None);
    assert_eq!(animation_stage("Pose [compute da1656ad2910e4c7] (compute queue)"), Some(0));
    assert_eq!(animation_stage("compute da1656ad2910e4c7 + pixel"), None);
    assert_eq!(animation_stage("pixel da1656ad2910e4c7"), None);
}

/// One kind's entry in the report's dispatches line: `ms` a frame of its
/// stretches, which hold `w` over `frames` frames.
fn dispatch_entry(name: &str, ms: f64, w: Work, frames: f64) -> String {
    let per_group = if w.indirect == 0 && w.groups > 0 {
        format!(", {:.3} us a group", ms * frames * 1e3 / w.groups as f64)
    } else {
        String::new()
    };
    format!(
        "{name} {ms:.3} ({:.1} dispatches, {:.1} indirect, {:.1} groups{per_group})",
        w.dispatches as f64 / frames,
        w.indirect as f64 / frames,
        w.groups as f64 / frames,
    )
}

/// What the name of a graphics pipeline's work starts with ([`pipeline`];
/// [`report`] finds the draws by it).
const DRAWS: &str = "draws: ";

/// What a pipeline's work goes under: its programs, each by [`program`]
/// and joined by " + ". Made once per pipeline and kept.
pub(crate) fn pipeline(p: &crate::pipeline::host::HostPipeline) -> Cow<'static, str> {
    Cow::Borrowed(p.card_name.get_or_init(|| {
        let programs: Vec<Cow<'static, str>> = p.stages.iter().map(|s| program(s.shader.stage, &s.shader.hash)).collect();
        let text = match (p.compute, programs.is_empty()) {
            (true, true) => "dispatches".to_owned(),
            (true, false) => programs.join(" + "),
            (false, true) => "draws".to_owned(),
            (false, false) => format!("{DRAWS}{}", programs.join(" + ")),
        };
        Box::leak(text.into_boxed_str())
    }))
}

/// A program's name in a mark: the name the names file gives its hash
/// (`LARP_SHADER_NAMES`: a file of lines `hash<TAB>name`, read once),
/// else its stage and hash. With the sums on, the stage and hash follow a
/// name: the sums are read to find a program by.
pub(crate) fn program(stage: &str, hash: &str) -> Cow<'static, str> {
    static NAMES: OnceLock<std::collections::HashMap<String, String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let text = std::env::var_os("LARP_SHADER_NAMES").and_then(|path| std::fs::read_to_string(path).ok());
        text.iter()
            .flat_map(|t| t.lines())
            .filter_map(|line| {
                let mut columns = line.split('\t');
                let (hash, name) = (columns.next()?, columns.next()?);
                (!name.is_empty()).then(|| (hash.to_owned(), name.to_owned()))
            })
            .collect()
    });
    match names.get(hash) {
        Some(name) if times() => Cow::Owned(format!("{name} [{stage} {hash}]")),
        Some(name) => Cow::Owned(name.clone()),
        None => Cow::Owned(format!("{stage} {hash}")),
    }
}

#[cfg(test)]
mod name_tests {
    use super::{AFTER_UPSCALER, START};
    use crate::ffx::Library;

    /// The card's time is summed by a mark's name: two kinds of work under
    /// one name are one row, and a name changed changes the rows a report
    /// is read by.
    #[test]
    fn the_upscalers_and_the_work_around_them_have_card_names_of_their_own() {
        let names = [
            START,
            crate::dlss::CARD_UPSCALING,
            crate::fsr::card_name(Library::Amd),
            crate::fsr::card_name(Library::Ditto),
            crate::dlssfg::CARD_INPUTS,
            AFTER_UPSCALER,
            crate::hudless::CARD_COPY,
        ];
        let wanted = [
            "list start, before a draw or dispatch",
            "layer: DLSS upscaling",
            "layer: FSR upscaling",
            "layer: DittoSR upscaling",
            "layer: frame generation's copies of depth and motion vectors",
            "the title's work behind its upscaler dispatch",
            "layer: frame generation's copy of the colour without the interface",
        ];
        assert_eq!(names, wanted);
    }
}

#[cfg(test)]
mod owner_landed_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COMMON, ID3D12CommandAllocator, ID3D12Fence,
    };

    const NOTHING: &str = "test: nothing recorded";
    const FIRST: &str = "test: the first copies";
    const SECOND: &str = "test: the second copies";
    const REFUSED: &str = "test: a mark past the list's two";
    const UNSENT: &str = "test: a list not sent";
    const UNLANDED: &str = "test: a run not landed";

    /// The bytes of each buffer the copies read and write.
    const BYTES: u64 = 256 << 20;

    /// A buffer of [`BYTES`] on the card.
    fn buffer(host: &crate::host::Host) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        let state = D3D12_RESOURCE_STATE_COMMON;
        // SAFETY: plain object creation.
        unsafe {
            host.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut made,
            )
        }
        .expect("a buffer on the card");
        made.expect("a buffer on the card")
    }

    /// The sum under `name` on the graphics queue, if a list landed one.
    fn summed(name: &str) -> Option<Sum> {
        let sums = SUMS[crate::queues::GRAPHICS].lock().unwrap();
        sums.as_ref().and_then(|sums| sums.by_name.get(name).copied())
    }

    /// With a D3D12 device and the sums on (the switch is read once, so it
    /// is set for the whole process):
    /// `LARP_CARD_TIMES=1 <larp-gpu test binary> --ignored owner_landed`.
    /// Without the switch nothing is taken and there is nothing to check.
    #[test]
    #[ignore = "requires a D3D12 device and LARP_CARD_TIMES=1"]
    fn a_list_its_owner_lands_is_summed_stretch_by_stretch_under_its_names() {
        if !times() {
            eprintln!("skipped: LARP_CARD_TIMES is not set, so no list takes timestamps");
            return;
        }
        let host = crate::host::host().expect("a D3D12 device");
        // SAFETY: plain object creation.
        let (allocator, list, fence) = unsafe {
            let allocator: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (allocator, list, fence)
        };
        let (from, to) = (buffer(host), buffer(host));
        let copies = || {
            for _ in 0..4 {
                // SAFETY: an open list and two live buffers of this size.
                unsafe { list.CopyBufferRegion(&to, 0, &from, 0, BYTES) };
            }
        };
        let open = || {
            // SAFETY: the list's last run is over, or it never ran.
            unsafe {
                allocator.Reset().unwrap();
                list.Reset(&allocator, None).unwrap();
            }
        };
        let run = |value: u64| {
            // SAFETY: an open list, closed before it runs; our fence.
            unsafe { list.Close().unwrap() };
            host.run_own(&list, &fence, value).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            // SAFETY: our fence.
            while unsafe { fence.GetCompletedValue() } < value {
                assert!(std::time::Instant::now() < until, "the list did not run");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let mut marks = OwnerLanded::default();

        // Work behind the second mark only; a third mark is not taken but
        // counted (other tests' lists may count theirs meanwhile).
        open();
        marks.begin(&list, NOTHING);
        marks.mark(&list, FIRST);
        copies();
        let full = FULL.load(Ordering::Relaxed);
        marks.mark(&list, REFUSED);
        assert!(FULL.load(Ordering::Relaxed) > full);
        marks.close(host, &list);
        run(1);
        marks.landed();

        // A run that is not landed: the list's next run drops its marks.
        open();
        marks.begin(&list, UNLANDED);
        marks.close(host, &list);
        run(2);

        // Work behind the first mark; the same name again is no mark; a
        // second landing of one run adds nothing.
        open();
        marks.begin(&list, SECOND);
        copies();
        marks.mark(&list, SECOND);
        marks.close(host, &list);
        run(3);
        marks.landed();
        marks.landed();

        // A list closed and not sent lands nothing.
        open();
        marks.begin(&list, UNSENT);
        marks.close(host, &list);
        // SAFETY: an open list.
        unsafe { list.Close().unwrap() };
        marks.not_sent();
        marks.landed();

        let (first, second) = (summed(FIRST).expect(FIRST), summed(SECOND).expect(SECOND));
        let nothing = summed(NOTHING).expect(NOTHING);
        eprintln!(
            "ticks: {NOTHING} {}, {FIRST} {}, {SECOND} {}",
            nothing.ticks, first.ticks, second.ticks
        );
        assert_eq!(
            (first.stretches, second.stretches, nothing.stretches),
            (1, 1, 1)
        );
        assert!(first.ticks > 0 && second.ticks > 0);
        // The control: a stretch holds the work behind its own mark only.
        assert!(nothing.ticks < first.ticks / 100);
        for name in [REFUSED, UNSENT, UNLANDED] {
            assert!(summed(name).is_none(), "{name}");
        }
    }
}

#[cfg(test)]
mod work_tests {
    use super::{Activity, Mark, SUMS, Work, dispatch_entry, sum};
    use std::borrow::Cow;

    fn mark(name: &'static str, groups: &[Option<u64>]) -> Mark {
        let mut work = Work::default();
        for &g in groups {
            work.add(g);
        }
        Mark { scope: None, name: Cow::Borrowed(name), activity: Activity::Dispatch(work) }
    }

    /// A program's dispatches are summed by the name its stretches go
    /// under, over lists, with the groups of the direct ones only: what a
    /// report divides that name's time by.
    #[test]
    fn dispatches_count_under_the_stretch_that_holds_their_time() {
        let marks = [
            mark("compute a", &[Some(4), Some(6)]),
            mark("draws: b", &[]),
            mark("compute a", &[None, Some(u64::MAX)]),
        ];
        sum(1, &marks, &[0, 10, 20, 30], None);
        let sums = SUMS[1].lock().unwrap().take().unwrap().by_name;
        assert_eq!(sums["draws: b"].work, Work::NONE, "a kind that dispatched nothing has no work");
        // Its time and its dispatches are one entry, taken by a report at once.
        let a = sums["compute a"];
        assert_eq!((a.stretches, a.ticks), (2, 20));
        assert_eq!(a.work, Work { dispatches: 4, indirect: 1, groups: u64::MAX });
    }

    #[test]
    fn a_kind_with_an_indirect_dispatch_has_no_time_a_group() {
        let mut direct = Work::default();
        direct.add(Some(1000));
        direct.add(Some(1000));
        assert_eq!(
            dispatch_entry("compute a", 2.0, direct, 2.0),
            "compute a 2.000 (1.0 dispatches, 0.0 indirect, 1000.0 groups, 2.000 us a group)"
        );
        let mut mixed = direct;
        mixed.add(None);
        assert_eq!(
            dispatch_entry("compute a", 2.0, mixed, 2.0),
            "compute a 2.000 (1.5 dispatches, 0.5 indirect, 1000.0 groups)"
        );
    }
}
