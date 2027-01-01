/**
 * Type-safe wrappers around the Tauri command + event surface exposed
 * by the Rust backend in `apps/desktop/src-tauri/src/commands/` and
 * `events.rs`.
 *
 * The shapes listed in `./generated/commandTypes` are generated from the
 * Rust types (`crates/app-core/tests/ts_bindings.rs` fails when the file
 * is stale), so a Rust change to one shows up here as a type error. The
 * other shapes in this file are still HAND-ALIGNED with the Rust types:
 * moving one means deriving `ts_rs::TS` on its Rust type (#1388).
 *
 * Phase 1 keeps the surface minimal — the chat panel (M12) and the
 * settings panel (M13) consume this module directly without any
 * higher-level abstraction.
 */

import { transport, type Unlisten } from "./transport";

function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return transport.invoke<T>(command, args);
}
const listen = transport.listen;
type UnlistenFn = Unlisten;

import type { SavedTrail } from "./headTrail";
import type { TimerRecordResult } from "./recording";
import type { InterruptedTake } from "./interruptedTakes";

// The shapes the commands send and take, generated from the Rust types
// (crates/app-core/tests/ts_bindings.rs, #1388).
export type {
  TranscriptWord,
  TranscriptSource,
  Transcript,
  ProjectMeta,
  ProjectInfo,
  ViewState,
  RecentProject,
  CopyReport,
  TemplateInfo,
  BatchLoadResult,
  EnvelopePoint,
  ClipSummary,
  TrackSummary,
  LaneWindow,
  GraphNode,
  GraphSummary,
  RenderWarningScope,
  RenderWarning,
  ModelInfo,
  ModelCatalogue,
  ProbeReport,
  SpectrumPoint,
  SetupModel,
  SetupProblem,
  ToolView,
  SkillSummary,
  SkillContent,
  CapabilityDescriptor,
  Capabilities,
  AgentProfileModel,
  AgentProfileSummary,
  AgentProfileContent,
  McpServerStatus,
  McpServerEntry,
  McpServerListEntry,
  CrashReportsStatus,
  WebviewErrorReport,
} from "./generated/commandTypes";
import type {
  Transcript,
  ProjectMeta,
  ViewState,
  RecentProject,
  TemplateInfo,
  TrackSummary,
  LaneWindow,
  GraphSummary,
  RenderWarning,
  ModelCatalogue,
  ProbeReport,
  ToolView,
  SkillSummary,
  SkillContent,
  Capabilities,
  AgentProfileSummary,
  AgentProfileContent,
  McpServerEntry,
  McpServerListEntry,
  CrashReportsStatus,
  WebviewErrorReport,
} from "./generated/commandTypes";

export type { SavedTrail };

export type NodeId = string;

export interface SessionNode {
  id: NodeId;
  parent: NodeId | null;
  created_at: string;
  label: string | null;
  reasoning: string | null;
  state: SessionState;
}

export interface SessionState {
  tracks: unknown[];
  bus_routing: unknown;
  master_chain: unknown[];
  tempo_map: unknown;
  key_map: unknown | null;
  transcript: unknown | null;
  sample_rate: number;
  length_samples: number;
}

export const sendMessage = (text: string, disabledTools?: string[]): Promise<void> =>
  invoke<void>("send_message", { text, disabledTools: disabledTools ?? [] });

/**
 * Stop the running chat turn at its next wait (#1454). A step whose tools
 * have started finishes first. `send_message` then resolves as a turn that
 * ended. Answers whether a turn was running.
 */
export const stopChatTurn = (): Promise<boolean> => invoke<boolean>("stop_chat_turn");

export type ProviderId =
  | "anthropic"
  | "openrouter"
  | "openai"
  | "groq"
  | "gemini"
  | "ollama"
  | ChatGptProviderId;

/**
 * The providers that are used with a key: every one but the ChatGPT plan,
 * which is used by signing in and has no key or address to save, read or
 * clear (the backend refuses them for it, signed in or not).
 */
export type KeyProviderId = Exclude<ProviderId, ChatGptProviderId>;

/**
 * The ChatGPT plan's provider id (#474). Settings offers it as a card, not a
 * key field, and it is what `get_active_provider` answers once a person has
 * made the plan active. A test holds Settings' list to the registry.
 */
export type ChatGptProviderId = "chatgpt";

/**
 * `apiKey` is the key typed into the form, if any; without one the backend
 * uses the key saved for `provider`, which never leaves it.
 */
export const listModelsFor = (
  provider: ProviderId,
  apiKey?: string,
): Promise<ModelCatalogue> =>
  invoke<ModelCatalogue>("list_models_for", {
    provider,
    apiKey: apiKey ?? null,
  });

/**
 * What a save changes for one provider. Every field but `provider` is
 * optional: an absent one is left as it is, and an empty `baseUrl` or
 * `effort` clears the setting (the provider's own address, the model's own
 * level), which is what Settings sends for an emptied field.
 */
export interface ProviderSettingsChange {
  provider: ProviderId;
  /** The key typed into the form. The ChatGPT plan has none. */
  key?: string;
  model?: string;
  /** The ChatGPT plan has none. */
  baseUrl?: string;
  /** `""` is "Default". */
  effort?: ReasoningEffort | "";
}

/**
 * Save settings for one provider, make it the active provider and rebuild
 * the agent once: ADR 0005's one call. Nothing is written if any field is
 * refused. Resolves with where it was saved, once, as
 * {@link getKeychainPersistence} says where saves go now:
 * `persistent: false` is a save that fell back to the kernel keyring because
 * no Secret Service could be reached, and will not survive a reboot. The
 * values are saved and used all the same.
 */
export const saveProviderSettings = (
  change: ProviderSettingsChange,
): Promise<KeychainPersistence> =>
  invoke<KeychainPersistence>("save_provider_settings", {
    provider: change.provider,
    key: change.key ?? null,
    model: change.model ?? null,
    baseUrl: change.baseUrl ?? null,
    effort: change.effort ?? null,
  });

/** {@link saveProviderSettings} for a model pick alone. */
export const setActiveModel = (
  provider: ProviderId,
  model: string,
): Promise<KeychainPersistence> => saveProviderSettings({ provider, model });

export const getActiveModel = (provider: ProviderId): Promise<string> =>
  invoke<string>("get_active_model", { provider });

/**
 * Whether the active provider has what it needs (a stored key, or none
 * required). Rejects when the keychain could not be read, which is not
 * the same as resolving `false`: `false` means "ask the user for a key",
 * a rejection means "a key may well be there, and we could not look"
 * (#394).
 */
export const hasApiKey = (): Promise<boolean> =>
  invoke<boolean>("has_api_key");

/**
 * Whether `provider` has a stored key. Rejects when the keychain could
 * not be read, as {@link hasApiKey} does.
 */
export const hasApiKeyFor = (
  provider: ProviderId,
): Promise<boolean> =>
  invoke<boolean>("has_api_key_for", { provider });

// ---------------------------------------------------------------------------
// The ChatGPT plan: Sign in with ChatGPT (#474)
// ---------------------------------------------------------------------------
//
// Mirrors `commands/chatgpt.rs` and `chatgpt.rs`. No command here returns a token or
// a local path, and the window never opens the browser or sees the URL: the
// backend does, so no opener capability exists and the CSP is unchanged.

/**
 * Where the sign-in stands (`ChatGptStatusDto.state`):
 *
 * - `signed_out`: no account, or the person signed out of it.
 * - `signing_in`: the browser is open and edytlab is waiting. Cancel with
 *   {@link chatgptCancelSignIn}.
 * - `signed_in`: ready to use the plan.
 * - `plan_disabled`: signed in, but plan usage was declined; signing in with
 *   `enable_plan_usage` asks again.
 * - `session_ended`: over without a sign-out; `reason.code` says why.
 * - `unread`: a sign-in is saved but its token has not been read from the
 *   keychain (it refused access at launch, or could not be read).
 * - `unavailable`: this build could not open the session.
 */
export type ChatGptState =
  | "signed_out"
  | "signing_in"
  | "signed_in"
  | "plan_disabled"
  | "session_ended"
  | "unread"
  | "unavailable";

/** `ChatGptStatusDto.reason.code`. */
export type ChatGptReasonCode =
  | "plan_usage_declined"
  | "refresh_token_unusable"
  | "id_token_rejected"
  | "no_refresh_token"
  | "not_stored"
  | "signed_out_elsewhere"
  | "replaced_elsewhere"
  | "keychain_unread"
  | "no_config_dir";

/**
 * Where the refresh token is kept: `keychain`, `kernel_keyring` (Linux with
 * no Secret Service: gone at the next reboot) or `memory` (the keychain
 * refused it: gone when edytlab quits). Same words as
 * {@link KeychainPersistence}: `persistent` and why not.
 */
export interface ChatGptTokenStorage {
  kind: "keychain" | "kernel_keyring" | "memory";
  persistent: boolean;
  reason: string | null;
}

/**
 * `ChatGptStatusDto`: what {@link chatgptStatus} answers and
 * {@link onChatGptStatus} delivers whenever it changes. `email` is the
 * account's label when the session has one and the state is not
 * `signed_out`. `pendingMessage` is true while a message waits for the
 * Continue card ({@link chatgptTakePendingMessage}).
 */
export interface ChatGptStatus {
  state: ChatGptState;
  email: string | null;
  reason: { code: ChatGptReasonCode; message: string } | null;
  tokenStorage: ChatGptTokenStorage | null;
  pendingMessage: boolean;
}

/**
 * What the person asked for: `sign_in` (Continue with ChatGPT), `enable_plan_usage`
 * (ask for consent again after declining it) or `another_account`.
 */
export type ChatGptSignInIntent = "sign_in" | "enable_plan_usage" | "another_account";

/** Where status changes arrive: `events::CHATGPT_STATUS`. */
const CHATGPT_STATUS_EVENT = "chatgpt://status";

/** Reads the status. No keychain read and no request. */
export const chatgptStatus = (): Promise<ChatGptStatus> =>
  invoke<ChatGptStatus>("chatgpt_status");

/**
 * Signs in through the system browser, which the backend opens. Resolves
 * when the sign-in is over, which can be minutes. A cancel resolves with the
 * status as it then stands; a failure (the browser came back with an error, a
 * timeout, another account than the one saved) rejects with a sentence.
 * Follow it on {@link onChatGptStatus}: `signing_in` arrives once the
 * browser is about to open.
 */
export const chatgptSignIn = (
  intent: ChatGptSignInIntent = "sign_in",
): Promise<ChatGptStatus> => invoke<ChatGptStatus>("chatgpt_sign_in", { intent });

/** Ends the sign-in in progress, if there is one. */
export const chatgptCancelSignIn = (): Promise<void> =>
  invoke<void>("chatgpt_cancel_sign_in");

/**
 * `ChatGptEndDto`: what a sign-out or a start over did. `notice`, when there
 * is one, is for the person: what could not be confirmed, or that the old
 * entry may remain in ChatGPT's settings. `registrationForgotten` is present
 * for a start over only.
 */
export interface ChatGptEnd {
  status: ChatGptStatus;
  revocation: "confirmed" | "not_confirmed" | "nothing_to_revoke";
  tokenRemoved: boolean;
  registrationForgotten?: boolean;
  notice: string | null;
}

/** Signs out: revokes the token and removes it. The registered client stays. */
export const chatgptSignOut = (): Promise<ChatGptEnd> =>
  invoke<ChatGptEnd>("chatgpt_sign_out");

/**
 * Start over (G13): signs out and forgets the registered client, so the next
 * sign-in registers edytlab again. Rejects while a sign-in is in progress.
 */
export const chatgptForgetRegistration = (): Promise<ChatGptEnd> =>
  invoke<ChatGptEnd>("chatgpt_forget_registration");

/**
 * `PendingMessageDto`: a message a turn could not send because the session
 * ended (G9). After signing in, send `resumeText` with `disabledTools`
 * ({@link sendMessage}). `resumeText` is the person's own text when the turn
 * got no further than sending it, and a line asking the model to carry on
 * when tools had already run (`progressed`).
 */
export interface PendingChatGptMessage {
  text: string;
  resumeText: string;
  disabledTools: string[];
  progressed: boolean;
}

/**
 * Takes the message kept for the Continue card, and forgets it (the status
 * stops saying `pendingMessage`). `null` when nothing is kept. In memory only.
 */
export const chatgptTakePendingMessage = (): Promise<PendingChatGptMessage | null> =>
  invoke<PendingChatGptMessage | null>("chatgpt_take_pending_message");

export const onChatGptStatus = (
  cb: (status: ChatGptStatus) => void,
): Promise<UnlistenFn> =>
  listen<ChatGptStatus>(CHATGPT_STATUS_EVENT, (e) => cb(e.payload));

/**
 * Opens ChatGPT's usage page (`https://chatgpt.com/settings/usage`) in the
 * system browser: the **Manage usage** link (G15). The window has no opener,
 * so the backend opens it, and it takes no address: the webview cannot ask
 * for another page. Rejects with a sentence if no browser could be opened.
 */
export const openChatgptUsage = (): Promise<void> =>
  invoke<void>("open_chatgpt_usage");

/**
 * Whether keys and settings saved now survive a reboot, or, as the answer
 * of a save, whether that one did. `persistent: false` is Linux with no
 * Secret Service running: they are kept in the kernel keyring until the
 * machine restarts. `reason` is why the Secret Service could not be used,
 * when there is one to give.
 */
export interface KeychainPersistence {
  persistent: boolean;
  reason: string | null;
}

export const getKeychainPersistence = (): Promise<KeychainPersistence> =>
  invoke<KeychainPersistence>("get_keychain_persistence");

/**
 * Where the ONNX Runtime library that loaded came from: `bundled` is the
 * installer's copy, `environment` the file `ORT_DYLIB_PATH` names,
 * `executable` one beside the executable on macOS or Linux (a development
 * build; not the installer's).
 */
export type MlRuntimeSource = "bundled" | "environment" | "executable";

/**
 * The answer of {@link mlRuntimeStatus}, tagged by `state`. Each is an
 * answer, not a failure: `missing` is what a build from source says, and
 * every release up to v0.6.1; the installers after it carry the runtime
 * and say `found`, `bundled` (#383).
 *
 * - `found`: a library was checked and loaded; `version` is what it reports.
 * - `missing`: none exists at any place the loader looks (`searched`).
 * - `unsupportedOs`: one was found, but macOS is older than its minimum
 *   (`needs`), so it was not opened (`running` is this Mac's version).
 * - `loadFailed`: one was found and could not be loaded; `path` is null for
 *   an error that names no file.
 */
export type MlRuntimeStatus =
  | { state: "found"; version: string; path: string; source: MlRuntimeSource }
  | { state: "missing"; searched: string[] }
  | { state: "unsupportedOs"; needs: string; running: string }
  | { state: "loadFailed"; path: string | null; reason: string };

/**
 * Which ONNX Runtime library the app found, and its version. Loads the
 * library if it has not been, off the main thread, so a library that is
 * missing, broken, or not usable on this macOS (it is the OS that can be too
 * old) comes back as a status and never as a hang. It does not mean stem
 * separation or transcription run.
 */
export const mlRuntimeStatus = (): Promise<MlRuntimeStatus> =>
  invoke<MlRuntimeStatus>("ml_runtime_status");

/**
 * The text of the third-party notices file the installer carries (licence
 * texts and copyright lines of the libraries, fonts and code edytlab is built
 * from). Read-only: the command opens one fixed file in the app's own
 * resource directory and takes no argument. Rejects with a sentence (never a
 * path) when the file is not in the build.
 */
export const thirdPartyNotices = (): Promise<string> =>
  invoke<string>("third_party_notices");

/** Whether Send crash reports is on, and whether this build can send. */
export const getCrashReports = (): Promise<CrashReportsStatus> =>
  invoke<CrashReportsStatus>("get_crash_reports");

/**
 * Turn Send crash reports on or off, at once and for later launches (saved
 * in `~/.edytlab/settings.json`, never the keychain). Rejects with "could not
 * save the crash reports setting" when it applies to this launch only.
 */
export const setCrashReports = (enabled: boolean): Promise<CrashReportsStatus> =>
  invoke<CrashReportsStatus>("set_crash_reports", { enabled });

/**
 * Hand an uncaught webview error to the backend's crash reporter. It is sent
 * only when Send crash reports is on in a build that can send, and scrubbed
 * of paths, quoted text, keys and email addresses first; otherwise it is
 * dropped. Always resolves.
 */
export const reportWebviewError = (report: WebviewErrorReport): Promise<void> =>
  invoke<void>("report_webview_error", { report });

/**
 * Where a downloadable model is, tagged by `state` (#383). The same object
 * is the answer of every model command and the payload of the
 * `ml-model-progress` event.
 *
 * - `not_downloaded`: not (completely) on disk, nothing is downloading it.
 *   `bytes` above zero is a partial download a click will resume.
 * - `downloading`: a transfer is running; `received` of `total` bytes.
 * - `ready`: every file is on disk and checked against its SHA-256. It is
 *   loaded when `transcribe` first needs it, not before (#384).
 * - `failed`: the last transfer ended with `reason`; the partial file is
 *   kept for a retry.
 *
 * `bytes` is the model's size on disk now and `size` its whole size.
 */
export type MlModelStatus = {
  model: string;
  bytes: number;
  size: number;
} & (
  | { state: "not_downloaded" }
  | { state: "downloading"; received: number; total: number }
  | { state: "ready" }
  | { state: "failed"; reason: string }
);

/**
 * Where `model` is. Reads the disk (and checks the files when they are all
 * there) but makes no network request.
 */
export const mlModelStatus = (model: string): Promise<MlModelStatus> =>
  invoke<MlModelStatus>("ml_model_status", { model });

/**
 * Start downloading `model` and return at once with `downloading`; the
 * progress and the end arrive on {@link onMlModelProgress}. A partial file
 * from an earlier attempt is resumed.
 *
 * **Call it from the user's click on Download and from nowhere else**: it
 * makes a request to huggingface.co. No tool, agent path or launch code
 * downloads a model, and `speechModelOnlyOnClick.test.ts` fails if another
 * file calls this.
 */
export const downloadMlModel = (model: string): Promise<MlModelStatus> =>
  invoke<MlModelStatus>("download_ml_model", { model });

/**
 * Stop a running download. It keeps the partial file; the event says
 * `not_downloaded` when it has stopped.
 */
export const cancelMlModelDownload = (model: string): Promise<MlModelStatus> =>
  invoke<MlModelStatus>("cancel_ml_model_download", { model });

/**
 * Delete the model's own files (and its partial ones) from the models
 * folder. Refused while it downloads.
 */
export const removeMlModel = (model: string): Promise<MlModelStatus> =>
  invoke<MlModelStatus>("remove_ml_model", { model });

/**
 * Every change of a model's state: the start, progress (at most every
 * 100 ms), the end, a cancel and a removal.
 */
export const onMlModelProgress = (
  cb: (status: MlModelStatus) => void,
): Promise<UnlistenFn> =>
  listen<MlModelStatus>("ml-model-progress", (e) => cb(e.payload));

export const clearApiKeyFor = (provider: KeyProviderId): Promise<void> =>
  invoke<void>("clear_api_key_for", { provider });

export const testApiKey = (key: string): Promise<void> =>
  invoke<void>("test_api_key", { key });

/**
 * `baseUrl` and `model` are the values currently typed into Settings,
 * not the saved ones — testing an endpoint before saving it is the
 * point of the button.
 */
export const testApiKeyFor = (
  provider: ProviderId,
  key: string,
  baseUrl?: string,
  model?: string,
): Promise<ProbeReport> =>
  invoke<ProbeReport>("test_api_key_for", {
    provider,
    key,
    baseUrl: baseUrl ?? null,
    model: model ?? null,
  });

export const listProviders = (): Promise<ProviderId[]> =>
  invoke<ProviderId[]>("list_providers");

export const getActiveProvider = (): Promise<ProviderId> =>
  invoke<ProviderId>("get_active_provider");

/** {@link saveProviderSettings} for choosing the provider alone. */
export const setActiveProvider = (
  provider: ProviderId,
): Promise<KeychainPersistence> => saveProviderSettings({ provider });

/** A provider's base-URL override, or null when it uses the built-in one. */
export const getBaseUrlFor = (provider: KeyProviderId): Promise<string | null> =>
  invoke<string | null>("get_base_url_for", { provider });

/** The URL a provider ships with — shown as the placeholder. */
export const defaultBaseUrlFor = (provider: KeyProviderId): Promise<string> =>
  invoke<string>("default_base_url_for", { provider });

/**
 * How hard the model works on a response — Anthropic's
 * `output_config.effort`. Higher is slower and spends more tokens.
 * Leaving it unset (`null`) uses the model's own default.
 */
export type ReasoningEffort = "low" | "medium" | "high" | "xhigh" | "max";

/**
 * A provider's reasoning effort, or null for the model's default. Saved with
 * {@link saveProviderSettings}, where `effort: ""` is "Default".
 */
export const getEffortFor = (
  provider: ProviderId,
): Promise<ReasoningEffort | null> =>
  invoke<ReasoningEffort | null>("get_effort_for", { provider });

export const getSessionHead = (): Promise<NodeId> =>
  invoke<NodeId>("get_session_head");

// -----------------------------------------------------------------------------
// memory
// -----------------------------------------------------------------------------

export type MemoryScope = "global" | "project";

export const readMemory = (scope: MemoryScope): Promise<string> =>
  invoke<string>("read_memory", { scope });

export const writeMemory = (
  scope: MemoryScope,
  contents: string,
): Promise<void> => invoke<void>("write_memory", { scope, contents });

// -----------------------------------------------------------------------------
// skills
// -----------------------------------------------------------------------------

export const listSkills = (): Promise<SkillSummary[]> =>
  invoke<SkillSummary[]>("list_skills");

export const readSkill = (name: string): Promise<SkillContent> =>
  invoke<SkillContent>("read_skill", { name });

export const upsertSkill = (
  name: string,
  content: SkillContent,
): Promise<void> => invoke<void>("upsert_skill", { name, content });

export const deleteSkill = (name: string): Promise<void> =>
  invoke<void>("delete_skill", { name });

// -----------------------------------------------------------------------------
// agent profiles
// -----------------------------------------------------------------------------

export const listAgentProfiles = (): Promise<AgentProfileSummary[]> =>
  invoke<AgentProfileSummary[]>("list_agent_profiles");

export const readAgentProfile = (name: string): Promise<AgentProfileContent> =>
  invoke<AgentProfileContent>("read_agent_profile", { name });

export const upsertAgentProfile = (
  name: string,
  content: AgentProfileContent,
): Promise<void> => invoke<void>("upsert_agent_profile", { name, content });

export const deleteAgentProfile = (name: string): Promise<void> =>
  invoke<void>("delete_agent_profile", { name });

export const getActiveAgentProfile = (): Promise<string | null> =>
  invoke<string | null>("get_active_agent_profile");

export const setActiveAgentProfile = (name: string | null): Promise<void> =>
  invoke<void>("set_active_agent_profile", { name });

// -----------------------------------------------------------------------------
// MCP servers — `~/.edytlab/mcp.json`
// -----------------------------------------------------------------------------

export type McpTransport = "stdio" | "sse";

export const listMcpServers = (): Promise<McpServerListEntry[]> =>
  invoke<McpServerListEntry[]>("list_mcp_servers");

export const readMcpServer = (id: string): Promise<McpServerEntry> =>
  invoke<McpServerEntry>("read_mcp_server", { id });

export const upsertMcpServer = (
  id: string,
  entry: McpServerEntry,
): Promise<void> => invoke<void>("upsert_mcp_server", { id, entry });

export const deleteMcpServer = (id: string): Promise<void> =>
  invoke<void>("delete_mcp_server", { id });

export const restartMcpServer = (id: string): Promise<void> =>
  invoke<void>("restart_mcp_server", { id });

// -----------------------------------------------------------------------------
// session graph
// -----------------------------------------------------------------------------

export const getNode = (id: NodeId): Promise<SessionNode> =>
  invoke<SessionNode>("get_node", { id });

export const getGraph = (): Promise<GraphSummary> =>
  invoke<GraphSummary>("get_graph");

export const renderPreview = (node: NodeId): Promise<string> =>
  invoke<string>("render_preview", { node });

/**
 * What a render of `node` leaves out, answered from the node's stored
 * chains with no render (#532). Empty when nothing is. `render_preview`
 * answers a bare path, so this is how the window learns of a skipped
 * effect before and after Play.
 */
export const getRenderWarnings = (node: NodeId): Promise<RenderWarning[]> =>
  invoke<RenderWarning[]>("get_render_warnings", { node });

/** What `render_range` answers that the window reads. */
export interface RangeExport {
  /** What the file was written without; `[]` when nothing was left out. */
  warnings: RenderWarning[];
}

export async function renderRange(
  nodeId: string,
  startSec: number,
  endSec: number,
  outPath: string,
): Promise<RangeExport> {
  const answer = await invoke<Partial<RangeExport> | undefined>("render_range", {
    nodeId,
    startSec,
    endSec,
    outPath,
  });
  return { warnings: answer?.warnings ?? [] };
}

/**
 * What `prepare_compare` answers: both renders, what each left out, and the
 * compare they belong to.
 *
 * The paths are the preview cache's entries for the two nodes (#575). The
 * cache keeps them for as long as the compare is open, because the A/B bar
 * loads a side from its file on every switch; `endCompare(compare_id)`
 * lets them go.
 */
export interface PreparedCompare {
  a_path: string;
  b_path: string;
  a_warnings: RenderWarning[];
  b_warnings: RenderWarning[];
  compare_id: number;
}

export const prepareCompare = (a: NodeId, b: NodeId): Promise<PreparedCompare> =>
  invoke<PreparedCompare>("prepare_compare", { a, b });

/**
 * The compare `compareId` is over: its two renders are ordinary cache
 * entries again, which the cache may evict. Ending one that is no longer the
 * open compare (a newer one has started) changes nothing.
 */
export const endCompare = (compareId: number): Promise<void> =>
  invoke<void>("end_compare", { compareId });

// -----------------------------------------------------------------------------
// Events
// -----------------------------------------------------------------------------

export const onTextDelta = (
  cb: (text: string) => void,
): Promise<UnlistenFn> =>
  listen<{ text: string }>("agent://text-delta", (e) => cb(e.payload.text));

export const onToolCall = (
  cb: (name: string, id: string) => void,
): Promise<UnlistenFn> =>
  listen<{ name: string; id: string }>("agent://tool-call", (e) =>
    cb(e.payload.name, e.payload.id),
  );

/**
 * `notRun` is true for a call that was announced but never dispatched:
 * the user declined or reworded the held step, did not answer in five
 * minutes, or the step would have gone past the tool budget. `ok` is
 * then false and there is no `view`, but it was not a failure — nothing
 * ran — so show it as "not run".
 */
export const onToolCallEnd = (
  cb: (
    id: string,
    ok: boolean,
    view: ToolView | undefined,
    notRun: boolean,
  ) => void,
): Promise<UnlistenFn> =>
  listen<{ id: string; ok: boolean; view?: ToolView; not_run?: boolean }>(
    "agent://tool-call-end",
    (e) =>
      cb(e.payload.id, e.payload.ok, e.payload.view, e.payload.not_run === true),
  );

export const onNodeCreated = (
  cb: (nodeId: NodeId) => void,
): Promise<UnlistenFn> =>
  listen<{ node_id: string }>("agent://node-created", (e) =>
    cb(e.payload.node_id),
  );

export const onAgentDone = (cb: () => void): Promise<UnlistenFn> =>
  listen<Record<string, never>>("agent://done", () => cb());

/**
 * A step as the card showed it. `tool` is not editable; it travels with
 * the edited `description` so the agent is told `tool — description`
 * rather than a bare `track: 1` it would have to match to a tool itself.
 */
export interface EditedPlanStep {
  tool: string;
  description: string;
}

export const approvePlan = (steps?: EditedPlanStep[]): Promise<void> =>
  invoke<void>("approve_plan", { steps: steps && steps.length > 0 ? steps : null });

/**
 * Decline a plan, or a held first edit (#415). The waiting turn ends
 * having run nothing that changes the session and appended no node —
 * previously the only exits were approving it or waiting out a
 * five-minute timeout. For a held edit the model is told the user
 * declined.
 */
export const rejectPlan = (): Promise<void> => invoke<void>("reject_plan");

/** Ask for a plan before every turn, not only mashup-classified ones. */
export const setPlanFirst = (enabled: boolean): Promise<void> =>
  invoke<void>("set_plan_first", { enabled });

export const getPlanFirst = (): Promise<boolean> =>
  invoke<boolean>("get_plan_first");

/**
 * Something needs the user's approval before it runs: the model's plan,
 * or, with Plan first on and no plan from the model, the first step that
 * would change the session (#415). The steps of a held edit are its
 * concrete tool calls, one `{step, tool, description}` per call, with the
 * arguments it will run with as the description.
 *
 * A model's plan is checked first: steps that name nothing, or a tool the
 * turn cannot call, are dropped. A step whose tool does nothing in this
 * build carries `unavailable: true` (#482). The payload is still the
 * model's JSON, so nothing in it is guaranteed; see `toPlanStep`.
 */
export const onPlan = (
  cb: (steps: Record<string, unknown>[]) => void,
): Promise<UnlistenFn> =>
  listen<{ steps: Record<string, unknown>[] }>("agent://plan", (e) =>
    cb(e.payload.steps),
  );

/**
 * A plan was asked for and none arrived (#267).
 *
 * Distinct from receiving no `onPlan` at all, which means no plan was
 * requested for this turn. Without this the two are indistinguishable
 * from the outside, and a user who turned Plan First on would watch the
 * agent act while assuming the model had decided no plan was needed.
 *
 * `firstEditHeld` says what happens next: `true` when Plan first is on and
 * the turn will show its first edit for approval before running it
 * (#415), `false` when the turn proceeds without a gate.
 */
export const onPlanUnavailable = (
  cb: (reason: string, firstEditHeld: boolean) => void,
): Promise<UnlistenFn> =>
  listen<{ reason: string; first_edit_held?: boolean }>(
    "agent://plan-unavailable",
    (e) => cb(e.payload.reason, e.payload.first_edit_held ?? false),
  );

/**
 * The user declined a plan or a held edit and the turn has ended without
 * a `done` (#415).
 *
 * For a held edit, text and tool badges for the declined calls are
 * already on screen by now, so this is what tells the transcript to
 * settle them rather than leave a half-streamed bubble behind.
 */
export const onPlanRejected = (cb: () => void): Promise<UnlistenFn> =>
  listen<null>("agent://plan-rejected", () => cb());

// ---- Marker / selection IPC ----

export interface MarkerAnnotation {
  id: string;
  name: string;
  kind: "marker";
  time_sec: number;
}

export interface RegionAnnotation {
  id: string;
  name: string;
  kind: "region";
  start_sec: number;
  end_sec: number;
}

export type Marker = MarkerAnnotation | RegionAnnotation;

export const setSelectionContext = (
  range: { start_sec: number; end_sec: number } | null,
): Promise<void> => invoke("set_selection_context", { range });

// ---- Transcript IPC (#157) ----

/**
 * The transcript at the current head, and where it came from.
 *
 * No words is the honest answer for "not transcribed yet" — that is an
 * ordinary state, not a fault, and the pane says so from the empty list
 * rather than from an error.
 */
export const getTranscript = (): Promise<Transcript> =>
  invoke<Transcript>("get_transcript");

export const listMarkers = (): Promise<Marker[]> =>
  invoke<Marker[]>("list_markers");

/**
 * Progress from a long-running tool (#169 §1).
 *
 * `batch_apply` emits one event per file plus a final `done`. A tool
 * call is a single round trip, so without this a twelve-file batch is
 * an unexplained pause. `transcribe` (#384) emits one per 30 s window of
 * audio, with `file` the track ("track 1") or the file's name, and a
 * final `done`; `total` is an estimate that can grow.
 */
export interface ToolProgress {
  kind: string;
  /** Absent on the final event. */
  index?: number;
  /** Absent on reports that are not a file count, such as `timer_record`. */
  total?: number;
  file?: string;
  succeeded?: number;
  refused?: number;
  done?: boolean;
  cancelled?: boolean;
  /**
   * `select_region` reports the region it matched on this same channel
   * (`kind: "selection"`). It is not progress — see `ToolProgressBar`'s
   * allow-list — and these are the fields that make it useful (#252).
   */
  start_sec?: number;
  end_sec?: number;
  matched?: string;
  /**
   * `timer_record` reports a countdown on this channel, not a file
   * count (#225 §4). `recording` is false while it is still waiting to
   * start and true once capturing; `remaining_sec` counts down to
   * whichever comes next.
   *
   * `total` is absent on these, which is why the strip has to branch on
   * `kind` rather than render every allow-listed report the same way.
   */
  recording?: boolean;
  remaining_sec?: number;
  /**
   * `punch_record` (#203) reports where the take is on this channel:
   * `preparing` (the two renders of the monitor), then `preroll`,
   * `recording` (inside the region) and `postroll`, with `remaining_sec` to
   * the end of that part. Not on `total`/`index`, like `timer_record`.
   */
  phase?: "preparing" | "preroll" | "recording" | "postroll" | "applying";
  /**
   * `calibrate_latency` (#203): run `run` of `runs` is about to play its
   * test sweeps. Not on the progress strip's allow-list; the Audio tab's
   * row reads it for itself.
   */
  run?: number;
  runs?: number;
}

export const onToolProgress = (
  cb: (p: ToolProgress) => void,
): Promise<UnlistenFn> =>
  listen<ToolProgress>("tool-progress", (e) => cb(e.payload));

/**
 * Record unattended: begin after a delay, stop after a duration
 * (#203 §2). Either half alone is useful — "start in ten minutes" and
 * "record for thirty seconds" are different requests.
 *
 * Resolves when the take is saved. Progress and the countdown arrive on
 * the same channel as batch progress, and `cancelTimerRecord`
 * stops it — during the countdown as well as during the take.
 */
export const timerRecord = (
  schedule: { startAfterSec?: number; durationSec?: number },
): Promise<TimerRecordResult> =>
  invoke("timer_record", {
    startAfterSec: schedule.startAfterSec ?? null,
    durationSec: schedule.durationSec ?? null,
  });

/**
 * End the armed timer; a take under way is kept. Its own command:
 * `cancelLongRunningTool` is the agent's batch, and neither stops the other.
 */
export const cancelTimerRecord = (): Promise<void> =>
  invoke("cancel_timer_record");

/** Ask the running tool to stop at its next checkpoint. */
export const cancelLongRunningTool = (): Promise<void> =>
  invoke("cancel_long_running_tool");

export const onMarkerChanged = (cb: () => void): Promise<UnlistenFn> =>
  listen("marker-changed", () => cb());

// -----------------------------------------------------------------------------
// Tracks
// -----------------------------------------------------------------------------

export const listTracks = (): Promise<TrackSummary[]> =>
  invoke<TrackSummary[]>("list_tracks");

/**
 * The outline of track `track`'s lane, `perSec` buckets a second over
 * `startSec..endSec`, read from the file the lane draws by the backend
 * (#1207). A reply holds at most 200,000 buckets a channel (#1245).
 */
export const getLanePeaks = (
  track: number,
  perSec: number,
  startSec: number,
  endSec: number,
): Promise<LaneWindow> =>
  invoke<LaneWindow>("get_lane_peaks", { track, perSec, startSec, endSec });

/**
 * What a command fails with when the project has no history yet —
 * `CommandError::NoSession`'s `Display` (`crates/app-core/src/error.rs`), which is the
 * string the frontend receives. For `list_tracks` it is not a fault: a
 * new project simply has no tracks (#341).
 */
const NO_SESSION_MESSAGE = "No project is open. Open a project first.";

export function isNoSession(err: unknown): boolean {
  return String(err).includes(NO_SESSION_MESSAGE);
}

// Mixer controls. Each appends one undoable session node and resolves
// to the new head, so the caller refreshes with `listTracks` after.
// The backend validates ranges too — these are not the only guard.

/**
 * Sync-lock: whether an edit that shifts time on one track shifts them
 * all (#170 §3).
 *
 * Read separately from `listTracks` because it belongs to the session,
 * not to a track — the toggle has to show the right state the moment a
 * project opens rather than after the first edit.
 */
export const getSyncLock = (): Promise<boolean> =>
  invoke<boolean>("get_sync_lock");

/**
 * Track-head actions (#161). Each appends an ordinary session node and
 * returns the new head, so they undo like anything else — which is why
 * `removeTrack` does not need a confirmation down here.
 */

export const getProjectMeta = (): Promise<ProjectMeta> =>
  invoke<ProjectMeta>("get_project_meta");

/**
 * Each optional argument left out means "leave that one alone", which
 * is what `notes` has always meant here — renaming a project must not
 * clear the tags it exports with.
 */
export const setProjectMeta = (
  name: string,
  notes?: string,
  artist?: string,
  album?: string,
  year?: string,
): Promise<ProjectMeta> =>
  invoke<ProjectMeta>("set_project_meta", {
    name,
    notes: notes ?? null,
    artist: artist ?? null,
    album: album ?? null,
    year: year ?? null,
  });

export const getViewState = (): Promise<ViewState> =>
  invoke<ViewState>("get_view_state");

export const saveViewState = (view: ViewState): Promise<void> =>
  invoke<void>("save_view_state", { view });

/**
 * The path the user took through the history, as the project kept it
 * (#453): the heads left behind (`trail`, oldest first) and where undo
 * came from (`redo`, most recent last), ending at `head`. A project with
 * nothing saved answers `{ head: null, trail: [], redo: [] }`; so does
 * one whose file is corrupt, and the call does not fail because of it.
 * Entries naming nodes the project no longer has are already gone.
 * `lib/headTrail.ts` decides whether the path applies to the head the
 * project opened on.
 */
export const getHeadTrail = (): Promise<SavedTrail> =>
  invoke<SavedTrail>("get_head_trail");

/**
 * Keep the path with the project, replacing the last one saved. Bounded
 * to the last 500 steps each way. A path whose `head` is not a node of
 * the open project is ignored and answered as success. Called without
 * waiting, outside the session's line of edits: see `lib/trailWriter.ts`.
 */
export const saveHeadTrail = (trail: SavedTrail): Promise<void> =>
  invoke<void>("save_head_trail", { trail });

/** Most recent first; a folder that cannot be reached comes back flagged `missing` (#1205). */
export const listRecentProjects = (): Promise<RecentProject[]> =>
  invoke<RecentProject[]>("list_recent_projects");

/**
 * Make a new, empty project on the hosted server and return its id (as
 * `path`) and name (ADR 0013 §4, #1187). The browser build's picker calls
 * it; the desktop picks a folder instead and has no such command.
 */
export const createProject = (name: string): Promise<RecentProject> =>
  invoke<RecentProject>("create_project", { name });

export const forgetRecentProject = (path: string): Promise<RecentProject[]> =>
  invoke<RecentProject[]>("forget_recent_project", { path });

// -----------------------------------------------------------------------------
// DAG ops (M24): set head + rename node
// -----------------------------------------------------------------------------

// -----------------------------------------------------------------------------
// Capabilities
// -----------------------------------------------------------------------------

export const listCapabilities = (): Promise<Capabilities> =>
  invoke<Capabilities>("list_capabilities");

// -----------------------------------------------------------------------------
// Batch import (Task 7)
// -----------------------------------------------------------------------------

// -----------------------------------------------------------------------------
// Templates (Task 8)
// -----------------------------------------------------------------------------

export const listTemplates = (): Promise<TemplateInfo[]> =>
  invoke<TemplateInfo[]>("list_templates");

// -----------------------------------------------------------------------------
// Microphone recording (Task 5)
// -----------------------------------------------------------------------------

export interface RecordingResult {
  path: string;
  sample_rate: number;
  channels: number;
  /** Seconds of the take that could not be written in time (#1203); 0 in a good take. */
  lost_sec: number;
  /** Seconds the system dropped before the take saw them (#1422; macOS); 0 in a good take. */
  dropped_sec: number;
  /** Dropouts the system reported and recovered from; 0 in a good take. */
  dropouts: number;
  /** Seconds into the take of the first dropped stretch or dropout; null in a good take. */
  trouble_at_sec: number | null;
  /** The input device reported an error during the take (unplugged, switched, broken). */
  device_error: boolean;
  /** The take reached the longest a WAV file holds; the rest was not recorded. */
  too_long: boolean;
}

export const startRecording = (): Promise<string> =>
  invoke<string>("start_recording");

/**
 * Stop the take and write it into the open project (#1201). The backend
 * chooses where; `path` is absolute, ready for `batchLoad`.
 */
export const stopRecording = (): Promise<RecordingResult> =>
  invoke<RecordingResult>("stop_recording");

/**
 * The takes a crash cut off in the open project, oldest first (#1240).
 * Empty with no project open.
 */
export const interruptedTakes = (): Promise<InterruptedTake[]> =>
  invoke<InterruptedTake[]>("interrupted_takes");

/**
 * What the person chose for an interrupted take: `"add"` puts it in place in
 * the project and answers its `path`, ready for `batchLoad`; `"discard"`
 * deletes it.
 */
export function resolveInterruptedTake(file: string, action: "add"): Promise<{ path: string }>;
export function resolveInterruptedTake(file: string, action: "discard"): Promise<{ discarded: true }>;
export function resolveInterruptedTake(
  file: string,
  action: "add" | "discard",
): Promise<{ path: string } | { discarded: true }> {
  return invoke("resolve_interrupted_take", { file, action });
}

// -----------------------------------------------------------------------------
// Recording latency (#203)
// -----------------------------------------------------------------------------

/** The default speakers and microphone, by name and rate. */
export interface RecordingDevices {
  /** The audio system (ALSA, CoreAudio, WASAPI, …). */
  host: string;
  output: string;
  input: string;
  out_sr: number;
  in_sr: number;
}

/** The delay kept for a pair of devices. */
export interface StoredLatency {
  latency_ms: number;
  /** How far apart the measurements were; absent for a typed value. */
  spread_ms?: number;
  /** Seconds since the Unix epoch. */
  measured_at: number;
  source: "measured" | "manual";
}

export interface RecordingLatency {
  /** `null` when the machine has no speakers or no microphone. */
  devices: RecordingDevices | null;
  /** Why `devices` is null. */
  problem: string | null;
  /** `null` until it has been measured for these devices. */
  latency: StoredLatency | null;
}

export type CalibrationResult =
  | { cancelled: true }
  | {
      cancelled: false;
      devices: RecordingDevices;
      latency: StoredLatency;
      sweeps_heard: number;
      runs: number;
    };

/**
 * The latency kept for the current default speakers and microphone. Plays
 * and records nothing.
 */
export const getRecordingLatency = (): Promise<RecordingLatency> =>
  invoke<RecordingLatency>("get_recording_latency");

/**
 * Measure the round trip of the default speakers and microphone with test
 * sweeps, and keep it for that pair (#203). Takes about fifteen seconds and
 * makes noise. Rejects, with a reason to act on, when the sweeps are not
 * all heard or do not agree to within a millisecond, or when the default
 * devices cannot be named; resolves `{ cancelled: true }` when
 * `cancelRecordingLatency` stopped it. Progress
 * (`kind: "calibrate_latency"`, `run`, `runs`) arrives on `onToolProgress`.
 */
export const calibrateRecordingLatency = (): Promise<CalibrationResult> =>
  invoke<CalibrationResult>("calibrate_recording_latency");

/**
 * Stop the running latency measurement at its next checkpoint. Its own
 * command: `cancelLongRunningTool` is the agent's batch and the timer's
 * Cancel, and neither stops the other. Resolves at once, also when nothing
 * is running; the measurement's own promise settles when it has stopped.
 */
export const cancelRecordingLatency = (): Promise<void> =>
  invoke("cancel_recording_latency");

/** What `setRecordingLatency` answers: the pair and what is kept for it. */
export interface SetLatencyResult {
  devices: RecordingDevices;
  latency: StoredLatency;
}

/**
 * Keep a delay the person typed, in milliseconds, for the current default
 * speakers and microphone (#203). It counts exactly as a measured one for
 * `punchRecord`; the newest write for a pair wins. Rejects, with the text to
 * show, for a value outside 0 to 2000 or when the default devices cannot be
 * named.
 */
export const setRecordingLatency = (latencyMs: number): Promise<SetLatencyResult> =>
  invoke<SetLatencyResult>("set_recording_latency", { latencyMs });

/** What `punchRecord` resolves to. */
export type PunchResult =
  | { cancelled: true }
  | {
      cancelled: false;
      /** The new session head (the punch's node). */
      head: string;
      /** The delay the take was placed with. */
      latency_ms: number;
      latency_source: "measured" | "manual";
      track: number;
      start_sec: number;
      end_sec: number;
    };

/**
 * Replace `[startSec, endSec)` of `track` with a take recorded while the
 * rest of the mix plays through the speakers (#203): the track is muted
 * inside the region and heard in the lead-in (`prerollSec`, default 2) and
 * the tail (`postrollSec`, default 1). The take is placed with the latency
 * kept for the current devices. Rejects, with the text to show, when none is
 * kept (measured or typed), when something else is recording or being
 * measured, when the take lost frames, or when the project changed under it;
 * resolves `{ cancelled: true }` and makes no node when `cancelPunchRecord`
 * stopped it. Progress (`kind: "punch_record"`) arrives on `onToolProgress`.
 *
 * It changes the session, so the caller adopts `head` as an edit.
 */
export const punchRecord = (
  track: number,
  startSec: number,
  endSec: number,
  prerollSec?: number,
  postrollSec?: number,
): Promise<PunchResult> =>
  invoke<PunchResult>("punch_record", {
    track,
    startSec,
    endSec,
    prerollSec,
    postrollSec,
  });

/**
 * Stop the running punch-in at its next checkpoint; its take is thrown away.
 * Its own command: `cancelLongRunningTool` is the agent's batch's Cancel,
 * and neither stops the other. Resolves at once, also when
 * nothing is running; `punchRecord`'s own promise settles when it has stopped.
 */
export const cancelPunchRecord = (): Promise<void> => invoke("cancel_punch_record");

// -----------------------------------------------------------------------------
// Bundled skills install (Task 2)
// -----------------------------------------------------------------------------

/** Keep the skill .md files that ship with the app current in
 *  ~/.edytlab/skills/: copy in one that is missing, and replace one that is
 *  still the text the app installed with the newer bundled text.  A skill the
 *  user has edited is left alone (the new text goes beside it as
 *  <name>.bundled.md) and one the user deleted is not brought back, so user
 *  customisations are never overwritten.  Returns the number of files
 *  written, or 0 if nothing was due or if running in dev mode without the
 *  bundled-skills resource dir.  Always safe to call; non-fatal. */
export async function installBundledSkills(): Promise<number> {
  return invoke<number>("install_bundled_skills");
}

// -----------------------------------------------------------------------------
// Plugin install (Task 4)
// -----------------------------------------------------------------------------

export interface PluginInstallResult {
  name: string;
  version: string;
  skills_installed: number;
  agents_installed: number;
  /** Alias of `mcp_registered`, kept for older callers. */
  mcp_keys: string[];
  /**
   * Server ids written into `~/.edytlab/mcp.json`. Always registered
   * **disabled**: a server config is a command line, and enabled servers
   * are spawned at launch, so installing a plugin must never amount to
   * running what it names. The user enables each one deliberately, with
   * the command visible in Settings → MCP.
   */
  mcp_registered: string[];
  /** Ids skipped because the user already has a server by that name. */
  mcp_skipped: string[];
  summary: string;
}

/** Install a plugin from a GitHub repo or a local directory.
 *
 *  @param source  Either `"github:org/repo"` (downloads the main-branch zip
 *                 from GitHub) or `"local:/abs/path/to/plugin-dir"`.
 *  @returns       A summary object with the plugin name/version and counts of
 *                 skills and agent profiles installed, plus any MCP server keys
 *                 declared in the manifest. */
export async function installPlugin(source: string): Promise<PluginInstallResult> {
  return invoke<PluginInstallResult>("install_plugin", { source });
}
