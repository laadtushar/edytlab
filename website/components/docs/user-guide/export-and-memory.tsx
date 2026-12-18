/** The "export-and-memory" page of the user guide: moved from the one long page. */
export function ExportAndMemory() {
  return (
    <>
      <h2 id="export">Export</h2>
      <ul>
        <li>
          <strong>Full session:</strong> ask for it, as a WAV, AIFF, FLAC,
          MP3 or OGG (Opus) file:{" "}
          <code>export to /Users/me/Desktop/final.mp3</code>
        </li>
        <li>
          <strong>Selection only:</strong> select a region on the waveform,
          then <code>export the selection to /Users/me/Desktop/take.flac</code>,
          in any of the same formats. <strong>Export Selection</strong> above
          the chat also writes a WAV of the region.
        </li>
        <li>
          <strong>Specific range:</strong>{" "}
          <code>export seconds 30 to 90 to /Users/me/Desktop/chorus.mp3</code>
        </li>
        <li>
          <strong>One file per region:</strong>{" "}
          <code>export each region as its own file into /Users/me/Desktop/parts</code>{" "}
          writes a WAV of the mix for every region in the label lane, numbered
          in time order and named after the region.
        </li>
        <li>
          <strong>Chapters:</strong> a FLAC, MP3 or OGG export can carry your
          point markers as chapters (<code>export to
          /Users/me/Desktop/show.mp3 with my markers as chapters</code>). It is
          off unless you ask, because a marker is a working note and not every
          one is a chapter. Chapters follow the order in time; a region is not
          one, and with a range only the markers inside it count. WAV and AIFF
          have no tags, so the export is refused for them.
        </li>
      </ul>
      <p>
        Exports do not change the session graph, so you can export any node.
        An export is refused if its path is audio the project itself plays or
        stores (a file you loaded, or anything inside the project&rsquo;s{" "}
        <code>.audiograph</code> or <code>generated</code> folders), because
        it would replace that audio; choose another path.
      </p>

      <h2 id="memory">Memory</h2>
      <p>
        Notes the agent remembers across all sessions (global) or for one
        project.
      </p>
      <ul>
        <li>
          <strong>Global memory</strong> — preferences, your name, typical
          workflows, instrument preferences.
        </li>
        <li>
          <strong>Project memory</strong> — BPM, key, speaker names, style
          notes, deadlines.
        </li>
      </ul>
      <p>
        Edit memory in Settings → Memory. The agent reads it every turn but
        cannot write to it, so a note like <code>the BPM is 128</code> goes in
        by hand.
      </p>
    </>
  );
}
