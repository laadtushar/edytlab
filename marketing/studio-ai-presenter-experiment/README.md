# AI presenter experiment (Higgsfield)

A small, budget-capped test: can a free Higgsfield trial produce a usable
**AI presenter** who explains edytlab to camera, plus one B-roll opener for a
reel? Everything here is raw model output. Nothing is cut, mixed or posted.

**Status:** drafts only. The 1080p final of the picked take is **not made**:
upgrading the draft costs 160 credits and 90.52 were left (see "Credits").
The owner decides what happens next.

The presenter is a fictional person generated from text. They are not modelled
on anyone real and they are not a user of the app. They explain the product;
they do not review it or claim to use it.

## Files

| File | What it is |
|---|---|
| `presenter.png` | The chosen presenter still (960x1696), option 1 of 2 |
| `rejected-option-2-thumb.jpg` | Thumbnail of the option that was not picked, kept to record why |
| `clip-a-draft-480p.mp4` | Talking head, script A, 10 s, 9:16, 480x854, 24 fps, with the model's own voice. **The picked take** |
| `clip-b-draft-480p.mp4` | Talking head, script B, 8 s, 9:16, 480x854, 24 fps, with the model's own voice |
| `broll-dj-draft-480p.mp4` | B-roll opener, 5 s, 9:16, 480x854, 24 fps, silent |
| `*-contact.jpg` | A 16-frame contact sheet of each video (ffmpeg), each inspected |

## Models and credits

Balance before: **159.76**. After: **90.52**. Spent: **69.24**. Every
generation was priced with `estimate_*_cost` first and submitted once. No paid
call was retried.

| Item | Model | Settings | Credits |
|---|---|---|---|
| Presenter, 2 options | Higgsfield Soul 2.0 (`soul_2`) | 9:16, 1.5k, count 2 | 0.24 |
| Clip A draft | Seedance 2.5 (`seedance_2_5`) | omni_reference, `start_image` = presenter, 480p draft, 10 s, 9:16, audio on | 30 |
| Clip B draft | Seedance 2.5 | same, 8 s | 24 |
| B-roll draft | Seedance 2.5 | t2v, 480p draft, 5 s, 9:16, audio off | 15 |
| Clip A 1080p final | Seedance 2.5 | `draft_job_id` of clip A, 1080p | **not run: quoted 160** |

Seedance 2.5 charges the full 1080p price (16 credits a second, the same as
generating at 1080p from scratch) to upgrade a draft, so in this account a
draft is a cheap preview, not a discount on the final. Prices compared while
planning, all for 10 s: Seedance 480p draft 30, Seedance 1080p 160, MAGI-2
(native 1080p with audio) 25, Grok Video 1.5 at 480p 25.

## Prompts

**Presenter (Soul 2.0):**

> Photorealistic vertical portrait of a fictional, friendly music producer in their early thirties sitting at a home studio desk, facing the camera directly at eye level, relaxed warm smile, mid-chest framing with headroom, wearing a plain dark crew-neck t-shirt with no print. Behind them: acoustic foam panels, a pair of studio monitors and a plain unbranded MIDI keyboard, softly out of focus. Warm practical lamp light from one side, gentle fill, evening mood, natural skin texture, shot on a 35mm lens at f/2. No text, no logos, no brand names, no screens showing any interface, nothing written anywhere.

**Clip A (Seedance 2.5, presenter as start image):**

> Static locked-off talking-head shot, vertical. The same man from the start image sits at his home studio desk, looking straight into the camera, and speaks warmly and clearly in a relaxed, friendly explainer tone, natural small head movements and hand gestures low in frame, lips accurately synced to the words. He says in English: "Here's the idea behind edit lab. You type what you want, like, match the tempo and blend these two tracks. It does the edit on your own computer, step by step, and every step can be undone." Pronounce "edit lab" as two plain words. Quiet room tone only, no music. Camera does not move. No text, no captions, no logos, no screens.

**Clip B:** the same, with the line "Edit lab is free and open source, for
Mac, Windows and Linux. Bring your own AI, or run a local model." and no hand
gestures.

**B-roll (Seedance 2.5, text only):**

> Cinematic vertical close-up at night: a DJ's hands on a plain, unbranded DJ controller, fingers easing a crossfader and turning a knob, jog wheels softly lit. Warm amber and orange light, shallow depth of field, gentle haze, slow push-in, subtle film grain. The controller has no logos, no lettering and no screens; no laptop or display in frame. No faces, no text, no brands.

The script spells the name "edit lab" so the voice says it right.

## What came out (checked)

Speech was transcribed locally with Whisper (`small.en`, faster-whisper);
loudness with ffmpeg `ebur128`.

| Take | Transcript | Speech | Loudness |
|---|---|---|---|
| A | "Here's the idea behind edit lab you type what you want like match the tempo and blend these two tracks. It does the edit on your own computer step by step and every step can be undone" | 0.0-9.7 s of 10.0 | -18.9 LUFS |
| B | "Edit Lab is free and open source for Mac, Windows, and Linux. Bring your own AI or run a local model." | 0.7-7.7 s of 8.0 | -18.4 LUFS |

Both takes say the script word for word, and the name comes out as "edit lab".
They are raw, not mastered: a reel would bring them to -14 LUFS (video SOP,
Q3). The agent cannot listen, so accent, tone and how natural the voice
sounds need the owner's ear (SOP Q14).

**Presenter pick: option 1.** Option 2 had a computer monitor behind the
presenter showing a DAW-like interface, which the brief rules out (no screens
showing UI). Option 1 has no screen. Its left monitor speaker carries a small
white badge; at full size it is a blur with no readable letters, so it is not a
real brand. The keyboard behind is red with no visible logo.

**Take pick: A.** It carries the core idea (type what you want, it runs on
your computer, every step undoes) and talks from the first frame, where B opens
on 0.7 s of silence, which costs the hook. The face stays consistent with the
still across all 16 frames, and the gestures stay low in frame. A is the faster
read (about 2.9 words a second, against the SOP's 2.4 for narration), so
captions on it need care.

**B-roll:** warm, shallow-focus hands on knobs with lit jog wheels below; no
screens, no lettering, no faces. At 480p the fingers are soft and their count
is hard to read in some frames; check at full size before using it.

## Caption draft (labelled, for the owner to post or not)

> An AI presenter explains the idea behind edytlab: type what you want, and
> the edit runs on your own computer, one step at a time, and every step can
> be undone. Free and open source.
>
> The presenter in this video is AI-generated, not a real person or user.

It names no version, count, model or price (evergreen rules), and says
plainly that the presenter is AI.

## Guardrails held

- Fictional presenter, generated from text, with no reference photo.
- No testimonial, user, quote or app UI is invented. The presenter explains;
  the lines match `brand-voice.md` pillars 1, 3 and 4.
- No text, logo or brand is on screen; the one speaker badge is unreadable.
- No secrets are in this folder (`grep -rn "sk-ant-\|sk_"` finds nothing).

## Next step (owner's call)

1. **Finalize A at 1080p in Seedance:** 160 credits, more than is left.
2. **Upscale the 480p draft** with the upscaler (Topaz or ByteDance). It is
   cheaper but cannot be priced in advance, and an upscale does not add detail
   the way a native render does.
3. **Re-shoot A natively at 1080p on MAGI-2** for about 25 credits. That is a
   new take, not this one, so it would need its own check.
