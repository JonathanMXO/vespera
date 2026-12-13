//! Time individual Gather and indirect irradiance passes and count work actually run.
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
// Bind samples and GPU samples are independent: correlate by frame window
// only. Keep the hot path outside CARD_TIMES free of sample counters.
pub(crate) struct Trace {
    pub(crate) hash: &'static str,
    seen: AtomicU64,
}

impl Trace {
    const fn new(hash: &'static str) -> Self {
        Self { hash, seen: AtomicU64::new(0) }
    }

    pub(crate) fn sample(&self) -> bool {
        self.seen.fetch_add(1, Ordering::Relaxed).is_multiple_of(67)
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
    static PROGRAMS: [Trace; 3] = [Trace::new(INDIRECT[2].0), Trace::new(INDIRECT[3].0), Trace::new(SKY)];
    if !times() { return None; }
    PROGRAMS.iter().find(|p| p.hash == hash)
}

#[test]
fn sample_different_positions_in_alternating_gather_views() {
    let trace = Trace::new(INDIRECT[2].0);
    assert_eq!(trace.entries(1), &[1, 2, 5, 7, 10]);
    assert!(trace.entries(0).is_empty());
    assert_eq!((0..135).filter(|_| trace.sample()).collect::<Vec<_>>(), [0, 67, 134]);
    assert_eq!(Trace::new(INDIRECT[3].0).entries(1), &[10, 15]);
    assert_eq!(Trace::new(SKY).entries(1), &[2, 3, 4, 5]);
}

const SLOTS: u32 = 8;
pub(super) const EXTRA_TIMES: u32 = SLOTS * 2;
const TIME_BYTES: u64 = EXTRA_TIMES as u64 * 8;
pub(super) const EXTRA_BYTES: u64 = TIME_BYTES + SLOTS as u64 * size_of::<Data>() as u64;
const _: () = assert!(size_of::<Data>() % 8 == 0);
// Odd interval samples both positions of Shade's pair.
static SEEN: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];

#[derive(Clone, Copy, Default)]
struct Sample {
    program: usize,
    direct: Option<u64>,
    buffer: u64,
    offset: u64,
    counted: bool,
}

#[derive(Default)]
pub(super) struct Queries {
    heap: Option<ID3D12QueryHeap>,
    samples: Vec<Sample>,
    unavailable: bool,
}

impl Queries {
    pub(super) fn reset(&mut self) {
        self.samples.clear();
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
    list: &HostList, hash: &str, buffer: u64, offset: u64, counted: bool, issue: impl FnOnce(),
) {
    if let Some(program) = INDIRECT.iter().position(|&(h, _)| h == hash) {
        sample(list, Sample { program, buffer, offset, counted, direct: None }, issue);
    } else {
        issue();
    }
}

pub(crate) fn direct(list: &HostList, hash: &str, groups: u64, issue: impl FnOnce()) {
    if let Some(i) = DIRECT.iter().position(|&(h, _)| h == hash) {
        sample(list, Sample { program: INDIRECT.len() + i, direct: Some(groups), ..Sample::default() }, issue);
    } else {
        issue();
    }
}

fn sample(list: &HostList, s: Sample, issue: impl FnOnce()) {
    if times() && SEEN[s.program].fetch_add(1, Ordering::Relaxed).is_multiple_of(17)
    {
        let mut marks = list.zones.marks();
        if marks.on && !marks.marks.is_empty() && let Some(stamps) = marks.stamps.as_mut() {
            record(&list.list, stamps, s, issue);
            return;
        }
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
    let first = stamps.count + slot * 2;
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
    let Some(stats) = q.heap.as_ref().filter(|_| n > 0) else { return };
    let tail = u64::from(stamps.count) * 16;
    // SAFETY: resolve only ended queries, after BOTH normal timestamp
    // regions. Aligned destinations in the same COPY_DEST readback.
    unsafe {
        list.ResolveQueryData(&stamps.heap, TIME, stamps.count, 2 * n, &stamps.back, tail);
        list.ResolveQueryData(stats, STATS, 0, n, &stamps.back, tail + TIME_BYTES);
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
}

impl Stats {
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

/// Called with the list's fence complete, under the normal sums lock.
pub(super) fn collect(stamps: &Stamps, totals: &mut [Stats; COUNT]) {
    for (k, &s) in stamps.irradiance.samples.iter().enumerate() {
        // SAFETY: the list completed both resolves into its mapped tail.
        // Each statistic starts at an 8-byte boundary. Read CSInvocations only.
        let (calls, start, end) = unsafe {
            let tail = stamps.at.add(stamps.count as usize * 2);
            let ptr = tail.add(EXTRA_TIMES as usize).cast::<Data>().add(k);
            ((*ptr).CSInvocations, *tail.add(2 * k), *tail.add(2 * k + 1))
        };
        totals[s.program].add(s, calls, start, end);
    }
}

pub(super) fn report(queue: usize, totals: &[Stats; COUNT], ms: impl Fn(u64) -> f64) {
    for (i, s) in totals.iter().enumerate() {
        let (hash, _, mode) = program(i);
        if s.active + s.zero + s.invalid == 0 {
            continue;
        }
        let (ticks, groups, a) = s.slowest.unwrap_or_default();
        tracing::info!(
            "irradiance {mode} sample queue={queue} compute {hash} active={} zero={} counted={} invalid={} \
             groups={} active_ms={:.5} zero_ms={:.5} slowest_groups={groups} slowest_ms={:.5} args={}+{}",
            s.active, s.zero, s.counted, s.invalid, s.groups, ms(s.ticks), ms(s.zero_ticks), ms(ticks), a.buffer, a.offset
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
            super::super::marked(&list, &zones, 42, None, "indirect test".into());
            let mut issued = 0;
            {
                let mut marks = zones.marks();
                let stamps = marks.stamps.as_mut().unwrap();
                for (k, (offset, count)) in [(0, None), (12, None), (0, Some(24)), (0, Some(28))].into_iter().enumerate() {
                    let sample = Sample { program: k % 2, offset, counted: count.is_some(), buffer: 5, direct: None };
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
            collect(marks.stamps.as_ref().unwrap(), &mut stats);
            assert_eq!((stats[INDIRECT.len()].groups, stats[INDIRECT.len()].invalid), (4 * 384, 0));
            for s in &stats[..2] {
                assert_eq!((s.active, s.zero, s.counted, s.groups, s.invalid), (1, 1, 1, 30, 0));
            }
        }
    }
}
