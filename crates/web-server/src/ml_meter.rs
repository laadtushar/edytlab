//! Each user's daily allowance for the AI audio tools (#1189): the
//! [`tools::ml_permit::MlMeter`] a user's workspace charges, kept in the
//! process's [`UsageLedger`] beside the render time.
//!
//! The permit charges the job's input audio once it is admitted (before it
//! waits for its turn). A job that never started is refunded in full; one
//! that ran and then failed or was cancelled gets back only the share of its
//! expected run time it did not use (`tools::ml_permit::refund_for`), so a
//! run-then-cancel loop uses up the allowance like finished work. A refund
//! after the UTC day of its charge gives nothing back: that day is over.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};

use tools::ml_permit::{MlJob, MlMeter, OverAllowance};

use crate::usage::{Meter, UsageLedger};

/// One user's meter over the shared ledger.
pub struct UserMeter {
    ledger: Arc<UsageLedger>,
    user: String,
}

impl UserMeter {
    /// The meter `ledger` keeps for `user`.
    pub fn new(ledger: Arc<UsageLedger>, user: &str) -> Self {
        Self {
            ledger,
            user: user.to_owned(),
        }
    }
}

/// The ledger's meter for a heavy job.
pub fn meter_for(job: MlJob) -> Meter {
    match job {
        MlJob::Stems => Meter::Stems,
        MlJob::Transcribe => Meter::Transcribe,
        MlJob::Diarize => Meter::Diarize,
    }
}

impl MlMeter for UserMeter {
    fn charge(&self, job: MlJob, audio: Duration) -> Result<(), OverAllowance> {
        self.ledger
            .charge(&self.user, meter_for(job), audio.as_secs_f64())
            .map(drop)
            .map_err(|over| OverAllowance {
                used: secs((over.budget - over.left).max(0.0)),
                allowance: secs(over.budget),
            })
    }

    fn refund(&self, job: MlJob, audio: Duration, charged_at: SystemTime) {
        self.ledger.refund_charged_at(
            &self.user,
            meter_for(job),
            audio.as_secs_f64(),
            DateTime::<Utc>::from(charged_at),
        );
    }
}

fn secs(s: f64) -> Duration {
    Duration::try_from_secs_f64(s).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Budgets;

    fn ledger(stems_secs: f64) -> Arc<UsageLedger> {
        Arc::new(UsageLedger::new(
            Budgets {
                render: None,
                stems: Some(stems_secs),
                transcribe: None,
                diarize: None,
                import: None,
                edit: None,
                download: None,
            },
            None,
        ))
    }

    #[test]
    fn a_charge_inside_the_allowance_is_counted_for_that_user_only() {
        let ledger = ledger(1800.0);
        let alice = UserMeter::new(Arc::clone(&ledger), "alice");
        alice
            .charge(MlJob::Stems, Duration::from_secs(600))
            .unwrap();
        assert_eq!(ledger.used("alice", Meter::Stems), 600.0);
        assert_eq!(ledger.used("bob", Meter::Stems), 0.0);
        assert_eq!(ledger.used("alice", Meter::Transcribe), 0.0);
    }

    #[test]
    fn a_charge_past_the_allowance_is_refused_with_what_is_used() {
        let ledger = ledger(1800.0);
        let alice = UserMeter::new(Arc::clone(&ledger), "alice");
        alice
            .charge(MlJob::Stems, Duration::from_secs(1500))
            .unwrap();
        let over = alice
            .charge(MlJob::Stems, Duration::from_secs(600))
            .unwrap_err();
        assert_eq!(over.used, Duration::from_secs(1500));
        assert_eq!(over.allowance, Duration::from_secs(1800));
        // Nothing of the refused job was charged.
        assert_eq!(ledger.used("alice", Meter::Stems), 1500.0);
    }

    #[test]
    fn a_refund_gives_the_charge_back() {
        let ledger = ledger(1800.0);
        let alice = UserMeter::new(Arc::clone(&ledger), "alice");
        alice
            .charge(MlJob::Stems, Duration::from_secs(600))
            .unwrap();
        alice.refund(MlJob::Stems, Duration::from_secs(600), SystemTime::now());
        assert_eq!(ledger.used("alice", Meter::Stems), 0.0);
    }

    #[test]
    fn a_refund_for_yesterdays_charge_gives_nothing_back_today() {
        let ledger = ledger(1800.0);
        let alice = UserMeter::new(Arc::clone(&ledger), "alice");
        alice
            .charge(MlJob::Stems, Duration::from_secs(600))
            .unwrap();
        let yesterday = SystemTime::now() - Duration::from_secs(86_400);
        alice.refund(MlJob::Stems, Duration::from_secs(600), yesterday);
        assert_eq!(ledger.used("alice", Meter::Stems), 600.0);
    }

    #[test]
    fn a_meter_with_no_budget_never_refuses() {
        let ledger = ledger(1800.0);
        let alice = UserMeter::new(Arc::clone(&ledger), "alice");
        alice
            .charge(MlJob::Transcribe, Duration::from_secs(100_000))
            .unwrap();
    }
}
