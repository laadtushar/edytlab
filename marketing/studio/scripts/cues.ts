// `node scripts/cues.ts <cut...>` writes, for each named cut, the sound cues (work/cues/<id>.json) and the .srt of the
// on-screen words (work/<id>.srt), both from src/cuts.ts, the list the compositions render. A composition that is not a
// cut (a title card) has neither and is skipped.
//
// Sound is only ever (a) the app's own audio: a take's .wav, at the moments of the footage it belongs to, and (b) UI
// sounds synthesised in code (marketing/launch-video/tools/sfx.py: a whoosh on a scene change, a tick when a callout
// lands, a chime under the wordmark). Nothing else.
import {spawnSync} from 'node:child_process';
import {mkdirSync, writeFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {CUTS} from '../src/cuts.ts';
import {placements, segStarts, srt} from '../src/captions.ts';
import {joined, ringSpan, shown, srcToOut, type Cut, type Shot, type Seg} from '../src/timeline.ts';
import {PUBLIC_DIR, WORK} from './common.ts';
import {projectPath} from './paths.ts';

/** Peak (0..1) of a stretch of a wav, decoded by ffmpeg. */
function peak(file: string, a: number, b: number): number {
  const r = spawnSync('ffmpeg', ['-nostdin', '-v', 'error', '-ss', String(a), '-t', String(b - a), '-i', file, '-ac', '1', '-f', 's16le', '-'], {maxBuffer: 1 << 28});
  if (r.status !== 0) throw new Error(`ffmpeg could not read ${file}`);
  const buf = r.stdout as Buffer;
  let pk = 0;
  for (let i = 0; i + 1 < buf.length; i += 2) pk = Math.max(pk, Math.abs(buf.readInt16LE(i)) / 32768);
  return pk;
}

export interface CueFile {
  id: string;
  /** The video's slug: out/<slug>/. */
  slug: string;
  title: string;
  platform: string;
  total: number;
  clips: {wav: string; src0: number; dur: number; t0: number}[];
  /** [time, sound, dB, pitch factor] */
  sfx: [number, 'whoosh' | 'tick' | 'chime', number, number?][];
}

/** Refuse a silent cut when its source stretch contains audible app audio. */
function requireSilence(file: string, cutId: string, part: Shot, segment: Seg, rate: number): void {
  if (peak(file, segment.a, segment.b) > 0.01) {
    throw new Error(`${cutId}/${part.id}: the clip's sound is audible in ${segment.a}..${segment.b} s, but this stretch does not play it (rate ${rate}, audio ${Boolean(part.audio)})`);
  }
}

function build(cut: Cut): CueFile {
  const at = placements(cut);
  const clips: CueFile['clips'] = [];
  const sfx: CueFile['sfx'] = [];
  const last = at[at.length - 1];
  cut.parts.forEach((p, i) => {
    const T = at[i].start;
    if (i === 0 || !joined(cut, i)) sfx.push([Math.max(0, T - (i === 0 ? 0 : 0.04)), 'whoosh', i === 0 ? -9 : -7]);
    if (p.kind === 'end') {
      sfx.push([T + 0.3, 'chime', -4]);
      return;
    }
    const starts = segStarts(p);
    const wav = p.clip.wav;
    p.segs.forEach((g, k) => {
      if (!wav) return;
      const file = projectPath(resolve(PUBLIC_DIR, wav));
      const rate = g.rate ?? 1;
      if (p.audio && rate === 1) clips.push({wav, src0: g.a, dur: g.b - g.a, t0: T + starts[k]});
      else requireSilence(file, cut.id, p, g, rate);
    });
    // a tick when a label lands
    for (const r of p.rings) {
      const labels = r.labels ?? (r.label ? [{t0: r.t0, t1: r.t1, text: r.label}] : []);
      for (const l of labels) {
        const s = ringSpan(p.segs, l);
        if (s) sfx.push([T + s[0] + 0.1, 'tick', -6]);
      }
    }
    for (const k of p.ticks) if (shown(p.segs, k.t)) sfx.push([T + srcToOut(p.segs, k.t), 'tick', -7, k.pitch ?? 1]);
  });
  // thin out ticks that land within 0.12 s of another
  sfx.sort((x, y) => x[0] - y[0]);
  const kept: CueFile['sfx'] = [];
  for (const cue of sfx) {
    const prev = [...kept].reverse().find((keptCue) => keptCue[1] === cue[1]);
    if (cue[1] === 'tick' && prev && cue[0] - prev[0] < 0.08) continue;
    kept.push(cue);
  }
  return {id: cut.id, slug: cut.slug, title: cut.title, platform: cut.platform, total: last.start + last.dur, clips, sfx: kept};
}

/** Write each named cut's cue file and .srt into work/, after checking all their destinations. */
function main(): void {
  const ids = process.argv.slice(2).filter((a) => !a.startsWith('--'));
  const cuts = CUTS.filter((c) => ids.length === 0 || ids.includes(c.id));
  const cueDir = projectPath(resolve(WORK, 'cues'));
  // Validate every destination before creating directories or writing any cut.
  for (const cut of cuts) {
    projectPath(resolve(cueDir, `${cut.id}.json`));
    projectPath(resolve(WORK, `${cut.id}.srt`));
  }
  mkdirSync(cueDir, {recursive: true});

  for (const id of ids) if (!CUTS.some((c) => c.id === id)) console.log(`${id}: not a cut (no cues, no .srt)`);
  for (const cut of cuts) {
    const cueFile = build(cut);
    writeFileSync(projectPath(resolve(cueDir, `${cut.id}.json`)), JSON.stringify(cueFile, null, 1));
    writeFileSync(projectPath(resolve(WORK, `${cut.id}.srt`)), srt(cut));
    console.log(`${cut.id}: ${cueFile.total.toFixed(2)} s, ${cueFile.clips.length} app-audio stretch(es), ${cueFile.sfx.length} UI sounds`);
  }
}

if (process.argv.includes('--help') || process.argv.includes('-h')) {
  console.log('usage: node scripts/cues.ts [cut...]   (no ids: every cut)\nPaths must resolve inside marketing/studio. Copy external inputs into the project first.');
} else {
  main();
}
