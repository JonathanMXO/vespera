//! A sparse second partition inside the original grouped marks. One selected
//! mark per recording at most. Never split a Tracy or layer mark. Lighting's
//! dispatches are cut too: in tests 63 and 64 their time rose with no program
//! named for it. Its marks stay whole, a cut only adds a timestamp inside one.
//! Reuse the mark's edges when possible. Interior timestamps live after the
//! irradiance queries and their data. No new fence, mapping or read at submit.
use super::{GROUP_CS, GROUP_GRAPHICS, HostList, Mark, Stamps, irradiance, timestamp_bytes};
use crate::pipeline::host::HostPipeline;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_QUERY_TYPE_TIMESTAMP as TIME, ID3D12GraphicsCommandList,
};

pub(super) const PHASES: [&str; 5] = [
    "phase 58",
    "phase 67",
    "phase 76: g-buffer, trees",
    "phase 77: g-buffer, grass",
    "phase 1: lighting",
];
/// Dispatches and graphics of each phase, but lighting's dispatches alone.
pub(super) const LANES: usize = 2 * PHASES.len() - 1;
const RUNS: usize = 6;
pub(super) const TIMES: u32 = RUNS as u32 + 1;
const KEYS: usize = 32;
static SELECTED: [AtomicU64; LANES] = [const { AtomicU64::new(0) }; LANES];
static COLLISIONS: [AtomicU64; LANES] = [const { AtomicU64::new(0) }; LANES];
static TURN: [AtomicU64; LANES] = [const { AtomicU64::new(0) }; LANES];
static REPORTED: [AtomicU64; LANES] = [const { AtomicU64::new(0) }; LANES];
static PREVIOUS: [AtomicU32; LANES] = [const { AtomicU32::new(0) }; LANES];

// One recorder per open list. Zero off, one counting binds only, two
// inside the band, three inside with the first table attempt still due.
// Four counts the unmeasured suffix without locking the marks again.
pub(crate) fn pending_view(list: &HostList) -> bool {
    list.zones.sampling.load(Relaxed) == 3
}

pub(super) fn measuring(list: &HostList) -> bool {
    matches!(list.zones.sampling.load(Relaxed), 2 | 3)
}

fn period(i: usize) -> u64 {
    if i < 2 { 13 } else { 37 }
}

pub(crate) fn want_shape(list: &HostList) -> bool {
    !larp_tracy::ON
        && super::times()
        && lane(super::SCOPE.get(), GROUP_GRAPHICS).is_some_and(|i| {
            match list.zones.sampling.load(Relaxed) {
                0 => TURN[i].load(Relaxed) % period(i) == 0,
                4 => false,
                _ => true,
            }
        })
}

pub(super) fn coverage(frame: u64) {
    let take = |a: &[AtomicU64; LANES]| -> [u64; LANES] { std::array::from_fn(|i| a[i].swap(0, Relaxed)) };
    let eligible: [u64; LANES] = std::array::from_fn(|i| {
        let n = TURN[i].load(Relaxed);
        n.wrapping_sub(REPORTED[i].swap(n, Relaxed))
    });
    let selected = take(&SELECTED);
    let conflicts = take(&COLLISIONS);
    if eligible != [0; LANES] || selected != [0; LANES] || conflicts != [0; LANES] {
        tracing::info!(
            frame,
            ?eligible,
            ?selected,
            ?conflicts,
            "gpu sampled recordings (CS, graphics for 58, 67, 76, 77; CS for 1)"
        );
    }
}

fn lane(scope: Option<&str>, name: &str) -> Option<usize> {
    let kind = match name {
        GROUP_CS => 0,
        GROUP_GRAPHICS => 1,
        _ => return None,
    };
    let phase = scope?;
    PHASES
        .iter()
        .position(|&s| s == phase)
        .map(|i| 2 * i + kind)
        .filter(|&i| i < LANES)
}

// Rotate the sampled band of binds. A short previous mark can bias the
// next band towards the head, a long one can leave it empty. Count both.
fn offset(turn: u64, previous: u32) -> u32 {
    if turn % 3 == 0 {
        return 0;
    }
    ((turn.wrapping_mul(0x9e3779b97f4a7c15) >> 32) * u64::from(previous) >> 32) as u32
}

#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
struct Program {
    key: [u8; 16],
    first: Option<u64>,
    pixel: Option<u64>,
    mesh: bool,
    masks: [u8; 2],
    samples: u32,
    formats: [u8; 9],
    shape: [u16; 3],
    topology: u32,
    slots: Option<u8>,
}

#[derive(Default, Clone, Copy, Debug)]
struct Volume {
    binds: u64,
    direct: u64,
    indirect: u64,
    max_commands: u64,
    groups: u64,
    vertices: u64,
    indices: u64,
    instances: u64,
    zero: u64,
    barriers: [u64; 3],
}

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Groups([u32; 3]),
    Draw(u32, u32, bool),
    Indirect(u32),
}

impl Volume {
    fn add(&mut self, other: &Self) {
        self.binds += other.binds;
        self.direct += other.direct;
        self.indirect += other.indirect;
        self.max_commands += other.max_commands;
        self.groups = self.groups.saturating_add(other.groups);
        self.vertices = self.vertices.saturating_add(other.vertices);
        self.indices = self.indices.saturating_add(other.indices);
        self.instances += other.instances;
        self.zero += other.zero;
        for (to, n) in self.barriers.iter_mut().zip(other.barriers) {
            *to += n;
        }
    }

    fn issue(&mut self, command: Command) {
        let empty = match command {
            Command::Groups(xyz) => {
                self.direct += 1;
                let n = xyz
                    .map(u64::from)
                    .into_iter()
                    .fold(1u64, u64::saturating_mul);
                self.groups = self.groups.saturating_add(n);
                n == 0
            }
            Command::Draw(n, instances, indexed) => {
                self.direct += 1;
                self.instances += u64::from(instances);
                let sum = if indexed {
                    &mut self.indices
                } else {
                    &mut self.vertices
                };
                *sum = sum.saturating_add(u64::from(n) * u64::from(instances));
                n == 0 || instances == 0
            }
            Command::Indirect(max) => {
                self.indirect += 1;
                self.max_commands += u64::from(max);
                max == 0
            }
        };
        self.zero += u64::from(empty);
    }
}

#[derive(Default)]
struct Run {
    program: Program,
    // Local comparison only, never reported.
    targets: u64,
    volume: Volume,
    xyz: Option<[u32; 3]>,
    varied: bool,
    view: Option<View>,
}

impl Run {
    fn issue(&mut self, cmd: Command) {
        if let Command::Groups(xyz) = cmd {
            self.varied |= *self.xyz.get_or_insert(xyz) != xyz;
        }
        self.volume.issue(cmd);
    }
}

// First resolved texture on a sampled bind, never a material identifier.
pub(crate) type View = (u8, u32, bool, u64, u64, u32, i32);
pub(super) type Targets = (usize, u32, u32, [u16; 3], u64, Option<u8>);

#[derive(Default)]
pub(super) struct Sample {
    selected: Option<(usize, usize)>, // mark index, lane
    frame: u64,
    skip: u32,
    binds: u32,
    cuts: u32,
    complete: bool,
    lost: bool,
    runs: Vec<Run>,
}

impl Sample {
    pub(super) fn reset(&mut self) {
        self.runs.clear();
        *self = Self {
            runs: std::mem::take(&mut self.runs),
            ..Self::default()
        };
    }

    pub(super) fn begin(&mut self, k: usize, scope: Option<&str>, name: &str) -> bool {
        let Some(i) = lane(scope, name) else {
            return false;
        };
        let period = period(i);
        let n = TURN[i].fetch_add(1, Relaxed);
        if n % period != 0 {
            return false;
        }
        if self.selected.is_some() {
            COLLISIONS[i].fetch_add(1, Relaxed);
            return false;
        }
        SELECTED[i].fetch_add(1, Relaxed);
        self.selected = Some((k, i));
        self.skip = offset(n / period, PREVIOUS[i].load(Relaxed));
        self.frame = crate::frame::current();
        true
    }

    pub(super) fn finish(&mut self, lost: bool, suffix: u32) {
        self.binds = self.binds.saturating_add(suffix);
        if let Some((_, i)) = self.selected {
            self.lost |= lost;
            PREVIOUS[i].store(self.binds, Relaxed);
        }
    }

    // Called before recording a bind. Count even binds without a command,
    // but never attach their time to a different PSO.
    fn bind(
        &mut self,
        key: [u8; 16],
        targets: u64,
        topology: u32,
        describe: impl FnOnce() -> Program,
        mut cut: impl FnMut(u32),
    ) {
        let pos = self.binds;
        self.binds = self.binds.saturating_add(1);
        if pos < self.skip || self.complete {
            return;
        }
        if let Some(run) = self.runs.last_mut()
            && run.program.key == key
            && run.targets == targets
            && run.program.topology == topology
        {
            run.volume.binds += 1;
            return;
        }
        if pos != 0 {
            cut(self.cuts);
            self.cuts += 1;
        }
        if self.runs.len() == RUNS {
            self.complete = true;
            return;
        }
        if self.runs.is_empty() {
            self.runs.reserve_exact(RUNS);
        }
        self.runs.push(Run {
            program: describe(),
            targets,
            volume: Volume {
                binds: 1,
                ..Volume::default()
            },
            ..Run::default()
        });
    }

    pub(super) fn issue(&mut self, cmd: Command) {
        if let Some(run) = self.current() {
            run.issue(cmd);
        }
    }

    fn current(&mut self) -> Option<&mut Run> {
        if self.complete {
            None
        } else {
            self.runs.last_mut()
        }
    }
}

pub(super) fn bind(list: &HostList, p: &HostPipeline, info: Targets) {
    let mut m = list.zones.marks();
    let Some(s) = m.stamps.as_mut() else { return };
    let (_, _, topology, shape, targets, slots) = info;
    let start = s.count + irradiance::EXTRA_TIMES;
    let old = s.detail.runs.len();
    s.detail.bind(
        p.timing_key,
        targets,
        topology,
        || {
            let hash = |stage: &crate::pipeline::host::Stage| {
                u64::from_str_radix(&stage.shader.hash, 16).ok()
            };
            Program {
                key: p.timing_key,
                first: p.stages.first().and_then(hash),
                pixel: p
                    .stages
                    .iter()
                    .find(|s| s.shader.stage == "pixel")
                    .and_then(hash),
                mesh: p.mesh,
                masks: p.timing_masks,
                samples: p.samples,
                formats: p.timing_formats,
                shape,
                topology,
                slots,
            }
        },
        |i| {
            // SAFETY: open list, dedicated tail. At most one start, RUNS-1
            // inner boundaries and one end. Only these indices are resolved.
            debug_assert!(i < TIMES);
            unsafe { list.list.EndQuery(&s.heap, TIME, start + i) };
        },
    );
    let mode = if s.detail.complete {
        4
    } else if s.detail.runs.len() != old {
        3
    } else if s.detail.current().is_some() {
        2
    } else {
        1
    };
    list.zones.sampling.store(mode, Relaxed);
}

#[inline]
fn update(list: &HostList, f: impl FnOnce(&mut Run)) {
    if measuring(list)
        && let Some(s) = list.zones.marks().stamps.as_mut()
        && let Some(run) = s.detail.current()
    {
        f(run);
    }
}

pub(super) fn draw(list: &HostList, cmd: Command) {
    update(list, |run| run.issue(cmd));
}

pub(crate) fn barriers(list: &HostList, global: usize, texture: usize, indirect: bool) {
    update(list, |r| {
        r.volume.barriers[0] += global as u64;
        r.volume.barriers[1] += texture as u64;
        r.volume.barriers[2] += u64::from(indirect);
    });
}

pub(crate) fn inspect(list: &HostList, lookup: impl FnOnce() -> Option<View>) {
    if pending_view(list) {
        list.zones.sampling.store(2, Relaxed);
        // Resolve outside the marks lock. One bounded table attempt per run.
        let view = lookup();
        update(list, |r| r.view = view);
    }
}

fn tail(count: u32) -> u64 {
    timestamp_bytes(count) + irradiance::EXTRA_BYTES
}

pub(super) fn resolve(list: &ID3D12GraphicsCommandList, s: &Stamps) {
    let n = s.detail.cuts;
    if n == 0 {
        return;
    }
    // SAFETY: contiguous ended queries, aligned after all existing data.
    unsafe {
        list.ResolveQueryData(
            &s.heap,
            TIME,
            s.count + irradiance::EXTRA_TIMES,
            n,
            &s.back,
            tail(s.count),
        );
    }
}

#[derive(Default)]
struct Cost {
    program: Program,
    count: u64,
    by_issue: [u64; 3],
    ticks: u64,
    peak: u64,
    frame: u64,
    xyz: Option<[u32; 3]>,
    varied: bool,
    view: Option<View>,
    volume: Volume,
}

#[derive(Default)]
pub(super) struct Window {
    samples: u64,
    empty: u64,
    invalid: u64,
    overflow: u64,
    parent: u64,
    covered: u64,
    binds: u64,
    cuts: u64,
    costs: Vec<Cost>,
}

impl Window {
    fn add(&mut self, s: &Sample, start: u64, end: u64, cuts: &[u64]) {
        self.samples += 1;
        self.binds += u64::from(s.binds);
        self.cuts += cuts.len() as u64;
        self.parent += end.saturating_sub(start);
        if s.lost || end < start || cuts.iter().any(|&v| v < start || v > end) || !cuts.is_sorted()
        {
            self.invalid += 1;
            return;
        }
        if s.runs.is_empty() {
            self.empty += 1;
            return;
        }
        let head = usize::from(s.skip > 0);
        if cuts.len() != head + s.runs.len() - 1 + usize::from(s.complete) {
            self.invalid += 1;
            return;
        }
        let mut at = if head == 1 { cuts[0] } else { start };
        for (i, r) in s.runs.iter().enumerate() {
            let next = cuts.get(i + head).copied().unwrap_or(end);
            let ticks = next - at;
            at = next;
            if r.volume.direct + r.volume.indirect == 0 {
                self.empty += 1;
                continue;
            }
            let j = self
                .costs
                .iter()
                .position(|c| c.program == r.program)
                .unwrap_or(self.costs.len());
            if j == KEYS {
                self.overflow += 1;
                continue;
            }
            if j == self.costs.len() {
                self.costs.push(Cost {
                    program: r.program,
                    ..Cost::default()
                });
            }
            let c = &mut self.costs[j];
            if c.count == 0 || ticks > c.peak {
                c.peak = ticks;
                c.frame = s.frame;
                c.view = r.view;
            }
            if let Some(xyz) = r.xyz {
                c.varied |= *c.xyz.get_or_insert(xyz) != xyz || r.varied;
            }
            c.count += 1;
            let class = match (r.volume.direct, r.volume.indirect) {
                (_, 0) => 0,
                (0, _) => 1,
                _ => 2,
            };
            c.by_issue[class] += ticks;
            c.ticks += ticks;
            c.volume.add(&r.volume);
            self.covered += ticks;
        }
    }

    pub(super) fn report(&self, frame: u64, queue: usize, i: usize, ms: impl Fn(u64) -> f64) {
        if self.samples == 0 {
            return;
        }
        let phase = PHASES[i / 2];
        let compute = i % 2 == 0;
        let mut top = self.costs.iter().collect::<Vec<_>>();
        top.sort_unstable_by_key(|c| std::cmp::Reverse(c.ticks));
        // Lighting: enough of them to name one that grows, not only the largest.
        let lines = if i == LANES - 1 { 12 } else { 2 };
        let shown: u64 = top.iter().take(lines).map(|c| c.ticks).sum();
        tracing::info!(
            frame,
            queue,
            phase,
            compute,
            sampled = self.samples,
            invalid = self.invalid,
            empty = self.empty,
            overflow = self.overflow,
            binds = self.binds,
            cuts = self.cuts,
            keys = top.len(),
            parent_ms = ms(self.parent),
            covered_ms = ms(self.covered),
            omitted_ms = ms(self.covered - shown),
            "gpu sampled phase coverage"
        );
        for c in top.into_iter().take(lines) {
            let p = c.program;
            let v = &c.volume;
            tracing::info!(frame, queue, phase, compute,
                pso = %format_args!("{:032x}", u128::from_be_bytes(p.key)),
                first = ?p.first.map(|h| format!("{h:016x}")), pixel = ?p.pixel.map(|h| format!("{h:016x}")),
                mesh = p.mesh, masks = ?p.masks, samples = p.samples, formats = ?p.formats,
                shape = ?p.shape, topology = p.topology, slots = ?p.slots, peak_view = ?c.view,
                runs = c.count, ms = ms(c.ticks), peak_ms = ms(c.peak), peak_frame = c.frame,
                by_issue_ms = ?c.by_issue.map(&ms),
                binds = v.binds, direct = v.direct, indirect = v.indirect, max_commands = v.max_commands,
                groups = v.groups, first_xyz = ?c.xyz, varied = c.varied, vertices = v.vertices,
                indices = v.indices, instances = v.instances, zero = v.zero, barriers = ?v.barriers,
                "gpu sampled phase program");
        }
    }
}

pub(super) fn collect(s: &Stamps, windows: &mut [Window; LANES], marks: &[Mark], t: &[u64]) {
    let Some((k, i)) = s.detail.selected else {
        return;
    };
    let w = &mut windows[i];
    if k >= marks.len()
        || k + 1 >= t.len()
        || lane(marks[k].scope, &marks[k].name) != Some(i)
        || s.detail.cuts > TIMES
    {
        w.invalid += 1;
        w.samples += 1;
        return;
    }
    // SAFETY: called after landing. Only the resolved prefix of this
    // recording is read, after the irradiance data, never a stale suffix.
    let cuts = unsafe {
        std::slice::from_raw_parts(
            s.at.add((tail(s.count) / 8) as usize),
            s.detail.cuts as usize,
        )
    };
    w.add(&s.detail, t[k], t[k + 1], cuts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_exact_and_tail_follows_all_lighting_data() {
        assert_eq!(lane(Some("phase 58"), GROUP_CS), Some(0));
        assert_eq!(lane(Some("phase 58"), GROUP_GRAPHICS), Some(1));
        assert_eq!(lane(Some(PHASES[3]), GROUP_GRAPHICS), Some(7));
        assert_eq!(lane(Some(PHASES[1]), "layer"), None);
        assert_eq!(lane(Some("phase 580"), GROUP_CS), None);
        assert_eq!(lane(Some("phase 1: lighting"), GROUP_CS), Some(LANES - 1));
        assert_eq!(PHASES[(LANES - 1) / 2], "phase 1: lighting");
        assert_eq!(lane(Some("phase 1: lighting"), GROUP_GRAPHICS), None);
        assert_eq!(lane(Some("phase 10"), GROUP_CS), None);
        assert_eq!(lane(None, GROUP_CS), None);
        assert_eq!(tail(4097) % 8, 0);
        assert!(tail(4097) > timestamp_bytes(4097 + irradiance::EXTRA_TIMES));
        assert_eq!(offset(0, 500), 0);
        assert!((1..100).any(|i| offset(i, 500) > 400));
    }

    #[test]
    fn same_program_target_change_empty_bind_and_bad_boundaries() {
        let mut s = Sample::default();
        for target in [1, 1, 2, 3] {
            s.bind([0; 16], target, 0, Program::default, |_| {});
            if target != 2 {
                s.current().unwrap().volume.issue(Command::Draw(5, 2, true));
            }
        }
        let mut w = Window::default();
        w.add(&s, 10, 90, &[30, 60]);
        assert_eq!((w.parent, w.covered, w.empty), (80, 50, 1));
        assert_eq!(w.costs[0].volume.indices, 30);
        assert_eq!(w.costs[0].peak, 30);
        assert_eq!(w.costs[0].by_issue, [50, 0, 0]);
        for cuts in [&[60, 30][..], &[0, 20], &[20, 100], &[20]] {
            w.add(&s, 10, 90, cuts);
        }
        s.lost = true;
        w.add(&s, 10, 90, &[30, 60]);
        assert_eq!((w.invalid, w.covered), (5, 50));
        s.reset();
        assert!(s.runs.is_empty() && !s.lost && s.selected.is_none());
    }

    #[test]
    fn last_cut_stops_at_change_and_never_charges_the_suffix() {
        let mut s = Sample {
            skip: 1,
            ..Sample::default()
        };
        let mut cuts = vec![];
        for i in 0..20 {
            let key = [i; 16];
            s.bind(
                key,
                1,
                0,
                || Program {
                    key,
                    ..Program::default()
                },
                |k| cuts.push(u64::from(k) + 1),
            );
            if let Some(r) = s.current() {
                r.volume.issue(Command::Indirect(9));
            }
        }
        assert_eq!(cuts.len(), TIMES as usize);
        s.finish(false, 12);
        assert_eq!(s.binds, 32);
        let mut w = Window::default();
        w.add(&s, 0, 1000, &cuts);
        assert_eq!((w.covered, w.costs.len()), (RUNS as u64, RUNS));
        assert!(w.costs.iter().all(|c| c.by_issue == [0, 1, 0]
            && c.volume.indirect == 1
            && c.volume.max_commands == 9
            && c.volume.groups == 0));
    }

    #[test]
    fn a_changed_topology_and_varying_group_dimensions_are_visible() {
        let mut s = Sample::default();
        for topology in [1, 2] {
            s.bind(
                [1; 16],
                1,
                topology,
                || Program {
                    key: [1; 16],
                    topology,
                    ..Program::default()
                },
                |_| {},
            );
            s.issue(Command::Groups([1, 2, 4]));
            s.issue(Command::Groups([4, 2, 1]));
        }
        assert_eq!(s.cuts, 1);
        let mut w = Window::default();
        w.add(&s, 0, 10, &[4]);
        assert_eq!(w.costs.len(), 2);
        assert!(w.costs.iter().all(|c| c.varied && c.volume.groups == 16));
        s.issue(Command::Indirect(1));
        let mut mixed = Window::default();
        mixed.add(&s, 0, 10, &[4]);
        assert_eq!(mixed.costs[1].by_issue, [0, 0, 6]);
    }

    #[test]
    fn whole_run_needs_no_extra_timestamp_and_keys_are_bounded() {
        let mut w = Window::default();
        for i in 0..=KEYS {
            let mut s = Sample::default();
            let key = [i as u8; 16];
            s.bind(
                key,
                0,
                0,
                || Program {
                    key,
                    ..Program::default()
                },
                |_| panic!(),
            );
            let v = &mut s.current().unwrap().volume;
            v.issue(Command::Groups([3, 2, 1]));
            v.issue(Command::Groups([0, 2, 1]));
            w.add(&s, 1, 4, &[]);
        }
        assert_eq!(w.overflow, 1);
        assert_eq!(w.covered, 3 * KEYS as u64);
        let v = w.costs[0].volume;
        assert_eq!((v.direct, v.groups, v.zero), (2, 6, 1));
    }
}
