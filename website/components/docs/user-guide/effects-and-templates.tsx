/** The "effects-and-templates" page of the user guide: moved from the one long page, unchanged. */
export function EffectsAndTemplates() {
  return (
    <>
      <h2 id="effects-buses-and-the-master">Effects, Buses and the Master</h2>
      <p>
        An effect you ask for goes into the track&apos;s effect chain. The
        chain is applied at render and your source audio is never rewritten, so
        you can change, switch off or remove an effect later. Effects run in
        chain order.
      </p>
      <ul>
        <li>
          <strong>The master bus</strong> — every track is summed there, so an
          effect on it processes the whole mix, including later edits:{" "}
          <code>put a limiter on the master at -1 dB</code>.
        </li>
        <li>
          <strong>Buses</strong> — a shared chain that tracks send into:{" "}
          <code>create a bus called Drums</code>, send tracks to it, then{" "}
          <code>put a low-pass at 8 kHz on the Drums bus</code>. A bus effect
          is heard only when a track sends to it.
        </li>
        <li>
          <strong>Hear it first</strong> — <code>what would a 1 kHz low-pass
          sound like on the vocal?</code> plays a few seconds in the chat, on a
          track, the master or a bus, and changes nothing. Ask again to keep it.
        </li>
        <li>
          <strong>Five effects work in a chain today</strong> — gain, limiter
          and the low-pass, high-pass and notch filters. Reverb, echo, EQ, the
          compressor and the rest are separate edits that bake their result
          into a new version of the track, and the agent says so if you ask
          for one in a chain.
        </li>
        <li>
          <strong>Setting names</strong> — a gain has <code>db</code>, a
          limiter <code>ceiling_db</code> and <code>release_ms</code>, the
          low-pass and high-pass filters <code>cutoff_hz</code>, and the notch{" "}
          <code>center_hz</code> and <code>q</code>. A setting name an effect
          does not have is refused, with the right names in the message.
        </li>
      </ul>
      <p>
        A project saved by an older build can hold an effect this build cannot
        run. Rendering leaves it out rather than failing, and says so: a notice
        above the timeline names the effect and where it sits, Export
        Selection notes what the file was written without, and the A/B compare
        bar lists each side&apos;s left-out effects, marked A or B. Remove or
        bypass the effect and the notice goes.
      </p>

      <h3>Fixing and reshaping audio</h3>
      <p>
        These are edits, not chain effects: each bakes its result into a new
        version of the track, and one undo takes it back.
      </p>
      <ul>
        <li>
          <strong>Graphic EQ</strong> — <code>apply a graphic EQ to the guitar,
          lifting 4 kHz by 3 dB</code> sets ten gains, one for each octave from
          31.5 Hz to 16 kHz, in place of the freely placed bands.
        </li>
        <li>
          <strong>Crossfade</strong> — position two clips so they overlap, then{" "}
          <code>crossfade the two clips</code>. It writes the fade into both
          clips&apos; volume curves (equal-power by default, equal-gain for
          correlated material), which you can edit
          afterwards; it moves no clip and renders nothing.
        </li>
        <li>
          <strong>Declip</strong> — <code>declip the vocal</code> rebuilds the
          flattened tops of clipped peaks by interpolation and reports how many
          it found and repaired. A clip it cannot repair cleanly is left alone,
          and audio with no clipping is kept exactly as it was.
        </li>
        <li>
          <strong>Repair a span</strong> — <code>repair the click at 12.40
          seconds</code> fills a damaged span of up to 100 ms (a click, a pop)
          from the audio on each side. It keeps the track&apos;s length.
        </li>
        <li>
          <strong>Stretch in time</strong> — <code>stretch the intro to twice
          its length</code> keeps the pitch. Give an end factor as well (
          <code>slow down from normal speed to half speed over the last
          bar</code>) and the stretch changes smoothly along the audio, for a
          tape stop or a closing slow-down. Paulstretch turns audio into a
          smooth ambient pad, 1 to 50 times longer, with no attacks left.
        </li>
      </ul>

      <h2 id="session-templates">Session Templates</h2>
      <p>
        With no audio loaded, <strong>Start from template</strong> offers:
      </p>
      <ul>
        <li>
          <strong>Podcast</strong> — Host and Guest tracks, each at −3 dB.
        </li>
        <li>
          <strong>Music</strong> — Lead, Harmony, Bass and Drums tracks, with
          the harmony panned a little to the left.
        </li>
        <li>
          <strong>Interview</strong> — Interviewer and Subject tracks, panned
          slightly apart.
        </li>
      </ul>
      <p>
        A template makes empty tracks with a starting gain and pan, and adds no
        audio, effects or skills. Each track shows as an empty lane until you
        put audio on it. Skills switch on when your messages match
        their triggers, template or not. Change the session freely afterwards.
      </p>
    </>
  );
}
