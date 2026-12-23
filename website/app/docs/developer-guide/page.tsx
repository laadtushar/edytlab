import type { Metadata } from "next";
import Link from "next/link";
import { siteConfig } from "@/lib/site";
import { pageSocial } from "@/lib/seo-core";
import { DocShell } from "@/components/docs/doc-shell";

const title = "Developer Guide: build from source and contribute";
const description =
  "Build edytlab from source, understand the Rust crates and the Tauri app, run the tests, and contribute new audio tools or LLM providers.";

export const metadata: Metadata = {
  title,
  description,
  alternates: { canonical: "/docs/developer-guide" },
  ...pageSocial("/docs/developer-guide", `${title} · edytlab`, description),
};

export default function DeveloperGuidePage() {
  return (
    <DocShell
      title="Developer Guide"
      description="Build edytlab from source, run tests, and contribute new tools or providers."
    >
      <h2>Prerequisites</h2>
      <table>
        <thead>
          <tr>
            <th>Tool</th>
            <th>Version</th>
            <th>Notes</th>
          </tr>
        </thead>
        <tbody>
          <tr>
            <td>Rust</td>
            <td>1.94 (auto-installed)</td>
            <td>Pinned via <code>rust-toolchain.toml</code></td>
          </tr>
          <tr>
            <td>Node.js</td>
            <td>22.22.2+</td>
            <td>CI uses 24</td>
          </tr>
          <tr>
            <td>pnpm</td>
            <td>10.34+</td>
            <td><code>npm install -g pnpm</code></td>
          </tr>
        </tbody>
      </table>

      <h3>Platform extras</h3>
      <p>
        <strong>macOS:</strong>{" "}
        <code>xcode-select --install</code> for Xcode Command Line Tools.
      </p>
      <p>
        <strong>Windows:</strong> Visual C++ Build Tools (Desktop development
        with C++) + WebView2. Install via{" "}
        <a
          href="https://visualstudio.microsoft.com/visual-cpp-build-tools/"
          target="_blank"
          rel="noopener noreferrer"
        >
          Visual Studio Build Tools
        </a>
        .
      </p>
      <p>
        <strong>Linux (Ubuntu 22.04+):</strong>
      </p>
      <pre>
        <code>{`sudo apt-get install -y \\
  libgtk-3-dev libwebkit2gtk-4.1-dev \\
  libayatana-appindicator3-dev librsvg2-dev \\
  libssl-dev libasound2-dev libdbus-1-dev pkg-config patchelf`}</code>
      </pre>

      <h2>Initial setup</h2>
      <pre>
        <code>{`git clone https://github.com/laadtushar/edytlab.git
cd edytlab
pnpm install
cargo build --workspace    # first build: 5–20 min
pnpm tauri:dev             # dev mode; incremental builds take under 30 s`}</code>
      </pre>

      <h2>Project structure</h2>
      <pre>
        <code>{`apps/
  desktop/            Tauri shell — React frontend + Rust bridge
  cli/                Headless one-turn agent driver (E2E tests)
crates/
  ai/                 LLM providers, agent loop, keychain
  app-core/           App state and command logic, no Tauri (ADR 0012)
  tools/              115 audio-editing tools
  session/            Session DAG data model and store
  audio-decoder/      File decode (symphonia)
  audio-dsp/          Sample-level DSP shared by tools and render
  audio-engine/       DSP graph and render
  audio-time/         Time-stretch and pitch-shift
  audio-analysis/     BPM, key, beat grid
  recorder/           Microphone capture to WAV; recording-latency measurement; the punch-in's monitor and take
  ml-demucs/          Stem separation (HT-Demucs on ONNX; run by separate_stems)
  ml-diarize/         Speaker diarization (pyannote's pipeline on ONNX; the diarize tool runs it)
  ml-whisper/         Transcription (ONNX Whisper; run by transcribe)
  ml-pipeline/        Shared ONNX runtime gate (finds the bundled library), model downloader (called by the user's Download click), inference cache
  memory/             Global/project markdown memory
  skills/             User skill library
  agent_profiles/     Per-session model + tool profiles
  mcp/                MCP client: server lifecycle
  mcp-server/         edytlab-mcp: the tools over stdio MCP for one project
  web-server/         edytlab-server: app commands over HTTP (hosted version, in progress)
docs/                 Comprehensive technical documentation
website/              Next.js marketing site (this site)`}</code>
      </pre>

      <h2>Running tests</h2>
      <p>
        The full acceptance gate. CI runs the same steps, with{" "}
        <code>cargo nextest</code> in place of plain <code>cargo test</code>:
      </p>
      <pre>
        <code>{`cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=1
pnpm --filter @edytlab/desktop test
pnpm --filter @edytlab/desktop test:slow-scheduler
pnpm --filter @edytlab/desktop typecheck
pnpm --filter @edytlab/desktop typecheck:e2e
pnpm --filter @edytlab/desktop test:e2e    # Playwright, Chromium`}</code>
      </pre>
      <pre>
        <code>{`cargo test -p ai                          # single crate
cargo test -p tools test_normalize        # single test
pnpm --filter @edytlab/desktop test:watch # vitest watch mode`}</code>
      </pre>
      <blockquote>
        With plain <code>cargo test</code>, <code>--test-threads=1</code> is
        required because some AI crate tests share a model-catalogue cache that
        is not safe for concurrent access. CI uses <code>cargo nextest</code>,
        which runs each test in its own process, so it does not need it.
      </blockquote>

      <h2>Architecture overview</h2>
      <ol>
        <li>
          <strong>Frontend</strong> — React 19 + Vite + Tailwind in a Tauri
          WebView. All state lives in Rust.
        </li>
        <li>
          <strong>Rust application layer</strong> — about 110 Tauri commands in{" "}
          <code>commands/</code>. Manages <code>Workspace</code>: Store,
          Dispatcher, Agent, Clipboard.
        </li>
        <li>
          <strong>Rust crates</strong> — AI subsystem, tool dispatcher,
          session DAG, audio engine, ML pipeline, each testable alone.
        </li>
      </ol>
      <p>
        Full design:{" "}
        <a
          href={`${siteConfig.github}/blob/main/docs/architecture.md`}
          target="_blank"
          rel="noopener noreferrer"
        >
          architecture.md
        </a>
        .
      </p>

      <h2>The MCP server</h2>
      <p>
        <code>crates/mcp-server</code> builds <code>edytlab-mcp</code>, which
        serves the same tools over stdio MCP so Claude Code, Claude Desktop or
        Cursor can drive one project. It depends on the tools, session, audio
        engine and skills crates, and not on the AI crate, an HTTP stack or the
        keychain, so it makes no network request. Run it from a checkout:
      </p>
      <pre>
        <code>{`cargo run -p mcp-server --bin edytlab-mcp -- --project <dir> --mode read`}</code>
      </pre>
      <ul>
        <li>
          <code>--mode read|edit|full</code> picks the tools served (edit is
          the default). The lists are pinned by name in{" "}
          <code>crates/tools/src/tiers.rs</code>, and a tool is in no tier until it is
          classified there.
        </li>
        <li>
          A tool with a path argument needs an entry in{" "}
          <code>crates/tools/src/confine.rs</code>: reads resolve under the project or an{" "}
          <code>--import-dir</code>, writes under <code>exports/</code> or an{" "}
          <code>--export-dir</code>. A test fails until it has one.
        </li>
        <li>
          <code>edit</code> and <code>full</code> hold a cross-process lock on
          the project, so the app and a writing server cannot both have it
          open; <code>read</code> works beside the app.
        </li>
        <li>
          The project&apos;s tracks, buses, markers and history are resources,
          and the skills in <code>~/.edytlab/skills/</code> are prompts.
        </li>
      </ul>
      <p>
        Design record:{" "}
        <a
          href={`${siteConfig.github}/blob/main/docs/adr/0010-mcp-server-mode.md`}
          target="_blank"
          rel="noopener noreferrer"
        >
          ADR 0010
        </a>
        ; working rules:{" "}
        <a
          href={`${siteConfig.github}/blob/main/docs/agents/mcp-server.md`}
          target="_blank"
          rel="noopener noreferrer"
        >
          docs/agents/mcp-server.md
        </a>
        . The binary ships with the app and as a release asset from v0.10.0.
      </p>

      <h2>Adding a new audio tool</h2>
      <ol>
        <li>
          Create <code>crates/tools/src/tool/my_tool.rs</code> implementing the{" "}
          <code>Tool</code> trait (<code>name</code>, <code>schema</code>,{" "}
          <code>invoke</code>).
        </li>
        <li>
          Register it in <code>ToolDispatcher::default_dispatcher()</code> in{" "}
          <code>crates/tools/src/dispatcher.rs</code>.
        </li>
        <li>
          Write tests covering valid input, invalid input, and edge cases.
        </li>
        <li>
          Regenerate <code>docs/tools-reference.md</code> and document the tool
          in the <Link href="/docs/tools">Audio Tools Reference</Link> — tests fail
          until both list it.
        </li>
      </ol>
      <p>
        Step by step, with code, in{" "}
        <a
          href={`${siteConfig.github}/blob/main/docs/contributing.md`}
          target="_blank"
          rel="noopener noreferrer"
        >
          contributing.md §6
        </a>
        .
      </p>

      <h2>Adding a new LLM provider</h2>
      <ol>
        <li>
          Implement the <code>LlmProvider</code> trait in{" "}
          <code>crates/ai/src/provider.rs</code>.
        </li>
        <li>
          Add it to <code>SUPPORTED_PROVIDER_IDS</code> and the{" "}
          <code>provider_from_id()</code> factory.
        </li>
        <li>
          Give it an arm in <code>crates/ai/src/models.rs</code> so its model
          list loads.
        </li>
        <li>
          Update <code>ProviderId</code> in <code>tauri-bridge.ts</code> and the
          provider list in <code>Settings.tsx</code>. Keychain slots need no
          code — they are keyed by provider id.
        </li>
      </ol>
      <p>
        Details in{" "}
        <a
          href={`${siteConfig.github}/blob/main/docs/contributing.md`}
          target="_blank"
          rel="noopener noreferrer"
        >
          contributing.md §7
        </a>
        .
      </p>

      <h2>Commit and PR process</h2>
      <ul>
        <li>
          Branch naming: <code>claude/feature/&lt;kebab-summary&gt;</code> or{" "}
          <code>claude/fix/&lt;kebab-summary&gt;</code>.
        </li>
        <li>
          Commits follow{" "}
          <a
            href="https://www.conventionalcommits.org"
            target="_blank"
            rel="noopener noreferrer"
          >
            Conventional Commits
          </a>
          : <code>feat(tools): add spectral repair tool</code>.
        </li>
        <li>Open PRs as drafts. Flip to ready when CI passes.</li>
        <li>PRs are squash-merged. One concern per PR.</li>
        <li>Run the full acceptance gate before pushing; CI blocks merge on any failure.</li>
      </ul>

      <h2>CI / release pipeline</h2>
      <p>
        <code>ci.yml</code> runs on every push to main and every PR: fmt →
        clippy → cargo test → frontend tests → frontend build, on macOS 15,
        Windows latest and Ubuntu 24.04, plus a Playwright job (Chromium) and
        the website&rsquo;s tests.
      </p>
      <p>
        On a green main push, at most once every four hours,{" "}
        <code>auto-release.yml</code> tags{" "}
        <code>v&lt;version&gt;-dev.&lt;run&gt;</code> and dispatches{" "}
        <code>release-dev.yml</code>, which builds unsigned installers for
        macOS, Windows and Linux. Signed releases are manual dispatches that
        wait on signing certificates; every release so far is unsigned.
      </p>
      <p>
        Every installer carries ONNX Runtime 1.23.2 (and, on Windows, the
        Visual C++ runtime DLLs it imports), fetched by{" "}
        <code>scripts/fetch-ml-runtime.sh</code> and checked by{" "}
        <code>scripts/installer-ml-runtime.py check</code> before upload. The
        pin is in <code>apps/desktop/src-tauri/ml-runtime.json</code>. A build
        from source has none unless <code>ORT_DYLIB_PATH</code> names one, and
        Settings says so. The runtime carries no model.
      </p>

      <h2>Documentation</h2>
      <p>
        All documentation is in <code>docs/</code>:{" "}
        <a
          href={`${siteConfig.github}/tree/main/docs`}
          target="_blank"
          rel="noopener noreferrer"
        >
          github.com/laadtushar/edytlab/tree/main/docs
        </a>
        . Update docs in the same PR as the code.
      </p>
    </DocShell>
  );
}
