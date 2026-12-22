//! Each user's daily audio budget (ADR 0013 §7, #1189).
//!
//! One ledger per process, outside the workspaces, so evicting a workspace
//! or switching project does not reset it. It counts seconds of audio by
//! user, [`Meter`] and UTC day: renders here, and the AI audio tools (stems,
//! transcription, diarization) through the same [`UsageLedger::charge`].
//! A new UTC day starts every meter from zero.
//!
//! With a data root, each user's day is kept in `<root>/usage/<id>.json`,
//! outside the user's own folders so no command can touch it,
//! and read back the first time the user is seen after a restart, so a
//! restart does not hand out a second budget the same day.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Map, Value};

use crate::registry::DataRoot;

/// What a budget counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Meter {
    /// Audio rendered: the window's renders and exports.
    Render,
    /// Audio split into stems.
    Stems,
    /// Audio transcribed.
    Transcribe,
    /// Audio diarized.
    Diarize,
}

impl Meter {
    /// Every meter, in the order [`UsageLedger::status`] lists them.
    pub const ALL: [Meter; 4] = [Self::Render, Self::Stems, Self::Transcribe, Self::Diarize];

    /// The name in the usage file and in `workspace_status`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Render => "render",
            Self::Stems => "stems",
            Self::Transcribe => "transcribe",
            Self::Diarize => "diarize",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }
}

/// Seconds of audio a user may use a day, per meter. `None` is no limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Budgets {
    /// Rendered audio.
    pub render: Option<f64>,
    /// Audio split into stems.
    pub stems: Option<f64>,
    /// Audio transcribed.
    pub transcribe: Option<f64>,
    /// Audio diarized.
    pub diarize: Option<f64>,
}

/// The render budget a day unless the operator sets one: two hours of
/// rendered audio. A setting.
pub const DEFAULT_RENDER_MINUTES: u32 = 120;

/// Minutes of audio a user may split into stems a day unless the operator
/// sets another (Tushar's card, 2026-12-21). Stems are the costliest job:
/// about 40 s of compute per audio minute on the target box.
pub const DEFAULT_STEMS_MINUTES: u32 = 30;

/// Minutes of audio a user may transcribe a day unless the operator sets
/// another.
pub const DEFAULT_TRANSCRIBE_MINUTES: u32 = 120;

/// Minutes of audio a user may split by speaker a day unless the operator
/// sets another.
pub const DEFAULT_DIARIZE_MINUTES: u32 = 60;

impl Default for Budgets {
    fn default() -> Self {
        Self {
            render: Some(f64::from(DEFAULT_RENDER_MINUTES) * 60.0),
            stems: Some(f64::from(DEFAULT_STEMS_MINUTES) * 60.0),
            transcribe: Some(f64::from(DEFAULT_TRANSCRIBE_MINUTES) * 60.0),
            diarize: Some(f64::from(DEFAULT_DIARIZE_MINUTES) * 60.0),
        }
    }
}

impl Budgets {
    /// The budget for `meter`, in seconds.
    pub fn of(&self, meter: Meter) -> Option<f64> {
        match meter {
            Meter::Render => self.render,
            Meter::Stems => self.stems,
            Meter::Transcribe => self.transcribe,
            Meter::Diarize => self.diarize,
        }
    }
}

/// A charge that would go past the day's budget. Nothing was charged.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("{} limit reached for today: {:.0} of {:.0} minutes left; it resets at midnight UTC", .meter.name(), .left / 60.0, .budget / 60.0)]
pub struct OverBudget {
    /// The meter that is out.
    pub meter: Meter,
    /// Seconds still left today.
    pub left: f64,
    /// The day's budget in seconds.
    pub budget: f64,
}

/// The clock the ledger reads the day from.
pub type Now = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

#[derive(Debug, Default, Clone)]
struct Day {
    date: Option<NaiveDate>,
    used: HashMap<Meter, f64>,
}

/// Every user's usage today.
pub struct UsageLedger {
    budgets: Budgets,
    days: Mutex<HashMap<String, Day>>,
    data: Option<DataRoot>,
    now: Now,
}

impl Default for UsageLedger {
    fn default() -> Self {
        Self::new(Budgets::default(), None)
    }
}

impl UsageLedger {
    /// A ledger of `budgets` on the real clock, kept under `data` if given.
    pub fn new(budgets: Budgets, data: Option<DataRoot>) -> Self {
        Self::with_clock(budgets, data, Arc::new(Utc::now))
    }

    /// The same on `now`.
    pub fn with_clock(budgets: Budgets, data: Option<DataRoot>, now: Now) -> Self {
        Self {
            budgets,
            days: Mutex::new(HashMap::new()),
            data,
            now,
        }
    }

    /// The budgets.
    pub fn budgets(&self) -> &Budgets {
        &self.budgets
    }

    /// Seconds of `meter` `user` has used today.
    pub fn used(&self, user: &str, meter: Meter) -> f64 {
        let mut days = lock(&self.days);
        self.today(&mut days, user)
            .used
            .get(&meter)
            .copied()
            .unwrap_or(0.0)
    }

    /// Seconds of `meter` `user` has left today; `None` when it has no limit.
    pub fn left(&self, user: &str, meter: Meter) -> Option<f64> {
        let budget = self.budgets.of(meter)?;
        Some((budget - self.used(user, meter)).max(0.0))
    }

    /// Whether `user` has any of `meter` left today (a work whose length is
    /// known only afterwards checks this first, then charges what it used).
    pub fn check(&self, user: &str, meter: Meter) -> Result<(), OverBudget> {
        match (self.budgets.of(meter), self.left(user, meter)) {
            (Some(budget), Some(left)) if left <= 0.0 => Err(OverBudget {
                meter,
                left,
                budget,
            }),
            _ => Ok(()),
        }
    }

    /// Charges `secs` of `meter` to `user`, or refuses with nothing charged
    /// if that goes past today's budget. Answers the seconds left after it
    /// (`None`: no limit).
    pub fn charge(&self, user: &str, meter: Meter, secs: f64) -> Result<Option<f64>, OverBudget> {
        self.add(user, meter, secs, false)
    }

    /// Charges `secs` that were already used, past the budget if need be:
    /// for work that is checked first and measured afterwards.
    pub fn record(&self, user: &str, meter: Meter, secs: f64) {
        let _ = self.add(user, meter, secs, true);
    }

    /// [`Self::refund`] for a charge made `at`, or nothing when that was on
    /// an earlier UTC day: that day's count is over, and giving it back now
    /// would lower today's.
    pub fn refund_charged_at(&self, user: &str, meter: Meter, secs: f64, at: DateTime<Utc>) {
        if at.date_naive() == (self.now)().date_naive() {
            self.refund(user, meter, secs);
        }
    }

    /// Gives back `secs` of `meter` charged for work that failed or was
    /// cancelled; never below zero.
    pub fn refund(&self, user: &str, meter: Meter, secs: f64) {
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        let mut days = lock(&self.days);
        let day = self.today(&mut days, user);
        let used = day.used.get(&meter).copied().unwrap_or(0.0);
        day.used.insert(meter, (used - secs).max(0.0));
        // Written while the lock is held, so two saves for one user never
        // share the temporary file or leave the older count on disk.
        self.save(user, day);
        drop(days);
    }

    fn add(
        &self,
        user: &str,
        meter: Meter,
        secs: f64,
        force: bool,
    ) -> Result<Option<f64>, OverBudget> {
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        let mut days = lock(&self.days);
        let day = self.today(&mut days, user);
        let used = day.used.get(&meter).copied().unwrap_or(0.0);
        let budget = self.budgets.of(meter);
        if let Some(budget) = budget {
            if !force && used + secs > budget {
                return Err(OverBudget {
                    meter,
                    left: (budget - used).max(0.0),
                    budget,
                });
            }
        }
        day.used.insert(meter, used + secs);
        // Written while the lock is held, so two saves for one user never
        // share the temporary file or leave the older count on disk.
        self.save(user, day);
        drop(days);
        Ok(budget.map(|b| (b - used - secs).max(0.0)))
    }

    /// When today's counts start again: the next midnight UTC.
    pub fn resets_at(&self) -> DateTime<Utc> {
        let tomorrow = (self.now)().date_naive() + chrono::Days::new(1);
        tomorrow.and_time(chrono::NaiveTime::MIN).and_utc()
    }

    /// The body a refusal answers with (429): `{"error": text, "limit":
    /// meter, "used", "left", "budget"` in seconds, `"resetsAt"` RFC 3339}`.
    /// No `Retry-After`, which is what tells it from a request-rate 429.
    pub fn refusal_body(&self, over: &OverBudget) -> Value {
        json!({
            "error": over.to_string(),
            "limit": over.meter.name(),
            "used": over.budget - over.left,
            "left": over.left,
            "budget": over.budget,
            "resetsAt": self.resets_at().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        })
    }

    /// Every meter for `user` today: `{name: {used, left, budget}}` in
    /// seconds, `left` and `budget` null without a limit.
    pub fn status(&self, user: &str) -> Value {
        let mut out = Map::new();
        for meter in Meter::ALL {
            out.insert(
                meter.name().to_owned(),
                json!({
                    "used": self.used(user, meter),
                    "left": self.left(user, meter),
                    "budget": self.budgets.of(meter),
                }),
            );
        }
        Value::Object(out)
    }

    /// `user`'s day, read from their file the first time, started afresh
    /// when the UTC date has moved on.
    fn today<'a>(&self, days: &'a mut HashMap<String, Day>, user: &str) -> &'a mut Day {
        let date = (self.now)().date_naive();
        let day = days
            .entry(user.to_owned())
            .or_insert_with(|| self.load(user).unwrap_or_default());
        if day.date != Some(date) {
            *day = Day {
                date: Some(date),
                used: HashMap::new(),
            };
        }
        day
    }

    fn file(&self, user: &str) -> Option<PathBuf> {
        Some(self.data.as_ref()?.usage_file(user))
    }

    fn load(&self, user: &str) -> Option<Day> {
        let text = std::fs::read_to_string(self.file(user)?).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        let date = value.get("day")?.as_str()?.parse().ok()?;
        let used = value
            .get("used")?
            .as_object()?
            .iter()
            .filter_map(|(k, v)| Some((Meter::from_name(k)?, v.as_f64()?)))
            .collect();
        Some(Day {
            date: Some(date),
            used,
        })
    }

    /// Best effort: a write that fails costs the count across a restart,
    /// not the request.
    fn save(&self, user: &str, day: &Day) {
        let Some(path) = self.file(user) else { return };
        let used: Map<String, Value> = day
            .used
            .iter()
            .map(|(m, s)| (m.name().to_owned(), json!(s)))
            .collect();
        let body = json!({
            "day": day.date.map(|d| d.to_string()),
            "used": used,
        });
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                crate::registry::make_private_dir(dir)?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, body.to_string())?;
            std::fs::rename(&tmp, &path)
        };
        if let Err(e) = write() {
            tracing::warn!("could not keep usage for {user}: {e}");
        }
    }
}

/// The seconds a render command will render, when its arguments say so
/// (`render_range`'s selection); `None` for one measured afterwards
/// ([`rendered_secs`]) or that is not a render.
pub fn render_cost_up_front(command: &str, args: &Value) -> Option<f64> {
    if command != "render_range" {
        return None;
    }
    let start = args.get("startSec")?.as_f64()?;
    let end = args.get("endSec")?.as_f64()?;
    Some((end - start).max(0.0))
}

/// The seconds `render_preview` rendered: the length of the WAV it answered
/// with, if that file was written at or after `since`; 0 for a mix served
/// from the preview cache, which rendered nothing.
pub fn rendered_secs(result: &Value, since: std::time::SystemTime) -> f64 {
    let Some(path) = result.as_str() else {
        return 0.0;
    };
    let fresh = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at >= since);
    if !fresh {
        return 0.0;
    }
    hound::WavReader::open(path)
        .map(|wav| {
            let spec = wav.spec();
            f64::from(wav.duration()) / f64::from(spec.sample_rate.max(1))
        })
        .unwrap_or(0.0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone};

    use super::*;

    struct Fake(Mutex<DateTime<Utc>>);

    impl Fake {
        fn at(y: i32, m: u32, d: u32, h: u32) -> Arc<Self> {
            Arc::new(Self(Mutex::new(
                Utc.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap(),
            )))
        }
        fn advance(&self, by: Duration) {
            *lock(&self.0) += by;
        }
        fn now(self: &Arc<Self>) -> Now {
            let me = Arc::clone(self);
            Arc::new(move || *lock(&me.0))
        }
    }

    fn render(minutes: f64) -> Budgets {
        Budgets {
            render: Some(minutes * 60.0),
            stems: None,
            transcribe: None,
            diarize: None,
        }
    }

    #[test]
    fn charges_until_the_budget_then_refuses_without_charging() {
        let clock = Fake::at(2026, 12, 21, 10);
        let ledger = UsageLedger::with_clock(render(10.0), None, clock.now());
        assert_eq!(ledger.charge("dana", Meter::Render, 420.0), Ok(Some(180.0)));
        let refused = ledger.charge("dana", Meter::Render, 240.0).unwrap_err();
        assert_eq!(refused.left, 180.0);
        assert_eq!(ledger.used("dana", Meter::Render), 420.0);
        assert_eq!(ledger.charge("dana", Meter::Render, 180.0), Ok(Some(0.0)));
        assert!(ledger.check("dana", Meter::Render).is_err());
        assert!(refused.to_string().contains("3 of 10 minutes left"));
        let body = ledger.refusal_body(&refused);
        assert_eq!(body["limit"], "render");
        assert_eq!(body["used"], 420.0);
        assert_eq!(body["resetsAt"], "2026-12-22T00:00:00Z");
    }

    #[test]
    fn users_and_meters_are_counted_apart() {
        let clock = Fake::at(2026, 12, 21, 10);
        let budgets = Budgets {
            stems: Some(60.0),
            ..render(1.0)
        };
        let ledger = UsageLedger::with_clock(budgets, None, clock.now());
        ledger.charge("dana", Meter::Render, 60.0).unwrap();
        assert!(ledger.charge("dana", Meter::Render, 1.0).is_err());
        assert_eq!(ledger.charge("eve", Meter::Render, 60.0), Ok(Some(0.0)));
        assert_eq!(ledger.charge("dana", Meter::Stems, 30.0), Ok(Some(30.0)));
    }

    #[test]
    fn a_new_utc_day_starts_from_zero() {
        let clock = Fake::at(2026, 12, 21, 23);
        let ledger = UsageLedger::with_clock(render(1.0), None, clock.now());
        ledger.charge("dana", Meter::Render, 60.0).unwrap();
        clock.advance(Duration::minutes(59));
        assert!(
            ledger.check("dana", Meter::Render).is_err(),
            "23:59 is still today"
        );
        clock.advance(Duration::minutes(1));
        assert_eq!(ledger.left("dana", Meter::Render), Some(60.0));
    }

    #[test]
    fn work_measured_afterwards_may_cross_the_line_once() {
        let clock = Fake::at(2026, 12, 21, 10);
        let ledger = UsageLedger::with_clock(render(1.0), None, clock.now());
        ledger.check("dana", Meter::Render).unwrap();
        ledger.record("dana", Meter::Render, 90.0);
        assert_eq!(ledger.left("dana", Meter::Render), Some(0.0));
        assert!(ledger.check("dana", Meter::Render).is_err());
    }

    #[test]
    fn a_refund_gives_back_what_failed_work_was_charged() {
        let clock = Fake::at(2026, 12, 21, 10);
        let ledger = UsageLedger::with_clock(render(1.0), None, clock.now());
        ledger.charge("dana", Meter::Render, 60.0).unwrap();
        ledger.refund("dana", Meter::Render, 45.0);
        assert_eq!(ledger.left("dana", Meter::Render), Some(45.0));
        ledger.refund("dana", Meter::Render, 1e9);
        assert_eq!(ledger.used("dana", Meter::Render), 0.0);
    }

    #[test]
    fn a_meter_without_a_budget_is_counted_but_never_refused() {
        let clock = Fake::at(2026, 12, 21, 10);
        let ledger = UsageLedger::with_clock(render(1.0), None, clock.now());
        assert_eq!(ledger.charge("dana", Meter::Diarize, 1e6), Ok(None));
        assert_eq!(ledger.used("dana", Meter::Diarize), 1e6);
        assert_eq!(ledger.status("dana")["diarize"]["left"], Value::Null);
    }

    #[test]
    fn a_selection_costs_its_length_and_a_preview_is_measured() {
        let args = json!({"nodeId": "ab", "startSec": 12.5, "endSec": 72.5, "outPath": "x.wav"});
        assert_eq!(render_cost_up_front("render_range", &args), Some(60.0));
        assert_eq!(
            render_cost_up_front("render_preview", &json!({"node": "ab"})),
            None
        );
        assert_eq!(render_cost_up_front("get_graph", &Value::Null), None);
    }

    #[test]
    fn a_fresh_preview_counts_its_length_and_a_cached_one_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("mix.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        for _ in 0..(8000 * 3 * 2) {
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
        let path = json!(wav.to_string_lossy());
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        assert_eq!(rendered_secs(&path, before), 3.0);
        let after = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        assert_eq!(rendered_secs(&path, after), 0.0, "served from the cache");
    }

    #[test]
    fn a_restart_reads_the_day_back_but_not_yesterday() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Fake::at(2026, 12, 21, 10);
        let first =
            UsageLedger::with_clock(render(10.0), Some(DataRoot::new(dir.path())), clock.now());
        first.charge("dana", Meter::Render, 300.0).unwrap();
        drop(first);
        assert!(dir.path().join("usage/dana.json").is_file());
        assert!(!dir.path().join("u/dana/cfg/usage.json").exists());

        let again =
            UsageLedger::with_clock(render(10.0), Some(DataRoot::new(dir.path())), clock.now());
        assert_eq!(again.used("dana", Meter::Render), 300.0);

        clock.advance(Duration::days(1));
        let tomorrow =
            UsageLedger::with_clock(render(10.0), Some(DataRoot::new(dir.path())), clock.now());
        assert_eq!(tomorrow.used("dana", Meter::Render), 0.0);
    }
}
