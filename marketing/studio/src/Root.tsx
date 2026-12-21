import React from 'react';
import {Composition} from 'remotion';
import {CutView} from './components/CutView.tsx';
import {LAYOUTS} from './layout.ts';
import {CUTS} from './cuts.ts';
import {place} from './timeline.ts';
import {TITLE_CARD_FPS, TITLE_CARD_FRAMES, TitleCard} from './examples/TitleCard.tsx';

export const Root: React.FC = () => (
  <>
    {CUTS.map((cut) => {
      const L = LAYOUTS[cut.layout];
      return <Composition key={cut.id} id={cut.id} component={CutView} defaultProps={{cut}} durationInFrames={place(cut).total} fps={cut.fps} width={L.width} height={L.height} />;
    })}
    {/* The pipeline's smoke test: a title card in each SOP aspect, with the honesty note and the speed badge. */}
    <Composition id="TitleCard-9x16" component={TitleCard} defaultProps={{kind: 'portrait' as const}} durationInFrames={TITLE_CARD_FRAMES} fps={TITLE_CARD_FPS} width={LAYOUTS.portrait.width} height={LAYOUTS.portrait.height} />
    <Composition id="TitleCard-16x9" component={TitleCard} defaultProps={{kind: 'wide' as const}} durationInFrames={TITLE_CARD_FRAMES} fps={TITLE_CARD_FPS} width={LAYOUTS.wide.width} height={LAYOUTS.wide.height} />
  </>
);
