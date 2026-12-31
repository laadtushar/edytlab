/**
 * The words of the card under a call that could not run because a model on
 * this computer is not set up (#384, #1398): `transcribe` (the speech
 * model), `diarize` (the speaker model) and `separate_stems` (the stem model).
 *
 * Each of those tools answers four setup problems with an error that begins
 * with a marker of its own; the backend turns the marker into a view
 * (`ToolView` of type `model_setup`, with a `model` and a `problem`), and the
 * window switches on that. This is what each card says, and which of them can
 * be fixed from Settings. Kept apart from the card so the wording has one home
 * and a test reads it without rendering.
 *
 * Each says what the user does. None says to install anything for a model:
 * the user presses a button, and the app does the rest. The sizes are the
 * pinned downloads in `crates/ml-pipeline/models.json`, as the Settings rows
 * show them. On the hosted version the models are the server's, the tools'
 * answers carry no marker, and no card is drawn.
 */

import type { SetupModel, SetupProblem } from "./tauri-bridge";

export interface SetupText {
  /** The card's heading. */
  title: string;
  /** What is wrong and what to do about it. */
  body: string;
  /** Whether Settings → Account is where it is fixed. */
  inSettings: boolean;
}

/** The Settings row each card opens to: `settings-<row>` in the Account tab. */
export type SetupRow = "speech-model" | "speaker-model" | "stem-model";

export const SETUP_ROW: Record<SetupModel, SetupRow> = {
  speech: "speech-model",
  speaker: "speaker-model",
  stem: "stem-model",
};

/** The three runtime and path cards share their shape; the model's own words fill it. */
function runtimeText(feature: string): SetupText {
  return {
    title: "ONNX Runtime is not available",
    body:
      `${feature} needs the ONNX Runtime library, which the installers ` +
      "include and a build from source does not. For a build from source, set " +
      "ORT_DYLIB_PATH to a copy of ONNX Runtime 1.23.2 (see docs/development-" +
      "guide.md, ML Model Files).",
    inSettings: false,
  };
}

function pathText(variable: string, model: string, files: string): SetupText {
  return {
    title: `${variable} is not the ${model}`,
    body:
      `${variable} is set to something that is not the ${model}'s ` +
      `folder (it holds ${files}). Correct it or unset it; the model ` +
      "downloaded in Settings is used when it is unset.",
    inSettings: false,
  };
}

export const MODEL_SETUP: Record<SetupModel, Record<SetupProblem, SetupText>> = {
  speech: {
    model_not_downloaded: {
      title: "The speech model is not downloaded",
      body:
        "Transcription runs on this computer with a speech model, and it is not " +
        "here yet. Open Settings → Account and press Download beside it (about " +
        "139 MB, from Hugging Face; nothing is downloaded until you do). Then " +
        "ask for the transcript again.",
      inSettings: true,
    },
    runtime_unavailable: runtimeText("Transcription"),
    model_damaged: {
      title: "The speech model will not load",
      body:
        "The speech model is on this computer but could not be loaded, so the " +
        "download is damaged. Open Settings → Account, press Remove beside it, " +
        "then Download it again.",
      inSettings: true,
    },
    model_path_invalid: pathText(
      "WHISPER_MODEL_PATH",
      "speech model",
      "onnx/encoder_model.onnx, onnx/decoder_model_merged_int8.onnx and tokenizer.json",
    ),
  },
  speaker: {
    model_not_downloaded: {
      title: "The speaker model is not downloaded",
      body:
        "Telling speakers apart runs on this computer with a speaker model, and " +
        "it is not here yet. Open Settings → Account and press Download beside " +
        "Speaker model (about 33 MB, from Hugging Face; nothing is downloaded " +
        "until you do). Then ask again.",
      inSettings: true,
    },
    runtime_unavailable: runtimeText("Telling speakers apart"),
    model_damaged: {
      title: "The speaker model will not load",
      body:
        "The speaker model is on this computer but could not be loaded, so the " +
        "download is damaged. Open Settings → Account, press Remove beside " +
        "Speaker model, then Download it again.",
      inSettings: true,
    },
    model_path_invalid: pathText(
      "DIARIZE_MODEL_PATH",
      "speaker model",
      "segmentation/model.onnx and embedding/model.onnx",
    ),
  },
  stem: {
    model_not_downloaded: {
      title: "The stem model is not downloaded",
      body:
        "Splitting audio into stems runs on this computer with a stem model, and " +
        "it is not here yet. Open Settings → Account and press Download beside " +
        "Stem model (about 171 MB, from Hugging Face; nothing is downloaded " +
        "until you do). Then ask again.",
      inSettings: true,
    },
    runtime_unavailable: runtimeText("Splitting audio into stems"),
    model_damaged: {
      title: "The stem model will not load",
      body:
        "The stem model is on this computer but could not be loaded, so the " +
        "download is damaged. Open Settings → Account, press Remove beside Stem " +
        "model, then Download it again.",
      inSettings: true,
    },
    model_path_invalid: pathText(
      "DEMUCS_MODEL_PATH",
      "stem model",
      "htdemucs_fwd.onnx and htdemucs_fwd.onnx.data",
    ),
  },
};
