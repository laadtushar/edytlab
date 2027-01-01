// Generated from the Rust command types by
// crates/app-core/tests/ts_bindings.rs. Do not edit by hand: run
// `UPDATE_TS_BINDINGS=1 cargo test -p app-core --test ts_bindings`.

export type TranscriptWord = { text: string, start_sec: number, end_sec: number, confidence: number, };

export type TranscriptSource = { "kind": "track", track: number, } | { "kind": "file" } | { "kind": "gone" } | { "kind": "unknown" };

export type Transcript = { words: Array<TranscriptWord>, source: TranscriptSource, };

export type ProjectMeta = { name: string, created_at?: string | null, last_opened_at?: string | null, notes?: string, artist?: string, album?: string, year?: string, };

export type ProjectInfo = { path: string, head: string | null, };

export type ViewState = { head?: string | null, zoom_px_per_sec?: number | null, selection?: [number, number] | null, playhead_sec?: number | null, };

export type RecentProject = { path: string, name: string, last_opened_at?: string | null, missing?: boolean, };

export type CopyReport = { files: number, bytes: number, skipped_cache_files: number, };

export type TemplateInfo = { name: string, description: string, };

export type BatchLoadFailure = { path: string, error: string, };

export type BatchLoadResult = { tracks_loaded: number, last_node_id: string | null, failures: Array<BatchLoadFailure>, warnings: Array<string>, };

export type EnvelopePoint = { time_sec: number, gain_db: number, };

export type ClipSummary = { start_sec: number, length_sec: number, source_path: string, volume_envelope: Array<EnvelopePoint>, };

export type TrackSummary = { id: string, name: string, muted: boolean, gain_db: number, pan: number, soloed: boolean, audio_path: string | null, clips: Array<ClipSummary>, };

export type LaneWindow = { duration_sec: number, total_buckets: number, start_bucket: number, peaks: Array<Array<number>>, };

export type GraphNode = { id: string, parent: string | null, label: string | null, tool: string | null, created_at: string, };

export type GraphSummary = { nodes: Array<GraphNode>, head: string | null, };

export type RenderWarningScope = { "type": "track", index: number, name: string, } | { "type": "bus", name: string, } | { "type": "master" };

export type RenderWarningReason = "not_yet_streamable" | "unknown";

export type RenderWarning = { scope: RenderWarningScope, effect_index: number, kind: string, reason: RenderWarningReason, };

export type ModelInfo = { id: string, display_name: string, context_length: number | null, provider_hint: string | null, reasoning_levels: Array<string>, };

export type ModelCatalogue = { models: Array<ModelInfo>, source: "live" | "fallback", notice: string | null, };

export type ProbeReport = { model: string, toolsOk: boolean, detail: string | null, modelUnavailable: boolean, };

export type SpectrumPoint = { hz: number, db: number, };

export type SetupModel = "speech" | "speaker" | "stem";

export type SetupProblem = "model_not_downloaded" | "runtime_unavailable" | "model_damaged" | "model_path_invalid";

export type ToolView = { "type": "spectrum", points: Array<SpectrumPoint>, summary: string | null, } | { "type": "audition", path: string, kind: string, track?: number | null, target?: string | null, start_sec: number, end_sec: number, summary: string | null, } | { "type": "model_setup", model: SetupModel, problem: SetupProblem, };

export type SkillSummary = { name: string, description: string, trigger: string, enabled: boolean, unreadable?: string, };

export type SkillContent = { name: string, description: string, trigger: "always" | "keywords" | "regex", keywords: Array<string>, pattern: string, enabled: boolean, body: string, };

export type CapabilityDescriptor = { id: string, name: string, description: string, category: string, };

export type Capabilities = { tools: Array<CapabilityDescriptor>, skills: Array<CapabilityDescriptor>, agents: Array<CapabilityDescriptor>, mcp_servers: Array<CapabilityDescriptor>, };

export type AgentProfileModel = { provider: string, id: string, };

export type AgentProfileSummary = { name: string, description: string, model: AgentProfileModel | null, tool_count: number | null, };

export type AgentProfileContent = { name: string, description: string, model: AgentProfileModel | null, tools: Array<string> | null, body: string, };

export type McpServerStatus = "stopped" | "running" | "error";

export type McpServerEntry = { id: string, transport: "stdio" | "sse", command: string, args: Array<string>, env: { [key in string]: string }, url: string, headers: { [key in string]: string }, enabled: boolean, };

export type McpServerListEntry = { id: string, transport: "stdio" | "sse", enabled: boolean, status: McpServerStatus, tools_count: number, last_error: string | null, };

export type CrashReportsStatus = { enabled: boolean, available: boolean, };

export type WebviewErrorReport = { kind: "error" | "unhandledrejection", name: string, message: string, stack: string | null, };
