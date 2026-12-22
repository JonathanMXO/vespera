//! A single sampled long wait or post-exit loan, followed only inside its largest chunk.
//! No pointers leave the process. Missed observations are not failures:
//! another sample may replace this one, and no producer waits to report.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::{Acquire, Release}};

static START: AtomicUsize = AtomicUsize::new(0);
// One active range only. When several waits end before the next report,
// keep the longest displaced observation too, without following its memory.
struct Watch {
    current: Option<Sample>,
    displaced: Option<Sample>,
}
static WATCH: Mutex<Watch> = Mutex::new(Watch { current: None, displaced: None });
// A filter only. Both events must match the active sample under WATCH.
static MIP: AtomicU64 = AtomicU64::new(0);
// Only a successful covering status of a full sampled read publishes
// a ticket. Confirm the generation again under WATCH after detiling.
static COVERED: AtomicUsize = AtomicUsize::new(0);

/// The admitted map the sample follows: its chunks, whether the followed
/// one is the GPU's, the title's estimate of it and the room under the
/// pool's budget before it, its latest refusal (`super::refusal_name`), and
/// the title's pause reasons seen at its refusals and at its admission
/// (`super::pausewatch`).
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Shape {
    pub end_frame: Option<u64>,
    pub virtuals: u8,
    pub physicals: u8,
    pub gpu: bool,
    pub estimate: u64,
    pub room: u64,
    pub refusal: u8,
    pub pause_refused: u8,
    pub pause_admitted: u8,
    pub loan_peak: Option<u64>,
    pub loan_granted_age: Option<u64>,
    pub loan_frames: u16,
    pub loan_outside_frames: u16,
    pub loan_protected_frames: u16,
    pub loan_short_resets: u16,
    pub loan_evicted: bool,
    pub handout_failed: bool,
}

#[derive(Default, Clone, Copy)]
struct Sample {
    start: usize,
    len: usize,
    frame: u64,
    waited: u32,
    shape: Shape,
    generation: usize,
    read: Option<u64>,
    first_read_bytes: usize,
    request: Option<(u64, u64)>,
    status: Option<(u64, bool)>,
    status_seq: Option<u64>,
    animation: Option<(u64, u8)>,
    animation_base: Option<(u64, u8)>,
    arguments: Option<(u64, u8)>,
    counter: Option<(u64, u8)>,
    handle: Option<u64>,
    loaded: Option<u64>,
    view: Option<u64>,
    // First eligible bind observed, distinct from descriptor preparation.
    bind: Option<(u64, u32, u32, u32, bool)>,
    made: Option<(u64, u32, u32, u32, bool)>,
    // First host SRV attempt, including dimensions outside the first-view
    // report and failures before a descriptor is installed.
    srv_attempt: Option<(u64, u32, &'static str)>,
    pixel: Option<(u64, u32, [u8; 16])>,
    // Latest global matrix selection and request seen at admission,
    // first completed read and first covering status, respectively.
    matrix: [Option<[u64; 2]>; 3],
    // Monotonic host observations, distinct from the log flush time.
    // Admission, first contained read, covering status and mip publication.
    observed_us: [Option<u64>; 4],
    dirty: bool,
}

fn matrix_marks() -> [u64; 2] {
    use crate::draw::animation;
    [animation::selection_tokens()[2], animation::pose_and_matrix_requests()[1]]
}

// Generation, admission token, read sequence, status sequence. Context
// only, never infer that the active sample belongs to a particular scene.
pub(super) fn context() -> Option<(usize, u64, Option<u64>, Option<u64>)> {
    let mut result = None;
    observe(|s| result = Some((s.generation, s.frame, s.request.map(|r| r.1), s.status_seq)));
    result
}

// A recorded table may name the mip after MIP stopped watching for
// creation and binding. Match the live sample, never the slot alone.
pub(crate) fn recorded_generation(handle: u64) -> Option<usize> {
    let mut generation = None;
    observe(|s| {
        if s.handle == Some(handle) { generation = Some(s.generation); }
    });
    generation
}

impl Sample {
    fn contains(&self, at: usize, len: usize) -> bool {
        len != 0 && at.checked_sub(self.start).is_some_and(|off|
            off < self.len && len <= self.len - off)
    }

    // Root CBVs can carry an address without a declared length. Record
    // only a base match then, never infer containment of the whole read.
    fn animation_input(&mut self, at: usize, len: usize, stage: u8, frame: u64) {
        if !self.contains(at, len.max(1)) {
            return;
        }
        let slot = if len == 0 { &mut self.animation_base } else { &mut self.animation };
        if slot.is_none() {
            *slot = Some((frame.saturating_sub(self.frame), stage));
            self.dirty = true;
        }
    }

    fn note(&mut self, at: usize, len: usize, handle: Option<u64>, frame: u64) {
        if !self.contains(at, len) { return; }
        let age = frame.saturating_sub(self.frame);
        match handle {
            None if self.read.is_none() => self.read = Some(age),
            Some(h) if self.handle.is_none() => {
                self.handle = Some(h);
                self.loaded = Some(age);
            }
            _ => return,
        }
        self.dirty = true;
    }

    fn visible(&mut self, handle: u64, frame: u64) {
        if self.handle == Some(handle) && self.view.is_none() {
            self.view = Some(frame.saturating_sub(self.frame));
            self.dirty = true;
        }
    }

    fn bound(&mut self, handle: u64, frame: u64, levels: impl FnOnce() -> (u32, u32, u32, bool)) {
        if self.handle == Some(handle) && self.bind.is_none() {
            let (first, base, held, ready) = levels();
            self.bind = Some((frame.saturating_sub(self.frame), first, base, held, ready));
            self.dirty = true;
        }
    }
}

// Called under the title lock, like release(). Publishing START last
// keeps incomplete samples invisible to readers.
pub(super) fn begin(start: usize, len: usize, waited: u32, shape: Shape) {
    if start == 0 || len == 0 || start.checked_add(len).is_none() { return; }
    if let Ok(mut guard) = WATCH.try_lock() {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        if let Some(old) = guard.current.take()
            && old.dirty && guard.displaced.as_ref().is_none_or(|s| old.waited > s.waited)
        {
            guard.displaced = Some(old);
        }
        guard.current = Some(Sample {
            generation: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            start, len, frame: crate::frame::current(), waited, shape, dirty: true,
            matrix: [Some(matrix_marks()), None, None],
            observed_us: [Some(crate::host::now_us()), None, None, None], ..Default::default()
        });
        MIP.store(0, Release);
        COVERED.store(0, Release);
        START.store(start, Release);
    }
}

pub(super) fn active() -> usize {
    START.load(Acquire)
}

pub(super) fn release(start: usize) {
    if start != 0 && active() == start { START.store(0, Release); }
}

fn observe(update: impl FnOnce(&mut Sample)) {
    if active() != 0 && let Ok(mut guard) = WATCH.try_lock()
        && let Some(s) = guard.current.as_mut() && s.start == active()
    {
        update(s);
    }
}

pub(crate) fn loading_ticket() -> usize {
    COVERED.load(Acquire)
}

impl Sample {
    fn covered(&self) -> bool {
        self.waited != 0 && self.len != 0 && self.first_read_bytes == self.len
            && matches!(self.status, Some((_, true)))
    }

    fn first_load(&mut self, ticket: usize, at: usize, len: usize, handle: u64, frame: u64) -> bool {
        if self.handle.is_some() || (ticket != 0 && self.generation != ticket) {
            return false;
        }
        self.note(at, len, Some(handle), frame);
        self.handle == Some(handle)
    }
}

// Keep the existing observation for loads without a covering status,
// but never attribute a pixel publication to those observations.
pub(crate) fn note_loaded(ticket: usize, at: usize, len: usize, handle: u64) -> Option<usize> {
    let mut generation = None;
    observe(|s| {
        if s.first_load(ticket, at, len, handle, crate::frame::current()) {
            s.observed_us[3] = Some(crate::host::now_us());
            MIP.store(handle, Release);
            if ticket != 0 && ticket == s.generation && s.covered() && s.start == active() {
                generation = Some(ticket);
            }
        }
    });
    generation
}

// The address of a placed mip texture is its opaque mip handle. A
// registry decision (visible) can precede a failed host SRV creation.
pub(crate) fn srv_attempt(view: &crate::descriptor::View, result: &'static str) {
    let crate::descriptor::View::Placed(false, _, desc) = view else { return };
    let handle = u64::from(desc[10]) | u64::from(desc[11]) << 32;
    if handle == 0 || handle != MIP.load(Acquire) { return }
    observe(|s| {
        if s.handle == Some(handle) && s.srv_attempt.is_none() {
            s.srv_attempt = Some((crate::frame::current().saturating_sub(s.frame), desc[1], result));
            s.dirty = true;
        }
    });
}

pub(crate) fn watched_view(view: &crate::descriptor::View) -> Option<(u64, u32)> {
    let crate::descriptor::View::Placed(false, _, desc) = view else { return None };
    let h = u64::from(desc[10]) | (u64::from(desc[11]) << 32);
    if !matches!(desc[1], 4 | 5 | 8 | 9 | 10)
        || !crate::mips::is_handle(h) || h != MIP.load(Acquire) || active() == 0
    {
        return None;
    }
    Some((h, crate::resource::first_mip(desc)))
}

pub(crate) fn made(handle: u64, requested: u32, words: [u32; 10], ready: bool) {
    if !matches!(words[1], 4 | 5 | 8 | 9 | 10) { return }
    observe(|s| {
        if s.handle == Some(handle) && s.made.is_none() {
            s.made = Some((crate::frame::current().saturating_sub(s.frame), requested, words[4], words[5], ready));
            if s.pixel.is_some() { MIP.store(0, Release); }
            s.dirty = true;
        }
    });
}

pub(crate) fn pixel(handle: u64, requested: u32, hash: &str) {
    let Some(prefix) = hash.get(..16) else { return };
    let Ok(program) = <[u8; 16]>::try_from(prefix.as_bytes()) else { return };
    observe(|s| {
        if s.handle == Some(handle) && s.pixel.is_none() {
            s.pixel = Some((crate::frame::current().saturating_sub(s.frame), requested, program));
            if s.made.is_some() { MIP.store(0, Release); }
            s.dirty = true;
        }
    });
}

pub(super) fn read(at: usize, len: usize, lane: u64, seq: u64) {
    observe(|s| {
        if s.read.is_none() && s.contains(at, len) {
            s.note(at, len, None, crate::frame::current());
            s.first_read_bytes = len;
            s.request = Some((lane, seq));
            s.matrix[1] = Some(matrix_marks());
            s.observed_us[1] = Some(crate::host::now_us());
        }
    });
}

pub(super) fn status(lane: u64, seq: u64, ok: bool) {
    observe(|s| {
        if s.status.is_none() && s.request.is_some_and(|(q, n)| q == lane && n < seq) {
            s.status = Some((crate::frame::current().saturating_sub(s.frame), ok));
            s.status_seq = Some(seq);
            s.matrix[2] = Some(matrix_marks());
            s.observed_us[2] = Some(crate::host::now_us());
            if s.covered() {
                COVERED.store(s.generation, Release);
            }
            s.dirty = true;
        }
    });
}

/// Direct buffer input only. A copy through intermediate memory is invisible.
pub(crate) fn animation(at: usize, len: usize, stage: u8) {
    observe(|s| s.animation_input(at, len, stage, crate::frame::current()));
}

// First dispatch record only (three u32s), independently of its optional
// count. Neither establishes that the GPU consumed a nonzero record.
pub(crate) fn indirect(args: usize, count: Option<usize>, stage: u8) {
    observe(|s| {
        let hit = (crate::frame::current().saturating_sub(s.frame), stage);
        if s.arguments.is_none() && s.contains(args, 12) {
            s.arguments = Some(hit);
            s.dirty = true;
        }
        if s.counter.is_none() && count.is_some_and(|at| s.contains(at, 4)) {
            s.counter = Some(hit);
            s.dirty = true;
        }
    });
}

pub(crate) fn visible(handle: u64) -> Option<usize> {
    // Descriptor visibility can precede both status publication and a
    // later animation bind. Release on map free, replacement or expiry.
    // Correlate the first view with admission while WATCH still
    // identifies that generation. Never publish a title address.
    let mut generation = None;
    observe(|s| {
        if s.view.is_none() && s.handle == Some(handle) {
            s.visible(handle, crate::frame::current());
            generation = Some(s.generation);
        }
    });
    generation
}

// Called only on the existing draw milestone. Keep the same sample,
// expiry and nonblocking observation. This is not proof of pixel coverage.
pub(crate) fn bound(handle: u64, levels: impl FnOnce() -> (u32, u32, u32, bool)) {
    if handle != 0 && handle == MIP.load(Acquire) {
        observe(|s| s.bound(handle, crate::frame::current(), levels));
    }
}

pub(super) fn report() {
    let (displaced, current) = {
        let Ok(mut guard) = WATCH.try_lock() else { return };
        let displaced = guard.displaced.take();
        let current = guard.current.as_mut().and_then(|s| {
            if crate::frame::current().saturating_sub(s.frame) > 600 { release(s.start); }
            std::mem::take(&mut s.dirty).then(|| *s)
        });
        (displaced, current)
    };
    if let Some(s) = displaced { emit(s, true); }
    if let Some(s) = current { emit(s, false); }
}

fn emit(sample: Sample, displaced: bool) {
    let shape = sample.shape;
    // The loan age is not the total retry age. Keep it out of wait histograms.
    if let Some(end_frame) = shape.end_frame {
        tracing::info!(frame = crate::frame::current(), end_frame, admitted = sample.frame,
            generation = sample.generation, displaced, estimate_kb = shape.estimate >> 10,
            chunk_bytes = sample.len, chunk_window = if shape.gpu { "gpu" } else { "cpu" },
            loan_granted_age = ?shape.loan_granted_age, lane = ?sample.request.map(|r| r.0),
            request_seq = ?sample.request.map(|(_, seq)| seq), status_seq = ?sample.status_seq,
            admit_read_status_mip_us = ?sample.observed_us, status_frames_ok = ?sample.status,
            animation_frames_stage = ?sample.animation, view_frames = ?sample.view,
            "cutscene: loan after observed end");
        return;
    }
    tracing::info!(admitted = sample.frame, generation = sample.generation, displaced,
        loan_outside_frames = shape.loan_outside_frames, loan_protected_frames = shape.loan_protected_frames,
        matrix_at_admit_read_status = ?sample.matrix, lane = ?sample.request.map(|r| r.0),
        admit_read_status_mip_us = ?sample.observed_us,
        mip_handle = ?sample.handle.filter(|&h| crate::mips::is_handle(h)),
        srv_attempt_frames_dimension_result = ?sample.srv_attempt,
        bind_frames_first_base_held_ready = ?sample.bind,
        "sampled admission context");
    tracing::info!(admitted = sample.frame, wait_frames = sample.waited,
        generation = sample.generation, displaced, loan_peak_refused = ?shape.loan_peak,
        loan_granted_age = ?shape.loan_granted_age, first_read_bytes = sample.first_read_bytes,
        loan_frames = shape.loan_frames, loan_short_resets = shape.loan_short_resets,
        loan_evicted = shape.loan_evicted, handout_failed = shape.handout_failed,
        request_seq = ?sample.request.map(|(_, seq)| seq), status_seq = ?sample.status_seq,
        status_frames_ok = ?sample.status, animation_frames_stage = ?sample.animation,
        animation_base_frames_stage = ?sample.animation_base,
        arguments_frames_stage = ?sample.arguments, counter_frames_stage = ?sample.counter,
        last_refusal = super::refusal_name(shape.refusal),
        chunks = %format_args!("{}+{}", shape.virtuals, shape.physicals),
        chunk_window = if shape.gpu { "gpu" } else { "cpu" },
        estimate_kb = shape.estimate >> 10, room_kb = shape.room >> 10,
        pause_refused = %format_args!("{:#04x}", shape.pause_refused),
        pause_admitted = %format_args!("{:#04x}", shape.pause_admitted),
        chunk_bytes = sample.len, read_frames = ?sample.read,
        loaded_frames = ?sample.loaded, view_frames = ?sample.view,
        srv_frames_requested_first_levels_ready = ?sample.made,
        pixel_frames_requested = ?sample.pixel.map(|(age, mip, _)| (age, mip)),
        pixel_program = ?sample.pixel.as_ref().and_then(|(_, _, p)| std::str::from_utf8(p).ok()),
        "late stream map: first observed events after admission, largest chunk");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_only_is_not_a_full_animation_read() {
        let mut s = Sample { start: 4096, len: 1024, frame: 100, ..Default::default() };
        s.animation_input(5120, 0, 0, 101);
        s.animation_input(5119, 2, 1, 102);
        assert!(!s.dirty);
        s.animation_input(5119, 0, 2, 103);
        assert_eq!((s.animation_base, s.animation), (Some((3, 2)), None));
        s.animation_input(4096, 0, 1, 104);
        s.animation_input(4096, 1024, 1, 105);
        assert_eq!((s.animation_base, s.animation), (Some((3, 2)), Some((5, 1))));
    }

    #[test]
    fn first_events_require_containment_and_the_same_generation() {
        let mut s = Sample { start: 4096, len: 1024, frame: 100, ..Default::default() };
        for (at, n) in [(4095, 2), (4096, 0), (5120, 1), (5119, 2), (4097, usize::MAX)] {
            s.note(at, n, None, 101);
            assert_eq!(s.read, None);
        }
        s.note(4096, 1024, None, 102);
        s.note(4096, 4, None, 103);
        s.note(5119, 1, Some(17), 104);
        s.note(4096, 16, Some(18), 105);
        s.visible(18, 106);
        assert_eq!(s.view, None);
        s.visible(17, 107);
        s.visible(17, 108);
        s.bound(18, 108, || unreachable!());
        assert_eq!(s.bind, None);
        s.bound(17, 109, || (2, 1, 3, false));
        s.bound(17, 110, || unreachable!());
        assert_eq!(s.bind, Some((9, 2, 1, 3, false)));
        assert_eq!((s.read, s.loaded, s.view), (Some(2), Some(4), Some(7)));
    }

    #[test]
    fn sampled_load_needs_a_complete_read_and_the_same_admission() {
        let mut s = Sample { start: 4096, len: 64, generation: 12, frame: 8, waited: 30, ..Default::default() };
        assert!(!s.covered());
        s.first_read_bytes = 64;
        s.status = Some((1, false));
        assert!(!s.covered());
        s.status = Some((2, true));
        assert!(s.covered());
        assert!(!(Sample { first_read_bytes: 63, ..s }).covered());
        assert!(!(Sample { waited: 0, ..s }).covered());
        assert!(!s.first_load(11, 4096, 64, 77, 9));
        assert!(!s.first_load(12, 4096, 0, 77, 9));
        assert!(!s.first_load(12, 4097, 64, 77, 9));
        assert!(s.first_load(12, 4096, 64, 77, 9));
        assert!(!s.first_load(12, 4096, 64, 77, 10));
        assert_eq!((s.handle, s.loaded), (Some(77), Some(1)));
    }

    #[test]
    fn a_recycled_range_cannot_inherit_a_view() {
        let shape = Shape { virtuals: 1, physicals: 1, gpu: true, estimate: 3 << 20, room: 1 << 20, refusal: 6, pause_refused: 2, pause_admitted: 0, ..Shape::default() };
        begin(4096, 4096, 468, shape);
        assert_eq!(WATCH.lock().unwrap().current.unwrap().shape, shape);
        read(4096, 4096, 2, 100);
        status(3, 101, true);
        assert_eq!(loading_ticket(), 0);
        status(2, 101, true);
        let ticket = loading_ticket();
        assert_ne!(ticket, 0);
        assert_eq!(note_loaded(ticket, 4096, 8, 17), Some(ticket));
        release(4096);
        visible(17);
        assert_eq!(WATCH.lock().unwrap().current.unwrap().view, None);
        begin(4096, 4096, 31, Shape::default());
        assert_eq!(loading_ticket(), 0);
        assert_eq!(note_loaded(ticket, 4096, 8, 17), None);
        visible(17);
        let current = WATCH.lock().unwrap().current.unwrap();
        assert_eq!((current.waited, current.handle, current.view), (31, None, None));
        release(4096);
    }
}
