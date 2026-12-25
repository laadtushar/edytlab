/** The "skills-and-profiles" page of the user guide: moved from the one long page, unchanged. */
export function SkillsAndProfiles() {
  return (
    <>
      <h2 id="skills">Skills</h2>
      <p>
        Skills add instructions to the agent when your message matches. A
        &ldquo;podcast&rdquo; skill might inject compression and normalization
        preferences whenever you mention &ldquo;podcast&rdquo; or
        &ldquo;voice&rdquo;. Manage them in Settings → Skills.
      </p>
      <ul>
        <li>
          <strong>Trigger types:</strong> always (injected every turn), keywords,
          or regex pattern.
        </li>
        <li>
          <strong>Body:</strong> Markdown added to the agent&apos;s system
          prompt when the skill matches.
        </li>
        <li>
          <strong>A file that will not read</strong> (coming in a later
          release): a skill file edited by
          hand that the app cannot read (no <code>---</code> front matter, a
          bad regex) is listed under &ldquo;Couldn&apos;t read&rdquo; with the
          reason. The agent does not use it until you fix the file in the
          skills folder, or press Delete on its row.
        </li>
      </ul>

      <h3>Skills that come with edytlab</h3>
      <p>
        edytlab puts a few skills of its own (podcast cleanup, music mixing,
        loudness mastering and others) in <code>~/.edytlab/skills/</code> on
        first run, and brings them up to date at launch, except for what you
        have changed:
      </p>
      <ul>
        <li>
          A bundled skill you have not edited is replaced by the newer text.
        </li>
        <li>
          One you have edited stays as you left it; the newer text is saved
          beside it as <code>&lt;name&gt;.bundled.md</code>, which the app does
          not load, so you can compare and copy across.
        </li>
        <li>One you have deleted stays deleted.</li>
        <li>A skill you wrote yourself is never touched.</li>
      </ul>
      <p>
        Saving a skill in the editor, even to turn it off, counts as an edit.
        To stop a bundled skill&apos;s updates, edit or delete it.
      </p>

      <h3>Mastering recipes</h3>
      <p>
        Three bundled skills master a finished mix for a kind of release. Each
        measures first, applies its moves, puts one limiter last, and measures
        again until the loudness is within a LU or less of its target and the
        true peak is under the ceiling, then reports the numbers.
      </p>
      <ul>
        <li>
          <strong>live-master</strong> (live recordings, concerts, gigs) — keeps
          the room and the crowd: a high-pass at 40 Hz, an optional low-mid cut,
          1.5:1 compression, and one level for the whole set, so every song
          keeps the level it had in the room. Targets −14 LUFS for streaming or
          −23 LUFS for broadcast, true peak −1 dBTP.
        </li>
        <li>
          <strong>genre-master</strong> (hip-hop, EDM, rock, metal, jazz,
          classical and similar) — a small EQ move and a gentle compressor
          chosen for the style: dense, band or wide. Classical gets neither,
          and a wide-range master keeps its peaks instead of being pushed to
          the target. Default −14 LUFS and −1 dBTP.
        </li>
        <li>
          <strong>lofi-master</strong> (lo-fi, tape warmth, vintage sound) — tape-like
          saturation, a flat compressor, a 100 Hz high-pass and 6 kHz low-pass,
          a narrower stereo image and, if you ask, pink-noise hiss under the
          music, at the same −14 LUFS and −1 dBTP as any other master.
        </li>
      </ul>
      <p>
        They apply when your message matches (for example <code>master this
        live album</code>), or you can name one. Like any bundled skill you can
        edit them in Settings → Skills.
      </p>

      <h2 id="agent-profiles">Agent Profiles</h2>
      <p>
        Profiles set the agent&apos;s model, tool set and behaviour per workflow,
        in Settings → Agents. Examples:
      </p>
      <ul>
        <li>
          <strong>Podcast profile</strong> — uses a fast, cheap model; restricts
          tools to load, cut, normalize, trim, render.
        </li>
        <li>
          <strong>Mastering profile</strong> — uses Claude Sonnet; has access to
          all tools; injects mastering instructions into the system prompt.
        </li>
      </ul>

      <h2 id="tips-and-keyboard-shortcuts">Tips and Keyboard Shortcuts</h2>
      <ul>
        <li>
          Press <code>?</code> for the full keyboard shortcut overlay.
        </li>
        <li>
          Drag a selection on the waveform, then press <code>L</code> to loop
          just that region.
        </li>
        <li>
          <strong>Dialogs hold the keyboard.</strong> The template picker, the
          shortcuts overlay (<code>?</code>), the command palette and the
          punch and scheduled recording cards are dialogs: Tab and Shift+Tab
          stay inside the open one, what is behind it cannot be reached, and
          focus returns to where it was when it closes. <strong>Esc</strong>{" "}
          closes only the top dialog, and the playback and editing shortcuts
          wait until none is open. The template picker has a Cancel button too.
        </li>
      </ul>
    </>
  );
}
