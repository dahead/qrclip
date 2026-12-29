//! How much ciphertext a client network may have relayed.

use std::fmt;
use std::time::{Duration, Instant};

const BYTES_PER_MIB: u64 = 1024 * 1024;
const HOUR: Duration = Duration::from_secs(3600);

/// An amount of relayed data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Volume(u64);

impl Volume {
    /// The longest header of a frame from a client.
    const FRAME_HEADER: Self = Self(14);
    /// A message may take up one byte more on the wire for this many of its
    /// own, which allows for frames down to half a KiB.
    const CONTENT_PER_FRAMING: u64 = 64;

    pub const fn bytes(bytes: u64) -> Self {
        Self(bytes)
    }

    pub fn of_length(length: usize) -> Self {
        Self(u64::try_from(length).unwrap_or(u64::MAX))
    }

    /// What a message of this length costs its sender on arrival. Without a
    /// minimum, empty messages could come in without end.
    pub fn arriving(length: usize) -> Self {
        Self::of_length(length).max(Self::FRAME_HEADER)
    }

    /// The most a message of this length takes up on the wire. Browsers cut
    /// long ones into frames of many KiB, each with a header.
    pub fn framed(length: usize) -> Self {
        let content = Self::of_length(length);
        content
            .plus(Self::FRAME_HEADER)
            .plus(Self(content.0 / Self::CONTENT_PER_FRAMING))
    }

    pub fn times(self, count: usize) -> Self {
        Self(self.0.saturating_mul(Self::of_length(count).0))
    }

    pub fn plus(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    /// Nothing is left when the other one is larger.
    pub fn without(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    pub fn mebibytes(mib: u64) -> Self {
        Self(mib.saturating_mul(BYTES_PER_MIB))
    }

    pub fn as_bytes(self) -> u64 {
        self.0
    }
}

impl fmt::Display for Volume {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mib = self.0 as f64 / BYTES_PER_MIB as f64;
        write!(f, "{mib:.1} MiB")
    }
}

/// What the operator grants each client network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DataBudget {
    /// Right in the LAN, where the traffic costs nobody anything.
    #[default]
    Unlimited,
    /// This much at once, and as much again over every hour.
    PerHour(Volume),
}

impl DataBudget {
    /// A budget of nothing would stop the relay altogether.
    pub fn per_hour(volume: Volume) -> Option<Self> {
        (volume > Volume::default()).then_some(Self::PerHour(volume))
    }

    pub fn allowance(self, now: Instant) -> Option<Allowance> {
        match self {
            Self::Unlimited => None,
            Self::PerHour(volume) => Some(Allowance::full(volume, now)),
        }
    }
}

/// Whether a network's frames are relayed right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Clear,
    HeldOff(HoldOff),
}

impl Standing {
    pub fn hold_off(self) -> Option<HoldOff> {
        match self {
            Self::Clear => None,
            Self::HeldOff(hold_off) => Some(hold_off),
        }
    }
}

/// An overdrawn network's wait: its frames are dropped until the refill has
/// paid the debt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoldOff {
    clear_in: Duration,
    refill_per_hour: Volume,
    /// The network sent far more during hold-offs than can have been on its
    /// way when they began.
    leniency_used_up: bool,
}

impl HoldOff {
    /// Shorter is not possible, longer is: the network's other connections
    /// may spend meanwhile.
    pub fn clear_in(self) -> Duration {
        self.clear_in
    }

    /// The pace a transfer can keep from now on.
    pub fn refill_per_hour(self) -> Volume {
        self.refill_per_hour
    }
}

/// The hold-off a connection was told about last, so that it hears of each
/// one once and not with every frame dropped during it.
#[derive(Default)]
pub struct ToldHoldOff {
    until: Option<Instant>,
}

impl ToldHoldOff {
    /// Whether the connection has yet to hear of this hold-off; it counts as
    /// told from then on.
    pub fn is_news(&mut self, hold_off: HoldOff, now: Instant) -> bool {
        if self.until.is_some_and(|until| now < until) {
            return false;
        }
        self.until = Some(now + hold_off.clear_in);
        true
    }
}

/// An amount that is used up by spending and fills up again over an hour.
/// Spending may overdraw it; the debt is then paid by the refill.
struct HourlyPool {
    size: i128,
    left: i128,
    refilled: Instant,
}

impl HourlyPool {
    fn full(size: Volume, now: Instant) -> Self {
        let size = i128::from(size.as_bytes());
        Self {
            size,
            left: size,
            refilled: now,
        }
    }

    fn size(&self) -> Volume {
        Volume::bytes(u64::try_from(self.size).unwrap_or(u64::MAX))
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.refilled);
        let earned = nanos(elapsed).saturating_mul(self.size) / nanos(HOUR);
        if earned >= self.size - self.left {
            self.left = self.size;
            self.refilled = now;
        } else {
            // Moves on only by the time the earned bytes took, so the
            // fraction of a byte that is not earned yet is kept.
            let paid_for = earned.saturating_mul(nanos(HOUR)) / self.size;
            self.left += earned;
            self.refilled += Duration::from_nanos(u64::try_from(paid_for).unwrap_or(u64::MAX));
        }
    }

    fn spend(&mut self, volume: Volume, now: Instant) {
        self.refill(now);
        self.left = self.left.saturating_sub(i128::from(volume.as_bytes()));
    }

    /// How long until a whole byte is left again. `None` while there is one.
    fn overdrawn_for(&mut self, now: Instant) -> Option<Duration> {
        self.refill(now);
        if self.left > 0 {
            return None;
        }
        let owed = 1 - self.left;
        let earning = (owed.saturating_mul(nanos(HOUR)) + self.size - 1) / self.size;
        let earned_since = nanos(now.saturating_duration_since(self.refilled));
        let wait = u64::try_from(earning - earned_since).unwrap_or(u64::MAX);
        Some(Duration::from_nanos(wait))
    }

    fn is_full(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.left == self.size
    }
}

/// What one connection sent during the current hold-off. Its network's
/// leniency alone would be no reason to end it: a device that only listens
/// still answers pings and confirms what it received.
#[derive(Default)]
pub struct Unheeded(Volume);

impl Unheeded {
    /// More than any confirmations add up to.
    const LIMIT: Volume = Volume(BYTES_PER_MIB);

    /// Whether the connection goes too far with what just arrived. Dropping
    /// its frames would not stop it from using up bandwidth.
    pub fn goes_too_far(&mut self, standing: Standing, arrived: Volume) -> bool {
        match standing {
            Standing::Clear => {
                *self = Self::default();
                false
            }
            Standing::HeldOff(hold_off) => {
                self.0 = self.0.plus(arrived);
                hold_off.leniency_used_up && self.0 > Self::LIMIT
            }
        }
    }
}

/// What one network has left of its budget. The message that uses it up is
/// still relayed, so the budget may be overdrawn; the network is then held
/// off until the refill has paid the debt.
pub struct Allowance {
    budget: HourlyPool,
    /// What may still arrive during hold-offs without consequences. Outlasts
    /// the single hold-off, so that neither a new connection nor a new
    /// hold-off starts it over.
    leniency: HourlyPool,
}

impl Allowance {
    /// A page that sends to a full group has about 23 MiB on its way when a
    /// hold-off begins; this covers a few of them.
    const LENIENCY_MIB: u64 = 64;

    fn full(budget: Volume, now: Instant) -> Self {
        Self {
            budget: HourlyPool::full(budget, now),
            leniency: HourlyPool::full(Volume::mebibytes(Self::LENIENCY_MIB), now),
        }
    }

    /// Charges what just arrived, whatever becomes of it. During a hold-off
    /// it does not add to the debt, so that the end told to the pages holds.
    pub fn receive(&mut self, arrived: Volume, now: Instant) -> Standing {
        match self.standing(now) {
            Standing::Clear => {
                self.budget.spend(arrived, now);
                Standing::Clear
            }
            Standing::HeldOff(_) => {
                self.leniency.spend(arrived, now);
                self.standing(now)
            }
        }
    }

    pub fn spend(&mut self, volume: Volume, now: Instant) {
        self.budget.spend(volume, now);
    }

    /// Whether the network has to hold off until its debt is paid.
    fn standing(&mut self, now: Instant) -> Standing {
        match self.budget.overdrawn_for(now) {
            None => Standing::Clear,
            Some(clear_in) => Standing::HeldOff(HoldOff {
                clear_in,
                refill_per_hour: self.budget.size(),
                leniency_used_up: self.leniency.overdrawn_for(now).is_some(),
            }),
        }
    }

    pub fn is_full(&mut self, now: Instant) -> bool {
        self.budget.is_full(now) && self.leniency.is_full(now)
    }
}

fn nanos(duration: Duration) -> i128 {
    i128::try_from(duration.as_nanos()).unwrap_or(i128::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowance(mib_per_hour: u64, now: Instant) -> Allowance {
        DataBudget::per_hour(Volume::mebibytes(mib_per_hour))
            .and_then(|budget| budget.allowance(now))
            .expect("a limited budget")
    }

    #[test]
    fn unlimited_budget_has_no_allowance() {
        assert!(DataBudget::Unlimited.allowance(Instant::now()).is_none());
        assert_eq!(DataBudget::per_hour(Volume::default()), None);
    }

    #[test]
    fn nothing_is_held_off_while_budget_is_left() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(59), now);
        assert_eq!(allowance.standing(now), Standing::Clear);
    }

    #[test]
    fn an_overdrawn_network_is_held_off_until_the_debt_is_paid() {
        let now = Instant::now();
        // One MiB per minute.
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(62), now);
        assert!(allowance.standing(now).hold_off().is_some());
        assert!(
            allowance
                .standing(now + Duration::from_secs(119))
                .hold_off()
                .is_some()
        );
        assert_eq!(
            allowance.standing(now + Duration::from_secs(121)),
            Standing::Clear
        );
    }

    #[test]
    fn says_exactly_how_long_the_hold_off_lasts() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(62), now);
        let hold_off = allowance.standing(now).hold_off().expect("held off");
        let wait = hold_off.clear_in();
        assert_eq!(wait.as_secs(), 120);
        assert!(
            allowance
                .standing(now + wait - Duration::from_nanos(1))
                .hold_off()
                .is_some()
        );
        assert_eq!(allowance.standing(now + wait), Standing::Clear);
    }

    #[test]
    fn a_hold_off_names_the_refill_pace() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(62), now);
        let hold_off = allowance.standing(now).hold_off().expect("held off");
        assert_eq!(hold_off.refill_per_hour(), Volume::mebibytes(60));
    }

    #[test]
    fn a_connection_hears_of_each_hold_off_once() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        let mut told = ToldHoldOff::default();
        allowance.spend(Volume::mebibytes(62), now);
        let hold_off = allowance.standing(now).hold_off().expect("held off");
        assert!(told.is_news(hold_off, now));
        let during = now + Duration::from_secs(60);
        let still = allowance.standing(during).hold_off().expect("held off");
        assert!(!told.is_news(still, during));

        // Another connection of the network spent meanwhile, so the wait
        // goes on past the time that was told.
        allowance.spend(Volume::mebibytes(1), during);
        let after = now + hold_off.clear_in();
        let longer = allowance.standing(after).hold_off().expect("held off");
        assert!(told.is_news(longer, after));
        assert!(!told.is_news(longer, after));
    }

    #[test]
    fn asking_in_between_does_not_move_the_end_of_the_hold_off() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(62), now);
        let hold_off = allowance.standing(now).hold_off().expect("held off");
        let wait = hold_off.clear_in();
        let later = now + Duration::from_secs(50);
        let rest = allowance
            .standing(later)
            .hold_off()
            .expect("the debt is not paid yet")
            .clear_in();
        // Whole nanoseconds are counted, so the two may differ by one.
        assert!(later + rest <= now + wait);
        assert!((now + wait).duration_since(later + rest) <= Duration::from_nanos(1));
    }

    #[test]
    fn refills_up_to_the_budget_only() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        assert!(allowance.is_full(now));
        allowance.spend(Volume::mebibytes(30), now);
        assert!(!allowance.is_full(now + Duration::from_secs(29 * 60)));
        assert!(allowance.is_full(now + Duration::from_secs(31 * 60)));
        allowance.spend(Volume::mebibytes(60), now + HOUR * 5);
        assert!(allowance.standing(now + HOUR * 5).hold_off().is_some());
    }

    #[test]
    fn small_steps_add_up() {
        let now = Instant::now();
        let mut allowance = allowance(1, now);
        allowance.spend(Volume::mebibytes(1), now);
        // Far less than a byte is earned per step.
        let step = Duration::from_micros(1);
        let mut at = now;
        for _ in 0..10_000 {
            at += step;
            let _ = allowance.standing(at);
        }
        assert_eq!(
            allowance.standing(now + Duration::from_secs(1)),
            Standing::Clear
        );
    }

    #[test]
    fn what_arrives_is_charged_even_if_it_goes_nowhere() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        assert_eq!(
            allowance.receive(Volume::mebibytes(60), now),
            Standing::Clear
        );
        assert!(allowance.standing(now).hold_off().is_some());
        assert!(Volume::arriving(0) > Volume::default());
        assert_eq!(Volume::arriving(1000), Volume::bytes(1000));
    }

    #[test]
    fn what_arrives_during_a_hold_off_does_not_prolong_it() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(62), now);
        let before = allowance.standing(now).hold_off().expect("held off");
        let after = allowance
            .receive(Volume::mebibytes(20), now)
            .hold_off()
            .expect("held off");
        assert_eq!(after.clear_in(), before.clear_in());
    }

    #[test]
    fn only_a_connection_that_keeps_sending_goes_too_far() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(100), now);
        let part = Volume::mebibytes(1);
        let confirmation = Volume::bytes(100);
        let mut flooding = Unheeded::default();
        let mut listening = Unheeded::default();

        for _ in 0..Allowance::LENIENCY_MIB - 1 {
            let standing = allowance.receive(part, now);
            assert!(!flooding.goes_too_far(standing, part));
        }
        let standing = allowance.receive(part, now);
        assert!(flooding.goes_too_far(standing, part));
        let standing = allowance.receive(confirmation, now);
        assert!(!listening.goes_too_far(standing, confirmation));

        // Coming back does not start the leniency over.
        let mut again = Unheeded::default();
        let standing = allowance.receive(part, now);
        assert!(!again.goes_too_far(standing, part));
        let standing = allowance.receive(part, now);
        assert!(again.goes_too_far(standing, part));
    }

    #[test]
    fn a_connection_starts_over_once_the_hold_off_ended() {
        let now = Instant::now();
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(61), now);
        let most = Volume::mebibytes(1);
        let mut unheeded = Unheeded::default();
        let standing = allowance.receive(Volume::mebibytes(70), now);
        assert!(!unheeded.goes_too_far(standing, most));
        assert!(!unheeded.goes_too_far(Standing::Clear, most));
        assert!(!unheeded.goes_too_far(standing, most));
        assert!(unheeded.goes_too_far(standing, most));
    }

    #[test]
    fn shows_volumes_in_mebibytes() {
        assert_eq!(Volume::mebibytes(3).to_string(), "3.0 MiB");
        assert_eq!(Volume::bytes(1_572_864).to_string(), "1.5 MiB");
    }
}
