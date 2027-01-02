//! The agent: a chat turn, the plan gate and what the window tells a running turn.

use tools::Range;

use crate::error::{lock_std, no_agent_error, CommandError};
use crate::host::Host;
use crate::state::Workspace;
use crate::{agent_settings, chatgpt, events};

use super::blocking;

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
    state: &Workspace,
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

/// The running turn's Stop in [`Workspace::chat_stop`], for as long as
/// this lives (#1454).
struct StopSlot<'a> {
    ws: &'a Workspace,
    stop: std::sync::Arc<tokio::sync::Notify>,
}

impl<'a> StopSlot<'a> {
    fn arm(ws: &'a Workspace) -> Self {
        let stop = std::sync::Arc::new(tokio::sync::Notify::new());
        if let Ok(mut slot) = ws.chat_stop.lock() {
            *slot = Some(std::sync::Arc::clone(&stop));
        }
        Self { ws, stop }
    }

    /// Resolves once Stop is pressed, including before this was awaited.
    async fn notified(&self) {
        self.stop.notified().await;
    }
}

impl Drop for StopSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.ws.chat_stop.lock() {
            if slot
                .as_ref()
                .is_some_and(|s| std::sync::Arc::ptr_eq(s, &self.stop))
            {
                *slot = None;
            }
        }
    }
}

/// Run one chat turn with `text`, with `disabled_tools` left out of the
/// tools the model may call for this turn. The turn's events (text, tool
/// calls, the plan card) go out through `host` as they happen; the answer is
/// `()` once the turn ends.
///
/// Async, unlike the other bodies: it holds the agent's lock across the
/// model's replies. Each wait on a lock a running tool can hold is inside
/// [`blocking`], so it waits on the blocking pool, not on one of the
/// runtime's workers (#498); `tests/main_thread_commands.rs` reads this body
/// through the desktop's shim.
pub async fn send_message(
    ws: &Workspace,
    host: &dyn Host,
    text: String,
    disabled_tools: Vec<String>,
) -> Result<(), CommandError> {
    // Build the per-turn SessionContext from the current selection, the
    // annotations on the store head, and the head's tracks (#408), buses
    // (#552) and master chain (#460). We snapshot these before acquiring
    // the agent lock to minimise the lock hold time.
    // Stop (#1454) is armed before anything waits, so a Stop pressed while
    // the context is read or the agent's lock is awaited still lands: the
    // notification is kept until the turn below waits on it. The guard
    // disarms it however this returns.
    let stop = StopSlot::arm(ws);
    let selection = ws.selection_snapshot();
    // On the blocking pool: a message sent while a tool holds the store
    // would otherwise park a worker here for as long as the tool runs, and
    // reading a track's clip rates opens its source files.
    let session_ctx = Some(
        blocking(ws, move |state| {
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
    let mut agent_guard = ws.agent.lock().await;
    let agent = agent_guard.as_mut().ok_or_else(|| no_agent_error(ws))?;

    // The closure must be `FnMut` and synchronous (per `Agent::turn`'s
    // signature). Each event goes out through the host; a host with no one
    // listening (the window has gone away) drops it rather than aborting
    // the turn.
    //
    // Nothing here tracks whether the plan gate is open (#251): the gate
    // (`Workspace::plan_gate`) is open exactly while the turn waits on a
    // card, and a turn that ends, times out or is dropped closes it.
    // The calls announced as they streamed and not yet ended, so a stopped
    // turn can end their badges.
    let open_calls = std::sync::Mutex::new(Vec::<String>::new());
    let on_event = |event: ai::AgentEvent| {
        if let Ok(mut open) = open_calls.lock() {
            match &event {
                ai::AgentEvent::ToolCallStart { id, .. } => open.push(id.clone()),
                ai::AgentEvent::ToolCallEnd { id, .. } | ai::AgentEvent::ToolCallNotRun { id } => {
                    open.retain(|o| o != id);
                }
                _ => {}
            }
        }
        events::forward_agent_event(host, event);
    };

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
        blocking(ws, move |state| {
            Ok(apply_blacklist(current, &disabled_tools, state))
        })
        .await?
    };
    agent.swap_tool_whitelist(effective); // put effective in

    // A turn is about to start with nothing running: the moment the agent's
    // ChatGPT provider takes on what Test and the model list found out
    // since the last one (finding 7 of #695), and the only one. A new message
    // also supersedes one kept for a session that ended (G9).
    ws.chatgpt.turn_boundary();
    ws.chatgpt.clear_pending();
    // The account this turn runs for. A message it cannot send is kept only
    // for this one (see `ChatGptHandle::keep_pending`).
    let generation = ws.chatgpt.account_generation();
    let kept_text = text.clone();
    let history_before = agent.conversation().len();

    // The turn before may have ended on Stop, which also stopped its MCP
    // tool calls; this one's may run. No other turn runs now: this one
    // holds the agent.
    ws.mcp.allow_calls();

    // Stop (#1454): the turn is dropped at its next wait (a model reply
    // streaming in, a plan or a held step waiting for an answer). A step's
    // tools run without a wait between them, so a step that has started
    // finishes (an MCP tool's call ends at once, answering that it was
    // stopped, #1461), and the history stays whole: what the model said is kept
    // only once its reply is complete, and a held step dropped mid-wait is
    // answered "not run" (`ApprovalWait`).
    let turn_result = tokio::select! {
        result = agent.turn_with_context(text, session_ctx.as_ref(), on_event) => Some(result),
        () = stop.notified() => None,
    };
    let stopped = turn_result.is_none();
    if stopped {
        // A message the model had not answered is taken back, so it is not
        // joined onto the next one and done after all.
        agent.withdraw_unanswered_message();
        // Calls that streamed in but never ran end as "not run", and what
        // streamed in before the Stop is shown as the reply.
        for id in open_calls.lock().map(|o| o.clone()).unwrap_or_default() {
            events::forward_agent_event(host, ai::AgentEvent::ToolCallNotRun { id });
        }
        events::forward_agent_event(host, ai::AgentEvent::Done);
    }
    let turn_result = turn_result.unwrap_or_else(|| Ok(ai::TurnResult::default()));

    // Restore the original whitelist regardless of turn success/failure.
    // Restore happens before the `?` propagation so it is guaranteed even
    // on Err. Panics inside an async Tokio task surface as task failures
    // (not process panics), so the agent lock is released and the restore
    // is visible once the task unwinds — acceptable for this use-case.
    agent.swap_tool_whitelist(current);

    // The rung the turn's provider ended on is kept for the next agent.
    ws.chatgpt.end_of_turn();
    let outcome = match turn_result {
        Ok(_) => Ok(()),
        // The ChatGPT plan's failures are told apart, in a form the window
        // can read (`plan_usage_text`), and none is retried on another
        // provider.
        Err(ai::Error::PlanUsage(error)) => {
            if error.code() == "session_ended" {
                keep_message_for_a_new_sign_in(
                    ws,
                    generation,
                    agent,
                    kept_text,
                    disabled_for_resume,
                    history_before,
                );
            }
            Err(CommandError::PlanUsage(chatgpt::plan_usage_text(&error)))
        }
        Err(other) => Err(CommandError::from(other)),
    };
    // A refresh inside the turn can have ended the session.
    ws.chatgpt.publish();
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
    state: &Workspace,
    generation: u64,
    agent: &mut ai::Agent,
    text: String,
    disabled_tools: Vec<String>,
    history_before: usize,
) {
    let withdrawn = agent.withdraw_unanswered_message();
    let progressed = !withdrawn && agent.conversation().len() > history_before;
    // Not kept if the person signed out, started over or changed account
    // while the turn ran: it would be offered to whoever signs in next.
    state.chatgpt.keep_pending(
        generation,
        chatgpt::PendingMessage {
            resume_text: if progressed {
                chatgpt::CONTINUE_TEXT.to_string()
            } else {
                text.clone()
            },
            text,
            disabled_tools,
            progressed,
        },
    );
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
/// Held on `Workspace` rather than the agent because the agent is rebuilt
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
pub async fn set_plan_first(
    ws: &Workspace,
    _host: &dyn Host,
    enabled: bool,
) -> Result<(), CommandError> {
    // Applied and saved before the rebuild, which waits for any turn in
    // progress to end: the choice must not wait on that to be kept.
    let saved = ws.save_plan_first(enabled);
    if let Err(e) = &saved {
        tracing::warn!(error = %e, "could not save the Plan first setting");
    }
    agent_settings::reapply(ws).await?;
    saved.map_err(CommandError::PlanFirstNotSaved)?;
    Ok(())
}

/// Whether Plan first is on: what was saved at the last quit when the app
/// has just started, then whatever `set_plan_first` has set since.
pub fn get_plan_first(ws: &Workspace, _host: &dyn Host) -> Result<bool, CommandError> {
    Ok(ws.plan_first.load(std::sync::atomic::Ordering::SeqCst))
}

/// Decline a plan. Answers the plan gate with a rejection, so the waiting
/// turn wakes and ends cleanly having run no tools and appended no node.
///
/// With no card open, or one already answered, there is nothing to answer
/// and this does nothing (#251): the gate takes exactly one answer.
pub fn reject_plan(ws: &Workspace, _host: &dyn Host) -> Result<(), CommandError> {
    ws.plan_gate.answer(ai::plan_gate::Answer::Reject);
    Ok(())
}

/// One step of the card, as the user left it. The tool is carried along
/// with the (possibly edited) description because the description alone
/// reads "track: 1": without the tool the model has to guess what to run
/// with it from its earlier `tool_use`.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct EditedStep {
    /// The tool the step runs; empty for a plan step the model wrote
    /// without one.
    #[serde(default)]
    pub tool: String,
    /// The step as the card shows it, possibly edited.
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
/// `Workspace`, unblocking the turn loop. What is approved is whatever
/// the card showed: a plan, or the held first edit (#415).
///
/// Deliberately does NOT acquire the agent mutex — `send_message` holds
/// it across its `.await` points, so touching the agent here would
/// deadlock. The gate lives independently on `Workspace`, and answering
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
pub fn approve_plan(
    ws: &Workspace,
    _host: &dyn Host,
    steps: Option<Vec<EditedStep>>,
) -> Result<(), CommandError> {
    ws.plan_gate.answer(run_answer(steps.as_deref()));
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
pub fn set_selection_context(
    ws: &Workspace,
    _host: &dyn Host,
    range: Option<Range>,
) -> Result<(), CommandError> {
    ws.set_selection(range);
    Ok(())
}

/// Stop the chat turn that is running, if one is (#1454). It ends at its
/// next wait: a step whose tools have started finishes first, though an MCP
/// tool stops waiting for its server at once and answers that it was
/// stopped (#1461), and a long tool has its own Cancel
/// ([`cancel_long_running_tool`]). Answers whether a turn was running.
pub fn stop_chat_turn(ws: &Workspace, _host: &dyn Host) -> Result<bool, CommandError> {
    let stop = lock_std(&ws.chat_stop, "chat stop")?.take();
    Ok(match stop {
        Some(stop) => {
            // A tool runs to its end before the turn reaches a wait, and an
            // MCP tool's end can be two minutes away (#1461): its wait is
            // ended here, as the server is told.
            ws.mcp.stop_calls();
            stop.notify_one();
            true
        }
        None => false,
    })
}

/// Ask a running long tool to stop at its next checkpoint (#169 §1).
///
/// `batch_apply` checks between files, so a cancel never leaves a
/// project whose history ends halfway through a chain. Setting the flag
/// when nothing is running is harmless: the next run clears it before
/// its first file.
///
/// The flag is the workspace's own (`Workspace::progress`, ADR 0013 §9), so
/// on a host with several workspaces it stops only this one's tool. On the
/// desktop it is also the process's, so the timer's Cancel is the same.
pub fn cancel_long_running_tool(ws: &Workspace, _host: &dyn Host) -> Result<(), CommandError> {
    ws.progress.request_cancel();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use session::SessionState;

    #[tokio::test]
    async fn work_an_async_body_puts_on_the_blocking_pool_runs_under_the_path_guard() {
        let in_scope = |ws: &Workspace| {
            let ws = ws.clone();
            async move { blocking(&ws, |_| Ok(tools::confine::current().is_some())).await }
        };
        assert!(!in_scope(&Workspace::new()).await.unwrap());

        let dir = tempfile::tempdir().expect("tempdir");
        let web = Workspace::new();
        web.confine_tools(dir.path(), &[]).expect("confine");
        assert!(in_scope(&web).await.unwrap());
    }

    fn empty_session_state() -> SessionState {
        SessionState {
            tracks: Vec::new(),
            bus_routing: session::BusGraph::default(),
            master_chain: Vec::new(),
            tempo_map: session::TempoMap::default(),
            key_map: None,
            transcript: None,
            sample_rate: 48_000,
            length_samples: 0,
            annotations: Vec::new(),
            sync_lock: false,
        }
    }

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

    // ------------------------------------------------------------------
    // apply_blacklist tests
    // ------------------------------------------------------------------

    /// Helper: exercise the filtering logic used by `apply_blacklist` for the
    /// `Some(whitelist)` branch without needing a real `Workspace`.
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
        let state = Workspace::new();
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

    /// A model server that takes each request, answers with `first` (the
    /// start of a streamed reply, or nothing) and then goes quiet with the
    /// connection open.
    /// One HTTP request off `socket`: the head up to the blank line, then
    /// exactly as much body as its `content-length` says, however slowly the
    /// pieces arrive (#1475: reading until the socket went quiet for 200 ms
    /// cut a large request short on a loaded runner).
    async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut request = Vec::new();
        let mut chunk = [0u8; 16384];
        let body_at = loop {
            if let Some(i) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => return String::from_utf8_lossy(&request).into_owned(),
                Ok(n) => request.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&request[..body_at]).to_ascii_lowercase();
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|n| n.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while request.len() < body_at + length {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => request.extend_from_slice(&chunk[..n]),
            }
        }
        String::from_utf8_lossy(&request).into_owned()
    }

    /// A model server that answers the classifier's one-shot request with a
    /// 500 and never finishes a streamed reply: it sends `first` and holds
    /// the connection open. Answers its URL and how many streamed requests
    /// reached it.
    async fn silent_server(
        first: &'static str,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let streamed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&streamed);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                // Each connection on its own task, so a slow one never holds
                // up the next.
                let counter = std::sync::Arc::clone(&counter);
                tokio::spawn(async move {
                    use tokio::io::AsyncWriteExt;
                    let request = read_request(&mut socket).await;
                    if request.contains("\"stream\":true") {
                        let _ = socket.write_all(first.as_bytes()).await;
                        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        // Held until the client lets go.
                        let mut rest = [0u8; 1024];
                        use tokio::io::AsyncReadExt;
                        while matches!(socket.read(&mut rest).await, Ok(n) if n > 0) {}
                    } else {
                        // The classifier's one-shot request: refused, so the
                        // turn goes on as a general one. `connection: close`,
                        // so the client does not put this connection back in
                        // its pool and send the streamed request down it
                        // after this side has closed it (#1475).
                        let _ = socket
                            .write_all(
                                b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                            )
                            .await;
                    }
                });
            }
        });
        (format!("http://{addr}"), streamed)
    }

    /// The test server reads a request that arrives in pieces with pauses
    /// between them as one request (#1475).
    #[tokio::test]
    async fn the_test_server_reads_a_request_sent_in_slow_pieces() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (server, streamed) = silent_server("HTTP/1.1 200 OK\r\n\r\n").await;
        let body = format!("{{\"pad\":\"{}\",\"stream\":true}}", "x".repeat(40_000));
        let head = format!(
            "POST /v1/messages HTTP/1.1\r\nhost: x\r\ncontent-length: {}\r\n\r\n",
            body.len()
        );
        let mut socket = tokio::net::TcpStream::connect(server.trim_start_matches("http://"))
            .await
            .unwrap();
        socket.write_all(head.as_bytes()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        socket.write_all(&body.as_bytes()[..20_000]).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        socket.write_all(&body.as_bytes()[20_000..]).await.unwrap();
        let mut answer = [0u8; 64];
        let n = socket.read(&mut answer).await.unwrap();
        assert!(
            String::from_utf8_lossy(&answer[..n]).starts_with("HTTP/1.1 200"),
            "a streamed request, not the classifier's: {:?}",
            String::from_utf8_lossy(&answer[..n])
        );
        assert_eq!(streamed.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A reply that has announced a tool call and stops there.
    fn a_tool_call_streaming_in() -> &'static str {
        concat!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n",
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",",
            "\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"m\",",
            "\"stop_reason\":null,\"stop_sequence\":null,",
            "\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,",
            "\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"gain\",",
            "\"input\":{}}}\n\n",
        )
    }

    /// A workspace whose agent talks to `server`.
    async fn workspace_on(server: String) -> (Workspace, tempfile::TempDir) {
        let ws = Workspace::new();
        let dir = tempfile::tempdir().unwrap();
        let store = session::Store::open_private(dir.path()).unwrap();
        let cfg = ai::LlmConfig::new_anthropic("key").with_base_url(server);
        let agent = ai::Agent::new(
            cfg,
            std::sync::Arc::clone(&ws.dispatcher),
            std::sync::Arc::new(std::sync::Mutex::new(store)),
            ws.plan_gate.clone(),
            std::sync::Arc::clone(&ws.clipboard),
        );
        *ws.agent.lock().await = Some(agent);
        (ws, dir)
    }

    /// Send `text`, wait until `ready` holds of what the chat was told, then
    /// press Stop. Answers what the turn returned.
    async fn send_then_stop(
        ws: &Workspace,
        host: &std::sync::Arc<crate::host::test_support::CollectingHost>,
        text: &str,
        ready: impl Fn(&[(String, serde_json::Value)]) -> bool,
    ) -> Result<(), CommandError> {
        let turn = {
            let (ws, host, text) = (ws.clone(), std::sync::Arc::clone(host), text.to_string());
            tokio::spawn(async move { send_message(&ws, &*host, text, Vec::new()).await })
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while ws.chat_stop.lock().unwrap().is_none() || !ready(&host.events()) {
            assert!(
                std::time::Instant::now() < deadline,
                "the turn never got there"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(stop_chat_turn(ws, &**host).unwrap(), "a turn was running");
        tokio::time::timeout(std::time::Duration::from_secs(10), turn)
            .await
            .expect("the turn ended after Stop")
            .unwrap()
    }

    /// Stop ends a turn that waits on the model (#1454): `send_message`
    /// returns, the chat is told the reply is done, the agent is free for
    /// the next message, and the stopped message is not left in the history
    /// to be joined onto the next one.
    #[tokio::test(flavor = "multi_thread")]
    async fn stop_ends_a_turn_waiting_on_the_model() {
        let (server, streamed) = silent_server("").await;
        let (ws, _dir) = workspace_on(server).await;
        let host = std::sync::Arc::new(crate::host::test_support::CollectingHost::default());
        assert!(
            !stop_chat_turn(&ws, &*host).unwrap(),
            "nothing to stop before a turn"
        );

        // Stopped once the message has gone to the model, so it is in the
        // history.
        let sent = move |_: &[(String, serde_json::Value)]| {
            streamed.load(std::sync::atomic::Ordering::SeqCst) > 0
        };
        let ended = send_then_stop(&ws, &host, "delete every track", sent).await;

        assert!(ended.is_ok(), "a stopped turn is not an error: {ended:?}");
        assert!(
            host.events().iter().any(|(name, _)| name == events::DONE),
            "the chat is told the reply is done"
        );
        assert!(ws.chat_stop.lock().unwrap().is_none());
        let agent = ws.agent.try_lock().expect("the agent is free again");
        assert!(
            agent.as_ref().unwrap().conversation().is_empty(),
            "the stopped message was taken back: {:?}",
            agent.as_ref().unwrap().conversation()
        );
    }

    /// A whole reply that asks for one call to `tool` and ends there.
    fn a_reply_calling(tool: &str) -> String {
        [
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n",
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m\",",
            "\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"m\",",
            "\"stop_reason\":null,\"stop_sequence\":null,",
            "\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,",
            &format!(
                "\"content_block\":{{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"{tool}\","
            ),
            "\"input\":{}}}\n\n",
            "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":",
            "\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":1}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ]
        .concat()
    }

    /// Stop ends a turn whose MCP tool is waiting on its server (#1461). The
    /// tool may wait two minutes, and a step's tools run to their end before
    /// the turn reaches a wait, so without this the Stop would wait too.
    #[tokio::test(flavor = "multi_thread")]
    async fn stop_ends_a_turn_waiting_on_an_mcp_tool() {
        // An MCP server that notes the call and never answers it.
        let dir = tempfile::tempdir().unwrap();
        let called = dir.path().join("called");
        let script = format!(
            r#"
while IFS= read -r line; do
  case "$line" in
    *'"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":1,"result":{{"serverInfo":{{"name":"slow"}}}}}}\n' ;;
    *'"tools/list"'*)
      printf '{{"jsonrpc":"2.0","id":2,"result":{{"tools":[{{"name":"wedged","inputSchema":{{"type":"object"}}}}]}}}}\n' ;;
    *'"tools/call"'*)
      : > '{}' ;;
  esac
done
"#,
            called.display().to_string().replace('\\', "/")
        );
        let reply: &'static str = Box::leak(a_reply_calling("slow__wedged").into_boxed_str());
        let (ws, _store) = workspace_on(silent_server(reply).await.0).await;
        let cfg = mcp::McpServerConfig::Stdio {
            command: "sh".into(),
            args: vec!["-c".into(), script],
            env: std::collections::HashMap::default(),
            enabled: true,
        };
        ws.mcp.start("slow", &cfg, |_| None).expect("start");
        crate::mcp_tool::refresh_dispatcher_all(
            &mut ws.dispatcher.lock().unwrap(),
            std::sync::Arc::clone(&ws.mcp),
        );
        let host = std::sync::Arc::new(crate::host::test_support::CollectingHost::default());

        // The held step is approved as it is shown, and Stop is pressed
        // once the server has the call.
        let approver = {
            let (ws, host) = (ws.clone(), std::sync::Arc::clone(&host));
            tokio::spawn(async move {
                loop {
                    if host.events().iter().any(|(name, _)| name == events::PLAN) {
                        approve_plan(&ws, &*host, None).unwrap();
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
        };
        let at_the_server = move |_: &[(String, serde_json::Value)]| called.exists();
        let stopped_at = std::time::Instant::now();
        let started = send_then_stop(&ws, &host, "look it up", at_the_server);
        let ended = started.await;
        approver.abort();

        assert!(ended.is_ok(), "a stopped turn is not an error: {ended:?}");
        assert!(
            stopped_at.elapsed() < std::time::Duration::from_secs(8),
            "the turn took {:?}",
            stopped_at.elapsed()
        );
        let result = host
            .events()
            .into_iter()
            .find(|(name, payload)| name == events::TOOL_CALL_END && payload["id"] == "call_1")
            .map(|(_, payload)| payload)
            .expect("the call was ended");
        // It reached the server and ended failed: the model is told it was
        // stopped, rather than the badge waiting on the server.
        assert_eq!(result["not_run"], false, "{result}");
        assert_eq!(result["ok"], false, "{result}");
    }

    /// A call that streamed in before the Stop never runs, and its badge is
    /// ended as "not run" rather than left running.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_announced_before_stop_ends_as_not_run() {
        let (ws, _dir) = workspace_on(silent_server(a_tool_call_streaming_in()).await.0).await;
        let host = std::sync::Arc::new(crate::host::test_support::CollectingHost::default());

        let announced = |events: &[(String, serde_json::Value)]| {
            events.iter().any(|(name, _)| name == events::TOOL_CALL)
        };
        send_then_stop(&ws, &host, "raise the gain", announced)
            .await
            .unwrap();

        let ended: Vec<_> = host
            .events()
            .into_iter()
            .filter(|(name, _)| name == events::TOOL_CALL_END)
            .map(|(_, payload)| payload)
            .collect();
        assert_eq!(ended.len(), 1, "{ended:?}");
        assert_eq!(ended[0]["id"], "call_1");
        assert_eq!(ended[0]["not_run"], true);
    }
}
