//! Heavy model jobs on a shared server: one at a time, in turn, with a
//! memory floor (ADR 0013 §9 rows 9b and 9c).
//!
//! `transcribe`, `diarize` and `separate_stems` run a model on the CPU for
//! seconds to minutes, and stem separation needs about 3 GB at its peak.
//! On the desktop that is the user's own computer and nothing here applies:
//! until a server calls [`configure_server`], [`MlPermit::acquire`] hands
//! back a permit at once and checks nothing, so the desktop behaves exactly
//! as it did.
//!
//! A server that hosts many users in one process configures it once at
//! launch, and then every model run (a cache miss: a cache hit runs no
//! model and takes no permit) first takes an [`MlPermit`]:
//!
//! 1. **Not too long.** A job whose estimated compute time, from the audio's
//!    length and [`MlJob::seconds_per_audio_minute`], is over
//!    [`ServerLimits::max_job`] is refused before it waits, with the longest
//!    audio this server takes. That bounds how long one job holds the
//!    permit, so one user cannot block everyone with a three-hour file.
//! 2. **In turn.** At most [`ServerLimits::jobs_at_once`] run in the
//!    process, and the rest wait first come, first served (a ticket queue,
//!    not a free-for-all on a `Condvar`), so a user who starts job after job
//!    still goes behind everyone already waiting. The waiter's progress strip
//!    says how many jobs are ahead, the Cancel button stops the wait, and a
//!    wait longer than [`ServerLimits::max_wait`] is refused with an answer
//!    that tells the user to try later.
//! 3. **Memory.** Once its turn comes, a job whose [`MemoryFloor`] is above
//!    the memory free right now is refused rather than started (the job
//!    before it has finished by then, so its memory is counted as free).
//!    Free memory is the container's when the process runs under a cgroup
//!    limit, v2 or v1 ([`available_bytes`]), because `/proc/meminfo` shows
//!    the host's.
//!
//! 4. **Each user's daily allowance** (#1189). Where the server scoped an
//!    [`MlMeter`] around the call ([`scoped_meter`], which the dispatcher does
//!    for its workspace: `ToolDispatcher::set_ml_meter`), the audio's length
//!    is charged to it before the job waits, so a user cannot queue past
//!    their allowance. A job that is refused, cancelled or fails is refunded
//!    when its permit drops; one that finishes is kept by
//!    [`MlPermit::commit`].
//!
//! [`stems_possible`] says whether stem separation can ever run here (the
//! machine's whole memory is under the stems floor), for the server to show
//! it as off rather than let every call be refused.
//!
//! The numbers are measured, not guessed: the peaks in [`MemoryFloor`] and
//! the speeds in [`MlJob::seconds_per_audio_minute`] come from the ML
//! workflow on GitHub's 4 vCPU runner (`docs/agents/ml-models.md`, PR 1169
//! and the slower second run), and a smaller server is slower, which is why
//! the time limit is an estimate with room in it.
//!
//! Who supplies the models also changes on a server: there is no Settings
//! row for a user to press Download on, so [`models_are_the_operators`] tells
//! the tools to say the feature is not set up on this server instead.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// A heavy model job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MlJob {
    /// `transcribe`: Whisper base.
    Transcribe,
    /// `diarize`: pyannote segmentation and WeSpeaker voiceprints.
    Diarize,
    /// `separate_stems`: HT-Demucs.
    Stems,
}

impl MlJob {
    /// What an answer calls it at the start of a sentence.
    pub fn what(self) -> &'static str {
        match self {
            Self::Transcribe => "Transcription",
            Self::Diarize => "Speaker diarization",
            Self::Stems => "Stem separation",
        }
    }

    /// The tool that runs it.
    pub fn tool(self) -> &'static str {
        match self {
            Self::Transcribe => "transcribe",
            Self::Diarize => "diarize",
            Self::Stems => "separate_stems",
        }
    }

    /// Seconds of compute per minute of audio, from the slower of two runs
    /// on the 4 vCPU runner: transcription 3.67 and diarization 13.37 (the
    /// first run measured 1.74 and 4.99), stem separation about 37 (1.6x
    /// realtime, `docs/agents/ml-models.md`) rounded up to 40.
    pub fn seconds_per_audio_minute(self) -> f64 {
        match self {
            Self::Transcribe => 3.67,
            Self::Diarize => 13.37,
            Self::Stems => 40.0,
        }
    }

    /// How long a job on `audio_sec` of audio is expected to run.
    pub fn estimate(self, audio_sec: f64) -> Duration {
        Duration::from_secs_f64((audio_sec.max(0.0) / 60.0) * self.seconds_per_audio_minute())
    }

    /// The longest audio whose estimate fits in `budget`.
    pub fn max_audio(self, budget: Duration) -> Duration {
        Duration::from_secs_f64(budget.as_secs_f64() / self.seconds_per_audio_minute() * 60.0)
    }
}

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

/// The free memory each job needs before it starts, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryFloor {
    /// Bytes free before a transcription starts.
    pub transcribe: u64,
    /// Bytes free before a diarization starts.
    pub diarize: u64,
    /// Bytes free before a stem separation starts.
    pub stems: u64,
}

impl MemoryFloor {
    /// The measured peaks with room: transcription peaked at 816 MiB and
    /// diarization at 386 MiB (PR 1169), stem separation at 2.7 to 3.0 GB with
    /// the track's own copy on top (`docs/agents/ml-models.md`, which says a
    /// computer with less than about 4 GB free cannot run it).
    pub const MEASURED: Self = Self {
        transcribe: GIB,
        diarize: 512 * MIB,
        stems: 4 * GIB,
    };

    /// The floor for `job`.
    pub fn of(&self, job: MlJob) -> u64 {
        match job {
            MlJob::Transcribe => self.transcribe,
            MlJob::Diarize => self.diarize,
            MlJob::Stems => self.stems,
        }
    }
}

/// How a server runs heavy jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerLimits {
    /// Jobs running at once in the process.
    pub jobs_at_once: usize,
    /// The longest a job waits for its turn before it is refused.
    pub max_wait: Duration,
    /// The longest a job may be expected to run; longer audio is refused.
    pub max_job: Duration,
    /// The free memory each job needs, or `None` to start jobs whatever is
    /// free (a developer's server).
    pub memory_floor: Option<MemoryFloor>,
    /// Jobs that may wait for a place at once; one more is refused at once.
    /// Each waiting job holds its decoded audio, so this bounds the memory
    /// the line itself takes.
    pub max_waiting: usize,
}

impl Default for ServerLimits {
    /// One job at a time: renders showed that two at once run no faster and
    /// use twice the memory (ADR 0011), and the server is small. Ten minutes
    /// to wait and ten minutes a job: at the measured speeds, stems from up
    /// to 15 minutes of audio, diarization of 44 minutes, transcription of
    /// over two hours.
    fn default() -> Self {
        Self {
            jobs_at_once: 1,
            max_wait: Duration::from_secs(10 * 60),
            max_job: Duration::from_secs(10 * 60),
            memory_floor: Some(MemoryFloor::MEASURED),
            max_waiting: DEFAULT_MAX_WAITING,
        }
    }
}

/// Jobs that may wait at once unless the operator says otherwise: with one
/// turn at a time per user, four people in line behind the running job.
pub const DEFAULT_MAX_WAITING: usize = 4;

/// Why a job was not started. Nothing was changed in any of these cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The audio is longer than this server takes for the job.
    TooLong {
        audio: Duration,
        max_audio: Duration,
    },
    /// The audio is longer than this server takes for the job, found while
    /// decoding it (the decode stops at the limit, so its length is not
    /// known).
    LongerThan { max_audio: Duration },
    /// Other jobs held every place for the whole wait.
    Busy { waited: Duration },
    /// Less memory is free than the job needs.
    LowMemory { needed: u64, available: u64 },
    /// The machine's whole memory is less than the job needs, so it can
    /// never run here.
    TooSmall { needed: u64, total: u64 },
    /// [`ServerLimits::max_waiting`] jobs were already waiting.
    LineFull { waiting: usize },
    /// The user pressed Cancel while the job waited.
    Cancelled,
    /// The job ran for [`OVERRUN_FACTOR`] times the server's `max_job` and was
    /// stopped ([`MlPermit::overran`]).
    Overran { limit: Duration },
    /// The audio is more than is left of the user's allowance for today.
    OverAllowance {
        audio: Duration,
        used: Duration,
        allowance: Duration,
    },
}

impl Refusal {
    /// What the agent is told. It names no path and gives the user something
    /// to do; the agent is told not to retry on its own, because a retry loop
    /// is exactly what a busy server does not need.
    pub fn answer(&self, job: MlJob) -> String {
        let (what, tool) = (job.what(), job.tool());
        match self {
            Self::TooLong { audio, max_audio } => format!(
                "{what} on this server takes up to {} of audio at a time, and this audio is {}. \
                 Nothing was changed. Tell the user, and offer to run it on a shorter section \
                 instead; do not call {tool} on the whole audio again.",
                minutes(max_audio.as_secs_f64()),
                minutes(audio.as_secs_f64()),
            ),
            Self::LongerThan { max_audio } => format!(
                "{what} on this server takes up to {} of audio at a time, and this audio is \
                 longer. Nothing was changed. Tell the user, and offer to run it on a shorter \
                 section instead; do not call {tool} on the whole audio again.",
                minutes(max_audio.as_secs_f64()),
            ),
            Self::Busy { waited } => format!(
                "{what} did not start: this server runs one audio job at a time, and other jobs \
                 kept it busy for the {} it waited. Nothing was changed. Tell the user the server \
                 is busy and to try again in a few minutes; do not call {tool} again until they \
                 ask.",
                minutes(waited.as_secs_f64()),
            ),
            Self::LowMemory { needed, available } => format!(
                "{what} did not start: it needs about {} of free memory, and the server has {} \
                 free right now. Nothing was changed. Tell the user the server is short of memory \
                 and to try again later; do not call {tool} again until they ask.",
                gigabytes(*needed),
                gigabytes(*available),
            ),
            Self::TooSmall { needed, total } => format!(
                "{what} is not available on this server: it needs about {} of memory, and the \
                 server has {} in all. Nothing was changed. Tell the user it cannot run here; do \
                 not call {tool} again in this conversation.",
                gigabytes(*needed),
                gigabytes(*total),
            ),
            Self::LineFull { waiting } => format!(
                "{what} did not start: this server runs one audio job at a time, and {waiting} \
                 jobs are already waiting for it. Nothing was changed. Tell the user the server \
                 is busy and to try again in a few minutes; do not call {tool} again until they \
                 ask."
            ),
            Self::Cancelled => format!(
                "{what} was cancelled by the user while it waited for its turn on the server. \
                 Nothing was changed. Do not run it again unless they ask."
            ),
            Self::Overran { limit } => format!(
                "{what} was stopped after {}, about twice as long as this audio should take on \
                 this server, so that it did not keep everyone else waiting. Nothing was changed. \
                 It counts against the user's daily allowance, because it held the server for \
                 that long. Tell the user the server is too slow for it right now and a shorter \
                 section may work; do not call {tool} again unless they ask.",
                minutes(limit.as_secs_f64()),
            ),
            Self::OverAllowance {
                audio,
                used,
                allowance,
            } => format!(
                "{what} on this server is limited to {} of audio a day for each person. {} of \
                 that is used today, and this audio is {}. Nothing was changed. Tell the user; \
                 the allowance starts again at midnight UTC, and a shorter section may still fit \
                 in what is left. Do not call {tool} again unless they ask.",
                minutes(allowance.as_secs_f64()),
                minutes(used.as_secs_f64()),
                minutes(audio.as_secs_f64()),
            ),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong { .. } => f.write_str("the audio is too long for this server"),
            Self::LongerThan { .. } => f.write_str("the audio is too long for this server"),
            Self::Busy { .. } => f.write_str("the server was busy"),
            Self::LowMemory { .. } => f.write_str("the server is short of memory"),
            Self::TooSmall { .. } => f.write_str("the server is too small for it"),
            Self::LineFull { .. } => f.write_str("too many jobs were waiting"),
            Self::Cancelled => f.write_str("cancelled while waiting"),
            Self::Overran { .. } => f.write_str("stopped for running too long"),
            Self::OverAllowance { .. } => f.write_str("over the daily allowance"),
        }
    }
}

// ---------------------------------------------------------------------
// Each user's allowance
// ---------------------------------------------------------------------

/// Why a charge was refused: what was used today and the day's allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverAllowance {
    pub used: Duration,
    pub allowance: Duration,
}

/// One user's daily allowance of audio for heavy jobs, kept by the server
/// (outside the workspace, so an evicted workspace or a restart does not
/// reset it). `charge` takes all of `audio` or nothing.
///
/// A job is charged in full when it is admitted. What is given back when it
/// does not finish follows [`refund_for`]: all of it if the model never
/// started, otherwise the share of the job's expected run time it did not
/// use, so a job cancelled or failed near its end costs what it held the
/// server's one place for.
pub trait MlMeter: Send + Sync {
    /// Charge `audio` of `job`, or refuse with nothing charged.
    fn charge(&self, job: MlJob, audio: Duration) -> Result<(), OverAllowance>;
    /// Give back `audio` of a charge made at `charged_at`. A meter that
    /// counts by day gives nothing back once that day is over.
    fn refund(&self, job: MlJob, audio: Duration, charged_at: std::time::SystemTime);
}

/// What a job that did not finish gets back of its `audio` charge: all of
/// it when the model never `ran`, otherwise the share of `expected` run
/// time it did not use; what is kept rounds up to a whole second of audio,
/// so a job that started always keeps at least one second. A job that ran its
/// expected time or longer (an overrun among them) gets nothing back.
pub fn refund_for(audio: Duration, ran: Option<Duration>, expected: Duration) -> Duration {
    let Some(ran) = ran else {
        return audio;
    };
    let used = if expected.is_zero() {
        1.0
    } else {
        (ran.as_secs_f64() / expected.as_secs_f64()).min(1.0)
    };
    let kept = Duration::from_secs((audio.as_secs_f64() * used).ceil() as u64).min(audio);
    audio.saturating_sub(kept)
}

thread_local! {
    static METER: std::cell::RefCell<Option<Arc<dyn MlMeter>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` with `meter` charged for the heavy jobs it starts on this thread.
/// Nests, and restores the scope before it afterwards, also on a panic.
pub fn scoped_meter<R>(meter: &Arc<dyn MlMeter>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<dyn MlMeter>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            METER.with(|m| *m.borrow_mut() = previous);
        }
    }
    let previous = METER.with(|m| m.borrow_mut().replace(Arc::clone(meter)));
    let _restore = Restore(previous);
    f()
}

fn current_meter() -> Option<Arc<dyn MlMeter>> {
    METER.with(|m| m.borrow().clone())
}

/// A charge held by a permit until the job finishes or does not.
struct Charge {
    meter: Arc<dyn MlMeter>,
    job: MlJob,
    audio: Duration,
    charged_at: std::time::SystemTime,
    /// The job's estimated run time ([`MlJob::estimate`]).
    expected: Duration,
    /// When the model was let start: set once the permit is handed out.
    started: Option<Instant>,
}

/// `sec` as whole minutes, or seconds under two minutes.
fn minutes(sec: f64) -> String {
    if sec < 120.0 {
        format!("{} seconds", sec.round() as u64)
    } else {
        format!("{} minutes", (sec / 60.0).floor() as u64)
    }
}

/// `bytes` in gigabytes, one decimal.
fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / GIB as f64)
}

// ---------------------------------------------------------------------
// The gate
// ---------------------------------------------------------------------

/// The free memory now, in bytes, or `None` where it cannot be read.
pub type ReadAvailable = fn() -> Option<u64>;

#[derive(Debug, Default)]
struct Queue {
    /// Jobs holding a place.
    running: usize,
    /// Tickets waiting, first come first.
    waiting: VecDeque<u64>,
    next_ticket: u64,
}

struct Inner {
    limits: ServerLimits,
    available: ReadAvailable,
    total: ReadAvailable,
    queue: Mutex<Queue>,
    turn: Condvar,
}

/// The limits and the queue of one process. The server's is the one
/// [`configure_server`] installs; tests make their own.
#[derive(Clone)]
pub struct MlGate(Arc<Inner>);

impl fmt::Debug for MlGate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MlGate")
            .field("limits", &self.0.limits)
            .finish_non_exhaustive()
    }
}

/// The queue as it stands: jobs holding a place and jobs waiting for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueState {
    /// Jobs holding a place now (at most one on a server).
    pub running: usize,
    /// Jobs waiting for a place, in arrival order.
    pub waiting: usize,
}

/// How many times its `max_job` a job may run before it is stopped. The
/// estimate comes from the slower of two runs on one runner type, and runs
/// of the same runner differed by 2 to 3 times, so twice the limit leaves
/// the estimate's own room and then stops a job that has gone wrong.
pub const OVERRUN_FACTOR: u32 = 2;

/// How often a waiter wakes to read its Cancel switch and the clock.
const POLL: Duration = Duration::from_millis(200);

impl MlGate {
    /// A gate with `limits`, reading free memory with `available`. The
    /// machine's whole memory is taken as unknown.
    pub fn new(limits: ServerLimits, available: ReadAvailable) -> Self {
        Self::with_total(limits, available, || None)
    }

    /// [`Self::new`], reading the machine's whole memory with `total`, so a
    /// job that can never fit is refused before it charges or waits.
    pub fn with_total(
        limits: ServerLimits,
        available: ReadAvailable,
        total: ReadAvailable,
    ) -> Self {
        Self(Arc::new(Inner {
            limits: ServerLimits {
                jobs_at_once: limits.jobs_at_once.max(1),
                ..limits
            },
            available,
            total,
            queue: Mutex::new(Queue::default()),
            turn: Condvar::new(),
        }))
    }

    /// The limits it was made with.
    pub fn limits(&self) -> ServerLimits {
        self.0.limits
    }

    /// The queue as it stands now.
    pub fn state(&self) -> QueueState {
        let queue = self.lock();
        QueueState {
            running: queue.running,
            waiting: queue.waiting.len(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        // The queue only changes under the lock: poisoning is ignored.
        self.0.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Wait for a place for `job` on `audio_sec` of audio. `cancelled` is read
    /// while it waits; `waiting(ahead)` is told how many jobs are ahead each
    /// time that changes, and not at all when the place is free at once.
    pub fn acquire(
        &self,
        job: MlJob,
        audio_sec: f64,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<MlPermit, Refusal> {
        self.acquire_charging(job, audio_sec, None, cancelled, waiting)
    }

    /// [`Self::acquire`], charging `meter` (when given) for the audio before
    /// the job waits. The charge is refunded if the job is refused here or
    /// its permit drops without [`MlPermit::commit`].
    pub fn acquire_charging(
        &self,
        job: MlJob,
        audio_sec: f64,
        meter: Option<Arc<dyn MlMeter>>,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<MlPermit, Refusal> {
        self.acquire_resident(job, audio_sec, 0, meter, cancelled, waiting)
    }

    /// [`Self::acquire_charging`] for a job whose model already holds
    /// `resident` bytes in this process (kept loaded from an earlier run).
    /// The floor is a cold start's peak, model load included, so the model's
    /// own bytes are taken off it rather than counted twice.
    pub fn acquire_resident(
        &self,
        job: MlJob,
        audio_sec: f64,
        resident: u64,
        meter: Option<Arc<dyn MlMeter>>,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<MlPermit, Refusal> {
        let limits = self.0.limits;
        let audio = Duration::from_secs_f64(audio_sec.max(0.0));
        if job.estimate(audio_sec) > limits.max_job {
            return Err(Refusal::TooLong {
                audio,
                max_audio: job.max_audio(limits.max_job),
            });
        }
        if let Some(floor) = limits.memory_floor {
            let needed = floor.of(job);
            if let Some(total) = (self.0.total)() {
                if total < needed {
                    return Err(Refusal::TooSmall { needed, total });
                }
            }
        }
        let charge = match meter {
            Some(meter) => match meter.charge(job, audio) {
                Ok(()) => Some(Charge {
                    meter,
                    job,
                    audio,
                    charged_at: std::time::SystemTime::now(),
                    expected: job.estimate(audio_sec),
                    started: None,
                }),
                Err(over) => {
                    return Err(Refusal::OverAllowance {
                        audio,
                        used: over.used,
                        allowance: over.allowance,
                    })
                }
            },
            None => None,
        };
        // From here on, dropping `pending` refunds the charge.
        let pending = MlPermit {
            gate: None,
            charge,
            deadline: None,
        };

        let started = Instant::now();
        let mut queue = self.lock();
        let free_now = queue.waiting.is_empty() && queue.running < limits.jobs_at_once;
        if !free_now && queue.waiting.len() >= limits.max_waiting {
            let waiting = queue.waiting.len();
            drop(queue);
            return Err(Refusal::LineFull { waiting });
        }
        let ticket = queue.next_ticket;
        queue.next_ticket += 1;
        queue.waiting.push_back(ticket);
        let mut told: Option<usize> = None;
        loop {
            let position = queue
                .waiting
                .iter()
                .position(|t| *t == ticket)
                .expect("a waiting ticket stays in the queue until it leaves");
            if position == 0 && queue.running < limits.jobs_at_once {
                queue.waiting.pop_front();
                queue.running += 1;
                break;
            }
            let ahead = position + queue.running;
            if told != Some(ahead) {
                told = Some(ahead);
                // Not under the lock: the callback reports progress.
                drop(queue);
                waiting(ahead);
                queue = self.lock();
                continue;
            }
            let waited = started.elapsed();
            let refusal = if cancelled() {
                Some(Refusal::Cancelled)
            } else if waited >= limits.max_wait {
                Some(Refusal::Busy { waited })
            } else {
                None
            };
            if let Some(refusal) = refusal {
                queue.waiting.retain(|t| *t != ticket);
                drop(queue);
                // The job behind this one may be next now.
                self.0.turn.notify_all();
                return Err(refusal);
            }
            let wait = POLL.min(limits.max_wait - waited);
            queue = self
                .0
                .turn
                .wait_timeout(queue, wait)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        drop(queue);
        // This job's place is held, so nothing else of ours is running: what
        // is free now is what it will have.
        let mut permit = pending;
        permit.gate = Some(self.clone());
        let limit = limits.max_job.saturating_mul(OVERRUN_FACTOR);
        permit.deadline = Instant::now().checked_add(limit).map(|at| (at, limit));
        if let Some(floor) = limits.memory_floor {
            let needed = floor.of(job).saturating_sub(resident);
            match (self.0.available)() {
                Some(available) if available < needed => {
                    drop(permit);
                    return Err(Refusal::LowMemory { needed, available });
                }
                Some(_) => {}
                None => tracing::warn!(
                    job = job.tool(),
                    "free memory could not be read; starting the job without the memory floor"
                ),
            }
        }
        // From here the model runs: a job that stops short pays for the
        // time it held the place (`refund_for`).
        if let Some(charge) = permit.charge.as_mut() {
            charge.started = Some(Instant::now());
        }
        Ok(permit)
    }

    fn release(&self) {
        let mut queue = self.lock();
        queue.running = queue.running.saturating_sub(1);
        drop(queue);
        self.0.turn.notify_all();
    }
}

/// A place to run one heavy job, released on drop (so also on a panic or an
/// early return), with the user's charge for it, refunded on drop unless the
/// job [`commit`](Self::commit)s it. On the desktop it holds nothing.
#[must_use = "the place is released when this is dropped"]
pub struct MlPermit {
    gate: Option<MlGate>,
    charge: Option<Charge>,
    /// When the job has run for twice its server's `max_job` and is stopped,
    /// and that time.
    deadline: Option<(Instant, Duration)>,
}

impl fmt::Debug for MlPermit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MlPermit")
            .field("holds_a_place", &self.gate.is_some())
            .field("charged", &self.charge.as_ref().map(|c| c.audio))
            .finish()
    }
}

impl MlPermit {
    /// The place for `job` on `audio_sec` of audio under the server's limits,
    /// or at once with no checks where no server configured any (the desktop,
    /// the CLI, `edytlab-mcp`). See [`MlGate::acquire`].
    pub fn acquire(
        job: MlJob,
        audio_sec: f64,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<Self, Refusal> {
        Self::acquire_resident(job, audio_sec, 0, cancelled, waiting)
    }

    /// [`Self::acquire`] for a job whose model already holds `resident`
    /// bytes in this process; see [`MlGate::acquire_resident`].
    pub fn acquire_resident(
        job: MlJob,
        audio_sec: f64,
        resident: u64,
        cancelled: &dyn Fn() -> bool,
        waiting: &dyn Fn(usize),
    ) -> Result<Self, Refusal> {
        match SERVER.get() {
            Some(gate) => gate.acquire_resident(
                job,
                audio_sec,
                resident,
                current_meter(),
                cancelled,
                waiting,
            ),
            None => Ok(Self {
                gate: None,
                charge: None,
                deadline: None,
            }),
        }
    }

    /// Whether the job has run for [`OVERRUN_FACTOR`] times its server's
    /// `max_job`. The tool reads it with its Cancel switch and stops, so a
    /// job that runs far slower than estimated (a busy or slower machine)
    /// cannot hold the one place for everyone; the answer is then
    /// [`Refusal::Overran`]. Never on the desktop.
    pub fn overran(&self) -> bool {
        self.overrun().is_some()
    }

    /// [`Refusal::Overran`] once [`Self::overran`], for the tool's answer.
    pub fn overrun(&self) -> Option<Refusal> {
        self.deadline
            .filter(|(at, _)| Instant::now() >= *at)
            .map(|(_, limit)| Refusal::Overran { limit })
    }

    /// The job finished: keep the user's charge for it.
    pub fn commit(&mut self) {
        self.charge = None;
    }
}

impl Drop for MlPermit {
    fn drop(&mut self) {
        if let Some(charge) = self.charge.take() {
            let back = refund_for(
                charge.audio,
                charge.started.map(|at| at.elapsed()),
                charge.expected,
            );
            if !back.is_zero() {
                charge.meter.refund(charge.job, back, charge.charged_at);
            }
        }
        if let Some(gate) = self.gate.take() {
            gate.release();
        }
    }
}

static SERVER: OnceLock<MlGate> = OnceLock::new();

/// Run heavy jobs under `limits` in this process, reading free memory with
/// [`available_bytes`], and say that the models are the operator's
/// ([`models_are_the_operators`]). Once, at launch, by the server only.
/// Returns `false` if it was configured already, and keeps the first.
pub fn configure_server(limits: ServerLimits) -> bool {
    SERVER
        .set(MlGate::with_total(limits, available_bytes, total_bytes))
        .is_ok()
}

/// The longest audio this server takes for `job`, or `None` where no server
/// configured limits (the desktop). A tool decodes no more than this
/// ([`crate::tool::local_model::decode_for`]), so a far longer file is
/// turned down without being decoded whole.
pub fn server_max_audio(job: MlJob) -> Option<Duration> {
    SERVER
        .get()
        .map(|gate| job.max_audio(gate.limits().max_job))
}

/// The server's queue as it stands, for a status report; `None` where no
/// server configured limits (the desktop).
pub fn queue_state() -> Option<QueueState> {
    SERVER.get().map(MlGate::state)
}

/// Whether the models are provided by whoever runs this process (a server)
/// rather than downloaded by its user in Settings (the desktop). The tools'
/// answers for a missing or broken model follow it.
pub fn models_are_the_operators() -> bool {
    SERVER.get().is_some()
}

/// Whether stem separation can ever run in this process: always on the
/// desktop; on a server, unless the machine's whole memory (the container's
/// limit, when there is one) is under the stems floor. Read once.
pub fn stems_possible() -> bool {
    static POSSIBLE: OnceLock<bool> = OnceLock::new();
    *POSSIBLE.get_or_init(|| {
        let floor = SERVER
            .get()
            .and_then(|gate| gate.limits().memory_floor)
            .map(|floor| floor.stems);
        possible_with(floor, total_bytes())
    })
}

/// [`stems_possible`] with its inputs passed in: no floor, or a total that
/// cannot be read, does not rule it out.
fn possible_with(floor: Option<u64>, total: Option<u64>) -> bool {
    match (floor, total) {
        (Some(floor), Some(total)) => total >= floor,
        _ => true,
    }
}

// ---------------------------------------------------------------------
// Memory
// ---------------------------------------------------------------------

/// The memory free now, in bytes: the smaller of the system's `MemAvailable`
/// and what the process's cgroup limit leaves (v2, or v1's memory
/// controller). `None` off Linux and where neither can be read.
pub fn available_bytes() -> Option<u64> {
    available_from(
        read("/proc/meminfo").as_deref(),
        read("/proc/self/cgroup").as_deref(),
        SYS_FS_CGROUP,
    )
}

/// The machine's whole memory, in bytes: the smaller of `MemTotal` and the
/// process's cgroup limit (v2, or v1's memory controller). `None` off Linux
/// and where neither can be read.
pub fn total_bytes() -> Option<u64> {
    total_bytes_and_source().map(|(bytes, _)| bytes)
}

/// [`total_bytes`] and which figure it is, so a server can log where its
/// memory budget came from.
pub fn total_bytes_and_source() -> Option<(u64, MemorySource)> {
    total_and_source_from(
        read("/proc/meminfo").as_deref(),
        read("/proc/self/cgroup").as_deref(),
        SYS_FS_CGROUP,
    )
}

/// Which figure [`total_bytes_and_source`] read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemorySource {
    /// `MemTotal`: no cgroup limit below it was visible. Inside a container
    /// this can be the host's memory, since a limit on a group above the
    /// container may not be seen (cgroup v2, or no memory controller mounted).
    Machine,
    /// A cgroup v2 `memory.max`.
    CgroupV2,
    /// A cgroup v1 memory controller's limit, its own or one above it.
    CgroupV1,
}

impl MemorySource {
    /// Where the figure came from, for a log line.
    pub fn what(self) -> &'static str {
        match self {
            MemorySource::Machine => "the machine's memory",
            MemorySource::CgroupV2 => "the cgroup v2 memory limit",
            MemorySource::CgroupV1 => "the cgroup v1 memory limit",
        }
    }
}

const SYS_FS_CGROUP: &str = "/sys/fs/cgroup";

/// [`available_bytes`] from the text of `/proc/meminfo` and
/// `/proc/self/cgroup`, with the cgroup file systems under `sys`.
fn available_from(meminfo: Option<&str>, cgroups: Option<&str>, sys: &str) -> Option<u64> {
    let system = meminfo.and_then(|text| meminfo_field(text, "MemAvailable"));
    // A limit can sit on any group above the process's own (a systemd slice
    // with `MemoryMax=`, a pod), so every level counts and the tightest wins.
    let cgroup = memory_groups(cgroups.unwrap_or_default(), sys)
        .into_iter()
        .filter_map(|(dir, files)| {
            let stat = read(&format!("{dir}/memory.stat")).unwrap_or_default();
            let limit = group_limit(&dir, files, &stat)?;
            let current = read(&format!("{dir}/{}", files.current))?;
            cgroup_available(limit, &current, &stat, files.inactive_file)
        })
        .min();
    smaller(system, cgroup)
}

/// [`total_bytes`] from the text of `/proc/meminfo` and `/proc/self/cgroup`,
/// with the cgroup file systems under `sys`.
#[cfg(test)]
fn total_from(meminfo: Option<&str>, cgroups: Option<&str>, sys: &str) -> Option<u64> {
    total_and_source_from(meminfo, cgroups, sys).map(|(bytes, _)| bytes)
}

/// [`total_bytes_and_source`] from the text of `/proc/meminfo` and
/// `/proc/self/cgroup`, with the cgroup file systems under `sys`.
fn total_and_source_from(
    meminfo: Option<&str>,
    cgroups: Option<&str>,
    sys: &str,
) -> Option<(u64, MemorySource)> {
    let system = meminfo
        .and_then(|text| meminfo_field(text, "MemTotal"))
        .map(|bytes| (bytes, MemorySource::Machine));
    let cgroup = memory_groups(cgroups.unwrap_or_default(), sys)
        .into_iter()
        .filter_map(|(dir, files)| {
            let stat = read(&format!("{dir}/memory.stat")).unwrap_or_default();
            group_limit(&dir, files, &stat).map(|bytes| (bytes, files.source))
        })
        .min_by_key(|(bytes, _)| *bytes);
    match (system, cgroup) {
        // A cgroup's figure stands only when it is below the machine's: v1's
        // "no limit" is a number near 2^63.
        (Some(system), Some(cgroup)) if cgroup.0 < system.0 => Some(cgroup),
        (Some(system), _) => Some(system),
        (None, cgroup) => cgroup,
    }
}

/// A group's memory limit: its own limit file, or, in v1, the tighter
/// `hierarchical_memory_limit` its `memory.stat` gives for every group above
/// it. A container on v1 sees only its own group, so a limit set on a parent
/// (`--cgroup-parent`, a slice with a limit) is visible there alone.
fn group_limit(dir: &str, files: &MemoryFiles, stat: &str) -> Option<u64> {
    let own = read(&format!("{dir}/{}", files.max)).and_then(|max| cgroup_limit(&max));
    let above = files
        .hierarchical_limit
        .and_then(|key| stat_field(stat, key));
    match (own, above) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn smaller(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// The names of a cgroup's memory files: v2's, or v1's memory controller's
/// (https://docs.kernel.org/admin-guide/cgroup-v1/memory.html). Docker on a
/// cgroup v1 host shows a container's `mem_limit` only in v1's files, so a
/// server that read v2's alone saw the host's whole memory there.
struct MemoryFiles {
    /// The limit; v2 writes `max` for none, v1 a number near 2^63, which the
    /// smaller-of with the system's figure turns into the system's.
    max: &'static str,
    /// What the group uses now.
    current: &'static str,
    /// The `memory.stat` line of the inactive file cache the kernel reclaims
    /// first; v1's `total_` one counts the groups below too, as v2's does.
    inactive_file: &'static str,
    /// The `memory.stat` line of the tightest limit at or above the group,
    /// where the hierarchy has one (v1's `hierarchical_memory_limit`; v2 has
    /// none, so a v2 container cannot see a parent's limit).
    hierarchical_limit: Option<&'static str>,
    /// Which hierarchy these files belong to.
    source: MemorySource,
}

const V2: MemoryFiles = MemoryFiles {
    max: "memory.max",
    current: "memory.current",
    inactive_file: "inactive_file ",
    hierarchical_limit: None,
    source: MemorySource::CgroupV2,
};

const V1: MemoryFiles = MemoryFiles {
    max: "memory.limit_in_bytes",
    current: "memory.usage_in_bytes",
    inactive_file: "total_inactive_file ",
    hierarchical_limit: Some("hierarchical_memory_limit "),
    source: MemorySource::CgroupV1,
};

/// Every cgroup whose memory limit holds this process, from the text of
/// `/proc/self/cgroup`: its v2 group (the `0::<path>` line) and each group
/// above it, and the same for its v1 memory controller (the
/// `<n>:...memory...:<path>` line), with the file names each uses. A hybrid
/// host has both lines; the one that has no limit files reads as nothing.
fn memory_groups(proc_self_cgroup: &str, sys: &str) -> Vec<(String, &'static MemoryFiles)> {
    let mut groups = Vec::new();
    if let Some(dir) = cgroup_dir_from(proc_self_cgroup, sys) {
        groups.extend(cgroup_levels(&dir, sys).into_iter().map(|d| (d, &V2)));
    }
    if let Some(dir) = cgroup_v1_memory_dir_from(proc_self_cgroup, sys) {
        let root = format!("{sys}/memory");
        groups.extend(cgroup_levels(&dir, &root).into_iter().map(|d| (d, &V1)));
    }
    groups
}

/// The directory of this process's cgroup v2 under `sys`, from the
/// `0::<path>` line of `/proc/self/cgroup`.
fn cgroup_dir_from(proc_self_cgroup: &str, sys: &str) -> Option<String> {
    let path = proc_self_cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?
        .trim();
    // Inside a cgroup namespace (a container) the path is "/", and the files
    // are the container's own at the root.
    Some(format!("{sys}{}", path.trim_end_matches('/')))
}

/// The directory of this process's group in the cgroup v1 memory controller
/// under `sys`, from the `<n>:<controllers>:<path>` line naming `memory`.
/// Docker on v1 shows the host's path (`/docker/<id>`) here but mounts the
/// container's own group at the controller's root, so the path's own
/// directory may not exist and the root, among the levels, is the one read.
fn cgroup_v1_memory_dir_from(proc_self_cgroup: &str, sys: &str) -> Option<String> {
    let path = proc_self_cgroup.lines().find_map(|line| {
        let mut parts = line.splitn(3, ':');
        let (_, controllers, path) = (parts.next()?, parts.next()?, parts.next()?);
        controllers
            .split(',')
            .any(|c| c == "memory")
            .then_some(path)
    })?;
    Some(format!("{sys}/memory{}", path.trim().trim_end_matches('/')))
}

/// `leaf` and each group above it, up to `root`. The host's root has no
/// limit file and reads as nothing; inside a container the root is the
/// container's own group.
fn cgroup_levels(leaf: &str, root: &str) -> Vec<String> {
    let mut levels = Vec::new();
    let mut dir = leaf.trim_end_matches('/');
    while dir.len() > root.len() && dir.starts_with(root) {
        levels.push(dir.to_string());
        match dir.rfind('/') {
            Some(i) => dir = &dir[..i],
            None => break,
        }
    }
    levels.push(root.to_string());
    levels
}

/// A `<key>: <n> kB` line of `/proc/meminfo`, in bytes.
fn meminfo_field(meminfo: &str, key: &str) -> Option<u64> {
    meminfo.lines().find_map(|line| {
        let rest = line.strip_prefix(key)?.strip_prefix(':')?;
        let kb: u64 = rest.trim().strip_suffix("kB")?.trim().parse().ok()?;
        Some(kb * 1024)
    })
}

/// `memory.max` as bytes; `None` for `max` (no limit).
fn cgroup_limit(max: &str) -> Option<u64> {
    max.trim().parse().ok()
}

/// A `<key> <n>` line of `memory.stat`; `key` carries its trailing space.
fn stat_field(stat: &str, key: &str) -> Option<u64> {
    stat.lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|n| n.trim().parse().ok())
}

/// What a cgroup limit leaves: the limit less the group's working set, which
/// is the usage less the inactive file cache (`inactive_file`, the
/// `memory.stat` line naming it) the kernel reclaims before it would kill
/// anything (the same working set a kubelet evicts on). Where the limit sits
/// on a parent the container cannot see, other groups under that parent use
/// it too, so this can be more than is really free; the permit's memory floor
/// is checked against it, and a model then runs under the kernel's limit.
fn cgroup_available(limit: u64, current: &str, stat: &str, inactive_file: &str) -> Option<u64> {
    let current: u64 = current.trim().parse().ok()?;
    let inactive_file = stat_field(stat, inactive_file).unwrap_or(0);
    Some(limit.saturating_sub(current.saturating_sub(inactive_file)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;

    fn plenty() -> Option<u64> {
        Some(64 * GIB)
    }

    fn never() -> bool {
        false
    }

    fn quiet(_: usize) {}

    fn gate(limits: ServerLimits) -> MlGate {
        MlGate::new(limits, plenty)
    }

    #[test]
    fn the_desktop_takes_a_permit_at_once_and_checks_nothing() {
        // No server configured in this test binary: a ten-hour file waits for
        // nothing and is not refused.
        assert!(!models_are_the_operators());
        let permit = MlPermit::acquire(MlJob::Stems, 36_000.0, &never, &|_| {
            panic!("the desktop never waits")
        })
        .unwrap();
        assert!(permit.gate.is_none() && permit.charge.is_none());
        assert!(!permit.overran(), "the desktop never stops a job");
        assert_eq!(queue_state(), None);
        assert!(stems_possible());
    }

    #[test]
    fn a_job_estimated_past_the_limit_is_refused_before_it_waits() {
        let gate = gate(ServerLimits::default());
        // Ten minutes at 40 s an audio-minute is 15 minutes of audio.
        let max = MlJob::Stems.max_audio(Duration::from_secs(600));
        assert_eq!(max.as_secs(), 900, "{max:?}");
        assert!(gate.acquire(MlJob::Stems, 899.0, &never, &quiet).is_ok());
        let refused = gate
            .acquire(MlJob::Stems, 1_200.0, &never, &quiet)
            .unwrap_err();
        assert_eq!(
            refused,
            Refusal::TooLong {
                audio: Duration::from_secs(1_200),
                max_audio: max
            }
        );
        let text = refused.answer(MlJob::Stems);
        assert!(text.contains("15 minutes"), "{text}");
        assert!(text.contains("20 minutes"), "{text}");
        // The same audio is fine to transcribe.
        assert!(gate
            .acquire(MlJob::Transcribe, 1_200.0, &never, &quiet)
            .is_ok());
    }

    #[test]
    fn two_jobs_run_one_after_the_other() {
        let gate = gate(ServerLimits::default());
        let first = gate
            .acquire(MlJob::Transcribe, 60.0, &never, &quiet)
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let g = gate.clone();
        let second = std::thread::spawn(move || {
            let told = std::sync::Mutex::new(Vec::new());
            let permit = g
                .acquire(MlJob::Diarize, 60.0, &never, &|ahead| {
                    told.lock().unwrap().push(ahead)
                })
                .unwrap();
            tx.send(()).unwrap();
            drop(permit);
            told.into_inner().unwrap()
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "the second job started while the first held the place"
        );
        assert_eq!(
            gate.state(),
            QueueState {
                running: 1,
                waiting: 1
            }
        );
        drop(first);
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the second job starts once the first is done");
        assert_eq!(second.join().unwrap(), vec![1], "told one job was ahead");
    }

    #[test]
    fn waiters_are_served_first_come_first_served() {
        let gate = gate(ServerLimits::default());
        let holder = gate
            .acquire(MlJob::Transcribe, 60.0, &never, &quiet)
            .unwrap();
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut handles = Vec::new();
        for n in 0..4 {
            let (g, order) = (gate.clone(), Arc::clone(&order));
            let (queued_tx, queued_rx) = mpsc::channel();
            handles.push(std::thread::spawn(move || {
                let permit = g
                    .acquire(MlJob::Transcribe, 60.0, &never, &|_| {
                        let _ = queued_tx.send(());
                    })
                    .unwrap();
                order.lock().unwrap().push(n);
                std::thread::sleep(Duration::from_millis(20));
                drop(permit);
            }));
            // Each waiter is in the queue before the next one arrives.
            queued_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        drop(holder);
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_wait_past_the_limit_is_refused_and_lets_the_next_one_in() {
        let gate = gate(ServerLimits {
            max_wait: Duration::from_millis(300),
            ..ServerLimits::default()
        });
        let holder = gate.acquire(MlJob::Stems, 60.0, &never, &quiet).unwrap();
        let refused = gate
            .acquire(MlJob::Stems, 60.0, &never, &quiet)
            .unwrap_err();
        let Refusal::Busy { waited } = refused else {
            panic!("{refused:?}");
        };
        assert!(waited >= Duration::from_millis(300), "{waited:?}");
        assert!(refused
            .answer(MlJob::Stems)
            .contains("try again in a few minutes"));
        drop(holder);
        // The refused ticket left the queue, so the place is free again.
        assert!(gate.acquire(MlJob::Stems, 60.0, &never, &quiet).is_ok());
    }

    #[test]
    fn cancel_stops_a_wait() {
        let gate = gate(ServerLimits::default());
        let _holder = gate.acquire(MlJob::Stems, 60.0, &never, &quiet).unwrap();
        let started = Instant::now();
        let refused = gate
            .acquire(
                MlJob::Transcribe,
                60.0,
                &|| started.elapsed() > Duration::from_millis(250),
                &quiet,
            )
            .unwrap_err();
        assert_eq!(refused, Refusal::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    static FREE: AtomicU64 = AtomicU64::new(0);

    fn fake_free() -> Option<u64> {
        Some(FREE.load(Ordering::SeqCst))
    }

    #[test]
    fn under_four_gigabytes_free_stems_are_refused_and_transcription_is_not() {
        let gate = MlGate::new(ServerLimits::default(), fake_free);
        FREE.store(3 * GIB, Ordering::SeqCst);
        let refused = gate
            .acquire(MlJob::Stems, 60.0, &never, &quiet)
            .unwrap_err();
        assert_eq!(
            refused,
            Refusal::LowMemory {
                needed: 4 * GIB,
                available: 3 * GIB
            }
        );
        let text = refused.answer(MlJob::Stems);
        assert!(text.contains("4.0 GB") && text.contains("3.0 GB"), "{text}");
        // The refused job gave its place back.
        assert!(gate
            .acquire(MlJob::Transcribe, 60.0, &never, &quiet)
            .is_ok());
        assert!(gate.acquire(MlJob::Diarize, 60.0, &never, &quiet).is_ok());
    }

    #[test]
    fn no_floor_or_unreadable_memory_starts_the_job() {
        let no_floor = MlGate::new(
            ServerLimits {
                memory_floor: None,
                ..ServerLimits::default()
            },
            || Some(0),
        );
        assert!(no_floor.acquire(MlJob::Stems, 60.0, &never, &quiet).is_ok());
        let unreadable = MlGate::new(ServerLimits::default(), || None);
        assert!(unreadable
            .acquire(MlJob::Stems, 60.0, &never, &quiet)
            .is_ok());
    }

    #[test]
    fn stems_are_possible_unless_the_whole_machine_is_under_the_floor() {
        assert!(possible_with(None, Some(GIB)));
        assert!(possible_with(Some(4 * GIB), None));
        assert!(possible_with(Some(4 * GIB), Some(8 * GIB)));
        assert!(!possible_with(Some(4 * GIB), Some(2 * GIB)));
    }

    #[test]
    fn no_answer_names_a_path_or_a_setup_marker() {
        for refusal in [
            Refusal::TooLong {
                audio: Duration::from_secs(3_600),
                max_audio: Duration::from_secs(900),
            },
            Refusal::Busy {
                waited: Duration::from_secs(600),
            },
            Refusal::LowMemory {
                needed: 4 * GIB,
                available: GIB,
            },
            Refusal::Cancelled,
            Refusal::Overran {
                limit: Duration::from_secs(1_200),
            },
            Refusal::OverAllowance {
                audio: Duration::from_secs(1_200),
                used: Duration::from_secs(1_500),
                allowance: Duration::from_secs(1_800),
            },
        ] {
            for job in [MlJob::Transcribe, MlJob::Diarize, MlJob::Stems] {
                let text = refusal.answer(job);
                assert!(text.contains(job.what()), "{text}");
                assert!(text.contains("Nothing was changed"), "{text}");
                assert!(!text.contains('/'), "{text}");
                for m in crate::tool::transcribe::MARKERS {
                    assert!(!text.contains(m), "{text}");
                }
            }
        }
    }

    #[test]
    fn meminfo_and_cgroup_files_are_read_as_the_kernel_writes_them() {
        let meminfo = "MemTotal:        8040252 kB\nMemFree:          302728 kB\n\
                       MemAvailable:    5123456 kB\n";
        assert_eq!(meminfo_field(meminfo, "MemTotal"), Some(8_040_252 * 1024));
        assert_eq!(
            meminfo_field(meminfo, "MemAvailable"),
            Some(5_123_456 * 1024)
        );
        assert_eq!(meminfo_field(meminfo, "Missing"), None);

        assert_eq!(cgroup_limit("max\n"), None);
        assert_eq!(cgroup_limit("2147483648\n"), Some(2 * GIB));
        let stat = "anon 900000000\nfile 300000000\ninactive_file 200000000\n";
        assert_eq!(
            cgroup_available(2 * GIB, "1200000000\n", stat, V2.inactive_file),
            Some(2_147_483_648 - 1_000_000_000)
        );
        assert_eq!(
            cgroup_available(2 * GIB, "not a number\n", stat, V2.inactive_file),
            None
        );
        // Over the limit is nothing free, not an overflow.
        assert_eq!(
            cgroup_available(1000, "5000\n", "", V2.inactive_file),
            Some(0)
        );
        assert_eq!(stat_field(stat, "inactive_file "), Some(200_000_000));
        assert_eq!(stat_field(stat, "missing "), None);

        let sys = "/sys/fs/cgroup";
        assert_eq!(cgroup_dir_from("0::/\n", sys).as_deref(), Some(sys));
        assert_eq!(
            cgroup_dir_from("0::/system.slice/edytlab.service\n", sys).as_deref(),
            Some("/sys/fs/cgroup/system.slice/edytlab.service")
        );
        assert_eq!(cgroup_dir_from("12:memory:/docker/abc\n", sys), None);
        assert_eq!(
            cgroup_v1_memory_dir_from("12:memory:/docker/abc\n", sys).as_deref(),
            Some("/sys/fs/cgroup/memory/docker/abc")
        );
        assert_eq!(
            cgroup_v1_memory_dir_from("4:cpu,memory:/\n0::/\n", sys).as_deref(),
            Some("/sys/fs/cgroup/memory")
        );
        assert_eq!(cgroup_v1_memory_dir_from("3:memoryx:/a\n0::/\n", sys), None);
        assert_eq!(
            cgroup_levels("/sys/fs/cgroup/system.slice/edytlab.service", sys),
            [
                "/sys/fs/cgroup/system.slice/edytlab.service",
                "/sys/fs/cgroup/system.slice",
                "/sys/fs/cgroup",
            ]
        );
        assert_eq!(cgroup_levels(sys, sys), [sys]);
        assert_eq!(smaller(Some(3), Some(5)), Some(3));
        assert_eq!(smaller(None, Some(5)), Some(5));
    }

    const MEMINFO_16G: &str = "MemTotal:       16777216 kB\nMemAvailable:   15728640 kB\n";

    /// Writes `files` (name, contents) into `dir` under `sys`.
    fn group(sys: &std::path::Path, dir: &str, files: &[(&str, &str)]) {
        let dir = sys.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    /// Docker on a cgroup v1 host (#1326): the container's `mem_limit` is in
    /// the memory controller's files at its root, while `/proc/self/cgroup`
    /// names the host's path. It used to read as the host's whole memory.
    #[test]
    fn a_cgroup_v1_containers_limit_is_its_memory() {
        let sys = tempfile::tempdir().unwrap();
        let s = sys.path().to_str().unwrap();
        group(
            sys.path(),
            "memory",
            &[
                ("memory.limit_in_bytes", "7516192768\n"),
                ("memory.usage_in_bytes", "2000000000\n"),
                (
                    "memory.stat",
                    "inactive_file 1\ntotal_inactive_file 500000000\n",
                ),
            ],
        );
        let cgroups = "12:memory:/docker/abc\n4:cpu,cpuacct:/docker/abc\n0::/system.slice/containerd.service\n";
        assert_eq!(
            total_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some(7 * GIB)
        );
        assert_eq!(
            available_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some(7_516_192_768 - 1_500_000_000)
        );
        // v1's "no limit" is a number near 2^63: the machine's figures stand.
        group(
            sys.path(),
            "memory",
            &[("memory.limit_in_bytes", "9223372036854771712\n")],
        );
        assert_eq!(
            total_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some(16 * GIB)
        );
        assert_eq!(
            available_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some(15 * GIB)
        );
    }

    /// Docker on cgroup v1 with the limit only on a parent group
    /// (`--cgroup-parent`, a slice with a limit): the container's own group
    /// says "no limit" and the parent is not mounted, but the kernel gives the
    /// parent's limit as `hierarchical_memory_limit` in the container's own
    /// `memory.stat`. It used to read as the host's whole memory.
    #[test]
    fn a_cgroup_v1_limit_on_a_parent_is_read_from_the_containers_stat() {
        let sys = tempfile::tempdir().unwrap();
        let s = sys.path().to_str().unwrap();
        group(
            sys.path(),
            "memory",
            &[
                ("memory.limit_in_bytes", "9223372036854771712\n"),
                ("memory.usage_in_bytes", "2000000000\n"),
                (
                    "memory.stat",
                    "total_inactive_file 500000000\nhierarchical_memory_limit 9663676416\n",
                ),
            ],
        );
        let cgroups = "12:memory:/limited.slice/docker/abc\n";
        assert_eq!(
            total_and_source_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some((9 * GIB, MemorySource::CgroupV1))
        );
        assert_eq!(
            available_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some(9 * GIB - 1_500_000_000)
        );
        // Its own limit, when tighter, still wins over the parent's.
        group(
            sys.path(),
            "memory",
            &[("memory.limit_in_bytes", "4294967296\n")],
        );
        assert_eq!(
            total_and_source_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some((4 * GIB, MemorySource::CgroupV1))
        );
        // No limit anywhere: v1 reports "no limit" in both places and the
        // machine's figure stands, named as such.
        group(
            sys.path(),
            "memory",
            &[
                ("memory.limit_in_bytes", "9223372036854771712\n"),
                (
                    "memory.stat",
                    "hierarchical_memory_limit 9223372036854771712\n",
                ),
            ],
        );
        assert_eq!(
            total_and_source_from(Some(MEMINFO_16G), Some(cgroups), s),
            Some((16 * GIB, MemorySource::Machine))
        );
        // v2 has no such line: a parent's limit there is not visible, and the
        // stat line is not read for it.
        group(
            sys.path(),
            "app",
            &[
                ("memory.max", "max\n"),
                ("memory.stat", "hierarchical_memory_limit 1073741824\n"),
            ],
        );
        assert_eq!(
            total_and_source_from(Some(MEMINFO_16G), Some("0::/app\n"), s),
            Some((16 * GIB, MemorySource::Machine))
        );
    }

    /// cgroup v2 reads as it did, and on a hybrid host the tighter of the two
    /// hierarchies' limits wins.
    #[test]
    fn a_cgroup_v2_limit_still_counts_and_the_tightest_wins() {
        let sys = tempfile::tempdir().unwrap();
        let s = sys.path().to_str().unwrap();
        group(
            sys.path(),
            "app.slice",
            &[
                ("memory.max", "6442450944\n"),
                ("memory.current", "1000000000\n"),
                ("memory.stat", "inactive_file 0\n"),
            ],
        );
        let v2 = "0::/app.slice/edytlab.service\n";
        assert_eq!(total_from(Some(MEMINFO_16G), Some(v2), s), Some(6 * GIB));
        group(
            sys.path(),
            "memory",
            &[("memory.limit_in_bytes", "4294967296\n")],
        );
        let hybrid = "7:memory:/\n0::/app.slice/edytlab.service\n";
        assert_eq!(
            total_from(Some(MEMINFO_16G), Some(hybrid), s),
            Some(4 * GIB)
        );
        // Neither file system: only the system's figure.
        assert_eq!(total_from(Some(MEMINFO_16G), None, s), Some(16 * GIB));
        assert_eq!(total_from(None, None, s), None);
    }

    /// A day's allowance of `allowance`, as a server keeps one user's.
    struct Allowance {
        allowance: Duration,
        used: std::sync::Mutex<Duration>,
    }

    impl Allowance {
        fn new(minutes: u64) -> Arc<Self> {
            Arc::new(Self {
                allowance: Duration::from_secs(minutes * 60),
                used: std::sync::Mutex::new(Duration::ZERO),
            })
        }
        fn used(&self) -> Duration {
            *self.used.lock().unwrap()
        }
    }

    impl MlMeter for Allowance {
        fn charge(&self, _job: MlJob, audio: Duration) -> Result<(), OverAllowance> {
            let mut used = self.used.lock().unwrap();
            if *used + audio > self.allowance {
                return Err(OverAllowance {
                    used: *used,
                    allowance: self.allowance,
                });
            }
            *used += audio;
            Ok(())
        }
        fn refund(&self, _job: MlJob, audio: Duration, _at: std::time::SystemTime) {
            let mut used = self.used.lock().unwrap();
            *used = used.saturating_sub(audio);
        }
    }

    fn meter(a: &Arc<Allowance>) -> Option<Arc<dyn MlMeter>> {
        Some(Arc::clone(a) as Arc<dyn MlMeter>)
    }

    #[test]
    fn a_finished_job_keeps_its_charge_and_an_unfinished_one_is_refunded() {
        let gate = gate(ServerLimits::default());
        let day = Allowance::new(30);
        let mut done = gate
            .acquire_charging(MlJob::Stems, 300.0, meter(&day), &never, &quiet)
            .unwrap();
        assert_eq!(
            day.used(),
            Duration::from_secs(300),
            "charged before the run"
        );
        done.commit();
        drop(done);
        assert_eq!(day.used(), Duration::from_secs(300), "kept");
        let failed = gate
            .acquire_charging(MlJob::Stems, 120.0, meter(&day), &never, &quiet)
            .unwrap();
        drop(failed);
        // It started, so it keeps the one second a started job always keeps.
        assert_eq!(
            day.used(),
            Duration::from_secs(301),
            "refunded but a second"
        );
    }

    #[test]
    fn audio_past_what_is_left_today_is_refused_without_waiting_or_charging() {
        let gate = gate(ServerLimits::default());
        let day = Allowance::new(10);
        // The place is held, so a job that got past the allowance would wait.
        let _holder = gate.acquire(MlJob::Stems, 60.0, &never, &quiet).unwrap();
        let refused = gate
            .acquire_charging(MlJob::Transcribe, 900.0, meter(&day), &never, &|_| {
                panic!("an over-allowance job never waits")
            })
            .unwrap_err();
        assert_eq!(
            refused,
            Refusal::OverAllowance {
                audio: Duration::from_secs(900),
                used: Duration::ZERO,
                allowance: Duration::from_secs(600),
            }
        );
        assert_eq!(day.used(), Duration::ZERO);
        let text = refused.answer(MlJob::Transcribe);
        assert!(text.contains("10 minutes of audio a day"), "{text}");
        assert!(text.contains("midnight UTC"), "{text}");
    }

    #[test]
    fn a_job_refused_after_it_was_charged_is_refunded() {
        // Busy: the wait ran out.
        let gate = gate(ServerLimits {
            max_wait: Duration::from_millis(200),
            ..ServerLimits::default()
        });
        let day = Allowance::new(30);
        let holder = gate.acquire(MlJob::Stems, 60.0, &never, &quiet).unwrap();
        let busy = gate
            .acquire_charging(MlJob::Stems, 60.0, meter(&day), &never, &quiet)
            .unwrap_err();
        assert!(matches!(busy, Refusal::Busy { .. }), "{busy:?}");
        assert_eq!(day.used(), Duration::ZERO);
        drop(holder);
        // Short of memory once its turn came.
        FREE.store(GIB, Ordering::SeqCst);
        let low = MlGate::new(ServerLimits::default(), fake_free)
            .acquire_charging(MlJob::Stems, 60.0, meter(&day), &never, &quiet)
            .unwrap_err();
        assert!(matches!(low, Refusal::LowMemory { .. }), "{low:?}");
        assert_eq!(day.used(), Duration::ZERO);
    }

    #[test]
    fn a_scoped_meter_is_the_one_the_permit_charges_and_scopes_nest() {
        assert!(current_meter().is_none());
        let outer: Arc<dyn MlMeter> = Allowance::new(1);
        let inner: Arc<dyn MlMeter> = Allowance::new(2);
        scoped_meter(&outer, || {
            assert!(Arc::ptr_eq(&current_meter().unwrap(), &outer));
            scoped_meter(&inner, || {
                assert!(Arc::ptr_eq(&current_meter().unwrap(), &inner));
            });
            assert!(Arc::ptr_eq(&current_meter().unwrap(), &outer));
        });
        assert!(current_meter().is_none());
    }

    #[test]
    fn a_job_that_runs_twice_its_limit_is_told_to_stop() {
        let limit = Duration::from_millis(100);
        let gate = gate(ServerLimits {
            max_job: limit,
            ..ServerLimits::default()
        });
        // The deadline is set inside `acquire`, so it is at least `before`
        // plus twice the limit. Asserting "not yet" only while that is
        // certain keeps a slow runner (a sleep that overshoots) from
        // failing the test.
        let before = Instant::now();
        let permit = gate
            .acquire(MlJob::Transcribe, 0.0, &never, &quiet)
            .unwrap();
        assert!(!permit.overran(), "not at once");
        std::thread::sleep(limit + limit / 4);
        if before.elapsed() < 2 * limit {
            assert!(!permit.overran(), "past the limit, inside twice it");
        }
        std::thread::sleep(2 * limit);
        assert!(permit.overran(), "past twice the limit");
        let text = Refusal::Overran {
            limit: Duration::from_secs(1_200),
        }
        .answer(MlJob::Stems);
        assert!(text.contains("stopped after 20 minutes"), "{text}");
        assert!(text.contains("counts against"), "{text}");
    }

    #[test]
    fn a_refund_is_what_the_job_did_not_use_of_its_expected_time() {
        let audio = Duration::from_secs(600);
        let expected = Duration::from_secs(400);
        assert_eq!(refund_for(audio, None, expected), audio, "never started");
        assert_eq!(
            refund_for(audio, Some(Duration::ZERO), expected),
            audio,
            "stopped at once"
        );
        assert_eq!(
            refund_for(audio, Some(Duration::from_millis(10)), expected),
            Duration::from_secs(599),
            "a started job keeps a second"
        );
        assert_eq!(
            refund_for(audio, Some(Duration::from_secs(100)), expected),
            Duration::from_secs(450),
            "a quarter used"
        );
        assert_eq!(
            refund_for(audio, Some(Duration::from_secs(396)), expected),
            Duration::from_secs(6),
            "cancelled near the end"
        );
        assert_eq!(
            refund_for(audio, Some(Duration::from_secs(800)), expected),
            Duration::ZERO,
            "overran"
        );
        assert_eq!(
            refund_for(audio, Some(Duration::from_millis(1)), Duration::ZERO),
            Duration::ZERO
        );
    }

    #[test]
    fn running_then_cancelling_uses_up_the_allowance_until_it_is_refused() {
        // Transcription of 2 s of audio is expected to take about 0.12 s.
        let gate = gate(ServerLimits::default());
        let day = Arc::new(Allowance {
            allowance: Duration::from_secs(6),
            used: std::sync::Mutex::new(Duration::ZERO),
        });
        let mut runs = 0;
        loop {
            match gate.acquire_charging(MlJob::Transcribe, 2.0, meter(&day), &never, &quiet) {
                Ok(permit) => {
                    runs += 1;
                    // The model runs past its expected time, then the user
                    // cancels: the permit drops without a commit.
                    std::thread::sleep(Duration::from_millis(150));
                    drop(permit);
                }
                Err(refusal) => {
                    assert!(
                        matches!(refusal, Refusal::OverAllowance { .. }),
                        "{refusal:?}"
                    );
                    break;
                }
            }
            assert!(runs <= 3, "a run-then-cancel loop is never refused");
        }
        assert_eq!(runs, 3);
        assert_eq!(day.used(), Duration::from_secs(6));
    }

    fn three_gib() -> Option<u64> {
        Some(3 * GIB)
    }

    #[test]
    fn a_job_the_machine_can_never_fit_is_refused_before_it_charges_or_waits() {
        let gate = MlGate::with_total(ServerLimits::default(), plenty, three_gib);
        let day = Allowance::new(30);
        let _holder = gate
            .acquire(MlJob::Transcribe, 60.0, &never, &quiet)
            .unwrap();
        let refused = gate
            .acquire_charging(MlJob::Stems, 60.0, meter(&day), &never, &|_| {
                panic!("a job that can never fit never waits")
            })
            .unwrap_err();
        assert_eq!(
            refused,
            Refusal::TooSmall {
                needed: 4 * GIB,
                total: 3 * GIB
            }
        );
        assert_eq!(day.used(), Duration::ZERO);
        let text = refused.answer(MlJob::Stems);
        assert!(text.contains("not available on this server"), "{text}");
        assert!(text.contains("Nothing was changed"), "{text}");
    }

    #[test]
    fn a_job_past_the_line_is_refused_at_once_and_refunded() {
        let gate = gate(ServerLimits {
            max_waiting: 1,
            ..ServerLimits::default()
        });
        let day = Allowance::new(30);
        let holder = gate.acquire(MlJob::Stems, 60.0, &never, &quiet).unwrap();
        let (told, heard) = mpsc::channel();
        let waiter = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                gate.acquire(MlJob::Stems, 60.0, &never, &|n| {
                    let _ = told.send(n);
                })
                .map(drop)
            })
        };
        heard.recv().unwrap();
        let refused = gate
            .acquire_charging(MlJob::Stems, 60.0, meter(&day), &never, &|_| {
                panic!("a job past the line never waits")
            })
            .unwrap_err();
        assert_eq!(refused, Refusal::LineFull { waiting: 1 });
        assert_eq!(day.used(), Duration::ZERO);
        drop(holder);
        waiter.join().unwrap().unwrap();
    }

    fn three_and_a_half_gib_free() -> Option<u64> {
        Some(3 * GIB + 512 * MIB)
    }

    #[test]
    fn a_loaded_models_bytes_come_off_the_floor() {
        let gate = MlGate::new(ServerLimits::default(), three_and_a_half_gib_free);
        let cold = gate
            .acquire(MlJob::Stems, 60.0, &never, &quiet)
            .unwrap_err();
        assert!(matches!(cold, Refusal::LowMemory { .. }), "{cold:?}");
        let warm = gate.acquire_resident(MlJob::Stems, 60.0, 600 * MIB, None, &never, &quiet);
        assert!(warm.is_ok(), "{warm:?}");
    }
}
