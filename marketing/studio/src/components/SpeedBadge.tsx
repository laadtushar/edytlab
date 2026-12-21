import React from 'react';
import type {Layout} from '../layout.ts';
import {Chip} from './Chip.tsx';
import {GuardedDiv} from './SafeCheck.tsx';

/** Rates under this play as real time and carry no badge (a 1.2x trim is not "sped up" to a viewer). */
export const BADGE_FROM = 1.45;

/** "2× speed", "1.6× speed": on every sped-up stretch of app footage (marketing/video-sop.md stage 4). The parent positions it. */
export const SpeedBadge: React.FC<{layout: Layout; rate: number; style: React.CSSProperties}> = ({layout, rate, style}) =>
  rate >= BADGE_FROM ? (
    <GuardedDiv layout={layout} what="speed badge" style={style}>
      <Chip text={`${Number.isInteger(rate) ? rate : rate.toFixed(1)}× speed`} size={Math.round(layout.chipSize * 0.8)} tone="muted" />
    </GuardedDiv>
  ) : null;
