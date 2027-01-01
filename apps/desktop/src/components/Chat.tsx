/**
 * Chat — right-pane conversation panel (Studio Onyx).
 *
 * Renders the agent transcript: alternating message bubbles, tool
 * badges, and "new node" dividers. Plan-approval cards appear pinned
 * just above the input row. The input itself is a single-line
 * textarea that grows up to 4 lines, with `Enter` to submit and
 * `Shift+Enter` for a newline — feels more like a chat app than a
 * form.
 *
 * All Rust calls go through `tauri-bridge`; bridge errors are rendered
 * as inline assistant turns so the user sees a recoverable message
 * instead of a console trace.
 */

import React, { forwardRef, useCallback, useEffect, useId, useImperativeHandle, useMemo, useRef, useState } from "react";

import {
  chatgptSignIn,
  chatgptTakePendingMessage,
  sendMessage as bridgeSendMessage,
  stopChatTurn as bridgeStopChatTurn,
  getActiveModel,
  getActiveProvider,
  getPlanFirst,
  setActiveModel,
  setPlanFirst as setPlanFirstBridge,
} from "../lib/tauri-bridge";
import type { Marker, ProviderId } from "../lib/tauri-bridge";
import {
  describeChatError,
  needsSettings,
  parseModelUnavailable,
  parsePlanUsageError,
  type PlanUsageFailure,
} from "../lib/chat-errors";
import {
  RESUME_CARRIES_ON,
  RESUME_NOTHING_KEPT,
  RESUME_RESENDS,
  FIRST_USE_STORAGE_KEY,
} from "../lib/chatgptCopy";
import { modelStorageKey } from "../lib/model-storage";
import {
  cutOffFor,
  rememberTurn,
  sessionStorageIfAny,
  tabPerson,
  takeCutOffTurn,
  turnEnded,
  turnFailed,
  type CutOffTurn,
} from "../lib/restartRecovery";
import { nothingCanRun, type PlanStep } from "../lib/planSteps";

import {
  useAgentStream,
  type LogEntry,
  type MessageEntry,
  type NodeDividerEntry,
  type NoticeEntry,
  type PlanEntry,
  type ToolEntry,
} from "../hooks/useAgentStream";

import { CapabilitiesMenu } from "./CapabilitiesMenu";
import { COMMANDS } from "./CommandPalette";
import { MessageBubble } from "./MessageBubble";
import { PlanIndicator } from "./PlanIndicator";
import { PlanStepText } from "./PlanStepText";
import {
  PlanErrorCard,
  SessionEndedCard,
  UsageLimitCard,
  type ContinueState,
} from "./PlanUsageCards";
import { AuditionPlayer } from "./AuditionPlayer";
import { ChatGptFirstUseNotice } from "./ChatGptFirstUseNotice";
import { SpectrumChart } from "./SpectrumChart";
import { ThinkingIndicator } from "./ThinkingIndicator";
import { ToolBadge, toolLabel } from "./ToolBadge";
import { MODEL_SETUP, SETUP_ROW, type SetupRow } from "../lib/modelSetup";
import type { SetupModel, SetupProblem } from "../lib/tauri-bridge";
import { focusOnMount } from "../lib/focusOnMount";
import { transportKind } from "../lib/transport";

export interface ChatProps {
  rendering?: boolean;
  onRequestRenderPreview?: () => void;
  /**
   * Active timeline selection (in seconds), if any. When set, the
   * input shows a pill above it and outgoing messages are prefixed
   * with `[apply to MM:SS.ms-MM:SS.ms]` so the agent picks up the
   * region constraint without a separate state channel.
   */
  selection?: { start: number; end: number } | null;
  /** Called when the user clears the selection from the chat pill. */
  onClearSelection?: () => void;
  /**
   * The timeline's snap toggle. While it is on, outgoing messages carry
   * `[snap cuts to zero crossings]`, and the backend snaps the cut tools'
   * points on the source samples (#1204). The timeline's own snap only
   * moves the highlight: it runs on an 8 kHz copy of one channel.
   */
  snapToZero?: boolean;
  /** Current markers — point markers are included in the outgoing message prefix. */
  markers?: Marker[];
  /** Called when the user clicks the Export Selection button in the header. */
  onExportSelection?: () => void;
  /** Whether an export is currently in progress (disables the button). */
  exporting?: boolean;
  /**
   * Open the settings panel. Offered on the error banner when the
   * failure is "no agent configured" (#250) — that message is
   * unactionable from here otherwise, and the most common way to reach
   * it is a provider switch that left the app without a key — and when
   * the provider refused the key (#414). See `lib/chat-errors`.
   */
  onOpenSettings?: (reveal?: SetupRow) => void;
  /**
   * Changes when the active provider may have changed (Settings closed, a
   * provider chosen), so the "Using ChatGPT plan" line above the composer
   * reads it again. The line also follows `chatgpt://status` on its own.
   */
  providerEpoch?: number;
  /**
   * The open project, as the app opened it; null before one is open. A
   * message a restart cut off goes back only into the project it was sent
   * in (#1377).
   */
  project?: string | null;
}

function isMessage(e: LogEntry): e is MessageEntry {
  return e.kind === "message";
}
function isTool(e: LogEntry): e is ToolEntry {
  return e.kind === "tool";
}
function isNode(e: LogEntry): e is NodeDividerEntry {
  return e.kind === "node";
}
function isPlan(e: LogEntry): e is PlanEntry {
  return e.kind === "plan";
}
function isNotice(e: LogEntry): e is NoticeEntry {
  return e.kind === "notice";
}

/**
 * "1 step", "2 steps". A held edit (#415) is usually a single call, and
 * "1 steps" reads as a bug.
 */
function stepCount(n: number): string {
  return `${n} step${n === 1 ? "" : "s"}`;
}

/** Shown when the page comes back after a restart that cut the last message's turn off (#1377). */
/** The chat's Stop is not served on the web yet (`stop_chat_turn`). */
const CAN_STOP = transportKind !== "http";

export const CUT_OFF_NOTE =
  "The server restarted before your last message finished. It was not sent again, because it may already have made edits: check the timeline first. Your message is back in the box if you want to send it again.";

const CHAT_HINTS = [
  "make this 6 dB louder",
  "fade out the last 3 seconds",
  "remove background noise",
  "what tools do you have?",
];

export interface ChatHandle {
  fillInput(text: string): void;
}

/** Steps of the chat that ran, whether they succeeded or failed. */
function stepsRan(entries: readonly { kind: string; status?: string }[]): number {
  return entries.filter((e) => e.kind === "tool" && (e.status === "ok" || e.status === "error")).length;
}

/**
 * What Retry sends when the failed turn had already run steps (#1454). The
 * conversation holds those steps and their results, so sending the message
 * again would do them a second time: +3 dB twice is +6 dB.
 */
export const RETRY_CONTINUE_TEXT =
  "Please carry on with my last request from where you stopped. The last reply failed " +
  "part-way: the steps that already ran are done, so do not repeat them.";

export const Chat = forwardRef<ChatHandle, ChatProps>(function Chat({
  rendering,
  onRequestRenderPreview,
  selection,
  onClearSelection,
  snapToZero = false,
  markers,
  onExportSelection,
  exporting,
  onOpenSettings,
  providerEpoch,
  project = null,
}: ChatProps, ref: React.Ref<ChatHandle>) {
  const {
    entries,
    current,
    awaiting,
    stopAwaiting,
    startAwaiting,
    pushUserMessage,
    pendingPlan,
    approvePlan,
    discardPlan,
  } = useAgentStream();
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  // Whether the error showing is a send that failed, the only kind Retry
  // can redo. A failed Stop or plan toggle offered Retry too, which sent
  // the last message again (#1454).
  const [errorRetries, setErrorRetries] = useState(false);
  // Good news that shares the banner's place (#1457): not red, not an alert.
  const [errorIsNotice, setErrorIsNotice] = useState(false);
  const showError = (text: string, retries = false, notice = false) => {
    setErrorIsNotice(notice);
    setLocalError(text);
    setErrorRetries(retries);
  };
  // Set when a turn failed on the ChatGPT plan (#474): a card of its own, told
  // apart by the failure's code. Never a refused key, and never retried by
  // itself.
  const [planFailure, setPlanFailure] = useState<PlanUsageFailure | null>(null);
  // The one-time "You're using your ChatGPT plan" notice (#474).
  const [firstUse, setFirstUse] = useState(false);
  // Where the session-ended card's Continue has got to (G9).
  const [resume, setResume] = useState<ContinueState>({ kind: "idle" });
  // What a resumed turn says while it runs: the assistant carries on, or the
  // message is sent again.
  const [resumeNote, setResumeNote] = useState<string | null>(null);
  // Set when the page came back after a server restart that cut the last
  // message's turn off (#1377). The message is back in the box, never sent
  // again by itself: the turn may already have made edits.
  const [cutOff, setCutOff] = useState(false);
  // Stop (#1454): asked for while the turn runs, then the note it leaves.
  const [stopping, setStopping] = useState(false);
  const stoppingRef = useRef(false);
  // The Stop asked for this turn, answered `true` once a turn was stopped.
  // Read when the turn ends, which can be before the answer comes.
  const stopRequestRef = useRef<Promise<boolean> | null>(null);
  const [stopped, setStopped] = useState(false);
  // Set when the failure is a model the provider no longer has (#468).
  // `switchTo` is what the banner offers as one explicit click, and is
  // there only if the model that failed is the one chosen in Settings: an
  // agent profile can pin its own, and switching the global one would then
  // change nothing it sends.
  const [modelGone, setModelGone] = useState<{
    defaultModel: string;
    switchTo: ProviderId | null;
  } | null>(null);
  // Which failure a lookup is about, so a slow answer for an earlier one
  // cannot put a button on a later banner.
  const failureSeq = useRef(0);
  // Inline plan step editing state
  const [editingStepIdx, setEditingStepIdx] = useState<number | null>(null);
  const [editDraft, setEditDraft] = useState("");
  const [localPlanSteps, setLocalPlanSteps] = useState<PlanStep[] | null>(null);
  const [capsOpen, setCapsOpen] = useState(false);
  // Whether to see a plan before the agent touches anything. The gate
  // itself has existed since M27 but was reachable only when a
  // classifier happened to call the request a mashup, which from the
  // outside looked arbitrary.
  const [planFirst, setPlanFirst] = useState(false);
  // Set on the first click. The preference is kept in the app's settings
  // file and read back once, here, and a click can land while that read
  // is in flight: the read then answers with what was stored *before* the
  // click, and applying it put the toggle back while the backend kept the
  // click's value — the composer promising one behaviour and the next
  // turn doing the other. The same race Settings closed for the provider
  // in #324.
  const planPickedRef = useRef(false);

  useEffect(() => {
    let cancelled = false;
    void getPlanFirst()
      .then((on) => {
        if (!cancelled && !planPickedRef.current) setPlanFirst(on);
      })
      // A composer that cannot read the preference should still work; the
      // toggle simply starts off.
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  const togglePlanFirst = useCallback(async () => {
    const next = !planFirst;
    planPickedRef.current = true;
    setPlanFirst(next); // optimistic: the button should not lag the click
    try {
      await setPlanFirstBridge(next);
    } catch (err) {
      // An error does not say the click was refused: a choice that could
      // not be saved to the settings file still holds until the app quits
      // (#569). So ask what is in force rather than assume, and put the
      // toggle there instead of lying about the state. The message says the
      // next launch is in doubt.
      let inForce = !next;
      try {
        inForce = await getPlanFirst();
      } catch {
        // Unreadable too: the click is taken as refused.
      }
      setPlanFirst(inForce);
      showError(String(err));
    }
  }, [planFirst]);
  const [slashOpen, setSlashOpen] = useState(false);
  const [slashIdx, setSlashIdx] = useState(0);
  const scrollerRef = useRef<HTMLDivElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const formRef = useRef<HTMLFormElement>(null);
  // Whether the composer held focus when a turn started.
  const refocusRef = useRef(false);
  const lastSentRef = useRef<string>("");
  // What the person typed for the last send, without the selection or marker
  // prefix: what a cut-off turn gives back to the box (#1377).
  const lastTypedRef = useRef<string>("");
  // The tools the last send switched off, so Retry sends with the same ones.
  const lastDisabledRef = useRef<string[]>([]);
  // Steps that had run when the last message went out, and whether the turn
  // Retry would repeat had run any (#1454): the conversation then holds them,
  // and asking again would do them twice.
  const entriesRef = useRef(entries);
  entriesRef.current = entries;
  const ranAtSendRef = useRef(0);
  const retryContinuesRef = useRef(false);
  // Whether the chat is scrolled to its end, so new text follows only then
  // and a person reading back is not pulled down (#1454).
  const atEndRef = useRef(true);

  const slashQuery = slashOpen ? input.slice(1).toLowerCase() : "";
  const slashFiltered = useMemo(() => {
    if (!slashOpen) return [];
    const q = slashQuery.trim();
    if (!q) return COMMANDS.slice(0, 8);
    return COMMANDS.filter(
      (c) =>
        c.label.toLowerCase().includes(q) ||
        c.category.toLowerCase().includes(q) ||
        (c.tags ?? []).some((t) => t.includes(q)),
    ).slice(0, 8);
  }, [slashOpen, slashQuery]);

  const slashShown = slashOpen && slashFiltered.length > 0;
  const slashListId = useId();

  const selectSlash = useCallback((cmd: (typeof COMMANDS)[0]) => {
    setInput(cmd.prompt);
    setSlashOpen(false);
    setSlashIdx(0);
    setTimeout(() => textareaRef.current?.focus(), 0);
  }, []);

  useImperativeHandle(ref, () => ({
    fillInput(text: string) {
      setInput(text);
      setTimeout(() => textareaRef.current?.focus(), 0);
    },
  }));

  // Back after a server restart that cut a turn off (#1377): taken as the
  // page loads, so no later reload finds it, and given back once the project
  // reopens, if it is the same person's in the same project. Then say so, and
  // put the message back in the box for the person to send again if they want.
  const cutOffRef = useRef<CutOffTurn | null | undefined>(undefined);
  if (cutOffRef.current === undefined) cutOffRef.current = takeCutOffTurn(sessionStorageIfAny());
  useEffect(() => {
    const turn = cutOffRef.current;
    if (!turn || project === null) return;
    cutOffRef.current = null;
    const text = cutOffFor(turn, { person: tabPerson(), project });
    if (text === null) return;
    setInput(text);
    setCutOff(true);
  }, [project]);

  // Sync local plan steps when a new pending plan arrives.
  useEffect(() => {
    if (pendingPlan) {
      setLocalPlanSteps(pendingPlan.steps.map((s) => ({ ...s })));
      setEditingStepIdx(null);
      setEditDraft("");
    } else {
      setLocalPlanSteps(null);
    }
  }, [pendingPlan]);

  // Follow new entries, streaming text and the thinking row to the bottom,
  // unless the person has scrolled up to read (#1454).
  useEffect(() => {
    const el = scrollerRef.current;
    if (el && atEndRef.current) el.scrollTop = el.scrollHeight;
  }, [entries.length, current, awaiting]);

  // Disabling the box for a turn drops its focus to the page, where Space
  // and L are player keys (#1456). Give it back, unless the person has
  // since gone somewhere else.
  useEffect(() => {
    if (busy || !refocusRef.current) return;
    refocusRef.current = false;
    const at = document.activeElement;
    if (at === null || at === document.body || formRef.current?.contains(at)) {
      textareaRef.current?.focus();
    }
  }, [busy]);

  // Auto-grow the textarea up to ~4 lines.
  useEffect(() => {
    const ta = textareaRef.current;
    if (!ta) return;
    ta.style.height = "0";
    ta.style.height = `${Math.min(ta.scrollHeight, 112)}px`;
  }, [input]);

  // Single send path used by both the form submit and chip clicks.
  // Whoever calls this is responsible for the `busy` short-circuit and
  // for shaping the wire text (selection / marker prefix or not).
  const retryLast = () => {
    if (lastSentRef.current && !busy) {
      // Steps that ran before the failure stay in the conversation, so
      // the message is not sent again: the model is asked to carry on.
      if (stepsRan(entriesRef.current) > ranAtSendRef.current) retryContinuesRef.current = true;
      // The message is already in the log from the first send: one thing
      // the person typed is one bubble (#736), so Retry takes the resumed
      // path (no new bubble) with the tools that send used.
      void sendInternal(
        retryContinuesRef.current ? RETRY_CONTINUE_TEXT : lastSentRef.current,
        { disabledTools: lastDisabledRef.current, note: null },
        lastTypedRef.current,
        lastSentRef.current,
      );
    }
  };

  // After a model the provider no longer has: find out whether the model
  // that failed is the one chosen, and if so offer the provider's default.
  const offerDefaultModel = async (raw: string, seq: number) => {
    const gone = parseModelUnavailable(raw);
    if (!gone) return;
    setModelGone({ defaultModel: gone.defaultModel, switchTo: null });
    if (gone.model === gone.defaultModel) return;
    try {
      const provider = (await getActiveProvider()) as ProviderId;
      const chosen = await getActiveModel(provider);
      if (seq === failureSeq.current && chosen === gone.model) {
        setModelGone({ defaultModel: gone.defaultModel, switchTo: provider });
      }
    } catch {
      // No button, then: Open Settings is still there.
    }
  };

  const useDefaultModel = async () => {
    if (!modelGone?.switchTo) return;
    const { switchTo: provider, defaultModel } = modelGone;
    try {
      await setActiveModel(provider, defaultModel);
    } catch (err) {
      showError(`Could not select ${defaultModel}: ${String(err)}`);
      return;
    }
    // What Settings' model field shows, so the two agree.
    try {
      window.localStorage.setItem(modelStorageKey(provider), defaultModel);
    } catch {
      // Private mode or blocked storage: the backend has it, which is what
      // the next message uses.
    }
    setModelGone(null);
    showError(`Now using ${defaultModel}. Retry to send your message again.`, true, true);
  };

  // First turn on the ChatGPT plan: say so once. A read that fails, or
  // storage that is blocked, shows nothing rather than blocking the send.
  const maybeShowFirstUse = async () => {
    try {
      if (window.localStorage.getItem(FIRST_USE_STORAGE_KEY)) return;
      if ((await getActiveProvider()) !== "chatgpt") return;
      setFirstUse(true);
    } catch {
      // No notice; the turn goes on.
    }
  };

  const dismissFirstUse = () => {
    setFirstUse(false);
    try {
      window.localStorage.setItem(FIRST_USE_STORAGE_KEY, "1");
    } catch {
      // Private mode: it may show again next launch, which is harmless.
    }
  };

  const sendInternal = async (
    wireText: string,
    // `resumed`: the message is already in the log, and was sent before the
    // session ended; send what the backend kept for it (G9), with the tools
    // that were switched off for that turn.
    resumed?: { disabledTools: string[]; note: string | null },
    typed: string = resumed ? lastTypedRef.current : wireText,
    // What Retry sends again: the message itself, even when this send is
    // the line asking the model to carry on with it.
    retryText: string = wireText,
  ) => {
    lastSentRef.current = retryText;
    lastTypedRef.current = typed;
    ranAtSendRef.current = stepsRan(entriesRef.current);
    if (!resumed) retryContinuesRef.current = false;
    setCutOff(false);
    const tab = sessionStorageIfAny();
    rememberTurn(tab, typed, { person: tabPerson(), project }, Date.now());
    failureSeq.current += 1;
    setLocalError(null);
    setModelGone(null);
    setPlanFailure(null);
    setResume({ kind: "idle" });
    setResumeNote(resumed?.note ?? null);
    setStopped(false);
    stoppingRef.current = false;
    stopRequestRef.current = null;
    if (resumed) {
      startAwaiting();
    } else {
      pushUserMessage(wireText);
    }
    // A message the person sends is followed down, wherever they were.
    atEndRef.current = true;
    refocusRef.current = formRef.current?.contains(document.activeElement) ?? false;
    setBusy(true);
    try {
      let disabledTools: string[] = [];
      if (resumed) {
        disabledTools = resumed.disabledTools;
      } else {
        try {
          const raw = localStorage.getItem("edytlab.capabilities.disabled");
          disabledTools = raw ? (JSON.parse(raw) as string[]) : [];
        } catch {
          // corrupt localStorage entry — send with no restrictions
        }
      }
      lastDisabledRef.current = disabledTools;
      void maybeShowFirstUse();
      await bridgeSendMessage(wireText, disabledTools);
      turnEnded(tab);
      // Stopped only if the Stop found the turn running: pressed as it
      // ended by itself, it did not, and the reply is a whole one.
      // Set by a Stop while the send was awaited (TS cannot see that).
      const stopRequest = stopRequestRef.current as Promise<boolean> | null;
      if (stopRequest && (await stopRequest.catch(() => false))) setStopped(true);
    } catch (err) {
      turnFailed(tab, Date.now());
      // The request failed before any agent event could clear "thinking".
      stopAwaiting();
      setResumeNote(null);
      // A failure on the ChatGPT plan has a card, picked by its code. It
      // is not an API key problem and has no banner of its own.
      const plan = parsePlanUsageError(err);
      if (plan) {
        setPlanFailure(plan);
      } else {
        showError(describeChatError(err), true);
        void offerDefaultModel(
          String(err instanceof Error ? err.message : (err ?? "")),
          failureSeq.current,
        );
      }
    } finally {
      setBusy(false);
      setStopping(false);
      stoppingRef.current = false;
      stopRequestRef.current = null;
    }
  };

  // Stop the turn (#1454). A plan or held step waiting on its card is
  // declined, which ends the turn the same way and takes the card down.
  const stopTurn = async () => {
    if (!busy || stoppingRef.current) return;
    stoppingRef.current = true;
    setStopping(true);
    const stopRequest = pendingPlan
      ? discardPlan().then(() => true)
      : bridgeStopChatTurn();
    stopRequestRef.current = stopRequest;
    try {
      if (!(await stopRequest)) {
        // No turn was running: it had already ended.
        stoppingRef.current = false;
        setStopping(false);
      }
    } catch (err) {
      stoppingRef.current = false;
      setStopping(false);
      showError(`Could not stop: ${String(err)}`);
    }
  };

  // The session-ended card's Continue (G9): sign in, take the message the
  // backend kept, and send what it says to send. The agent is not rebuilt by
  // a sign-in, so its conversation is still there.
  const continueWithChatGpt = async () => {
    if (busy) return;
    setResume({ kind: "signing_in" });
    let pending: Awaited<ReturnType<typeof chatgptTakePendingMessage>>;
    try {
      const status = await chatgptSignIn("sign_in");
      if (status.state !== "signed_in") {
        // Cancelled, or ended some other way: the message stays kept.
        setResume({ kind: "cancelled" });
        return;
      }
      pending = await chatgptTakePendingMessage();
    } catch (err) {
      setResume({
        kind: "error",
        message: String(err instanceof Error ? err.message : (err ?? "")),
      });
      return;
    }
    if (!pending) {
      // Signed in, but nothing was kept (the app was restarted, say).
      setPlanFailure(null);
      setResume({ kind: "idle" });
      setResumeNote(RESUME_NOTHING_KEPT);
      return;
    }
    await sendInternal(pending.resumeText, {
      disabledTools: pending.disabledTools,
      note: pending.progressed ? RESUME_CARRIES_ON : RESUME_RESENDS,
    });
  };

  const submit = async () => {
    const text = input.trim();
    if (!text || busy) return;
    setInput("");
    const markerCtx =
      markers && markers.length > 0
        ? `[markers: ${markers
            .filter((m): m is typeof m & { kind: "marker"; time_sec: number } => m.kind === "marker")
            .map((m) => `${m.name}@${wireTime(m.time_sec)}`)
            .join(", ")}] `
        : "";
    const snapCtx = snapToZero ? `${SNAP_MARKER} ` : "";
    const wireText = selection
      ? `[apply to ${wireTime(selection.start)}-${wireTime(selection.end)}] ${snapCtx}${markerCtx}${text}`
      : snapCtx + markerCtx + text;
    await sendInternal(wireText, undefined, text);
  };

  // Send a chip-suggested prompt as if the user had typed it. Selection
  // / marker context is intentionally NOT prefixed: chips represent the
  // user accepting the agent's literal suggestion, not a new
  // contextual request.
  const submitChip = async (prompt: string) => {
    if (busy) return;
    await sendInternal(prompt);
  };

  const isEmpty = entries.length === 0 && current.length === 0;

  // Chips only show on the *most recent* assistant message — older
  // turns become plain transcript so the eye doesn't bounce between
  // multiple chip rows. Memoised because the render loop fires on every
  // streaming delta and we don't want to walk the transcript each tick.
  const lastAssistantIdx = useMemo(() => {
    for (let i = entries.length - 1; i >= 0; i -= 1) {
      const e = entries[i];
      if (isMessage(e) && e.role === "assistant") return i;
    }
    return -1;
  }, [entries]);

  return (
    <div
      data-testid="chat-root"
      className="flex h-full w-full flex-col bg-[var(--surface)]"
    >
      {firstUse ? <ChatGptFirstUseNotice onDismiss={dismissFirstUse} /> : null}
      <ChatHeader
        rendering={rendering}
        onRequestRenderPreview={onRequestRenderPreview}
        selection={selection}
        onExportSelection={onExportSelection}
        exporting={exporting}
      />

      <div
        ref={scrollerRef}
        data-testid="chat-scroller"
        onScroll={(e) => {
          const el = e.currentTarget;
          atEndRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
        }}
        className="
          flex-1 space-y-3 overflow-y-auto
          px-4 py-4
        "
      >
        {isEmpty ? <ChatEmptyHints onPick={(t) => setInput(t)} /> : null}

        {entries.map((entry, idx) => {
          if (isMessage(entry)) {
            const isLastAssistant =
              entry.role === "assistant" && idx === lastAssistantIdx;
            return (
              <div key={entry.id} className="flex flex-col gap-2">
                <MessageBubble
                  role={entry.role}
                  text={entry.text}
                  chips={isLastAssistant ? entry.chips : undefined}
                  onChipClick={isLastAssistant ? submitChip : undefined}
                />
              </div>
            );
          }
          if (isTool(entry)) {
            return (
              <div key={entry.id} className="flex flex-col items-start gap-1.5">
                <ToolBadge
                  name={entry.name}
                  status={entry.status}
                  result={entry.result}
                />
                {/* A view belongs to the call that produced it, not to
                    whatever the assistant happened to say next. */}
                {entry.view?.type === "spectrum" ? (
                  <SpectrumChart
                    points={entry.view.points}
                    caption={
                      entry.view.summary ? countTracksFromOne(entry.view.summary) : undefined
                    }
                  />
                ) : null}
                {entry.view?.type === "model_setup" ? (
                  <ModelSetupCard
                    model={entry.view.model}
                    problem={entry.view.problem}
                    onOpenSettings={onOpenSettings}
                  />
                ) : null}
                {entry.view?.type === "audition" ? (
                  <AuditionPlayer
                    path={entry.view.path}
                    kind={entry.view.kind}
                    // The index first: the tool's own words count from 0.
                    target={
                      entry.view.track != null
                        ? `track ${entry.view.track + 1}`
                        : (entry.view.target ?? "the session")
                    }
                    startSec={entry.view.start_sec}
                    endSec={entry.view.end_sec}
                    caption={
                      entry.view.summary ? countTracksFromOne(entry.view.summary) : undefined
                    }
                  />
                ) : null}
              </div>
            );
          }
          if (isNode(entry)) {
            return (
              <div
                key={entry.id}
                data-testid="node-divider"
                className="app-fade-in flex items-center gap-2 py-1 text-xs"
              >
                <div className="h-px flex-1 bg-[var(--border)]" />
                <span className="font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-faint)]">
                  node {entry.nodeId.slice(0, 7)}
                </span>
                <div className="h-px flex-1 bg-[var(--border)]" />
              </div>
            );
          }
          if (isPlan(entry)) {
            return (
              <div
                key={entry.id}
                data-testid="plan-history-entry"
                // The card leaves at once on Run / Discard (a test holds
                // it to that), so this arriving is the motion.
                className="
                  app-fade-in
                  rounded-md border border-[var(--border)]
                  bg-[var(--surface-elev)]
                  px-3 py-2 text-xs text-[var(--text-dim)]
                "
              >
                <span className="font-medium text-[var(--text)]">Plan</span>
                <span className="ml-1.5 font-mono text-[10px] text-[var(--text-faint)]">
                  ({stepCount(entry.steps.length)})
                </span>
                <ol className="mt-1.5 space-y-0.5 pl-4 list-decimal">
                  {entry.steps.map((s, idx) => (
                    // Keyed by place, not by `step`: the model's numbers
                    // can repeat or be missing.
                    <li key={idx}>
                      <PlanStepText step={s} />
                    </li>
                  ))}
                </ol>
              </div>
            );
          }
          if (isNotice(entry)) {
            // Amber, not red: nothing failed for the user. No plan
            // arrived, and the point is that they find that out from the
            // transcript rather than by noticing its absence (#267). With
            // Plan first on the notice goes on to say the first edit will
            // be shown for approval (#415); otherwise it says the turn is
            // continuing without a checkpoint.
            return (
              <div
                key={entry.id}
                data-testid="chat-notice"
                className="
                  banner-in
                  rounded-md border border-[var(--warning-border)]
                  bg-[var(--warning-soft)]
                  px-3 py-2 text-xs text-[var(--text-dim)]
                "
              >
                {entry.text}
              </div>
            );
          }
          return null;
        })}

        {current.length > 0 ? (
          <MessageBubble role="assistant" text={current} pending />
        ) : null}

        {awaiting && current.length === 0 ? (
          <ThinkingIndicator awaiting={awaiting} />
        ) : null}

        {cutOff ? (
          <div
            data-testid="chat-cut-off"
            role="status"
            className="
              banner-in
              rounded-md border border-[var(--warning-border)]
              bg-[var(--warning-soft)]
              px-3 py-2 text-xs text-[var(--text-dim)]
            "
          >
            {CUT_OFF_NOTE}
          </div>
        ) : null}

        {resumeNote ? (
          <div
            data-testid="chat-resume-note"
            role="status"
            className="
              banner-in
              rounded-md border border-[var(--warning-border)]
              bg-[var(--warning-soft)]
              px-3 py-2 text-xs text-[var(--text-dim)]
            "
          >
            {resumeNote}
          </div>
        ) : null}

        {stopped ? (
          <div
            role="status"
            data-testid="chat-stopped"
            className="
              banner-in
              rounded-md border border-[var(--border)]
              px-3 py-2 text-xs text-[var(--text-dim)]
            "
          >
            Stopped. Steps that had already run stay done.
          </div>
        ) : null}

        {planFailure?.code === "usage_limit" ? <UsageLimitCard failure={planFailure} /> : null}
        {planFailure?.code === "session_ended" ? (
          <SessionEndedCard
            failure={planFailure}
            resume={resume}
            busy={busy}
            onContinue={() => void continueWithChatGpt()}
          />
        ) : null}
        {planFailure && planFailure.code !== "usage_limit" && planFailure.code !== "session_ended" ? (
          <PlanErrorCard
            failure={planFailure}
            onRetry={lastSentRef.current && !busy ? retryLast : undefined}
            onOpenSettings={onOpenSettings ? () => onOpenSettings() : undefined}
          />
        ) : null}

        {localError ? (
          <div
            role={errorIsNotice ? "status" : "alert"}
            data-testid={errorIsNotice ? "chat-notice" : "chat-error"}
            className={
              "banner-in rounded-md border px-3 py-2 text-xs " +
              (errorIsNotice
                ? "border-[var(--border)] text-[var(--text-dim)]"
                : "border-[var(--danger-border)] bg-[var(--danger-soft)] text-[var(--danger)]")
            }
          >
            <div className="flex items-start justify-between gap-2">
              <span>{localError}</span>
              {onOpenSettings && (needsSettings(localError) || modelGone) ? (
                <button
                  type="button"
                  onClick={() => onOpenSettings()}
                  data-testid="chat-error-open-settings"
                  className="
                    btn-danger shrink-0 rounded
                    px-2 py-0.5 font-mono text-[10px] uppercase tracking-wider
                  "
                >
                  Open Settings
                </button>
              ) : null}
              {modelGone?.switchTo ? (
                <button
                  type="button"
                  onClick={() => void useDefaultModel()}
                  data-testid="chat-error-use-default"
                  className="
                    btn-danger shrink-0 rounded
                    px-2 py-0.5 font-mono text-[10px] tracking-wider
                  "
                >
                  Use {modelGone.defaultModel}
                </button>
              ) : null}
              {lastSentRef.current && errorRetries ? (
                <button
                  type="button"
                  onClick={retryLast}
                  className="
                    btn-danger shrink-0 rounded
                    px-2 py-0.5 font-mono text-[10px] uppercase tracking-wider
                  "
                >
                  Retry
                </button>
              ) : null}
            </div>
          </div>
        ) : null}
      </div>

      {pendingPlan ? (
        <div
          data-testid="plan-approval-card"
          className="
            plan-in
            mx-3 mb-3 overflow-hidden
            rounded-lg border border-[var(--accent-border)]
            bg-[linear-gradient(180deg,var(--accent-soft),transparent)]
          "
        >
          <div className="flex items-center justify-between border-b border-[var(--accent)]/15 px-3 py-2">
            <div className="flex items-center gap-2">
              <span className="h-1.5 w-1.5 rounded-full bg-[var(--accent)] shadow-[0_0_8px_var(--accent-glow)]" />
              <span className="font-medium text-sm text-[var(--text)]">
                Plan
              </span>
              <span className="font-mono text-[10px] uppercase tracking-[0.18em] text-[var(--text-dim)]">
                {stepCount(pendingPlan.steps.length)}
              </span>
            </div>
            <div className="flex gap-1.5">
              <button
                type="button"
                data-testid="plan-discard-button"
                className="
                  btn-secondary rounded-md
                  px-2.5 py-0.5
                  text-xs
                  hover:border-[var(--danger-border)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]
                "
                onClick={() => {
                  // The card comes down either way, but a failed reject
                  // means the backend gate may still be parked — the
                  // agent then looks stuck until its five-minute
                  // timeout, which is worth saying (#251).
                  setLocalError(null);
                  setModelGone(null);
                  void discardPlan().catch((err: unknown) =>
                    showError(
                      `Discarded the plan, but the assistant may still be waiting: ${String(err)}`,
                    ),
                  );
                }}
              >
                Discard
              </button>
              <button
                type="button"
                data-testid="plan-run-button"
                // A plan of steps that can only fail is not one to run
                // (#482). Discard is how the user leaves it.
                disabled={nothingCanRun(localPlanSteps ?? pendingPlan.steps)}
                className="btn-primary px-2.5 py-0.5 text-xs"
                onClick={() => {
                  // Only forward edited steps to the backend when at least
                  // one description differs from the original plan.
                  const hasEdits = localPlanSteps !== null &&
                    localPlanSteps.some(
                      (s, i) => s.description !== (pendingPlan.steps[i]?.description ?? ""),
                    );
                  void approvePlan(hasEdits ? localPlanSteps : undefined);
                }}
              >
                Run
              </button>
            </div>
          </div>
          {nothingCanRun(localPlanSteps ?? pendingPlan.steps) ? (
            <p
              data-testid="plan-nothing-runs"
              className="px-3 pt-2 text-xs text-[var(--danger)]"
            >
              Nothing in this plan can run in this build, so there is nothing to
              approve. Discard it.
            </p>
          ) : null}
          <ol className="space-y-1 px-3 py-2.5 pl-7 list-decimal text-xs text-[var(--text-dim)]">
            {(localPlanSteps ?? pendingPlan.steps).map((s, idx) => (
              <li
                // Keyed by place, not by `step`: the model's numbers can
                // repeat or be missing.
                key={idx}
                data-testid="plan-step"
                data-unavailable={s.unavailable ? "true" : undefined}
                // The steps arrive in reading order after the card; the
                // delay is capped in the stylesheet. Keyed by place, so
                // editing a step does not replay its entrance.
                className="stagger-in"
                style={{ "--i": idx } as React.CSSProperties}
              >
                {editingStepIdx === idx ? (
                  <span className="flex flex-col gap-1 mt-0.5">
                    <span className="font-mono text-[var(--text)]">
                      {s.tool ? toolLabel(s.tool) : "Step"}
                    </span>
                    <textarea
                      data-testid="plan-step-editor"
                      ref={focusOnMount}
                      rows={2}
                      value={editDraft}
                      onChange={(e) => setEditDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Escape") {
                          setEditingStepIdx(null);
                          setEditDraft("");
                        }
                      }}
                      className="field w-full resize-none px-2 py-1 text-xs outline-none"
                    />
                    <span className="flex gap-1">
                      <button
                        type="button"
                        data-testid="plan-step-save"
                        disabled={!editDraft.trim()}
                        onClick={() => {
                          const trimmed = editDraft.trim();
                          if (trimmed) {
                            setLocalPlanSteps((prev) => {
                              if (!prev) return prev;
                              return prev.map((step, i) =>
                                i === idx ? { ...step, description: trimmed } : step,
                              );
                            });
                          }
                          setEditingStepIdx(null);
                          setEditDraft("");
                        }}
                        className="
                          rounded border border-[var(--accent-border)]
                          px-2 py-0.5 text-[10px] font-medium text-[var(--accent-text)]
                          hover:bg-[var(--accent-soft)]
                          disabled:opacity-40 disabled:cursor-not-allowed
                        "
                      >
                        Save
                      </button>
                      <button
                        type="button"
                        data-testid="plan-step-cancel"
                        onClick={() => {
                          setEditingStepIdx(null);
                          setEditDraft("");
                        }}
                        className="
                          rounded border border-[var(--border-strong)]
                          px-2 py-0.5 text-[10px] text-[var(--text-dim)]
                          hover:bg-[var(--surface-elev-2)]
                        "
                      >
                        Cancel
                      </button>
                    </span>
                  </span>
                ) : (
                  <span className="group flex items-start gap-1.5">
                    <span className="flex-1">
                      <PlanStepText step={s} />
                    </span>
                    {/* A step that can only fail has nothing worth rewording. */}
                    {s.unavailable ? null : (
                      <button
                        type="button"
                        data-testid="plan-edit-button"
                        onClick={() => {
                          setEditingStepIdx(idx);
                          setEditDraft(s.description);
                        }}
                        className="
                          shrink-0 rounded border border-[var(--border-strong)]
                          px-1.5 py-0.5 text-[10px] text-[var(--text-faint)]
                          opacity-0 group-hover:opacity-100 transition-opacity
                          hover:bg-[var(--surface-elev-2)] hover:text-[var(--text-dim)]
                        "
                      >
                        Edit
                      </button>
                    )}
                  </span>
                )}
              </li>
            ))}
          </ol>
        </div>
      ) : null}

      <form
        ref={formRef}
        data-testid="chat-form"
        className="
          relative border-t border-[var(--border)]
          bg-[var(--surface-elev)]
          p-3
        "
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {selection ? (
          <div
            data-testid="chat-selection-pill"
            className="
              mb-2 flex items-center justify-between gap-2
              rounded-md border border-[var(--accent-border)]
              bg-[var(--accent-soft)]
              px-2.5 py-1.5
              font-mono text-[10px] uppercase tracking-wider
            "
          >
            <span className="flex items-center gap-1.5 text-[var(--accent-text)]">
              <span className="h-1.5 w-1.5 rounded-full bg-[var(--accent)] shadow-[0_0_6px_var(--accent-glow)]" />
              applies to {fmtTime(selection.start)} → {fmtTime(selection.end)}
            </span>
            <button
              type="button"
              onClick={onClearSelection}
              aria-label="Clear selection"
              className="
                rounded p-0.5 text-[var(--accent-text)]
                hover:bg-[var(--accent)]/20
              "
            >
              <svg
                width="11"
                height="11"
                viewBox="0 0 11 11"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.6"
                strokeLinecap="round"
                aria-hidden="true"
              >
                <path d="M2.5 2.5l6 6M8.5 2.5l-6 6" />
              </svg>
            </button>
          </div>
        ) : null}
        <PlanIndicator refreshKey={providerEpoch} />
        {slashShown && (
          <div className="mb-1 overflow-hidden rounded-lg border border-[var(--border-strong)] bg-[var(--surface-elev)] shadow-(--shadow-pop)">
            <div className="px-3 py-1.5 border-b border-[var(--border)]">
              <span className="font-mono text-[9px] uppercase tracking-[0.2em] text-[var(--text-faint)]">Commands</span>
            </div>
            <div id={slashListId} role="listbox" aria-label="Commands">
            {slashFiltered.map((cmd, i) => (
              <button
                key={cmd.label}
                type="button"
                id={`${slashListId}-${i}`}
                role="option"
                aria-selected={i === slashIdx}
                // Keeps the caret in the box; the click is what chooses, so
                // Enter and Space on a focused row choose too.
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => selectSlash(cmd)}
                onFocus={() => setSlashIdx(i)}
                onMouseEnter={() => setSlashIdx(i)}
                className={[
                  "flex w-full items-center gap-3 px-3 py-2 text-left transition",
                  i === slashIdx
                    ? "bg-[var(--accent-soft)] text-[var(--text)]"
                    : "text-[var(--text-dim)] hover:bg-[var(--surface-elev-2)]",
                ].join(" ")}
              >
                <span className="flex-1 min-w-0">
                  <span className="block text-sm font-medium leading-tight truncate">{cmd.label}</span>
                  {/* Faint is 4.47:1 on the active row's tint (#1456). */}
                  <span className={`block text-[10px] leading-snug truncate ${i === slashIdx ? "text-[var(--text-dim)]" : "text-[var(--text-faint)]"}`}>{cmd.description}</span>
                </span>
                <span className={`shrink-0 font-mono text-[9px] uppercase tracking-wider ${i === slashIdx ? "text-[var(--text-dim)]" : "text-[var(--text-faint)]"}`}>{cmd.category}</span>
              </button>
            ))}
            </div>
          </div>
        )}
        <div
          className="
            relative
            flex flex-col gap-2
            rounded-lg border border-[var(--border-input)]
            bg-[var(--surface)]
            p-2
            transition
            focus-within:border-[var(--accent)]
            focus-within:shadow-[0_0_0_3px_var(--accent-soft)]
          "
        >
          <div data-testid="chat-toggles" className="flex items-center gap-2">
          <button
            type="button"
            data-testid="plan-first-toggle"
            aria-label="Plan before acting"
            aria-pressed={planFirst}
            title={
              planFirst
                ? "Planning first — the assistant will show its steps before running them"
                : "Acting directly — turn this on to review a plan first"
            }
            onMouseDown={(e) => e.stopPropagation()}
            onClick={() => void togglePlanFirst()}
            className="btn-tool flex shrink-0 items-center gap-1.5 rounded-md px-2 py-1.5 font-mono text-[10px] uppercase tracking-[0.14em] transition"
          >
            Plan
          </button>
          <button
            type="button"
            data-testid="capabilities-toggle"
            aria-label="Show available tools and capabilities"
            aria-expanded={capsOpen}
            title="View & toggle assistant tools"
            onMouseDown={(e) => e.stopPropagation()}
            onClick={() => setCapsOpen((v) => !v)}
            className="
              btn-tool inline-flex h-8 shrink-0 items-center gap-1.5
              rounded-md
              px-2
              transition
            "
          >
            <svg
              width="12"
              height="12"
              viewBox="0 0 12 12"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <rect x="1.5" y="1.5" width="3.5" height="3.5" rx="0.6" />
              <rect x="7" y="1.5" width="3.5" height="3.5" rx="0.6" />
              <rect x="1.5" y="7" width="3.5" height="3.5" rx="0.6" />
              <rect x="7" y="7" width="3.5" height="3.5" rx="0.6" />
            </svg>
            <span className="font-mono text-[10px] uppercase tracking-wider">Tools</span>
          </button>
          {/* After its trigger, so Tab goes on into it. */}
          <CapabilitiesMenu
            open={capsOpen}
            onClose={() => setCapsOpen(false)}
          />
          </div>
          <div className="flex items-end gap-2">
          <textarea
            ref={textareaRef}
            aria-label="Message"
            aria-controls={slashShown ? slashListId : undefined}
            aria-activedescendant={slashShown ? `${slashListId}-${slashIdx}` : undefined}
            placeholder="Ask for an edit… or / for commands"
            disabled={busy}
            value={input}
            rows={1}
            onChange={(e) => {
              const val = e.target.value;
              setInput(val);
              if (val.startsWith("/")) {
                setSlashOpen(true);
                setSlashIdx(0);
              } else {
                setSlashOpen(false);
              }
            }}
            onKeyDown={(e) => {
              if (slashOpen) {
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  setSlashIdx((i) => Math.min(i + 1, slashFiltered.length - 1));
                  return;
                }
                if (e.key === "ArrowUp") {
                  e.preventDefault();
                  setSlashIdx((i) => Math.max(i - 1, 0));
                  return;
                }
                if (e.key === "Enter" && e.nativeEvent.keyCode !== 229 && slashFiltered[slashIdx]) {
                  e.preventDefault();
                  selectSlash(slashFiltered[slashIdx]);
                  return;
                }
                if (e.key === "Escape") {
                  e.preventDefault();
                  setSlashOpen(false);
                  return;
                }
              }
              // Enter while an input method is composing picks the
              // candidate; it does not send the half-typed message (#1454).
              // WebKit commits the candidate after `compositionend`, so there
              // `isComposing` is false and only the key code says so.
              if (
                e.key === "Enter" &&
                !e.shiftKey &&
                !e.nativeEvent.isComposing &&
                e.nativeEvent.keyCode !== 229
              ) {
                e.preventDefault();
                void submit();
              }
            }}
            className="
              max-h-28 min-h-[28px] min-w-0 flex-1
              resize-none bg-transparent
              text-sm text-[var(--text)]
              outline-none
              placeholder:text-[var(--text-faint)]
              disabled:opacity-60
            "
          />
          {busy && CAN_STOP ? (
            <button
              type="button"
              onClick={() => void stopTurn()}
              disabled={stopping}
              aria-label={stopping ? "Stopping the reply" : "Stop the reply"}
              title="Stop after the step that is running"
              data-testid="chat-stop"
              className="
                btn-primary inline-flex h-8 w-8 shrink-0 items-center justify-center
                transition disabled:opacity-60
              "
            >
              <span aria-hidden="true" className="h-2.5 w-2.5 rounded-[2px] bg-current" />
            </button>
          ) : (
          <button
            type="submit"
            disabled={busy || input.trim().length === 0}
            aria-label="Send message"
            className="
              btn-primary inline-flex h-8 w-8 shrink-0 items-center justify-center
              transition
            "
          >
            {busy ? (
              <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-current" />
            ) : (
              <svg
                width="14"
                height="14"
                viewBox="0 0 14 14"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.8"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M2 7h9M7 3l4 4-4 4" />
              </svg>
            )}
          </button>
          )}
          </div>
        </div>
        <p className="mt-1.5 px-1 text-[10px] font-mono uppercase tracking-[0.18em] text-[var(--text-faint)]">
          enter to send · shift+enter for newline · / for commands · ctrl+k for all tools
        </p>
      </form>
    </div>
  );
}

);
interface ChatHeaderProps {
  rendering?: boolean;
  onRequestRenderPreview?: () => void;
  selection?: { start: number; end: number } | null;
  onExportSelection?: () => void;
  exporting?: boolean;
}

/** A tool's summary line for the person: `track 0` there is their track 1. */
function countTracksFromOne(text: string): string {
  // Either case: the spectrum summary starts with "Track 0".
  return text.replace(
    /\b([Tt]rack) (\d+)\b/g,
    (_, word: string, index: string) => `${word} ${Number(index) + 1}`,
  );
}

function ChatHeader({
  rendering,
  onRequestRenderPreview,
  selection,
  onExportSelection,
  exporting,
}: ChatHeaderProps) {
  return (
    <div
      className="
        flex shrink-0 items-center justify-between
        border-b border-[var(--border)]
        bg-[var(--surface-elev)]
        px-4 py-2.5
      "
    >
      <div className="flex items-center gap-2">
        <h2 className="font-mono text-[11px] uppercase tracking-[0.2em] text-[var(--text-dim)]">
          Assistant
        </h2>
      </div>
      <div className="flex items-center gap-2">
        {selection ? (
          <button
            type="button"
            data-testid="export-selection-btn"
            onClick={onExportSelection}
            disabled={!!exporting}
            className="btn-tool text-xs rounded px-2 py-1 transition disabled:cursor-not-allowed disabled:opacity-60"
          >
            Export Selection
          </button>
        ) : null}
        <button
          type="button"
          data-testid="render-preview-button"
          disabled={!!rendering}
          onClick={onRequestRenderPreview}
          className="
            btn-tool inline-flex items-center gap-1.5
            rounded-md
            px-2.5 py-1
            font-mono text-[10px] uppercase tracking-wider
            transition
            disabled:cursor-not-allowed disabled:opacity-60
          "
        >
          <svg
            width="10"
            height="10"
            viewBox="0 0 10 10"
            fill="currentColor"
            aria-hidden="true"
          >
            <path d="M2 1.5v7l6-3.5z" />
          </svg>
          {rendering ? "rendering" : "preview"}
        </button>
      </div>
    </div>
  );
}

interface ChatEmptyHintsProps {
  onPick: (text: string) => void;
}

function ChatEmptyHints({ onPick }: ChatEmptyHintsProps) {
  return (
    <div className="flex flex-col gap-3 py-2">
      <div className="flex flex-col gap-1">
        <p className="font-mono text-[10px] uppercase tracking-[0.2em] text-[var(--text-dim)]">
          How it works
        </p>
        <p className="text-xs leading-relaxed text-[var(--text-faint)]">
          Load audio on the left, then describe what you want. The assistant uses tools to edit your session and saves each change as a node in the graph.
        </p>
      </div>

      <div>
        <p className="mb-1.5 font-mono text-[10px] uppercase tracking-[0.2em] text-[var(--text-faint)]">
          Try saying
        </p>
        <div className="flex flex-wrap gap-1.5">
          {CHAT_HINTS.map((h) => (
            <button
              key={h}
              type="button"
              onClick={() => onPick(h)}
              className="pill ring-hover bg-[var(--surface-elev)] px-2.5 py-1 text-xs text-[var(--text-dim)] transition hover:bg-[var(--accent-soft)] hover:text-[var(--accent-text)]"
            >
              &quot;{h}&quot;
            </button>
          ))}
        </div>
      </div>

      <p className="text-[10px] text-[var(--text-faint)]">
        Click the{" "}
        <span className="rounded border border-[var(--border-strong)] bg-[var(--surface-elev-2)] px-1 font-mono">
          Tools
        </span>{" "}
        button below to see all available audio editing operations.
      </p>
    </div>
  );
}

/**
 * What to say when a tool that runs a model on this computer cannot run
 * because of something the user sets up (#384, #1398): the speech model for
 * `transcribe`, the speaker model for `diarize`, the stem model for
 * `separate_stems`.
 *
 * It is drawn from the failed call's own view (`model_setup`, which the
 * backend makes from the marker that begins the tool's error), under that
 * call's badge. It used to be found by searching the assistant's reply for the
 * words of the tool's error, which the assistant rephrases, and which a
 * reply about anything else could contain.
 *
 * Each problem says what the user does. The two that Settings fixes get a
 * button to it; Settings opens on Account, at that model's row.
 */
function ModelSetupCard({
  model,
  problem,
  onOpenSettings,
}: {
  model: SetupModel;
  problem: SetupProblem;
  onOpenSettings?: (reveal: SetupRow) => void;
}) {
  const text = MODEL_SETUP[model][problem];
  return (
    <div
      className="rounded-md border border-[var(--warning-border)] bg-[var(--warning-soft)] px-3 py-2.5 text-xs"
      data-testid="model-setup-card"
      data-model={model}
      data-problem={problem}
    >
      <p className="mb-1.5 font-medium text-[var(--warning)]">{text.title}</p>
      <p className="text-[var(--text-dim)]">{text.body}</p>
      {text.inSettings && onOpenSettings ? (
        <button
          type="button"
          data-testid="model-setup-open-settings"
          onClick={() => onOpenSettings(SETUP_ROW[model])}
          className="
            btn-secondary mt-2 rounded
            px-2 py-0.5 font-mono text-[10px] uppercase tracking-wider
          "
        >
          Open Settings
        </button>
      ) : null}
    </div>
  );
}

/**
 * What the app puts on a message while the snap toggle is on. The same
 * text as `SNAP_MARKER` in `crates/tools/src/dispatcher.rs`, which looks
 * for it exactly.
 */
export const SNAP_MARKER = "[snap cuts to zero crossings]";

/**
 * A time as the assistant is sent it: to the millisecond (#1204).
 *
 * The pill shows hundredths, which is plenty to read. The wire took the
 * same format, so a selection reached the cut tools up to 5 ms from
 * where it was drawn, a few hundred samples, which undid any snap.
 */
export function wireTime(sec: number): string {
  // Rounded once, to whole milliseconds, before splitting off the
  // minutes: 59.9996 s is 1:00.000, not 0:60.000.
  const ms = Math.round(sec * 1000);
  const m = Math.floor(ms / 60_000);
  const s = (ms - m * 60_000) / 1000;
  return `${m}:${s.toFixed(3).padStart(6, "0")}`;
}

function fmtTime(sec: number): string {
  const m = Math.floor(sec / 60);
  const s = sec - m * 60;
  return `${m}:${s.toFixed(2).padStart(5, "0")}`;
}
