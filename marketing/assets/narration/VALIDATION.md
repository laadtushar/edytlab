# ElevenLabs asset validation — 2026-12-20
- Whisper small over 142 takes (tx1.jsonl): 6 over 15% WER/CER; diffs read by hand: tokenisation (anytime) and homophones (Einsatz/Ein Satz), plus Whisper dropping fillers.
- Scribe v3 (verbatim, diarised) on 14 takes (stt.jsonl):
  - podcast-small-balcony part1 takes: 18/19 scripted fillers heard, 2/2 speakers; part2: 14/14, 2/2.
  - meeting-three-speakers: 1/1 filler, 3/3 speakers.
  - localized-hooks ja takes 1-2: DEFECT, heard 疑問で for 一文で. Regenerated as ja-v2 with いちぶんで: take2 transcribes 一文で exactly (take1 一分, homophone). Use ja-v2-take2; native check still pending.
  - de: take1 exact; take2 "Einsatz" (homophone, prefer take1). es, hi: content exact.
- Remaining 199 takes: Whisper run in progress (tx2.jsonl).

## Full pass: all 341 takes (2026-12-20)

Whisper small over every take (tx1.jsonl + tx2.jsonl), scored against the script with numerals normalised to words: 19 over 15 %. Each of those 18 speech takes re-checked with ElevenLabs Scribe v3 (stt-fail.jsonl):

| Take(s) | Scribe | Verdict |
|---|---|---|
| demo-narration EI06 take1-3 | "Three, fade it in and export." | pass (Whisper mishearing) |
| localized de l04 take1 | exact | pass |
| localized es l03 take1, hooks es-take1 | exact | pass |
| localized fr l01 take1-2 | exact | pass |
| localized hi l01 take1-2, hooks hi-take1-2 | content exact; loanwords (DJ transition, Edit Lab) written in Latin script, so CER reads high | pass on reading |
| hooks ja-take1/2 (old) | 疑問で for 一文で | fail: use ja-v2-take2 |
| localized de l01 take1-2 | "Einsatz" for "Ein Satz" (Whisper agrees) | **fail: regenerate** with a clearer split |
| localized fr l03 take1-2 | "Edilab" for "Edit lab" | minor: brand runs together; regenerate if fr ships |
| fixtures/multilingual-podcast hi-subah | Whisper drops the umm fillers the fixture is meant to carry | pass (fillers verified earlier with Scribe, which keeps them) |
