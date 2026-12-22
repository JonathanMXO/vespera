//! Time Gather and indirect irradiance passes and count work actually run.
//! Three fixed-size direct programs also get sparse timestamp-only pairs.
//! A query encloses one Dispatch or ExecuteIndirect. Never read or copy its arguments.
use super::{HostList, Stamps, times};
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_QUERY_DATA_PIPELINE_STATISTICS as Data,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS,
    D3D12_QUERY_TYPE_PIPELINE_STATISTICS as STATS, D3D12_QUERY_TYPE_TIMESTAMP as TIME,
    ID3D12GraphicsCommandList, ID3D12QueryHeap,
};

// Dimensions checked against both emitted waves and the installed ray replacement.
// The sky pass is direct and is an independent check on CSInvocations.
const PRIMARY: (&str, u64) = ("2fe078146e7045ff", 32);
const SORT: (&str, u64) = ("f1eff11f31566a6e", 64);
const INDIRECT: [(&str, u64); 6] = [
    ("d1644714f77a1cc1", 64), // RadianceCopy, 8 x 8
    ("a53a7977fe762268", 64), // Shade
    ("c519f7a7946e3702", 64), // GatherCopy
    ("b58eb3ca6ee46427", 32), // GatherVBuffer_WithFar
    PRIMARY, SORT,
];
pub(crate) const SKY: &str = "cf7a9d328289d2a8"; // 8 x 8
// Keep direct and indirect populations distinct, including when both
// use the same program. Dimensions checked in both emitted wave sizes.
const DIRECT: [(&str, u64); 3] = [(SKY, 64), PRIMARY, SORT];
pub(super) const COUNT: usize = INDIRECT.len() + DIRECT.len();

fn program(i: usize) -> (&'static str, u64, &'static str) {
    if let Some(&(hash, n)) = INDIRECT.get(i) {
        (hash, n, "indirect")
    } else {
        let (hash, n) = DIRECT[i - INDIRECT.len()];
        (hash, n, "direct")
    }
}
// A bind peeks at the existing schedule. Only its own issued command
// can confirm a match, regardless of concurrent or repeated binds.
pub(crate) struct Trace {
    pub(crate) hash: &'static str,
    seen: AtomicU64,
    next_binding: AtomicU64,
    selected: AtomicU64,
}

impl Trace {
    const fn new(hash: &'static str) -> Self {
        Self { hash, seen: AtomicU64::new(0), next_binding: AtomicU64::new(0), selected: AtomicU64::new(0) }
    }

    pub(crate) fn lighting(&self) -> bool {
        matches!(self.hash, "14264103296aa43a" | "cb6adcc6da2613ff" | "2f03a2df10503cef")
    }

    pub(crate) fn sample(&self) -> Option<u64> {
        let period = if self.lighting() { 257 } else { 67 };
        let seen = self.seen.fetch_add(1, Ordering::Relaxed);
        seen.is_multiple_of(period).then(|| seen / period)
    }

    // Piggyback the sparse view dump on approximately every ninth
    // scheduled bracket. The peek neither reserves nor consumes a turn.
    // Concurrent recording or a failed bind may miss. Only an actual
    // bracket on this dispatch can carry its local link to the reader.
    pub(crate) fn bind_sample(&self) -> Option<u64> {
        if larp_tracy::ON || self.hash == SKY {
            return self.sample();
        }
        if let Some(program) = gather_index(self.hash) {
            // Five statistics turns (85 eligible calls) is odd. Four
            // would always select the same half of an alternating pair.
            let ticket = SEEN[program].load(Ordering::Relaxed);
            return self.select(ticket.is_multiple_of(17), 85);
        }
        let target = TARGETS.iter().position(|t| t.0 == self.hash)?;
        self.aligned(target, SCHEDULES[target].ticket.load(Ordering::Relaxed))
    }

    fn aligned(&self, target: usize, ticket: u64) -> Option<u64> {
        self.select(scheduled(target, ticket), 257)
    }

    fn select(&self, due: bool, spacing: u64) -> Option<u64> {
        let seen = self.seen.fetch_add(1, Ordering::Relaxed);
        if !due { return None; }
        // Even if binds fail and the ticket stalls, retain the old minimum
        // spacing. No retry under contention and no lock on the recorder.
        let next = self.next_binding.load(Ordering::Relaxed);
        if seen < next { return None; }
        self.next_binding.compare_exchange(next, seen.saturating_add(spacing),
            Ordering::Relaxed, Ordering::Relaxed).ok()?;
        // Keep the page rotation independent of 279 and table length.
        Some(self.selected.fetch_add(1, Ordering::Relaxed))
    }

    pub(crate) fn gather_slots(&self, slot: u8) -> Option<(u32, u32)> {
        if slot != 1 || larp_tracy::ON { return None; }
        match gather_index(self.hash)? {
            2 => Some((7, 10)),
            3 => Some((10, 15)),
            _ => None,
        }
    }

    // Inspect only existing words. The caller filters to read slots and
    // limits the number of resolved descriptors per sampled table.
    pub(crate) fn indices(&self, slot: u8, len: usize, sample: u64) -> impl Iterator<Item = u32> {
        // A dense prefix would otherwise hide every read beyond the first
        // sixteen. Rotate by one page and wrap once for sparse tables.
        let count = if self.lighting() { len.min(u32::MAX as usize) as u32 } else { 0 };
        let pages = count.div_ceil(16).max(1);
        let start = (sample % u64::from(pages)) as u32 * 16;
        self.entries(slot).iter().copied().chain((start..count).chain(0..start).take(256))
    }

    pub(crate) fn entries(&self, slot: u8) -> &'static [u32] {
        match (self.hash, slot) {
            ("c519f7a7946e3702", 1) => &[1, 2, 5, 7, 10],
            ("b58eb3ca6ee46427", 1) => &[10, 15],
            (SKY, 0) => &[6, 8],
            (SKY, 1) => &[2, 3, 4, 5],
            _ => &[],
        }
    }
}

pub(crate) fn trace(hash: &str) -> Option<&'static Trace> {
    static PROGRAMS: [Trace; 6] = [
        Trace::new(INDIRECT[2].0), Trace::new(INDIRECT[3].0), Trace::new(SKY),
        Trace::new("14264103296aa43a"), Trace::new("cb6adcc6da2613ff"), Trace::new("2f03a2df10503cef"),
    ];
    if !times() { return None; }
    PROGRAMS.iter().find(|p| p.hash == hash)
}

#[test]
fn sample_different_positions_in_alternating_gather_views() {
    let trace = Trace::new(INDIRECT[2].0);
    assert_eq!(trace.entries(1), &[1, 2, 5, 7, 10]);
    assert!(trace.entries(0).is_empty());
    assert_eq!((0..135).filter(|_| trace.sample().is_some()).collect::<Vec<_>>(), [0, 67, 134]);
    assert_eq!(Trace::new(INDIRECT[3].0).entries(1), &[10, 15]);
    assert_eq!(Trace::new(SKY).entries(1), &[2, 3, 4, 5]);
}

#[test]
fn lighting_trace_is_sparse_and_bounded_without_changing_gather_slots() {
    let probe = Trace::new("14264103296aa43a");
    assert_eq!(probe.indices(1, 0, 0).count(), 0);
    assert_eq!(probe.indices(1, 18, 1).take(4).collect::<Vec<_>>(), [16, 17, 0, 1]);
    assert_eq!(probe.indices(1, 18, 2).next(), Some(0));
    assert_eq!(probe.indices(1, 300, 16).next(), Some(256));
    assert_eq!(probe.indices(1, 300, u64::MAX).count(), 256);
    assert_eq!(probe.indices(0, usize::MAX, 0).count(), 256);
    assert_eq!(probe.indices(2, 3, 0).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!((0..515).filter(|_| probe.sample().is_some()).collect::<Vec<_>>(), [0, 257, 514]);
    assert_eq!(Trace::new(INDIRECT[2].0).indices(1, 100, 0).collect::<Vec<_>>(), [1, 2, 5, 7, 10]);
}

const SLOTS: u32 = 8;
// One additional timestamp pair per timed list, without borrowing a
// statistics slot or changing the regular mark/close/probe prefix.
pub(super) const EXTRA_TIMES: u32 = (SLOTS + 1) * 2;
const TIME_BYTES: u64 = EXTRA_TIMES as u64 * 8;
pub(super) const EXTRA_BYTES: u64 = TIME_BYTES + SLOTS as u64 * size_of::<Data>() as u64;
const _: () = assert!(size_of::<Data>() % 8 == 0);
// Odd interval samples both positions of Shade's pair.
static SEEN: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];

fn gather_index(hash: &str) -> Option<usize> {
    [2, 3].into_iter().find(|&i| INDIRECT[i].0 == hash)
}

// Created only for a verified pair in one final table. The two live
// entries are logged under (program, sample), without retaining a view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Gather {
    program: usize,
    sample: u64,
}

impl Gather {
    pub(crate) fn pair(hash: &str, sample: u64, buffer: bool, surface: bool) -> Option<Self> {
        let program = gather_index(hash)?;
        (buffer && surface).then_some(Self { program, sample })
    }

    pub(crate) fn eligible(&self, bound: bool, split: bool, max: u32, stride: u32) -> bool {
        let reason = if !bound { 0 } else if split { 1 }
            else if max != 1 || stride < 12 || stride % 4 != 0 { 2 } else { return true };
        GATHER_SKIPPED[reason].fetch_add(1, Ordering::Relaxed);
        false
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    program: usize,
    mark: usize,
    direct: Option<u64>,
    buffer: u64,
    offset: u64,
    counted: bool,
    gather: Option<Gather>,
    ordinal: u32,
}

// Direct dispatches seen at a fixed size in the phase windows. Stagger
// the probes so all three can be seen even when they share a list.
const TARGETS: [(&str, u64); 3] = [
    ("14264103296aa43a", 2560),
    ("cb6adcc6da2613ff", 11200),
    ("2f03a2df10503cef", 2730),
];
struct Schedule {
    ticket: AtomicU64,
    recorded: AtomicU64,
    collisions: AtomicU64,
    unavailable: AtomicU64,
}

fn scheduled(target: usize, ticket: u64) -> bool {
    ticket % 31 == target as u64 * 10
}

impl Schedule {
    const fn new(ticket: u64) -> Self {
        Self {
            ticket: AtomicU64::new(ticket),
            recorded: AtomicU64::new(0),
            collisions: AtomicU64::new(0),
            unavailable: AtomicU64::new(0),
        }
    }

    fn due(&self, target: usize) -> bool {
        scheduled(target, self.ticket.fetch_add(1, Ordering::Relaxed))
    }

    // Under the list lock. A loser advances its next turn by one call:
    // repeating the same list order cannot keep equal-rate streams in
    // lockstep. No retry, second pair or change to the winner's cadence.
    fn claim(&self, occupied: bool) -> bool {
        if occupied {
            self.ticket.fetch_add(1, Ordering::Relaxed);
            self.collisions.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        self.recorded.fetch_add(1, Ordering::Relaxed);
        true
    }
}

static SCHEDULES: [Schedule; TARGETS.len()] = [const { Schedule::new(0) }; TARGETS.len()];

// Report once at recording time across queues. A missing mark has no
// reliable scope, and a list may land in a different reporting window.
static GATHER_LOST: AtomicU64 = AtomicU64::new(0);
static GATHER_SKIPPED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn report_coverage(frame: u64) {
    let missed = GATHER_LOST.swap(0, Ordering::Relaxed);
    let [failed, split, other] = GATHER_SKIPPED.each_ref().map(|v| v.swap(0, Ordering::Relaxed));
    if missed | failed | split | other != 0 {
        tracing::info!(frame, missed, failed, split, other, "gpu Gather verified pairs without statistics");
    }
    let recorded = SORT_TAKEN.swap(0, Ordering::Relaxed);
    let missed = SORT_MISSED.swap(0, Ordering::Relaxed);
    if recorded + missed > 0 {
        tracing::info!(frame, period = SORT_PERIOD, recorded, missed, "gpu direct Sort 800 coverage");
    }
    for (&(program, groups), s) in TARGETS.iter().zip(&SCHEDULES) {
        let recorded = s.recorded.swap(0, Ordering::Relaxed);
        let collisions = s.collisions.swap(0, Ordering::Relaxed);
        let unavailable = s.unavailable.swap(0, Ordering::Relaxed);
        let attempts = recorded + collisions + unavailable;
        if attempts > 0 {
            tracing::info!(frame, program, groups, attempts, recorded, collisions, unavailable,
                "gpu dispatch coverage");
        }
    }
}

pub(super) fn fixed_groups(hash: &str) -> Option<u64> {
    TARGETS.iter().find(|t| t.0 == hash).map(|t| t.1)
}

// One full-span UAV (or the alternating short SRV for cb6a) from the
// final staged list. The sparse log carries the other bindings keyed by
// (hash, sample). Never associate by frame number, parity or arrival.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Binding {
    hash: &'static str,
    pub(super) sample: u64,
    pub(super) id: u64,
}

impl Binding {
    pub(crate) fn verified(
        hash: &'static str, sample: u64, slot: u8, k: u32, kind: larp_shader::ResourceType,
        id: u64, offset: Option<u64>, bytes: Option<u64>, size: u64,
    ) -> Option<Self> {
        use larp_shader::ResourceType::{Srv, Uav};
        let expected = match (hash, slot, k, kind) {
            ("14264103296aa43a", 0, 91, Uav) | ("2f03a2df10503cef", 0, 169, Uav) => 163840,
            ("cb6adcc6da2613ff", 1, 4, Srv) => 33600,
            _ => return None,
        };
        (id != 0 && offset == Some(0) && bytes == Some(expected) && size == expected)
            .then_some(Self { hash, sample, id })
    }
}

#[test]
fn lighting_views_follow_actual_probe_turns_and_reject_partial_views() {
    use larp_shader::ResourceType::{Srv, Uav};
    for (target, &(hash, _)) in TARGETS.iter().enumerate() {
        let trace = Trace::new(hash);
        let turns: Vec<_> = (0..558).filter(|&i| trace.aligned(target, i).is_some()).collect();
        let first = target as u64 * 10;
        assert_eq!(turns, [first, first + 279]);
        assert_ne!(turns[0] % 2, turns[1] % 2);
        let stalled = Trace::new(hash);
        assert_eq!((0..515).filter(|_| stalled.aligned(target, first).is_some())
            .collect::<Vec<_>>(), [0, 257, 514]);
    }
    let tag = |kind, id, offset, len| Binding::verified(TARGETS[0].0, 4, 0, 91, kind, id, Some(offset), Some(len), 163840);
    assert_eq!(tag(Uav, 9, 0, 163840).unwrap().sample, 4);
    assert_eq!(tag(Srv, 9, 0, 163840), None);
    assert_eq!(tag(Uav, 0, 0, 163840), None);
    assert_eq!(tag(Uav, 9, 4, 163840), None);
    assert_eq!(tag(Uav, 9, 0, 163839), None);
    assert!(Binding::verified(TARGETS[1].0, 0, 1, 4, Srv, 7, Some(0), Some(33600), 33600).is_some());
}

#[derive(Clone, Copy)]
struct Probe {
    binding: Option<Binding>,
    mark: usize,
    target: usize,
    // Number of statistics samples already recorded at insertion.
    pair: u32,
}

#[derive(Default)]
pub(super) struct Queries {
    heap: Option<ID3D12QueryHeap>,
    samples: Vec<Sample>,
    probe: Option<Probe>,
    unavailable: bool,
}

impl Queries {
    pub(super) fn reset(&mut self) {
        self.samples.clear();
        self.probe = None;
    }

    // A dense timestamp prefix keeps a single resolve. Statistics keep
    // their original indices even if a direct probe lands between them.
    fn pairs(&self) -> u32 {
        self.samples.len() as u32 + u32::from(self.probe.is_some())
    }

    fn stats_pair(&self, k: u32) -> u32 {
        k + u32::from(self.probe.is_some_and(|p| k >= p.pair))
    }
}

fn heap(list: &ID3D12GraphicsCommandList) -> Option<ID3D12QueryHeap> {
    // SAFETY: the list is live, the output pointer is ours.
    if unsafe { list.GetType() } != D3D12_COMMAND_LIST_TYPE_DIRECT {
        return None;
    }
    let device = &crate::host::host_if_initialized()?.device;
    let mut heap = None;
    let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS, Count: SLOTS, NodeMask: 0 };
    // SAFETY: nonzero count, direct list, and an owned out parameter.
    unsafe { device.CreateQueryHeap(&desc, &mut heap).ok()? };
    heap
}

/// The ordinary path records exactly the same command, including its
/// count buffer. No query on split or multiple records.
#[inline]
pub(crate) fn execute(
    list: &HostList, hash: &str, buffer: u64, offset: u64, counted: bool, gather: Option<Gather>,
    issue: impl FnOnce(),
) {
    if let Some(program) = INDIRECT.iter().position(|&(h, _)| h == hash) {
        let gather = gather.filter(|g| g.program == program && buffer != 0 && offset % 4 == 0);
        sample(list, Sample { program, buffer, offset, counted, gather, ..Sample::default() }, issue);
    } else {
        issue();
    }
}

pub(crate) fn direct(list: &HostList, hash: &str, groups: u64, binding: Option<Binding>, issue: impl FnOnce()) {
    if times()
        && let Some(target) = TARGETS.iter().position(|&(h, n)| groups == n && hash == h)
        && SCHEDULES[target].due(target)
    {
        let mut m = list.zones.marks();
        if m.on && !m.marks.is_empty() && m.marks.len() < super::limit() {
            let mark = m.marks.len() - 1;
            if m.marks[mark].work() == super::Work::NONE
                && super::focus_program(&m.marks[mark].name) == Some(hash)
                && let Some(stamps) = m.stamps.as_mut()
            {
                if !SCHEDULES[target].claim(stamps.irradiance.probe.is_some()) {
                    drop(m);
                    return issue();
                }
                let pair = stamps.irradiance.pairs();
                let first = stamps.count + 2 * pair;
                // SAFETY: the open list owns the heap. At most SLOTS earlier
                // samples and no previous probe. Both indices fit EXTRA_TIMES.
                unsafe { list.list.EndQuery(&stamps.heap, TIME, first) };
                issue();
                // SAFETY: same list, second reserved timestamp. No changes
                // to root arguments, resource states or query statistics.
                unsafe { list.list.EndQuery(&stamps.heap, TIME, first + 1) };
                let binding = binding.filter(|b| !larp_tracy::ON && b.hash == hash);
                stamps.irradiance.probe = Some(Probe { mark, target, pair, binding });
                return;
            }
        }
        SCHEDULES[target].unavailable.fetch_add(1, Ordering::Relaxed);
    }
    if let Some(i) = DIRECT.iter().position(|&(h, _)| h == hash) {
        sample(list, Sample { program: INDIRECT.len() + i, direct: Some(groups), ..Sample::default() }, issue);
    } else {
        issue();
    }
}

// Sort's direct, fixed-size sweep ran about 17 times per frame. A
// stride of 17 can always select the same lane. 71 rotates through
// all 17 positions and issues fewer GPU statistics/timestamp queries.
// Keep indirect work, other shapes and the independent Sky check intact.
const SORT_PERIOD: u64 = 71;
static SORT_SEEN: AtomicU64 = AtomicU64::new(0);
static SORT_TAKEN: AtomicU64 = AtomicU64::new(0);
static SORT_MISSED: AtomicU64 = AtomicU64::new(0);

fn fixed_sort(s: Sample) -> bool {
    s.direct == Some(800) && s.program >= INDIRECT.len() && program(s.program).0 == SORT.0
}

#[test]
fn fixed_sort_rotates_without_thinning_other_programs_or_indirect_work() {
    let sort = DIRECT.iter().position(|p| *p == SORT).unwrap() + INDIRECT.len();
    let s = Sample { program: sort, direct: Some(800), ..Sample::default() };
    assert!(fixed_sort(s));
    let stride = SORT_PERIOD;
    let mut lanes = [0; 17];
    for i in 0u64..(17 * 71) {
        if i.is_multiple_of(stride) { lanes[(i % 17) as usize] += 1; }
    }
    assert_eq!(lanes, [1; 17]);
    assert!(!fixed_sort(Sample { direct: Some(799), ..s }));
    assert!(!fixed_sort(Sample { program: INDIRECT.len(), ..s }));
    assert!(!fixed_sort(Sample { program: 5, direct: None, ..s }));
}

fn sample(list: &HostList, s: Sample, issue: impl FnOnce()) {
    if !times() {
        return issue();
    }
    let fixed = !larp_tracy::ON && fixed_sort(s);
    let due = if fixed {
        SORT_SEEN.fetch_add(1, Ordering::Relaxed).is_multiple_of(SORT_PERIOD)
    } else {
        SEEN[s.program].fetch_add(1, Ordering::Relaxed).is_multiple_of(17)
    };
    if due {
        let mut marks = list.zones.marks();
        let n = marks.marks.len();
        let ordinal = if s.gather.is_some() {
            marks.marks.last().and_then(|m| m.work().dispatches.try_into().ok()).unwrap_or(u32::MAX)
        } else { 0 };
        if marks.on && n != 0 && let Some(stamps) = marks.stamps.as_mut() {
            let before = stamps.irradiance.samples.len();
            record(&list.list, stamps, Sample { mark: n - 1, ordinal, ..s }, issue);
            if s.gather.is_some() && stamps.irradiance.samples.len() == before {
                GATHER_LOST.fetch_add(1, Ordering::Relaxed);
            }
            if fixed {
                let taken = stamps.irradiance.samples.len() > before;
                let counter = if taken { &SORT_TAKEN } else { &SORT_MISSED };
                counter.fetch_add(1, Ordering::Relaxed);
            }
            return;
        }
        if fixed {
            SORT_MISSED.fetch_add(1, Ordering::Relaxed);
        }
    }
    if s.gather.is_some() {
        GATHER_LOST.fetch_add(1, Ordering::Relaxed);
    }
    issue();
}

fn record(list: &ID3D12GraphicsCommandList, stamps: &mut Stamps, sample: Sample, issue: impl FnOnce()) {
    let q = &mut stamps.irradiance;
    let slot = q.samples.len() as u32;
    if slot >= SLOTS || q.unavailable || !times() {
        return issue();
    }
    if q.heap.is_none() {
        q.heap = heap(list);
    }
    let Some(stats) = &q.heap else {
        q.unavailable = true;
        return issue();
    };
    let first = stamps.count + q.stats_pair(slot) * 2;
    // SAFETY: slot < SLOTS, two dedicated timestamps per slot. The
    // recorder owns the list. No root state or resource state changes.
    unsafe {
        list.BeginQuery(stats, STATS, slot);
        list.EndQuery(&stamps.heap, TIME, first);
    }
    issue();
    // SAFETY: paired with the begin above, and inside the timestamp tail.
    unsafe {
        list.EndQuery(&stamps.heap, TIME, first + 1);
        list.EndQuery(stats, STATS, slot);
    }
    q.samples.push(sample);
}

pub(super) fn resolve(list: &ID3D12GraphicsCommandList, stamps: &Stamps) {
    let q = &stamps.irradiance;
    let n = q.samples.len() as u32;
    let pairs = q.pairs();
    if pairs == 0 { return; }
    let tail = super::timestamp_bytes(stamps.count);
    // SAFETY: resolve only ended queries, after the regular timestamp
    // capacity (including the optional read-back probe). Aligned destinations in the same COPY_DEST readback.
    unsafe {
        list.ResolveQueryData(&stamps.heap, TIME, stamps.count, 2 * pairs, &stamps.back, tail);
        if let Some(stats) = q.heap.as_ref().filter(|_| n > 0) {
            list.ResolveQueryData(stats, STATS, 0, n, &stamps.back, tail + TIME_BYTES);
        }
    }
}

#[derive(Default)]
pub(super) struct Stats {
    active: u64,
    zero: u64,
    counted: u64,
    invalid: u64,
    groups: u64,
    ticks: u64,
    zero_ticks: u64,
    slowest: Option<(u64, u64, Sample)>,
    active_by_phase: [u64; super::MIX_PHASES.len()],
    // Validated active samples inside a mixed phase-one stretch only.
    mixed: [u64; 2],
    // Active samples alone in their phase 1 stretch: count, before, inside, after.
    single: [u64; 4],
    // Valid active, valid zero, rejected. Preserve the first active only.
    linked: [u64; 3],
    first: Option<(Gather, u32, u64, u64, Sample)>,
}

impl Stats {
    fn link(&mut self, s: Sample, marks: &[super::Mark], t: &[u64], slot: u32,
        interval: [u64; 2], groups: Option<u64>, ordered: bool,
    ) {
        let Some(g) = s.gather else { return };
        let [start, end] = interval;
        let k = s.mark;
        let valid = !larp_tracy::ON && g.program == s.program && s.direct.is_none()
            && slot < SLOTS && k < super::limit() - 1 && k + 1 < t.len()
            && ordered && t[k] <= start && start <= end && end <= t[k + 1]
            && marks.get(k).is_some_and(|m| m.scope == Some(super::MIX_PHASES[0])
                && m.name.as_ref() == super::GROUP_CS && m.work().indirect != 0
                && s.ordinal != u32::MAX && u64::from(s.ordinal) < m.work().dispatches);
        match groups.filter(|_| valid) {
            None => self.linked[2] += 1,
            Some(0) => self.linked[1] += 1,
            Some(groups) => {
                self.linked[0] += 1;
                self.first.get_or_insert((g, slot, groups, end - start, s));
            }
        }
    }

    // Attribute only active, validated samples. Preserve the old totals even
    // when a saturated list or a missing outer timestamp prevents matching.
    fn locate(&mut self, s: Sample, marks: &[super::Mark], t: &[u64], start: u64, end: u64) {
        let k = s.mark;
        let Some(mark) = marks.get(k) else { return };
        if larp_tracy::ON || k + 1 >= super::limit() || k + 1 >= t.len()
            || !(t[k] <= start && start <= end && end <= t[k + 1])
            || mark.work().dispatches == 0
            || (mark.name.as_ref() != super::GROUP_CS && super::focus_program(&mark.name) != Some(program(s.program).0))
        {
            return;
        }
        let Some(i) = super::MIX_PHASES.iter().position(|&phase| mark.scope == Some(phase)) else { return };
        self.active_by_phase[i] += 1;
        let work = mark.work();
        if i == 0 && mark.name.as_ref() == super::GROUP_CS
            && work.indirect > 0 && work.indirect < work.dispatches
        {
            self.mixed[0] += 1;
            self.mixed[1] += end - start;
        }
        if i == 0 && mark.work().dispatches == 1 && mark.work().indirect == u64::from(s.direct.is_none())
            && mark.work().groups == s.direct.unwrap_or(0)
        {
            self.single[0] += 1;
            self.single[1] += start - t[k];
            self.single[2] += end - start;
            self.single[3] += t[k + 1] - end;
        }
    }

    fn add(&mut self, s: Sample, calls: u64, start: u64, end: u64) {
        let (_, threads, _) = program(s.program);
        let groups = calls / threads;
        if !calls.is_multiple_of(threads) || end < start || groups > 65535_u64.pow(3)
            || s.direct.is_some_and(|expected| expected != groups)
        {
            self.invalid += 1;
            return;
        }
        self.counted += u64::from(s.counted);
        let ticks = end - start;
        if groups == 0 {
            self.zero += 1;
            self.zero_ticks += ticks;
            return;
        }
        self.active += 1;
        self.groups = self.groups.saturating_add(groups);
        self.ticks += ticks;
        if self.slowest.is_none_or(|(old, ..)| ticks > old) {
            self.slowest = Some((ticks, groups, s));
        }
    }
}

/// One direct call inside an existing stretch. Read only after its fence.
pub(super) fn bracket(stamps: &Stamps) -> Option<(usize, &'static str, [u64; 2], Option<Binding>)> {
    let p = stamps.irradiance.probe?;
    // SAFETY: resolve copied the dense prefix including this completed
    // pair. The regular prefix reserves exactly stamps.count u64s.
    let ticks = unsafe {
        let ptr = stamps.at.add(stamps.count as usize + 2 * p.pair as usize);
        [*ptr, *ptr.add(1)]
    };
    Some((p.mark, TARGETS[p.target].0, ticks, p.binding))
}

// Timestamps are a dense prefix, including any direct bracket. Check
// the two neighbours only. This is independent of statistics slot order.
fn ordered_pair(prefix: &[u64], pair: usize) -> bool {
    let i = pair * 2;
    i + 1 < prefix.len() && (i == 0 || prefix[i - 1] <= prefix[i])
        && prefix[i] <= prefix[i + 1] && (i + 2 == prefix.len() || prefix[i + 1] <= prefix[i + 2])
}

#[test]
fn gather_timestamps_exclude_neighbour_overlap_and_unresolved_tail() {
    assert!(ordered_pair(&[1, 2], 0));
    assert!(ordered_pair(&[1, 2, 2, 3, 4, 5], 1));
    assert!(!ordered_pair(&[1, 4, 2, 3, 4, 5], 1));
    assert!(!ordered_pair(&[1, 2, 2, 5, 4, 5], 1));
    assert!(!ordered_pair(&[1, 2, 2, 3], 2));
    assert!(ordered_pair(&[9; EXTRA_TIMES as usize], SLOTS as usize));
}

/// Called with the list's fence complete, under the normal sums lock.
pub(super) fn collect(stamps: &Stamps, totals: &mut [Stats; COUNT], marks: &[super::Mark], t: &[u64]) {
    for (k, &s) in stamps.irradiance.samples.iter().enumerate() {
        // SAFETY: the list completed both resolves into its mapped tail.
        // Each statistic starts at an 8-byte boundary. Read CSInvocations only.
        let (calls, start, end, ordered) = unsafe {
            let tail = stamps.at.add(stamps.count as usize);
            let ptr = tail.add(EXTRA_TIMES as usize).cast::<Data>().add(k);
            let pair = stamps.irradiance.stats_pair(k as u32) as usize;
            let prefix = std::slice::from_raw_parts(tail, 2 * stamps.irradiance.pairs() as usize);
            let ordered = s.gather.is_none() || ordered_pair(prefix, pair);
            ((*ptr).CSInvocations, prefix[2 * pair], prefix[2 * pair + 1], ordered)
        };
        let stat = &mut totals[s.program];
        let active = stat.active;
        let invalid = stat.invalid;
        stat.add(s, calls, start, end);
        if s.gather.is_some() {
            let groups = (stat.invalid == invalid).then(|| calls / program(s.program).1);
            stat.link(s, marks, t, k as u32, [start, end], groups, ordered);
        }
        if stat.active != active {
            stat.locate(s, marks, t, start, end);
        }
    }
}

pub(super) fn report(queue: usize, totals: &[Stats; COUNT], ms: impl Fn(u64) -> f64) {
    for (i, s) in totals.iter().enumerate() {
        let (hash, _, mode) = program(i);
        if s.active + s.zero + s.invalid == 0 {
            continue;
        }
        if s.linked != [0; 3] {
            let first = s.first.map(|(g, slot, groups, ticks, sample)| (
                g.sample, slot, sample.mark, sample.ordinal, sample.buffer, sample.offset,
                sample.counted, groups, ms(ticks),
            ));
            tracing::info!(queue, hash, phase = 1, linked = ?s.linked, ?first, "gpu Gather binding");
        }
        let (ticks, groups, a) = s.slowest.unwrap_or_default();
        tracing::info!(
            "irradiance {mode} sample queue={queue} compute {hash} active={} zero={} counted={} invalid={} \
             groups={} active_ms={:.5} zero_ms={:.5} slowest_groups={groups} slowest_ms={:.5} args={}+{} \
             phase1_active={} phase67_active={} p1_single_active={} p1_before_ms={:.5} p1_inside_ms={:.5} p1_after_ms={:.5} p1_mixed_active={} p1_mixed_inside_ms={:.5}",
            s.active, s.zero, s.counted, s.invalid, s.groups, ms(s.ticks), ms(s.zero_ticks), ms(ticks), a.buffer, a.offset,
            s.active_by_phase[0], s.active_by_phase[1], s.single[0], ms(s.single[1]), ms(s.single[2]), ms(s.single[3]), s.mixed[0], ms(s.mixed[1])
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::core::s;

    #[test]
    fn gather_pairs_require_the_same_command_and_a_complete_phase_one_interval() {
        if larp_tracy::ON { return; }
        let hash = INDIRECT[2].0;
        let trace = Trace::new(hash);
        assert_eq!(trace.gather_slots(1), Some((7, 10)));
        assert_eq!(trace.gather_slots(0), None);
        assert_eq!(Trace::new(INDIRECT[3].0).gather_slots(1), Some((10, 15)));
        assert_eq!((0..171).filter(|i| trace.select(*i % 17 == 0, 85).is_some())
            .collect::<Vec<_>>(), [0, 85, 170]);
        assert!(Gather::pair(hash, 1, true, false).is_none());
        assert!(Gather::pair(INDIRECT[0].0, 1, true, true).is_none());
        let a = Sample { program: 2, gather: Gather::pair(hash, 9, true, true), ..Sample::default() };
        let b = Sample { ordinal: 1, gather: Gather::pair(hash, 10, true, true), ..a };
        let mut marks = [super::super::Mark {
            name: super::super::GROUP_CS.into(), scope: Some(super::super::MIX_PHASES[0]),
            activity: super::super::Activity::Dispatch(super::super::Work { dispatches: 3, indirect: 2, groups: 8 }),
        }];
        let mut stats = Stats::default();
        let t = [3, 20, 999];
        stats.link(a, &marks, &t, 0, [4, 6], Some(0), true);
        stats.link(b, &marks, &t, 1, [8, 14], Some(100), true);
        assert_eq!(stats.first.unwrap().0.sample, 10);
        for bad in [Sample { mark: 1, ..a }, Sample { program: 3, ..a }, Sample { ordinal: 3, ..a }] {
            stats.link(bad, &marks, &t, 0, [4, 6], Some(2), true);
        }
        stats.link(a, &marks, &t, SLOTS, [4, 6], Some(2), true);
        stats.link(a, &marks, &t, 0, [4, 21], Some(2), true);
        stats.link(a, &marks, &t, 0, [4, 6], Some(2), false);
        stats.link(a, &marks, &t, 0, [4, 6], None, true);
        marks[0].scope = Some(super::super::MIX_PHASES[1]);
        stats.link(a, &marks, &t, 0, [4, 6], Some(2), true);
        assert_eq!(stats.linked, [1, 1, 8]);
    }

    #[test]
    fn repeated_list_order_cannot_starve_synchronised_targets() {
        // Different histories put all three on the same initial turn.
        // Each subsequent list has one eligible call per target, in order.
        for order in [[0usize, 1, 2], [2, 1, 0]] {
            let schedules = [Schedule::new(0), Schedule::new(10), Schedule::new(20)];
            for _ in 0..=93 {
                let mut occupied = false;
                for target in order {
                    let s = &schedules[target];
                    if s.due(target) && s.claim(occupied) {
                        assert!(!occupied);
                        occupied = true;
                    }
                }
            }
            // First list collides twice, list 30 once. By list 60 all
            // three have separate turns and keep them on the next cycle.
            for (rank, target) in order.into_iter().enumerate() {
                let s = &schedules[target];
                assert_eq!(s.collisions.load(Ordering::Relaxed), rank as u64);
                assert_eq!(s.recorded.load(Ordering::Relaxed), 4 - rank as u64);
            }
        }
    }

    #[test]
    fn active_pairs_must_belong_to_the_same_single_phase_one_stretch_for_the_split() {
        if larp_tracy::ON { return; }
        let mut stats = Stats::default();
        let sample = Sample { program: INDIRECT.iter().position(|&p| p == PRIMARY).unwrap(), ..Sample::default() };
        let mut marks = [super::super::Mark {
            scope: Some("phase 1: lighting"),
            name: "compute 2fe078146e7045ff".into(),
            activity: super::super::Activity::Dispatch(super::super::Work { dispatches: 1, indirect: 1, groups: 0 }),
        }];
        let t = [10, 24, 999];
        stats.locate(sample, &marks, &t, 9, 20);
        stats.locate(sample, &marks, &t, 14, 25);
        stats.locate(sample, &marks, &t, 14, 21);
        marks[0].name = super::super::GROUP_CS.into();
        marks[0].dispatch(Some(4));
        stats.locate(sample, &marks, &t, 14, 21);
        marks[0].scope = Some("phase 67");
        stats.locate(sample, &marks, &t, 14, 21);
        assert_eq!(stats.active_by_phase, [2, 1]);
        assert_eq!(stats.single, [1, 4, 7, 3]);
        assert_eq!(stats.mixed, [1, 7]);
    }

    #[test]
    fn compact_readback_fits_the_last_pair_and_statistic_after_the_probe() {
        let regular = super::super::timestamp_bytes(4095 + 2);
        let stats = regular + TIME_BYTES;
        assert_eq!(regular, 32_776);
        assert_eq!(stats, 32_920);
        assert_eq!(stats % std::mem::align_of::<Data>() as u64, 0);
        assert_eq!(stats + SLOTS as u64 * size_of::<Data>() as u64, regular + EXTRA_BYTES);
        assert_eq!(regular + EXTRA_BYTES, 33_624);
    }

    #[test]
    fn direct_probe_keeps_stats_dense_and_resets_with_the_list() {
        for position in 0..=SLOTS {
            let mut q = Queries::default();
            q.samples.resize(position as usize, Sample::default());
            let pair = q.pairs();
            q.probe = Some(Probe { mark: 1, target: 2, pair, binding: None });
            assert_eq!(q.pairs(), position + 1);
            q.samples.resize(SLOTS as usize, Sample::default());
            let mut pairs: Vec<_> = (0..SLOTS).map(|k| q.stats_pair(k)).collect();
            pairs.insert(position as usize, pair);
            assert_eq!(pairs, (0..=SLOTS).collect::<Vec<_>>());
            assert_eq!(2 * q.pairs(), EXTRA_TIMES);
            q.reset();
            assert_eq!(q.pairs(), 0);
            assert_eq!(q.stats_pair(0), 0);
        }
    }

    #[test]
    fn gather_groups_use_shader_dimensions_and_sky_detects_bad_counts() {
        for (program, threads) in [(2, 64), (3, 32), (4, 32), (5, 64), (6, 64), (7, 32), (8, 64)] {
            let mut stats = Stats::default();
            let sample = Sample { program, direct: (program >= INDIRECT.len()).then_some(384), ..Sample::default() };
            stats.add(sample, threads * 384, 4, 91);
            stats.add(sample, threads * 384 - 1, 4, 91);
            assert_eq!((stats.active, stats.groups, stats.invalid), (1, 384, 1));
            if program >= INDIRECT.len() {
                stats.add(sample, threads * 383, 0, 1);
                assert_eq!((stats.groups, stats.invalid), (384, 2));
            }
        }
    }

    #[test]
    fn empty_and_invalid_queries_do_not_distort_active_cost() {
        let mut s = Stats::default();
        let sample = Sample { counted: true, buffer: 15, ..Sample::default() };
        s.add(sample, 64 * 31, 0, 42);
        s.add(sample, 0, 42, 120);
        s.add(sample, 65, 120, 300);
        s.add(sample, 64, 10, 5);
        s.add(sample, u64::MAX - 63, 0, 999);
        s.add(Sample::default(), 64 * 4, 0, 22);
        assert_eq!((s.active, s.zero, s.invalid, s.counted), (2, 1, 3, 2));
        assert_eq!((s.groups, s.ticks, s.zero_ticks), (35, 64, 78));
        let (ticks, groups, a) = s.slowest.unwrap();
        assert_eq!((ticks, groups, a.buffer), (42, 31, 15));
    }

    #[test]
    #[ignore = "requires D3D12 and LARP_CARD_TIMES=1, run alone"]
    fn irradiance_queries_follow_indirect_work_and_list_reuse() {
        assert!(times());
        let host = crate::host::host().expect("D3D12");
        let device = &host.device;
        let root = crate::host::root_signature_from_params(device, &[
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ]).unwrap();
        let code = crate::host::compile(
            "RWByteAddressBuffer dst : register(u0); [numthreads(8,8,1)] void main() { dst.InterlockedAdd(0, 1); }",
            s!("main"), s!("cs_5_1"),
        ).unwrap();
        let mut pipeline = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        };
        let dispatch = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
        let mut signature: Option<ID3D12CommandSignature> = None;
        // SAFETY: live shader code, signature and owned out parameters.
        let (pso, allocator, list, fence) = unsafe {
            let result = device.CreateComputePipelineState::<ID3D12PipelineState>(&pipeline);
            std::mem::ManuallyDrop::drop(&mut pipeline.pRootSignature);
            device.CreateCommandSignature(&D3D12_COMMAND_SIGNATURE_DESC {
                ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &dispatch, NodeMask: 0,
            }, None::<&ID3D12RootSignature>, &mut signature).unwrap();
            let a: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let l: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None).unwrap();
            let f: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (result.unwrap(), a, l, f)
        };
        let signature = signature.unwrap();
        let buffer = |kind, state, flags| {
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Width: 64, Height: 1, MipLevels: 1, DepthOrArraySize: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Flags: flags,
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ..Default::default()
            };
            let mut resource: Option<ID3D12Resource> = None;
            // SAFETY: output owned here, valid buffer properties per heap type.
            unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut resource) }.unwrap();
            resource.unwrap()
        };
        let args = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_FLAG_NONE);
        let dst = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let words = [3u32, 5, 2, 0, 1, 1, 0, 1];
        // SAFETY: 32 bytes of a 64-byte upload buffer, before submission.
        unsafe {
            let mut ptr = std::ptr::null_mut();
            args.Map(0, None, Some(&mut ptr)).unwrap();
            std::ptr::copy_nonoverlapping(words.as_ptr(), ptr.cast::<u32>(), words.len());
            args.Unmap(0, None);
        }
        let zones = super::super::OnList::default();
        for run in 1..=2 {
            zones.reset();
            // SAFETY: closed list and completed fence before reuse.
            unsafe {
                if run == 2 {
                    allocator.Reset().unwrap();
                    list.Reset(&allocator, None).unwrap();
                }
                list.SetComputeRootSignature(&root);
                list.SetPipelineState(&pso);
                list.SetComputeRootUnorderedAccessView(0, dst.GetGPUVirtualAddress());
            }
            super::super::marked(&list, &zones, 42, None, "indirect test".into(), super::super::GraphicsHead::default);
            let mut issued = 0;
            {
                let mut marks = zones.marks();
                let stamps = marks.stamps.as_mut().unwrap();
                for (k, (offset, count)) in [(0, None), (12, None), (0, Some(24)), (0, Some(28))].into_iter().enumerate() {
                    let sample = Sample { program: k % 2, offset, counted: count.is_some(), buffer: 5, ..Sample::default() };
                    record(&list, stamps, sample, || {
                        issued += 1;
                        // SAFETY: each record and optional counter fits the live upload buffer.
                        unsafe { list.ExecuteIndirect(&signature, 1, &args, offset, count.map(|_| &args), count.unwrap_or(0)) };
                    });
                }
                for _ in 0..5 {
                    let sample = Sample { program: INDIRECT.len(), direct: Some(384), ..Sample::default() };
                    record(&list, stamps, sample, || {
                        issued += 1;
                        // SAFETY: same live root and 8x8 test pipeline as above.
                        unsafe { list.Dispatch(384, 1, 1) };
                    });
                }
                assert_eq!(stamps.irradiance.samples.len(), SLOTS as usize);
                assert_eq!(issued, 9);
            }
            super::super::close_on(&list, &zones);
            // SAFETY: owned list and fence, no reads until the fence completes.
            unsafe { list.Close().unwrap() };
            host.run_own(&list, &fence, run).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
            // SAFETY: the queue signals this fence at the end of each run.
            while unsafe { fence.GetCompletedValue() } < run {
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let marks = zones.marks();
            let mut stats = std::array::from_fn(|_| Stats::default());
            collect(marks.stamps.as_ref().unwrap(), &mut stats, &[], &[]);
            assert_eq!((stats[INDIRECT.len()].groups, stats[INDIRECT.len()].invalid), (4 * 384, 0));
            for s in &stats[..2] {
                assert_eq!((s.active, s.zero, s.counted, s.groups, s.invalid), (1, 1, 1, 30, 0));
            }
        }
    }
}
