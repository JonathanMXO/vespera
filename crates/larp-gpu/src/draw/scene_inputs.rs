//! Bounded CPU observations under LARP_CARD_TIMES. No readbacks, addresses
//! or constant values in the log. Bind attempts can precede a dropped draw.
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub(super) const PROGRAMS: [&str; 13] = [
    // Pose, style, matrices (cardzones); water tiles and volumetrics;
    // reflected rays, V-buffer with far, two frequent pixels near the bridge.
    "da1656ad2910e4c7", "269b802f878c24e1", "f8425d3c03df62a0",
    "1aa247ed3653b616", "6871d6e4b3ac9a10", "926c46bab3b86bd6",
    "41d9434155880e8a", "6d7fe7745ab9c6d8", "11f05e25425baf60", "6a95a0ddf9ce7d21",
    // Water portal volumes and tile classification.
    "a10179ab7eda0dc3", "d3c330847c597f3c", "ecbdc68c0c21db6f",
];

thread_local! {
    static ACTIVE: Cell<Option<usize>> = const { Cell::new(None) };
}

// Candidate links only. Never expose a title address or retain an
// object. A table reused without visiting its views is not observed.
thread_local! {
    // Last recorded output on this thread. Zero bytes means a root
    // without a declared extent: only its base is known.
    static OUTPUT: Cell<Option<Output>> = const { Cell::new(None) };
    // Keep one sampled writer alongside the last writer. A different
    // output on this thread need not overwrite the sampled range.
    static SAMPLED: Cell<Option<Output>> = const { Cell::new(None) };
    static READ: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
    static COMMAND: Cell<Option<Reader>> = const { Cell::new(None) };
    static MATERIAL: Cell<Option<(u64, u32)>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Output {
    list: u64,
    copy: u64,
    at: u64,
    bytes: u64,
    token: u64,
    trace_id: u64,
}

#[derive(Clone, Copy)]
struct Reader {
    output: Output,
    list: u64,
    program: Option<[u8; 16]>,
    input_path: &'static str,
    reused: Option<bool>,
    exact: bool,
    bytes: u64,
}

impl Output {
    fn overlaps(self, at: u64, bytes: u64) -> bool {
        // Compare by subtraction so even a malformed size cannot wrap an end.
        if at >= self.at { at - self.at < self.bytes.max(1) }
        else { self.at - at < bytes.max(1) }
    }
}

// Separate from SAMPLED: identify the first recorded use of the same
// backing range across recording threads, even if a later UAV bind made
// attribution to the original dispatch impossible. No object is retained.
static WATCH_COPY: AtomicU64 = AtomicU64::new(0);
static WATCH_WRITE: AtomicU64 = AtomicU64::new(0);
static WATCH: Mutex<Option<Output>> = Mutex::new(None);
static COPY_MISSED: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static COPY_READ: Cell<Option<Reader>> = const { Cell::new(None) };
}

fn watch(out: Output) {
    let Ok(mut slot) = WATCH.try_lock() else {
        no_reader(out, None, "unavailable");
        return;
    };
    if slot.is_some_and(|old| super::animation::awaiting_send(old.trace_id)) {
        drop(slot);
        no_reader(out, None, "reserved");
        return;
    }
    let old = slot.replace(out);
    let rebound = WATCH_WRITE.swap(out.copy, Relaxed) == 0;
    WATCH_COPY.store(out.copy, Relaxed);
    drop(slot);
    if let Some(old) = old { no_reader(old, Some(rebound), "superseded"); }
}

fn no_reader(old: Output, rebound: Option<bool>, reader_phase: &'static str) {
    tracing::info!(frame = crate::frame::current(), trace_id = old.trace_id,
        writer_list = old.list, copy = old.copy, produced = old.token, ?rebound,
        reader_phase, missed = COPY_MISSED.swap(0, Relaxed), "matrix output: copy observation");
}

// Retire idle watches at a window boundary even when no new writer arrives.
pub(super) fn expire_copy(frame: u64) {
    if WATCH_COPY.load(Relaxed) == 0 { return }
    let Ok(mut slot) = WATCH.try_lock() else { return };
    let Some(old) = *slot else { return };
    if matches!(frame.checked_sub(old.token), Some(0..=180)) { return }
    *slot = None;
    WATCH_COPY.store(0, Relaxed);
    let rebound = WATCH_WRITE.swap(0, Relaxed) == 0;
    drop(slot);
    no_reader(old, Some(rebound), "expired");
}

// Callers filter on the copy number before touching the shared sample. After
// the first overlapping write even the write check takes no lock.
fn matching(copy: u64, at: u64, bytes: u64, write: bool) -> Option<Output> {
    let Ok(slot) = WATCH.try_lock() else {
        COPY_MISSED.fetch_add(1, Relaxed);
        return None;
    };
    let out = (*slot)?;
    if out.copy != copy || !out.overlaps(at, bytes) { return None }
    if write {
        WATCH_WRITE.store(0, Relaxed);
        return None;
    }
    matches!(crate::frame::current().checked_sub(out.token), Some(0..=180)).then_some(out)
}

fn copy_input(copy: u64, at: u64, bytes: u64, path: &'static str, reused: Option<bool>, list: u64) {
    // Only an exact base can improve an existing candidate. In
    // particular, do not take the shared lock again for repeated slots.
    if copy == 0 || WATCH_COPY.load(Relaxed) != copy { return }
    if COPY_READ.get().is_some_and(|r| r.output.copy == copy && (r.exact || at != r.output.at)) { return }
    if let Some(out) = matching(copy, at, bytes, false) {
        COPY_READ.set(Some(Reader { output: out, list, program: None, input_path: path,
            reused, exact: at == out.at, bytes }));
    }
}

// Only the first record, excluding padding. A count on the GPU may
// suppress the execution; the candidate describes recorded ranges only.
pub(super) fn indirect_input(list: &super::HostList, copy: u64, at: u64, bytes: u64, path: &'static str) {
    copy_input(copy, at, bytes, path, None, list.id());
}

pub(super) fn readonly_uav(copy: u64, at: u64, bytes: u64) {
    copy_input(copy, at, bytes, "readonly_uav", None, 0);
}

fn recorded_copy(list: &super::HostList, r: Reader, kind: &'static str, indirect: bool) {
    let out = r.output;
    let frame = crate::frame::current();
    if r.list != list.id() || (matches!(r.input_path, "shader" | "readonly_uav") && r.program.is_none())
        || !matches!(frame.checked_sub(out.token), Some(0..=180)) { return }
    let Ok(mut slot) = WATCH.try_lock() else {
        COPY_MISSED.fetch_add(1, Relaxed);
        return;
    };
    if slot.is_none_or(|now| now.trace_id != out.trace_id) { return }
    *slot = None;
    WATCH_COPY.store(0, Relaxed);
    let rebound = WATCH_WRITE.swap(0, Relaxed) == 0;
    drop(slot);
    let tracked = list.animation.reader_trace.compare_exchange(0, out.trace_id, Relaxed, Relaxed).is_ok();
    tracing::info!(frame, trace_id = out.trace_id, writer_list = out.list, produced = out.token,
        list = r.list, same_list = out.list == r.list, copy = out.copy, exact = r.exact,
        output_bytes = out.bytes, input_bytes = r.bytes, input_path = r.input_path,
        reused = ?r.reused, program = ?r.program.as_ref().and_then(|p| std::str::from_utf8(p).ok()),
        kind, indirect, thread = crate::host::thread_id(), sample_us = crate::host::now_us(),
        reader_phase = "recorded", tracked, rebound = ?Some(rebound), missed = COPY_MISSED.swap(0, Relaxed),
        "matrix output: copy observation");
}

// A recorded GPU copy is itself a possible reader. Do not carry a
// command-local candidate across failed binds or infer any shader use.
pub(crate) fn copied(list: &super::HostList, src: (u64, u64), dst: (&crate::shadow::Shadow, u64), len: u64) {
    if src.0 != 0 && WATCH_COPY.load(Relaxed) == src.0
        && let Some(out) = matching(src.0, src.1, len, false)
    {
        recorded_copy(list, Reader { output: out, list: list.id(), program: None,
            input_path: "copy_source", reused: None, exact: src.1 == out.at, bytes: len }, "copy", false);
    }
    buffer_use(dst.0, dst.1, len, true);
}

pub(super) fn matrix_output(list: u64, base: Option<(u64, u64)>, bytes: u64, trace_id: u64) {
    let out = base.map(|(copy, at)| Output { list, copy, at, bytes, token: crate::frame::current(), trace_id });
    OUTPUT.set(out);
    if trace_id != 0 && let Some(sample) = out {
        watch(sample);
        // Another host list may take a periodic sample on this thread.
        // A write overlapping the old result already invalidated it in
        // buffer_use. Preserve a distinct result awaiting its exit send.
        if SAMPLED.get().is_some_and(|old| super::animation::awaiting_send(old.trace_id)) {
            return;
        }
        SAMPLED.set(out);
    }
}

pub(crate) fn buffer_use(shadow: &crate::shadow::Shadow, at: u64, bytes: u64, write: bool) {
    let copy = shadow.id();
    if write {
        if copy != 0 && WATCH_WRITE.load(Relaxed) == copy {
            let _ = matching(copy, at, bytes, true);
        }
    } else {
        copy_input(copy, at, bytes, "shader", None, 0);
    }
    if SAMPLED.get().is_none() && OUTPUT.get().is_none() { return }
    if let Some(out) = SAMPLED.get() && out.copy == copy && out.overlaps(at, bytes) {
        if write || crate::frame::current().saturating_sub(out.token) > 180 {
            SAMPLED.set(None);
            COMMAND.set(None);
        } else if COMMAND.get().is_none_or(|r| !r.exact) {
            COMMAND.set(Some(Reader { output: out, list: 0, program: None, input_path: "shader",
                reused: None, exact: at == out.at, bytes }));
        }
    }
    let Some(out) = OUTPUT.get() else { return };
    if out.copy != copy || !out.overlaps(at, bytes) { return }
    if write {
        OUTPUT.set(None);
        READ.set(None);
    } else if READ.get().is_none_or(|(old, _)| old != out.at) {
        READ.set(Some((at, bytes)));
    }
}

// A failed bind never reaches command_recorded. The next bind clears
// the pending read, even when it reuses the same host list.
pub(super) fn begin_command(compute: bool) {
    COPY_READ.set(None);
    COMMAND.set(None);
    if !compute {
        if PIXEL.take().is_some() { count_probe(DROPPED); }
        if SCREEN.take().is_some() { count_probe(DROPPED); }
        REGION.set(None);
    }
    SURFACE_PROGRAM.set(None);
}

// Reuse the copies that input_buffers already visits, including bindings
// that stand across draws. No shader can be inferred from an IA slot.
pub(super) fn watch_geometry(token: u64) -> bool {
    let shared = WATCH_COPY.load(Relaxed) != 0 && COPY_READ.get().is_none_or(|r| !r.exact);
    let Some(out) = SAMPLED.get() else { return shared };
    if token.saturating_sub(out.token) > 180 {
        SAMPLED.set(None);
        return shared;
    }
    // An exact IA base can still refine a shader range overlap.
    shared || COMMAND.get().is_none_or(|r| !r.exact)
}

pub(super) fn geometry(list: &super::HostList, copy: u64, at: u64, bytes: u64, index: bool, reused: bool) {
    if bytes == 0 { return }
    copy_input(copy, at, bytes, if index { "index" } else { "vertex" }, Some(reused), list.id());
    if let Some(out) = SAMPLED.get() && out.copy == copy && out.overlaps(at, bytes)
        && COMMAND.get().is_none_or(|r| !r.exact && at == out.at)
    {
        COMMAND.set(Some(Reader { output: out, list: list.id(), program: None,
            input_path: if index { "index" } else { "vertex" }, reused: Some(reused),
            exact: at == out.at, bytes }));
    }
}

pub(super) fn command_recorded(list: &super::HostList, kind: &'static str, indirect: bool) {
    if let Some(r) = COPY_READ.take() { recorded_copy(list, r, kind, indirect); }
    let Some(r) = COMMAND.take() else { return };
    let out = r.output;
    let frame = crate::frame::current();
    if r.list != list.id() || (r.input_path == "shader" && r.program.is_none())
        || !matches!(frame.checked_sub(out.token), Some(0..=180)) { return }
    // At most one consumer per sampled output. A different list may
    // execute first; this is recording order only.
    SAMPLED.set(None);
    tracing::info!(frame, trace_id = out.trace_id, produced = out.token, writer_list = out.list,
        list = r.list, same_list = out.list == r.list, copy = out.copy, exact = r.exact,
        output_bytes = out.bytes, input_bytes = r.bytes, input_path = r.input_path,
        reused = ?r.reused, program = ?r.program.as_ref().and_then(|p| std::str::from_utf8(p).ok()),
        kind, indirect, thread = crate::host::thread_id(), sample_us = crate::host::now_us(),
        "matrix output: recorded input candidate");
}

// F12: only values, never a resource, pointer, Taken or heap lease.
// 'title' identifies the original entry, even when two entries name
// the same staging slot and only one survives substitution.
use crate::descriptor::host::MipSrv;
use crate::texevents::PixelMipSnapshot;

#[derive(Clone, Copy)]
struct Candidate {
    token: u64,
    program: [u8; 16],
    title: u32,
    cached: bool,
    index: u32,
    handle: u64,
    requested: u32,
    made_now: bool,
    null_reason: Option<u8>,
    shape: (u64, u32, u32),
    observed_us: u64,
    publication: Option<PixelMipSnapshot>,
    srv: Option<MipSrv>,
}

impl Candidate {
    // The serial and generation describe the matching publication at
    // observation, never the creation epoch of this descriptor. Even the
    // same resource can be republished. Compare only the proven field.
    fn first_matches(&self) -> Option<bool> {
        Some(u32::from(self.srv?.first) == self.publication?.host_first)
    }

    // Half-open title mip interval exposed by the SRV before clamp or
    // shader LOD selection. Never turn a missing match into level zero.
    fn nominal(&self) -> Option<(u32, u32)> {
        if !self.first_matches()? { return None; }
        let p = self.publication?;
        let first = p.base.checked_add(p.host_first)?;
        let end = p.base.checked_add(p.levels)?;
        let levels = self.srv?.levels();
        let last = if levels == u32::MAX { end } else { first.checked_add(levels)? };
        (first >= p.held && first < last && last <= end).then_some((first, last))
    }

    fn generation(&self) -> Option<usize> {
        if self.first_matches()? { self.publication?.generation } else { None }
    }

    fn entry(&self, first: u32, reads: super::Reads<'_>, words: &[u32], null: u32,
        srv: impl Fn(u32, u32) -> bool) -> Option<u32> {
        let k = self.title.checked_sub(first)?;
        if k >= 64 || self.index == null || words.get(k as usize) != Some(&self.index)
            || !reads.has(k) || !srv(k, self.index)
        {
            return None;
        }
        if let Some(Some(kind)) = reads.named.get(k as usize)
            && (*kind != super::ResourceType::Srv
                || !reads.bits.first().is_some_and(|bits| bits & (1u64 << k) != 0))
        {
            return None;
        }
        Some(k)
    }
}

#[derive(Clone, Copy)]
struct Binding {
    candidate: Candidate,
    list: u64,
    slot: u8,
    entry: u32,
}

impl Binding {
    // Preserve the first validated fallback across tables in this bind.
    fn prefer(self, old: Option<Self>) -> Self {
        match old {
            Some(p) if p.candidate.token == self.candidate.token && p.list == self.list
                && (p.candidate.generation().is_some() || self.candidate.generation().is_none()) => p,
            _ => self,
        }
    }
}

#[derive(Clone, Copy)]
struct Pixel {
    binding: Binding,
    region: Option<Region>,
    indirect: bool,
    kind: &'static str,
    counts: (u32, u32),
    sample_us: u64,
    sent: Option<(u64, usize, u64)>,
}

impl Pixel {
    fn record(self, slot: &mut Option<Self>, token: u64, list: u64) -> bool {
        if list == 0 || self.binding.list != list || self.binding.candidate.token != token
            || slot.as_ref().is_some_and(|p| p.binding.candidate.token >= token)
        {
            return false;
        }
        *slot = Some(self);
        true
    }

    fn submitted(&mut self, list: u64, token: u64, queue: usize, us: u64) {
        if self.binding.list == list && self.sent.is_none()
            && token >= self.binding.candidate.token && us >= self.sample_us
        {
            self.sent = Some((token, queue, us));
        }
    }
}

const ATTEMPTS: u8 = 4;
const TRIED: usize = 0;
const NO_VIEW: usize = 1;
const UNMATCHED: usize = 2;
const SUBSTITUTED: usize = 3;
const DROPPED: usize = 4;
const BUSY: usize = 5;
const COLLISION: usize = 6;
const RECORDED: usize = 7;
const CACHED: usize = 8;
const SURFACES: usize = 9;
static COVERAGE: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

fn count_probe(i: usize) {
    COVERAGE[i].fetch_add(1, Relaxed);
}

// Repeat two anchor ordinals every eight tokens. The other six rotate
// across the body of the stream. These are visits per recording thread,
// not GPU draw numbers. Only selected visits touch the shared budget.
fn offset(token: u64) -> u32 {
    let mixed = token.wrapping_mul(0x9e3779b97f4a7c15) >> 32;
    match token % 8 {
        0 => 0,
        4 => 32,
        1 | 5 => mixed as u32 % 128,
        2 | 6 => mixed as u32 % 512,
        _ => mixed as u32 % 2048,
    }
}

#[test]
fn sample_offsets_keep_anchors_and_reach_later_visits() {
    assert_eq!((offset(0), offset(12), offset(16)), (0, 32, 0));
    assert!((0..256).any(|n| offset(n) > 1024));
    assert!((0..256).all(|n| offset(n) < 2048));
    assert!(offset(u64::MAX) < 2048);
}

fn skip(cursor: &Cell<(u64, u32)>, token: u64) -> bool {
    let (old, left) = cursor.get();
    let n = if old == token { left } else { offset(token) };
    cursor.set((token, n.saturating_sub(1)));
    n != 0
}

// Share the four attempts across recording threads. One relaxed CAS,
// no retry on contention. A stale thread cannot reopen an older token.
// Three low bits hold 0..=4. A token outside the encoding is skipped.
static BUDGET: AtomicU64 = AtomicU64::new(0);

fn claim(budget: &AtomicU64, token: u64) -> Option<u8> {
    let base = token.checked_mul(8)?;
    let old = budget.load(Relaxed);
    let current = old.max(base);
    let used = current - base;
    if used >= u64::from(ATTEMPTS) { return None }
    budget.compare_exchange(old, current + 1, Relaxed, Relaxed).ok()?;
    Some(used as u8)
}

static PIXELS: Mutex<[Option<Pixel>; 16]> = Mutex::new([None; 16]);
thread_local! {
    static CANDIDATES: [Cell<Option<Candidate>>; ATTEMPTS as usize] =
        const { [const { Cell::new(None) }; ATTEMPTS as usize] };
    static MIP_SKIP: Cell<(u64, u32)> = const { Cell::new((0, 0)) };
    static PENDING: Cell<usize> = const { Cell::new(0) };
    static PIXEL: Cell<Option<Binding>> = const { Cell::new(None) };
    static PIXEL_PROGRAM: Cell<Option<(u64, [u8; 16])>> = const { Cell::new(None) };
    static CLOSED: Cell<u64> = const { Cell::new(u64::MAX) };
}

// No second lookup of the staged record. Consume the existing attempt
// budget on eligible visits, including rotation and failed observations.
fn pixel_candidate(taken: &crate::descriptor::stage::Taken, title: u32, priority: bool, cached: bool) {
    let Some((token, program)) = PIXEL_PROGRAM.get() else { return };
    let crate::descriptor::View::Placed(false, resource, desc) = taken.view() else { return };
    let handle = u64::from(desc[10]) | (u64::from(desc[11]) << 32);
    if resource[0] != 3 || !matches!(desc[1], 4 | 5)
        || !crate::mips::is_handle(handle) || handle == crate::mips::HANDLE { return }
    if token != crate::frame::current() { return }
    if !priority && MIP_SKIP.with(|cursor| skip(cursor, token)) { return; }
    let Some(used) = claim(&BUDGET, token) else {
        CLOSED.set(token);
        PIXEL_PROGRAM.set(None);
        return;
    };
    if used + 1 == ATTEMPTS {
        CLOSED.set(token);
        PIXEL_PROGRAM.set(None);
    }
    count_probe(TRIED);
    if cached { count_probe(CACHED); }
    let n = PENDING.get();
    if n >= usize::from(ATTEMPTS) { return }
    let Some(srv) = taken.timing_srv() else { count_probe(NO_VIEW); return };
    let requested = crate::resource::first_mip(desc);
    let publication = crate::texevents::pixel_mip_snapshot(taken.view(), |r| taken.timing_resource(r))
        .filter(|s| s.handle == handle && s.serial != 0 && s.requested == requested);
    #[cfg(feature = "diagnostics")]
    let null_reason = Some(taken.why());
    #[cfg(not(feature = "diagnostics"))]
    let null_reason = None;
    if publication.is_none() { count_probe(UNMATCHED); }
    CANDIDATES.with(|batch| batch[n].set(Some(Candidate {
        token, program, title, cached, index: taken.index(), handle, requested, made_now: taken.made, null_reason,
        shape: (u64::from(resource[4]) | (u64::from(resource[5]) << 32), resource[6], resource[8]),
        observed_us: crate::host::now_us(), publication, srv,
    })));
    PENDING.set(n + 1);
}

// Optional hooks for the parent draw module. These never change a table.
// One standing table per token, four entries at most. pixel_table rechecks
// the original offset, word, list, live set and type after substitutions.
pub(super) fn cached(built: &super::Built, first: u32, reads: super::Reads<'_>,
    live: &crate::descriptor::stage::Live) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let Some((token, _)) = PIXEL_PROGRAM.get() else { return };
    if token <= LAST.load(Relaxed) || built.live != live.serial() || built.entries.is_empty()
        || token <= LAST.fetch_max(token, Relaxed) { return; }
    let n = built.entries.len();
    let start = token as usize % n;
    for j in 0..n.min(4) {
        let i = (start + j) % n;
        let e = built.entries[i];
        let k = e & crate::tablefill::INDEX;
        if k >= 64 || !reads.has(k) || super::entry_kind(e) != super::ResourceType::Srv { continue; }
        let Some(title) = first.checked_add(k) else { continue };
        let Some(raw) = built.records.get(i).copied().flatten() else { continue };
        let Some(taken) = crate::descriptor::stage::timing_mip(raw, live) else { continue };
        if built.words.get(k as usize) != Some(&taken.index()) { continue; }
        let priority = token % 4 == 0 || crate::pager::late::watched_view(taken.view()).is_some();
        pixel_candidate(&taken, title, priority, true);
        break;
    }
}

pub(super) fn region(state: &super::State, list: &super::HostList) {
    if PIXEL.get().is_none() && SCREEN.get().is_none() { return; }
    let viewport = state.viewports.first().map(|v| [v.TopLeftX, v.TopLeftY, v.Width, v.Height]);
    let scissor = state.scissors.first().map(|r| [r.left, r.top, r.right, r.bottom]);
    let target = state.targets.first().and_then(|&key| list.timing_target(key));
    REGION.set(Some((viewport, scissor, state.targets.len(), target)));
}

pub(super) fn pixel_pending() -> bool {
    PENDING.get() != 0
}

// The two paths that visit staged SRVs know their title heap index.
// Check that exact offset after substitutions, never search for another
// occurrence of the slot. A standing table with no visits stays unseen.
pub(super) fn pixel_table(list: u64, slot: u8, first: u32, reads: super::Reads<'_>,
    words: &[u32], null: u32, srv: impl Fn(u32, u32) -> bool) {
    let n = PENDING.replace(0);
    let token = crate::frame::current();
    CANDIDATES.with(|batch| {
        for cell in &batch[..n] {
            let Some(candidate) = cell.take() else { continue };
            if candidate.token != token { count_probe(DROPPED); continue }
            let Some(entry) = candidate.entry(first, reads, words, null, &srv) else {
                count_probe(SUBSTITUTED);
                continue;
            };
            let chosen = Binding { candidate, list, slot, entry }.prefer(PIXEL.take());
            PIXEL.set(Some(chosen));
            if chosen.candidate.generation().is_some() {
                CLOSED.set(token);
                PIXEL_PROGRAM.set(None);
                break;
            }
        }
    });
}

// Only after the actual recording call. No fresh handle lookup here:
// another publication may have appeared between the bind and the draw.
pub(super) fn pixel_recorded(list: &super::HostList, indirect: bool, kind: &'static str, counts: (u32, u32)) {
    if let Some((token, program, surface)) = SCREEN.take() {
        let list_id = list.id();
        if token == crate::frame::current() && list_id != 0 {
            if let Ok(mut history) = SURFACES_SEEN.try_lock() {
                let slot = token as usize % history.len();
                if history[slot].is_none_or(|s| s.token < token) {
                    history[slot] = Some(SurfaceDraw {
                        token, program, surface, list: list_id, indirect, kind, counts,
                        region: REGION.get(), sample_us: crate::host::now_us(), sent: None,
                    });
                    list.animation.pixel_list.store(list_id, Relaxed);
                    count_probe(SURFACES);
                } else { count_probe(COLLISION); }
            } else { count_probe(BUSY); }
        } else { count_probe(DROPPED); }
    }
    let Some(binding) = PIXEL.take() else { return };
    let token = binding.candidate.token;
    if token != crate::frame::current() { return }
    CLOSED.set(token);
    let Ok(mut history) = PIXELS.try_lock() else { count_probe(BUSY); return };
    let pixel = Pixel { binding, region: REGION.get(), indirect, kind, counts, sample_us: crate::host::now_us(), sent: None };
    let id = list.id();
    let slot = token as usize % history.len();
    if pixel.record(&mut history[slot], crate::frame::current(), id) {
        list.animation.pixel_list.store(id, Relaxed);
        count_probe(RECORDED);
    } else {
        count_probe(COLLISION);
    }
}

pub(super) fn pixel_sent(list: u64, queue: usize) {
    if let Ok(mut history) = PIXELS.try_lock() {
        let token = crate::frame::current();
        let us = crate::host::now_us();
        for p in history.iter_mut().flatten() {
            p.submitted(list, token, queue, us);
        }
    } else { count_probe(BUSY); }
    if let Ok(mut history) = SURFACES_SEEN.try_lock() {
        let token = crate::frame::current();
        let us = crate::host::now_us();
        for s in history.iter_mut().flatten() {
            s.submit(list, token, queue, us);
        }
    } else { count_probe(BUSY); }
}

pub(super) fn material(view: &crate::descriptor::View, staged: Option<(&crate::descriptor::stage::Taken, u32)>) {
    let watched = crate::pager::late::watched_view(view);
    if let Some((taken, title)) = staged { pixel_candidate(taken, title, watched.is_some(), false); }
    if let Some(hit) = watched {
        MATERIAL.set(Some(hit));
    }
}

#[cfg(test)]
mod pixel_tests {
    use super::*;
    use super::super::{Reads, ResourceType};

    fn candidate() -> Candidate {
        let handle = crate::mips::HANDLE | (1 << 24);
        Candidate {
            token: 17, program: *b"0123456789abcdef", title: 30, cached: false, index: 41, handle,
            requested: 2, made_now: false, null_reason: None, shape: (128, 64, 28),
            observed_us: 100, srv: MipSrv::capture([28, 4, 0, 0, 3, 2, 0, 0, 0, 0]),
            publication: Some(PixelMipSnapshot {
                handle, serial: 7, requested: 2, host_first: 3, base: 1, held: 4,
                ready: false, generation: Some(89),
                published_frame: 15, first_send: 0, pending: 0, levels: 5,
            }),
        }
    }

    #[test]
    fn four_attempts_even_with_a_delayed_producer() {
        let budget = AtomicU64::new(0);
        for i in 0..ATTEMPTS {
            assert_eq!(claim(&budget, 0), Some(i));
        }
        assert_eq!(claim(&budget, 0), None);
        assert_eq!(claim(&budget, 3), Some(0));
        assert_eq!(claim(&budget, 2), None);
        assert_eq!(claim(&budget, u64::MAX), None);
        assert_eq!(claim(&budget, 3), Some(1));
    }

    #[test]
    fn retained_srv_and_republication_are_independent() {
        let mut c = candidate();
        assert_eq!(c.nominal(), Some((4, 6)));
        assert_eq!(c.generation(), Some(89));
        c.made_now = true;
        assert_eq!(c.generation(), Some(89));
        c.made_now = false;
        let mut next = c.publication.unwrap();
        next.serial += 1;
        next.host_first = 4;
        c.publication = Some(next);
        assert_eq!(c.first_matches(), Some(false));
        assert_eq!(c.nominal(), None);
        assert_eq!(c.generation(), None);
        assert_eq!(c.srv.unwrap().first, 3);
        c.publication = None;
        assert_eq!(c.first_matches(), None);
        assert_eq!(c.srv.unwrap().levels(), 2);
        c.publication = candidate().publication;
        c.srv = None;
        assert_eq!(c.first_matches(), None);
        assert_eq!(c.generation(), None);
    }

    #[test]
    fn exact_read_survives_only_at_its_original_entry() {
        let mut c = candidate();
        let reads = Reads { named: &[Some(ResourceType::Srv)], bits: &[1], picks: &[1, 63, 64] };
        let srv = |_: u32, _: u32| true;
        assert_eq!(c.entry(30, reads, &[41], 0, srv), Some(0));
        // A substituted word cannot borrow an identical slot from another read.
        assert_eq!(c.entry(30, reads, &[77, 41], 0, srv), None);
        assert_eq!(c.entry(30, reads, &[41], 41, srv), None);
        assert_eq!(c.entry(30, reads, &[41], 0, |_, _| false), None);
        assert_eq!(c.entry(30, Reads { bits: &[0], ..reads }, &[41], 0, srv), None);
        let uav = Reads { named: &[Some(ResourceType::Uav)], ..reads };
        assert_eq!(c.entry(30, uav, &[41], 0, srv), None);
        assert_eq!(c.entry(31, reads, &[41], 0, srv), None);
        c.title = 32;
        assert_eq!(c.entry(30, reads, &[41; 65], 0, srv), None);
        c.title = 93;
        assert_eq!(c.entry(30, reads, &[41; 65], 0, srv), Some(63));
        c.title += 1;
        assert_eq!(c.entry(30, reads, &[41; 65], 0, srv), None);
    }

    #[test]
    fn prefer_proven_publication_and_keep_first_fallback() {
        let late = Binding { candidate: candidate(), list: 3, slot: 2, entry: 0 };
        let mut first = Binding { slot: 1, ..late };
        first.candidate.publication.as_mut().unwrap().generation = None;
        let second = Binding { slot: 4, ..first };
        assert_eq!(second.prefer(Some(first)).slot, 1);
        assert_eq!(late.prefer(Some(first)).slot, 2);
        assert_eq!(first.prefer(Some(late)).slot, 2);
        PIXEL.set(Some(late));
        begin_command(false);
        assert!(PIXEL.take().is_none());
    }

    #[test]
    fn reset_replay_duplicate_token_and_ring_wrap() {
        let binding = Binding { candidate: candidate(), list: 3, slot: 2, entry: 0 };
        let mut p = Pixel { binding, region: None, indirect: false, kind: "draw", counts: (3, 1), sample_us: 101, sent: None };
        let mut slot = None;
        assert!(!p.record(&mut slot, 18, 3));
        assert!(!p.record(&mut slot, 17, 4));
        assert!(p.record(&mut slot, 17, 3));
        assert!(!p.record(&mut slot, 17, 3));
        let old = slot.as_mut().unwrap();
        old.submitted(4, 18, 1, 112);
        old.submitted(3, 16, 1, 112);
        assert!(old.sent.is_none());
        old.submitted(3, 18, 1, 112);
        old.submitted(3, 19, 0, 120);
        assert_eq!(old.sent, Some((18, 1, 112)));
        let stale = p;
        p.binding.candidate.token += 16;
        p.binding.list = 4;
        assert!(p.record(&mut slot, 33, 4));
        assert!(!stale.record(&mut slot, 17, 3));
        slot.as_mut().unwrap().submitted(3, 34, 0, 150);
        assert!(slot.unwrap().sent.is_none());
    }
}

// Only report a stage that got through its bindings. A subsequent
// stage can still fail, and this says nothing about execution on GPU.
pub(super) fn finish_reads(list: &super::HostList, stage: &str, hash: &str) {
    if let Some(mut r) = COPY_READ.get() && r.program.is_none() {
        r.program = hash.as_bytes().get(..16).and_then(|p| p.try_into().ok());
        r.list = list.id();
        COPY_READ.set(r.program.map(|_| r));
    }
    if let Some(mut r) = COMMAND.get() && r.program.is_none() {
        if let Some(prefix) = hash.as_bytes().get(..16) {
            r.program = prefix.try_into().ok();
            r.list = list.id();
            COMMAND.set(Some(r));
        } else {
            COMMAND.set(None);
        }
    }
    SURFACE_PROGRAM.set(None);
    if stage == "pixel" && let Some((handle, mip)) = MATERIAL.take() {
        crate::pager::late::pixel(handle, mip, hash);
    }
    if let Some((at, bytes)) = READ.take()
        && let Some(out) = OUTPUT.get()
        && out.list == list.id()
    {
        // Reserve separate quotas for exact bases and range candidates.
        static NEXT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
        let exact = at == out.at;
        let next = &NEXT[usize::from(!exact)];
        let frame = crate::frame::current();
        let window = frame / 32 + 1;
        if next.load(Relaxed) < window && next.fetch_max(window, Relaxed) < window {
            tracing::info!(frame, produced = out.token, list = out.list, stage, program = hash,
                copy = out.copy, exact, output_bytes = out.bytes, input_bytes = bytes,
                "matrix output: same-list input binding");
        }
    }
}

/// Identified before the best-effort history update, even on a lock miss.
pub(super) fn active_animation() -> Option<usize> {
    ACTIVE.get().filter(|&i| i < 3)
}

pub(super) struct Scope(Option<usize>);

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

// Keep independent slots for reads and writes. Keep numeric DXGI and
// dimension codes, not the raw descriptor (which can contain addresses).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Surface {
    id: u64,
    shape: [u64; 3],
    format: i32,
    view: Option<(u32, u32)>,
    range: Option<(u32, u32)>,
    cast: bool,
    alias: bool,
    alias_failed: bool,
}

// Resolved pixel input, not necessarily the surviving SRV or a fetch.
// Identity is HostTexture::observation_id (also used by FG sr_color).
// No dimension, program or scene is treated as a device screen.
type Region = (Option<[f32; 4]>, Option<[i32; 4]>, usize, Option<(u64, u64, u32, i32)>);

#[derive(Clone, Copy)]
struct SurfaceDraw {
    token: u64,
    list: u64,
    program: [u8; 16],
    kind: &'static str,
    counts: (u32, u32),
    indirect: bool,
    surface: Surface,
    region: Option<Region>,
    sample_us: u64,
    sent: Option<(u64, usize, u64)>,
}

impl SurfaceDraw {
    fn submit(&mut self, list: u64, token: u64, queue: usize, us: u64) {
        if self.list == list && self.sent.is_none() && token >= self.token && us >= self.sample_us {
            self.sent = Some((token, queue, us));
        }
    }
}

static SURFACE_TOKEN: AtomicU64 = AtomicU64::new(0);
static SURFACES_SEEN: Mutex<[Option<SurfaceDraw>; 16]> = Mutex::new([None; 16]);
thread_local! {
    static SCREEN: Cell<Option<(u64, [u8; 16], Surface)>> = const { Cell::new(None) };
    static SURFACE_SKIP: Cell<(u64, u32)> = const { Cell::new((0, 0)) };
    static SURFACE_PROGRAM: Cell<Option<(u64, [u8; 16])>> = const { Cell::new(None) };
    static REGION: Cell<Option<Region>> = const { Cell::new(None) };
}

fn screenshot_surfaces(frame: u64) {
    let Some(history) = SURFACES_SEEN.try_lock().ok().map(|h| *h) else { count_probe(BUSY); return };
    for s in history.iter().flatten() {
        if !matches!(frame.checked_sub(s.token), Some(0..=7)) { continue; }
        tracing::info!(frame, token = s.token, list = s.list, sample_us = s.sample_us,
            program = ?std::str::from_utf8(&s.program).ok(), kind = s.kind,
            indirect = s.indirect, counts = ?s.counts, object = s.surface.id,
            input = ?s.surface, region = ?s.region, submission = ?s.sent,
            filter_lod = "unknown", "screenshot: resolved pixel input candidate");
    }
}

#[test]
fn surface_draw_ignores_stale_sends_and_replays() {
    let surface = Surface { id: u64::MAX - 1, shape: [1, 1, 1], format: 28,
        view: None, range: None, cast: false, alias: false, alias_failed: false };
    let mut s = SurfaceDraw { token: 7, list: 12, program: [0; 16], kind: "indexed",
        counts: (3, 1), indirect: false, surface, region: None, sample_us: 31, sent: None };
    s.submit(11, 8, 0, 40);
    s.submit(12, 6, 0, 40);
    s.submit(12, 8, 0, 30);
    assert!(s.sent.is_none());
    s.submit(12, 9, 0, 44);
    s.submit(12, 10, 0, 56);
    assert_eq!(s.sent, Some((9, 0, 44)));
    assert_eq!(s.surface.id, u64::MAX - 1);
}

// Surface resolution alone misses cached descriptors. Inspect a bounded
// prefix of the final table, including any stage-specific substitutions.
#[derive(Clone, Default, Debug)]
struct Paths {
    lists: u32,
    memory: u32,
    structures: u32,
    table_refs: usize,
    missing_roots: u32,
    tables: u32,
    standing: u32,
    sampled: u32,
    null_slots: u32,
    clipped: u32,
    past_end: u32,
    failed: u32,
}

#[derive(Clone, Default)]
struct Batch {
    paths: Paths,
    token: u64,
    binds: u32,
    views: [Vec<Surface>; 2],
    mask: Vec<MaskEntry>,
    overflow: u32,
    constants: u32,
    fingerprint: u64,
}

static RECENT: [Mutex<Vec<Batch>>; PROGRAMS.len()] = [const { Mutex::new(Vec::new()) }; PROGRAMS.len()];
static MISSED: AtomicU64 = AtomicU64::new(0);

fn update(i: usize, f: impl FnOnce(&mut Batch)) {
    let Ok(mut history) = RECENT[i].try_lock() else {
        MISSED.fetch_add(1, Relaxed);
        return;
    };
    let token = crate::frame::current();
    let depth = if i < 3 { 8 } else { 2 };
    let slot = token as usize % depth;
    if history.len() < depth {
        history.resize_with(depth, Batch::default);
    }
    let b = &mut history[slot];
    if b.token != token {
        b.token = token;
        b.binds = 0;
        b.constants = 0;
        b.fingerprint = 0;
        b.overflow = 0;
        b.paths = Paths::default();
        b.mask.clear();
        for v in &mut b.views {
            v.clear();
        }
    }
    f(b);
}

pub(super) fn enter(hash: &str, stage: &str) -> Option<Scope> {
    if !crate::cardzones::times() {
        return None;
    }
    READ.set(None);
    MATERIAL.set(None);
    PENDING.set(0);
    let pixel = if stage == "pixel" {
        let token = crate::frame::current();
        hash.as_bytes().get(..16).and_then(|s| s.try_into().ok()).map(|p| (token, p))
    } else { None };
    PIXEL_PROGRAM.set(pixel.filter(|&(token, _)| CLOSED.get() != token));
    SURFACE_PROGRAM.set(pixel.filter(|&(token, _)| token > SURFACE_TOKEN.load(Relaxed)));
    let prefix = hash.get(..16)?;
    let i = PROGRAMS.iter().position(|&p| p == prefix)?;
    // The five-second totals cannot date the first matrix bind on arrival.
    // Do not let a missed screenshot lock hide the return of a stage.
    // Store token + 1 to distinguish the first bind from token zero.
    if i < 3 {
        static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
        let frame = crate::frame::current();
        let next = frame.saturating_add(1);
        if next > LAST[i].load(Relaxed) {
            let old = LAST[i].fetch_max(next, Relaxed);
            if old == 0 || next.saturating_sub(old) > 20 {
                let previous = old.saturating_sub(1);
                tracing::info!(frame, previous, program = prefix,
                    "animation activity: first observed bind or return after >=20 empty tokens");
            }
        }
    }
    update(i, |b| b.binds += 1);
    Some(Scope(ACTIVE.replace(Some(i))))
}

pub(super) fn input(address: u64, size: u64) {
    if let Some(i @ 0..=2) = ACTIVE.get() {
        crate::pager::late::animation(address as usize, size as usize, i as u8);
    }
}

/// Compare only the title's inline constants, excluding table offsets.
/// Multiple binds contribute in recording order. Never emit the fingerprint.
pub(super) fn constants(words: impl Iterator<Item = u32>) {
    if let Some(i @ 0..=2) = ACTIVE.get() {
        update(i, |b| {
            for word in words {
                b.constants += 1;
                b.fingerprint = b.fingerprint.rotate_left(9).wrapping_add(u64::from(word) + 1);
            }
        });
    }
}

pub(super) fn paths(plan: &crate::pipeline::host::Plan, failed: bool) {
    if let Some(i @ 3..) = ACTIVE.get() {
        update(i, |b| {
            b.paths.lists += u32::from(plan.lists);
            b.paths.memory += u32::from(plan.memory);
            b.paths.structures += u32::from(plan.structures);
            b.paths.table_refs += plan.table_used.len();
            b.paths.failed += u32::from(failed);
        });
    }
}

pub(super) fn missing_root() {
    if let Some(i @ 3..) = ACTIVE.get() {
        update(i, |b| b.paths.missing_roots += 1);
    }
}

pub(super) fn table_standing() {
    if let Some(i @ 3..) = ACTIVE.get() {
        update(i, |b| b.paths.standing += 1);
    }
}

pub(super) fn active_program() -> Option<usize> {
    ACTIVE.get()
}

pub(super) fn table(i: usize, reads: super::Reads<'_>, words: &[u32], count: u32, null: u32) {
    update(i, |b| {
        let p = &mut b.paths;
        p.tables += 1;
        let reach = reads.named.len().max(reads.picks.last().map_or(0, |k| *k as usize + 1));
        p.past_end += u32::from(reach > count as usize);
        // Cap work even for heavily repeated draws and bindless arrays.
        if p.tables > 8 {
            p.clipped += 1;
            return;
        }
        p.clipped += u32::from(reach > 64);
        for (k, &word) in words.iter().take(reach.min(64)).enumerate() {
            if reads.has(k as u32) {
                p.sampled += 1;
                p.null_slots += u32::from(word == null);
            }
        }
    });
}

pub(super) fn texture(copy: &crate::resource::HostTexture, words: Option<[u32; 10]>,
    write: bool, cast: bool, alias: bool, alias_failed: bool) {
    let active = ACTIVE.get().filter(|i| *i >= 3);
    let observe = if !write && copy.observation_id != 0 {
        SURFACE_PROGRAM.get().filter(|&(token, _)| {
            token == crate::frame::current() && SCREEN.get().is_none()
                && !SURFACE_SKIP.with(|cursor| skip(cursor, token))
                && SURFACE_TOKEN.fetch_max(token, Relaxed) < token
        })
    } else { None };
    if active.is_none() && observe.is_none() { return; }
    let d = crate::descriptor::host::description(&copy.texture);
    let surface = Surface {
        id: copy.observation_id,
        shape: [d.Width, u64::from(d.Height), u64::from(d.MipLevels)],
        format: d.Format.0,
        view: words.map(|w| (w[0], w[1])),
        range: words.and_then(|w| match (write, w[1]) {
            (false, 2..=5 | 8 | 9) => Some((w[4], w[5])),
            (true, 2..=5 | 8) => Some((w[2], 1)),
            _ => None,
        }),
        cast,
        alias,
        alias_failed,
    };
    if let Some((token, program)) = observe {
        SCREEN.set(Some((token, program, surface)));
        SURFACE_PROGRAM.set(None);
    }
    let Some(i) = active else { return };
    update(i, |b| {
        let v = &mut b.views[usize::from(write)];
        if !v.contains(&surface) {
            if v.len() < 16 {
                v.push(surface);
            } else {
                b.overflow += 1;
            }
        }
    });
}

// For PROGRAMS[3], user-data word 5 selects table B. Keep all three
// entries from the same bind. Do not create a view to explain a miss.
#[derive(Clone, Default)]
struct MaskEntry {
    slot: u8,
    entry: u32,
    raw: Option<u32>,
    selected: Option<u32>,
    matched: bool,
    object: Option<u64>,
    view: Option<(u32, u32)>,
    mips: Option<(u32, u32)>,
    redirected: bool,
}

pub(super) fn mask(slot: u8, words: &[u32], resolve: impl Fn(u32) -> Option<crate::descriptor::stage::Taken>) {
    static TOKEN: AtomicU64 = AtomicU64::new(0);
    let token = crate::frame::current();
    let next = token.saturating_add(1);
    if TOKEN.load(Relaxed) >= next || TOKEN.fetch_max(next, Relaxed) >= next { return }
    let entries = [1, 2, 5].map(|entry| {
        let raw = words.get(entry as usize).copied();
        let selected = raw.map(|w| w.min(larp_shader::emit::view_heap_limit()));
        let mut e = MaskEntry { slot, entry, raw, selected, ..Default::default() };
        let Some(taken) = resolve(entry).filter(|v| Some(v.index()) == selected) else { return e };
        e.matched = true;
        let Some(tex) = taken.texture() else { return e };
        e.redirected = tex.side.cast || tex.side.alias.is_some() || tex.side.twin.is_some();
        e.object = tex.side.copy.as_ref().map(|c| c.observation_id);
        use crate::descriptor::View;
        match (entry, tex.placed.as_ref().unwrap_or_else(|| taken.view())) {
            (1 | 2, View::Shader(_, Some(w))) if matches!(w[1], 2..=5 | 8 | 9) => {
                e.view = Some((w[0], w[1]));
                e.mips = Some((w[4], w[5]));
            }
            (5, View::Unordered(_, _, Some(w))) if matches!(w[1], 2..=5 | 8) => {
                e.view = Some((w[0], w[1]));
                e.mips = Some((w[2], 1));
            }
            _ => {}
        }
        e
    });
    update(3, |b| {
        if b.token == token && b.mask.is_empty() { b.mask.extend(entries); }
    });
}

pub(crate) fn screenshot(frame: u64) {
    screenshot_surfaces(frame);
    let pixels = PIXELS.try_lock().ok().map(|history| *history);
    let coverage = COVERAGE.each_ref().map(|v| v.swap(0, Relaxed));
    tracing::info!(frame, ?coverage, registry_busy = crate::texevents::pixel_busy(),
        history_busy = pixels.is_none(), "pixel coverage since screenshot");
    if let Some(history) = pixels {
        for p in history.iter().flatten() {
            let b = &p.binding;
            let c = &b.candidate;
            if !matches!(frame.checked_sub(c.token), Some(0..=7)) { continue }
            let publication = c.publication;
            let sent = p.sent.map(|(token, queue, _)| (token, queue));
            let sent_us = p.sent.map(|(_, _, us)| us);
            tracing::info!(frame, token = c.token, list = b.list, indirect = p.indirect,
                kind = p.kind, counts = ?p.counts, sample_us = p.sample_us, ?sent_us,
                sent_token_queue = ?sent, program = ?std::str::from_utf8(&c.program).ok(),
                slot = b.slot, entry = b.entry, index = c.index, mip_handle = c.handle,
                generation = ?c.generation(), made_now = c.made_now, null_reason = ?c.null_reason,
                requested = c.requested, width_height_format = ?c.shape,
                observed_us = c.observed_us, serial = ?publication.map(|s| s.serial),
                host_first = ?publication.map(|s| s.host_first), base = ?publication.map(|s| s.base),
                held = ?publication.map(|s| s.held), ready = ?publication.map(|s| s.ready),
                publication_generation = ?publication.and_then(|s| s.generation),
                srv_first = ?c.srv.map(|s| s.first), srv_levels = ?c.srv.map(MipSrv::levels),
                srv_format_clamp_bits = ?c.srv.map(|s| (s.format, u32::from_ne_bytes(s.clamp))),
                first_matches = ?c.first_matches(),
                submission = if sent.is_some() { "observed" } else { "unconfirmed" },
                "screenshot: recorded pixel mip table");
            tracing::info!(frame, token = c.token, list = b.list, sample_us = p.sample_us,
                mip_handle = c.handle, serial = ?publication.map(|s| s.serial), cached = c.cached,
                nominal = ?c.nominal(), shader_lod = "unknown", region = ?p.region,
                published_frame = ?publication.map(|s| s.published_frame),
                hosted_first_send = ?publication.map(|s| s.first_send),
                pending = ?publication.map(|s| s.pending), levels = ?publication.map(|s| s.levels),
                "screenshot: pixel mip publication detail");
        }
    }
    tracing::info!(frame, missed = MISSED.swap(0, Relaxed), "screenshot: stage probe lock misses since previous shot");
    for (i, &program) in PROGRAMS.iter().enumerate() {
        let Ok(mut history) = RECENT[i].try_lock().map(|h| h.clone()) else {
            tracing::info!(frame, program, "screenshot: stage probe busy");
            continue;
        };
        history.retain(|b| b.binds > 0 && b.token.abs_diff(frame) <= 8);
        history.sort_by_key(|b| b.token);
        if i < 3 {
            let mut prev: Option<&Batch> = None;
            for b in &history {
                let changed = prev.filter(|p| p.token + 1 == b.token && p.binds == b.binds
                    && p.constants == b.constants && b.constants > 0)
                    .map(|p| p.fingerprint != b.fingerprint);
                tracing::info!(frame, program, token = b.token, binds = b.binds,
                    words = b.constants, ?changed, "screenshot: animation inline inputs");
                prev = Some(b);
            }
        } else {
            for b in &history {
                for e in &b.mask {
                    tracing::info!(frame, program, token = b.token, slot = e.slot, entry = e.entry,
                        raw_slot = ?e.raw, selected = ?e.selected, matched = e.matched, object = ?e.object,
                        view = ?e.view, mip_range = ?e.mips, redirected = e.redirected,
                        "screenshot: water mask binding");
                }
                let p = &b.paths;
                tracing::info!(frame, program, token = b.token, binds = b.binds,
                    lists = p.lists, memory = p.memory, structures = p.structures,
                    table_refs = p.table_refs, missing_roots = p.missing_roots, tables = p.tables,
                    standing = p.standing, sampled = p.sampled, null_slots = p.null_slots,
                    clipped = p.clipped, past_end = p.past_end, failed = p.failed,
                    "screenshot: final view tables");
            }
            let Some(b) = history.last() else { continue };
            tracing::info!(frame, program, token = b.token, binds = b.binds, overflow = b.overflow,
                reads = b.views[0].len(), writes = b.views[1].len(), "screenshot: texture observations");
            for (write, views) in b.views.iter().enumerate() {
                for v in views {
                    tracing::info!(frame, program, token = b.token, write, object = v.id,
                        shape = ?v.shape, format = v.format, view = ?v.view, mip_range = ?v.range,
                        cast = v.cast, alias = v.alias, alias_failed = v.alias_failed,
                        "screenshot: texture input or output");
                }
            }
        }
    }
}
