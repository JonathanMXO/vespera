//! Diagnostics for three animation programs and their workspace. A request here has a host
//! pipeline. Earlier misses may identify a single title compute shader.
//! Never ask for a pipeline just for diagnostics: that can start a compilation.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use super::{HostList, HostPipeline, scene_inputs};

const N: usize = 3;

// No log per command. Each kind of observation has its own high-water
// mark: commands may be recorded concurrently and submitted much later.
#[derive(Default)]
struct Activity {
    count: AtomicU64,
    last: AtomicU64,
}

impl Activity {
    fn add(&self, i: usize, step: &'static str, n: u64) -> bool {
        let frame = crate::frame::current();
        self.count.fetch_add(n, Relaxed);
        let previous = self.last.fetch_max(frame, Relaxed);
        if previous != 0 && frame.saturating_sub(previous) > 20 {
            tracing::info!(frame, previous, empty = frame - previous - 1, program = scene_inputs::PROGRAMS[i],
                step, "animation dispatch gap");
        }
        frame / 32 > previous / 32 || frame.saturating_sub(previous) > 20
    }
}

#[derive(Clone, Copy)]
pub(super) enum Reject {
    Arguments, Counter, Signature, Clamp, Structures, Tables, Memory, Structure, Zeros,
    Positions, RtCounts, UavHeap, UavSlot,
}

#[derive(Clone, Copy)]
pub(super) enum Missing {
    RootWord, Table, Srv, Cbv, Uav, Heap,
}

#[derive(Default)]
struct Stats {
    // [direct, indirect], separate from requests with a usable host pipeline.
    last_prebind_miss: AtomicU64,
    pending: [AtomicU64; 2],
    unavailable: [AtomicU64; 2],
    skipped: [AtomicU64; 2],
    asked: Activity,
    recorded: Activity,
    sent: Activity,
    indirect: AtomicU64,
    indirect_recorded: AtomicU64,
    counted: AtomicU64,
    multi: AtomicU64,
    recovered_uav: AtomicU64,
    with_output: AtomicU64,
    input_from: [AtomicU64; N],
    other_copy: [AtomicU64; N],
    workspace_reads: AtomicU64,
    workspace_writes: AtomicU64,
    indirect_from: [AtomicU64; N],
    rejected: [AtomicU64; Reject::UavSlot as usize + 1],
    missing: [AtomicU64; Missing::Heap as usize + 1],
    tables_seen: AtomicU64,
    wide: AtomicU64,
    null_slots: AtomicU64,
    last_null: AtomicU64,
    zero: AtomicU64,
    compute: AtomicU64,
    replay: AtomicU64,
    abandoned: AtomicU64,
}

static STATS: std::sync::LazyLock<[Stats; N]> = std::sync::LazyLock::new(Default::default);

// Selection on the title list precedes any request for a host pipeline.
// Include an initial PSO on list creation/reset. Reuse of a PSO without
// a new selection is normal. These marks do not count dispatches.
static SELECTED: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

// Follows the actual title draw state across host list cuts. A repeated
// request with no intervening SetPipeline is not a new selection.
pub(super) struct Selection {
    frame: u64,
    initial: bool,
    previous_list: Option<u64>,
}

impl Selection {
    // No usable request observed through this State. Earlier pipeline
    // misses remain possible. Do not log every redundant setter.
    pub(super) fn end(self, reason: &'static str) {
        if self.previous_list.is_some() { return }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let frame = crate::frame::current();
        let window = frame / 32 + 1;
        if NEXT.load(Relaxed) < window && NEXT.fetch_max(window, Relaxed) < window {
            tracing::info!(frame, sample_us = crate::host::now_us(), thread = crate::host::thread_id(),
                program = scene_inputs::PROGRAMS[2], selection_frame = self.frame, initial = self.initial,
                reason, "matrix selection without observed request");
        }
    }
}

pub(super) fn selected(pipeline: super::This, initial: bool) -> Option<Selection> {
    if crate::cardzones::times()
        && let Some(i) = crate::pipeline::compute_index(pipeline, &scene_inputs::PROGRAMS[..N])
    {
        let frame = crate::frame::current();
        SELECTED[i].fetch_max(frame, Relaxed);
        if i == 2 { return Some(Selection { frame, initial, previous_list: None }); }
    }
    None
}

// Allocate identifiers only for observed exits or sampled commands. One
// atomic pairs an exit ticket with its phase. A late send cannot complete
// another ticket, even if both requests fell in the same CPU token.
static RETURN: AtomicU64 = AtomicU64::new(0);
const ASKED: u64 = 1;
const RECORDED: u64 = 2;
const SENT: u64 = 3;
const FAILED: u64 = 4;
const ZERO: u64 = 5;
const RESET: u64 = 6;
const REPLACED: u64 = 7;

fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Relaxed)
}

pub(crate) fn arm_return() -> u64 {
    let id = ticket();
    RETURN.store(id << 3, Relaxed);
    id
}

// Only the scene sampler arms/closes a ticket, under FOLLOWED. An upload
// thread can still advance its phase. Use the value actually removed, and
// never clear a different ticket or a pending command without a boundary.
pub(crate) fn finish_return(trace_id: u64, force: bool) -> Option<&'static str> {
    let word = RETURN.fetch_update(Relaxed, Relaxed, |word| {
        let terminal = matches!(word & 7, SENT | FAILED | ZERO | RESET | REPLACED);
        (word != 0 && word >> 3 == trace_id && (force || terminal)).then_some(0)
    }).ok()?;
    Some(match word & 7 {
        ASKED => "asked", RECORDED => "recorded", SENT => "sent",
        FAILED => "failed", ZERO => "zero", RESET => "reset", REPLACED => "replaced",
        _ => "waiting",
    })
}

fn advance_ticket(trace_id: u64, from: u64, to: u64) {
    let key = trace_id << 3;
    let _ = RETURN.compare_exchange(key | from, key | to, Relaxed, Relaxed);
}

pub(super) fn awaiting_send(trace_id: u64) -> bool {
    RETURN.load(Relaxed) == ((trace_id << 3) | RECORDED)
}

fn claim_return() -> Option<u64> {
    let word = RETURN.load(Relaxed);
    let after_end = word != 0 && word & 7 == 0
        && RETURN.compare_exchange(word, word | ASKED, Relaxed, Relaxed).is_ok();
    after_end.then_some(word >> 3)
}

fn matrix_request(list: u64, selection: &mut Option<Selection>, periodic: bool, indirect: bool,
    claim: Option<u64>) -> u64 {
    let selected = selection.as_mut().map(|s| (s.frame, s.previous_list.replace(list), s.initial));
    let after_end = claim.is_some();
    if !after_end && !periodic { return 0 }
    let trace_id = claim.unwrap_or_else(ticket);
    tracing::info!(frame = crate::frame::current(), sample_us = crate::host::now_us(),
        thread = crate::host::thread_id(), program = scene_inputs::PROGRAMS[2], trace_id,
        list, after_end, indirect, selection_frame = ?selected.map(|s| s.0),
        initial = ?selected.map(|s| s.2), previous_request_list = ?selected.and_then(|s| s.1),
        "matrix command request");
    trace_id
}

fn outcome(trace_id: u64, step: &'static str, queue: Option<usize>) {
    tracing::info!(frame = crate::frame::current(), sample_us = crate::host::now_us(),
        thread = crate::host::thread_id(), trace_id, step, ?queue, "matrix command outcome");
}

pub(crate) fn pose_and_matrix_requests() -> [u64; 2] {
    [0, 2].map(|i| STATS[i].asked.last.load(Relaxed))
}

pub(crate) fn selection_tokens() -> [u64; N] {
    SELECTED.each_ref().map(|v| v.load(Relaxed))
}

// CPU tokens, sampled independently. Never wait for a submission, and
// never treat a missing first observation (zero) as a scene start.
pub(crate) fn last_tokens() -> [[u64; 3]; N] {
    std::array::from_fn(|stage| {
        let s = &STATS[stage];
        [s.asked.last.load(Relaxed), s.recorded.last.load(Relaxed), s.sent.last.load(Relaxed)]
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Early {
    NoList, Skipped, Builder, NoPipeline, WrongKind, IndirectBuffer, UnknownLayout, ComplexSignature, ZeroMax, InvalidStride,
    NullList, IndirectNoList, IndirectNullList, Unset, Pending, Unavailable, Unmatched, SetWithoutList,
}

static EARLY: [AtomicU64; Early::SetWithoutList as usize + 1] = [const { AtomicU64::new(0) }; Early::SetWithoutList as usize + 1];

pub(crate) fn no_list(null: bool, indirect: bool) {
    early(Early::NoList);
    if null { early(Early::NullList); }
    if indirect {
        early(Early::IndirectNoList);
        if null { early(Early::IndirectNullList); }
    }
}

// Count known empty direct calls without resolving a host pipeline.
// They no longer contribute to asked, recorded, sent or output coverage.
pub(super) fn empty_dispatch(this: super::This) {
    if crate::cardzones::times()
        && let Some(i) = crate::pipeline::compute_index(this, &scene_inputs::PROGRAMS[..N])
    {
        STATS[i].zero.fetch_add(1, Relaxed);
    }
}

pub(super) fn before_bind(this: super::This, indirect: bool, reason: Early) {
    if !crate::cardzones::times() { return }
    early(reason);
    let Some(i) = crate::pipeline::compute_index(this, &scene_inputs::PROGRAMS[..N]) else {
        early(Early::Unmatched);
        return;
    };
    let s = &STATS[i];
    let counts = match reason {
        Early::Pending => &s.pending,
        Early::Unavailable => &s.unavailable,
        Early::Skipped => &s.skipped,
        _ => return,
    };
    s.last_prebind_miss.fetch_max(crate::frame::current(), Relaxed);
    counts[indirect as usize].fetch_add(1, Relaxed);
}

pub(super) fn pipeline_miss(this: super::This, indirect: bool, miss: crate::pipeline::PipelineMiss) {
    use crate::pipeline::PipelineMiss;
    early(Early::NoPipeline);
    match miss {
        PipelineMiss::Unset => early(Early::Unset),
        PipelineMiss::Pending => before_bind(this, indirect, Early::Pending),
        PipelineMiss::Unavailable => before_bind(this, indirect, Early::Unavailable),
    }
}

pub(crate) fn early(reason: Early) {
    if crate::cardzones::times() {
        EARLY[reason as usize].fetch_add(1, Relaxed);
    }
}

// Carried by the HostList, not the title list or an address that can be
// recycled. Each part of a split title list owns the commands it recorded.
#[derive(Default)]
pub(crate) struct OnList {
    counts: [AtomicU32; N],
    submitted: AtomicBool,
    pub(super) pixel_list: AtomicU64,
    // One pending sample per list. First submission consumes it.
    matrix_trace: AtomicU64,
    pub(super) reader_trace: AtomicU64,
}

impl OnList {
    fn finish_reader(&self, phase: &'static str, queue: Option<usize>) {
        if self.reader_trace.load(Relaxed) == 0 { return }
        let trace_id = self.reader_trace.swap(0, Relaxed);
        if trace_id != 0 {
            tracing::info!(frame = crate::frame::current(), sample_us = crate::host::now_us(),
                thread = crate::host::thread_id(), trace_id, reader_phase = phase, ?queue,
                "matrix output: copy observation");
        }
    }

    pub(crate) fn sent(&self, queue: usize) {
        if self.matrix_trace.load(Relaxed) != 0 {
            let id = self.matrix_trace.swap(0, Relaxed);
            if id != 0 {
                advance_ticket(id, RECORDED, SENT);
                outcome(id, "sent", Some(queue));
            }
        }
        self.finish_reader("sent", Some(queue));
        let pixel_list = self.pixel_list.load(Relaxed);
        if pixel_list != 0 { scene_inputs::pixel_sent(pixel_list, queue); }
        let mut replay = None;
        for (i, count) in self.counts.iter().enumerate() {
            let n = u64::from(count.load(Relaxed));
            if n == 0 { continue }
            let stats = &STATS[i];
            if *replay.get_or_insert_with(|| self.submitted.swap(true, Relaxed)) {
                stats.replay.fetch_add(n, Relaxed);
            }
            if queue == crate::queues::COMPUTE {
                stats.compute.fetch_add(n, Relaxed);
            }
            stats.sent.add(i, "sent", n);
        }
    }

    pub(crate) fn reset(&self) {
        self.retire("reset_before_send");
    }

    fn retire(&self, why: &'static str) {
        self.finish_reader(why, None);
        if self.matrix_trace.load(Relaxed) != 0 {
            let id = self.matrix_trace.swap(0, Relaxed);
            if id != 0 {
                advance_ticket(id, RECORDED, RESET);
                outcome(id, why, None);
            }
        }
        self.pixel_list.store(0, Relaxed);
        let submitted = self.submitted.swap(false, Relaxed);
        for (i, count) in self.counts.iter().enumerate() {
            let n = count.swap(0, Relaxed);
            if !submitted && n != 0 {
                STATS[i].abandoned.fetch_add(u64::from(n), Relaxed);
            }
        }
    }
}

// Reset drops earlier cut parts outright. recycle() can also drop a
// detached list that never ran, bypassing HostList::clear. A sent list
// has consumed its ticket and a cleared list has zero counts.
impl Drop for OnList {
    fn drop(&mut self) {
        if *self.reader_trace.get_mut() != 0
            || (!*self.submitted.get_mut() && self.counts.iter_mut().any(|n| *n.get_mut() != 0))
        {
            self.retire("discard_before_send");
        }
    }
}

// Only the last observed writable base per program on this recording
// thread. Never hold a resource or publish its address. Matching the
// same copy and byte in a list is evidence of a binding, not a GPU store.
type Base = (u64, u64);

#[derive(Default)]
struct Links {
    list: u64,
    writers: [Option<Base>; N],
    pending: Option<Base>,
    pending_bytes: u64,
    write_bindings: u32,
    reads: u8,
    other_copy: u8,
    workspace: u8,
}

impl Links {
    fn begin(&mut self, list: u64) {
        if self.list != list {
            self.list = list;
            self.writers = [None; N];
        }
        self.pending = None;
        self.write_bindings = 0;
        self.reads = 0;
        self.other_copy = 0;
        self.workspace = 0;
    }

    fn sources(&self, base: Base) -> u8 {
        let mut mask = 0;
        for (i, writer) in self.writers.iter().enumerate() {
            if *writer == Some(base) { mask |= 1 << i; }
        }
        mask
    }
}

thread_local! {
    static LINKS: std::cell::RefCell<Links> = std::cell::RefCell::new(Links::default());
}

// This is the exact allocation verified by the existing residency path.
// Never infer identity from the size alone or assume that a replacement
// at the same address is still that workspace.
static INITIAL_WORKSPACE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
static PRESKIN: AtomicU64 = AtomicU64::new(0);
static LAST_PRESKIN: AtomicU64 = AtomicU64::new(0);

pub(super) fn workspace(id: u64) {
    let _ = INITIAL_WORKSPACE.set(id);
}

pub(super) fn buffer(shadow: &crate::shadow::Shadow, at: u64, bytes: u64, write: bool) {
    if !crate::cardzones::times() { return }
    scene_inputs::buffer_use(shadow, at, bytes, write);
    if scene_inputs::active_animation().is_none() { return }
    let base = (shadow.id(), at);
    LINKS.with_borrow_mut(|links| {
        if INITIAL_WORKSPACE.get() == Some(&base.0) {
            links.workspace |= if write { 2 } else { 1 };
        }
        if write {
            links.write_bindings = links.write_bindings.saturating_add(1);
            links.pending = Some(base);
            links.pending_bytes = bytes;
        } else {
            for (k, writer) in links.writers.iter().enumerate() {
                if let Some((id, address)) = *writer && address == at {
                    if id == base.0 { links.reads |= 1 << k; }
                    else { links.other_copy |= 1 << k; }
                }
            }
        }
    });
}

pub(super) fn recovered() {
    if let Some(i) = scene_inputs::active_animation() {
        STATS[i].recovered_uav.fetch_add(1, Relaxed);
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Probe(Option<usize>, u64);

impl Probe {
    pub(super) fn request(list: &HostList, p: &HostPipeline, indirect: bool,
        selection: &mut Option<Selection>) -> Self {
        if !crate::cardzones::times() { return Self::default() }
        let Some(hash) = p.stages.first().and_then(|s| s.shader.hash.get(..16)) else { return Self::default() };
        if hash == "0e45e59e93b736e4" {
            PRESKIN.fetch_add(1, Relaxed);
            LAST_PRESKIN.fetch_max(crate::frame::current(), Relaxed);
            return Self::default();
        }
        let Some(i) = scene_inputs::PROGRAMS[..N].iter().position(|&h| h == hash) else { return Self::default() };
        LINKS.with_borrow_mut(|links| links.begin(list.id()));
        let claim = if i == 2 { claim_return() } else { None };
        let periodic = STATS[i].asked.add(i, "asked", 1);
        let trace_id = if i == 2 {
            // One send slot per list. A periodic observation must not
            // evict a return awaiting submission. Still update selection
            // history on every request. A fresh exit has priority.
            let sample = periodic && list.animation.matrix_trace.load(Relaxed) == 0;
            matrix_request(list.id(), selection, sample, indirect, claim)
        } else {
            0
        };
        if indirect {
            STATS[i].indirect.fetch_add(1, Relaxed);
        }
        Self(Some(i), trace_id)
    }

    pub(super) fn failed(self) {
        if self.1 != 0 {
            advance_ticket(self.1, ASKED, FAILED);
            outcome(self.1, "not_recorded", None);
        }
    }

    // The host copy may be written on the GPU after recording. Do not
    // inspect CPU bytes to infer how many groups actually ran.
    pub(super) fn indirect(self, args: Base, counter: Option<Base>, max: u32) {
        let Some(i) = self.0 else { return };
        let s = &STATS[i];
        s.indirect_recorded.fetch_add(1, Relaxed);
        if counter.is_some() { s.counted.fetch_add(1, Relaxed); }
        if max > 1 { s.multi.fetch_add(1, Relaxed); }
        LINKS.with_borrow(|links| {
            let mask = links.sources(args) | counter.map_or(0, |base| links.sources(base));
            for k in 0..N {
                if mask & (1 << k) != 0 { s.indirect_from[k].fetch_add(1, Relaxed); }
            }
        });
        crate::pager::late::indirect(args.1 as usize, counter.map(|c| c.1 as usize), i as u8);
    }

    // One logical command even when the host issues it in parts.
    pub(super) fn recorded(self, list: &HostList, zero: bool) {
        let Some(i) = self.0 else { return };
        list.animation.counts[i].fetch_add(1, Relaxed);
        STATS[i].recorded.add(i, "recorded", 1);
        if self.1 != 0 {
            if zero {
                advance_ticket(self.1, ASKED, ZERO);
                outcome(self.1, "zero", None);
            } else {
                advance_ticket(self.1, ASKED, RECORDED);
                let old = list.animation.matrix_trace.swap(self.1, Relaxed);
                if old != 0 {
                    advance_ticket(old, RECORDED, REPLACED);
                    outcome(old, "sample_replaced", None);
                }
                let (output_copy_bytes, write_bindings) = LINKS.with_borrow(|links|
                    (links.pending.map(|(copy, _)| (copy, links.pending_bytes)), links.write_bindings));
                tracing::info!(frame = crate::frame::current(), sample_us = crate::host::now_us(),
                    thread = crate::host::thread_id(), trace_id = self.1, list = list.id(),
                    step = "recorded", ?output_copy_bytes, write_bindings, "matrix command outcome");
            }
        }
        if zero {
            STATS[i].zero.fetch_add(1, Relaxed);
            return;
        }
        LINKS.with_borrow_mut(|links| {
            for k in 0..N {
                if links.reads & (1 << k) != 0 { STATS[i].input_from[k].fetch_add(1, Relaxed); }
                if links.other_copy & (1 << k) != 0 { STATS[i].other_copy[k].fetch_add(1, Relaxed); }
            }
            if links.workspace & 1 != 0 { STATS[i].workspace_reads.fetch_add(1, Relaxed); }
            if links.workspace & 2 != 0 { STATS[i].workspace_writes.fetch_add(1, Relaxed); }
            if i == 2 {
                scene_inputs::matrix_output(links.list, links.pending, links.pending_bytes, self.1);
            }
            if let Some(base) = links.pending {
                links.writers[i] = Some(base);
                STATS[i].with_output.fetch_add(1, Relaxed);
            }
        });
    }

    pub(super) fn reject(self, reason: Reject) -> bool {
        self.failed();
        if let Some(i) = self.0 {
            STATS[i].rejected[reason as usize].fetch_add(1, Relaxed);
        }
        false
    }
}

// Called on exceptional paths inside the stage scope only. Independent of
// the opportunistic history lock used for the screenshot diagnostics.
pub(super) fn bind_failed(reason: Reject) -> bool {
    Probe(scene_inputs::active_animation(), 0).reject(reason)
}

pub(super) fn missing(reason: Missing) {
    if let Some(i) = scene_inputs::active_animation() {
        STATS[i].missing[reason as usize].fetch_add(1, Relaxed);
    }
}

// Only inspect the prefix, without looking up descriptors or resources.
// A null slot might be intentional, or not reached by the shader at all.
pub(super) fn table(i: usize, slot: u8, reads: &super::Reads<'_>, words: &[u32], null: u32) {
    let s = &STATS[i];
    s.tables_seen.fetch_add(1, Relaxed);
    if words.len() > 64 {
        s.wide.fetch_add(1, Relaxed);
    }
    for (k, &word) in words.iter().take(64).enumerate() {
        if word == null && reads.has(k as u32) {
            s.last_null.store((u64::from(slot) << 32) | k as u64, Relaxed);
            s.null_slots.fetch_add(1, Relaxed);
        }
    }
}

// Called with CARD_TIMES at presentation. Swap independent counters so a
// concurrent update falls in either this interval or the next, never lost.
pub(crate) fn frame() {
    static PRESENTS: AtomicU64 = AtomicU64::new(0);
    let presents = PRESENTS.fetch_add(1, Relaxed) + 1;
    if presents % 32 != 0 { return }
    let frame = crate::frame::current();
    scene_inputs::expire_copy(frame);
    tracing::info!(frame, presents, program = "0e45e59e93b736e4",
        preskin_requests = PRESKIN.swap(0, Relaxed), last_preskin = LAST_PRESKIN.load(Relaxed),
        initial_workspace = ?INITIAL_WORKSPACE.get(), "animation dispatch workspace");
    let early = EARLY.each_ref().map(|v| v.swap(0, Relaxed));
    if early.iter().any(|&n| n != 0) {
        use Early::*;
        let n = |reason: Early| early[reason as usize];
        tracing::info!(frame, presents, no_list = n(NoList), skipped = n(Skipped), builder = n(Builder),
            no_pipeline = n(NoPipeline), wrong_kind = n(WrongKind), indirect_buffer = n(IndirectBuffer),
            unknown_layout = n(UnknownLayout), complex_signature = n(ComplexSignature), zero_max = n(ZeroMax), invalid_stride = n(InvalidStride),
            null_list = n(NullList), indirect_no_list = n(IndirectNoList), indirect_null_list = n(IndirectNullList),
            unset = n(Unset), pending = n(Pending), unavailable = n(Unavailable), unmatched = n(Unmatched),
            set_without_list = n(SetWithoutList), "dispatch before program identification");
    }
    for (i, s) in STATS.iter().enumerate() {
        let program = scene_inputs::PROGRAMS[i];
        let [pending, indirect_pending] = s.pending.each_ref().map(|v| v.swap(0, Relaxed));
        let [unavailable, indirect_unavailable] = s.unavailable.each_ref().map(|v| v.swap(0, Relaxed));
        let [skipped, indirect_skipped] = s.skipped.each_ref().map(|v| v.swap(0, Relaxed));
        if pending | indirect_pending | unavailable | indirect_unavailable | skipped | indirect_skipped != 0 {
            tracing::info!(frame, presents, program, pending, indirect_pending, unavailable,
                indirect_unavailable, skipped, indirect_skipped,
                last_prebind_miss = s.last_prebind_miss.load(Relaxed), "animation dispatch prebind");
        }
        let rejected = s.rejected.each_ref().map(|v| v.swap(0, Relaxed));
        let missing = s.missing.each_ref().map(|v| v.swap(0, Relaxed));
        let null_slots = s.null_slots.swap(0, Relaxed);
        let dropped: u64 = rejected.iter().sum();
        let input_from = s.input_from.each_ref().map(|v| v.swap(0, Relaxed));
        let other_copy = s.other_copy.each_ref().map(|v| v.swap(0, Relaxed));
        let workspace_reads = s.workspace_reads.swap(0, Relaxed);
        let workspace_writes = s.workspace_writes.swap(0, Relaxed);
        if workspace_reads != 0 || workspace_writes != 0 || other_copy != [0; N] {
            tracing::info!(frame, presents, program, workspace_reads, workspace_writes, ?other_copy,
                "animation dispatch workspace");
        }
        let indirect_from = s.indirect_from.each_ref().map(|v| v.swap(0, Relaxed));
        tracing::info!(frame, presents, program, asked = s.asked.count.swap(0, Relaxed),
            indirect_recorded = s.indirect_recorded.swap(0, Relaxed),
            counted = s.counted.swap(0, Relaxed), multi = s.multi.swap(0, Relaxed),
            recovered_uav = s.recovered_uav.swap(0, Relaxed),
            with_output = s.with_output.swap(0, Relaxed), ?input_from, ?indirect_from,
            indirect = s.indirect.swap(0, Relaxed), recorded = s.recorded.count.swap(0, Relaxed),
            tables_seen = s.tables_seen.swap(0, Relaxed), wide = s.wide.swap(0, Relaxed),
            zero = s.zero.swap(0, Relaxed), dropped, sent = s.sent.count.swap(0, Relaxed),
            compute = s.compute.swap(0, Relaxed), replay = s.replay.swap(0, Relaxed),
            abandoned = s.abandoned.swap(0, Relaxed), last_selected = SELECTED[i].load(Relaxed),
            last_asked = s.asked.last.load(Relaxed),
            last_recorded = s.recorded.last.load(Relaxed), last_sent = s.sent.last.load(Relaxed),
            "animation dispatch window");
        if dropped != 0 {
            tracing::info!(frame, presents, program, arguments = rejected[0], counter = rejected[1],
                signature = rejected[2], clamp = rejected[3], structures = rejected[4], tables = rejected[5],
                memory = rejected[6], structure = rejected[7], zeros = rejected[8], positions = rejected[9],
                rt_counts = rejected[10], uav_heap = rejected[11], uav_slot = rejected[12],
                "animation dispatch rejected");
        }
        if null_slots != 0 || missing.iter().any(|&n| n != 0) {
            let last = s.last_null.load(Relaxed);
            tracing::info!(frame, presents, program, root_word = missing[0], table = missing[1],
                srv = missing[2], cbv = missing[3], uav = missing[4], heap = missing[5],
                null_slots, last_slot = last >> 32, last_entry = last as u32, "animation binding gaps");
        }
    }
}
