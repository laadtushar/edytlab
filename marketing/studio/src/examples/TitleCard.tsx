import React from 'react';
import {AbsoluteFill, spring, useCurrentFrame, useVideoConfig} from 'remotion';
import {C, glow} from '../brand.ts';
import {LAYOUTS} from '../layout.ts';
import {Background} from '../components/Background.tsx';
import {FontGate} from '../components/FontGate.tsx';
import {HonestyNote} from '../components/HonestyNote.tsx';
import {KineticTitle} from '../components/KineticTitle.tsx';
import {SpeedBadge} from '../components/SpeedBadge.tsx';

export const TITLE_CARD_FPS = 60;
export const TITLE_CARD_FRAMES = 4 * TITLE_CARD_FPS;

/**
 * The example that proves the pipeline end to end (stills, SafeCheck, silent render): the brand background, a kinetic
 * hook on screen by 0.5 s, then an empty app card (where a take would play) with the honesty note under it and a
 * speed badge on it. It shows no footage, so it is never published.
 */
export const TitleCard: React.FC<{kind: 'portrait' | 'wide'}> = ({kind}) => {
  const layout = LAYOUTS[kind];
  const frame = useCurrentFrame();
  const {fps} = useVideoConfig();
  // The card settles with a spring of under 3 % overshoot (damping 26 on mass 1, stiffness 170: ζ ≈ 1).
  const card = spring({frame: frame - Math.round(1.6 * fps), fps, config: {damping: 26, stiffness: 170, mass: 1}});
  const {x, y, w, h} = layout.card;
  const rootProps = {'data-cut-root': ''} as Record<string, string>;
  return (
    <FontGate>
      <AbsoluteFill style={{background: C.background}} {...rootProps}>
        <Background width={layout.width} height={layout.height} />
        <div
          style={{
            position: 'absolute',
            left: x,
            top: y,
            width: w,
            height: h,
            borderRadius: layout.radius,
            background: C.card,
            boxShadow: `${glow(1)}, inset 0 0 0 1.5px ${C.border}`,
            opacity: card,
            transform: `translateY(${(1 - card) * 26}px)`,
          }}
        >
          <SpeedBadge layout={layout} rate={2} style={{position: 'absolute', right: 18, top: 18}} />
        </div>
        <HonestyNote layout={layout} opacity={card} />
        <KineticTitle layout={layout} frame={frame} spec={{t0: 0.05, t1: kind === 'wide' ? 1.55 : 4, text: 'Describe the edit.\nIt happens.', hl: ['happens'], sub: 'The studio pipeline works', big: true}} />
      </AbsoluteFill>
    </FontGate>
  );
};
