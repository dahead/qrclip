//! Figures that let the operator of a public server notice misuse. They
//! describe the load only: no session IDs, device IDs, addresses or contents.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::admission::{Admission, Refusal};
use crate::queue::QueueMemory;
use crate::relay::Relay;
use crate::traffic::Volume;

const SECONDS_PER_MINUTE: u64 = 60;

/// How often the figures are printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatsInterval {
    minutes: u64,
}

impl StatsInterval {
    /// An interval of nothing would print without pause.
    pub fn minutes(minutes: u64) -> Option<Self> {
        (minutes > 0).then_some(Self { minutes })
    }

    fn duration(self) -> Duration {
        Duration::from_secs(self.minutes.saturating_mul(SECONDS_PER_MINUTE))
    }
}

/// What happened since the figures were last printed.
#[derive(Default)]
pub struct Counters {
    admitted: AtomicU64,
    /// In the order of the refusals' own list.
    refused: [AtomicU64; Refusal::ALL.len()],
    refused_sockets: AtomicU64,
    relayed_bytes: AtomicU64,
    over_budget: AtomicU64,
    cut_off: AtomicU64,
    endless_messages: AtomicU64,
}

impl Counters {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn admitted(&self) {
        self.admitted.fetch_add(1, Ordering::Relaxed);
    }

    pub fn refused(&self, refusal: Refusal) {
        let slots = Refusal::ALL.iter().zip(&self.refused);
        for (_, count) in slots.filter(|(kind, _)| **kind == refusal) {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A socket was closed at once because its network holds too many.
    pub fn refused_socket(&self) {
        self.refused_sockets.fetch_add(1, Ordering::Relaxed);
    }

    pub fn relayed(&self, volume: Volume) {
        self.relayed_bytes
            .fetch_add(volume.as_bytes(), Ordering::Relaxed);
    }

    /// A frame was not relayed because its network's data budget was used up.
    pub fn dropped_over_budget(&self) {
        self.over_budget.fetch_add(1, Ordering::Relaxed);
    }

    /// A connection was ended because it kept sending during a hold-off.
    pub fn cut_off(&self) {
        self.cut_off.fetch_add(1, Ordering::Relaxed);
    }

    /// A connection was ended because its message took up more than any
    /// message can.
    pub fn endless_message(&self) {
        self.endless_messages.fetch_add(1, Ordering::Relaxed);
    }

    fn take(&self) -> Period {
        let take = |count: &AtomicU64| count.swap(0, Ordering::Relaxed);
        Period {
            admitted: take(&self.admitted),
            refused: Refusal::ALL
                .iter()
                .zip(&self.refused)
                .map(|(refusal, count)| (*refusal, take(count)))
                .collect(),
            refused_sockets: take(&self.refused_sockets),
            relayed: Volume::bytes(take(&self.relayed_bytes)),
            over_budget: take(&self.over_budget),
            cut_off: take(&self.cut_off),
            endless_messages: take(&self.endless_messages),
        }
    }
}

struct Period {
    admitted: u64,
    refused: Vec<(Refusal, u64)>,
    refused_sockets: u64,
    relayed: Volume,
    over_budget: u64,
    cut_off: u64,
    endless_messages: u64,
}

impl fmt::Display for Period {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} admitted, refused", self.admitted)?;
        for (refusal, count) in &self.refused {
            write!(f, " {count} {}", refusal.cause())?;
        }
        write!(
            f,
            " {} sockets, {} relayed, {} frames dropped over the data budget, \
             {} connections ended for ignoring it and {} for an endless message",
            self.refused_sockets,
            self.relayed,
            self.over_budget,
            self.cut_off,
            self.endless_messages
        )
    }
}

/// Runs until the server stops.
pub async fn report(
    interval: StatsInterval,
    counters: Arc<Counters>,
    relay: Arc<Relay>,
    admission: Arc<Admission>,
    memory: Arc<QueueMemory>,
) {
    let mut ticks = tokio::time::interval(interval.duration());
    // The first tick fires at once, before anything could have happened.
    ticks.tick().await;
    loop {
        ticks.tick().await;
        println!(
            "stats: {} rooms, {} connections, {} waiting; last {} min: {}, \
             {} frames dropped for lack of memory",
            relay.room_count(),
            admission.connection_count(),
            memory.in_use(),
            interval.minutes,
            counters.take(),
            memory.take_refused()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_an_empty_interval() {
        assert_eq!(StatsInterval::minutes(0), None);
        let interval = StatsInterval::minutes(10).expect("valid interval");
        assert_eq!(interval.duration(), Duration::from_secs(600));
    }

    #[test]
    fn reports_a_period_and_starts_over() {
        let counters = Counters::new();
        counters.admitted();
        counters.admitted();
        counters.refused(Refusal::TooManyAttempts);
        counters.refused_socket();
        counters.relayed(Volume::mebibytes(3));
        counters.dropped_over_budget();
        counters.cut_off();
        counters.endless_message();
        assert_eq!(
            counters.take().to_string(),
            "2 admitted, refused 0 origin 1 attempts 0 connections 1 sockets, \
             3.0 MiB relayed, 1 frames dropped over the data budget, \
             1 connections ended for ignoring it and 1 for an endless message"
        );
        assert_eq!(
            counters.take().to_string(),
            "0 admitted, refused 0 origin 0 attempts 0 connections 0 sockets, \
             0.0 MiB relayed, 0 frames dropped over the data budget, \
             0 connections ended for ignoring it and 0 for an endless message"
        );
    }
}
