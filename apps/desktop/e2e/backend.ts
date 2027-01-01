/**
 * What the Rust backend answers, for the states a test starts from.
 *
 * Each answer is taken from the command's own source rather than from
 * what looks plausible. A default that the real backend never returns
 * makes a test pass against an app that does not exist; each comment
 * says where the answer comes from. Two did not, in the first draft of
 * this file, and a review caught both: `get_transcript` was made to
 * fail with `NoSession`, which it never does, and a track carried an
 * `audio_path` with no clips, a shape `list_tracks` never produces.
 *
 * Where the real answer comes from files the release bundles —
 * templates, skills — it is computed from those same files, so adding a
 * template changes the answer here too.
 *
 * Shapes follow `src/lib/tauri-bridge.ts`, which is the frontend's own
 * statement of what each command returns.
 */

import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import type { RenderWarning, TrackSummary } from "../src/lib/tauri-bridge";

import { fixturePath, fixtureSeconds } from "./audio-fixtures";
import { MEDIA_ROUTE } from "./routes";

/**
 * One command's answer: its result, the string it fails with, or — for
 * testing an ordering — a result the test releases when it chooses (see
 * `App.release`).
 */
export type SimpleAnswer = { ok: unknown } | { reject: string } | { deferred: string };

/**
 * A simple answer, or, for a command whose answer depends on what it is
 * asked about, one simple answer for each value of one of its arguments
 * (see {@link byArg}). A value the test did not list is a call it did not
 * anticipate, and is reported as one.
 */
export type Answer = SimpleAnswer | { byArg: string; answers: Record<string, SimpleAnswer> };

export type Backend = Record<string, Answer>;

export const ok = (value: unknown): SimpleAnswer => ({ ok: value });
export const reject = (message: string): SimpleAnswer => ({ reject: message });
export const deferred = (name: string): SimpleAnswer => ({ deferred: name });
export const byArg = (arg: string, answers: Record<string, SimpleAnswer>): Answer => ({
  byArg: arg,
  answers,
});

/**
 * `CommandError::NoSession`'s `Display`, from `crates/app-core/src/error.rs`. Every
 * command's `CmdResult<T>` is `Result<T, String>`, so the frontend
 * receives exactly this string.
 */
export const NO_SESSION = "No project is open. Open a project first.";

/**
 * `get_transcript` with no transcript: `TranscriptOut::none()` in
 * `commands/transcript.rs`. No words, and a source that allows no cut (#384).
 */
export const NO_TRANSCRIPT = { words: [], source: { kind: "unknown" } };

/** `src-tauri/resources`, which `tauri.conf.json` bundles. */
const RESOURCES = join(
  dirname(fileURLToPath(import.meta.url)),
  "../src-tauri/resources",
);

/**
 * `list_templates`: every `resources/templates/*.json`, reduced to its
 * `name` and `description`. The real order is `read_dir`'s, which no
 * platform promises, so this sorts by file name to stay deterministic.
 */
function bundledTemplates(): { name: string; description: string }[] {
  const dir = join(RESOURCES, "templates");
  return readdirSync(dir)
    .filter((f) => f.endsWith(".json"))
    .sort()
    .map((f) => {
      const t = JSON.parse(readFileSync(join(dir, f), "utf8"));
      return { name: t.name ?? "", description: t.description ?? "" };
    });
}

/**
 * `install_bundled_skills` on a first launch: it copies every bundled
 * `.md` into `~/.edytlab/skills` and returns how many.
 */
function bundledSkillCount(): number {
  return readdirSync(join(RESOURCES, "skills")).filter((f) => f.endsWith(".md")).length;
}

/** Bytes of the speech model as pinned in `crates/ml-pipeline/models.json`. */
export const SPEECH_MODEL_BYTES = 138_644_904;

/**
 * `MlModelStatusDto` (`commands/ml.rs`) for `whisper-base`: a flat object
 * tagged by `state`, with `bytes` on disk and the pinned `size`. Override
 * the fields a state carries (`received` and `total`, or `reason`).
 */
export function speechModelStatus(
  fields:
    | { state: "not_downloaded"; bytes?: number }
    | { state: "downloading"; received: number }
    | { state: "ready" }
    | { state: "failed"; reason: string; bytes?: number },
): Record<string, unknown> {
  const base = { model: "whisper-base", size: SPEECH_MODEL_BYTES };
  switch (fields.state) {
    case "not_downloaded":
      return { ...base, state: fields.state, bytes: fields.bytes ?? 0 };
    case "downloading":
      return {
        ...base,
        state: fields.state,
        received: fields.received,
        total: SPEECH_MODEL_BYTES,
        bytes: fields.received,
      };
    case "ready":
      return { ...base, state: fields.state, bytes: SPEECH_MODEL_BYTES };
    case "failed":
      return { ...base, state: fields.state, reason: fields.reason, bytes: fields.bytes ?? 0 };
  }
}

/** Bytes of the speaker model: both files of `speaker-diarization` as pinned. */
export const SPEAKER_MODEL_BYTES = 32_517_217;

/**
 * `MlModelStatusDto` (`commands/ml.rs`) for `speaker-diarization` (#168): the
 * same flat object as {@link speechModelStatus}, for the model whose two
 * files add up to 5,986,908 + 26,530,309 bytes in `models.json`.
 */
export function speakerModelStatus(
  fields:
    | { state: "not_downloaded"; bytes?: number }
    | { state: "downloading"; received: number }
    | { state: "ready" }
    | { state: "failed"; reason: string; bytes?: number },
): Record<string, unknown> {
  return {
    ...speechModelStatus(fields as Parameters<typeof speechModelStatus>[0]),
    model: "speaker-diarization",
    size: SPEAKER_MODEL_BYTES,
    ...(fields.state === "downloading" ? { total: SPEAKER_MODEL_BYTES } : {}),
    ...(fields.state === "ready" ? { bytes: SPEAKER_MODEL_BYTES } : {}),
  };
}

/**
 * The speaker model buttons' commands: the answers of
 * {@link speechModelCommands} for `speaker-diarization`.
 */
export function speakerModelCommands({ received = 0 }: { received?: number } = {}): Backend {
  return {
    download_ml_model: ok(speakerModelStatus({ state: "downloading", received: 0 })),
    cancel_ml_model_download: ok(speakerModelStatus({ state: "downloading", received })),
    remove_ml_model: ok(speakerModelStatus({ state: "not_downloaded" })),
  };
}

/** Bytes of the stem model: both files of `htdemucs` as pinned. */
export const STEM_MODEL_BYTES = 170_747_491;

/**
 * `MlModelStatusDto` (`commands/ml.rs`) for `htdemucs` (#385): the same flat
 * object as {@link speechModelStatus}, for the model whose two files add up to
 * 2,385,507 + 168,361,984 bytes in `models.json`.
 */
export function stemModelStatus(
  fields:
    | { state: "not_downloaded"; bytes?: number }
    | { state: "downloading"; received: number }
    | { state: "ready" }
    | { state: "failed"; reason: string; bytes?: number },
): Record<string, unknown> {
  return {
    ...speechModelStatus(fields as Parameters<typeof speechModelStatus>[0]),
    model: "htdemucs",
    size: STEM_MODEL_BYTES,
    ...(fields.state === "downloading" ? { total: STEM_MODEL_BYTES } : {}),
    ...(fields.state === "ready" ? { bytes: STEM_MODEL_BYTES } : {}),
  };
}

/**
 * The stem model buttons' commands: the answers of
 * {@link speechModelCommands} for `htdemucs`.
 */
export function stemModelCommands({ received = 0 }: { received?: number } = {}): Backend {
  return {
    download_ml_model: ok(stemModelStatus({ state: "downloading", received: 0 })),
    cancel_ml_model_download: ok(stemModelStatus({ state: "downloading", received })),
    remove_ml_model: ok(stemModelStatus({ state: "not_downloaded" })),
  };
}

/**
 * `ml_model_status` for every row, one answer for each model id, since the
 * command takes the model as its argument. A spec that starts a row from a
 * state passes it here.
 */
export function modelStatuses({
  speech = speechModelStatus({ state: "not_downloaded" }),
  speaker = speakerModelStatus({ state: "not_downloaded" }),
  stem = stemModelStatus({ state: "not_downloaded" }),
}: {
  speech?: Record<string, unknown>;
  speaker?: Record<string, unknown>;
  stem?: Record<string, unknown>;
} = {}): Backend {
  return {
    ml_model_status: byArg("model", {
      "whisper-base": ok(speech),
      "speaker-diarization": ok(speaker),
      htdemucs: ok(stem),
    }),
  };
}

/**
 * The speech model buttons' commands, for the spec that presses them.
 * Each answers what the command answers when it is called on a model in
 * the state before it: `download_ml_model` on one that is not downloaded
 * starts it and answers `downloading` at 0 (`ModelDownloads::start_download`);
 * `cancel_ml_model_download` answers the state at the time of the call
 * (`ModelDownloads::cancel` sets the flag and returns the status, which for
 * a running download is its slot's current `received`: the end arrives as an
 * event), so a spec that cancels a download passes the bytes it had
 * received; and `remove_ml_model` on a model that is not running answers
 * `not_downloaded` with 0 bytes.
 */
export function speechModelCommands({ received = 0 }: { received?: number } = {}): Backend {
  return {
    download_ml_model: ok(speechModelStatus({ state: "downloading", received: 0 })),
    cancel_ml_model_download: ok(speechModelStatus({ state: "downloading", received })),
    remove_ml_model: ok(speechModelStatus({ state: "not_downloaded" })),
  };
}

/**
 * `ChatGptStatusDto` (`chatgpt.rs`) for a person who never signed in:
 * `status_dto` of a `SessionState::SignedOut` session that is not signing in.
 * `email` is left out of a signed-out status, there is no `reason` and no
 * token to be stored, and no message is kept.
 */
export const CHATGPT_SIGNED_OUT = {
  state: "signed_out",
  email: null,
  reason: null,
  tokenStorage: null,
  pendingMessage: false,
} as const;

/**
 * The same, signed in: `SessionState::SignedIn` with the token in the system
 * keychain (`token_storage_dto` of `TokenStorage::Stored` where
 * `ai::keychain::persistence()` is `Durable`).
 */
export const CHATGPT_SIGNED_IN = {
  state: "signed_in",
  email: "person@example.com",
  reason: null,
  tokenStorage: { kind: "keychain", persistent: true, reason: null },
  pendingMessage: false,
} as const;

/**
 * The ChatGPT sign-in commands (#474), for a spec that presses them. Each is
 * a `CmdResult` of the DTO in `chatgpt.rs`:
 *
 * - `chatgpt_status`: `ChatGptHandle::status`, the status now.
 * - `chatgpt_sign_in`: resolves when the sign-in is over, with the status at
 *   the end of it (a cancel resolves with the status as it then stands).
 * - `chatgpt_cancel_sign_in`: `Ok(())`, which serialises as `null`.
 * - `chatgpt_sign_out`: a `ChatGptEndDto` of a sign-out. No token was left to
 *   revoke, so `revocation` is `nothing_to_revoke`; the token is removed, and
 *   with nothing loose there is no `notice`. `registrationForgotten` is
 *   skipped for a sign-out.
 * - `chatgpt_forget_registration`: the same for a start over, which adds
 *   `registrationForgotten` and always has a `notice`: the old entry may
 *   remain in ChatGPT's settings.
 * - `chatgpt_take_pending_message`: `None` while no message is kept.
 *
 * Status changes arrive on the `chatgpt://status` event, which a spec fires
 * itself.
 */
export function chatgptCommands(
  status: Record<string, unknown> = CHATGPT_SIGNED_OUT,
): Backend {
  return {
    chatgpt_status: ok(status),
    chatgpt_sign_in: ok(CHATGPT_SIGNED_IN),
    chatgpt_cancel_sign_in: ok(null),
    chatgpt_sign_out: ok({
      status: CHATGPT_SIGNED_OUT,
      revocation: "nothing_to_revoke",
      tokenRemoved: true,
      notice: null,
    }),
    chatgpt_forget_registration: ok({
      status: CHATGPT_SIGNED_OUT,
      revocation: "nothing_to_revoke",
      tokenRemoved: true,
      registrationForgotten: true,
      notice:
        "edytlab has forgotten its registration, and the next sign-in registers it again. The old entry may still be listed in ChatGPT settings, under Security and login, Sign in with ChatGPT; you can disconnect it there.",
    }),
    chatgpt_take_pending_message: ok(null),
    // `open_chatgpt_usage`: `Ok(())`, which serialises as `null`. It takes no
    // argument, so a spec that presses Manage usage checks the call was made
    // with none.
    open_chatgpt_usage: ok(null),
  };
}

/**
 * `list_models_for("chatgpt")` for a signed-in account: `ModelCatalogueDto`
 * of `ChatGptHandle::list_models` (`commands/settings.rs`), the account's own list as
 * `/v1/models` answered it, with each model's `reasoning_levels` (always
 * serialised). `source` is "live" and there is no notice.
 */
export function chatgptModelList(): Record<string, unknown> {
  return {
    models: [
      {
        id: "gpt-6.1-sol",
        display_name: "GPT-6.1 Sol",
        context_length: 400_000,
        provider_hint: null,
        reasoning_levels: ["low", "medium", "high"],
      },
      {
        id: "gpt-6-luna",
        display_name: "GPT-6 Luna",
        context_length: 400_000,
        provider_hint: null,
        reasoning_levels: [],
      },
    ],
    source: "live",
    notice: null,
  };
}

/**
 * The devices `get_recording_latency` names, as `devices_json`
 * (`commands/recording.rs`) writes them: the default output and input by name and
 * rate, nothing else. These are what a Linux desktop on PulseAudio shows
 * through ALSA's `default`: cpal calls both `default`, and
 * `recorder::identify` adds the sink and source the sound server says they
 * are (`pactl get-default-sink`), so that a headset is not filed as the
 * speakers.
 */
export const RECORDING_DEVICES = {
  host: "ALSA",
  output: "default (alsa_output.pci-0000_00_1f.3.analog-stereo)",
  input: "default (alsa_input.pci-0000_00_1f.3.analog-stereo)",
  out_sr: 48_000,
  in_sr: 48_000,
};

/**
 * `get_recording_latency` (`recording_latency_status`) on a machine with
 * devices where nothing was measured: `latency` is `null` until a
 * calibration stores one. The Audio tab asks for it when it opens; the
 * calibration button's own answer is {@link recordingLatencyCommands}.
 */
export function recordingLatencyStatus(
  latency: Record<string, unknown> | null = null,
): Record<string, unknown> {
  return { devices: RECORDING_DEVICES, problem: null, latency };
}

/**
 * `calibrate_recording_latency` for the spec that presses Measure: a
 * measurement that was heard and agreed (`CalibrationResult`, camelCase
 * nowhere: the fields are snake_case as `serde_json::json!` writes them),
 * or the refusal `CalibrationError::NotHeard` words when the speakers were
 * not heard.
 */
export function recordingLatencyCommands(
  outcome: "measured" | "not_heard" = "measured",
): Backend {
  return {
    ...manualLatencyCommands(),
    // `cancel_recording_latency` is `Ok(())`: it sets the measurement's own
    // flag, answers at once, and does the same when nothing is running.
    cancel_recording_latency: ok(null),
    // `Ok(())` too: the timer's own flag.
    cancel_timer_record: ok(null),
    calibrate_recording_latency:
      outcome === "measured"
        ? ok({
            cancelled: false,
            devices: RECORDING_DEVICES,
            latency: {
              latency_ms: 75.3,
              spread_ms: 0.1,
              measured_at: 1_800_000_000,
              source: "measured",
            },
            sweeps_heard: 15,
            runs: 3,
          })
        : reject(
            "heard 2 of 5 test sweeps. Turn the speakers up, or hold the headphones against the microphone, and try again in a quiet room",
          ),
  };
}

/**
 * `set_recording_latency` (`set_recording_latency_with`, `commands/recording.rs`) for
 * the spec that types a delay: the pair it was kept for and the entry it
 * stored, `Stored { latency_ms, measured_at, source: "manual" }` with no
 * `spread_ms` (it is skipped when absent), whatever number was typed. The
 * backend refuses a value outside 0 to 2000 ms with
 * `StoreError::ManualOutOfRange`'s text; the window checks first, so a spec
 * that reaches the backend with one overrides this with `reject(..)`.
 */
export function manualLatencyCommands(latencyMs = 62.5): Backend {
  return {
    set_recording_latency: ok({
      devices: RECORDING_DEVICES,
      latency: { latency_ms: latencyMs, measured_at: 1_800_000_100, source: "manual" },
    }),
  };
}

/**
 * The text `PunchError::NotCalibrated` gives (`recorder/src/punch.rs`):
 * what `punch_record` rejects with when no latency is kept for the devices.
 */
export const NOT_CALIBRATED_TEXT =
  "No recording latency is kept for these speakers and this microphone, so a take would land late by the delay between them. Open Settings, then Audio, and either press Measure or type the delay in milliseconds, then punch in again.";

/**
 * `punch_record` and its Cancel (`commands/recording.rs`, `punch::run`).
 *
 * A punch that went in answers `{ cancelled: false, head, latency_ms,
 * latency_source, start_sec, end_sec, track }`, `head` being the new node
 * (`run_track_tool`'s answer). One that was cancelled answers
 * `{ cancelled: true }` and makes no node. `cancel_punch_record` is
 * `CmdResult<()>`, so `null`, whether or not a punch is running.
 *
 * `held` makes the punch wait until the spec releases it (`app.release`
 * with `"punch"`), for a spec that looks at the strip while the take is
 * running.
 */
export function punchCommands(
  outcome?: { head: string; latencyMs?: number } | "refused" | "held",
): Backend {
  const went = outcome ?? { head: nodeId(2) };
  const punch =
    went === "refused"
      ? reject(NOT_CALIBRATED_TEXT)
      : went === "held"
        ? deferred("punch")
        : ok({
            cancelled: false,
            head: went.head,
            latency_ms: went.latencyMs ?? 75.3,
            latency_source: "measured",
            start_sec: 0.3,
            end_sec: 0.6,
            track: 0,
          });
  return { punch_record: punch, cancel_punch_record: ok(null) };
}

/**
 * What Settings asks for when it opens, for a user who has never
 * changed a provider setting.
 */
function providerCommands(): Backend {
  return {
    // `active_provider_answer(state.keychain_read_error(), ..)`: with a
    // clean startup, `Workspace::new` starts on `ai::ANTHROPIC_ID`. After a
    // startup the keychain refused it rejects with the reason instead.
    get_active_provider: ok("anthropic"),
    // `active_model_answer(models_unread_reason(..), model_for(..))`: with
    // a clean startup and nothing chosen yet, the empty string. After a
    // startup the keychain refused it rejects with the reason instead.
    get_active_model: ok(""),
    // `stored_setting_unless_refused(.., try_load_base_url(..))`: no
    // override stored, so `None`. A keychain that cannot be read rejects
    // with the reason instead, and so does one that refused at launch,
    // without being asked.
    get_base_url_for: ok(null),
    // `ANTHROPIC_DEFAULT_BASE_URL` in `crates/ai/src/provider.rs`.
    default_base_url_for: ok("https://api.anthropic.com"),
    // `stored_setting_unless_refused(.., try_load_effort(..))` mapped
    // through `e.as_str()`: no slot stored, so `None` (the model's own
    // default). An unreadable keychain rejects with the reason, and so
    // does one that refused at launch, without being asked.
    get_effort_for: ok(null),
    // `ml_runtime_status_dto(ml_pipeline::runtime::info())`, which the
    // panel's Account tab asks for (the first-run card does not). The
    // answer here is a build without the ONNX Runtime library (one from
    // source, or a release up to v0.6.1; the installers after it carry
    // it, #383) and no `ORT_DYLIB_PATH`, so `runtime::info` is
    // `Error::MissingRuntime { searched }`, which the DTO maps to
    // `state: "missing"` with the places `candidate_paths()` listed, as
    // strings: here a deb install's resource directory and then its
    // executable's.
    ml_runtime_status: ok({
      state: "missing",
      searched: ["/usr/lib/edytlab/libonnxruntime.so", "/usr/bin/libonnxruntime.so"],
    }),
    // `media_server_url` (`commands/media.rs`): the loopback media server's
    // `http://127.0.0.1:<port>/<token>`, started on the first call. The
    // harness's stand-in is a path on its own origin that the fixture server
    // answers the same way (`e2e/vite.config.ts`).
    media_server_url: ok(MEDIA_ROUTE),
    // `third_party_notices` (`commands/diagnostics.rs`): the text of
    // `licenses/THIRD_PARTY_NOTICES.txt` from the resource directory, asked
    // for only when Show is pressed in the "Open source licences" row. The
    // stand-in is long enough to scroll in the panel and carries the same
    // headings the generated file does.
    third_party_notices: ok(
      [
        "THIRD-PARTY NOTICES",
        "===================",
        "",
        "CREDITS",
        "=======",
        ...Array.from({ length: 120 }, (_, i) => `Licence text line ${i + 1}.`),
        "",
        "SOURCE AVAILABILITY (MPL-2.0)",
        "=============================",
        "",
        "  * symphonia 0.6.1",
      ].join("\n"),
    ),
    // `get_crash_reports` (`commands/diagnostics.rs`): `CrashReporter::status()`, read
    // from memory, which the panel's Account tab asks for (the first-run card
    // does not). A fresh install has the choice off, and a build with no
    // `EDYTLAB_SENTRY_DSN` (every build from source, CI's included) is not
    // `available` (#958).
    get_crash_reports: ok({ enabled: false, available: false }),
    // `recording_latency_status` for a machine with devices and nothing
    // measured, which the Audio tab asks for when it opens.
    get_recording_latency: ok(recordingLatencyStatus()),
    // `ml_model_status("whisper-base")` on a machine that never downloaded
    // it, which the panel's Account tab asks for (the first-run card does
    // not). `ModelDownloads::status`: no transfer is running, so the disk
    // decides; `ModelStore::on_disk` finds no file under
    // `<app data>/models/whisper-base`, so `complete` is false and `bytes`
    // 0, and the state is `NotDownloaded`. `size` is the sum of the three
    // pinned files in `crates/ml-pipeline/models.json`: 82,451,730 +
    // 53,712,708 + 2,480,466. Serialised through `MlModelStatusDto`
    // (`commands/ml.rs`): `state` is snake_case, the rest camelCase. The
    // buttons' commands (`download_ml_model`, `cancel_ml_model_download`,
    // `remove_ml_model`) are answered by `speechModelCommands` for the spec
    // that presses them; nothing here calls them.
    // The speaker model's row (#168) asks the same command for
    // `speaker-diarization`, whose two files total 32,517,217 bytes, and the
    // stem model's (#385) for `htdemucs`, 170,747,491 bytes, so the answer
    // depends on the model argument (`byArg`).
    ...modelStatuses(),
    // `list_models_at`'s Anthropic arm with no key saved, which is what a
    // fresh profile has: `anthropic_fallback_models()` in
    // `crates/ai/src/models.rs`, uncached, with the reason as the notice.
    // Serialised through `ModelCatalogueDto` (`commands/settings.rs`). After a
    // startup the keychain refused, `catalogue_inputs` rejects with the
    // refusal's note before any of that.
    list_models_for: ok({
      models: [
        {
          id: "claude-sonnet-5-6",
          display_name: "Claude Sonnet 5.6 (default)",
          context_length: 1_000_000,
          provider_hint: null,
          reasoning_levels: [],
        },
        {
          id: "claude-haiku-5-5",
          display_name: "Claude Haiku 5.5",
          context_length: 1_000_000,
          provider_hint: null,
          reasoning_levels: [],
        },
        {
          id: "claude-opus-5-6",
          display_name: "Claude Opus 5.6",
          context_length: 1_000_000,
          provider_hint: null,
          reasoning_levels: [],
        },
        {
          id: "claude-fable-5-2",
          display_name: "Claude Fable 5.2",
          context_length: 1_000_000,
          provider_hint: null,
          reasoning_levels: [],
        },
      ],
      source: "fallback",
      notice: "no API key saved",
    }),
  };
}

/**
 * The commands the app calls on every boot, found by booting it with
 * no answers at all and recording what it asked for.
 */
function bootCommands({ hasKey }: { hasKey: boolean }): Backend {
  return {
    ...providerCommands(),
    // `Workspace::plan_first` starts from `~/.edytlab/settings.json`, and a
    // fresh install has none: off (#569).
    get_plan_first: ok(false),
    // `report_webview_error` (`commands/diagnostics.rs`) answers `Ok(())` whatever it is
    // handed: the window forwards an uncaught error to it (#958), and with
    // crash reports off it drops it. Answered here so an error a test
    // provokes is not also an unanswered command.
    report_webview_error: ok(null),
    // `get_sync_lock` returns `Ok(false)` rather than failing when no
    // session is open, so the window can still draw.
    get_sync_lock: ok(false),
    // Without a key, the app opens Settings as onboarding — which is
    // what calls `providerCommands`. In the app it first waits for
    // startup's keychain reads (`Workspace::startup_reads_settled`), which
    // run off the setup thread; a test of that wait answers `deferred`.
    has_api_key: ok(hasKey),
    // `ai::keychain::persistence()`: `Durable` on macOS and Windows, and
    // on Linux whenever a Secret Service answers. A test of the
    // no-Secret-Service warning overrides this.
    get_keychain_persistence: ok({ persistent: true, reason: null }),
    install_bundled_skills: ok(bundledSkillCount()),
    // Read at every launch, to put the user back where they were.
    // `get_view_state` needs a project directory, not a head, and the
    // default project always has one; with no `view.json` it reads
    // `ViewState::default()`, which serialises as `{}`. A test that needs
    // a saved view overrides this.
    get_view_state: ok({}),
    // Read at every launch and every project open, beside the head
    // (#453). `get_head_trail` is `session::trail::read_trail` on the open
    // project's directory, which never fails: with no `trail.json` it is
    // `HeadTrail::default()`, serialised as a null head and two empty
    // lists. A test of a project that was closed with a path overrides it
    // with what the earlier run saved.
    get_head_trail: ok({ head: null, trail: [], redo: [] }),
    // `save_head_trail` is `CmdResult<()>`, so `null`, whether the trail
    // was written or dropped for not belonging to the open project. The
    // app calls it after every head move, with no wait; like
    // `get_view_state` it needs a project directory, not a head.
    save_head_trail: ok(null),
    list_recent_projects: ok([]),
    list_templates: ok(bundledTemplates()),
    // Asked at every launch and every project open (#1240).
    // `interrupted_takes` (`commands/recording.rs`) lists the open project's
    // `clipboard/.take-*.wav.part` files that hold audio and went unwritten
    // for ten seconds; a fresh project has no `clipboard/` folder, so `[]`.
    interrupted_takes: ok([]),
  };
}

/**
 * A project with no history yet.
 *
 * `lib.rs` opens a default project store at every launch, so a project
 * is always open — but `Store::open` on a fresh directory has no
 * `HEAD`. `list_tracks` and `list_markers` turn that into `NoSession`;
 * `get_transcript` answers no words (and a source that allows no cut),
 * because "not transcribed yet" is an ordinary state and not a fault.
 */
function emptyProject(): Backend {
  return {
    list_tracks: reject(NO_SESSION),
    list_markers: reject(NO_SESSION),
    get_transcript: ok(NO_TRANSCRIPT),
    // `get_session_head`: `store.head().ok_or(CommandError::NoSession)`.
    get_session_head: reject(NO_SESSION),
  };
}

/**
 * A Linux machine with no Secret Service running: the keychain answers
 * every read, but nothing saved to it survives a reboot.
 *
 * `get_keychain_persistence` is the state's store's `persistence().into()`,
 * which on the desktop (`OsKeychain`) is `ai::keychain::persistence()`, and
 * `probe` turns an unreachable service (the keyring's `PlatformFailure`)
 * into `SessionOnly { reason: e.to_string() }`, which `From` maps to
 * `persistent: false` with that reason. The reason is the text a real run
 * produced with `DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent`, the
 * way a box with no session bus answers (release-candidate run of
 * e2b4c30). It is not decoration: the warning Settings draws is that
 * sentence plus this reason, and its length is what decides how tall the
 * dialog is.
 */
export function sessionOnlyKeychain(): Backend {
  return {
    get_keychain_persistence: ok({
      persistent: false,
      reason:
        "Platform secure storage failure: DBus error: Failed to connect to socket /nonexistent: No such file or directory",
    }),
  };
}

/**
 * Where a save landed, as `save_provider_settings` answers: a
 * `KeychainPersistenceDto` (`agent_settings.rs`), which `landed(..)` builds
 * from the `Persistence` that `ai::keychain::save_*` return, one answer for
 * the whole save. `Durable` is
 * `{ persistent: true, reason: null }`, a save that fell back to the
 * kernel keyring `{ persistent: false, reason }`, with the reason of the
 * first write that did. A clear writes nothing and is always durable.
 */
export const DURABLE_SAVE = { persistent: true, reason: null } as const;

/**
 * What `saveProviderSettings` sends for `fields`: the command's arguments
 * with every field a save leaves alone as `null`, as the bridge sends them.
 */
export function providerSave(fields: {
  provider: string;
  key?: string;
  model?: string;
  baseUrl?: string;
  effort?: string;
}): Record<string, string | null> {
  return { key: null, model: null, baseUrl: null, effort: null, ...fields };
}

/**
 * What Settings' Save sends, answered as the backend does when the
 * keychain keeps what it is given: `save_provider_settings`, one call for
 * the key, the base URL, the reasoning level and the model, answers a
 * `CmdResult<KeychainPersistenceDto>` (see {@link DURABLE_SAVE}). Save sends
 * the base URL and the level once their reads have answered (the defaults
 * here do).
 */
export function savingSettings(): Backend {
  return {
    save_provider_settings: ok(DURABLE_SAVE),
  };
}

/**
 * The same save on a keychain that lost its Secret Service after launch:
 * a write falls back to the kernel keyring. The reason is the text
 * `write_to` gives (`e.to_string()` of the keyring's `PlatformFailure`), the
 * same a real run of {@link sessionOnlyKeychain}'s probe produced.
 */
export function savingSettingsSessionOnly(): Backend {
  const fellBack = {
    persistent: false,
    reason:
      "Platform secure storage failure: DBus error: Failed to connect to socket /nonexistent: No such file or directory",
  };
  return {
    save_provider_settings: ok(fellBack),
  };
}

/**
 * What the Settings panel's other tabs ask for when opened on a fresh
 * profile.
 *
 * - `get_project_meta`: `read_meta` of the default project, which has no
 *   `project.json`, so `ProjectMeta::from_dir` — the folder's name
 *   (`default-project`, `lib.rs`) and nothing else, since every other
 *   field is skipped when empty.
 * - `read_memory`: `MemoryStore::read`, `""` for a file never written.
 * - `list_skills`, `list_agent_profiles`, `list_mcp_servers`: no entries.
 *   A first launch installs the bundled skills, but the editor is a
 *   fixed `h-[28rem]` whatever its list holds, so the dialog is no
 *   different for it.
 * - `get_active_agent_profile`: `Workspace::active_agent_profile`, `None`
 *   until one is chosen.
 */
export function settingsTabs(): Backend {
  return {
    get_project_meta: ok({ name: "default-project" }),
    read_memory: ok(""),
    list_skills: ok([]),
    list_agent_profiles: ok([]),
    get_active_agent_profile: ok(null),
    list_mcp_servers: ok([]),
  };
}

/** The very first launch: no key, and nothing in the project yet. */
export function firstRun(): Backend {
  return { ...bootCommands({ hasKey: false }), ...emptyProject() };
}

/** A user who has set a key but not yet loaded anything. */
export function readyToLoad(): Backend {
  return { ...bootCommands({ hasKey: true }), ...emptyProject() };
}

/**
 * The session-reading commands once the project has a history, holding
 * these tracks.
 *
 * All of them move together. A backend that lists tracks while still
 * refusing markers with `NoSession` is not one the app can ever talk
 * to, and a test written against it proves nothing.
 */
/**
 * `get_lane_peaks`' answer for a WAV on disk (`tools::lane_peaks`, #1207):
 * the largest magnitude in each bucket for the first two channels, and the
 * length in seconds. 16-bit PCM and 32-bit float, which are all the
 * fixtures hold.
 *
 * Read at a fixed `PEAKS_PER_SEC` whatever the lane asks for: the answer
 * here is keyed by track alone, and a lane stretches whatever buckets it
 * gets across the duration, so the drawing covers the same seconds.
 */
const PEAKS_PER_SEC = 200;
export function lanePeaksOf(path: string): {
  duration_sec: number;
  total_buckets: number;
  start_bucket: number;
  peaks: number[][];
} {
  const b = readFileSync(path);
  let pos = 12;
  let channels = 1;
  let rate = 44_100;
  let bits = 16;
  let format = 1;
  let data: Buffer | null = null;
  while (pos + 8 <= b.length) {
    const id = b.toString("ascii", pos, pos + 4);
    const size = b.readUInt32LE(pos + 4);
    if (id === "fmt ") {
      format = b.readUInt16LE(pos + 8);
      channels = b.readUInt16LE(pos + 10);
      rate = b.readUInt32LE(pos + 12);
      bits = b.readUInt16LE(pos + 22);
    } else if (id === "data") {
      data = b.subarray(pos + 8, pos + 8 + size);
      break;
    }
    pos += 8 + size + (size % 2);
  }
  if (!data) throw new Error(`no data chunk in ${path}`);
  const bytes = bits / 8;
  const frames = Math.floor(data.length / (bytes * channels));
  const drawn = Math.min(Math.max(channels, 1), 2);
  const buckets = Math.ceil((frames * PEAKS_PER_SEC) / rate);
  const peaks = Array.from({ length: drawn }, () => new Array<number>(buckets).fill(0));
  for (let f = 0; f < frames; f++) {
    const bucket = Math.floor((f * PEAKS_PER_SEC) / rate);
    for (let c = 0; c < drawn; c++) {
      const at = (f * channels + c) * bytes;
      const v = Math.abs(
        format === 3 ? data.readFloatLE(at) : data.readInt16LE(at) / 32_768,
      );
      if (v > peaks[c][bucket]) peaks[c][bucket] = v;
    }
  }
  // Whatever window the lane asks for, the whole outline: the fixtures are
  // seconds long, far under a reply's cap of 200,000 buckets (#1245).
  return { duration_sec: frames / rate, total_buckets: buckets, start_bucket: 0, peaks };
}

/**
 * `get_lane_peaks` for each listed track, by its index: the outline of the
 * file `list_tracks` hands its lane, or the refusal for a track with none
 * (`CommandError::MissingAudio`).
 */
export function lanePeaksFor(tracks: TrackSummary[]): Answer {
  const answers: Record<string, SimpleAnswer> = {};
  tracks.forEach((t, i) => {
    answers[String(i)] = t.audio_path
      ? ok(lanePeaksOf(t.audio_path))
      : reject(`track ${i + 1} has no audio to draw`);
  });
  return byArg("track", answers);
}

export function sessionWith(tracks: TrackSummary[]): Backend {
  return {
    list_tracks: ok(tracks),
    get_lane_peaks: lanePeaksFor(tracks),
    list_markers: ok([]),
    get_transcript: ok(NO_TRANSCRIPT),
    // `save_view_state` returns `CmdResult<()>`, which serialises as
    // `null`. The app calls it, debounced, once there is a head.
    save_view_state: ok(null),
    // `render_warnings(&left_out(&node.state))`: the effects in the node's stored
    // chains that a render leaves out. A project this build saved holds
    // only effects the renderer runs (`add_effect` refuses the rest), so
    // none. A test of a project an older build saved overrides it with
    // `leftOut(..)`. The app asks for the node it shows, whenever it
    // changes.
    get_render_warnings: ok([]),
  };
}

/**
 * One entry of `get_render_warnings`' answer: a switched-on effect in a
 * stored chain that the render leaves out (`RenderWarning`,
 * `commands/render.rs`).
 *
 * `reason` is `not_yet_streamable` for the kinds `NOT_YET_STREAMING` lists
 * in `effect_chain.rs` (reverb, echo, eq, ...) and `unknown` for a kind
 * nobody knows. `effect_index` counts the stored chain, bypassed entries
 * included.
 */
export function leftOut(
  scope: RenderWarning["scope"],
  kind: string,
  { effectIndex = 0, reason = "not_yet_streamable" as RenderWarning["reason"] } = {},
): RenderWarning {
  return { scope, effect_index: effectIndex, kind, reason };
}

/**
 * An A/B compare of two nodes, as the backend answers it.
 *
 * `prepare_compare` renders each side into the project's preview cache
 * (`<project>/.audiograph/previews/<node>.r<generation>.wav`) and returns those paths,
 * what each side's render leaves out (`render_warnings`), and
 * `compare_id`: `CompareHolds::begin`'s count, which starts at 1 with each
 * launch. The window's own paths here are fixtures, since this backend
 * renders nothing. `end_compare` is `CmdResult<()>`, so `null`, whether or
 * not the id named the open compare. The A/B bar calls it when it closes.
 */
export function comparing(sides: {
  a_path: string;
  b_path: string;
  a_warnings: RenderWarning[];
  b_warnings: RenderWarning[];
}): Backend {
  return {
    prepare_compare: ok({ ...sides, compare_id: 1 }),
    end_compare: ok(null),
  };
}

/**
 * `accept_b`, the A/B bar's "Accept B ✓", for the one node `b` a spec
 * accepts. The command makes the node's audio present (`materialize`),
 * sets the session head to it (`Store::set_head`) and answers with it
 * (`b_id.to_hex()`, a `CmdResult<String>`). Another node is a call the
 * spec did not anticipate. The session the next `list_tracks` reads is
 * the spec's to say: `App.become`.
 */
export function acceptingB(b: string): Backend {
  return { accept_b: byArg("b", { [b]: ok(b) }) };
}

/**
 * A project that already holds these tracks when the app starts: a
 * returning user.
 *
 * `lib.rs` reopens the default project at every launch and
 * `Store::open` restores `HEAD` from disk, so whatever they loaded last
 * time is there at boot. `get_session_head` answers with that head —
 * `commands/history.rs` returns `head.to_hex()` whenever the store has one.
 * They have set a key, so onboarding stays out of the way.
 */
export function projectWith(tracks: TrackSummary[], head: string): Backend {
  return {
    ...bootCommands({ hasKey: true }),
    ...sessionWith(tracks),
    get_session_head: ok(head),
  };
}

/**
 * A track holding one file, as `list_tracks` reports it.
 *
 * One clip, the whole file, at zero — a file just loaded — because that
 * is what this `audio_path` requires: `list_tracks` hands over the
 * clip's `source_path` only for such a clip, a flattened WAV for
 * anything else (see `placedTrack`), and `None` for no clips. The id is
 * a UUID because `TrackId` is one.
 */
export function trackFor(
  audioPath: string,
  seconds: number,
  { name = "Track 1", id = "3f2b8c1e-7d4a-4e9b-9c6f-1a2b3c4d5e6f" } = {},
): TrackSummary {
  return {
    id,
    name,
    muted: false,
    gain_db: 0,
    pan: 0,
    soloed: false,
    audio_path: audioPath,
    clips: [
      { start_sec: 0, length_sec: seconds, source_path: audioPath, volume_envelope: [] },
    ],
  };
}

/**
 * A track holding one clip placed `startSec` into the session.
 *
 * `list_tracks` hands a single clip's source over only when the clip is
 * its whole source at zero (`tools::lane_audio_path`). A placed clip is
 * not, so `audio_path` is the flattened lane file instead: silence to
 * `startSec`, then the clip. `lanePath` is a fixture holding exactly
 * that, since this backend cannot flatten anything itself.
 */
export function placedTrack({
  source,
  startSec,
  lengthSec,
  lanePath,
  name,
  id,
}: {
  source: string;
  startSec: number;
  lengthSec: number;
  lanePath: string;
  name: string;
  id: string;
}): TrackSummary {
  return {
    id,
    name,
    muted: false,
    gain_db: 0,
    pan: 0,
    soloed: false,
    audio_path: lanePath,
    clips: [
      { start_sec: startSec, length_sec: lengthSec, source_path: source, volume_envelope: [] },
    ],
  };
}

/**
 * A track with nothing on it yet: a template's track, or one that just
 * had its only clip removed. No clips, so `list_tracks` gives it no
 * `audio_path` at all.
 */
export function emptyTrack(name: string, id: string): TrackSummary {
  return {
    id,
    name,
    muted: false,
    gain_db: 0,
    pan: 0,
    soloed: false,
    audio_path: null,
    clips: [],
  };
}

/**
 * What the app calls once the user has selected something.
 *
 * `set_selection_context` stores the range for the agent's next turn and
 * returns `Ok(())`, session or not: it touches only `Workspace`. The app
 * pushes it 250 ms after every selection change.
 */
export function selecting(): Backend {
  return { set_selection_context: ok(null) };
}

/** Track 1, holding the three-second tone. */
export function toneTrack(): TrackSummary {
  return trackFor(fixturePath("tone3s"), fixtureSeconds("tone3s"));
}

/**
 * `get_node`'s answer: a whole serialised `SessionNode`.
 *
 * Read from `crates/session/tests/snapshots/sample_node.json`, which the
 * Rust test `snapshot_roundtrips_byte_equal` holds byte-equal to what
 * `serde_json` writes for a `SessionNode` — so the shape here is the
 * backend's, not a guess at it. Only `id` and `parent` are set, to place
 * the node in the history a test builds; the app reads nothing else.
 */
export function sessionNode(id: string, parent: string | null): unknown {
  const snapshot = JSON.parse(
    readFileSync(
      join(dirname(fileURLToPath(import.meta.url)), "../../../crates/session/tests/snapshots/sample_node.json"),
      "utf8",
    ),
  ) as Record<string, unknown>;
  return { ...snapshot, id, parent };
}

/**
 * `set_head_to` on a store that holds the nodes `held` and no longer has
 * the nodes `gone` (a compaction removed them, #595).
 *
 * `set_head_to_inner` first puts back any audio a sweep removed
 * (`materialize`), which for a node it cannot read is nothing:
 * `rederive::missing_paths` lists no paths for it. Then `Store::set_head`
 * refuses an id that has no node file with `Error::NodeNotFound(hex)`,
 * which `CommandError::Session` prints as `session error: node not found:
 * <hex>`. A node the store holds is answered with its own id
 * (`id.to_hex()`).
 */
export function headMovesWithin({ held, gone }: { held: string[]; gone: string[] }): Backend {
  return {
    set_head_to: byArg("nodeId", {
      ...Object.fromEntries(held.map((id) => [id, ok(id)])),
      ...Object.fromEntries(
        gone.map((id) => [id, reject(`session error: node not found: ${id}`)]),
      ),
    }),
  };
}

/** A node id as the backend formats one: 32 bytes, as 64 hex digits. */
export function nodeId(n: number): string {
  return n.toString(16).padStart(64, "0");
}

/**
 * Send crash reports in a build that can send (#958): `get_crash_reports`
 * answers `available: true` with the choice `enabled`, and
 * `set_crash_reports` answers with the status after the change, as
 * `commands::set_crash_reports` does once the choice is saved.
 */
export function crashReportsCommands({ enabled = false }: { enabled?: boolean } = {}): Backend {
  return {
    get_crash_reports: ok({ enabled, available: true }),
    set_crash_reports: byArg("enabled", {
      true: ok({ enabled: true, available: true }),
      false: ok({ enabled: false, available: true }),
    }),
  };
}
