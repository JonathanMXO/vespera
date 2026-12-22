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
    pub(crate) struct Stamp(pub(super) Option<Instant>, u32, u32);

    // Per-submit context, not time spent by a specific read or queue.
    static LANDING: AtomicU64 = AtomicU64::new(0);

    impl Stamp {
        pub(crate) fn now() -> Stamp {
            if super::enabled() {
                Stamp(Some(Instant::now()), 0, LANDING.load(Relaxed) as u32)
            } else {
                Stamp(None, 0, 0)
            }
        }

        pub(crate) fn for_read(self, ahead: usize) -> Self {
            if self.0.is_none() { return self }
            Stamp(self.0, ahead.min(u32::MAX as usize) as u32, self.2)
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
    // One lock per worker start covers the sample and its interval anchor.
    static QUEUE_US: Mutex<(Option<Instant>, Vec<u32>)> = Mutex::new((None, Vec::new()));
    // Keep the publication frame alongside the duration. Matching a gap
    // to an unrelated maximum from the same five-second window is misleading.
    // A status published by finish() can identify the last read it waited
    // for. A status flushed by Submit itself has no such read.
    type Peak = (u32, u64, u64, Option<Tail>);
    #[derive(Default)]
    struct StatusWindow {
        durations: Vec<u32>,
        slowest: Option<Peak>,
        longest_land: Option<Peak>,
    }
    static STATUS_US: Mutex<StatusWindow> = Mutex::new(StatusWindow {
        durations: Vec::new(), slowest: None, longest_land: None,
    });

    #[derive(Clone, Copy, Default)]
    struct Tail {
        request_seq: u64,
        lane: u64,
        class: usize,
        read_age_us: u64,
        ahead: u32,
        landing: u32,
        start_frame: u64,
        finish_frame: u64,
        // Last phase boundary, before accounting and reacquiring the scheduler.
        finished_at: Option<Instant>,
        publish_gap_us: u64,
        queue_us: u32,
        bytes: u32,
        phases_us: [u32; PHASES],
        same_submit: bool,
    }


    thread_local! {
        /// The phase this worker is in and since when, and the nanoseconds
        /// charged to each phase of its request so far.
        static NOW: Cell<(Option<Phase>, Option<Instant>)> = const { Cell::new((None, None)) };
        static RETIRING: Cell<Tail> = Cell::new(Tail::default());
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
        let landing = matches!(phase, Phase::Land);
        if landing { LANDING.fetch_add(1, Relaxed); }
        let outer = boundary(Some(phase));
        let result = f();
        boundary(outer);
        if landing { LANDING.fetch_sub(1, Relaxed); }
        result
    }

    /// A worker takes a request submitted at `queued`.
    pub(crate) fn started(queued: Stamp) {
        let Some(queued) = queued.0 else {
            return;
        };
        let us = queued.elapsed().as_micros();
        RETIRING.set(Tail {
            start_frame: larp_gpu::frame::current(),
            queue_us: us.min(u128::from(u32::MAX)) as u32,
            ..Tail::default()
        });
        let mut queue = QUEUE_US.lock().unwrap_or_else(|e| e.into_inner());
        queue.0.get_or_insert_with(Instant::now);
        queue.1.push(us.min(u128::from(u32::MAX)) as u32);
    }

    /// A worker has run `request`.
    pub(crate) fn finished(request: &Request, served: Served) {
        if !super::enabled() {
            return;
        }
        boundary(None);
        let spent = SPENT.replace([0; PHASES]);
        RETIRING.set(Tail {
            finish_frame: larp_gpu::frame::current(),
            finished_at: NOW.get().1,
            bytes: request.destination_size,
            phases_us: spent.map(|ns| (ns / 1_000).min(u64::from(u32::MAX)) as u32),
            ..RETIRING.get()
        });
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

    #[cfg(test)]
    pub(crate) fn status_written(submitted: Stamp) {
        published(submitted, 0, None);
    }

    pub(crate) fn published(submitted: Stamp, status_seq: u64, retiring: Option<(u64, Stamp, u64, usize)>) {
        if let Some(at) = submitted.0 {
            let published = Instant::now();
            let us = published.saturating_duration_since(at).as_micros().min(u128::from(u32::MAX)) as u32;
            let frame = larp_gpu::frame::current();
            let tail = retiring.and_then(|(request_seq, stamp, lane, class)| stamp.0.map(|start| {
                let mut t = RETIRING.get();
                t.request_seq = request_seq;
                t.lane = lane;
                t.class = class;
                t.ahead = stamp.1;
                t.landing = stamp.2;
                t.read_age_us = published.saturating_duration_since(start).as_micros() as u64;
                t.same_submit = start == at;
                if let Some(end) = t.finished_at.take() {
                    t.publish_gap_us = published.saturating_duration_since(end).as_micros() as u64;
                }
                t
            }));
            let mut window = STATUS_US.lock().unwrap_or_else(|e| e.into_inner());
            window.durations.push(us);
            let peak = (us, frame, status_seq, tail);
            if window.slowest.is_none_or(|p| us >= p.0) {
                window.slowest = Some(peak);
            }
            let land = |t: Tail| t.phases_us[Phase::Land as usize];
            if let Some(t) = tail && land(t) >= 100_000
                && window.longest_land.and_then(|p| p.3).is_none_or(|old| land(t) > land(old))
            {
                window.longest_land = Some(peak);
            }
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

    // The title polls entry zero. Follow one consecutive series per
    // polling thread, keyed by the global status sequence, never an address.
    #[derive(Default)]
    pub(crate) struct Polls {
        ticket: AtomicU64,
        lane: AtomicU64,
    }

    #[derive(Clone, Copy)]
    struct Series {
        ticket: u64,
        frame: u64,
        start: Instant,
        last_us: u64,
        pending: u32,
    }
    thread_local! {
        static SERIES: Cell<Option<Series>> = const { Cell::new(None) };
    }

    impl Polls {
        pub(crate) fn reset(&self) {
            self.ticket.store(0, std::sync::atomic::Ordering::Release);
        }

        pub(crate) fn submitted(&self, lane: u64, seq: u64) {
            self.lane.store(lane, std::sync::atomic::Ordering::Release);
            self.ticket.store(seq.wrapping_add(1), std::sync::atomic::Ordering::Release);
        }

        // A cancelled status will never publish. Another lane may already
        // have submitted a newer use of this entry.
        pub(crate) fn cancelled(&self, seq: u64) {
            use std::sync::atomic::Ordering::AcqRel;
            let _ = self.ticket.compare_exchange(seq.wrapping_add(1), 0, AcqRel, Relaxed);
        }

        pub(crate) fn observe(&self, entry: &std::sync::atomic::AtomicI32) -> i32 {
            use std::sync::atomic::Ordering::Acquire;
            let ticket = self.ticket.load(Acquire);
            let result = entry.load(Acquire);
            let lane = self.lane.load(Acquire);
            let prior = SERIES.take().filter(|s| s.ticket == ticket);
            if ticket == 0 || ticket != self.ticket.load(Acquire) { return result }
            if result == super::super::E_PENDING {
                let mut s = prior.unwrap_or_else(|| Series {
                    ticket, frame: larp_gpu::frame::current(), start: Instant::now(), last_us: 0, pending: 0,
                });
                if s.pending != 0 { s.last_us = s.start.elapsed().as_micros() as u64; }
                s.pending = s.pending.saturating_add(1);
                SERIES.set(Some(s));
            } else if let Some(s) = prior {
                // A long pause between polls can outlast the actual wait.
                // Never block a title thread for a sample.
                let us = s.start.elapsed().as_micros() as u64;
                if us >= 20_000 && let Ok(mut p) = FULL.try_lock()
                    && p.poll.is_none_or(|old| us > old.0)
                {
                    p.poll = Some((us, larp_gpu::frame::current(), lane, s, result == super::super::S_OK));
                }
            }
            result
        }
    }

    // Enqueue pressure precedes Submit, so worker queue_us cannot
    // measure it. Only full queues start a timer. No per-request log.
    pub(crate) struct Producer {
        lane: u64,
        status: bool,
        occupancy: [usize; 4],
        start: Instant,
        frame: u64,
        pub(crate) waits: u32,
        pub(crate) forced: bool,
    }

    #[derive(Default)]
    struct Pressure {
        completed: u64,
        waited: u64,
        forced: u64,
        closed: u64,
        peak: Option<(u64, u64, Producer, bool)>,
        poll: Option<(u64, u64, u64, Series, bool)>,
    }

    static FULL: Mutex<Pressure> = Mutex::new(Pressure {
        completed: 0, waited: 0, forced: 0, closed: 0, peak: None, poll: None,
    });
    static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);

    impl Producer {
        pub(crate) fn new(lane: u64, status: bool, occupancy: [usize; 4]) -> Self {
            IN_FLIGHT.fetch_add(1, Relaxed);
            Self { lane, status, occupancy, start: Instant::now(), frame: larp_gpu::frame::current(),
                waits: 0, forced: false }
        }

        // Only after dropping the scheduler lock. Time includes rechecks
        // and any automatic submission, not the first lock acquisition.
        pub(crate) fn finish(self, closed: bool) {
            let us = self.start.elapsed().as_micros() as u64;
            let end = larp_gpu::frame::current();
            let mut p = FULL.lock().unwrap_or_else(|e| e.into_inner());
            IN_FLIGHT.fetch_sub(1, Relaxed);
            p.completed += 1;
            p.waited += u64::from(self.waits != 0);
            p.forced += u64::from(self.forced);
            p.closed += u64::from(closed);
            if p.peak.as_ref().is_none_or(|peak| us >= peak.0) {
                p.peak = Some((us, end, self, closed));
            }
        }
    }

    fn report_pressure() {
        let mut guard = FULL.lock().unwrap_or_else(|e| e.into_inner());
        let p = std::mem::take(&mut *guard);
        let live = IN_FLIGHT.load(Relaxed);
        drop(guard);
        if let Some((poll_us, frame, lane, s, ok)) = p.poll {
            say(format_args!("dstorage poll peak: frame={frame} start_frame={} lane={lane} status_seq={} pending_polls={} last_pending_us={} poll_us={poll_us} ok={ok}",
                s.frame, s.ticket - 1, s.pending, s.last_us));
        }
        if p.completed == 0 && live == 0 { return }
        say(format_args!("dstorage producer: completed={} waited={} forced={} closed={} in_flight={live}",
            p.completed, p.waited, p.forced, p.closed));
        if let Some((us, frame, peak, closed)) = p.peak {
            say(format_args!("dstorage producer peak: frame={frame} start_frame={} lane={} enqueue_us={us} status_entry={} occupancy={:?} waits={} forced={} closed={closed}",
                peak.frame, peak.lane, peak.status, peak.occupancy, peak.waits, peak.forced));
        }
    }

    /// The lines, every five seconds while requests run. An interval
    /// starts at the first request after an idle one, else at the last
    /// report.
    pub(crate) fn report() {
        report_pressure();
        let mut interval = QUEUE_US.lock().unwrap_or_else(|e| e.into_inner());
        let Some(since) = interval.0.take() else { return };
        let queue = std::mem::take(&mut interval.1);
        let requests: [u64; KINDS] = std::array::from_fn(|k| take(&REQUESTS[k]));
        if !queue.is_empty() || requests.iter().sum::<u64>() > 0 {
            interval.0 = Some(Instant::now());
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
        let statuses = std::mem::take(&mut *STATUS_US.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some((us, frame, status_seq, tail)) = statuses.slowest && us >= 100_000 {
            say(format_args!("dstorage slowest status: published at frame {frame}, {us} us since Submit"));
            if let Some(tail) = tail {
                say(format_args!("dstorage retiring read: frame={frame} status_us={us} same_submit_stamp={} bytes={} queue_us={} phases_us={:?} (read inflate unpack write store land) request_seq={} status_seq={status_seq} start_frame={} finish_frame={} publish_gap_us={} lane={} class={} read_age_us={} ahead={} landing={}",
                    tail.same_submit, tail.bytes, tail.queue_us, tail.phases_us, tail.request_seq,
                    tail.start_frame, tail.finish_frame, tail.publish_gap_us, tail.lane, tail.class, tail.read_age_us, tail.ahead, tail.landing));
            }
        }
        if let Some((us, frame, status_seq, Some(t))) = statuses.longest_land
            && !statuses.slowest.is_some_and(|p| p.2 == status_seq && p.0 >= 100_000)
        {
            say(format_args!("dstorage retiring land peak: frame={frame} status_us={us} request_seq={} status_seq={status_seq} same_submit_stamp={} bytes={} queue_us={} land_us={} start_frame={} finish_frame={} publish_gap_us={} lane={} class={} read_age_us={} ahead={} landing={}",
                t.request_seq, t.same_submit, t.bytes, t.queue_us, t.phases_us[Phase::Land as usize],
                t.start_frame, t.finish_frame, t.publish_gap_us, t.lane, t.class, t.read_age_us, t.ahead, t.landing));
        }
        say(format_args!(
            "dstorage waits: in the queue {}; Submit to status entry {}; queue now {waiting} waiting, {running} \
             running, most waiting after a Submit {}; staging refusals {}",
            spread(queue),
            spread(statuses.durations),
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
