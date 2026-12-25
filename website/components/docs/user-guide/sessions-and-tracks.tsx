/** The "sessions-and-tracks" page of the user guide: moved from the one long page, unchanged. */
export function SessionsAndTracks() {
  return (
    <>
      <h2 id="sessions-and-the-session-graph">Sessions and the Session Graph</h2>
      <p>
        Every edit creates a <strong>session node</strong>, a snapshot of the
        session. Nodes link to their parent in a directed acyclic graph (DAG),
        so <strong>nothing is destructive</strong>: your original audio files
        are never modified and you can return to any earlier state.
      </p>
      <ul>
        <li>
          <strong>Graph view</strong> — the <strong>Graph</strong> tab, beside
          Timeline and Transcript, draws all session nodes with their label,
          the tool that made them and their age.
        </li>
        <li>
          <strong>Preview a version</strong> — click a node in the graph to
          render that version&apos;s mix and play it. The node gets a dashed
          outline and your place in the history does not move: the next edit
          or undo starts from where you were.
        </li>
        <li>
          <strong>Revert to any node</strong> — right-click a node in the graph
          and choose "Set as head" to jump back to that state. Undo brings you
          back.
        </li>
        <li>
          <strong>Fork</strong> — branch from any node to try another direction.
        </li>
        <li>
          <strong>Undo and redo</strong> — <code>Ctrl/Cmd+Z</code> and{" "}
          <code>Ctrl/Cmd+Shift+Z</code> retrace the steps you took, the
          agent&apos;s edits included. The path is saved with the project, so
          it survives a restart.
        </li>
        <li>
          <strong>Compact history</strong> — ask{" "}
          <code>this project is huge — reclaim some disk</code> and the agent
          reports what it would remove, then, if you confirm, deletes old undo
          steps for good, with the audio the project made for them. A file you
          loaded is never deleted. The most recent steps stay, so ordinary
          undo keeps working.
        </li>
        <li>
          <strong>One writer per project folder</strong> — opening a project is
          refused while a batch run is writing its own project into that
          folder, and while the folder was replaced at the same path (restored
          from a backup, or trashed and made again) and the assistant is still
          working in the old one. Wait for the turn to end, then open it again.
          A batch run is likewise refused, and starts nothing, if one of the
          projects it would write is open.
        </li>
      </ul>

      <h2 id="tracks">Tracks</h2>
      <p>
        A session has one or more tracks, each a sequence of clips. A clip
        describes a region of a source file on disk, not a copy of it.
      </p>
      <ul>
        <li>
          <strong>Load audio</strong> — drag a file onto the timeline, click
          &ldquo;Open Audio&rdquo;, or type <code>load /path/to/file.mp3</code>.
          Formats: WAV, MP3, FLAC, Ogg Vorbis, Opus (mono or stereo), AIFF and M4A with Apple Lossless (ALAC) audio everywhere, and M4A with AAC audio on macOS and Windows, where the system decodes it. On Linux an AAC M4A is refused with a message that says so.
        </li>
        <li>
          <strong>Multi-track sessions</strong> — load several files or ask:{" "}
          <code>add an empty track called drums</code>.
        </li>
        <li>
          <strong>Lane controls</strong> — each track&apos;s lane has its own
          gain slider, pan slider, <strong>mute</strong> and{" "}
          <strong>solo</strong> buttons, so you can mix by hand. Double-click a
          pan slider to centre it. A mute silences a track without removing
          it; a solo plays only the soloed tracks. One drag or click is one
          history step, and a control you have just set stays put until the
          session confirms it.
        </li>
      </ul>

      <h2 id="recording-and-punching-in">Recording and Punching In</h2>
      <p>
        <strong>Record</strong> in the header captures the default microphone
        to a new track; <strong>Stop</strong> adds it to the session. The
        clock button next to it records on a timer, unattended.
      </p>
      <p>
        From the next release, a take is saved into the project while you
        record, so it survives a crash. If edytlab stops in the middle of a take (it crashes, the
        computer loses power), the next time that project opens a notice
        offers the take back, with how long it is and when it stopped:{" "}
        <strong>Add to project</strong> puts it on a new track,{" "}
        <strong>Discard</strong> deletes it after asking, and closing the
        notice keeps it for the next time the project opens. It is never
        deleted without your say. The moment just before the stop may
        be missing.
      </p>
      <p>
        <strong>Punch</strong> replaces one region of a track with a new
        take, so a misread line is fixed without re-recording the rest.
        Select the region on the timeline, press Punch, choose the track and
        the lead-in (two seconds by default), and press Start. You hear the
        whole mix through the speakers from the lead-in on, with the track
        you are replacing silent inside the region and heard again after it;
        the lead-in and the tail are what you play along with. The new take
        lands in the session as one history step, the length of the region,
        and everything after it stays where it was. Cancel on the strip above
        the timeline throws the take away and leaves no step.
      </p>
      <p>
        A take comes back to the microphone later than the sound that cued it
        left the program: output and input buffers, the converters, the
        speaker and the air. Cut at the region&apos;s own time it would land
        late by that much, every time, so a punch needs the delay for your
        speakers and microphone, and it will not guess one. In{" "}
        <strong>Settings &rarr; Audio</strong> either press{" "}
        <strong>Measure</strong>, which plays test tones through the speakers
        and listens for them (put the speaker close to the microphone, or
        hold the headphones against it, in a quiet room), or{" "}
        <strong>type the delay in milliseconds</strong> if you can&apos;t make
        noise in the room or found it another way, and press{" "}
        <strong>Use this value</strong>. Either counts, the newest one is
        kept, and it is kept for that pair of speakers and microphone: a
        headset or a different sample rate is another pair. Until one is kept
        the Punch popover says &ldquo;Not calibrated&rdquo; and Start stays
        off. A delay that an earlier version of edytlab kept, measured or
        typed, is not used by version 0.9.4 or later, because the audio
        library changed and with it the delay; measure or type it once more.
      </p>
      <ul>
        <li>
          Headphones keep the mix out of the microphone. The delay measured
          with the speaker next to the microphone is right for headphones on
          the same device; a Bluetooth headset is a different device and has
          to be measured or typed on its own.
        </li>
        <li>
          The take is put in the track&apos;s channels by what the microphone
          delivered, not by position: a microphone on one input of a two-input
          interface, with the other silent, comes out on both channels of a
          stereo track (and at full level in a mono one), not on the left
          alone. If both inputs carry sound, a mono track gets the louder one
          and a stereo track gets both.
        </li>
        <li>
          While a punch-in runs, Record, the timer and a measurement are off,
          and the other way round: they share the microphone and the speakers.
        </li>
        <li>
          If audio was lost during the take, or the project changed while you
          played, the take is not applied (in the second case it is kept, and
          the message says where).
        </li>
        <li>
          The speakers and the microphone are clocked separately, so a long
          take drifts by a few milliseconds over a minute. That is nothing for
          a line; for a verse, punch in sections.
        </li>
      </ul>
    </>
  );
}
