//! How much ciphertext a client network may have relayed.

use std::fmt;
use std::time::{Duration, Instant};

const BYTES_PER_MIB: u64 = 1024 * 1024;
const HOUR: Duration = Duration::from_secs(3600);

/// An amount of relayed data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Volume(u64);

impl Volume {
    pub fn bytes(bytes: u64) -> Self {
        Self(bytes)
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

/// What one network has left of its budget. Spending may overdraw it, since
/// a frame's cost is known only after it was relayed; the network is then
/// held off until the refill has paid the debt.
pub struct Allowance {
    budget: i128,
    left: i128,
    refilled: Instant,
}

impl Allowance {
    fn full(budget: Volume, now: Instant) -> Self {
        let budget = i128::from(budget.as_bytes());
        Self {
            budget,
            left: budget,
            refilled: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.refilled);
        let earned = nanos(elapsed).saturating_mul(self.budget) / nanos(HOUR);
        if earned >= self.budget - self.left {
            self.left = self.budget;
            self.refilled = now;
        } else {
            // Moves on only by the time the earned bytes took, so the
            // fraction of a byte that is not earned yet is kept.
            let paid_for = earned.saturating_mul(nanos(HOUR)) / self.budget;
            self.left += earned;
            self.refilled += Duration::from_nanos(u64::try_from(paid_for).unwrap_or(u64::MAX));
        }
    }

    pub fn spend(&mut self, volume: Volume, now: Instant) {
        self.refill(now);
        self.left = self.left.saturating_sub(i128::from(volume.as_bytes()));
    }

    /// Whether the network has to hold off until its debt is paid.
    pub fn is_overdrawn(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.left <= 0
    }

    pub fn is_full(&mut self, now: Instant) -> bool {
        self.refill(now);
        self.left == self.budget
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
        assert!(!allowance.is_overdrawn(now));
    }

    #[test]
    fn an_overdrawn_network_is_held_off_until_the_debt_is_paid() {
        let now = Instant::now();
        // One MiB per minute.
        let mut allowance = allowance(60, now);
        allowance.spend(Volume::mebibytes(62), now);
        assert!(allowance.is_overdrawn(now));
        assert!(allowance.is_overdrawn(now + Duration::from_secs(119)));
        assert!(!allowance.is_overdrawn(now + Duration::from_secs(121)));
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
        assert!(allowance.is_overdrawn(now + HOUR * 5));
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
            let _ = allowance.is_overdrawn(at);
        }
        assert!(!allowance.is_overdrawn(now + Duration::from_secs(1)));
    }

    #[test]
    fn shows_volumes_in_mebibytes() {
        assert_eq!(Volume::mebibytes(3).to_string(), "3.0 MiB");
        assert_eq!(Volume::bytes(1_572_864).to_string(), "1.5 MiB");
    }
}
