//! Each user's daily audio budget (ADR 0013 §7, #1189).
//!
//! One ledger per process, outside the workspaces, so evicting a workspace
//! or switching project does not reset it. It counts seconds by user,
//! [`Meter`] and UTC day: seconds of audio for the AI audio tools (stems,
//! transcription, diarization), through [`UsageLedger::charge`], and
//! seconds of work for renders, imports and edits, through
//! [`UsageLedger::record`] after a [`UsageLedger::check`]. A new UTC day
//! starts every meter from zero.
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
    /// Time spent rendering (#1376): the window's renders and exports,
    /// compare and the agent's renders, and the track copies they make.
    /// Real seconds of work, not seconds of audio.
    Render,
    /// Audio split into stems.
    Stems,
    /// Audio transcribed.
    Transcribe,
    /// Audio diarized.
    Diarize,
    /// Time an upload held the process's one import slot (#1286): real
    /// seconds of probing and decoding, not seconds of audio.
    Import,
    /// Time the agent's tools held one of the server's edit slots (#1340):
    /// real seconds of work on audio, not seconds of audio.
    Edit,
    /// Bytes downloaded: whole-project archives and export files (#1389).
    /// The one meter counted in bytes, not seconds.
    Download,
}

impl Meter {
    /// Every meter, in the order [`UsageLedger::status`] lists them.
    pub const ALL: [Meter; 7] = [
        Self::Render,
        Self::Stems,
        Self::Transcribe,
        Self::Diarize,
        Self::Import,
        Self::Edit,
        Self::Download,
    ];

    /// The name in the usage file and in `workspace_status`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Render => "render",
            Self::Stems => "stems",
            Self::Transcribe => "transcribe",
            Self::Diarize => "diarize",
            Self::Import => "import",
            Self::Edit => "editing",
            Self::Download => "download",
        }
    }

    /// The key in the usage file. Render time has its own key, not
    /// `render`: a file written before #1376 counted rendered *audio*
    /// under `render`, and those seconds read as seconds of work would
    /// lock out anyone who exported an hour that day. An old count is left
    /// unread instead, and the day's render time starts from what is
    /// recorded from then on.
    fn file_key(self) -> &'static str {
        match self {
            Self::Render => "render_time",
            other => other.name(),
        }
    }

    fn from_file_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.file_key() == key)
    }
}

/// Seconds a user may use a day, per meter: of audio or of work, as
/// [`Meter`] says. `None` is no limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Budgets {
    /// Time spent rendering.
    pub render: Option<f64>,
    /// Audio split into stems.
    pub stems: Option<f64>,
    /// Audio transcribed.
    pub transcribe: Option<f64>,
    /// Audio diarized.
    pub diarize: Option<f64>,
    /// Time spent importing uploads.
    pub import: Option<f64>,
    /// Time the agent's tools spent working on audio.
    pub edit: Option<f64>,
    /// Bytes downloaded, in bytes, not seconds ([`Meter::Download`]).
    pub download: Option<f64>,
}

/// Minutes a user's renders may work a day unless the operator sets
/// another (#1376; Tushar's card, 23 Dec 2026). Render time, not rendered
/// audio: an hour-long podcast of 8 tracks with 5 effects each renders in
/// about 43 s on the x86 test machine (measured), so this is some 28 full
/// renders of it, while the costliest project the caps allow stops partway
/// instead of holding the server's one render line for hours.
pub const DEFAULT_RENDER_MINUTES: u32 = 20;

/// A gibibyte, in bytes, as the download meter counts.
pub const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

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

/// Minutes a user's uploads may hold the process's one import slot a day
/// unless the operator sets another (#1286). Uploads import one at a time, so
/// this is the most one user can keep everyone else's uploads waiting.
pub const DEFAULT_IMPORT_MINUTES: u32 = 30;

/// Minutes a user's agent tools may hold an edit slot a day unless the
/// operator sets another (#1340; the coordinator's call, 23 Dec 2026). A
/// time stretch of an hour-long track takes about 30 s and most edits of
/// one 3 to 6 s (measured), so this is some sixty heavy edits or hundreds
/// of ordinary ones of hour-long tracks a day, and it stops one user's
/// looping chat keeping a core busy all day.
pub const DEFAULT_EDIT_MINUTES: u32 = 30;

/// GiB a user may download a day unless the operator sets another (#1389,
/// Tushar's card, 23 Dec 2026): whole-project archives and export files
/// together. The free server sends 10 TB a month, about 333 GB a day, which
/// the server-wide cap (`archive::DEFAULT_SERVER_GB_PER_DAY`) keeps to.
pub const DEFAULT_DOWNLOAD_GIB: u32 = 10;

impl Default for Budgets {
    fn default() -> Self {
        Self {
            render: Some(f64::from(DEFAULT_RENDER_MINUTES) * 60.0),
            stems: Some(f64::from(DEFAULT_STEMS_MINUTES) * 60.0),
            transcribe: Some(f64::from(DEFAULT_TRANSCRIBE_MINUTES) * 60.0),
            diarize: Some(f64::from(DEFAULT_DIARIZE_MINUTES) * 60.0),
            import: Some(f64::from(DEFAULT_IMPORT_MINUTES) * 60.0),
            edit: Some(f64::from(DEFAULT_EDIT_MINUTES) * 60.0),
            download: Some(f64::from(DEFAULT_DOWNLOAD_GIB) * GIB),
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
            Meter::Import => self.import,
            Meter::Edit => self.edit,
            Meter::Download => self.download,
        }
    }
}

/// A charge that would go past the day's budget. Nothing was charged.
///
/// Its sentence is what the window shows: which limit, what is left and
/// when it resets. With a few minutes left it says they are not enough for
/// this work, since "2 of 120 minutes left" alone reads as if the work
/// should have run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverBudget {
    /// The meter that is out.
    pub meter: Meter,
    /// Seconds still left today.
    pub left: f64,
    /// The day's budget in seconds.
    pub budget: f64,
}

impl std::fmt::Display for OverBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, left, budget) = (self.meter.name(), self.left / 60.0, self.budget / 60.0);
        if left.round() < 1.0 {
            let used = if budget.round() == 1.0 {
                "the 1 minute is used".to_string()
            } else {
                format!("all {} are used", minutes(budget))
            };
            write!(
                f,
                "{name} {LIMIT_REACHED}: {used}; it resets at midnight UTC"
            )
        } else {
            write!(
                f,
                "{name} {LIMIT_REACHED}: {left:.0} of {} left, not enough for this; \
                 it resets at midnight UTC",
                minutes(budget)
            )
        }
    }
}

/// `n` whole minutes in words: "1 minute", "30 minutes".
pub fn minutes(n: f64) -> String {
    let n = n.round();
    if n == 1.0 {
        "1 minute".to_string()
    } else {
        format!("{n:.0} minutes")
    }
}

impl std::error::Error for OverBudget {}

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
            (Some(budget), Some(left)) if left <= 0.0 => {
                tools::counters::bump("refused_daily", meter.name());
                Err(OverBudget {
                    meter,
                    left,
                    budget,
                })
            }
            _ => Ok(()),
        }
    }

    /// [`Self::check`] with `grace` seconds past the day's budget: refused
    /// only once `user` has used the budget and the grace as well. For work
    /// that must keep working at zero within reason (drawing a lane, #1356).
    pub fn check_with_grace(&self, user: &str, meter: Meter, grace: f64) -> Result<(), OverBudget> {
        match self.budgets.of(meter) {
            Some(budget) if self.used(user, meter) >= budget + grace => Err(OverBudget {
                meter,
                left: 0.0,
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
        tools::counters::add("refunded_secs", meter.name(), secs.round() as u64);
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
                tools::counters::bump("daily_overran", meter.name());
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
        // Totals across every user, for the operator's log (#1358).
        tools::counters::bump("charges", meter.name());
        tools::counters::add("charged_secs", meter.name(), secs.round() as u64);
        Ok(budget.map(|b| (b - used - secs).max(0.0)))
    }

    /// Drops `user`'s day from memory, for an account being deleted: with
    /// their file removed ([`crate::admission::Admission::finish_delete`])
    /// nothing of their counts is left (the owner's choice on #1262).
    pub fn forget(&self, user: &str) {
        lock(&self.days).remove(user);
    }

    /// When today's counts start again: the next midnight UTC.
    pub fn resets_at(&self) -> DateTime<Utc> {
        let tomorrow = (self.now)().date_naive() + chrono::Days::new(1);
        tomorrow.and_time(chrono::NaiveTime::MIN).and_utc()
    }

    /// The body a refusal answers with (429): `{"error": text, "limit":
    /// meter, "used", "left", "budget"` in seconds, `"resetsAt"` RFC 3339}`.
    /// No `Retry-After`, which is what tells it from a request-rate 429.
    pub fn refusal_body(&self, user: &str, over: &OverBudget) -> Value {
        json!({
            "error": over.to_string(),
            "limit": over.meter.name(),
            "used": self.used(user, over.meter),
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
            .filter_map(|(k, v)| Some((Meter::from_file_key(k)?, v.as_f64()?)))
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
        // A deleted account's counts are never written again: a charge that
        // lands after its tombstone would leave a file the deletion has
        // already swept (#1262).
        if self
            .data
            .as_ref()
            .is_some_and(|data| data.tombstone(user).exists())
        {
            return;
        }
        let used: Map<String, Value> = day
            .used
            .iter()
            .map(|(m, s)| (m.file_key().to_owned(), json!(s)))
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

/// What counts a user's render time where it is spent: in the audio
/// engine, for every render the user's workspace makes (the window's
/// commands, compare, the agent's tools) and the track copies its tools
/// write, installed on each user's workspace when the registry makes it
/// (#1215, #1376).
pub struct UserRenderMeter {
    usage: Arc<UsageLedger>,
    user: String,
}

impl UserRenderMeter {
    /// `user`'s render meter over `usage`.
    pub fn new(usage: Arc<UsageLedger>, user: &str) -> Self {
        Self {
            usage,
            user: user.to_owned(),
        }
    }
}

impl audio_engine::meter::RenderMeter for UserRenderMeter {
    fn check(&self) -> Result<(), String> {
        self.usage
            .check(&self.user, Meter::Render)
            .map_err(|over| over.to_string())
    }

    fn left(&self) -> Option<f64> {
        self.usage.left(&self.user, Meter::Render)
    }

    fn record(&self, secs: f64) {
        self.usage.record(&self.user, Meter::Render, secs);
    }

    fn stopped(&self, left: f64) -> String {
        stopped_partway(left, self.usage.budgets().render.unwrap_or(0.0))
    }
}

/// The sentence for a render stopped partway because it used the `left`
/// seconds of a day's `budget` there were when it started. It carries
/// [`LIMIT_REACHED`], so the server answers it 429 with when the day
/// resets, as it does a render refused at the start.
pub fn stopped_partway(left: f64, budget: f64) -> String {
    format!(
        "render limit reached for today: this render was stopped partway, when it had used \
         the last {} of your {} of render time; it resets at midnight UTC",
        span(left),
        minutes(budget / 60.0)
    )
}

/// `secs` in words: whole minutes from a minute up, seconds below.
fn span(secs: f64) -> String {
    if secs >= 59.5 {
        return minutes(secs / 60.0);
    }
    match secs.round().max(1.0) {
        1.0 => "1 second".to_string(),
        n => format!("{n:.0} seconds"),
    }
}

/// How far past the day's editing minutes a user may still draw lanes
/// (#1356): ten minutes. A project opens at zero (a cold open of twenty
/// hour-long lanes holds a slot under a minute, measured), while drawing
/// cannot become unbounded free audio work: past it, a drawing is refused
/// like an edit, with when the day resets.
pub const DRAWING_GRACE_SECS: f64 = 600.0;

/// A user's editing minutes (#1340): the seconds the agent's tools, and the
/// lanes the window draws (#1356), hold an
/// edit slot, installed on each user's workspace when the registry makes it.
pub struct UserEditMeter {
    usage: Arc<UsageLedger>,
    user: String,
}

impl UserEditMeter {
    /// `user`'s editing meter over `usage`.
    pub fn new(usage: Arc<UsageLedger>, user: &str) -> Self {
        Self {
            usage,
            user: user.to_owned(),
        }
    }
}

impl tools::edit_slot::EditMeter for UserEditMeter {
    fn check(&self) -> Result<(), String> {
        self.usage
            .check(&self.user, Meter::Edit)
            .map_err(|over| over.to_string())
    }

    fn check_drawing(&self) -> Result<(), String> {
        self.usage
            .check_with_grace(&self.user, Meter::Edit, DRAWING_GRACE_SECS)
            .map_err(|over| over.to_string())
    }

    fn record(&self, secs: f64) {
        self.usage.record(&self.user, Meter::Edit, secs);
    }
}

/// The words every [`OverBudget`] sentence carries, by which a command
/// that failed on its render meter is told from one that failed otherwise.
pub const LIMIT_REACHED: &str = "limit reached for today";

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
            import: None,
            edit: None,
            download: None,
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
        assert_eq!(
            refused.to_string(),
            "render limit reached for today: 3 of 10 minutes left, not enough for this; \
             it resets at midnight UTC"
        );
        let out = ledger.check("dana", Meter::Render).unwrap_err();
        assert_eq!(
            out.to_string(),
            "render limit reached for today: all 10 minutes are used; it resets at midnight UTC"
        );
        let one = OverBudget {
            meter: Meter::Render,
            left: 0.0,
            budget: 60.0,
        };
        assert_eq!(
            one.to_string(),
            "render limit reached for today: the 1 minute is used; it resets at midnight UTC"
        );
        let one_left = OverBudget {
            meter: Meter::Render,
            left: 60.0,
            budget: 60.0,
        };
        assert_eq!(
            one_left.to_string(),
            "render limit reached for today: 1 of 1 minute left, not enough for this; \
             it resets at midnight UTC"
        );
        assert_eq!(minutes(1.0), "1 minute");
        assert_eq!(minutes(0.0), "0 minutes");
        assert_eq!(minutes(30.0), "30 minutes");
        let body = ledger.refusal_body("dana", &refused);
        assert_eq!(body["limit"], "render");
        assert_eq!(body["used"], 600.0, "what is used now");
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
        let over = ledger.check("dana", Meter::Render).unwrap_err();
        assert_eq!(
            ledger.refusal_body("dana", &over)["used"],
            90.0,
            "the real figure"
        );
    }

    #[test]
    fn drawing_works_past_the_editing_minutes_until_their_grace_is_used() {
        use tools::edit_slot::EditMeter;
        let clock = Fake::at(2026, 12, 21, 10);
        let budgets = Budgets {
            edit: Some(1800.0),
            download: None,
            ..render(1.0)
        };
        let ledger = Arc::new(UsageLedger::with_clock(budgets, None, clock.now()));
        let meter = UserEditMeter::new(Arc::clone(&ledger), "dana");
        ledger.record("dana", Meter::Edit, 1800.0);
        let edit = meter.check().unwrap_err();
        assert!(edit.contains("editing limit reached for today"), "{edit}");
        meter
            .check_drawing()
            .expect("a project still draws at zero");
        ledger.record("dana", Meter::Edit, DRAWING_GRACE_SECS - 1.0);
        meter.check_drawing().expect("inside the grace");
        ledger.record("dana", Meter::Edit, 1.0);
        let drawing = meter.check_drawing().unwrap_err();
        assert!(drawing.contains("it resets at midnight UTC"), "{drawing}");
        assert!(
            UserEditMeter::new(Arc::clone(&ledger), "eve")
                .check_drawing()
                .is_ok(),
            "another user's day is their own"
        );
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
    fn the_user_meter_records_render_time_and_refuses_at_zero() {
        use audio_engine::meter::RenderMeter;
        let clock = Fake::at(2026, 12, 21, 10);
        let ledger = Arc::new(UsageLedger::with_clock(render(1.0), None, clock.now()));
        let meter = UserRenderMeter::new(Arc::clone(&ledger), "dana");
        assert_eq!(meter.check(), Ok(()));
        assert_eq!(meter.left(), Some(60.0));
        meter.record(45.0);
        assert_eq!(meter.left(), Some(15.0), "what is left");
        meter.record(20.0);
        assert_eq!(
            ledger.used("dana", Meter::Render),
            65.0,
            "work already done is recorded past the allowance"
        );
        assert_eq!(meter.left(), Some(0.0));
        let refused = meter.check().unwrap_err();
        assert_eq!(
            refused,
            "render limit reached for today: the 1 minute is used; it resets at midnight UTC"
        );
        assert_eq!(
            meter.stopped(15.0),
            "render limit reached for today: this render was stopped partway, when it had \
             used the last 15 seconds of your 1 minute of render time; it resets at midnight UTC"
        );
        assert!(meter
            .stopped(300.0)
            .contains("the last 5 minutes of your 1 minute"));
        assert!(meter.stopped(0.4).contains("the last 1 second of"));
        clock.advance(Duration::days(1));
        assert_eq!(meter.left(), Some(60.0), "a new day starts afresh");
    }

    /// A usage file written before render time was counted (#1376) holds
    /// seconds of rendered *audio* under `render`. They are not read as
    /// seconds of work, which would lock out whoever exported an hour that
    /// day; the other meters are read back as before.
    #[test]
    fn a_usage_file_counting_rendered_audio_locks_no_one_out() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataRoot::new(dir.path());
        let clock = Fake::at(2026, 12, 21, 10);
        std::fs::create_dir_all(data.usage_file("dana").parent().unwrap()).unwrap();
        std::fs::write(
            data.usage_file("dana"),
            r#"{"day":"2026-12-21","used":{"render":7200.0,"stems":120.0}}"#,
        )
        .unwrap();
        let ledger = UsageLedger::with_clock(render(20.0), Some(data.clone()), clock.now());
        assert_eq!(ledger.used("dana", Meter::Render), 0.0);
        assert!(
            ledger.check("dana", Meter::Render).is_ok(),
            "not locked out"
        );
        assert_eq!(ledger.used("dana", Meter::Stems), 120.0, "the rest is read");
        ledger.record("dana", Meter::Render, 30.0);
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(data.usage_file("dana")).unwrap())
                .unwrap();
        assert_eq!(saved["used"]["render_time"], 30.0, "{saved}");
        assert!(saved["used"].get("render").is_none(), "{saved}");
        assert_eq!(ledger.status("dana")["render"]["used"], 30.0);
    }

    #[test]
    fn a_deleted_users_counts_are_forgotten_and_never_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataRoot::new(dir.path());
        let clock = Fake::at(2026, 12, 21, 10);
        let ledger = UsageLedger::with_clock(render(10.0), Some(data.clone()), clock.now());
        ledger.charge("dana", Meter::Render, 300.0).unwrap();
        ledger.charge("eve", Meter::Render, 60.0).unwrap();
        // The deletion writes the tombstone first and removes the file later.
        std::fs::create_dir_all(data.deleted_dir()).unwrap();
        std::fs::write(data.tombstone("dana"), b"0").unwrap();
        std::fs::remove_file(data.usage_file("dana")).unwrap();
        // A charge that was already under way lands now.
        ledger.record("dana", Meter::Render, 30.0);
        assert!(!data.usage_file("dana").exists(), "no file comes back");
        ledger.forget("dana");
        assert_eq!(ledger.used("dana", Meter::Render), 0.0, "nothing in memory");
        assert_eq!(
            ledger.used("eve", Meter::Render),
            60.0,
            "others keep theirs"
        );
        assert!(data.usage_file("eve").is_file());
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
