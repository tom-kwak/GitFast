//! How often a shell's output reaches the app.
//!
//! A program that prints sends a `Wakeup` for every chunk it writes: a
//! busy one (an agent, a build) hundreds a second. Every message makes
//! iced build, lay out and draw the whole window again, so handing each
//! one over kept the window redrawing ~100 times a second, even with the
//! shell hidden (measured: 90 rebuilds/s and 22% CPU for a hidden shell).
//!
//! A `Wakeup` carries nothing but "the screen changed", so the ones that
//! come close together are merged: the first goes at once (typing echoes
//! without delay), later ones wait until [`Pace`]'s interval has passed
//! since it and then go as one. The shown shell is paced to the frame;
//! the others only need to say that they printed ([`HIDDEN`]). Every
//! other event (title, exit, clipboard, a reply to the program) goes at
//! once, after a waiting `Wakeup`, so the order holds.

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::futures::channel::mpsc::SendError;
use iced::futures::stream::BoxStream;
use iced::futures::{Sink, SinkExt, Stream, StreamExt};
use iced_term::{AlacrittyEvent, BackendCommand, Event, EventSource};

/// The shown shell: one frame.
pub const SHOWN: Duration = Duration::from_millis(16);
/// A shell not on screen: enough to mark it as having printed and to
/// notice a program starting in it.
pub const HIDDEN: Duration = Duration::from_millis(500);

/// The interval a shell's `Wakeup`s are merged over, shared with the
/// stream that merges them (so a shell shown or hidden changes it at once,
/// without restarting its subscription).
#[derive(Debug, Clone)]
pub struct Pace(Arc<AtomicU64>);

impl Default for Pace {
    fn default() -> Self {
        Self(Arc::new(AtomicU64::new(millis(SHOWN))))
    }
}

impl Pace {
    pub fn set(&self, interval: Duration) {
        self.0.store(millis(interval), Ordering::Relaxed);
    }

    pub fn get(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::Relaxed))
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The merging, apart from the waiting: what to pass on, and when.
#[derive(Debug, Default)]
struct Merge {
    /// When the last `Wakeup` was passed on.
    sent: Option<Instant>,
    /// A `Wakeup` came since then and waits for the interval.
    waiting: bool,
}

impl Merge {
    /// The events to pass on now for `event`.
    fn take(
        &mut self,
        event: AlacrittyEvent,
        now: Instant,
        interval: Duration,
    ) -> Vec<AlacrittyEvent> {
        if !matches!(event, AlacrittyEvent::Wakeup) {
            let mut out = self.flush(now);
            out.push(event);
            return out;
        }
        if self.waiting {
            return Vec::new();
        }
        if self
            .sent
            .is_some_and(|at| now.duration_since(at) < interval)
        {
            self.waiting = true;
            return Vec::new();
        }
        self.sent = Some(now);
        vec![AlacrittyEvent::Wakeup]
    }

    /// When the waiting `Wakeup` is due.
    fn due(&self, interval: Duration) -> Option<Instant> {
        self.waiting
            .then(|| self.sent.map(|at| at + interval))
            .flatten()
    }

    /// The waiting `Wakeup`, if any.
    fn flush(&mut self, now: Instant) -> Vec<AlacrittyEvent> {
        if std::mem::take(&mut self.waiting) {
            self.sent = Some(now);
            vec![AlacrittyEvent::Wakeup]
        } else {
            Vec::new()
        }
    }
}

/// A shell's events, paced: its subscription's identity is its terminal.
pub struct Paced {
    pub source: EventSource,
    pub pace: Pace,
}

impl Hash for Paced {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "gf-terminal-paced".hash(state);
        self.source.id().hash(state);
    }
}

/// The stream behind a [`Paced`] subscription; it ends with the terminal.
pub fn stream(paced: &Paced) -> BoxStream<'static, Event> {
    let pace = paced.pace.clone();
    let id = paced.source.id();
    let events = iced::futures::stream::unfold(paced.source.clone(), async |source| {
        source.recv().await.map(|event| (event, source))
    })
    .boxed();
    iced::stream::channel(64, async move |out| {
        let out = out.with(move |e| {
            std::future::ready(Ok::<_, SendError>(Event::BackendCall(
                id,
                BackendCommand::ProcessAlacrittyEvent(e),
            )))
        });
        run(events, &pace, out).await;
    })
    .boxed()
}

/// Passes `events` on to `out`, `Wakeup`s merged at `pace`, until either
/// ends.
async fn run(
    mut events: impl Stream<Item = AlacrittyEvent> + Unpin,
    pace: &Pace,
    mut out: impl Sink<AlacrittyEvent> + Unpin,
) {
    let mut merge = Merge::default();
    loop {
        let next = match merge.due(pace.get()) {
            // `next` is cancel-safe: an event is never lost to the timer.
            Some(due) => tokio::select! {
                e = events.next() => Some(e),
                () = tokio::time::sleep_until(due.into()) => None,
            },
            None => Some(events.next().await),
        };
        // Tokio's clock, so a test can stop it.
        let now = tokio::time::Instant::now().into_std();
        let ready = match next {
            Some(None) => return,
            Some(Some(e)) => merge.take(e, now, pace.get()),
            None => merge.flush(now),
        };
        for e in ready {
            if out.send(e).await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const I: Duration = Duration::from_millis(16);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn wakeups(events: &[AlacrittyEvent]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, AlacrittyEvent::Wakeup))
            .count()
    }

    #[test]
    fn the_first_wakeup_goes_at_once_and_a_burst_after_it_goes_as_one() {
        let t = Instant::now();
        let mut m = Merge::default();
        assert_eq!(wakeups(&m.take(AlacrittyEvent::Wakeup, t, I)), 1);
        for n in 1..10 {
            assert!(m.take(AlacrittyEvent::Wakeup, t + ms(n), I).is_empty());
        }
        assert_eq!(m.due(I), Some(t + I), "the rest waits one interval");
        assert_eq!(wakeups(&m.flush(t + I)), 1);
        assert_eq!(m.due(I), None);
        assert!(m.flush(t + I + ms(1)).is_empty(), "nothing is left waiting");
    }

    #[test]
    fn a_wakeup_after_a_quiet_interval_goes_at_once() {
        let t = Instant::now();
        let mut m = Merge::default();
        let _ = m.take(AlacrittyEvent::Wakeup, t, I);
        assert_eq!(wakeups(&m.take(AlacrittyEvent::Wakeup, t + I, I)), 1);
        assert_eq!(m.due(I), None);
    }

    #[test]
    fn other_events_go_at_once_after_a_waiting_wakeup() {
        let t = Instant::now();
        let mut m = Merge::default();
        let _ = m.take(AlacrittyEvent::Wakeup, t, I);
        let _ = m.take(AlacrittyEvent::Wakeup, t + ms(1), I);
        let out = m.take(AlacrittyEvent::Title("vim".into()), t + ms(2), I);
        assert!(matches!(
            out.as_slice(),
            [AlacrittyEvent::Wakeup, AlacrittyEvent::Title(title)] if title == "vim"
        ));
        assert_eq!(m.due(I), None);
        let out = m.take(AlacrittyEvent::Exit, t + ms(3), I);
        assert!(matches!(out.as_slice(), [AlacrittyEvent::Exit]));
    }

    #[test]
    fn a_hidden_shell_says_it_printed_twice_a_second_at_most() {
        let t = Instant::now();
        let mut m = Merge::default();
        let mut passed = 0;
        // A program printing every 2 ms for 2 seconds.
        for n in 0..1000 {
            let now = t + ms(2 * n);
            if m.due(HIDDEN).is_some_and(|due| due <= now) {
                passed += wakeups(&m.flush(now));
            }
            passed += wakeups(&m.take(AlacrittyEvent::Wakeup, now, HIDDEN));
        }
        assert!((4..=5).contains(&passed), "{passed} wakeups in 2 s");
    }

    #[test]
    fn pace_is_shared_between_clones() {
        let pace = Pace::default();
        assert_eq!(pace.get(), SHOWN);
        pace.clone().set(HIDDEN);
        assert_eq!(pace.get(), HIDDEN);
    }

    #[tokio::test(start_paused = true)]
    async fn the_stream_merges_a_burst_and_keeps_other_events() {
        use iced::futures::channel::mpsc;
        let (tx, rx) = mpsc::unbounded::<AlacrittyEvent>();
        let (out_tx, mut out) = mpsc::unbounded();
        let pace = Pace::default();
        let task = tokio::spawn({
            let pace = pace.clone();
            async move { run(rx, &pace, out_tx).await }
        });
        let received = |out: &mut mpsc::UnboundedReceiver<_>| {
            std::iter::from_fn(|| out.try_recv().ok()).collect::<Vec<_>>()
        };
        for _ in 0..50 {
            tx.unbounded_send(AlacrittyEvent::Wakeup).expect("send");
        }
        tokio::time::sleep(ms(1)).await;
        assert_eq!(wakeups(&received(&mut out)), 1, "the first goes at once");
        tokio::time::sleep(ms(20)).await;
        assert_eq!(wakeups(&received(&mut out)), 1, "the rest, one frame later");

        // Hidden: half a second of output says it printed twice (at its
        // start and half a second later).
        pace.set(HIDDEN);
        tokio::time::sleep(HIDDEN).await;
        for _ in 0..50 {
            tx.unbounded_send(AlacrittyEvent::Wakeup).expect("send");
            tokio::time::sleep(ms(10)).await;
        }
        tokio::time::sleep(ms(20)).await;
        assert_eq!(wakeups(&received(&mut out)), 2);
        // An exit takes a waiting wakeup along, before it.
        tx.unbounded_send(AlacrittyEvent::Wakeup).expect("send");
        tx.unbounded_send(AlacrittyEvent::Exit).expect("send");
        tokio::time::sleep(ms(1)).await;
        assert!(matches!(
            received(&mut out).as_slice(),
            [AlacrittyEvent::Wakeup, AlacrittyEvent::Exit]
        ));
        drop(tx);
        task.await.expect("ends with its channel");
    }
}
