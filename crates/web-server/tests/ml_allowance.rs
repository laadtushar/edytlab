//! Each user's daily allowance for the AI audio tools (#1189), end to end
//! through the registry: a workspace the registry makes charges its user's
//! heavy jobs to the shared ledger, a job past the allowance is refused with
//! nothing charged, and one user's use does not touch another's.
//!
//! A process configures `tools::ml_permit` once, so this file is its own
//! test binary: one job at a time, no memory floor. The heavy job is a probe
//! tool that takes the permit as the real tools do, so no model is needed.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use tools::dispatcher::{Tool, ToolContext, ToolDispatcher};
use tools::ml_permit::{self, MlJob, MlPermit, Refusal, ServerLimits};
use tools::ToolResult;
use web_server::registry::Limits;
use web_server::usage::{Budgets, Meter, UsageLedger};
use web_server::WorkspaceRegistry;

fn server() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        assert!(ml_permit::configure_server(ServerLimits {
            memory_floor: None,
            ..ServerLimits::default()
        }));
    });
}

/// Takes a stems permit for `seconds` of audio and finishes the job, or
/// answers with the refusal, as `separate_stems` does around its model.
struct Probe;

impl Tool for Probe {
    fn name(&self) -> &'static str {
        "probe_stems"
    }

    fn schema(&self) -> Value {
        json!({
            "name": "probe_stems",
            "description": "test probe",
            "input_schema": {
                "type": "object",
                "properties": {"seconds": {"type": "number"}},
                "required": ["seconds"]
            }
        })
    }

    fn invoke(&self, args: Value, _ctx: &mut ToolContext) -> tools::Result<ToolResult> {
        let seconds = args["seconds"].as_f64().unwrap_or(0.0);
        match MlPermit::acquire(MlJob::Stems, seconds, &|| false, &|_| {}) {
            Ok(mut permit) => {
                permit.commit();
                Ok(ToolResult::Ok(json!({"ran": true})))
            }
            Err(refusal) => Ok(ToolResult::Error(refusal.answer(MlJob::Stems))),
        }
    }
}

fn run(registry: &WorkspaceRegistry, user: &str, seconds: f64) -> ToolResult {
    let lease = registry.lease(user).expect("lease");
    let ws = lease.workspace();
    let prepared = {
        let mut dispatcher = ws.dispatcher.lock().unwrap();
        if dispatcher.get("probe_stems").is_none() {
            dispatcher.register(Box::new(Probe));
        }
        dispatcher
            .prepare("probe_stems", &json!({"seconds": seconds}), None)
            .expect("prepare")
    };
    let dir = tempfile::tempdir().unwrap();
    let mut store = session::Store::open(dir.path()).expect("store");
    let mut clipboard = None;
    let mut ctx = ToolContext {
        store: &mut store,
        user_message: "",
        clipboard: &mut clipboard,
        allowed_tools: None,
    };
    ToolDispatcher::run(&prepared, json!({"seconds": seconds}), &mut ctx).expect("run")
}

fn setup() -> (Arc<UsageLedger>, WorkspaceRegistry) {
    server();
    let ledger = Arc::new(UsageLedger::new(
        Budgets {
            stems: Some(30.0 * 60.0),
            ..Budgets::default()
        },
        None,
    ));
    let limits = Limits {
        max_workspaces_per_process: 4,
        ..Limits::default()
    };
    let registry = WorkspaceRegistry::new(limits, None).with_usage(Arc::clone(&ledger));
    (ledger, registry)
}

#[test]
fn a_users_heavy_jobs_are_charged_until_the_allowance_then_refused() {
    let (ledger, registry) = setup();

    // Stems take up to 15 minutes of audio a job at the default limits, so
    // the 30-minute allowance is used in two jobs.
    for _ in 0..2 {
        assert_eq!(
            run(&registry, "alice", 12.0 * 60.0),
            ToolResult::Ok(json!({"ran": true}))
        );
    }
    assert_eq!(ledger.used("alice", Meter::Stems), 1440.0);

    // Ten more minutes would pass thirty: refused, nothing charged.
    let ToolResult::Error(answer) = run(&registry, "alice", 10.0 * 60.0) else {
        panic!("a job past the allowance runs");
    };
    assert!(answer.contains("a day"), "{answer}");
    assert!(answer.contains("Nothing was changed"), "{answer}");
    assert_eq!(ledger.used("alice", Meter::Stems), 1440.0);

    // What is left still fits a shorter job.
    assert_eq!(
        run(&registry, "alice", 5.0 * 60.0),
        ToolResult::Ok(json!({"ran": true}))
    );
    assert_eq!(ledger.used("alice", Meter::Stems), 1740.0);

    // Another user's allowance is their own.
    assert_eq!(
        run(&registry, "bob", 14.0 * 60.0),
        ToolResult::Ok(json!({"ran": true}))
    );
    assert_eq!(ledger.used("bob", Meter::Stems), 840.0);
    assert_eq!(ledger.used("alice", Meter::Stems), 1740.0);
}

#[test]
fn the_refusal_names_what_is_used_and_the_allowance() {
    let over = Refusal::OverAllowance {
        audio: Duration::from_secs(900),
        used: Duration::from_secs(1200),
        allowance: Duration::from_secs(1800),
    };
    let answer = over.answer(MlJob::Stems);
    assert!(answer.contains("midnight UTC"), "{answer}");
}
