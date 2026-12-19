//! A whole turn against a [`ScriptedExchange`] (ADR 0007), for the tests that
//! state a turn's policy rather than a wire format.
//!
//! The model answers from a list of steps, so no test here builds SSE bytes
//! or starts a mock server. The one-shot calls (the classifier and the plan)
//! are answered by `ScriptedExchange::answering_one_shots`, in the order the
//! turn makes them: the classifier first, then the plan when the turn asks
//! for one. With none the classifier falls back to `general`.
//!
//! The model's requests are recorded as the Anthropic body the loop built
//! (`ScriptedExchange::requests`), which is where the history and the tool
//! choice the policy decides can be read. The classifier and the plan are not
//! among them: they are `one_shot_requests`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ai::exchange::ScriptedExchange;
use ai::plan_gate::Answer as GateAnswer;
use ai::{Agent, AgentEvent, LlmConfig, PlanGate};
use serde_json::Value;

/// What the user does to an approval card.
pub enum Answer {
    Approve,
    Reject,
    Revise(String),
    /// The user walks away: nothing answers, and the gate times out.
    Ignore,
}

/// The events of a turn, reduced to what these tests compare.
#[derive(Debug, Clone, PartialEq)]
pub enum Ev {
    Text(String),
    ToolStart(String),
    ToolEnd(String, bool),
    /// Announced and never dispatched: declined, reworded, refused for the
    /// budget or unanswered. Not a failure; nothing ran.
    NotRun(String),
    Node,
    Done,
    /// The card, with how much had run by the time it was shown.
    Plan {
        steps: Vec<Value>,
        edits_run: usize,
        peeks_run: usize,
    },
    PlanRejected,
    Unavailable {
        reason: String,
        held: bool,
    },
}

pub struct Fixture {
    _dir: tempfile::TempDir,
    pub agent: Agent,
    pub gate: PlanGate,
    pub model: Arc<ScriptedExchange>,
    pub edits: Arc<Mutex<Vec<Value>>>,
    pub peeks: Arc<AtomicUsize>,
}

impl Fixture {
    /// An agent over `model` with the `edit` and `peek` fixture tools, Plan
    /// first off and every tool allowed. The base URL is never used.
    pub fn new(model: ScriptedExchange) -> Self {
        Self::with(model, false, None)
    }

    /// As [`Fixture::new`], with Plan first and the turn's tool whitelist
    /// as given.
    pub fn with(model: ScriptedExchange, plan_first: bool, whitelist: Option<Vec<String>>) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let (dispatcher, edits, peeks) = super::edit_and_peek();
        let gate = PlanGate::new();
        let model = Arc::new(model);
        let cfg = LlmConfig::new_anthropic("test-key").with_base_url("http://127.0.0.1:1");
        let mut agent =
            super::agent_over(cfg, dispatcher, super::store_in(dir.path()), gate.clone())
                .with_exchange(model.clone());
        if let Some(whitelist) = whitelist {
            agent = agent.with_tool_whitelist(whitelist);
        }
        agent.set_plan_first(plan_first);
        Self {
            _dir: dir,
            agent,
            gate,
            model,
            edits,
            peeks,
        }
    }

    /// Run one turn, answering each card with `answer(n, steps)` where `n`
    /// counts the cards of this turn from zero.
    pub async fn turn(
        &mut self,
        message: &str,
        mut answer: impl FnMut(usize, &[Value]) -> Answer,
    ) -> (ai::Result<ai::TurnResult>, Vec<Ev>) {
        let gate = self.gate.clone();
        let edits = Arc::clone(&self.edits);
        let peeks = Arc::clone(&self.peeks);
        let mut events = Vec::new();
        let mut cards = 0usize;
        let result = self
            .agent
            .turn(message.to_string(), |event| match event {
                AgentEvent::TextDelta(t) => events.push(Ev::Text(t)),
                AgentEvent::ToolCallStart { id, .. } => events.push(Ev::ToolStart(id)),
                AgentEvent::ToolCallEnd { id, ok, .. } => events.push(Ev::ToolEnd(id, ok)),
                AgentEvent::ToolCallNotRun { id } => events.push(Ev::NotRun(id)),
                AgentEvent::NodeCreated(_) => events.push(Ev::Node),
                AgentEvent::Done => events.push(Ev::Done),
                AgentEvent::PlanRejected => events.push(Ev::PlanRejected),
                AgentEvent::PlanUnavailable {
                    reason,
                    first_edit_held,
                } => events.push(Ev::Unavailable {
                    reason,
                    held: first_edit_held,
                }),
                AgentEvent::Plan { steps } => {
                    events.push(Ev::Plan {
                        steps: steps.clone(),
                        edits_run: edits.lock().unwrap().len(),
                        peeks_run: peeks.load(Ordering::SeqCst),
                    });
                    let answered = answer(cards, &steps);
                    cards += 1;
                    match answered {
                        Answer::Approve => {
                            gate.answer(GateAnswer::Approve);
                        }
                        Answer::Reject => {
                            gate.answer(GateAnswer::Reject);
                        }
                        Answer::Revise(text) => {
                            gate.answer(GateAnswer::Revise(text));
                        }
                        // Freezing the clock here lets tokio's auto-advance
                        // jump to the gate's five-minute deadline as soon
                        // as the runtime goes idle: no real wait. Legal
                        // because `#[tokio::test]` is current_thread. At
                        // most one card per test may do this.
                        Answer::Ignore => tokio::time::pause(),
                    }
                }
            })
            .await;
        (result, events)
    }

    /// A turn in which every card is approved.
    pub async fn approved_turn(&mut self, message: &str) -> (ai::Result<ai::TurnResult>, Vec<Ev>) {
        self.turn(message, |_, _| Answer::Approve).await
    }

    pub fn edits_run(&self) -> Vec<Value> {
        self.edits.lock().unwrap().clone()
    }

    pub fn peeks_run(&self) -> usize {
        self.peeks.load(Ordering::SeqCst)
    }
}

/// The cards among `events`.
pub fn cards(events: &[Ev]) -> Vec<&Ev> {
    events
        .iter()
        .filter(|e| matches!(e, Ev::Plan { .. }))
        .collect()
}

/// Where in `events` the first event `wanted` accepts is.
pub fn position(events: &[Ev], wanted: impl Fn(&Ev) -> bool) -> usize {
    events
        .iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("event not found in {events:#?}"))
}

/// The text the user was shown, joined.
pub fn text_of(events: &[Ev]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Ev::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// Every call that was announced was ended exactly once, so no badge in the
/// UI is left reading "running".
pub fn assert_every_badge_resolves(events: &[Ev]) {
    for event in events {
        if let Ev::ToolStart(id) = event {
            let ends = events
                .iter()
                .filter(|e| matches!(e, Ev::ToolEnd(i, _) | Ev::NotRun(i) if i == id))
                .count();
            assert_eq!(ends, 1, "{id} was ended {ends} times in {events:#?}");
        }
    }
}

/// The text of a request's system prompt.
pub fn system_text(request: &Value) -> String {
    request["system"]
        .as_array()
        .expect("system blocks")
        .iter()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
