//! A turn that reaches its tool budget ends with a summary, not an error
//! (#439), against a scripted model (ADR 0007).
//!
//! The policy half of `tool_budget.rs`: the model is told the cap, a step
//! that would cross it is refused whole, the model gets one last request with
//! tools off, and the turn ends normally. The scripted model's requests are
//! the model's own steps, with no classifier among them, so request `i` here
//! is request `i + 1` there.

mod common;

use ai::anthropic::Role;
use ai::exchange::{Refusal, Scripted, ScriptedExchange, Step};
use ai::one_shot::OneShotReply;
use ai::MAX_TOOL_CALLS_PER_TURN as CAP;
use common::scripted::{assert_every_badge_resolves, cards, system_text, text_of, Ev, Fixture};
use serde_json::{json, Value};

fn say(text: &str) -> OneShotReply {
    Ok(Some(text.to_string()))
}

/// A step of `tool` calls on tracks `0..n`, ids `<prefix><i>`.
fn step_of(tool: &str, prefix: &str, n: usize) -> Step {
    let ids: Vec<String> = (0..n).map(|i| format!("{prefix}{i}")).collect();
    let args: Vec<Value> = (0..n).map(|i| json!({ "track": i })).collect();
    let calls: Vec<(&str, &str, &Value)> = ids
        .iter()
        .zip(&args)
        .map(|(id, a)| (id.as_str(), tool, a))
        .collect();
    Step::calls(&calls)
}

fn edit_step(prefix: &str, n: usize) -> Step {
    step_of("edit", prefix, n)
}

/// `CAP` steps of one `edit` call each: exactly the whole budget.
fn the_whole_budget_one_edit_at_a_time() -> Vec<Step> {
    (0..CAP).map(|i| edit_step(&format!("e{i}_"), 1)).collect()
}

/// A model with Plan first off: the classifier has no answer and falls back
/// to general, and no plan is asked for.
fn model(steps: Vec<Step>) -> ScriptedExchange {
    ScriptedExchange::of_steps(steps)
}

// ---------------------------------------------------------------------
// The model is told the budget
// ---------------------------------------------------------------------

#[tokio::test]
async fn the_system_prompt_states_the_cap() {
    let mut fx = Fixture::new(model(vec![Step::say("Hi.")]));
    let (result, _) = fx.approved_turn("hello").await;
    result.expect("turn");

    let requests = fx.model.requests();
    let stated = format!("at most {CAP} tool calls");
    let model_request = &requests[0];
    assert_eq!(model_request["stream"], true);
    let system = system_text(model_request);
    assert!(
        system.contains(&stated),
        "the system prompt never states the cap ({stated:?}): {system}"
    );
    // After the mode's own text, as one more line of the base prompt.
    assert!(
        system.find("You are edytlab").unwrap() < system.find(&stated).unwrap(),
        "{system}"
    );
}

// ---------------------------------------------------------------------
// Reaching the budget ends the turn with a summary
// ---------------------------------------------------------------------

#[tokio::test]
async fn a_turn_that_keeps_calling_tools_past_the_cap_ends_with_a_summary() {
    let summary = "Applied 20 edits. Still to do: the export.";
    let mut steps_to_run = the_whole_budget_one_edit_at_a_time();
    // The 21st call, in a step of two: past the cap, and the model keeps
    // asking.
    steps_to_run.push(edit_step("over", 2));
    steps_to_run.push(Step::say(summary));
    let mut fx = Fixture::new(model(steps_to_run));

    let (result, events) = fx.approved_turn("master the mix, then export it").await;

    // Ends normally, with the summary as the turn's text.
    let result = result.expect("reaching the budget is not an error");
    assert!(result.text.contains(summary), "{:?}", result.text);
    assert!(text_of(&events).contains(summary), "{events:#?}");
    assert_eq!(events.last(), Some(&Ev::Done), "{events:#?}");
    assert_eq!(
        events.iter().filter(|e| **e == Ev::Done).count(),
        1,
        "{events:#?}"
    );

    // Dispatched exactly the budget, and not the step that crossed it.
    let ran = fx.edits_run();
    assert_eq!(ran.len(), CAP, "{ran:?}");
    assert!(
        !ran.contains(&json!({"track": 1})),
        "a call of the refused step ran: {ran:?}"
    );

    // The refused step's badges were started as they streamed and are
    // resolved as not run, which is not the same as failed.
    for id in ["over0", "over1"] {
        assert!(events.contains(&Ev::ToolStart(id.into())), "{events:#?}");
        assert!(
            events.contains(&Ev::NotRun(id.into())),
            "{id} was left running: {events:#?}"
        );
    }
    assert_every_badge_resolves(&events);

    // The budget's worth of steps + the refused step + the summary;
    // nothing beyond.
    let requests = fx.model.requests();
    assert_eq!(requests.len(), CAP + 1 + 1, "{} requests", requests.len());
    assert_eq!(fx.model.remaining(), 0);

    // Every step offered tools; the last one turned them off, and kept the
    // definitions, which the tool calls in the history require.
    for step in &requests[..requests.len() - 1] {
        assert_eq!(step["tool_choice"], json!({"type": "auto"}));
    }
    let last = requests.last().unwrap();
    assert_eq!(last["tool_choice"], json!({"type": "none"}), "{last}");
    assert!(
        last["tools"].as_array().is_some_and(|t| !t.is_empty()),
        "Anthropic rejects tool calls in the history with no tools defined"
    );
    assert_eq!(last["stream"], true, "the summary streams as normal");

    // The refused step's calls were each answered, as errors that say why.
    let messages = last["messages"].as_array().unwrap();
    let answers = messages.last().unwrap();
    assert_eq!(answers["role"], "user");
    let results: Vec<&Value> = answers["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .collect();
    assert_eq!(results.len(), 2, "{answers}");
    for (result, id) in results.iter().zip(["over0", "over1"]) {
        assert_eq!(result["tool_use_id"], id);
        assert_eq!(result["is_error"], true);
        let said = result["content"].as_str().unwrap();
        assert!(said.starts_with("Not run"), "{said}");
        assert!(said.contains(&CAP.to_string()), "{said}");
    }

    // And the history that is kept is valid for the next request.
    let history = fx.agent.conversation();
    common::assert_history_is_valid(history, false);
    assert_eq!(history.last().unwrap().role, Role::Assistant);
}

/// A step is refused whole. One that would cross the cap by a single call
/// runs none of its calls, rather than the ones that fit.
#[tokio::test]
async fn a_step_that_would_cross_the_cap_runs_none_of_its_calls() {
    let mut fx = Fixture::new(model(vec![
        edit_step("fits", CAP - 1),
        edit_step("over", 2),
        Step::say("Nineteen done, one step left."),
    ]));

    let (result, events) = fx.approved_turn("do a lot").await;
    result.expect("turn");

    assert_eq!(
        fx.edits_run().len(),
        CAP - 1,
        "the refused step ran part of itself"
    );
    assert!(events.contains(&Ev::NotRun("over0".into())));
    assert!(events.contains(&Ev::NotRun("over1".into())));
    assert_every_badge_resolves(&events);
    assert_eq!(events.last(), Some(&Ev::Done));
}

/// A request that fits is untouched: the whole budget is usable, and the turn
/// is the one it always was.
#[tokio::test]
async fn a_turn_within_the_cap_runs_everything_and_is_never_asked_to_stop() {
    let mut fx = Fixture::new(model(vec![
        edit_step("a", CAP - 1),
        edit_step("b", 1),
        Step::say("All done."),
    ]));

    let (result, events) = fx.approved_turn("do exactly the budget").await;
    result.expect("turn");

    assert_eq!(fx.edits_run().len(), CAP);
    assert_eq!(events.last(), Some(&Ev::Done));
    for request in &fx.model.requests() {
        assert_eq!(request["tool_choice"], json!({"type": "auto"}));
    }
}

// ---------------------------------------------------------------------
// The last request
// ---------------------------------------------------------------------

/// A provider that does not honour `tool_choice: none` and calls a tool
/// anyway. The call is not run, its badge resolves, and the history stays
/// valid.
#[tokio::test]
async fn a_tool_call_in_the_summary_request_is_not_run() {
    let mut steps_to_run = the_whole_budget_one_edit_at_a_time();
    steps_to_run.push(edit_step("over", 1));
    steps_to_run.push(edit_step("late", 1));
    let mut fx = Fixture::new(model(steps_to_run));

    let (result, events) = fx.approved_turn("keep going").await;
    result.expect("turn");

    assert_eq!(fx.edits_run().len(), CAP, "the late call ran");
    assert!(events.contains(&Ev::ToolStart("late0".into())));
    assert!(events.contains(&Ev::NotRun("late0".into())));
    assert_every_badge_resolves(&events);
    assert_eq!(events.last(), Some(&Ev::Done));
    common::assert_history_is_valid(fx.agent.conversation(), false);
    assert_eq!(fx.model.requests().len(), CAP + 1 + 1, "no further request");
}

/// A summary with no words would leave the user with nothing; they are told
/// what happened.
#[tokio::test]
async fn a_summary_with_no_words_is_replaced_by_a_notice() {
    let mut steps_to_run = the_whole_budget_one_edit_at_a_time();
    steps_to_run.push(edit_step("over", 1));
    steps_to_run.push(Step::say(""));
    let mut fx = Fixture::new(model(steps_to_run));

    let (result, events) = fx.approved_turn("keep going").await;
    let result = result.expect("turn");

    let shown = text_of(&events);
    assert!(shown.contains(&CAP.to_string()), "{shown:?}");
    assert!(shown.contains("limit"), "{shown:?}");
    assert_eq!(
        result.text, shown,
        "the turn's text is not what was shown to the user"
    );
    assert_eq!(events.last(), Some(&Ev::Done));
    common::assert_history_is_valid(fx.agent.conversation(), false);
}

/// If the summary request itself fails, the turn ends with that error like
/// any other failed request, and the history is still sound.
#[tokio::test]
async fn a_failed_summary_request_is_the_turns_error() {
    let mut script: Vec<Scripted> = the_whole_budget_one_edit_at_a_time()
        .into_iter()
        .map(Scripted::Step)
        .collect();
    script.push(Scripted::Step(edit_step("over", 1)));
    script.push(Scripted::Refused(Refusal {
        status: 503,
        body: "overloaded".into(),
        request_id: None,
    }));
    let mut fx = Fixture::new(ScriptedExchange::new(script));

    let (result, events) = fx.approved_turn("keep going").await;

    match result {
        Err(ai::Error::Api { status: 503, .. }) => {}
        other => panic!("expected the provider's error, got {other:?}"),
    }
    assert!(!events.contains(&Ev::Done), "{events:#?}");
    assert_every_badge_resolves(&events);
    assert_eq!(fx.edits_run().len(), CAP);

    // The conversation ends in the answers to the refused step, which the
    // next message joins; it holds no call without its answer.
    let history = fx.agent.conversation();
    assert_eq!(history.last().unwrap().role, Role::User);
    common::assert_history_is_valid(history, false);
}

// ---------------------------------------------------------------------
// Plan first
// ---------------------------------------------------------------------

/// A model that answers the classifier `general`, writes no plan, then says
/// `steps`.
fn without_a_plan(steps: Vec<Step>) -> ScriptedExchange {
    ScriptedExchange::of_steps(steps).answering_one_shots([say("general"), say("Sure.")])
}

/// The budget is checked before the held-step gate, so a step that will not
/// run is never put to the user for approval: no card, and nothing in it
/// runs.
#[tokio::test]
async fn with_plan_first_a_step_over_the_cap_is_never_shown_for_approval() {
    let mut fx = Fixture::with(
        without_a_plan(vec![
            // Reads only, so the gate lets it through: the whole budget.
            step_of("peek", "look", CAP),
            // The first edit, one call past the cap.
            edit_step("over", 1),
            Step::say("Looked at everything; no edits made. Next: the edit."),
        ]),
        true,
        None,
    );

    let (result, events) = fx.approved_turn("tidy it up").await;

    let result = result.expect("the budget is not an error");
    assert!(result.text.contains("no edits made"), "{:?}", result.text);
    assert_eq!(
        cards(&events).len(),
        0,
        "a step that cannot run was shown: {events:#?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Ev::Unavailable { held: true, .. })),
        "the first edit was meant to be held: {events:#?}"
    );
    assert_eq!(fx.peeks_run(), CAP);
    assert!(
        fx.edits_run().is_empty(),
        "an edit ran without approval: {:?}",
        fx.edits_run()
    );
    assert!(events.contains(&Ev::NotRun("over0".into())));
    assert!(!events.contains(&Ev::PlanRejected), "nobody declined");
    assert_every_badge_resolves(&events);
    assert_eq!(events.last(), Some(&Ev::Done));
    common::assert_history_is_valid(fx.agent.conversation(), false);
}

/// The control for the test above: the same turn one call shorter fits, so
/// the edit is held and shown. This is what makes "never shown" a result of
/// the budget and not of the fixture.
#[tokio::test]
async fn with_plan_first_the_same_edit_within_the_cap_is_still_held() {
    let mut fx = Fixture::with(
        without_a_plan(vec![
            step_of("peek", "look", CAP - 1),
            edit_step("last", 1),
            Step::say("Done."),
        ]),
        true,
        None,
    );

    let (result, events) = fx.approved_turn("tidy it up").await;
    result.expect("turn");

    assert_eq!(
        cards(&events).len(),
        1,
        "the first edit is held for approval: {events:#?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Ev::Plan { edits_run: 0, .. })),
        "the card is shown before the edit runs: {events:#?}"
    );
    assert_eq!(
        fx.edits_run(),
        vec![json!({"track": 0})],
        "approved, so it ran"
    );
    assert_eq!(fx.peeks_run(), CAP - 1);
}
