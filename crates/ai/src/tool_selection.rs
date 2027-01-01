//! Which tools a small-context model is sent, and how they are written
//! down (#395).
//!
//! The system prompt is about a kilobyte. The tool schemas are most of a
//! first request, and every one of them was sent on every request: about
//! 57 KB, which a local model with an 8,192-token context refuses. A
//! provider that says it needs less ([`crate::ToolSet::Slim`]) gets the
//! set built here instead.
//!
//! # What goes in
//!
//! From the tools the turn permits (the agent profile's whitelist and the
//! Capabilities menu have already narrowed them, so nothing here can bring
//! back a disabled tool), in this order of priority:
//!
//! 0. [`PINNED_WHEN_BLOCK_CUT`]: `list_session`, when the session block was
//!    too big to list in full and says so (#618). Its cut lines send the
//!    model to that tool, and a message that names a dozen others must not
//!    be able to push it out. A pinned tool is sent outside the budget
//!    below, so it takes nothing from the core or from what the message
//!    names. Nothing is pinned when the block fits, so a session that fits
//!    costs the request nothing for it;
//! 1. tools the user's message names, by name or by a word of the name
//!    ("reverb", "pitch it up", "time stretch") or by what people say
//!    instead of the name ("harsh" for `de_esser`, "remove the reverb" for
//!    `remove_effect`), the first mentioned first, and the tools an
//!    approved plan names;
//! 2. [`SLIM_CORE_TOOLS`], the edits people ask for most;
//! 3. tools the assistant's latest message names, so "yes, do it" after
//!    "I could add a limiter or a de-esser" is shown the two it agreed to
//!    (its latest message only: see "Why the set can change" below);
//! 4. tools the system prompt's own text points at in backticks
//!    (agent profile, matched skills);
//! 5. tools the model has already called in this conversation, so a
//!    follow-up does not lose the tool it was just using;
//! 6. tools the user named in earlier messages of the conversation, the
//!    most recent message first, so a tool asked for and not yet used
//!    does not disappear because the next message was about something else.
//!
//! They are added in that order while the whole set stays within
//! [`SLIM_TOOLS_BUDGET_BYTES`], and the result is sorted by name. If every
//! permitted tool fits (a small agent profile), all are sent: a whitelist
//! the user chose is not cut down to the core.
//!
//! A tool that describes itself as not implemented in this build (stem
//! separation) is never selected, and never listed in the names line below:
//! a small model that is offered it will call it, and it can only fail.
//! (`transcribe` used to be one, and `cut_words` and `remove_fillers`, which
//! work on its transcript, were left out with it. It runs now, and they are
//! offered like any other tool, #384.)
//!
//! # The names line
//!
//! The permitted tools that were not sent are listed by name only, in one
//! line the caller appends to the system prompt ([`SlimSelection::names_note`]).
//! A model that cannot see a tool cannot know it exists, and "I can't do
//! that" is the wrong answer to a request `de_esser` would have served. Calling
//! one of them by name works: the dispatcher checks the call against the
//! tool's own schema and says what is missing. The line is worked out with
//! the set, once per turn, so it is as stable as the set is.
//!
//! The line is capped ([`SLIM_NAMES_BUDGET_BYTES`]) so that a long list of
//! MCP tools cannot grow the request. The built-in tools are listed first
//! and in full, and the MCP tools fill what is left of the budget, so the
//! cap only ever leaves out MCP tools ("and N more").
//!
//! # Why the set can change between turns
//!
//! It is chosen from the conversation so far, so a message that names a
//! tool the previous one did not changes it. That costs a local server the
//! prompt it had processed (everything after the tools), once. What keeps
//! it from happening on every message is that what the user named is
//! sticky, and so is what the model called: such a tool stays in the set
//! until the budget needs the room for something newer, and a message that
//! names nothing new keeps what the earlier ones named.
//!
//! What the assistant named is not. It is read from the assistant's latest
//! message that said anything, so a proposal is kept for the next message
//! and is gone once a later reply does not repeat it. After "I could add a
//! limiter and a de-esser", a user who asks "what's a de-esser?" and gets
//! an answer about that alone is no longer shown the limiter when they say
//! "ok do both" (the de-esser stays: the user named it). Making every
//! assistant mention sticky would let one reply that lists what the model
//! can do take the budget for the rest of the conversation, which is the
//! bloat the slim set is there to avoid.
//!
//! # How they are written
//!
//! Each description is cut to its first sentence and the parts of a schema
//! the model can do without (`default`, `examples`, `title`, an
//! `additionalProperties: false`) are dropped. Names, types, enums,
//! `required` and the bounds are kept as they were. That is safe because
//! the dispatcher validates a call against the tool's own full schema, not
//! against what the model was shown: shortening what the model reads
//! cannot loosen what is accepted.
//!
//! # What stays the same
//!
//! The set is computed once per turn, so every round trip of a turn sends
//! the same tools in the same order and a local server can reuse the
//! prompt it has already processed. The names line is part of that.
//!
//! A tool that is permitted but was not sent still runs if the model names
//! it: the dispatcher's allow-list is the permission, this is only what
//! the model is shown.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::agent_loop::message_text;
use crate::anthropic::{ContentBlock, Message, Role};

/// The edits people ask for most, always sent when permitted. Alphabetical.
///
/// Chosen for what a message does not name: "cut", "pan", "undo" and
/// "export" are no part of a tool's name (`cut_range`, `set_pan`,
/// `revert_to`, `render_final`), and "louder" names none of the gain
/// tools. A tool whose name the user would say (`limiter`, `reverb`,
/// `silence_region`) is left out, because the message brings it in. The
/// whole core, compacted, must stay within 6,000 bytes so that the named
/// tools have room in [`SLIM_TOOLS_BUDGET_BYTES`]; a test holds it there.
///
/// A new tool does not need to be here: a message that names it brings it
/// in. Add one when a local model should see it without being asked.
pub const SLIM_CORE_TOOLS: &[&str] = &[
    "analyze_track",
    "compressor",
    "cut_range",
    "eq",
    "fade",
    "gain",
    "high_pass_filter",
    "mute_track",
    "noise_reduction",
    "normalize",
    "normalize_loudness",
    "render_final",
    "revert_to",
    "set_pan",
    "set_track_gain",
];

/// The tools sent whatever the message says, outside the budget, when the
/// session block had to cut a list (#618). The cut lines name
/// `list_session` as the way to the rest, so a model that reads one must be
/// able to call it with the schema in front of it, not only by exact name
/// from the names line.
///
/// Not in [`SLIM_CORE_TOOLS`]: that would cost every request about 340 B,
/// including the many whose session fits the block and has nothing to list.
/// Pinned, it costs a request that name those lines only, and costs it the
/// descriptor's size and no more: it is not charged to the budget, so the
/// core a plain message gets is whole beside it. `tests/request_size.rs`
/// holds the cut sessions under the bound with their headroom, this tool
/// in.
pub const PINNED_WHEN_BLOCK_CUT: &[&str] = &["list_session"];

/// The most the compacted tool descriptors may add up to, in bytes of
/// their JSON in Anthropic's shape.
///
/// With the system prompt and the conversation that is a first request of
/// about ten kilobytes, which `tests/request_size.rs` holds under half of
/// an 8,192-token context. Chat-completions wraps each tool in about forty
/// more bytes; that test measures the real request, so the wrapper is
/// accounted for there and not here.
pub const SLIM_TOOLS_BUDGET_BYTES: usize = 8_000;

/// How much of the session block (`session_context.rs`) the tool budget
/// already leaves room for, in bytes of its text (#573).
///
/// [`SLIM_TOOLS_BUDGET_BYTES`] was set against the request of a one-track
/// session, whose block is about 260 B, and the bound held with that block
/// in it. A bigger block used to grow the request with no limit: a
/// six-track mix with three buses left 82 B under the bound, and thirty
/// tracks went past it. Now the block shares the request with the tools:
/// every byte it takes past this is a byte fewer for the tools
/// ([`slim_tools_budget`]), so a big session costs the request about what
/// a one-track one does. What it costs instead is the tools at the end of
/// the order of priority above that no longer fit (for a message that
/// names many tools, the last ones it names, then core tools); they stay
/// in the names line and can be called by name. With the block at its cap,
/// [`crate::session_context::SLIM_SESSION_BLOCK_MAX_BYTES`], the budget
/// left still holds the whole core for a message that names nothing, which
/// a test checks.
pub const SLIM_SESSION_ALLOWANCE_BYTES: usize = 300;

/// The tool budget for a turn whose session block is `session_block_bytes`
/// long: [`SLIM_TOOLS_BUDGET_BYTES`], less what the block takes past
/// [`SLIM_SESSION_ALLOWANCE_BYTES`].
pub fn slim_tools_budget(session_block_bytes: usize) -> usize {
    SLIM_TOOLS_BUDGET_BYTES
        .saturating_sub(session_block_bytes.saturating_sub(SLIM_SESSION_ALLOWANCE_BYTES))
}

/// The most the names line may spend on tool names, in bytes. The
/// built-in tools that can be left out of a request come to about 1,000 B
/// (1,208 B if every one of them were); they are always listed, first. The
/// room above that is for MCP tools, which join the registry and so the
/// line. Past it the line ends "and N more" instead of growing, so the
/// request bound holds whatever is registered.
///
/// Tight on purpose. The request that names a dozen tools sends the most
/// tool schemas (about 8.5 KB), and the names line adds to that: with
/// 2,000 here and 40 MCP tools that request was 194 B under the bound.
/// `tests/request_size.rs` holds the headroom with MCP tools registered.
///
/// This was 1,600 until `list_session` (#618) added its name, 14 B with the
/// separator, to the line of built-ins. It went up by that and no more, so
/// the room left for MCP names is what it was. It went up again by 39 B when
/// `transcribe`, `cut_words` and `remove_fillers` stopped being left out
/// (#384): their names, 33 B with the separators of the line, are on it now.
/// And by `measure` (#763, 1,662 B) and `diarize` (#168, 1,663 B), each
/// raised on its own branch; with both, the built-in names are 1,265 B and
/// the smallest budget that leaves 400 B for MCP names is 1,665 B.
/// `diarize` is left out of a slim request until a message names it.
/// #770 then added `generate_click_track`, `generate_chirp` and `generate_dtmf`,
/// 53 B of names with their separators: the built-in names are 1,318 B and
/// the smallest budget that leaves 400 B for MCP names is 1,718 B.
/// `export_transcript` and `transcript_to_markers` (#767) add 42 B with
/// their separators, so the built-in names are 1,360 B and the budget
/// rises by exactly 42 B to preserve the 400 B for MCP names.
/// The names are written more compactly now ([`compact_names`]: a space for
/// ", ", and `generate_{…}`, `remove_{…}`, `set_{…}` for their runs of five),
/// which took the worst case, every built-in name unsent, from 1,358 B to
/// 1,177 B (1,176 B to 1,018 B for a plain request) with the budget as it
/// was, so 582 B of it is free for MCP names (the test keeps 400 B) and
/// about 180 B of new built-in names fit before it has to rise again.
/// `find_markers`, `add_markers`, `edit_markers` and `delete_markers` (#766)
/// add 53 B to that line (1,177 B to 1,230 B, measured), so 529 B of the
/// budget is still free for MCP names, and the budget does not rise with them:
/// the request with 60 MCP tools registered is the budget's size, and
/// `tests/request_size.rs` holds that 500 B under the bound. About 129 B of
/// new built-in names fit before the 400 B kept for MCP names is reached.
/// `noise_reduction`'s three noise-range arguments (#769: `noise_from`,
/// `noise_to`, `noise_track`) added 80 B to its slim descriptor, which took
/// the 60-MCP-tool request inside the headroom it must keep (the request that
/// names twenty tools had 1 B to spare, and sends `noise_reduction` whatever
/// else fits). The budget was lowered to 1,680 B for a moment; it is back at
/// 1,760 B because the schema was shortened instead. The slim descriptor
/// keeps a description's first sentence and every property name and type, so
/// the first sentence is now "Denoise a track." (the method moved to the
/// second sentence, which only the full list carries), and `analyze_track`'s
/// two argument descriptions, which that request also sends, are 23 B
/// shorter. The request is 14 B inside the headroom now. `MCP_ROOM_BYTES`
/// stays 400 B and so does the 500 B headroom.
/// `paulstretch` (#1010) added 12 B to the line within the room that was
/// left. `edit_at_markers` (#766) then took the built-in names, every one
/// unsent, to 1,369 B (measured), 10 B past what leaves 400 B for MCP
/// names, so the budget rose by exactly those 10 B, to 1,770 B; every
/// request in `tests/request_size.rs` still holds its headroom.
pub const SLIM_NAMES_BUDGET_BYTES: usize = 1_770;

/// A tool whose description begins with this does nothing in this build
/// (`separate_stems` said so until #385 shipped its inference; none does now,
/// and an MCP server's tool may). The full list still
/// carries it, with the description saying so; a small model is better
/// served by not being offered it at all.
///
/// The one place this is written down on the `ai` side: the plan check
/// (`agent_loop::vet_plan`, #482) reads it through [`is_not_implemented`]
/// too, to mark a plan step that names such a tool.
pub(crate) const NOT_IMPLEMENTED_MARKER: &str = "NOT IMPLEMENTED";

/// Words in tool names that say nothing about which tool is meant. A user
/// who writes "remove the region on this track" has named no tool, and
/// without this list `remove_*`, `*_region` and `*_track` would all match.
///
/// "vocal" and "reduction" are here for a different reason: they do name a
/// tool, `vocal_reduction`, but they are what a message about the voice or
/// about noise says, and the tool takes the vocals *out*. A message
/// reaches it by a [`CUES`] entry ("remove the vocals", "karaoke").
///
/// "find", "edit" and "delete" are here because `find_markers`,
/// `edit_markers` and `delete_markers` (#766) begin with them and every
/// message uses them ("delete the first five seconds", "make an edit at
/// 10 s", "find the loudest part"); only "marker" names those tools.
///
/// "mute" is here because it is the only distinctive word of
/// `mute_all_tracks` (#848), and every message about one track says it
/// ("mute the second track"); `mute_track` is in [`SLIM_CORE_TOOLS`], so it needs no
/// match. A [`Cue`] sends `mute_all_tracks` when the message also says
/// "all", "every" or "everything".
const GENERIC_TOKENS: &[&str] = &[
    "track",
    "tracks",
    "effect",
    "effects",
    "region",
    "node",
    "nodes",
    "range",
    "session",
    "selection",
    "apply",
    "change",
    "create",
    "remove",
    "removal",
    "final",
    "preview",
    "multiple",
    "under",
    "name",
    "high",
    "pass",
    "time",
    "report",
    "finder",
    "export",
    "generate",
    "insert",
    "vocal",
    "reduction",
    "find",
    "edit",
    "delete",
    "mute",
];

/// Words that say a message is about an effect on a track: "effect", and
/// the effects themselves. A [`Cue`] can require one.
const EFFECT_WORDS: &[&str] = &[
    "effect", "reverb", "echo", "delay", "tremolo", "phaser", "distort", "compress", "limit", "eq",
    "equali", "filter", "gate", "leveler", "widener", "esser", "wah",
];

/// A way of asking for a tool that is not its name or a word of it.
///
/// The name-based match cannot reach a tool whose name is all generic
/// words (`remove_effect`, `export_multiple`) or whose name is not what
/// people say (`de_esser` for "the vocals are harsh"). A cue is a short,
/// hand-written pointer at one: the tool is meant when a word of the
/// message starts with one of `any` and, if `with` is not empty, a word
/// also starts with one of `with`. A cue word of three letters or fewer
/// must be the whole word.
struct Cue {
    tool: &'static str,
    any: &'static [&'static str],
    with: &'static [&'static str],
}

const CUES: &[Cue] = &[
    Cue {
        tool: "de_esser",
        any: &["harsh", "sibilan", "hissy", "piercing"],
        with: &[],
    },
    // "export each track separately": nothing in it is a word of
    // `export_multiple`, and "separately" begins like `separate_stems`,
    // which would be sent for it and write four WAVs nobody asked for.
    Cue {
        tool: "export_multiple",
        any: &["separately", "individual", "each", "every"],
        with: &["export", "save", "bounce", "render"],
    },
    Cue {
        tool: "export_transcript",
        any: &["caption", "subtitle", "srt", "vtt", "txt", "plaintext"],
        with: &[],
    },
    // The format "plain text", without treating "text" alone as a cue.
    Cue {
        tool: "export_transcript",
        any: &["plain"],
        with: &["text"],
    },
    Cue {
        tool: "transcript_to_markers",
        any: &["chapter", "sentence"],
        with: &["cue", "timeline"],
    },
    // "remove the reverb from track 1", "turn the echo off".
    Cue {
        tool: "remove_effect",
        any: &[
            "remov", "delet", "drop", "strip", "kill", "clear", "rid", "off",
        ],
        with: EFFECT_WORDS,
    },
    // "a limiter on the master at -1 dB" (#460). The effect's own name
    // brings `limiter`, which limits one track; only `add_effect` with
    // scope "master" reaches the master bus, and nothing in the message is
    // a word of its name. A bus (#533) is the same: "a low-pass on the
    // drum bus" is `add_effect` with scope "bus". "bus" is three letters,
    // so it must be the whole word, and "business" is not a request.
    Cue {
        tool: "add_effect",
        any: &["master", "bus"],
        with: EFFECT_WORDS,
    },
    // "mute everything" or "unmute all the tracks": "mute" alone is in
    // [`GENERIC_TOKENS`], because "mute the second track" is `mute_track`.
    Cue {
        tool: "mute_all_tracks",
        any: &["all", "every", "everything"],
        with: &["mute", "unmute"],
    },
    // "add a wah-wah effect": the name match needs a word of four letters
    // or more, and "wah" is three.
    Cue {
        tool: "wah_wah",
        any: &["wah", "wahwah"],
        with: &[],
    },
    Cue {
        tool: "vocal_reduction",
        any: &["karaoke", "instrumental"],
        with: &[],
    },
    Cue {
        tool: "vocal_reduction",
        any: &["reduc", "remov", "delet", "isolat", "strip", "kill"],
        with: &["vocal"],
    },
];

// ---------------------------------------------------------------------
// Compaction
// ---------------------------------------------------------------------

/// A tool descriptor, written shorter: its description cut to the first
/// sentence and its `input_schema` compacted. Anything that is not a
/// descriptor-shaped object is returned as it was.
pub(crate) fn compact_tool(tool: &Value) -> Value {
    let Some(obj) = tool.as_object() else {
        return tool.clone();
    };
    let mut out = Map::new();
    for (key, value) in obj {
        let compacted = match (key.as_str(), value) {
            ("description", Value::String(d)) => Value::String(first_sentence(d)),
            ("input_schema", schema) => compact_schema(schema),
            _ => value.clone(),
        };
        out.insert(key.clone(), compacted);
    }
    Value::Object(out)
}

/// Keywords whose value maps a name to a schema. The names in these maps
/// are data (a property may be called `default`), so they are never
/// filtered, only their values are compacted.
const SCHEMA_MAPS: &[&str] = &["properties", "definitions", "$defs", "patternProperties"];

/// Keywords whose value is a list of schemas.
const SCHEMA_LISTS: &[&str] = &["oneOf", "anyOf", "allOf"];

/// Keywords the model can do without: they describe the schema, or hint a
/// value the description already gives.
const DROPPED_KEYWORDS: &[&str] = &["default", "examples", "title", "$comment", "$schema"];

fn compact_schema(node: &Value) -> Value {
    let Some(obj) = node.as_object() else {
        return node.clone();
    };
    let mut out = Map::new();
    for (key, value) in obj {
        let key_str = key.as_str();
        if DROPPED_KEYWORDS.contains(&key_str) {
            continue;
        }
        // Only the boolean `false`: it is what `object_schema` writes on
        // every tool and says nothing a model acts on. A schema there
        // would be a real constraint.
        if key_str == "additionalProperties" && value == &Value::Bool(false) {
            continue;
        }
        let compacted = match (key_str, value) {
            ("description", Value::String(d)) => Value::String(first_sentence(d)),
            ("items", Value::Array(list)) => {
                Value::Array(list.iter().map(compact_schema).collect())
            }
            ("items" | "additionalProperties" | "not" | "if" | "then" | "else", schema) => {
                compact_schema(schema)
            }
            (k, Value::Array(list)) if SCHEMA_LISTS.contains(&k) => {
                Value::Array(list.iter().map(compact_schema).collect())
            }
            (k, Value::Object(map)) if SCHEMA_MAPS.contains(&k) => Value::Object(
                map.iter()
                    .map(|(name, schema)| (name.clone(), compact_schema(schema)))
                    .collect(),
            ),
            _ => value.clone(),
        };
        out.insert(key.clone(), compacted);
    }
    Value::Object(out)
}

/// The first sentence of `text`, with runs of whitespace made single
/// spaces.
///
/// A sentence ends at a full stop followed by a space and then a capital
/// letter or a backtick. That is deliberately narrow: "e.g. -14 for
/// streaming", "i.e. the head" and "1.0 (default 1.5)" do not end one, and
/// a text with no such stop is returned whole.
pub(crate) fn first_sentence(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let bytes = text.as_bytes();
    for (i, _) in text.match_indices(". ") {
        let next = bytes.get(i + 2).copied().unwrap_or(0);
        if !(next.is_ascii_uppercase() || next == b'`') {
            continue;
        }
        let word_start = text[..i].rfind(' ').map_or(0, |p| p + 1);
        let word = text[word_start..i].to_ascii_lowercase();
        if word == "e.g" || word == "i.e" {
            continue;
        }
        return text[..=i].to_string();
    }
    text
}

// ---------------------------------------------------------------------
// Mentions
// ---------------------------------------------------------------------

/// The lowercase words of `text`, split on anything that cannot be part of
/// a tool name.
///
/// A word with an underscore in it is kept whole, so a tool's own name is
/// found by it, and unless it is a tool's name (`known`) it is also split
/// at the underscores. The second part is for a plan step, which names its
/// tool as the model wrote it: "add_reverb" is about a reverb, though no
/// tool is called that.
fn words_of(text: &str, known: &HashSet<&str>) -> Vec<String> {
    let lowered = text.to_ascii_lowercase();
    let mut words = Vec::new();
    for word in lowered
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
    {
        words.push(word.to_string());
        if word.contains('_') && !known.contains(word) {
            words.extend(
                word.split('_')
                    .filter(|part| !part.is_empty())
                    .map(str::to_string),
            );
        }
    }
    words
}

/// Whether `word` is, or begins, the cue word `cue`. A cue of three
/// letters or fewer ("eq", "off") must be the whole word.
fn is_cue_word(word: &str, cue: &str) -> bool {
    word == cue || (cue.len() >= 4 && word.starts_with(cue))
}

/// How early in the message a [`Cue`] is met: the position of its first
/// `any` word, provided its `with` condition holds.
fn cue_rank(cue: &Cue, words: &[String]) -> Option<usize> {
    let has = |list: &[&str]| words.iter().any(|w| list.iter().any(|c| is_cue_word(w, c)));
    if !cue.with.is_empty() && !has(cue.with) {
        return None;
    }
    words
        .iter()
        .position(|w| cue.any.iter().any(|c| is_cue_word(w, c)))
}

/// How early in the message `name` is mentioned: the position of the first
/// of `words` that names the tool, or `None` if none does.
///
/// A word names a tool when it is the tool's full name, or when it is, or
/// begins, or is the start of, one of the name's distinctive parts:
/// "reversed" names `reverse` and "labels" names `label`, while "reverb"
/// does not name `reverse`. Both sides must be four letters or more for
/// that, so `eq` and `gain` are matched only by their full names and "do"
/// matches nothing. A [`Cue`] can name the tool in other words.
fn mention_rank(name: &str, words: &[String]) -> Option<usize> {
    let tokens: Vec<&str> = name
        .split('_')
        .filter(|t| t.len() >= 4 && !GENERIC_TOKENS.contains(t))
        .collect();
    // A word with an underscore is a whole tool name or a step's name for
    // one: it is matched whole, and its parts are words of their own (see
    // `words_of`). Without that, "silence_region" would begin like
    // `truncate_silence`'s "silence" and bring in every tool that has it.
    let by_word = words.iter().position(|w| {
        w == name
            || (!w.contains('_')
                && w.len() >= 4
                && tokens
                    .iter()
                    .any(|t| w.starts_with(t) || t.starts_with(w.as_str())))
    });
    let by_cue = CUES
        .iter()
        .filter(|cue| cue.tool == name)
        .filter_map(|cue| cue_rank(cue, words))
        .min();
    by_word.into_iter().chain(by_cue).min()
}

/// The tools of `permitted` that `text` mentions, the first mentioned
/// first. `permitted` is sorted, so ties come out in name order.
fn mentioned<'a>(text: &str, permitted: &[&'a str], known: &HashSet<&str>) -> Vec<&'a str> {
    let words = words_of(text, known);
    let mut hits: Vec<(usize, &'a str)> = permitted
        .iter()
        .filter_map(|name| Some((mention_rank(name, &words)?, *name)))
        .collect();
    hits.sort();
    hits.into_iter().map(|(_, name)| name).collect()
}

/// Names written in backticks in `text`, which is how the system prompt
/// and an agent profile point at a tool.
fn backticked_names(text: &str) -> impl Iterator<Item = &str> {
    text.split('`').skip(1).step_by(2)
}

/// The tool names of the `tool_use` blocks in `conversation`, in the
/// order they were first called.
fn tools_called(conversation: &[Message]) -> Vec<&str> {
    let mut seen = HashSet::new();
    conversation
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|b| match b {
            ContentBlock::ToolUse { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .filter(|n| seen.insert(*n))
        .collect()
}

/// The text of the assistant's latest message that said anything. A step
/// that only made tool calls has none, and the proposal a "yes" answers is
/// in the one before it.
fn latest_assistant_text(conversation: &[Message]) -> String {
    conversation
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant)
        .map(message_text)
        .find(|text| !text.trim().is_empty())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------
// Selection
// ---------------------------------------------------------------------

fn name_of(tool: &Value) -> Option<&str> {
    tool.get("name").and_then(Value::as_str)
}

fn json_len(tool: &Value) -> usize {
    serde_json::to_string(tool).map_or(usize::MAX, |s| s.len())
}

/// Whether a tool's description says it does nothing in this build.
///
/// Takes the tool's schema (`{ name, description, input_schema }`). Shared
/// with the plan check, so what the slim tool set leaves out and what a
/// plan step is marked "unavailable" for cannot drift apart.
pub(crate) fn is_not_implemented(tool: &Value) -> bool {
    tool.get("description")
        .and_then(Value::as_str)
        .is_some_and(|d| d.trim_start().starts_with(NOT_IMPLEMENTED_MARKER))
}

/// Whether `name` is an MCP server's tool rather than a built-in one.
///
/// Every MCP wire name is `<server>__<tool>` (`mcp::namespaced_wire_name`
/// writes that, also when it has to shorten the name), and no built-in
/// name has a double underscore; a test holds the second half. The
/// selection is handed schemas and nothing else, so the name is all there
/// is to tell them apart by.
fn is_mcp_name(name: &str) -> bool {
    name.contains("__")
}

/// What stands between two names on the names line: one space. A tool name
/// has no space in it, so the line is as exact as with a comma and a space,
/// and every name costs a byte less. The tail of the line, ", and N more",
/// keeps its comma.
const NAME_SEPARATOR: char = ' ';

/// The fewest names in a row, sorted, that share a first word
/// (`generate_`) for the line to write them as `generate_{chirp,tone}`.
/// Fewer saves too little to be worth a name the model has to put
/// together.
const GROUP_MIN_RUN: usize = 5;

/// The names of the built-in tools as the line writes them: separated by
/// [`NAME_SEPARATOR`], and a run of [`GROUP_MIN_RUN`] or more that share a
/// first word, up to its first underscore, written once as
/// `prefix_{rest,rest}` (`generate_{chirp,click_track,dtmf,noise,tone}`).
/// `names` must be sorted, as [`SlimSelection::unsent`] is, so that a run
/// is every name with that first word and a group expands to exactly the
/// names it stands for: prefix, then each member. The model calls a tool by
/// its exact name, and a group is only that name cut in two; the tests
/// expand the line of the whole registry back to the registry.
fn compact_names(names: &[&str]) -> String {
    let first_word = |name: &str| name.split_once('_').map(|(word, _)| word.len());
    let mut out = String::new();
    let mut at = 0usize;
    while at < names.len() {
        let word = first_word(names[at]).map(|n| &names[at][..n]);
        let run = match word {
            Some(word) => names[at..]
                .iter()
                .take_while(|name| name.starts_with(word) && first_word(name) == Some(word.len()))
                .count(),
            None => 1,
        };
        if !out.is_empty() {
            out.push(NAME_SEPARATOR);
        }
        match word {
            Some(word) if run >= GROUP_MIN_RUN => {
                out.push_str(word);
                out.push_str("_{");
                let members: Vec<&str> = names[at..at + run]
                    .iter()
                    .map(|name| &name[word.len() + 1..])
                    .collect();
                out.push_str(&members.join(","));
                out.push('}');
                at += run;
            }
            _ => {
                out.push_str(names[at]);
                at += 1;
            }
        }
    }
    out
}

/// What a [`crate::ToolSet::Slim`] provider is sent for one turn.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SlimSelection {
    /// The tools to send, compacted, sorted by name.
    pub tools: Value,
    /// The permitted tools that can be used in this build but are not in
    /// `tools`, sorted by name: what [`SlimSelection::names_note`] lists.
    pub unsent: Vec<String>,
}

impl SlimSelection {
    /// The line to append to the system prompt so the model knows about the
    /// tools it was not sent, or `None` when it was sent all of them.
    ///
    /// Names only, separated by a space, with a long run that shares a first
    /// word written as `prefix_{a,b}` ([`compact_names`]). The built-in tools
    /// come first and are all listed; the
    /// MCP tools follow, in name order, for as long as the line stays
    /// within [`SLIM_NAMES_BUDGET_BYTES`], and "and N more" counts the MCP
    /// tools left out. The built-ins go first because an MCP name can sort
    /// ahead of any of them: a cap that walked [`SlimSelection::unsent`]
    /// in name order would cut the built-in tools that sort late to make
    /// room for MCP tools the user may never use. That the built-ins fit
    /// the budget with room to spare is a test's to keep.
    ///
    /// Built from [`SlimSelection::unsent`] alone, so it is as stable as
    /// the selection is: the same within a turn, which keeps the prompt a
    /// local server has processed valid from one round trip to the next.
    pub(crate) fn names_note(&self) -> Option<String> {
        if self.unsent.is_empty() {
            return None;
        }
        let (mcp, builtin): (Vec<&str>, Vec<&str>) = self
            .unsent
            .iter()
            .map(String::as_str)
            .partition(|name| is_mcp_name(name));
        let mut listed = compact_names(&builtin);
        let mut shown = 0usize;
        for name in &mcp {
            let separator = usize::from(!listed.is_empty());
            if listed.len() + separator + name.len() > SLIM_NAMES_BUDGET_BYTES {
                break;
            }
            if separator > 0 {
                listed.push(NAME_SEPARATOR);
            }
            listed.push_str(name);
            shown += 1;
        }
        let more = mcp.len() - shown;
        if more > 0 {
            if !listed.is_empty() {
                listed.push_str(", ");
            }
            listed.push_str(&format!("and {more} more"));
        }
        Some(format!(
            "More tools you can call by exact name (schemas omitted; invalid calls \
             return errors): {listed}."
        ))
    }
}

/// The tools to send a [`crate::ToolSet::Slim`] provider this turn.
///
/// `available` is the tool list as it stands after the whitelist, an array
/// of Anthropic-shaped descriptors; nothing outside it is ever returned.
/// `user_text` is this turn's message, `prompt_parts` the parts of the
/// system prompt that can point at tools, and `conversation` the history,
/// which the assistant's latest message, the user's earlier messages and
/// the tools already called are read from. See the module docs for the
/// order.
///
/// The tools are sorted by name, so they do not depend on the dispatcher's
/// order, and the same inputs give the same bytes.
///
/// `pinned` are tools that are sent if they are permitted, whatever the
/// message names and outside `budget` ([`PINNED_WHEN_BLOCK_CUT`] when the
/// session block was cut, none otherwise).
///
/// `budget` is the most the compacted descriptors of the other tools may add up to:
/// [`SLIM_TOOLS_BUDGET_BYTES`], less what the turn's session block takes
/// past its allowance ([`slim_tools_budget`]).
pub(crate) fn slim_tool_schemas(
    available: Value,
    user_text: &str,
    prompt_parts: &[&str],
    conversation: &[Message],
    pinned: &[&str],
    budget: usize,
) -> SlimSelection {
    let Some(list) = available.as_array() else {
        return SlimSelection {
            tools: available,
            unsent: Vec::new(),
        };
    };
    let mut compacted: Vec<(String, Value, usize)> = list
        .iter()
        .filter(|tool| !is_not_implemented(tool))
        .filter_map(|tool| {
            let name = name_of(tool)?.to_string();
            let tool = compact_tool(tool);
            let size = json_len(&tool);
            Some((name, tool, size))
        })
        .collect();
    compacted.sort_by(|a, b| a.0.cmp(&b.0));
    compacted.dedup_by(|a, b| a.0 == b.0);

    let total: usize = compacted.iter().map(|(_, _, size)| size).sum();
    if total <= budget {
        return SlimSelection {
            tools: Value::Array(compacted.into_iter().map(|(_, tool, _)| tool).collect()),
            unsent: Vec::new(),
        };
    }

    let priority: Vec<String> = {
        let permitted: Vec<&str> = compacted.iter().map(|(name, _, _)| name.as_str()).collect();
        let known: HashSet<&str> = permitted.iter().copied().collect();

        // The tools the message names, the first mentioned first: when more
        // are named than fit, it is the ones asked for first that are kept.
        let named_in_message = mentioned(user_text, &permitted, &known);
        let core = SLIM_CORE_TOOLS.iter().copied();
        // What the assistant last said, for a reply that is only "yes".
        let named_by_assistant =
            mentioned(&latest_assistant_text(conversation), &permitted, &known);
        let named_in_prompt = prompt_parts.iter().flat_map(|p| backticked_names(p));
        let called = tools_called(conversation);
        // Tools the user named in earlier messages, the latest message
        // first. The current message is among them and is already ranked
        // above, which a repeat does not change.
        let named_before: Vec<&str> = conversation
            .iter()
            .rev()
            .filter(|m| m.role == Role::User)
            .flat_map(|m| mentioned(&message_text(m), &permitted, &known))
            .collect();

        named_in_message
            .into_iter()
            .chain(core)
            .chain(named_by_assistant)
            .chain(named_in_prompt)
            .chain(called)
            .chain(named_before)
            .map(str::to_string)
            .collect()
    };

    // Pinned tools first and free of the budget: only those the turn
    // permits, which are the ones in `compacted`.
    let mut chosen: HashSet<String> = pinned
        .iter()
        .filter(|name| compacted.iter().any(|(n, _, _)| n == *name))
        .map(|name| (*name).to_string())
        .collect();
    let mut used = 0usize;
    for name in priority {
        if chosen.contains(&name) {
            continue;
        }
        let Some((_, _, size)) = compacted.iter().find(|(n, _, _)| *n == name) else {
            continue; // Not permitted this turn, or not a tool at all.
        };
        // A tool that would not fit is skipped, not the end of the list:
        // a smaller one further down may.
        if used + size <= budget {
            used += size;
            chosen.insert(name);
        }
    }

    let (sent, unsent): (Vec<_>, Vec<_>) = compacted
        .into_iter()
        .partition(|(name, _, _)| chosen.contains(name));
    SlimSelection {
        tools: Value::Array(sent.into_iter().map(|(_, tool, _)| tool).collect()),
        unsent: unsent.into_iter().map(|(name, _, _)| name).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tools::ToolDispatcher;

    // -----------------------------------------------------------------
    // Fixtures
    // -----------------------------------------------------------------

    /// The room the built-in names must leave in the names line for MCP
    /// names: about sixteen tools of an ordinary server.
    const MCP_ROOM_BYTES: usize = 400;

    fn all_tools() -> Value {
        ToolDispatcher::default_dispatcher().tool_schemas()
    }

    fn names(tools: &Value) -> Vec<String> {
        tools
            .as_array()
            .expect("an array")
            .iter()
            .map(|t| t["name"].as_str().expect("a name").to_string())
            .collect()
    }

    fn core() -> Vec<String> {
        SLIM_CORE_TOOLS.iter().map(|s| s.to_string()).collect()
    }

    /// Just the tools of a selection, for the tests that read nothing else.
    fn slim_tools(
        available: Value,
        user_text: &str,
        prompt_parts: &[&str],
        conversation: &[Message],
    ) -> Value {
        slim_tool_schemas(
            available,
            user_text,
            prompt_parts,
            conversation,
            &[],
            SLIM_TOOLS_BUDGET_BYTES,
        )
        .tools
    }

    /// The whole selection, for `text` with the whole registry permitted.
    fn selection_for(text: &str, conversation: &[Message]) -> SlimSelection {
        slim_tool_schemas(
            all_tools(),
            text,
            &[],
            conversation,
            &[],
            SLIM_TOOLS_BUDGET_BYTES,
        )
    }

    /// A message by the user.
    fn user_said(text: &str) -> Message {
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    /// A message by the model that only spoke.
    fn assistant_said(text: &str) -> Message {
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    /// What a Slim provider is sent for `text`, with the whole registry
    /// permitted, no prompt text pointing at tools and no history.
    fn sent_for(text: &str) -> Vec<String> {
        names(&slim_tools(all_tools(), text, &[], &[]))
    }

    /// A message by the model that called `tool`.
    fn assistant_called(tool: &str) -> Message {
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                extra_content: None,
                id: "call_1".into(),
                name: tool.into(),
                input: json!({}),
            }],
        }
    }

    /// A tool whose JSON is about `size` bytes.
    fn padded_tool(name: &str, size: usize) -> Value {
        let base = json!({
            "name": name,
            "description": "",
            "input_schema": { "type": "object", "properties": {} },
        });
        let pad = size.saturating_sub(json_len(&base));
        json!({
            "name": name,
            "description": "x".repeat(pad),
            "input_schema": { "type": "object", "properties": {} },
        })
    }

    // -----------------------------------------------------------------
    // The core
    // -----------------------------------------------------------------

    /// A cue names its tool by string, so a renamed or removed tool leaves
    /// a cue that can never fire and that nothing reports (#1388).
    #[test]
    fn every_cue_names_a_registered_tool() {
        let registered = names(&all_tools());
        for cue in CUES {
            assert!(
                registered.iter().any(|r| r == cue.tool),
                "a CUES entry names {} but no such tool is registered",
                cue.tool
            );
            assert!(
                !cue.any.is_empty(),
                "the CUES entry for {} has no words to fire on",
                cue.tool
            );
        }
    }

    /// The core is always sent, so a cue for a core tool adds nothing but a
    /// second place that names it.
    #[test]
    fn no_cue_points_at_a_core_tool() {
        for cue in CUES {
            assert!(
                !SLIM_CORE_TOOLS.contains(&cue.tool),
                "{} is in SLIM_CORE_TOOLS and also has a CUES entry",
                cue.tool
            );
        }
    }

    #[test]
    fn every_core_tool_is_registered() {
        let registered = names(&all_tools());
        for name in SLIM_CORE_TOOLS {
            assert!(
                registered.iter().any(|r| r == name),
                "{name} is in SLIM_CORE_TOOLS but no such tool is registered"
            );
        }
    }

    #[test]
    fn the_core_is_alphabetical_and_has_no_repeats() {
        let mut sorted = SLIM_CORE_TOOLS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, SLIM_CORE_TOOLS);
    }

    #[test]
    fn the_core_alone_compacts_to_at_most_6000_bytes() {
        let total: usize = all_tools()
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| SLIM_CORE_TOOLS.contains(&t["name"].as_str().unwrap()))
            .map(|t| json_len(&compact_tool(t)))
            .sum();
        assert!(
            total <= 6_000,
            "the core compacts to {total} B, leaving {} B of the {SLIM_TOOLS_BUDGET_BYTES} B budget \
             for tools a message names. Trim the core rather than raising the number.",
            SLIM_TOOLS_BUDGET_BYTES.saturating_sub(total)
        );
    }

    // -----------------------------------------------------------------
    // The budget the session block leaves (#573)
    // -----------------------------------------------------------------

    /// A block no longer than a one-track session's leaves the budget as it
    /// was set; past that, each byte of the block is a byte off the tools.
    #[test]
    fn the_session_block_takes_its_room_from_the_tools_past_its_allowance() {
        assert_eq!(slim_tools_budget(0), SLIM_TOOLS_BUDGET_BYTES);
        assert_eq!(
            slim_tools_budget(SLIM_SESSION_ALLOWANCE_BYTES),
            SLIM_TOOLS_BUDGET_BYTES
        );
        assert_eq!(
            slim_tools_budget(SLIM_SESSION_ALLOWANCE_BYTES + 700),
            SLIM_TOOLS_BUDGET_BYTES - 700
        );
        // The block a one-track session renders is within the allowance, so
        // the request every other test here measures is unchanged.
        let one_track = crate::session_context::render_block_within(
            &crate::session_context::SessionContext {
                head: Some("a".repeat(64)),
                tracks: vec![crate::session_context::TrackBrief {
                    name: "voice".into(),
                    clips: vec![(0.0, 30.0)],
                    gain_db: 0.0,
                    pan: 0.0,
                    muted: false,
                    soloed: false,
                    effects: vec![],
                }],
                ..Default::default()
            },
            crate::session_context::SLIM_SESSION_BLOCK_MAX_BYTES,
            "",
        );
        assert!(
            one_track.len() <= SLIM_SESSION_ALLOWANCE_BYTES,
            "a one-track block is {} B",
            one_track.len()
        );
    }

    /// With the block at its cap a message that names nothing still gets
    /// the whole core: what a big session costs is tools from the end of the
    /// order of priority, never the edits a plain message relies on.
    #[test]
    fn the_core_is_still_sent_with_the_session_block_at_its_cap() {
        let budget = slim_tools_budget(crate::session_context::SLIM_SESSION_BLOCK_MAX_BYTES);
        // The core's own cap, which `the_core_alone_compacts_to_at_most_6000_bytes`
        // holds it to.
        assert!(budget >= 6_000, "{budget} B is less than the core may take");

        // A block at its cap is a cut block, so `list_session` is pinned
        // ahead of the core (#618): the core must fit beside it.
        let sent = names(
            &slim_tool_schemas(
                all_tools(),
                "Make track 0 louder by 6 dB.",
                &[],
                &[],
                PINNED_WHEN_BLOCK_CUT,
                budget,
            )
            .tools,
        );
        for name in SLIM_CORE_TOOLS.iter().chain(PINNED_WHEN_BLOCK_CUT) {
            assert!(sent.iter().any(|s| s == name), "{name} dropped: {sent:?}");
        }
    }

    /// A block that cut a list names `list_session`, so the tool is sent
    /// ahead of everything the message names: a message that names a dozen
    /// tools cannot push it out. Without the pin it is one of the names the
    /// model can call by exact name, and not sent (#618).
    #[test]
    fn a_pinned_tool_is_sent_first_whatever_the_message_names() {
        let text = "add reverb, echo, tremolo, phaser and distortion, pitch shift it, time \
                    stretch it, reverse it, add a noise gate, a stereo widener and a de-esser";
        let budget = slim_tools_budget(crate::session_context::SLIM_SESSION_BLOCK_MAX_BYTES);

        let pinned = slim_tool_schemas(all_tools(), text, &[], &[], PINNED_WHEN_BLOCK_CUT, budget);
        assert!(names(&pinned.tools).contains(&"list_session".to_string()));
        assert!(!pinned.unsent.contains(&"list_session".to_string()));
        // What the message named first is still sent.
        assert!(names(&pinned.tools).contains(&"reverb".to_string()));

        let plain = slim_tool_schemas(all_tools(), text, &[], &[], &[], budget);
        assert!(!names(&plain.tools).contains(&"list_session".to_string()));
        assert!(plain.unsent.contains(&"list_session".to_string()));
        assert!(plain.names_note().unwrap().contains("list_session"));

        // It is outside the budget: everything else is what it was without
        // it, so pinning it takes no tool from the message or the core.
        let mut expected = names(&plain.tools);
        expected.push("list_session".to_string());
        expected.sort();
        assert_eq!(names(&pinned.tools), expected);
    }

    /// Pinning is a priority, not a permission: a tool the turn does not
    /// permit (an agent profile's whitelist, the Capabilities menu) is not
    /// brought back by it.
    #[test]
    fn a_pinned_tool_the_turn_does_not_permit_is_not_sent_or_named() {
        let without: Vec<Value> = all_tools()
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["name"] != "list_session")
            .cloned()
            .collect();

        let selection = slim_tool_schemas(
            Value::Array(without),
            "make it louder",
            &[],
            &[],
            PINNED_WHEN_BLOCK_CUT,
            slim_tools_budget(crate::session_context::SLIM_SESSION_BLOCK_MAX_BYTES),
        );

        assert!(!names(&selection.tools).contains(&"list_session".to_string()));
        assert!(!selection.unsent.contains(&"list_session".to_string()));
    }

    /// The pinned tool exists, reads only, and is registered under the name
    /// the cut lines give.
    #[test]
    fn the_pinned_tools_are_registered_and_read_only() {
        let dispatcher = ToolDispatcher::default_dispatcher();
        for name in PINNED_WHEN_BLOCK_CUT {
            let tool = dispatcher
                .get(name)
                .unwrap_or_else(|| panic!("{name} is not a registered tool"));
            assert!(!tool.mutates(), "{name} must be read-only");
        }
    }

    /// A smaller budget drops tools from the end of the order of priority,
    /// so the first tool a message names is the last to go, and every tool
    /// left out is still named in the names line.
    #[test]
    fn a_smaller_budget_drops_from_the_end_of_the_priority() {
        let text = "add reverb, echo, tremolo, phaser and distortion";
        let full = slim_tool_schemas(all_tools(), text, &[], &[], &[], SLIM_TOOLS_BUDGET_BYTES);
        let small = slim_tool_schemas(
            all_tools(),
            text,
            &[],
            &[],
            &[],
            slim_tools_budget(crate::session_context::SLIM_SESSION_BLOCK_MAX_BYTES),
        );
        let (full_names, small_names) = (names(&full.tools), names(&small.tools));

        assert!(small_names.len() < full_names.len(), "{small_names:?}");
        assert!(
            small_names.iter().all(|n| full_names.contains(n)),
            "a smaller budget brought in {small_names:?} over {full_names:?}"
        );
        assert!(small_names.iter().any(|n| n == "reverb"), "{small_names:?}");
        let note = small.names_note().expect("some tools were left out");
        let listed = line_words(&note);
        for dropped in full_names.iter().filter(|n| !small_names.contains(n)) {
            assert!(listed.contains(dropped.as_str()), "{dropped} not in {note}");
        }
    }

    // -----------------------------------------------------------------
    // Selection
    // -----------------------------------------------------------------

    #[test]
    fn a_plain_request_gets_exactly_the_core() {
        for text in [
            "Make track 0 louder by 6 dB.",
            "cut the first 10 seconds",
            "fade out the end",
            "mute the second track",
            "pan it left",
            "undo that",
            "export it as an mp3",
            "what is the tempo?",
            "do it",
        ] {
            assert_eq!(sent_for(text), core(), "for {text:?}");
        }
    }

    #[test]
    fn a_tool_the_message_names_is_sent() {
        for (text, wanted) in [
            ("add some reverb", "reverb"),
            ("pitch it up", "pitch_shift"),
            ("time_stretch track 1", "time_stretch"),
            ("play it reversed", "reverse"),
            ("put an echo on it", "echo"),
            ("remove the silences", "silence_region"),
            ("add labels", "label"),
            ("mute all the tracks", "mute_all_tracks"),
            ("unmute everything", "mute_all_tracks"),
            ("mute every track but the vocals", "mute_all_tracks"),
            ("add a wah-wah effect", "wah_wah"),
            ("put some wah on the guitar", "wah_wah"),
        ] {
            let sent = sent_for(text);
            assert!(
                sent.iter().any(|n| n == wanted),
                "{text:?} should send {wanted}: {sent:?}"
            );
            for core_tool in SLIM_CORE_TOOLS {
                assert!(
                    sent.iter().any(|n| n == core_tool),
                    "{text:?} lost the core tool {core_tool}"
                );
            }
        }
    }

    #[test]
    fn a_word_that_only_looks_like_a_tool_name_sends_nothing() {
        // "reverb" begins like "reverse"; "tone" is only a word of the
        // name `generate_tone` when it stands alone; two-letter words
        // match nothing.
        let sent = sent_for("add reverb");
        assert!(sent.iter().any(|n| n == "reverb"));
        assert!(!sent.iter().any(|n| n == "reverse"), "{sent:?}");
        assert_eq!(sent_for("be it so, no go"), core());
    }

    #[test]
    fn generic_words_add_nothing() {
        for text in [
            "remove the region on this track",
            "apply a change to this part",
            "create a new session node",
            "what is the high range, the final time",
            "this text is fine",
            "this sentence is fine",
            "this chapter is fine",
        ] {
            assert_eq!(sent_for(text), core(), "for {text:?}");
        }
    }

    #[test]
    fn the_tool_mentioned_first_wins_when_not_all_fit() {
        let all = names(&all_tools());
        let non_core: Vec<&String> = all
            .iter()
            .filter(|n| !SLIM_CORE_TOOLS.contains(&n.as_str()))
            .collect();
        // Every non-core tool's own name, `reverb` first: far more than
        // the budget has room for.
        let mut text = String::from("reverb");
        for n in &non_core {
            text.push(' ');
            text.push_str(n);
        }
        let sent = slim_tools(all_tools(), &text, &[], &[]);
        let total: usize = sent.as_array().unwrap().iter().map(json_len).sum();
        assert!(
            total <= SLIM_TOOLS_BUDGET_BYTES,
            "{total} B is over the {SLIM_TOOLS_BUDGET_BYTES} B budget"
        );
        let sent = names(&sent);
        assert!(sent.iter().any(|n| n == "reverb"), "{sent:?}");
        assert!(
            sent.len() < all.len(),
            "naming everything must not send everything"
        );
    }

    #[test]
    fn the_budget_caps_the_set_and_prefers_named_tools_to_the_core() {
        // Three 3,000-byte tools: named first, then core, then the rest.
        let available = Value::Array(vec![
            padded_tool("gain", 3_000),
            padded_tool("fade", 3_000),
            padded_tool("zzz_named", 3_000),
            padded_tool("zzz_other", 3_000),
        ]);
        let sent = names(&slim_tools(available, "use zzz_named", &[], &[]));
        assert_eq!(
            sent,
            vec!["fade", "zzz_named"],
            "named first, then the core"
        );
    }

    #[test]
    fn a_tool_too_big_to_fit_is_skipped_and_a_smaller_one_after_it_is_kept() {
        let available = Value::Array(vec![
            padded_tool("gain", 5_000),
            padded_tool("fade", 4_000),
            padded_tool("eq", 1_000),
        ]);
        // Priority is core order: eq, fade, gain. eq (1,000) and fade
        // (4,000) fit; gain (5,000) would make 10,000 and is skipped.
        let sent = names(&slim_tools(available, "", &[], &[]));
        assert_eq!(sent, vec!["eq", "fade"]);
    }

    #[test]
    fn a_small_whitelist_is_sent_whole() {
        // Five tools nowhere near the core: a profile that allows only
        // these gets these, not the core, and the model is not told of
        // tools it cannot use.
        let all = all_tools();
        let five = ["reverb", "echo", "tremolo", "phaser", "distortion"];
        let available = Value::Array(
            all.as_array()
                .unwrap()
                .iter()
                .filter(|t| five.contains(&t["name"].as_str().unwrap()))
                .cloned()
                .collect(),
        );
        let sent = names(&slim_tools(available, "make it louder", &[], &[]));
        assert_eq!(
            sent,
            vec!["distortion", "echo", "phaser", "reverb", "tremolo"]
        );
    }

    #[test]
    fn a_disabled_core_tool_is_never_sent() {
        let all = all_tools();
        let available = Value::Array(
            all.as_array()
                .unwrap()
                .iter()
                .filter(|t| t["name"] != "gain" && t["name"] != "reverb")
                .cloned()
                .collect(),
        );
        // `gain` is core and `reverb` is named, but neither is permitted.
        let sent = names(&slim_tools(
            available,
            "add reverb and gain",
            &["`gain` and `reverb` are good"],
            &[assistant_called("gain")],
        ));
        assert!(
            !sent.iter().any(|n| n == "gain" || n == "reverb"),
            "{sent:?}"
        );
        assert!(sent.iter().any(|n| n == "fade"));
    }

    #[test]
    fn a_backticked_prompt_name_is_sent_and_a_plain_word_is_not() {
        let backticked = names(&slim_tools(
            all_tools(),
            "hello",
            &["Prefer `time_stretch` over resampling."],
            &[],
        ));
        assert!(
            backticked.iter().any(|n| n == "time_stretch"),
            "{backticked:?}"
        );

        let plain = names(&slim_tools(
            all_tools(),
            "hello",
            &["Prefer reverse over resampling."],
            &[],
        ));
        assert!(!plain.iter().any(|n| n == "reverse"), "{plain:?}");
    }

    #[test]
    fn a_tool_called_earlier_stays() {
        let history = [assistant_called("echo")];
        let sent = names(&slim_tools(all_tools(), "now louder", &[], &history));
        assert!(sent.iter().any(|n| n == "echo"), "{sent:?}");

        // A call to something that is not a tool at all changes nothing.
        let history = [assistant_called("no_such_tool")];
        let sent = names(&slim_tools(all_tools(), "now louder", &[], &history));
        assert_eq!(sent, core());
    }

    #[test]
    fn the_result_is_sorted_and_does_not_depend_on_the_input_order() {
        let forward = slim_tools(all_tools(), "add reverb and echo", &[], &[]);
        let mut reversed_input = all_tools().as_array().unwrap().clone();
        reversed_input.reverse();
        let backward = slim_tools(
            Value::Array(reversed_input),
            "add reverb and echo",
            &[],
            &[],
        );
        assert_eq!(forward, backward);
        let sent = names(&forward);
        let mut sorted = sent.clone();
        sorted.sort();
        assert_eq!(sent, sorted);
    }

    #[test]
    fn a_non_array_is_returned_as_it_was() {
        assert_eq!(
            slim_tools(json!({"not": "a list"}), "x", &[], &[]),
            json!({"not": "a list"})
        );
    }

    // -----------------------------------------------------------------
    // What people say instead of a name
    // -----------------------------------------------------------------

    #[test]
    fn a_message_reaches_a_tool_by_what_people_say_for_it() {
        for (text, wanted) in [
            ("remove the reverb from track 1", "remove_effect"),
            ("take the echo off", "remove_effect"),
            ("delete the compressor", "remove_effect"),
            ("make the vocals less harsh", "de_esser"),
            ("the s sounds are sibilant", "de_esser"),
            ("export each track separately", "export_multiple"),
            ("save every track as its own file", "export_multiple"),
            ("export each region as its own file", "export_multiple"),
            ("save captions as SRT", "export_transcript"),
            ("save subtitles as VTT", "export_transcript"),
            ("save it as TXT", "export_transcript"),
            ("save it as plaintext", "export_transcript"),
            (
                "turn spoken chapters into timeline cues",
                "transcript_to_markers",
            ),
            ("put each sentence on the timeline", "transcript_to_markers"),
            ("save it as plain text", "export_transcript"),
            ("remove the vocals", "vocal_reduction"),
            ("make a karaoke version", "vocal_reduction"),
            ("put a limiter on the master at -1 dB", "add_effect"),
            ("a limiter on the master bus", "add_effect"),
            ("compress the master a little", "add_effect"),
            ("add a low-pass filter to the master", "add_effect"),
            ("put a limiter on the drum bus", "add_effect"),
            ("a high-pass filter on the Drums bus", "add_effect"),
        ] {
            let sent = sent_for(text);
            assert!(
                sent.iter().any(|n| n == wanted),
                "{text:?} should send {wanted}: {sent:?}"
            );
        }
    }

    /// `find_markers`, `edit_markers` and `delete_markers` (#766) begin
    /// with verbs every message uses ("delete the first five seconds",
    /// "make an edit at 10 s", "find the loudest part"). Only the word
    /// "marker" names them, so the verbs alone send none of the five
    /// (`edit_at_markers`, #766 item 2, with them: its "at" is no more a
    /// name than the verbs are).
    #[test]
    fn a_plain_verb_does_not_send_the_marker_tools() {
        let marker_tools = [
            "find_markers",
            "add_markers",
            "edit_markers",
            "delete_markers",
            "edit_at_markers",
        ];
        for text in [
            "delete the first five seconds of track 1",
            "make an edit at 10 s",
            "find the loudest part",
        ] {
            let sent = sent_for(text);
            let wrongly: Vec<_> = marker_tools
                .iter()
                .filter(|t| sent.iter().any(|n| n == *t))
                .collect();
            assert!(
                wrongly.is_empty(),
                "{text:?} names no marker, yet sent {wrongly:?}"
            );
        }
        for text in [
            "find the marker called intro",
            "rename my markers",
            "mark the chorus",
        ] {
            let sent = sent_for(text);
            for t in marker_tools {
                assert!(
                    sent.iter().any(|n| n == t),
                    "{text:?} should send {t}: {sent:?}"
                );
            }
        }
    }

    /// "Master" with no effect in the message, or an effect with no
    /// master, is not a request for a master-bus effect. The effect alone
    /// reaches its own tool; the master alone reaches nothing.
    #[test]
    fn the_master_cue_needs_an_effect_and_an_effect_needs_the_master() {
        for text in [
            "who mastered this song",
            "the master looks fine",
            "the reverb is lovely",
            "fix each typo in the notes",
            // The bus half of the cue: a bus with no effect, an effect
            // with no bus, and a word that only starts with "bus".
            "the bus is late",
            "my business wants a limiter at -1 dB",
        ] {
            let sent = sent_for(text);
            assert!(
                !sent.iter().any(|n| n == "add_effect"),
                "{text:?} must not send add_effect: {sent:?}"
            );
        }
    }

    #[test]
    fn a_cue_needs_its_other_half() {
        // Each of these has half of a cue and no more: a removal word with
        // no effect, an effect with no removal word, "each" with no export.
        for text in [
            "remove the silences",
            "remove the region on this track",
            "the reverb is lovely",
            "fix each typo in the notes",
            "export it as an mp3",
        ] {
            let sent = sent_for(text);
            for not_wanted in ["remove_effect", "export_multiple"] {
                assert!(
                    !sent.iter().any(|n| n == not_wanted),
                    "{text:?} must not send {not_wanted}: {sent:?}"
                );
            }
        }
    }

    #[test]
    fn talking_about_the_voice_or_noise_does_not_send_the_tool_that_removes_it() {
        for text in [
            "make the vocals less harsh",
            "the vocals are too quiet",
            "do some noise reduction",
        ] {
            let sent = sent_for(text);
            assert!(
                !sent.iter().any(|n| n == "vocal_reduction"),
                "{text:?} sent vocal_reduction: {sent:?}"
            );
        }
    }

    #[test]
    fn a_plan_step_named_as_the_model_wrote_it_matches_by_its_parts() {
        let sent = sent_for("add_reverb");
        assert!(sent.iter().any(|n| n == "reverb"), "{sent:?}");

        // A real tool name is not split: `silence_region` is not also
        // every other tool with "silence" in its name.
        let sent = sent_for("silence_region");
        assert!(sent.iter().any(|n| n == "silence_region"), "{sent:?}");
        assert!(!sent.iter().any(|n| n == "truncate_silence"), "{sent:?}");
    }

    // -----------------------------------------------------------------
    // Not implemented, and the names line
    // -----------------------------------------------------------------

    /// A tool that does nothing in this build, as the marker spells it. No
    /// registered tool is one now (`separate_stems` works, #385), but the
    /// rule is for any that says so, an MCP server's included, so the tests
    /// add one.
    fn a_stub() -> Value {
        json!({
            "name": "stub_tool",
            "description": "NOT IMPLEMENTED IN THIS BUILD. Would split a track in two.",
            "input_schema": { "type": "object" },
        })
    }

    #[test]
    fn a_tool_that_says_it_is_not_implemented_is_never_selected_or_listed() {
        let mut registry = all_tools();
        registry.as_array_mut().unwrap().push(a_stub());
        for text in [
            "export each track separately",
            "separate the stems",
            "transcribe the interview",
            "stub_tool transcribe",
            "run the stub tool on track 1",
        ] {
            let selection = slim_tool_schemas(
                registry.clone(),
                text,
                &[],
                &[],
                &[],
                SLIM_TOOLS_BUDGET_BYTES,
            );
            let sent = names(&selection.tools);
            assert!(
                !sent.iter().any(|n| n == "stub_tool"),
                "{text:?} sent the stub: {sent:?}"
            );
            assert!(
                !selection.unsent.iter().any(|n| n == "stub_tool"),
                "{text:?} lists the stub as callable: {:?}",
                selection.unsent
            );
        }
    }

    /// `separate_stems` runs now (#385): a small model is offered it like any
    /// other tool, sent when the message names it and listed by name when it
    /// does not.
    #[test]
    fn separate_stems_is_offered_to_a_small_model() {
        let selection = selection_for("separate the stems of track 1", &[]);
        let sent = names(&selection.tools);
        assert!(sent.iter().any(|n| n == "separate_stems"), "{sent:?}");
        let selection = selection_for("make it louder", &[]);
        assert!(
            selection.unsent.iter().any(|n| n == "separate_stems"),
            "{:?}",
            selection.unsent
        );
    }

    /// `transcribe`, and the tools that work on its transcript, run now
    /// (#384), so a small model is offered them like any other: sent when the
    /// message names them, listed by name when it does not.
    #[test]
    fn the_transcript_tools_are_offered_to_a_small_model() {
        let transcript_tools = ["transcribe", "cut_words", "remove_fillers"];
        let selection = selection_for("transcribe track 1, then remove the ums", &[]);
        let sent = names(&selection.tools);
        assert!(sent.iter().any(|n| n == "transcribe"), "{sent:?}");
        for tool in transcript_tools {
            let offered =
                sent.iter().any(|n| n == tool) || selection.unsent.iter().any(|n| n == tool);
            assert!(offered, "{tool} is neither sent nor listed: {sent:?}");
        }
        // And one that has nothing to do with them still lists them by name.
        let selection = selection_for("make it louder", &[]);
        for tool in transcript_tools {
            assert!(
                selection.unsent.iter().any(|n| n == tool),
                "{tool} is neither sent nor named for an unrelated message: {:?}",
                selection.unsent
            );
        }
    }

    /// The marker is read off the tools' own descriptions, so it is only as
    /// good as those descriptions. Two readers depend on it: the slim set
    /// above, and the plan check, which marks a plan step naming such a tool
    /// "unavailable" (#482). This is the check that the stub still carries
    /// it, and that a working tool does not: either way the other half of
    /// the pair is wrong. No registered tool is a stub now (#385 made the last
    /// one work), so this holds the reader to a stub of its own, and the
    /// registry to having none.
    #[test]
    fn the_marker_reads_a_stub_and_no_registered_tool_is_one() {
        assert!(is_not_implemented(&a_stub()), "the marker is not read");
        let registry = all_tools();
        let flagged: Vec<&str> = registry
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| is_not_implemented(t))
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(
            flagged.is_empty(),
            "{flagged:?} read as not implemented: a tool that works must not say it does not"
        );
        for working in ["separate_stems", "transcribe", "analyze_track", "reverse"] {
            assert!(names(&registry).iter().any(|n| n == working), "{working}");
        }
    }

    /// `duck_under_speech` reads the transcript when there is one, but with
    /// `voice_tracks` it keys on a track's audio and needs none, so a small
    /// model is offered it with or without a transcript.
    #[test]
    fn duck_under_speech_is_offered_to_a_small_model_because_it_needs_no_transcript() {
        for text in ["duck the music under the speech", "duck_under_speech"] {
            let selection = selection_for(text, &[]);
            let sent = names(&selection.tools);
            assert!(
                sent.iter().any(|n| n == "duck_under_speech"),
                "{text:?} did not send duck_under_speech: {sent:?}"
            );
            assert!(
                !selection.unsent.iter().any(|n| n == "duck_under_speech"),
                "{text:?} lists duck_under_speech as callable though it was sent: {:?}",
                selection.unsent
            );
        }
        // The slim set keeps the first sentence of a parameter's description
        // only, so that sentence has to say when `voice_tracks` is needed.
        let selection = selection_for("duck the music under the speech", &[]);
        let duck = selection
            .tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| name_of(t) == Some("duck_under_speech"))
            .expect("duck_under_speech was sent");
        let voice_tracks = duck["input_schema"]["properties"]["voice_tracks"]["description"]
            .as_str()
            .expect("voice_tracks has a description");
        assert!(
            voice_tracks.contains("no transcript"),
            "the first sentence of voice_tracks must say it is needed when there is no \
             transcript, or a small model never learns it: {voice_tracks:?}"
        );
        // A message that has nothing to do with it still lists it by name,
        // so the model knows it exists.
        let selection = selection_for("make it louder", &[]);
        assert!(
            selection.unsent.iter().any(|n| n == "duck_under_speech"),
            "duck_under_speech is neither sent nor named for an unrelated message: {:?}",
            selection.unsent
        );
    }

    /// The slim set keeps a description's first sentence, so the table of
    /// effect parameter names (#579) has to be inside it. A small model is
    /// the likeliest to guess `gain_db`, and it is the one that would lose
    /// the table if the sentence ended before it.
    #[test]
    fn the_slim_set_keeps_every_effect_parameter_name_of_the_params_tables() {
        use audio_engine::effect_chain::{params_of, streamable_kinds};

        let selection = selection_for("add_effect, set_effect_params and audition_effect", &[]);
        let sent = names(&selection.tools);
        for tool in ["add_effect", "set_effect_params", "audition_effect"] {
            assert!(sent.iter().any(|n| n == tool), "{tool} not sent: {sent:?}");
            let found = selection
                .tools
                .as_array()
                .unwrap()
                .iter()
                .find(|t| name_of(t) == Some(tool))
                .expect("sent");
            let params = found["input_schema"]["properties"]["params"]["description"]
                .as_str()
                .unwrap_or_else(|| panic!("{tool}: `params` lost its description"));
            for kind in streamable_kinds() {
                let names: Vec<&str> = params_of(kind).unwrap().iter().map(|p| p.name).collect();
                let entry = format!("{kind}: {}", names.join(", "));
                assert!(
                    params.contains(&entry),
                    "{tool}: the slim set cut `{entry}` from `params`: {params:?}"
                );
            }
        }
    }

    #[test]
    fn every_permitted_tool_is_sent_or_listed_and_none_is_both() {
        let implemented: Vec<String> = all_tools()
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| !is_not_implemented(t))
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for text in ["Make track 0 louder by 6 dB.", "add reverb and echo", ""] {
            let selection = selection_for(text, &[]);
            let sent = names(&selection.tools);
            for name in &implemented {
                let in_sent = sent.contains(name);
                let in_unsent = selection.unsent.contains(name);
                assert!(
                    in_sent ^ in_unsent,
                    "{text:?}: {name} sent={in_sent} listed={in_unsent}"
                );
            }
            let mut sorted = selection.unsent.clone();
            sorted.sort();
            assert_eq!(selection.unsent, sorted, "the list is in name order");
        }
    }

    #[test]
    fn a_tool_that_is_not_permitted_is_neither_sent_nor_listed() {
        let available = Value::Array(
            all_tools()
                .as_array()
                .unwrap()
                .iter()
                .filter(|t| t["name"] != "limiter" && t["name"] != "gain")
                .cloned()
                .collect(),
        );
        let selection = slim_tool_schemas(
            available,
            "add a limiter and some gain",
            &[],
            &[],
            &[],
            SLIM_TOOLS_BUDGET_BYTES,
        );
        let sent = names(&selection.tools);
        for gone in ["limiter", "gain"] {
            assert!(!sent.iter().any(|n| n == gone), "{gone} sent");
            assert!(!selection.unsent.iter().any(|n| n == gone), "{gone} listed");
        }
    }

    #[test]
    fn a_small_whitelist_is_sent_whole_and_has_no_names_line() {
        let all = all_tools();
        let five = ["reverb", "echo", "tremolo", "phaser", "distortion"];
        let available = Value::Array(
            all.as_array()
                .unwrap()
                .iter()
                .filter(|t| five.contains(&t["name"].as_str().unwrap()))
                .cloned()
                .collect(),
        );
        let selection = slim_tool_schemas(
            available,
            "make it louder",
            &[],
            &[],
            &[],
            SLIM_TOOLS_BUDGET_BYTES,
        );
        assert!(selection.unsent.is_empty());
        assert_eq!(selection.names_note(), None);
    }

    #[test]
    fn the_names_line_lists_the_unsent_tools_and_is_the_same_each_time() {
        let selection = selection_for("Make track 0 louder by 6 dB.", &[]);
        let note = selection.names_note().expect("some tools were not sent");
        // The line lists exactly the tools that were not sent, in name order.
        assert_eq!(listed_names(&note), selection.unsent, "{note}");
        // Nothing the model was sent in full is repeated by name.
        let listed = line_words(&note);
        for name in names(&selection.tools) {
            assert!(
                !listed.contains(&name),
                "{name} was sent in full and is listed too"
            );
        }
        assert_eq!(
            Some(note),
            selection_for("Make track 0 louder by 6 dB.", &[]).names_note(),
            "the line must not vary for the same inputs"
        );
    }

    /// What an MCP server's tool is called on the wire: `<server>__<tool>`.
    fn mcp_name(i: usize) -> String {
        format!("aaa__tool_number_{i:03}")
    }

    /// A descriptor for such a tool, for the tests that run the selection.
    fn mcp_schema(name: &str) -> Value {
        json!({
            "name": name,
            "description": "Does something on a remote server. Takes a query.",
            "input_schema": {
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"],
            },
        })
    }

    /// The tool names a names line lists, groups expanded: what the model
    /// reads as the names it may call. The words in front of the list and
    /// the "and N more" behind it are not names.
    fn listed_names(note: &str) -> Vec<String> {
        let body = note
            .split_once("): ")
            .map_or(note, |(_, list)| list)
            .trim_end_matches('.');
        let body = match body.rfind(", and ") {
            Some(at) if body.ends_with(" more") => &body[..at],
            _ => body,
        };
        let mut out = Vec::new();
        for token in body.split_whitespace() {
            match token.split_once("_{") {
                Some((prefix, rest)) => out.extend(
                    rest.trim_end_matches('}')
                        .split(',')
                        .map(|member| format!("{prefix}_{member}")),
                ),
                None => out.push(token.to_string()),
            }
        }
        out
    }

    /// The names a names line lists, as a set.
    fn line_words(note: &str) -> HashSet<String> {
        listed_names(note).into_iter().collect()
    }

    #[test]
    fn the_names_line_is_capped_and_says_how_many_it_left_out() {
        let selection = SlimSelection {
            tools: json!([]),
            unsent: (0..400).map(mcp_name).collect(),
        };
        let note = selection.names_note().unwrap();
        assert!(
            note.len() <= SLIM_NAMES_BUDGET_BYTES + 400,
            "{} B is too long",
            note.len()
        );
        let listed = note.matches("aaa__tool_number_").count();
        assert!(listed > 50 && listed < 400, "{listed} names listed");
        assert!(
            note.contains(&format!(", and {} more.", 400 - listed)),
            "{note}"
        );
    }

    /// The line tells a built-in tool from an MCP tool by `__`, which every
    /// MCP wire name has (`mcp::namespaced_wire_name` writes
    /// `<server>__<tool>`, also when it has to shorten the name). So no
    /// built-in may have one, or the cap would treat it as droppable.
    #[test]
    fn no_builtin_tool_name_contains_a_double_underscore() {
        for name in names(&all_tools()) {
            assert!(
                !is_mcp_name(&name),
                "{name} looks like an MCP tool's wire name, so the names line would let its cap \
                 cut it. Rename the tool, or carry an explicit built-in flag instead of `__`."
            );
        }
        assert!(is_mcp_name("github__create_issue"));
        assert!(is_mcp_name(&mcp_name(0)));
    }

    /// MCP names sort anywhere among the built-in ones. The cap must cut
    /// them, not the built-in tools they happen to sort ahead of.
    #[test]
    fn the_names_line_keeps_every_builtin_whatever_the_mcp_names_sort_as() {
        let builtin = names(&all_tools());
        let mut unsent: Vec<String> = builtin.clone();
        unsent.extend((0..400).map(mcp_name));
        unsent.sort();
        assert_eq!(
            unsent[0],
            mcp_name(0),
            "the MCP names must sort ahead of the built-in ones, or this proves nothing"
        );
        let selection = SlimSelection {
            tools: json!([]),
            unsent,
        };
        let note = selection.names_note().unwrap();
        let words = line_words(&note);
        let missing: Vec<_> = builtin
            .iter()
            .filter(|n| !words.contains(n.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "built-in tools were cut from the names line: {missing:?}"
        );
        // "and N more" counts the MCP names that were left out, and only
        // those.
        let listed = note.matches("aaa__tool_number_").count();
        assert!(listed < 400, "the cap cut nothing, so this proves nothing");
        assert!(
            note.contains(&format!(", and {} more.", 400 - listed)),
            "{note}"
        );
        assert!(
            note.len() <= SLIM_NAMES_BUDGET_BYTES + 400,
            "{} B is too long",
            note.len()
        );
    }

    /// The same through the selection: messages that name few tools and
    /// many (so the fewest and the most built-ins are sent), with more MCP
    /// tools registered than any real setup has.
    #[test]
    fn with_many_mcp_tools_every_permitted_builtin_is_sent_or_named() {
        let implemented: Vec<String> = all_tools()
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| !is_not_implemented(t))
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        let mut available = all_tools().as_array().unwrap().clone();
        available.extend((0..200).map(|i| mcp_schema(&mcp_name(i))));
        for text in [
            "Make track 0 louder by 6 dB.",
            "add reverb, echo, tremolo, phaser and distortion, pitch shift it, time stretch it, \
             reverse it, split by speaker, add a noise gate, a stereo widener and a de-esser",
            "",
        ] {
            let selection = slim_tool_schemas(
                Value::Array(available.clone()),
                text,
                &[],
                &[],
                &[],
                SLIM_TOOLS_BUDGET_BYTES,
            );
            let sent: HashSet<String> = names(&selection.tools).into_iter().collect();
            let note = selection.names_note().expect("some tools were not sent");
            let words = line_words(&note);
            let lost: Vec<_> = implemented
                .iter()
                .filter(|n| !sent.contains(*n) && !words.contains(n.as_str()))
                .collect();
            assert!(
                lost.is_empty(),
                "{text:?}: built-in tools neither sent nor named: {lost:?}"
            );
        }
    }

    /// The names of every tool a slim request can list, sorted: the whole
    /// registry but what is not implemented in this build.
    fn every_listable_name() -> Vec<String> {
        let mut all: Vec<String> = all_tools()
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| !is_not_implemented(t))
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn all_the_builtin_names_fit_the_names_budget() {
        // The built-ins are listed whatever the cap, and only the MCP
        // tools are cut. So they have to leave the MCP tools some room, or
        // a registered MCP server is named by "and N more" and nothing else.
        // The worst case: every one of them unsent (a message that names
        // many tools and a big session block can push core tools out too),
        // written as the line writes them, and the separator before the
        // first MCP name.
        let all = every_listable_name();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        let total = compact_names(&all).len() + 1;
        println!(
            "built-in names on the line, every one unsent: {} B; free for MCP names: {} B \
             (MCP_ROOM_BYTES {MCP_ROOM_BYTES} B)",
            total - 1,
            SLIM_NAMES_BUDGET_BYTES.saturating_sub(total)
        );
        assert!(
            total + MCP_ROOM_BYTES <= SLIM_NAMES_BUDGET_BYTES,
            "the built-in tool names add up to {total} B, which leaves under {MCP_ROOM_BYTES} B \
             of SLIM_NAMES_BUDGET_BYTES ({SLIM_NAMES_BUDGET_BYTES} B) for MCP tools. Raise the \
             budget, and check the headroom test in tests/request_size.rs still holds."
        );
    }

    /// Writing the names compactly never changes which names the model can
    /// call: the line of the whole registry reads back as the registry, every
    /// group expands to real tools only, and it is shorter than the plain list.
    #[test]
    fn the_compact_line_expands_to_exactly_the_registry() {
        let all = every_listable_name();
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        let line = compact_names(&refs);
        let note = format!("More tools you can call by exact name (x): {line}.");
        assert_eq!(listed_names(&note), all, "{line}");
        assert!(
            line.contains("_{"),
            "no run was grouped, so this proves little: {line}"
        );
        assert!(
            line.len() < all.join(" ").len(),
            "{} B is not under the ungrouped list of {} B",
            line.len(),
            all.join(" ").len()
        );
        // A group is `prefix_{members}`, and prefix + `_` + each member is a
        // tool of the registry (the equality above) and nothing else.
        let real: HashSet<&str> = refs.iter().copied().collect();
        for group in line.split(' ').filter(|t| t.contains("_{")) {
            let (prefix, rest) = group.split_once("_{").unwrap();
            let members: Vec<&str> = rest.trim_end_matches('}').split(',').collect();
            assert!(members.len() >= GROUP_MIN_RUN, "{group}");
            for member in members {
                let name = format!("{prefix}_{member}");
                assert!(
                    real.contains(name.as_str()),
                    "{group} names {name}, not a tool"
                );
            }
        }
        // No tool name holds a character the line uses to group or separate.
        for name in &all {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{name} has a character the names line gives a meaning"
            );
        }
    }

    #[test]
    fn compact_names_groups_only_long_runs_of_one_first_word() {
        assert_eq!(compact_names(&[]), "");
        assert_eq!(compact_names(&["echo"]), "echo");
        assert_eq!(
            compact_names(&["echo", "gain", "limiter"]),
            "echo gain limiter"
        );
        // Four are not enough, five are.
        assert_eq!(
            compact_names(&["set_a", "set_b", "set_c", "set_d"]),
            "set_a set_b set_c set_d"
        );
        assert_eq!(
            compact_names(&["set_a", "set_b", "set_c", "set_d", "set_e"]),
            "set_{a,b,c,d,e}"
        );
        // A first word is the text up to the first underscore: `settle` is
        // not `set`, a name without one is not a member, members keep
        // their own underscores, and what follows a group is written plain.
        assert_eq!(
            compact_names(&[
                "echo", "set", "set_a_b", "set_c", "set_d", "set_e", "set_f", "setup", "settle_x",
                "zoom",
            ]),
            "echo set set_{a_b,c,d,e,f} setup settle_x zoom"
        );
    }

    // -----------------------------------------------------------------
    // The conversation: what the assistant said, what the user asked
    // -----------------------------------------------------------------

    #[test]
    fn a_yes_after_a_proposal_is_shown_the_tools_it_proposed() {
        let history = [
            user_said("how could this voice sound more professional?"),
            assistant_said("I could add a limiter or a de-esser. Want me to?"),
            user_said("yes, do it"),
        ];
        let sent = names(&slim_tools(all_tools(), "yes, do it", &[], &history));
        for wanted in ["limiter", "de_esser"] {
            assert!(sent.iter().any(|n| n == wanted), "{wanted}: {sent:?}");
        }
        // The same words with no proposal before them send only the core.
        assert_eq!(sent_for("yes, do it"), core());
    }

    #[test]
    fn a_step_with_no_words_does_not_hide_the_proposal_before_it() {
        let history = [
            assistant_said("I could add a limiter."),
            assistant_called("gain"),
            user_said("yes"),
        ];
        let sent = names(&slim_tools(all_tools(), "yes", &[], &history));
        assert!(sent.iter().any(|n| n == "limiter"), "{sent:?}");
    }

    /// What the assistant proposed is kept for the next message, not for
    /// the rest of the conversation: it is read from its latest message
    /// only. What the user named is kept (see the next tests). The docs say
    /// both, so this pins the first half.
    #[test]
    fn a_proposal_is_kept_for_the_next_message_only() {
        let proposal = "I could add a limiter and a de-esser. Want me to?";
        let wanted = ["limiter", "de_esser"];

        // Straight after the proposal, both are shown.
        let history = [
            user_said("how could this voice sound more professional?"),
            assistant_said(proposal),
            user_said("ok do both"),
        ];
        let sent = names(&slim_tools(all_tools(), "ok do both", &[], &history));
        for tool in wanted {
            assert!(sent.iter().any(|n| n == tool), "{tool}: {sent:?}");
        }

        // After a detour the assistant's latest message is the answer to
        // it, which says nothing of the limiter.
        let history = [
            user_said("how could this voice sound more professional?"),
            assistant_said(proposal),
            user_said("what's a de-esser?"),
            assistant_said("It softens the harsh s and sh sounds in a voice."),
            user_said("ok do both"),
        ];
        let sent = names(&slim_tools(all_tools(), "ok do both", &[], &history));
        assert!(
            !sent.iter().any(|n| n == "limiter"),
            "the proposal outlived the reply that did not repeat it: {sent:?}"
        );
        // The de-esser stays: the user asked about it by name.
        assert!(sent.iter().any(|n| n == "de_esser"), "{sent:?}");
    }

    #[test]
    fn what_the_assistant_said_ranks_after_the_core() {
        // Three 3,000 B tools and room for two: the core one goes first,
        // then the one the assistant named.
        let available = Value::Array(vec![
            padded_tool("gain", 3_000),
            padded_tool("zzz_proposed", 3_000),
            padded_tool("zzz_other", 3_000),
        ]);
        let history = [assistant_said("I could use zzz_proposed.")];
        let sent = names(&slim_tools(available, "yes", &[], &history));
        assert_eq!(sent, vec!["gain", "zzz_proposed"]);
    }

    #[test]
    fn a_tool_the_user_named_earlier_stays_in_the_set() {
        let history = [
            user_said("add some reverb"),
            assistant_said("Done."),
            user_said("now make it louder"),
        ];
        let sent = names(&slim_tools(
            all_tools(),
            "now make it louder",
            &[],
            &history,
        ));
        assert!(sent.iter().any(|n| n == "reverb"), "{sent:?}");
    }

    #[test]
    fn a_new_message_that_names_nothing_new_keeps_the_set_it_had() {
        let turn_one = [user_said("add reverb and echo")];
        let first = names(&slim_tools(
            all_tools(),
            "add reverb and echo",
            &[],
            &turn_one,
        ));

        let turn_two = [
            user_said("add reverb and echo"),
            assistant_said("Done."),
            user_said("a bit louder"),
        ];
        let second = names(&slim_tools(all_tools(), "a bit louder", &[], &turn_two));
        assert_eq!(
            first, second,
            "a message that named nothing changed the set"
        );
    }

    #[test]
    fn the_latest_message_is_ranked_ahead_of_older_ones_when_they_do_not_all_fit() {
        // Room for two of the three; the core takes the first, and the
        // newer of the two earlier mentions the second.
        let available = Value::Array(vec![
            padded_tool("gain", 3_000),
            padded_tool("zzz_old", 3_000),
            padded_tool("zzz_new", 3_000),
        ]);
        let history = [
            user_said("use zzz_old"),
            assistant_said("Done."),
            user_said("use zzz_new"),
            assistant_said("Done."),
            user_said("thanks"),
        ];
        let sent = names(&slim_tools(available, "thanks", &[], &history));
        assert_eq!(sent, vec!["gain", "zzz_new"]);
    }

    // -----------------------------------------------------------------
    // Compaction
    // -----------------------------------------------------------------

    #[test]
    fn first_sentence_cuts_at_a_stop_before_a_capital() {
        assert_eq!(
            first_sentence("Apply a gain. Composes with the existing one."),
            "Apply a gain."
        );
        assert_eq!(
            first_sentence("Fade in (default 1.0). Appends a new session node."),
            "Fade in (default 1.0)."
        );
        assert_eq!(
            first_sentence("NOT IMPLEMENTED IN THIS BUILD. Would run the model."),
            "NOT IMPLEMENTED IN THIS BUILD."
        );
        assert_eq!(
            first_sentence("Normalise a track. `limiter` follows it."),
            "Normalise a track."
        );
    }

    #[test]
    fn first_sentence_does_not_cut_inside_an_example_or_a_number() {
        for whole in [
            "e.g. -14 for streaming, -23 for broadcast.",
            "Gain of 1.5 dB",
            "no stop here",
            // A sentence that starts with a parameter name is part of the
            // explanation of the parameters before it.
            "threshold_db is the floor. min_silence_ms is the gap.",
            "",
        ] {
            assert_eq!(first_sentence(whole), whole, "for {whole:?}");
        }
        assert_eq!(
            first_sentence("Target, e.g. Spotify. Omit it."),
            "Target, e.g. Spotify.",
            "an `e.g.` does not end a sentence; the next stop does"
        );
        assert_eq!(
            first_sentence("That is, i.e. Spotify. Omit it."),
            "That is, i.e. Spotify."
        );
    }

    #[test]
    fn first_sentence_collapses_whitespace() {
        assert_eq!(
            first_sentence("Apply  a\n   gain.\n\nComposes."),
            "Apply a gain."
        );
    }

    #[test]
    fn compaction_keeps_what_the_model_needs_to_call_the_tool() {
        let tool = json!({
            "name": "fade",
            "description": "Fade a clip in or out. Appends a node.",
            "input_schema": {
                "type": "object",
                "title": "FadeArgs",
                "$schema": "http://json-schema.org/draft-07/schema#",
                "additionalProperties": false,
                "required": ["track", "kind"],
                "properties": {
                    "track": { "type": "integer", "minimum": 0 },
                    "kind": { "type": "string", "enum": ["in", "out"], "default": "in" },
                    "seconds": {
                        "type": "number",
                        "description": "Length of the fade. Must be positive.",
                        "examples": [1.0, 2.0],
                        "default": 1.0
                    }
                }
            }
        });
        let compact = compact_tool(&tool);
        assert_eq!(
            compact,
            json!({
                "name": "fade",
                "description": "Fade a clip in or out.",
                "input_schema": {
                    "type": "object",
                    "required": ["track", "kind"],
                    "properties": {
                        "track": { "type": "integer", "minimum": 0 },
                        "kind": { "type": "string", "enum": ["in", "out"] },
                        "seconds": { "type": "number", "description": "Length of the fade." }
                    }
                }
            })
        );
    }

    #[test]
    fn a_property_named_like_a_keyword_survives() {
        let tool = json!({
            "name": "t",
            "description": "T.",
            "input_schema": {
                "type": "object",
                "required": ["default", "title"],
                "properties": {
                    "default": { "type": "number", "default": 3 },
                    "title": { "type": "string", "title": "Title" },
                    "description": { "type": "string", "description": "Words. More words." },
                    "examples": { "type": "array", "items": { "type": "string", "default": "x" } }
                }
            }
        });
        let compact = compact_tool(&tool);
        let props = &compact["input_schema"]["properties"];
        for key in ["default", "title", "description", "examples"] {
            assert!(props.get(key).is_some(), "the property {key:?} was dropped");
        }
        assert_eq!(props["default"], json!({ "type": "number" }));
        assert_eq!(props["description"]["description"], "Words.");
        assert_eq!(props["examples"]["items"], json!({ "type": "string" }));
        assert_eq!(
            compact["input_schema"]["required"],
            json!(["default", "title"])
        );
    }

    #[test]
    fn only_a_false_additional_properties_is_dropped() {
        let schema = json!({
            "type": "object",
            "properties": {
                "closed": { "type": "object", "additionalProperties": false },
                "open": { "type": "object", "additionalProperties": true },
                "typed": {
                    "type": "object",
                    "additionalProperties": { "type": "string", "description": "A. B." }
                }
            }
        });
        let compact = compact_schema(&schema);
        let props = &compact["properties"];
        assert_eq!(props["closed"], json!({ "type": "object" }));
        assert_eq!(props["open"]["additionalProperties"], json!(true));
        assert_eq!(
            props["typed"]["additionalProperties"],
            json!({ "type": "string", "description": "A." })
        );
    }

    #[test]
    fn compaction_reaches_definitions_and_alternatives() {
        let schema = json!({
            "definitions": { "Curve": { "type": "object", "title": "Curve", "description": "A. B." } },
            "properties": {
                "c": { "$ref": "#/definitions/Curve" },
                "either": { "anyOf": [{ "type": "null", "title": "N" }, { "$ref": "#/definitions/Curve" }] }
            }
        });
        let compact = compact_schema(&schema);
        assert_eq!(
            compact["definitions"]["Curve"],
            json!({ "type": "object", "description": "A." })
        );
        assert_eq!(
            compact["properties"]["c"],
            json!({ "$ref": "#/definitions/Curve" })
        );
        assert_eq!(
            compact["properties"]["either"]["anyOf"][0],
            json!({ "type": "null" })
        );
    }

    /// The parts of a schema a call is made of: each property's path, its
    /// type and enum, and what is required. Walks `properties` and `items`
    /// only, so it does not share the compaction's own traversal.
    fn call_shape(schema: &Value, path: &str, out: &mut Vec<String>) {
        out.push(format!(
            "{path}: type={} enum={} required={} minimum={} maximum={} ref={}",
            schema["type"],
            schema["enum"],
            schema["required"],
            schema["minimum"],
            schema["maximum"],
            schema["$ref"]
        ));
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (name, sub) in props {
                call_shape(sub, &format!("{path}.{name}"), out);
            }
        }
        if let Some(items) = schema.get("items") {
            call_shape(items, &format!("{path}[]"), out);
        }
    }

    #[test]
    fn every_registered_tool_keeps_the_shape_of_a_call() {
        for tool in all_tools().as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let compact = compact_tool(tool);
            assert_eq!(compact["name"], tool["name"], "{name}: the name changed");
            let mut before = Vec::new();
            let mut after = Vec::new();
            call_shape(&tool["input_schema"], name, &mut before);
            call_shape(&compact["input_schema"], name, &mut after);
            assert_eq!(before, after, "{name}: the shape of a call changed");
            assert!(
                json_len(&compact) <= json_len(tool),
                "{name}: compaction made it longer"
            );
        }
    }

    #[test]
    fn every_compacted_schema_is_still_a_valid_schema() {
        for tool in all_tools().as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let compact = compact_tool(tool);
            // `{}` may well fail a tool's `required`; what must not happen
            // is the schema itself being rejected.
            if let Err(reason) = tools::schema::validate(&compact["input_schema"], &json!({})) {
                assert!(
                    !reason.starts_with("invalid input_schema"),
                    "{name}: compaction broke the schema: {reason}"
                );
            }
        }
    }

    #[test]
    fn compaction_makes_the_whole_list_much_smaller() {
        let full: usize = all_tools().as_array().unwrap().iter().map(json_len).sum();
        let compact: usize = all_tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| json_len(&compact_tool(t)))
            .sum();
        assert!(
            compact * 5 <= full * 4,
            "compaction saved too little: {full} B to {compact} B"
        );
    }
}
