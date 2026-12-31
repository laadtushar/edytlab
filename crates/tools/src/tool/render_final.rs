//! `render_final` — render a node's session state to a user-chosen
//! path.
//!
//! WAV, AIFF, FLAC, MP3 and OGG (Opus). The schema advertises exactly what the encoders
//! can produce: it listed `mp3` for "forward compatibility" once and
//! that meant the tool promised an export it could not perform, which
//! is worse than not offering it.


use serde::Deserialize;
use serde_json::{json, Value};

use crate::render::{self, Request, Span, Target};
use crate::schema::anthropic_tool;
use crate::tool::util::{attach_render_warnings, parse_args};
use crate::{Tool, ToolContext, ToolResult};

#[derive(Debug, Deserialize)]
struct Args {
    node_id: String,
    format: String,
    out_path: String,
    #[serde(default)]
    range: Option<[f64; 2]>,
    /// MP3 only. Ignored by the lossless formats.
    #[serde(default)]
    bitrate_kbps: Option<u32>,
    /// Tags to write on the exported file (#170). Absent writes none.
    #[serde(default)]
    metadata: Option<MetadataArgs>,
    /// Write the session's markers as chapters. Off by default: a
    /// marker is a working annotation, and not every one of them is a
    /// chapter someone wants shipped.
    #[serde(default)]
    markers_as_chapters: bool,
}

/// The tags a person would put on a file they are sending somewhere.
#[derive(Debug, Deserialize)]
struct MetadataArgs {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    year: Option<String>,
    #[serde(default)]
    comment: Option<String>,
}

/// Widest CBR bitrate an argument may request, in kbps.
///
/// The encoder snaps to the nearest valid Layer III value anyway; this
/// exists so an obvious mistake (`bitrate_kbps: 192000`, meaning bps)
/// is refused with an explanation rather than silently snapped to 320.
const MP3_MIN_KBPS: u32 = 32;
const MP3_MAX_KBPS: u32 = 320;

pub struct RenderFinalTool;

impl Tool for RenderFinalTool {
    fn name(&self) -> &'static str {
        "render_final"
    }

    fn schema(&self) -> Value {
        anthropic_tool(
            "render_final",
            "Render a session node to an audio file at the chosen path. \
             wav and aiff are uncompressed, flac is lossless at about half the size, mp3 \
             and ogg (Opus) are lossy: prefer flac when quality matters, mp3 for \
             compatibility, ogg for size. bitrate_kbps: mp3 default 192, ogg 128 stereo. \
             An out_path that is audio the project reads (a loaded file, or any file its \
             history plays) is refused: choose another. range exports part of the session: for \
             \"the selection\", pass the selection's seconds; ask if there is none.",
            json!({
                "type": "object",
                "properties": {
                    "node_id": { "type": "string" },
                    "format": { "type": "string", "enum": ["wav", "aiff", "flac", "mp3", "ogg"] },
                    "out_path": { "type": "string" },
                    "range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "[start, end] in session seconds. The end is exclusive; omit range for the whole session." },
                    "metadata": {
                        "type": "object",
                        "description": "Tags for the exported file. FLAC and OGG get Vorbis comments, MP3 gets ID3v2. WAV and AIFF carry none. Title, artist, album and year default to the project's own settings when not given here, so do not ask the user for them again if they have already set them on the project — pass a field only to override it for this one export.",
                        "properties": {
                            "title": { "type": "string" },
                            "artist": { "type": "string" },
                            "album": { "type": "string" },
                            "year": { "type": "string", "description": "Four-digit year" },
                            "comment": { "type": "string" },
                        },
                        "additionalProperties": false,
                    },
                    "markers_as_chapters": {
                        "type": "boolean",
                        "description": "Write markers as chapters. Off by default — a marker is a working annotation, and not every one is a chapter worth shipping.",
                    },
                    "bitrate_kbps": {
                        "type": "integer",
                        "minimum": MP3_MIN_KBPS,
                        "maximum": MP3_MAX_KBPS,
                        "description": "MP3 or OGG target bitrate. MP3 is CBR, snapped to a valid Layer III rate; lossless formats ignore it."
                    },
                },
                "required": ["node_id", "format", "out_path"],
                "additionalProperties": false,
            }),
        )
    }

    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> crate::Result<ToolResult> {
        let args: Args = match parse_args(args) {
            Ok(a) => a,
            Err(r) => return Ok(r),
        };

        // Anything not in the schema enum is refused by validation
        // before it reaches here. This arm is the belt to that braces.
        let transcode = match args.format.as_str() {
            "wav" => None,
            "aiff" => Some(Encoded::Aiff),
            "flac" => Some(Encoded::Flac),
            "mp3" => Some(Encoded::Mp3),
            "ogg" => Some(Encoded::Ogg),
            other => {
                return Ok(ToolResult::Error(format!(
                    "unknown format {other:?}; supported: \"wav\", \"aiff\", \"flac\", \"mp3\", \"ogg\""
                )));
            }
        };

        if let Some(kbps) = args.bitrate_kbps {
            if args.format != "mp3" && args.format != "ogg" {
                return Ok(ToolResult::Error(format!(
                    "bitrate_kbps applies to mp3 and ogg only; {} is not a lossy format",
                    args.format
                )));
            }
            // Opus's own range (6 to 256 a channel); the channel count is
            // the render's, so the encoder checks the upper end per channel.
            let (lo, hi) = if args.format == "ogg" {
                (
                    audio_engine::OPUS_MIN_KBPS,
                    audio_engine::OPUS_MAX_KBPS_PER_CHANNEL * 2,
                )
            } else {
                (MP3_MIN_KBPS, MP3_MAX_KBPS)
            };
            if !(lo..=hi).contains(&kbps) {
                return Ok(ToolResult::Error(format!(
                    "bitrate_kbps for {} must be between {lo} and {hi}; got {kbps}",
                    args.format
                )));
            }
        }

        let node_id = match session::NodeId::from_hex(&args.node_id) {
            Ok(id) => id,
            Err(e) => return Ok(ToolResult::Error(format!("invalid node_id: {e}"))),
        };

        // `render::node` refuses a destination that is audio the project
        // reads (#653) and puts the node's swept audio back before it
        // renders. The node is read here first because the range and the
        // chapters are worked out from its state before the expensive part.
        let node = match ctx.store.get(node_id) {
            Ok(n) => n,
            Err(e) => return Ok(ToolResult::Error(format!("node lookup failed: {e}"))),
        };

        let range = match args.range {
            None => None,
            Some([start, end]) => {
                let rate = f64::from(node.state.sample_rate);
                if !start.is_finite()
                    || !end.is_finite()
                    || start < 0.0
                    || end <= start
                    || end * rate >= u64::MAX as f64
                {
                    return Ok(ToolResult::Error(
                        "invalid range: require finite seconds with 0 <= start < end".into(),
                    ));
                }
                let range = audio_engine::TimeRange {
                    start_frame: (start * rate) as u64,
                    end_frame: (end * rate) as u64,
                };
                if range.start_frame >= range.end_frame {
                    return Ok(ToolResult::Error(
                        "invalid range: it must contain at least one frame".into(),
                    ));
                }
                Some(range)
            }
        };

        let out_path = crate::tool::util::path_in_project(ctx, &args.out_path);

        // Both compressed formats render via WAV and transcode rather
        // than through a second render path. `render_streaming` writes
        // incrementally through `hound`, and giving it a parallel branch
        // per codec would mean a copy of the mixdown loop each — the
        // duplication that produced #80 and #81. The intermediate is
        // lossless 16-bit PCM either way, so what the encoder receives
        // is exactly what the WAV export would have contained.
        let render_target = if transcode.is_some() {
            // Closed at once: the render renames its finished file onto
            // this path, which Windows refuses while a handle holds it open.
            match tempfile::Builder::new().suffix(".wav").tempfile() {
                Ok(t) => Some(t.into_temp_path()),
                Err(e) => return Ok(ToolResult::Error(format!("temp file failed: {e}"))),
            }
        } else {
            None
        };
        let render_path = render_target
            .as_ref()
            .map(|t| t.to_path_buf())
            .unwrap_or_else(|| out_path.clone());

        // Tags the project already answered for (#225 §5).
        //
        // Every one of these used to be a per-export argument, so the
        // same answers had to be given again on every render — and
        // only by asking the agent in a sentence, since nothing in the
        // UI could set them. An episode's artist does not change
        // between exports, so it belongs to the project.
        //
        // An explicit argument still wins: this fills what was not
        // asked for, and overrides nothing. A project that has never
        // been given any of them leaves this path behaving exactly as
        // it did before it existed.
        // , not : the latter names an
        // unwritten project after its folder, and a directory called
        // `take3` is not a title anybody chose. An export nobody
        // configured stays exactly as untouched as it always was.
        let project = session::meta::read_meta_if_present(ctx.store.project_dir());
        let default_if_set = |v: &str| {
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        };

        // Built before the render so a bad chapter list is refused
        // before the expensive part rather than after it.
        let mut tags = audio_engine::Tags {
            // `title` falls back to the project *name* rather than to a
            // `title` field, because the project has no second one to
            // hold the same thing and disagree with.
            title: args
                .metadata
                .as_ref()
                .and_then(|m| m.title.clone())
                .or_else(|| project.as_ref().and_then(|p| default_if_set(&p.name))),
            artist: args
                .metadata
                .as_ref()
                .and_then(|m| m.artist.clone())
                .or_else(|| project.as_ref().and_then(|p| default_if_set(&p.artist))),
            album: args
                .metadata
                .as_ref()
                .and_then(|m| m.album.clone())
                .or_else(|| project.as_ref().and_then(|p| default_if_set(&p.album))),
            year: args
                .metadata
                .as_ref()
                .and_then(|m| m.year.clone())
                .or_else(|| project.as_ref().and_then(|p| default_if_set(&p.year))),
            // `comment` is per-export by nature — a note about *this*
            // render, not about the project — so it has no default.
            comment: args.metadata.as_ref().and_then(|m| m.comment.clone()),
            chapters: Vec::new(),
        };
        if args.markers_as_chapters {
            let mut chapters: Vec<audio_engine::Chapter> = node
                .state
                .annotations
                .iter()
                .filter_map(|a| match &a.kind {
                    // Point markers only. A region has a duration, and a
                    // chapter is a start — turning one into the other
                    // would silently discard the half the user drew.
                    session::AnnotationKind::Marker { time_sec } => {
                        let start = if let Some(r) = range {
                            let rate = f64::from(node.state.sample_rate);
                            let start = r.start_frame as f64 / rate;
                            let end = r.end_frame as f64 / rate;
                            if *time_sec < start || *time_sec >= end {
                                return None;
                            }
                            start
                        } else {
                            0.0
                        };
                        Some(audio_engine::Chapter {
                            start_sec: *time_sec - start,
                            title: a.name.clone(),
                        })
                    }
                    _ => None,
                })
                .collect();
            // In time order, because a chapter list out of order is a
            // chapter list no player will read.
            chapters.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
            tags.chapters = chapters;
        }
        if matches!(transcode, None | Some(Encoded::Aiff)) {
            // Refused only for tags this call asked for. The project's own
            // title, artist, album and year fill in on every export, so
            // counting them made a WAV or AIFF export of any project that
            // had one set impossible; for a format with no tags they are
            // simply not written, as the schema says.
            let asked = args.markers_as_chapters
                || args.metadata.as_ref().is_some_and(|m| {
                    m.title.is_some()
                        || m.artist.is_some()
                        || m.album.is_some()
                        || m.year.is_some()
                        || m.comment.is_some()
                });
            if asked && !tags.is_empty() {
                return Ok(ToolResult::Error(
                    "WAV and AIFF have no standard tag container worth using; export as flac, \
                     mp3 or ogg to carry metadata, or drop the metadata argument"
                        .to_string(),
                ));
            }
            tags = audio_engine::Tags::default();
        }
        let mut tag_warning: Option<String> = None;

        let rendered = match render::node(
            &*ctx.store,
            Request {
                node: node_id,
                span: range.map_or(Span::Whole, Span::Frames),
                target: Target::File {
                    path: &render_path,
                    destination: &out_path,
                },
            },
        ) {
            Ok(r) => r,
            Err(render::Error::Render(e)) => {
                return Ok(ToolResult::Error(format!("render failed: {e}")))
            }
            Err(e) => return Ok(ToolResult::Error(e.to_string())),
        };
        // A file target always reports what it wrote.
        debug_assert!(rendered.audio.is_some());
        let report = rendered.audio.unwrap_or_default();

        // The renderer clamps an end beyond the session. Chapters must fit
        // the actual export, not the longer interval the caller requested.
        if range.is_some() {
            let duration = report.frames as f64 / f64::from(report.sample_rate);
            tags.chapters.retain(|chapter| chapter.start_sec < duration);
        }

        if let Some(kind) = transcode {
            let (decoded, _held) = match crate::audio_budget::decode_file(&render_path) {
                Ok(d) => d,
                Err(e) => {
                    return Ok(ToolResult::Error(format!(
                        "could not re-read the render for {} encoding: {e}",
                        args.format
                    )))
                }
            };
            // Encoded and tagged under a staging name and put at `out_path`
            // only once whole: an encode that fails partway leaves no file
            // there, and an earlier export there untouched.
            let written = crate::whole_file::write_whole(&out_path, |staged| {
                match kind {
                    Encoded::Aiff => audio_engine::write_aiff(
                        &decoded.samples,
                        decoded.sample_rate,
                        decoded.channels,
                        staged,
                    ),
                    Encoded::Ogg => audio_engine::write_ogg_opus(
                        &decoded.samples,
                        decoded.sample_rate,
                        decoded.channels,
                        args.bitrate_kbps,
                        &tags,
                        staged,
                    ),
                    Encoded::Flac => audio_engine::write_flac(
                        &decoded.samples,
                        decoded.sample_rate,
                        decoded.channels,
                        staged,
                    ),
                    Encoded::Mp3 => audio_engine::write_mp3(
                        &decoded.samples,
                        decoded.sample_rate,
                        decoded.channels,
                        args.bitrate_kbps,
                        staged,
                    ),
                }?;

                // Tags go on after encoding: FLAC's blocks are rewritten in
                // place and an ID3 tag is a prefix, so neither touches a
                // sample. An Ogg file's are written with the stream. A
                // tagging failure does not fail the export — the audio is
                // already written and correct, and losing the file over a
                // missing title would be the worse outcome.
                let mut warning = None;
                if !tags.is_empty() && !matches!(kind, Encoded::Ogg) {
                    let tagged = match kind {
                        Encoded::Aiff | Encoded::Ogg => unreachable!("refused or written above"),
                        Encoded::Flac => audio_engine::tag_flac(staged, &tags),
                        Encoded::Mp3 => audio_engine::tag_mp3(staged, &tags),
                    };
                    if let Err(e) = tagged {
                        // The tagger names the file it opened, which is the
                        // staging name; say the one the user chose.
                        let e = e.to_string().replace(
                            &staged.display().to_string(),
                            &out_path.display().to_string(),
                        );
                        warning = Some(format!("the audio was written but tagging failed: {e}"));
                    }
                }
                Ok::<_, audio_engine::Error>(warning)
            });
            match written {
                Ok(warning) => tag_warning = warning,
                Err(e) => {
                    return Ok(ToolResult::Error(format!(
                        "{} encoding failed: {e}",
                        args.format
                    )));
                }
            }
        }

        let mut out = json!({
            "path": out_path.to_string_lossy(),
            "frames_written": report.frames,
            "sample_rate": report.sample_rate,
            "channels": report.channels,
            "peak_dbfs": report.peak_dbfs,
            "format": args.format,
            "summary": format!(
                "Rendered final {} ({} frames, {} ch, {} Hz) to {}",
                args.format, report.frames, report.channels, report.sample_rate,
                out_path.display(),
            ),
        });
        // The renderer stops at the end of the session, so the seconds
        // written can be fewer than the range asked for: say which.
        if let Some(r) = range {
            let start = r.start_frame as f64 / f64::from(node.state.sample_rate);
            let end = start + report.frames as f64 / f64::from(report.sample_rate);
            out["range"] = json!([start, end]);
            out["summary"] = json!(format!(
                "{} (session seconds {start:.2} to {end:.2})",
                out["summary"].as_str().unwrap_or_default()
            ));
        }
        if args.format == "mp3" {
            out["bitrate_kbps"] =
                json!(args.bitrate_kbps.unwrap_or(audio_engine::MP3_DEFAULT_KBPS));
        }
        if args.format == "ogg" {
            out["bitrate_kbps"] = json!(args
                .bitrate_kbps
                .unwrap_or(audio_engine::OPUS_DEFAULT_KBPS * report.channels as u32 / 2));
        }
        if !tags.is_empty() {
            out["tagged"] = json!(tag_warning.is_none());
            out["chapters"] = json!(tags.chapters.len());
        }
        if let Some(warning) = tag_warning {
            out["warning"] = json!(warning);
            out["summary"] = json!(format!(
                "{} — {warning}",
                out["summary"].as_str().unwrap_or_default()
            ));
        }
        // What the render left out (#520). `warning` above is the tagging
        // failure, a single sentence kept as it was; these are the render's.
        attach_render_warnings(&mut out, &render::sentences(&rendered.left_out));
        Ok(ToolResult::Ok(out))
    }
}

/// Which encoder runs over the intermediate WAV.
#[derive(Debug, Clone, Copy)]
enum Encoded {
    Aiff,
    Ogg,
    Flac,
    Mp3,
}
