//! A single sampled long wait, followed only inside its largest chunk.
//! No pointers leave the process. Missed observations are not failures:
//! another sample may replace this one, and no producer waits to report.
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::{Acquire, Release}};

static START: AtomicUsize = AtomicUsize::new(0);
static WATCH: Mutex<Option<Sample>> = Mutex::new(None);

#[derive(Default, Clone, Copy)]
struct Sample {
    start: usize,
    len: usize,
    frame: u64,
    waited: u32,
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
pub(super) fn begin(start: usize, len: usize, waited: u32) {
    if start == 0 || len == 0 || start.checked_add(len).is_none() { return; }
    if let Ok(mut guard) = WATCH.try_lock() {
        *guard = Some(Sample {
            start, len, frame: crate::frame::current(), waited, dirty: true, ..Default::default()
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
    tracing::info!(admitted = sample.frame, wait_frames = sample.waited,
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
        begin(4096, 4096, 468);
        note(4096, 8, Some(17));
        release(4096);
        visible(17);
        assert_eq!(WATCH.lock().unwrap().unwrap().view, None);
        begin(4096, 4096, 31);
        visible(17);
        let current = WATCH.lock().unwrap().unwrap();
        assert_eq!((current.waited, current.handle, current.view), (31, None, None));
        release(4096);
    }
}
