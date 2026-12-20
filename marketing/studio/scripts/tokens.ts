// Writes src/tokens.generated.ts from the website's own files, the way marketing/reels/tools/brand.py reads them,
// so the edit's colours are never typed in by eye:
//   website/app/globals.css   the `.dark` token block (the site is dark by default), --radius, and the
//                             `gradient-text` and `aurora` utilities (Tailwind 4 `@utility` blocks; the
//                             aurora's washes are its nested `&::before` and `&::after`)
//   website/public/logo.svg   the mark's two fills
// `node scripts/tokens.ts`          rewrite the file
// `node scripts/tokens.ts --check`  fail if the file on disk is not what the site's files give now (a palette change on
//                                   the site cannot slip into the edit unnoticed), and fail if a text colour on its
//                                   own fill is under 4.5:1 contrast.
import {readFileSync, writeFileSync} from 'node:fs';
import {dirname, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {projectPath} from './paths.ts';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '../../..');
const CSS = readFileSync(resolve(REPO, 'website/app/globals.css'), 'utf8');
const LOGO = readFileSync(resolve(REPO, 'website/public/logo.svg'), 'utf8');
const OUT_DISPLAY = resolve(HERE, '../src/tokens.generated.ts');
const OUT = projectPath(OUT_DISPLAY);

type RGB = [number, number, number];

function hsl(h: number, s: number, l: number): RGB {
  s /= 100;
  l /= 100;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const hp = (((h % 360) + 360) % 360) / 60;
  const x = c * (1 - Math.abs((hp % 2) - 1));
  const table: RGB[] = [[c, x, 0], [x, c, 0], [0, c, x], [0, x, c], [x, 0, c], [c, 0, x]];
  const [r, g, b] = table[Math.floor(hp) % 6];
  const m = l - c / 2;
  return [r, g, b].map((v) => Math.floor((v + m) * 255 + 0.5)) as RGB;
}

const hex = (c: RGB) => `#${c.map((v) => v.toString(16).padStart(2, '0')).join('')}`;

/** The body of the first `selector { ... }` rule of `css` (globals.css by default), braces matched. */
function rule(selector: string, css: string = CSS): string {
  const start = css.indexOf(`${selector} {`);
  if (start < 0) throw new Error(`${selector} not found in globals.css`);
  const open = css.indexOf('{', start);
  let depth = 0;
  for (let i = open; i < css.length; i++) {
    if (css[i] === '{') depth++;
    if (css[i] === '}') depth--;
    if (depth === 0) return css.slice(open + 1, i);
  }
  throw new Error(`unbalanced braces after ${selector}`);
}

function token(block: string, name: string): RGB {
  const m = new RegExp(`--${name}:\\s*([\\d.]+)\\s+([\\d.]+)%\\s+([\\d.]+)%`).exec(block);
  if (!m) throw new Error(`--${name} not found in the site's .dark block`);
  return hsl(Number(m[1]), Number(m[2]), Number(m[3]));
}

function hsls(text: string): RGB[] {
  return [...text.matchAll(/hsl\(\s*([\d.]+)\s+([\d.]+)%\s+([\d.]+)%\s*\)/g)].map((m) => hsl(Number(m[1]), Number(m[2]), Number(m[3])));
}

const dark = rule('.dark');
const background = token(dark, 'background');
const card = token(dark, 'card');
const foreground = token(dark, 'foreground');
const primary = token(dark, 'primary');
const mutedForeground = token(dark, 'muted-foreground');
const border = token(dark, 'border');
/** Require a numeric CSS capture before parsing a website brand value. */
function cssNumber(pattern: RegExp, text: string): number {
  const match = pattern.exec(text);
  if (!match) throw new Error(`CSS value not found for ${pattern}`);
  return Number.parseFloat(match[1]);
}
const radiusPx = Math.round(cssNumber(/--radius:\s*([\d.]+)rem/, CSS) * 16);
const gradient = hsls(rule('@utility gradient-text')).slice(0, 2);
const auroraBlock = rule('@utility aurora');
const auroraBefore = auroraBlock.indexOf('&::before {');
if (auroraBefore < 0) throw new Error('@utility aurora has no `&::before {` block in globals.css');
const aurora = hsls(auroraBlock.slice(auroraBefore)).slice(0, 2);
const auroraOpacity = cssNumber(/opacity:\s*([\d.]+)/, rule('&::before,\n  &::after', auroraBlock));
const fills = [...new Set([...LOGO.matchAll(/(?:fill|stroke)="#([0-9A-Fa-f]{6})"/g)].map((m) => `#${m[1].toUpperCase()}`))];
if (fills.length !== 2) throw new Error(`expected two colours in website/public/logo.svg, found ${fills}`);

// ---------------------------------------------------------------- contrast (WCAG 2)
const lin = (c: number) => ((c /= 255) <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const lum = ([r, g, b]: RGB) => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
const contrast = (a: RGB, b: RGB) => {
  const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};
const pairs: Record<string, [RGB, RGB]> = {
  'title on background': [foreground, background],
  'caption on card': [foreground, card],
  'accent on card': [primary, card],
  'note on background': [mutedForeground, background],
  'note on card': [mutedForeground, card],
  'gradient start on background': [gradient[0], background],
  'gradient end on background': [gradient[1], background],
  'url on background': [primary, background],
};
const contrasts: Record<string, number> = {};
for (const [name, [fg, bg]] of Object.entries(pairs)) {
  const ratio = contrast(fg, bg);
  if (ratio < 4.5) throw new Error(`${name}: contrast ${ratio.toFixed(2)}:1 is under 4.5:1`);
  contrasts[name] = Math.round(ratio * 10) / 10;
}

const body = `// GENERATED by scripts/tokens.ts from website/app/globals.css (the .dark block) and website/public/logo.svg.
// Do not edit by hand: run \`pnpm tokens\`. \`pnpm tokens:check\` fails if this file is out of date.
export const TOKENS = {
  background: '${hex(background)}',
  card: '${hex(card)}',
  foreground: '${hex(foreground)}',
  primary: '${hex(primary)}',
  mutedForeground: '${hex(mutedForeground)}',
  border: '${hex(border)}',
  radiusPx: ${radiusPx},
  gradient: ['${hex(gradient[0])}', '${hex(gradient[1])}'] as const,
  aurora: ['${hex(aurora[0])}', '${hex(aurora[1])}'] as const,
  auroraOpacity: ${auroraOpacity},
  logoBars: '${fills[0]}',
  logoLine: '${fills[1]}',
} as const;

/** WCAG 2 contrast of every text colour the edit uses on its own fill (each is at least 4.5:1). */
export const CONTRASTS = ${JSON.stringify(contrasts, null, 2)} as const;
`;

if (process.argv.includes('--check')) {
  let disk = '';
  try {
    disk = readFileSync(OUT, 'utf8');
  } catch {
    /* missing */
  }
  if (disk === body) {
    console.log('tokens ok', contrasts);
  } else {
    console.error('src/tokens.generated.ts is out of date: run `pnpm tokens`');
    process.exitCode = 1;
  }
} else {
  writeFileSync(OUT, body);
  console.log('wrote', OUT_DISPLAY, contrasts);
}
