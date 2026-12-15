//! A single sampled long wait, followed only inside its largest chunk.
//! No pointers leave the process. Missed observations are not failures:
//! another sample may replace this one, and no producer waits to report.
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::{Acquire, Release}};

static START: AtomicUsize = AtomicUsize::new(0);
static WATCH: Mutex<Option<Sample>> = Mutex::new(None);

/// The admitted map the sample follows: its chunks, whether the followed
/// one is the GPU's, the title's estimate of it and the room under the
/// pool's budget before it, its latest refusal (`super::refusal_name`), and
/// the title's pause reasons seen at its refusals and at its admission
/// (`super::pausewatch`).
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Shape {
    pub virtuals: u8,
    pub physicals: u8,
    pub gpu: bool,
    pub estimate: u64,
    pub room: u64,
    pub refusal: u8,
    pub pause_refused: u8,
    pub pause_admitted: u8,
}

#[derive(Default, Clone, Copy)]
struct Sample {
    start: usize,
    len: usize,
    frame: u64,
    waited: u32,
    shape: Shape,
    read: Option<u64>,
    handle: Option<u64>,
    loaded: Option<u64>,
    view: Option<u64>,
    dirty: bool,
}

impl Sample {
    fn contains(&self, at: usize, len: usize) -> bool {
        len != 0 && at.checked_sub(self.start).is_some_and(|off|
            off < self.len && len <= self.len - off)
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
}

// Called under the title lock, like release(). Publishing START last
// keeps incomplete samples invisible to readers.
pub(super) fn begin(start: usize, len: usize, waited: u32, shape: Shape) {
    if start == 0 || len == 0 || start.checked_add(len).is_none() { return; }
    if let Ok(mut guard) = WATCH.try_lock() {
        *guard = Some(Sample {
            start, len, frame: crate::frame::current(), waited, shape, dirty: true, ..Default::default()
        });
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
        && let Some(s) = guard.as_mut() && s.start == active()
    {
        update(s);
    }
}

pub(crate) fn note(at: usize, len: usize, handle: Option<u64>) {
    observe(|s| s.note(at, len, handle, crate::frame::current()));
}

pub(crate) fn visible(handle: u64) {
    observe(|s| {
        s.visible(handle, crate::frame::current());
        if s.view.is_some() { release(s.start); }
    });
}

pub(super) fn report() {
    let sample = {
        let Ok(mut guard) = WATCH.try_lock() else { return };
        let Some(s) = guard.as_mut() else { return };
        if crate::frame::current().saturating_sub(s.frame) > 600 { release(s.start); }
        if !s.dirty { return; }
        s.dirty = false;
        *s
    };
    let shape = sample.shape;
    tracing::info!(admitted = sample.frame, wait_frames = sample.waited,
        last_refusal = super::refusal_name(shape.refusal),
        chunks = %format_args!("{}+{}", shape.virtuals, shape.physicals),
        chunk_window = if shape.gpu { "gpu" } else { "cpu" },
        estimate_kb = shape.estimate >> 10, room_kb = shape.room >> 10,
        pause_refused = %format_args!("{:#04x}", shape.pause_refused),
        pause_admitted = %format_args!("{:#04x}", shape.pause_admitted),
        chunk_bytes = sample.len, read_frames = ?sample.read,
        loaded_frames = ?sample.loaded, view_frames = ?sample.view,
        "late stream map: first observed events after admission, largest chunk");
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!((s.read, s.loaded, s.view), (Some(2), Some(4), Some(7)));
    }

    #[test]
    fn a_recycled_range_cannot_inherit_a_view() {
        let shape = Shape { virtuals: 1, physicals: 1, gpu: true, estimate: 3 << 20, room: 1 << 20, refusal: 6, pause_refused: 2, pause_admitted: 0 };
        begin(4096, 4096, 468, shape);
        assert_eq!(WATCH.lock().unwrap().unwrap().shape, shape);
        note(4096, 8, Some(17));
        release(4096);
        visible(17);
        assert_eq!(WATCH.lock().unwrap().unwrap().view, None);
        begin(4096, 4096, 31, Shape::default());
        visible(17);
        let current = WATCH.lock().unwrap().unwrap();
        assert_eq!((current.waited, current.handle, current.view), (31, None, None));
        release(4096);
    }
}
