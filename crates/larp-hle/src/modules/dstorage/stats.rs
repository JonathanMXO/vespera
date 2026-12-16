//! Diagnostics builds, and any build run with `LARP_CARD_TIMES`: what the
//! storage requests are and where their time goes, printed with the GPU
//! side's report every five seconds (`larp_gpu::on_report`, or
//! `larp_gpu::on_timed_report` in a release build). Tests 44 and 45 had
//! cutscenes wait 0.5-6.3 s for what they need with no load refused for
//! room, and voices run dry, with nothing in the log of the reads. Requests by kind (zlib, BCPack by BC format,
//! both, plain) with their destination bytes, destination sizes, the
//! sources (file or memory), each request's time by phase (exclusive:
//! the phase a stretch is in when it ends is charged it alone), the waits
//! (in the queue before a worker takes the request; from the title's
//! Submit to the status entry it polls), the queue's depth, the staging
//! refusals and the decoded-result store's counts. Otherwise the same calls
//! return at once ([`enabled`]).

/// Where a worker's time goes while it runs a request.
#[derive(Clone, Copy)]
pub(super) enum Phase {
    /// Reading the source file (or a memory source into a buffer).
    Read,
    Inflate,
    /// BCPack.
    Unpack,
    /// Writing the destination: everything in `into_destination` outside
    /// the decode it runs (page arrays, views, a buffer's copy).
    Write,
    /// Looking up and reading the decoded-result store, and copying a
    /// decoded result for it.
    Store,
    /// A transient mip buffer's completion, including detiling and queuing.
    Land,
}

/// How a request was served.
#[derive(Clone, Copy)]
pub(super) enum Served {
    /// No decoding: read (or copied) into the destination.
    Plain,
    /// Inflated and/or unpacked.
    Decoded,
    /// Its decoded bytes came from the store.
    Stored,
    Failed,
}

pub(super) use on::*;

/// Whether the counts are kept: a diagnostics build, or `LARP_CARD_TIMES`
/// (as `larp_gpu`'s card times read it).
pub(super) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(feature = "diagnostics")
        || *ON.get_or_init(|| std::env::var("LARP_CARD_TIMES").is_ok_and(|v| !v.is_empty() && v != "0"))
}

mod on {
    use std::cell::Cell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    #[cfg(feature = "diagnostics")]
    use super::super::store;
    use super::super::{BCPACK, MEMORY_SOURCE, Request, ZLIB};
    use super::{Phase, Served};

    /// When a request or status entry was submitted (none kept when the
    /// counts are not: [`super::enabled`]).
    #[derive(Clone, Copy)]
    pub(crate) struct Stamp(pub(super) Option<Instant>);

    impl Stamp {
        pub(crate) fn now() -> Stamp {
            Stamp(super::enabled().then(Instant::now))
        }
    }

    /// A line of the report: at info with `LARP_CARD_TIMES` (the test
    /// sessions' logs), else at debug as in a diagnostics build.
    fn say(line: std::fmt::Arguments) {
        if cfg!(feature = "diagnostics") && std::env::var_os("LARP_CARD_TIMES").is_none() {
            tracing::debug!("{line}");
        } else {
            tracing::info!("{line}");
        }
    }

    const PHASES: usize = 6;
    /// Plain, decoded, stored (failed requests are counted, not timed).
    const SERVED: usize = 3;
    /// Kinds: plain, zlib, BCPack by BC format (2 + format), zlib then
    /// BCPack (18 + format).
    const KINDS: usize = 34;
    /// Destination sizes: up to 4 KiB, 16, 64, 256 KiB, 1, 4, 16 MiB, more.
    const SIZES: usize = 8;

    static REQUESTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BYTES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static BY_SIZE: [AtomicU64; SIZES] = [const { AtomicU64::new(0) }; SIZES];
    /// File and memory sources.
    static SOURCES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    static FAILED: AtomicU64 = AtomicU64::new(0);
    static SERVED_N: [AtomicU64; SERVED] = [const { AtomicU64::new(0) }; SERVED];
    static SERVED_BYTES: [AtomicU64; SERVED] = [const { AtomicU64::new(0) }; SERVED];
    static PHASE_NS: [[AtomicU64; PHASES]; SERVED] =
        [const { [const { AtomicU64::new(0) }; PHASES] }; SERVED];
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    static DEPTH: AtomicU64 = AtomicU64::new(0);
    /// Microseconds: each request's wait in the queue, each status entry's
    /// from its Submit.
    static QUEUE_US: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    // Keep the publication frame alongside the duration. Matching a gap
    // to an unrelated maximum from the same five-second window is misleading.
    static STATUS_US: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);

    thread_local! {
        /// The phase this worker is in and since when, and the nanoseconds
        /// charged to each phase of its request so far.
        static NOW: Cell<(Option<Phase>, Option<Instant>)> = const { Cell::new((None, None)) };
        static SPENT: Cell<[u64; PHASES]> = const { Cell::new([0; PHASES]) };
    }

    /// Charges the stretch since the last boundary to the phase it was in;
    /// `next` is the phase from now.
    fn boundary(next: Option<Phase>) -> Option<Phase> {
        let now = Instant::now();
        let (phase, since) = NOW.get();
        if let (Some(phase), Some(since)) = (phase, since) {
            let mut spent = SPENT.get();
            spent[phase as usize] += now.duration_since(since).as_nanos() as u64;
            SPENT.set(spent);
        }
        NOW.set((next, Some(now)));
        phase
    }

    /// Runs `f` in `phase`; a phase inside it takes its own stretch.
    pub(crate) fn timed<T>(phase: Phase, f: impl FnOnce() -> T) -> T {
        if !super::enabled() {
            return f();
        }
        let outer = boundary(Some(phase));
        let result = f();
        boundary(outer);
        result
    }

    /// A worker takes a request submitted at `queued`.
    pub(crate) fn started(queued: Stamp) {
        let Some(queued) = queued.0 else {
            return;
        };
        push(&QUEUE_US, queued.elapsed().as_micros());
        SINCE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Instant::now);
    }

    fn push(list: &Mutex<Vec<u32>>, us: u128) {
        list.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(us.min(u128::from(u32::MAX)) as u32);
    }

    /// A worker has run `request`.
    pub(crate) fn finished(request: &Request, served: Served) {
        if !super::enabled() {
            return;
        }
        boundary(None);
        let spent = SPENT.replace([0; PHASES]);
        let options = request.options;
        let bc = ((options & BCPACK) >> 1) as usize;
        let kind = match (options & ZLIB != 0, bc) {
            (false, 0) => 0,
            (true, 0) => 1,
            (false, bc) => 2 + bc,
            (true, bc) => 18 + bc,
        };
        let bytes = u64::from(request.destination_size);
        REQUESTS[kind].fetch_add(1, Relaxed);
        BYTES[kind].fetch_add(bytes, Relaxed);
        let size = (bytes.saturating_sub(1).max(1).ilog2().saturating_sub(10) as usize / 2).min(SIZES - 1);
        BY_SIZE[size].fetch_add(1, Relaxed);
        SOURCES[usize::from(options & MEMORY_SOURCE != 0)].fetch_add(1, Relaxed);
        let served = match served {
            Served::Plain => 0,
            Served::Decoded => 1,
            Served::Stored => 2,
            Served::Failed => {
                FAILED.fetch_add(1, Relaxed);
                return;
            }
        };
        SERVED_N[served].fetch_add(1, Relaxed);
        SERVED_BYTES[served].fetch_add(bytes, Relaxed);
        for (sum, ns) in PHASE_NS[served].iter().zip(spent) {
            sum.fetch_add(ns, Relaxed);
        }
    }

    pub(crate) fn status_written(submitted: Stamp) {
        if let Some(at) = submitted.0 {
            let us = at.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
            let frame = larp_gpu::frame::current();
            STATUS_US.lock().unwrap_or_else(|e| e.into_inner()).push((us, frame));
        }
    }

    /// Requests waiting for a worker after a submission.
    pub(crate) fn depth(waiting: usize) {
        if !super::enabled() {
            return;
        }
        DEPTH.fetch_max(waiting as u64, Relaxed);
    }

    /// A start waited for staging space.
    pub(crate) fn refused() {
        if !super::enabled() {
            return;
        }
        REFUSED.fetch_add(1, Relaxed);
    }

    fn take(a: &AtomicU64) -> u64 {
        a.swap(0, Relaxed)
    }

    fn mb(bytes: u64) -> f64 {
        bytes as f64 / 1e6
    }

    /// Median, 99th percentile and worst, in ms, and how many.
    fn spread(mut us: Vec<u32>) -> String {
        if us.is_empty() {
            return "none".into();
        }
        us.sort_unstable();
        let at = |q: f64| f64::from(us[((us.len() - 1) as f64 * q) as usize]) / 1e3;
        format!(
            "median {:.2} ms, 99% {:.1}, worst {:.1} ({})",
            at(0.5),
            at(0.99),
            at(1.0),
            us.len()
        )
    }

    static INDEPENDENT: AtomicU64 = AtomicU64::new(0);
    static SHARED: AtomicU64 = AtomicU64::new(0);

    /// A read found its file's original synchronous handle busy.
    pub(crate) fn overlap(independent: bool) {
        if super::enabled() {
            let counter = if independent { &INDEPENDENT } else { &SHARED };
            counter.fetch_add(1, Relaxed);
        }
    }

    /// The lines, every five seconds while requests run. An interval
    /// starts at the first request after an idle one, else at the last
    /// report.
    pub(crate) fn report() {
        let mut interval = SINCE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(since) = interval.take() else {
            return;
        };
        let requests: [u64; KINDS] = std::array::from_fn(|k| take(&REQUESTS[k]));
        if requests.iter().sum::<u64>() > 0 {
            *interval = Some(Instant::now());
        }
        drop(interval);
        let seconds = since.elapsed().as_secs_f64();
        let bytes: [u64; KINDS] = std::array::from_fn(|k| take(&BYTES[k]));
        let name = |k: usize| match k {
            0 => "plain".to_string(),
            1 => "zlib".to_string(),
            2..18 => format!("BC{}", k - 2),
            _ => format!("zlib+BC{}", k - 18),
        };
        let kinds: Vec<String> = (0..KINDS)
            .filter(|&k| requests[k] > 0)
            .map(|k| format!("{} {} ({:.1} MB)", name(k), requests[k], mb(bytes[k])))
            .collect();
        let sources = SOURCES.each_ref().map(take);
        say(format_args!(
            "dstorage requests, last {seconds:.1} s: {} ({:.1} MB of destination; file sources {}, memory {}), \
             failed {}; by kind: {}",
            requests.iter().sum::<u64>(),
            mb(bytes.iter().sum()),
            sources[0],
            sources[1],
            take(&FAILED),
            kinds.join(", ")
        ));
        let sizes = BY_SIZE.each_ref().map(take);
        say(format_args!(
            "dstorage destination sizes: to 4 KiB {}, 4-16 KiB {}, 16-64 KiB {}, 64-256 KiB {}, 256 KiB-1 MiB {}, \
             1-4 MiB {}, 4-16 MiB {}, over 16 MiB {}",
            sizes[0], sizes[1], sizes[2], sizes[3], sizes[4], sizes[5], sizes[6], sizes[7]
        ));
        let mut busy = 0;
        let served: Vec<String> = ["plain", "decoded", "from the store"]
            .iter()
            .enumerate()
            .map(|(s, what)| {
                let n = take(&SERVED_N[s]);
                let b = take(&SERVED_BYTES[s]);
                let ns = PHASE_NS[s].each_ref().map(take);
                busy += ns.iter().sum::<u64>();
                let per = |p: usize| ns[p] as f64 / 1e6 / n.max(1) as f64;
                format!(
                    "{what} {n} ({:.1} MB): read {:.2}, inflate {:.2}, unpack {:.2}, write {:.2}, store {:.2}, land {:.2} \
                     ({:.1} s in all)",
                    mb(b),
                    per(0),
                    per(1),
                    per(2),
                    per(3),
                    per(4),
                    per(5),
                    ns.iter().sum::<u64>() as f64 / 1e9
                )
            })
            .collect();
        say(format_args!(
            "dstorage time per request, ms by phase (workers busy on average {:.2}): {}",
            busy as f64 / 1e9 / seconds,
            served.join("; ")
        ));
        let (waiting, running) = super::super::depth_now();
        let queue = std::mem::take(&mut *QUEUE_US.lock().unwrap_or_else(|e| e.into_inner()));
        let statuses = std::mem::take(&mut *STATUS_US.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some(&(us, frame)) = statuses.iter().max_by_key(|s| s.0)
            && us >= 100_000
        {
            say(format_args!("dstorage slowest status: published at frame {frame}, {us} us since Submit"));
        }
        say(format_args!(
            "dstorage waits: in the queue {}; Submit to status entry {}; queue now {waiting} waiting, {running} \
             running, most waiting after a Submit {}; staging refusals {}",
            spread(queue),
            spread(statuses.into_iter().map(|s| s.0).collect()),
            take(&DEPTH),
            take(&REFUSED)
        ));
        let independent = take(&INDEPENDENT);
        let shared = take(&SHARED);
        if independent != 0 || shared != 0 {
            say(format_args!(
                "dstorage overlapping file reads: independent {independent}, original handle fallback {shared}"
            ));
        }
        #[cfg(feature = "diagnostics")]
        store::report();
    }
}

#[cfg(test)]
mod tests {
    use super::{Phase, Stamp, enabled, timed};

    /// Without `LARP_CARD_TIMES` (and in a release build) nothing is kept
    /// and a request's work runs as it is.
    #[test]
    fn without_card_times_nothing_is_kept_and_the_work_runs() {
        if cfg!(feature = "diagnostics") || std::env::var_os("LARP_CARD_TIMES").is_some() {
            return;
        }
        assert!(!enabled());
        assert!(Stamp::now().0.is_none());
        assert_eq!(timed(Phase::Read, || 41 + 1), 42);
        super::started(Stamp::now());
        super::status_written(Stamp::now());
        super::depth(3);
        super::refused();
    }
}
