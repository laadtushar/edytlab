import React from 'react';
import {C, FONT, NOTE_CLAUDE} from '../brand.ts';
import type {Layout} from '../layout.ts';
import {useSafe} from './SafeCheck.tsx';

/** The honesty note, "real app · real Claude" (brand.ts NOTE_CLAUDE) or "real app · recorded live": on every shot of app footage (marketing/video-sop.md stage 4). */
export const HonestyNote: React.FC<{layout: Layout; opacity: number; text?: string}> = ({layout, opacity, text = NOTE_CLAUDE}) => {
  const ref = useSafe<HTMLDivElement>(layout, 'note');
  const n = layout.note;
  const justify = layout.noteAlign === 'left' ? 'flex-start' : layout.noteAlign === 'right' ? 'flex-end' : 'center';
  return (
    <div style={{position: 'absolute', left: n.x, top: n.y, width: n.w, height: n.h, display: 'flex', alignItems: 'center', justifyContent: justify, opacity}}>
      <div ref={ref} style={{display: 'inline-flex', alignItems: 'center', gap: layout.noteSize * 0.4, fontFamily: FONT, fontWeight: 500, fontSize: layout.noteSize, letterSpacing: '0.005em', color: C.mutedForeground, whiteSpace: 'nowrap'}}>
        <span style={{width: layout.noteSize * 0.3, height: layout.noteSize * 0.3, borderRadius: 9999, background: C.primary, flex: 'none'}} />
        {text}
      </div>
    </div>
  );
};
