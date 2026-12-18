//! The agent: its capabilities, a chat turn, the plan gate and what the window tells a running turn.

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime, State};
use tools::Range;

use crate::events::{
    DonePayload, NodeCreatedPayload, PlanPayload, PlanUnavailablePayload, TextDeltaPayload,
    ToolCallEndPayload, ToolCallPayload, DONE, NODE_CREATED, PLAN, PLAN_REJECTED, PLAN_UNAVAILABLE,
    TEXT_DELTA, TOOL_CALL, TOOL_CALL_END,
};
use crate::state::AppState;

use super::*;

// ---------------------------------------------------------------------------
// list_capabilities
// ---------------------------------------------------------------------------

/// One tool descriptor in the capabilities listing.
///
/// `name` is the canonical tool name (matches the value used in
/// `agent://tool-call` events). `description` is the model-facing
/// description from the Anthropic tool schema, surfaced verbatim so
/// the user sees the same hint the model does. `category` is one of
/// `audio`, `session`, `analysis` — derived from a small name-prefix
/// map so the popover can group tools without the dispatcher having
/// to grow a category field.
#[derive(Debug, Clone, Serialize)]
pub struct CapabilityDescriptor {
    /// The identifier the rest of the system uses for this capability —
    /// what a disabled-list entry has to contain to actually match.
    ///
    /// Separate from `name` because the two differ for MCP tools, and
    /// conflating them made the menu's checkboxes inert: it persisted the
    /// `<server>::<tool>` display name while the tool blacklist is
    /// matched against the dispatcher's mangled `<server>__<tool>` wire
    /// name, so nothing a user disabled was ever filtered.
    pub id: String,
    /// What the user reads. For MCP tools this is the unmangled
    /// `<server>::<tool>`; the wire name is an implementation detail of
    /// the 64-character Anthropic limit and means nothing to a person.
    pub name: String,
    pub description: String,
    pub category: String,
}

/// What the `+` capabilities menu renders.
///
/// `tools` is the live set of registered built-in tools. The other
/// three arrays are placeholders so the menu can declare future
/// surfaces ("Skills", "Agents", "MCP servers") with empty state
/// today. Shipping them as part of the response keeps the TS shape
/// stable when we wire real implementations in later.
#[derive(Debug, Clone, Serialize)]
pub struct Capabilities {
    pub tools: Vec<CapabilityDescriptor>,
    pub skills: Vec<CapabilityDescriptor>,
    pub agents: Vec<CapabilityDescriptor>,
    pub mcp_servers: Vec<CapabilityDescriptor>,
}

/// Map a tool name to a coarse UI category. Centralised here (and not
/// on the `Tool` trait) so adding a tool does not require touching the
/// trait; new prefixes fall back to "audio" which is what every
/// edit-y tool already lives under.
fn category_for(name: &str) -> &'static str {
    match name {
        "load" | "render_preview" | "render_final" | "add_track" | "remove_track"
        | "reorder_tracks" => "session",
        "transcribe" | "diarize" | "separate_stems" | "analyze_track" | "measure" => "analysis",
        "fork_node" | "apply_diff" | "compare_nodes" | "revert_to" | "name_node" => "history",
        "label" | "find_markers" | "add_markers" | "edit_markers" | "delete_markers"
        | "edit_at_markers" => "annotation",
        _ => "audio",
    }
}

// The dispatcher lock can be held by a running tool, so the wait is on the
// blocking pool (#498).
#[tauri::command]
pub async fn list_capabilities(state: State<'_, AppState>) -> CmdResult<Capabilities> {
    blocking(&state, list_capabilities_inner).await
}

fn list_capabilities_inner(state: &AppState) -> CmdResult<Capabilities> {
    // Refresh the skill library before snapshotting, the same way
    // `list_skills` does. Keeps both surfaces consistent — the `+`
    // menu can't show a different skill set than Settings → Skills
    // just because the cached library is older.
    if let Err(e) = state.reload_skills_from_disk() {
        tracing::warn!(error = ?e, "skill reload from disk failed in list_capabilities");
    }
    let dispatcher = lock_std(&state.dispatcher, "dispatcher")?;
    let schemas = dispatcher.tool_schemas();
    let mut tools: Vec<CapabilityDescriptor> = schemas
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    let name = s.get("name")?.as_str()?.to_string();
                    let description = s
                        .get("description")
                        .and_then(|d| d.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let category = category_for(&name).to_string();
                    Some(CapabilityDescriptor {
                        // A built-in tool's dispatcher name is both its
                        // identifier and its label.
                        id: name.clone(),
                        name,
                        description,
                        category,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // Stable alphabetical order so the menu doesn't reshuffle between
    // launches just because `HashMap` iteration is unspecified.
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    drop(dispatcher);

    // The capabilities menu uses a single `CapabilityDescriptor`
    // shape across all groups. Skills carry a trigger summary as
    // their category so the popover can show users when the skill
    // fires without growing the shape with a new field.
    let skills: Vec<CapabilityDescriptor> = read_skill_summaries(state)
        .into_iter()
        .map(|s| CapabilityDescriptor {
            id: s.name.clone(),
            name: s.name,
            description: s.description,
            category: s.trigger,
        })
        .collect();

    // Remote MCP tools are real capabilities the model can call, so
    // they belong in the menu alongside the built-ins. They are listed
    // under their unmangled `<server>::<tool>` display name — the
    // mangled wire name is an implementation detail of the 64-char
    // Anthropic limit and means nothing to the user.
    let mcp_servers: Vec<CapabilityDescriptor> = state
        .mcp
        .remote_tools()
        .into_iter()
        .map(|t| CapabilityDescriptor {
            id: t.wire_name,
            name: t.display_name,
            description: t.description,
            category: t.server,
        })
        .collect();

    Ok(Capabilities {
        tools,
        skills,
        agents: Vec::new(),
        mcp_servers,
    })
}

// ---------------------------------------------------------------------------
// send_message
// ---------------------------------------------------------------------------

/// Build an effective tool whitelist by removing `blacklist` entries.
///
/// * If the caller already has a profile-based whitelist, remove any
///   blacklisted names from it.
/// * If there is no profile whitelist, expand to *all* registered tools
///   and then remove the blacklisted names (so the model still gets every
///   non-disabled tool rather than an unrestricted set).
/// * If `blacklist` is empty, return `whitelist` unchanged.
// Note: acquires dispatcher lock indirectly via `state.all_tool_names()`.
// Callers must not hold the dispatcher lock already; the agent lock
// (held by send_message) is acquired before this call.
fn apply_blacklist(
    whitelist: Option<Vec<String>>,
    blacklist: &[String],
    state: &AppState,
) -> Option<Vec<String>> {
    if blacklist.is_empty() {
        return whitelist;
    }
    match whitelist {
        Some(list) => Some(
            list.into_iter()
                .filter(|t| !blacklist.contains(t))
                .collect(),
        ),
        None => {
            let names = state.all_tool_names();
            Some(
                names
                    .into_iter()
                    .filter(|t| !blacklist.contains(t))
                    .collect(),
            )
        }
    }
}

/// What the model is told about the session at the start of a turn: the
/// user's selection, the head's markers, and what the head itself holds.
///
/// `state` is the head node's state, or `None` when there is no head or it
/// cannot be read, in which case the turn still gets its selection and
/// markers. Tracks (#408) and the master chain (#460) are read from it,
/// and so are the buses (#552): without them the model learned a bus only
/// from its own `create_bus` result, or from the error an unknown name got.
fn session_context_for(
    selection: Option<Range>,
    markers: Vec<session::Annotation>,
    head: Option<String>,
    state: Option<&session::SessionState>,
) -> ai::SessionContext {
    let (tracks, master_effects) = state
        .map(|state| {
            (
                ai::TrackBrief::from_state(state),
                ai::SessionContext::master_effects_from_state(state),
            )
        })
        .unwrap_or_default();
    ai::SessionContext {
        selection,
        markers,
        head,
        tracks,
        buses: state.map(ai::BusBrief::from_state).unwrap_or_default(),
        master_effects,
    }
}

#[tauri::command]
pub async fn send_message<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    text: String,
    disabled_tools: Vec<String>,
) -> CmdResult<()> {
    // Build the per-turn SessionContext from the current selection, the
    // annotations on the store head, and the head's tracks (#408), buses
    // (#552) and master chain (#460). We snapshot these before acquiring
    // the agent lock to minimise the lock hold time.
    let selection = state.selection_snapshot();
    // On the blocking pool: a message sent while a tool holds the store
    // would otherwise park a worker here for as long as the tool runs, and
    // reading a track's clip rates opens its source files.
    let session_ctx = Some(
        blocking(&state, move |state| {
            Ok(match state.store_handle() {
                None => session_context_for(selection, vec![], None, None),
                Some(store_arc) => {
                    let store = lock_std(&*store_arc, "store")?;
                    match store.head() {
                        None => session_context_for(selection, vec![], None, None),
                        Some(head) => {
                            let markers = store.annotations_for(head).unwrap_or_default();
                            // A head that cannot be read still gets its selection
                            // and markers; the turn is not the place to fail.
                            let node = store.get(head).ok();
                            session_context_for(
                                selection,
                                markers,
                                Some(head.to_hex()),
                                node.as_ref().map(|node| &node.state),
                            )
                        }
                    }
                }
            })
        })
        .await?,
    );

    // Hold the agent lock for the duration of the turn. Phase 1 has a
    // single chat thread, so serialised turns are correct (the user
    // cannot race themselves). The lock is `tokio::sync::Mutex` because
    // we hold it across `.await`.
    let mut agent_guard = state.agent.lock().await;
    let agent = agent_guard.as_mut().ok_or_else(|| no_agent_error(&state))?;

    // The closure must be `FnMut` and synchronous (per `Agent::turn`'s
    // signature). We capture the AppHandle by clone so each emit is
    // independent; emit failures (the receiver window has gone away)
    // are logged rather than aborting the turn.
    //
    // Nothing here tracks whether the plan gate is open (#251): the gate
    // (`AppState::plan_gate`) is open exactly while the turn waits on a
    // card, and a turn that ends, times out or is dropped closes it.
    let app_handle = app.clone();
    let on_event = move |event: ai::AgentEvent| emit_agent_event(&app_handle, event);

    // Apply the per-turn disabled-tools blacklist. We snapshot the
    // agent's current whitelist, compute an effective whitelist that
    // excludes the disabled tools, swap it in for the duration of this
    // turn, and restore the original afterwards — even on error.
    //
    // The effective list can need the dispatcher's tool names, and the
    // dispatcher lock can be held by a running tool, so it is worked out
    // on the blocking pool. That is an `.await`, and the whitelist must
    // not be left out of the agent across it: it is read here without
    // being kept out, and swapped for good once there is nothing to wait
    // for.
    let disabled_for_resume = disabled_tools.clone();
    let current = agent.swap_tool_whitelist(None);
    agent.swap_tool_whitelist(current.clone());
    let effective = {
        let current = current.clone();
        blocking(&state, move |state| {
            Ok(apply_blacklist(current, &disabled_tools, state))
        })
        .await?
    };
    agent.swap_tool_whitelist(effective); // put effective in

    // A turn is about to start with nothing running: the moment the agent's
    // ChatGPT provider takes on what Test and the model list found out
    // since the last one (finding 7 of #695), and the only one. A new message
    // also supersedes one kept for a session that ended (G9).
    state.chatgpt.turn_boundary();
    state.chatgpt.clear_pending();
    // The account this turn runs for. A message it cannot send is kept only
    // for this one (see `ChatGptHandle::keep_pending`).
    let generation = state.chatgpt.account_generation();
    let kept_text = text.clone();
    let history_before = agent.conversation().len();

    let turn_result = agent
        .turn_with_context(text, session_ctx.as_ref(), on_event)
        .await;

    // Restore the original whitelist regardless of turn success/failure.
    // Restore happens before the `?` propagation so it is guaranteed even
    // on Err. Panics inside an async Tokio task surface as task failures
    // (not process panics), so the agent lock is released and the restore
    // is visible once the task unwinds — acceptable for this use-case.
    agent.swap_tool_whitelist(current);

    // The rung the turn's provider ended on is kept for the next agent.
    state.chatgpt.end_of_turn();
    let outcome = match turn_result {
        Ok(_) => Ok(()),
        // The ChatGPT plan's failures are told apart, in a form the window
        // can read (`plan_usage_text`), and none is retried on another
        // provider.
        Err(ai::Error::PlanUsage(error)) => {
            if error.code() == "session_ended" {
                keep_message_for_a_new_sign_in(
                    &state,
                    generation,
                    agent,
                    kept_text,
                    disabled_for_resume,
                    history_before,
                );
            }
            Err(crate::chatgpt::plan_usage_text(&error))
        }
        Err(other) => Err(CommandError::from(other).into()),
    };
    // A refresh inside the turn can have ended the session.
    state.chatgpt.publish();
    outcome
}

/// A turn ended because the ChatGPT session did (G9): keep what the person
/// sent, so the window can offer **Continue with ChatGPT** and send it again
/// once they have signed in (`chatgpt_take_pending_message`).
///
/// If the turn got no further than sending the message, the message is taken
/// back off the conversation, so sending it again does not join a second
/// copy onto the first, and it is sent again as typed. If tools had run or
/// the model had answered, the conversation holds all of that and the message
/// is not repeated: a line asking the model to carry on is sent instead.
fn keep_message_for_a_new_sign_in(
    state: &AppState,
    generation: u64,
    agent: &mut ai::Agent,
    text: String,
    disabled_tools: Vec<String>,
    history_before: usize,
) {
    let withdrawn = agent.withdraw_unanswered_text(&text);
    let progressed = !withdrawn && agent.conversation().len() > history_before;
    // Not kept if the person signed out, started over or changed account
    // while the turn ran: it would be offered to whoever signs in next.
    state.chatgpt.keep_pending(
        generation,
        crate::chatgpt::PendingMessage {
            resume_text: if progressed {
                crate::chatgpt::CONTINUE_TEXT.to_string()
            } else {
                text.clone()
            },
            text,
            disabled_tools,
            progressed,
        },
    );
}

/// Forward a single [`ai::AgentEvent`] to the Tauri event bus.
///
/// Emit failures are logged at `warn` and swallowed: an emit error
/// usually means the receiving window has been closed, in which case
/// continuing the turn (or letting the agent finish so the conversation
/// history stays consistent) is the right call.
fn emit_agent_event<R: tauri::Runtime>(app: &AppHandle<R>, event: ai::AgentEvent) {
    match event {
        ai::AgentEvent::TextDelta(text) => {
            if let Err(e) = app.emit(TEXT_DELTA, TextDeltaPayload { text }) {
                tracing::warn!(error = %e, "failed to emit text-delta");
            }
        }
        ai::AgentEvent::ToolCallStart { name, id } => {
            if let Err(e) = app.emit(TOOL_CALL, ToolCallPayload { name, id }) {
                tracing::warn!(error = %e, "failed to emit tool-call");
            }
        }
        ai::AgentEvent::ToolCallEnd { id, ok, view } => {
            let payload = ToolCallEndPayload {
                id,
                ok,
                not_run: false,
                view,
            };
            if let Err(e) = app.emit(TOOL_CALL_END, payload) {
                tracing::warn!(error = %e, "failed to emit tool-call-end");
            }
        }
        // Same event, so the badge's lifecycle ends the way it always
        // does; `not_run` is what tells the UI it was never a failure.
        ai::AgentEvent::ToolCallNotRun { id } => {
            let payload = ToolCallEndPayload {
                id,
                ok: false,
                not_run: true,
                view: None,
            };
            if let Err(e) = app.emit(TOOL_CALL_END, payload) {
                tracing::warn!(error = %e, "failed to emit tool-call-end");
            }
        }
        ai::AgentEvent::NodeCreated(id) => {
            let payload = NodeCreatedPayload {
                node_id: id.to_hex(),
            };
            if let Err(e) = app.emit(NODE_CREATED, payload) {
                tracing::warn!(error = %e, "failed to emit node-created");
            }
        }
        ai::AgentEvent::Done => {
            if let Err(e) = app.emit(DONE, DonePayload {}) {
                tracing::warn!(error = %e, "failed to emit done");
            }
        }
        ai::AgentEvent::Plan { steps } => {
            if let Err(e) = app.emit(PLAN, PlanPayload { steps }) {
                tracing::warn!(error = %e, "failed to emit plan");
            }
        }
        ai::AgentEvent::PlanRejected => {
            if let Err(e) = app.emit(PLAN_REJECTED, ()) {
                tracing::warn!(error = %e, "failed to emit plan rejection");
            }
        }
        ai::AgentEvent::PlanUnavailable {
            reason,
            first_edit_held,
        } => {
            let payload = PlanUnavailablePayload {
                reason,
                first_edit_held,
            };
            if let Err(e) = app.emit(PLAN_UNAVAILABLE, payload) {
                tracing::warn!(error = %e, "failed to emit plan-unavailable");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// approve_plan
// ---------------------------------------------------------------------------

/// Turn "plan before acting" on or off.
///
/// With it on, no edit runs without approval: the model's plan is shown
/// first, and when it writes none the first step that would change the
/// session is shown instead (#415).
///
/// Held on `AppState` rather than the agent because the agent is rebuilt
/// on every key, model or base-URL change, and a preference that
/// silently reset itself would be worse than not having one. It is also
/// saved to `~/.edytlab/settings.json` and read back at launch (#569): it
/// is an approval gate, so one that came back off after a restart would
/// let the next edits through with no card.
///
/// The choice applies to this launch whatever the disk does. If it could
/// not be saved, the answer is an error that says so; the composer then
/// asks `get_plan_first` what is in force rather than assuming the click
/// failed.
#[tauri::command]
pub async fn set_plan_first(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    // Applied and saved before the rebuild, which waits for any turn in
    // progress to end: the choice must not wait on that to be kept.
    let saved = state.save_plan_first(enabled);
    if let Err(e) = &saved {
        tracing::warn!(error = %e, "could not save the Plan first setting");
    }
    crate::agent_settings::reapply(state.inner()).await?;
    saved.map_err(CommandError::PlanFirstNotSaved)?;
    Ok(())
}

/// Whether Plan first is on: what was saved at the last quit when the app
/// has just started, then whatever `set_plan_first` has set since.
#[tauri::command]
pub async fn get_plan_first(state: State<'_, AppState>) -> CmdResult<bool> {
    Ok(state.plan_first.load(std::sync::atomic::Ordering::SeqCst))
}

/// Decline a plan. Answers the plan gate with a rejection, so the waiting
/// turn wakes and ends cleanly having run no tools and appended no node.
///
/// With no card open, or one already answered, there is nothing to answer
/// and this does nothing (#251): the gate takes exactly one answer.
#[tauri::command]
pub async fn reject_plan(state: State<'_, AppState>) -> CmdResult<()> {
    state.plan_gate.answer(ai::plan_gate::Answer::Reject);
    Ok(())
}

/// One step of the card, as the user left it. The tool is carried along
/// with the (possibly edited) description because the description alone
/// reads "track: 1": without the tool the model has to guess what to run
/// with it from its earlier `tool_use`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct EditedStep {
    #[serde(default)]
    pub tool: String,
    pub description: String,
}

/// The message that tells the model what the user changed, or `None`
/// when there is nothing to say.
///
/// Each line reads `{n}. {tool} — {description}`, the way the card shows
/// it, so the model sees the tool and the arguments as the user did. A
/// step with no tool (a plan the model wrote without naming one) is just
/// `{n}. {description}`.
fn revision_text(steps: &[EditedStep]) -> Option<String> {
    if steps.is_empty() {
        return None;
    }
    let formatted = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let tool = s.tool.trim();
            if tool.is_empty() {
                format!("{}. {}", i + 1, s.description)
            } else {
                format!("{}. {} — {}", i + 1, tool, s.description)
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!(
        "I've updated the plan. Please follow these revised steps instead:\n{formatted}"
    ))
}

/// What the user's Run click says to the gate: an approval, or, when they
/// changed steps, an approval with the revision worded for the model.
fn run_answer(steps: Option<&[EditedStep]>) -> ai::plan_gate::Answer {
    match steps.and_then(revision_text) {
        Some(text) => ai::plan_gate::Answer::Revise(text),
        None => ai::plan_gate::Answer::Approve,
    }
}

/// Called by the frontend "Run" button. Answers the plan gate in
/// `AppState`, unblocking the turn loop. What is approved is whatever
/// the card showed: a plan, or the held first edit (#415).
///
/// Deliberately does NOT acquire the agent mutex — `send_message` holds
/// it across its `.await` points, so touching the agent here would
/// deadlock. The gate lives independently on `AppState`, and answering
/// it is a plain call.
///
/// When `steps` is non-empty the edited steps, each with its tool, travel
/// in the answer as `{n}. {tool} — {description}` lines. For a plan the
/// agent loop appends the text to the conversation so the model executes
/// the user's modified plan rather than the original one. For a held edit
/// nothing runs: the model is given the revision and proposes again.
///
/// A stray Run — on a card that should already have gone away, or a
/// second click on one already answered — is a no-op (#251). The gate
/// has no question open to take it, so it is neither banked for the
/// next turn nor carries its revision into one.
#[tauri::command]
pub async fn approve_plan(
    state: State<'_, AppState>,
    steps: Option<Vec<EditedStep>>,
) -> CmdResult<()> {
    state.plan_gate.answer(run_answer(steps.as_deref()));
    Ok(())
}

// ---------------------------------------------------------------------------
// E1: set_selection_context
// ---------------------------------------------------------------------------

/// Push the user's current timeline selection from the frontend into
/// the app state. Called whenever the waveform selection changes so the
/// next `send_message` turn can splice the selection into the system
/// prompt via `SessionContext`.
///
/// Pass `null` / `None` to clear the selection.
#[tauri::command]
pub fn set_selection_context(state: State<'_, AppState>, range: Option<Range>) -> CmdResult<()> {
    state.set_selection(range);
    Ok(())
}

/// Ask a running long tool to stop at its next checkpoint (#169 §1).
///
/// `batch_apply` checks between files, so a cancel never leaves a
/// project whose history ends halfway through a chain. Setting the flag
/// when nothing is running is harmless: the next run clears it before
/// its first file.
#[tauri::command]
pub fn cancel_long_running_tool() -> CmdResult<()> {
    tools::progress::request_cancel();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::test_support::empty_session_state;
    use super::*;
    use session::SessionState;

    fn step(tool: &str, description: &str) -> EditedStep {
        EditedStep {
            tool: tool.to_string(),
            description: description.to_string(),
        }
    }

    /// An edited held step used to reach the model as `1. track: 1`, with
    /// the tool left for it to guess from its earlier `tool_use`. The
    /// override names the tool, in the card's own `tool — description`
    /// form.
    #[test]
    fn revision_text_names_each_steps_tool() {
        assert_eq!(
            revision_text(&[step("reverse", "track: 1")]).as_deref(),
            Some(
                "I've updated the plan. Please follow these revised steps instead:\n\
                 1. reverse — track: 1"
            )
        );

        let two = revision_text(&[step("reverse", "track: 1"), step("normalize", "track: 2")])
            .expect("two steps");
        assert!(
            two.ends_with("\n1. reverse — track: 1\n2. normalize — track: 2"),
            "{two}"
        );

        // A plan step the model wrote without a tool keeps the old form,
        // and a tool that is only whitespace counts as none.
        let bare =
            revision_text(&[step("", "just text"), step("  ", "more text")]).expect("two steps");
        assert!(bare.ends_with("\n1. just text\n2. more text"), "{bare}");

        assert_eq!(revision_text(&[]), None);
    }

    /// What the Run click tells the plan gate (ADR 0002): an approval when
    /// nothing was changed, and a revision worded exactly as `revision_text`
    /// words it when something was. The gate carries the text as given, so
    /// this is the wording the model reads.
    #[test]
    fn a_run_click_answers_an_approval_or_the_worded_revision() {
        use ai::plan_gate::Answer;

        assert_eq!(run_answer(None), Answer::Approve);
        assert_eq!(run_answer(Some(&[])), Answer::Approve);

        assert_eq!(
            run_answer(Some(&[step("reverse", "track: 1")])),
            Answer::Revise(
                "I've updated the plan. Please follow these revised steps instead:\n\
                 1. reverse — track: 1"
                    .to_string()
            )
        );

        let steps = [step("reverse", "track: 1"), step("", "just text")];
        assert_eq!(
            run_answer(Some(&steps)),
            Answer::Revise(revision_text(&steps).expect("two steps"))
        );
    }

    #[test]
    fn an_edited_step_may_arrive_without_a_tool() {
        let steps: Vec<EditedStep> =
            serde_json::from_str(r#"[{"description":"track: 1"}]"#).expect("tool is optional");
        assert_eq!(steps[0].tool, "");
        assert_eq!(
            revision_text(&steps)
                .as_deref()
                .map(|t| t.ends_with("\n1. track: 1")),
            Some(true)
        );
    }

    /// A head with a bus and a track that sends to it, as the session holds
    /// them.
    fn state_with_a_reverb_bus() -> (SessionState, uuid::Uuid) {
        let bus_id = uuid::Uuid::new_v4();
        let mut state = empty_session_state();
        state.bus_routing.buses.push(session::Bus {
            id: bus_id,
            name: "Reverb".into(),
            effects: vec![session::EffectInstance {
                kind: "reverb".into(),
                params: serde_json::json!({}),
                bypassed: true,
            }],
        });
        state.tracks.push(session::Track {
            id: session::TrackId::new(),
            name: "vocal".into(),
            clips: vec![],
            gain_db: 0.0,
            pan: 0.0,
            muted: false,
            soloed: false,
            effects: vec![],
            sends: vec![session::Send {
                bus_id,
                level_db: -6.0,
            }],
        });
        (state, bus_id)
    }

    /// The turn's context names the head's buses (#552). It used to carry
    /// the tracks and the master chain and nothing of the buses, so the
    /// model could name a bus only after a refused tool call.
    #[test]
    fn the_turn_context_carries_the_heads_buses() {
        let (state, bus_id) = state_with_a_reverb_bus();

        let ctx = session_context_for(None, vec![], Some("ab12".into()), Some(&state));

        assert_eq!(ctx.buses.len(), 1, "{:?}", ctx.buses);
        assert_eq!(ctx.buses[0].name, "Reverb");
        assert_eq!(ctx.buses[0].id, bus_id.to_string());
        assert_eq!(ctx.buses[0].effects, ["reverb (bypassed)"]);
        assert_eq!(ctx.buses[0].sends.len(), 1);
        assert_eq!(ctx.buses[0].sends[0].track, 0);
        assert_eq!(ctx.buses[0].sends[0].track_name, "vocal");

        // And it reaches the text the model reads.
        let text = ai::render_session_block(&ctx);
        assert!(text.contains("## buses"), "{text}");
        assert!(text.contains(&bus_id.to_string()), "{text}");
    }

    /// Everything else the context held is still there, and a session with
    /// no buses has none in it.
    #[test]
    fn the_turn_context_keeps_the_tracks_the_master_and_the_selection() {
        let (mut state, _) = state_with_a_reverb_bus();
        state.bus_routing.buses.clear();
        state.tracks[0].sends.clear();
        state.master_chain.push(session::EffectInstance {
            kind: "limiter".into(),
            params: serde_json::json!({}),
            bypassed: false,
        });
        let selection = Some(Range {
            start_sec: 1.0,
            end_sec: 2.0,
        });

        let ctx = session_context_for(selection, vec![], Some("ab12".into()), Some(&state));

        assert!(ctx.buses.is_empty(), "{:?}", ctx.buses);
        assert_eq!(ctx.tracks.len(), 1);
        assert_eq!(ctx.master_effects, ["limiter"]);
        assert_eq!(ctx.selection, selection);
        assert_eq!(ctx.head.as_deref(), Some("ab12"));
        assert!(!ai::render_session_block(&ctx).contains("## buses"));
    }

    /// A head that cannot be read still gets its selection and markers.
    #[test]
    fn an_unreadable_head_still_gets_its_selection() {
        let selection = Some(Range {
            start_sec: 0.5,
            end_sec: 1.5,
        });

        let ctx = session_context_for(selection, vec![], Some("ab12".into()), None);

        assert_eq!(ctx.selection, selection);
        assert!(ctx.tracks.is_empty() && ctx.buses.is_empty());
        assert!(ctx.master_effects.is_empty());
    }

    #[test]
    fn list_capabilities_returns_built_in_tools() {
        let state = AppState::new();
        let dispatcher = state.dispatcher.lock().unwrap();
        let schemas = dispatcher.tool_schemas();
        drop(dispatcher);

        // Sanity: the dispatcher exposes at least the tools the user
        // sees on day one — `load`, `gain`, and `render_preview` are
        // load-bearing for the rest of the chat-UI work.
        let names: Vec<&str> = schemas
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s.get("name").and_then(|v| v.as_str()))
            .collect();
        assert!(names.contains(&"load"), "missing load tool");
        assert!(names.contains(&"gain"), "missing gain tool");
        assert!(
            names.contains(&"render_preview"),
            "missing render_preview tool"
        );

        // Category map covers the names we explicitly group.
        assert_eq!(super::category_for("load"), "session");
        assert_eq!(super::category_for("reorder_tracks"), "session");
        assert_eq!(super::category_for("transcribe"), "analysis");
        assert_eq!(super::category_for("diarize"), "analysis");
        assert_eq!(super::category_for("fork_node"), "history");
        assert_eq!(super::category_for("label"), "annotation");
        // Anything unmapped lands in `audio` so new tools render without
        // a code change to `category_for`.
        assert_eq!(super::category_for("some_future_tool"), "audio");
    }

    // ------------------------------------------------------------------
    // apply_blacklist tests
    // ------------------------------------------------------------------

    /// Helper: exercise the filtering logic used by `apply_blacklist` for the
    /// `Some(whitelist)` branch without needing a real `AppState`.
    fn filter_whitelist(whitelist: Vec<String>, blacklist: &[String]) -> Vec<String> {
        whitelist
            .into_iter()
            .filter(|t| !blacklist.contains(t))
            .collect()
    }

    #[test]
    fn apply_blacklist_filters_disabled_from_profile_whitelist() {
        // With a profile whitelist [load, gain, fade], disabling [gain]
        // should produce [load, fade].
        let whitelist = vec!["load".to_string(), "gain".to_string(), "fade".to_string()];
        let blacklist = vec!["gain".to_string()];
        let result = filter_whitelist(whitelist, &blacklist);
        assert_eq!(result, vec!["load", "fade"]);
    }

    #[test]
    fn apply_blacklist_empty_blacklist_returns_whitelist_unchanged() {
        let whitelist = vec!["load".to_string(), "gain".to_string()];
        let blacklist: Vec<String> = vec![];
        let result = filter_whitelist(whitelist.clone(), &blacklist);
        assert_eq!(result, whitelist);
    }

    #[test]
    fn apply_blacklist_blacklist_not_in_whitelist_is_noop() {
        // Disabling a tool that isn't in the whitelist should not change it.
        let whitelist = vec!["load".to_string(), "gain".to_string()];
        let blacklist = vec!["unknown_tool".to_string()];
        let result = filter_whitelist(whitelist.clone(), &blacklist);
        assert_eq!(result, whitelist);
    }

    #[test]
    fn apply_blacklist_none_whitelist_returns_all_tools_minus_blacklist() {
        // When there is no profile whitelist (None), apply_blacklist should
        // expand to all registered tool names and then remove the blacklisted
        // ones — returning Some(filtered_all_tools).
        let state = AppState::new();
        let all_names = state.all_tool_names();
        assert!(
            !all_names.is_empty(),
            "dispatcher must expose at least one tool"
        );

        // Pick any two real tool names to blacklist.
        let blacklist: Vec<String> = all_names.iter().take(2).cloned().collect();

        let result = apply_blacklist(None, &blacklist, &state);

        // Result must be Some.
        let filtered =
            result.expect("expected Some when whitelist is None and blacklist is non-empty");

        // Must not contain the blacklisted tools.
        for name in &blacklist {
            assert!(
                !filtered.contains(name),
                "blacklisted tool '{name}' should not appear in result"
            );
        }

        // Must contain every tool that was NOT blacklisted.
        for name in &all_names {
            if !blacklist.contains(name) {
                assert!(
                    filtered.contains(name),
                    "non-blacklisted tool '{name}' should appear in result"
                );
            }
        }

        // The filtered list length should equal all_names minus the blacklist.
        assert_eq!(filtered.len(), all_names.len() - blacklist.len());
    }
}
