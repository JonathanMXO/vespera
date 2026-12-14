//! The submit path's zones in the profiler (builds that are its client,
//! `larp_tracy::ON`): the title's queue calls and
//! present, the frame event wait, the layer's places around a submission
//! ([`enter`]), the stages of a submission one after another inside it
//! ([`submission`], [`to`]), and the waits and host calls inside those
//! ([`within`], [`host`]).
//!
//! A place entered is a zone until its guard goes; a stage is a zone from
//! its [`to`] until the next one or the end of the place it is in. A place
//! entered inside a stage is a zone inside the stage's, its own stages end
//! with it, and the stage goes on after it: zones end in the order they
//! began.
//! A reader of the trace finds the frames by "the title's present".

use std::cell::RefCell;
use larp_tracy::Zone;

/// A place or stage that has a zone.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Place {
    // `Host::submit`, stage by stage.
    /// Waiting for the submission lock.
    Lock,
    /// `plan_card_order`.
    Plan,
    /// `late_blocked` and the settle or wait it asks for.
    Blocked,
    /// The sweep, with the settle made for it.
    Sweep,
    /// `make_waiting`, `shadow::preparing`.
    Begin,
    /// The one write-watch asking, its rechecks and the settles they ask for.
    AskOnce,
    /// `run_deferred` of each list (with its planned fills' wait).
    Steps,
    /// `prelude` of each list.
    Preludes,
    /// `Batch::flush`.
    Flush,
    /// `ask_once_end`, `take_snapshots`, the settle for card results.
    Snapshots,
    PiecesSend,
    TextureSend,
    SmallSend,
    CardBefore,
    /// The host's `ExecuteCommandLists` of the lists, its `Signal`, the
    /// card clock's signal.
    Execute,
    /// After the send: the ranges the flight declares, until the return.
    After,
    /// A submission that is waited for: from its execute to the return.
    Sync,
    // Outside `Host::submit`.
    /// The title's `ExecuteCommandLists`, outside what is below.
    Queue,
    /// `execute_late` around its submission: joining the line of flights.
    Join,
    /// `execute_late` after the join: the settle or wait it asks for
    /// (fewer than 256 lists in the air; bottom-of-pipe writes).
    Most,
    /// `land`: landed flights' lists reset and kept.
    Land,
    /// `queue::release_held`, outside the submissions it makes.
    Release,
    /// The title's present, outside the above.
    Present,
    /// The title's queue `Signal`.
    Signal,
    /// The title's queue `Wait`.
    Wait,
    /// The frame event wait (`frame::wait`, sleeping to the tick).
    FrameWait,
}

/// A wait or host call inside a place ([`within`]).
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// Waiting for flights to land, or for the card.
    Landings,
    /// Waiting for the submission lock outside a submission.
    Lock,
    /// A host call of the layer's own: list resets and closes,
    /// `ExecuteCommandLists`, `UpdateTileMappings`, signals.
    Host,
}

thread_local! {
    /// The zone of the stage this thread is in.
    static STAGE: RefCell<Option<Zone>> = const { RefCell::new(None) };
}

fn of(place: Place) -> Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match place {
        Place::Lock => at!("submit: the submission lock"),
        Place::Plan => at!("submit: plan_card_order"),
        Place::Blocked => at!("submit: late_blocked"),
        Place::Sweep => at!("submit: sweep"),
        Place::Begin => at!("submit: make_waiting"),
        Place::AskOnce => at!("submit: the write-watch asking"),
        Place::Steps => at!("submit: steps (copies, refreshes, fills)"),
        Place::Preludes => at!("submit: preludes"),
        Place::Flush => at!("submit: flushes"),
        Place::Snapshots => at!("submit: snapshots"),
        Place::PiecesSend => at!("submit: pieces_send"),
        Place::TextureSend => at!("submit: texture_send"),
        Place::SmallSend => at!("submit: small_send"),
        Place::CardBefore => at!("submit: card_before"),
        Place::Execute => at!("submit: execute and signal"),
        Place::After => at!("submit: after the send"),
        Place::Sync => at!("submit: waited-for submission"),
        Place::Queue => at!("the title's ExecuteCommandLists"),
        Place::Join => at!("execute_late: join the line"),
        Place::Most => at!("execute_late: the wait under 256 lists"),
        Place::Land => at!("land: lists reset"),
        Place::Release => at!("release_held"),
        Place::Present => at!("the title's present"),
        Place::Signal => at!("the title's queue Signal"),
        Place::Wait => at!("the title's queue Wait"),
        Place::FrameWait => at!("frame event wait"),
    })
}

// Under CARD_TIMES, report long CPU spans independently of Tracy. Split
// an outer span around a nested submit so it cannot be charged twice.
#[derive(Clone, Copy)]
struct Span {
    place: Place,
    start: u64,
    /// This thread's [`Waits`] when the span began.
    waits: Waits,
}

/// Microseconds this thread spent, so far, in waits and makings that a
/// long span shows apart from the rest of it: the line of flights
/// (`crate::host` `relay_wait`), a card fence, a pipeline made here or
/// waited for. In Test 40, 745 of 758 long `Most` spans and 192 of 195
/// `Blocked` ones were a line wait of the same frame, almost all their
/// time.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Waits([u64; 3]);

#[derive(Clone, Copy)]
pub(crate) enum Wait {
    Line = 0,
    Card = 1,
    Pipeline = 2,
}

impl Waits {
    fn since(self, then: Waits) -> Waits {
        Waits(std::array::from_fn(|i| self.0[i].wrapping_sub(then.0[i])))
    }
}

thread_local! {
    static ACTIVE: std::cell::Cell<Option<Span>> = const { std::cell::Cell::new(None) };
    static WAITED: std::cell::Cell<Waits> = const { std::cell::Cell::new(Waits([0; 3])) };
}

/// `us` of `wait` on this thread (under `LARP_CARD_TIMES` only, so a span
/// still running is told it).
pub(crate) fn waited(wait: Wait, us: u64) {
    WAITED.with(|w| {
        let mut all = w.get();
        all.0[wait as usize] = all.0[wait as usize].wrapping_add(us);
        w.set(all);
    });
}

impl Span {
    /// A long span's time, and of it the waits since it began (none
    /// longer than the span: a wait begun before it counts in it whole).
    fn slow(self, end: u64, waits: Waits) -> Option<(u64, Waits)> {
        let us = end.saturating_sub(self.start);
        let waits = Waits(waits.since(self.waits).0.map(|w| w.min(us)));
        (us >= 16_000 && !matches!(self.place, Place::FrameWait)).then_some((us, waits))
    }
}

fn switch(next: Option<Place>) -> Option<Place> {
    let now = crate::host::now_us();
    let waits = WAITED.with(|w| w.get());
    let last = ACTIVE.with(|active| active.replace(next.map(|place| Span { place, start: now, waits })))?;
    if let Some((us, Waits([line_wait_us, card_wait_us, pipeline_us]))) = last.slow(now, waits) {
        let rest_us = us.saturating_sub(line_wait_us + card_wait_us + pipeline_us);
        tracing::info!(frame = crate::frame::current(), thread = crate::host::thread_id(),
            stage = ?last.place, us, line_wait_us, card_wait_us, pipeline_us, rest_us,
            "long CPU span on submit path");
    }
    Some(last.place)
}

#[test]
fn long_submit_spans_exclude_frame_pacing_and_short_calls() {
    let none = Waits::default();
    let s = Span { place: Place::TextureSend, start: 2_000, waits: none };
    assert_eq!(s.slow(1_000, none), None);
    assert_eq!(s.slow(17_999, none), None);
    assert_eq!(s.slow(18_000, none), Some((16_000, none)));
    assert_eq!(Span { place: Place::FrameWait, ..s }.slow(500_000, none), None);
}

#[test]
fn long_submit_spans_count_only_the_waits_since_they_began() {
    let before = Waits([5_000, 7, u64::MAX - 10]);
    let s = Span { place: Place::Most, start: 1_000, waits: before };
    // A line wait of 46.7 ms in a span of 46.8 ms, and a counter that wrapped.
    let after = Waits([5_000 + 46_700, 7, 20]);
    assert_eq!(s.slow(47_800, after), Some((46_800, Waits([46_700, 0, 31]))));
    // A wait begun before the span counts no more than the span.
    assert_eq!(s.slow(17_000, Waits([5_000 + 90_000, 7, u64::MAX - 10])), Some((16_000, Waits([16_000, 0, 0]))));
    // Each thread its own count.
    waited(Wait::Card, 3);
    let other = std::thread::spawn(|| WAITED.with(|w| w.get())).join().unwrap();
    assert_eq!(other, Waits::default());
    assert_eq!(WAITED.with(|w| w.get()).0[Wait::Card as usize], 3);
}

/// A place's zone and the stage it interrupts, until the guard goes.
#[must_use]
pub(crate) struct Opened {
    resume: Option<Place>,
    zone: Option<Zone>,
    outer: Option<Zone>,
}

/// In `place` until the guard goes.
pub(crate) fn enter(place: Place) -> Opened {
    let resume = if crate::cardzones::times() { switch(Some(place)) } else { None };
    if !larp_tracy::ON {
        return Opened { resume, zone: None, outer: None };
    }
    let zone = of(place);
    let outer = STAGE.with(|s| s.take());
    Opened { resume, zone: Some(zone), outer }
}

/// `Host::submit` until the guard goes: its first stage is the lock.
pub(crate) fn submission() -> Opened {
    let resume = if crate::cardzones::times() { switch(Some(Place::Lock)) } else { None };
    if !larp_tracy::ON {
        return Opened { resume, zone: None, outer: None };
    }
    let zone = larp_tracy::zone!("submission");
    let outer = STAGE.with(|s| s.replace(Some(of(Place::Lock))));
    Opened { resume, zone: Some(zone), outer }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if crate::cardzones::times() {
            switch(self.resume);
        }
        if !larp_tracy::ON {
            return;
        }
        // Its last stage, then itself, then the stage it interrupted
        // goes on: zones end in the order they began.
        drop(STAGE.with(|s| s.take()));
        drop(self.zone.take());
        let outer = self.outer.take();
        STAGE.with(|s| *s.borrow_mut() = outer);
    }
}

/// The next stage of a submission (or the next part of a place).
pub(crate) fn to(place: Place) {
    if crate::cardzones::times() {
        switch(Some(place));
    }
    if !larp_tracy::ON {
        return;
    }
    drop(STAGE.with(|s| s.take()));
    let next = of(place);
    STAGE.with(|s| *s.borrow_mut() = Some(next));
}

/// A wait or host call, a zone until it goes.
pub(crate) fn within(kind: Kind) -> Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match kind {
        Kind::Landings => at!("wait: landings or the card"),
        Kind::Lock => at!("wait: the submission lock"),
        Kind::Host => at!("host call"),
    })
}

/// `f`, a host call of the layer's own ([`Kind::Host`]).
pub(crate) fn host<R>(f: impl FnOnce() -> R) -> R {
    let _host = within(Kind::Host);
    f()
}
