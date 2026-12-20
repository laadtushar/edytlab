// Every cut the studio renders. A video's cuts are written in src/cuts/<slug>.ts (shots over its takes in
// public/<slug>/, titles, the end card) and listed here; src/Root.tsx makes each one a composition, and
// scripts/cues.ts reads the same list for the sound cues and the .srt. Retired cuts leave this list (their files stay
// in out/<slug>/ and git history).
import type {Cut} from './timeline.ts';

export const CUTS: Cut[] = [];
