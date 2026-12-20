# edytlab documentation

Long-form technical documentation for contributors and integrators. Marketing copy lives in `/website`; workflow rules live in [`CLAUDE.md`](../CLAUDE.md).

## Documents

| Document | What it covers |
|----------|---------------|
| [**architecture.md**](./architecture.md) | Full system design: workspace layout, AI subsystem, tool dispatch, session DAG, audio engine, ML pipeline, IPC, security model, data flow, extension points. |
| [**development-guide.md**](./development-guide.md) | Dev setup for macOS/Windows/Linux, daily workflow, testing, debugging, building for release, CI pipeline, common issues, acceptance gate. |
| [**api-reference.md**](./api-reference.md) | Every Tauri command and TypeScript bridge function: signature, parameters, return type, error conditions, examples. |
| [**tools-reference.md**](./tools-reference.md) | All 115 audio-editing tools the agent can call: what each one does and the parameters it takes. Generated from the registry. |
| [**contributing.md**](./contributing.md) | PR workflow, code style, commit conventions, how to add a tool/provider/component, test requirements. |
| [**specs/2026-05-05-conversational-audio-editor-design.md**](specs/2026-05-05-conversational-audio-editor-design.md) | Original product + architecture spec (a 2026-05-05 draft). Historical: it predates the current tool set, providers and platforms, so read `architecture.md` for how edytlab works now. |
| [**specs/2026-10-10-chatgpt-subscription-sign-in.md**](specs/2026-10-10-chatgpt-subscription-sign-in.md) | Research and plan: letting users sign in with ChatGPT so the agent runs on their Plus or Pro plan (OpenAI's open-source plan-usage preview), with the OAuth flow, terms, edytlab code changes and tests. |
| [**adr/**](./adr/README.md) | Architecture decision records: one file per decision a future change could otherwise reopen, with a Built column saying whether `main` matches each. Read the record for an area before reshaping it. |
| [**agents/**](./agents/) | The area guides `CLAUDE.md` points to: design notes and rules per area (providers, ML models, audio store, recording, frontend state, Tauri conventions, agent tools, CI and release, website, MCP server). |
| [**specs/**](./specs/) | Dated design specs (`agentic-chat-ui.md`, `extensibility.md`, `render-concurrency-721.md` and the two above). Historical unless a guide or record cites one as current. |
| [**archive/**](./archive/) | Historical records kept for reference, not current: the original kickoff brief (`HANDOVER.md`). |
| [**packaging-windows.md**](./packaging-windows.md) | Windows signing, WebView2 bootstrapper, the ONNX Runtime and Visual C++ DLLs the installers carry, Authenticode, SmartScreen reputation. Read before touching the Windows leg of `release-signed.yml`. |
| [**saas-evaluation.md**](./saas-evaluation.md) | Whether and how edytlab could run as a browser-based SaaS: what ties it to the desktop, options, costs, privacy, risks, phased plan (#389). |
| [**motion-audit.md**](./motion-audit.md) | The desktop app's motion: the bar a piece of motion has to clear, the shared duration and easing vocabulary, reduced-motion rules, a verdict on every component (animated, left still, or deferred, each with its reason), and what each phase shipped (#211, #528). Read before adding any animation. |
| [**brand/**](./brand/) | Before and after screenshots of the app's brand alignment with the website (violet on zinc, #515): empty state, first-run welcome, two-track session, plan card, chat after a run, Settings and the graph view. Images only. |

## Quick Links

- Adding a tool → [contributing.md §6](./contributing.md#6-adding-a-new-audio-tool)
- Adding a provider → [contributing.md §7](./contributing.md#7-adding-a-new-llm-provider)
- All Tauri commands → [api-reference.md](./api-reference.md)
- Understanding the DAG → [architecture.md §6](./architecture.md#6-session-graph-dag)
- CI not passing → [development-guide.md §10](./development-guide.md#10-common-issues-and-fixes)
- Test commands → [development-guide.md §5](./development-guide.md#5-running-tests)

## Conventions

- Specs go under `docs/specs/` dated `YYYY-MM-DD-<slug>.md`. Append-only — supersede by writing a new one and linking back.
- Operational notes (packaging, signing, CI gotchas) live at the top level of `docs/`.
- Auto-generated docs (rustdoc, .d.ts) are not committed — run `cargo doc --workspace --open` locally.
