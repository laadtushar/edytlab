# Claude Code skills, plugins and subagents for edytlab

Researched 2026-12-31. Nothing was installed or changed; this file is the only write.

## Bottom line

The repo is not short of skills. It has too many loaded, several of them twice, and most are for
other kinds of work. In order:

1. **Trim** the plugins that have nothing to do with edytlab (section 3).
2. **De-duplicate** the three copies of the Matt Pocock-style skills (section 3).
3. **On the local (Windows) machine**, add the two official LSP plugins and, if the token cost is
   acceptable, `security-guidance`.
4. **For repo-specific work** (gates, sweep, PR evidence, release), write small skills in
   `.claude/skills/`. No third-party plugin covers these.
5. **Add no third-party Tauri or Rust pack.** None met the bar (section 4).

## 1. Observed facts

### The environment

- `.claude/settings.json` declares the `claude-plugins-official` marketplace and enables only
  `mattpocock-skills@claude-plugins-official`. There is no `.mcp.json`.
- `.gitignore` ignores `.claude/*` except `settings.json` and `skills/`, so a committed
  `.claude/agents/` or `.claude/hooks/` file needs a new exception.
- `.serena/project.yml` exists (language: rust), so Serena has been set up on this checkout before.
- This cloud session loads plugins synced from the claude.ai account, including `mattpocock-skills`
  and `supermatt` side by side, `delphi-dev`, twelve `sci-*` bundles, `claude-science`, `finance`.
- The session's skill listing says it was "shortened to save room": descriptions are already being cut.
- Connectors for Sentry, Supabase, Mintlify and Vercel are already connected in this session.
- `rust-analyzer` is on PATH as a rustup shim, but the pinned 1.94 toolchain lacks the component
  (`Unknown binary 'rust-analyzer'`). `typescript-language-server` is not installed.
- The repo already has a set of advisory review bots (CLAUDE.md, "Advisory bots").
- `apps/desktop/e2e-native` already drives the real Tauri app over WebDriver.

### How Claude Code behaves

- **Cloud sessions do not start plugin language servers**, so LSP plugins give no diagnostics or
  navigation there. [code intelligence](https://code.claude.com/docs/en/plugins/code-intelligence.md)
- **Cloud sessions do not add marketplaces listed in the repo's `extraKnownMarketplaces`**, and do
  not get user-scope plugins. Repo skills, agents, hooks (single-repo sessions) and `.mcp.json` do
  carry over. Plugins for cloud are added at claude.ai.
  [cloud environments](https://code.claude.com/docs/en/cloud-environments.md)
- A project-scope `enabledPlugins` entry turns a plugin on for collaborators but does not download it;
  each runs `claude plugin install <name>@<marketplace> --scope project` once.
  [install](https://code.claude.com/docs/en/plugins/install.md)
- A plugin can execute arbitrary code with your privileges; hooks, MCP and LSP processes run outside
  the sandbox; marketplace auto-update can change files after you reviewed them.
  [plugin security](https://code.claude.com/docs/en/plugins/security.md)
- Synced plugins are keyed `<name>@synced`. `false` in the user or project `enabledPlugins` keeps one
  out of **terminal** sessions; `syncClaudeAiPlugins: false` stops syncing on a machine.
  [loading](https://code.claude.com/docs/en/plugins/loading.md)
- The skill listing gets 1% of the context window; on overflow, descriptions of the least-used
  skills are dropped first. `/context`, `/doctor` and `/skill-doctor` show the cost.
  [skills](https://code.claude.com/docs/en/skills.md)

### The marketplaces

- [anthropics/claude-plugins-official](https://github.com/anthropics/claude-plugins-official): about
  51k stars, Apache-2.0, head `c9308d8` (2026-12-18) in my clone; 316 entries (appendix).
- Its README says third-party listings in `marketplace.json` are **being phased out**, new
  submissions go to claude.ai/directory, and Anthropic does not control or verify what third-party
  plugins contain. So "in the official marketplace" is not a safety stamp.
- [anthropics/skills](https://github.com/anthropics/skills): about 214k stars, pushed 2026-12-22.
  GitHub reports no repo-level licence. `mcp-builder` covers Python and Node/TypeScript only;
  `webapp-testing` is Python Playwright. edytlab needs Rust and `@playwright/test`.
- No official-marketplace entry is for Tauri, Cargo/Clippy or GitHub Actions (name and description search).

## 2. Recommendations

Versions are what the official marketplace clone held on 2026-12-31. Dates are the last commit
touching the plugin's folder.

### 2.1 `rust-analyzer-lsp` (add; local only)

- **Adds:** type errors right after an edit, go-to-definition and references across `crates/`.
  A workspace this size makes text search expensive. Nothing installed does this, except Serena
  if you actually run it.
- **Install:** `rustup component add rust-analyzer`, then
  `/plugin install rust-analyzer-lsp@claude-plugins-official`
- **Source:** [folder](https://github.com/anthropics/claude-plugins-official/tree/main/plugins/rust-analyzer-lsp), v1.0.0, 2026-11-05.
- **Risk:** low. Anthropic-owned, no hooks; it launches your own binary. Memory use is high while
  indexing, and it competes with `cargo` builds on a small machine.

### 2.2 `typescript-lsp` (add; local only)

- **Adds:** the same for `apps/desktop/src` and `website/`.
- **Install:** `npm install -g typescript-language-server typescript`, then
  `/plugin install typescript-lsp@claude-plugins-official`
- **Source:** [folder](https://github.com/anthropics/claude-plugins-official/tree/main/plugins/typescript-lsp), v1.0.0, 2026-11-05.
- **Risk:** low. Diagnostics do not replace `typecheck` (`tsc -b` over three programs).

Install both at **user scope**. Committing them would not help cloud sessions, and a collaborator
without the binaries gets an error.

### 2.3 `security-guidance` (consider; local, user scope)

- **Adds:** continuous review, which `/security-review` (manual) does not: pattern warnings on edit,
  a model review of the diff at the end of each turn and on commit and push, and a local live-key
  search on commit. Useful for `web-server` (auth, path confinement, quotas) and `tools::confine`.
  The key search automates part of the sweep's `sk-ant-`, `sk_` check, but not all of it.
- **Install:** `/plugin install security-guidance@claude-plugins-official`
- **Source:** [folder](https://github.com/anthropics/claude-plugins-official/tree/main/plugins/security-guidance), v2.0.27, 2026-12-15.
- **Risk:** medium. Hooks on SessionStart, prompt submit, every edit, `git commit`/`push` and Stop.
  It `pip` installs the Agent SDK and needs Python 3.8+. Reviews use the newest Opus by default, so
  they cost tokens (`ENABLE_STOP_REVIEW=0` or `SECURITY_REVIEW_MODEL` reduce that).
- **Skip it** if you run many parallel agents: its README notes shared worktrees can confuse the
  Stop review.

### 2.4 Occasional use: install, run, disable

| Plugin | Use | Install | Version, date | Note |
|---|---|---|---|---|
| `claude-security` | One deep audit of `web-server` before a hosted change ships | `/plugin install claude-security@claude-plugins-official` | 0.13.1, 2026-11-25 | Multi-agent and expensive. Has Bash-guard hooks and a mod that reads scan agents' traffic |
| `claude-md-management` | Periodic audit of CLAUDE.md and `docs/agents/` | `/plugin install claude-md-management@claude-plugins-official` | 1.0.0, 2026-10-15 | Can write CLAUDE.md after approval. This file is curated; review any addition |
| `skill-creator` | Writing and evaluating the repo skills in 2.6 | `/plugin install skill-creator@claude-plugins-official` | folder 2026-10-15 | Check first: the session already lists `anthropic-skills:skill-creator`; if that is enough, skip |
| `mcp-server-dev` | Only if packaging MCPB or adding a remote MCP server | `/plugin install mcp-server-dev@claude-plugins-official` | folder 2026-12-16 | Not Rust-specific; ADR 0010 and `mcp-server.md` govern `edytlab-mcp` |

All four sit under `plugins/` in the Anthropic repo.

### 2.5 `playwright-cli` skill (optional; local)

- **Adds:** an agent-driven browser for reproducing UI bugs and capturing PR evidence with fewer
  tokens than an MCP server. It ships references for tracing, video and PR attachments.
- **Install:** `npm install -g @playwright/cli@0.1.27` then `playwright-cli install --skills=claude`
  (version from the repo's `package.json`; I did not check the npm registry).
- **Source:** [microsoft/playwright-cli](https://github.com/microsoft/playwright-cli), Apache-2.0,
  about 16k stars, pushed 2026-12-29.
- **Risk:** low to medium (global npm install). The skill lands in `.claude/skills/`, which is
  committed here, so keep it out of a commit unless you mean to vendor it.
- **Skip** if `/run` and the browser tools you have already cover screenshots.

### 2.6 Repo-local skills, hooks and one subagent (highest fit; my inference)

These encode rules that exist only in this repo. Each is short and points at the guide; it must not
copy it. Nothing here is third-party code. All are proposals and need your approval.

| Piece | What it does | Notes |
|---|---|---|
| Skill `gates` | Picks and runs the acceptance gates for the files changed | Includes the cloud cargo env vars from `cloud-sessions.md` |
| Skill `pr-evidence` | The `evidence/pr-N` branch flow and embed URL | Source of truth: `.github/workflows/pr-evidence.yml` |
| Skill `release-day` | The seven ordered steps | `disable-model-invocation: true` |
| Subagent `staleness-sweep` | Read-only: given a diff, lists unguarded copies to update | Needs the `.gitignore` exception; a skill with `context: fork` avoids that |
| SessionStart hook | Cloud setup: `pnpm install`, toolchain components | The `session-start-hook` skill is already available |
| PostToolUse hook | `rustfmt` on edited `.rs` files | Cheap; prevents a red `fmt --check` |

Frontmatter and hook format: [skills](https://code.claude.com/docs/en/skills.md),
[sub-agents](https://code.claude.com/docs/en/sub-agents.md), [hooks](https://code.claude.com/docs/en/hooks.md).

## 3. Remove or disable (context cost)

Figures are characters of skill, agent and command descriptions in the synced plugin folders. They
are a relative measure, **not** tokens actually loaded, because the listing is capped.

### Irrelevant to edytlab

| Plugin | Description characters | Why |
|---|---|---|
| `huggingface-skills` | 13,008 | Training, Spaces, SageMaker. edytlab only runs ONNX models. Turn on only for model research |
| `sci-*` (12 bundles) | about 11,150 | Biology and chemistry |
| `delphi-dev` | 10,674 | Delphi/Pascal, mostly Portuguese |
| `claude-science` | 10,379 | Research analysis; also an MCP server and a "Plugin Rules" block |
| `ai` | 2,881 | Pydantic AI (Python) migrations |
| `market-researcher` | 2,400 | Equity research |
| `finance` | 2,139 | Accounting; also database and mail MCP servers |
| `cowork-plugin-management` | 629 | Cowork plugin authoring |
| `pdf-viewer` | 489 | PDF forms and signing |

### Relevant to the owner but not to coding sessions in this repo

`marketing`, `product-management`, `design`, `data`, `productivity`: each bundles many MCP servers.
Keep for the work they suit; turn off for code sessions. `gsap-skills` matters only for `website/`
or video work.

### `vercel` (judgement call)

58 entries, 21,821 characters (the largest), plus SessionStart hooks that run on startup, resume,
clear and compact and inject Vercel guidance, and a skill-use telemetry hook. Only `website/` is on
Vercel, and the Vercel connector already gives the tools. I recommend off by default.

### Duplicates

- `mattpocock-skills` (enabled by the repo and synced) and `supermatt` overlap on code-review, tdd,
  diagnosing-bugs, research, prototype, domain-modeling, codebase-design, grilling,
  writing-for-agents and resolving-merge-conflicts. **Keep `supermatt`** (it adds `pr`, `qa`,
  `dependency-vetting`), disable the synced `mattpocock-skills`, and consider removing the repo's
  entry. Keep the entry if other contributors rely on it.
- `code-review` exists as built-in `/code-review`, `engineering:code-review` and two copies above.
- `frontend-design` is already installed.

### How

Cloud: turn them off at [claude.ai/customize/plugins](https://claude.ai/customize/plugins). That is
account-wide. Terminal, this repo only (merge into `.claude/settings.json`, or into
`.claude/settings.local.json` to keep it personal):

```json
{
  "enabledPlugins": {
    "delphi-dev@synced": false,
    "claude-science@synced": false,
    "finance@synced": false,
    "market-researcher@synced": false,
    "huggingface-skills@synced": false,
    "ai@synced": false,
    "pdf-viewer@synced": false,
    "cowork-plugin-management@synced": false,
    "vercel@synced": false,
    "mattpocock-skills@synced": false,
    "mattpocock-skills@claude-plugins-official": false
  }
}
```

Add the `sci-*` names the same way. Check each id with `claude plugin list` first.

## 4. Do not add

| Candidate | Reason |
|---|---|
| `actionbook/rust-skills` (1.9k stars, 2026-08-23) | Its UserPromptSubmit hook regex matches words such as "how", "why", "API", "HTTP", so it fires on most prompts and runs a script. GitHub reports no licence, though the README badge says MIT |
| `leonardomso/rust-skills` (912 stars, MIT, 2026-11-26) | Safe-looking (rules, no hooks seen) but generic advice that overlaps clippy and `docs/agents`. Not worth the context |
| `dchuk/claude-code-tauri-skills` (36 stars) | No licence; last push 2026-01-20; dozens of skills |
| `pinkpixel-dev/tauri-skills` (4 stars, Apache-2.0, 2026-08-08) | 53 skills of context for an app whose conventions are already written. Read a single skill as reference if needed |
| Tauri 2 skill package from OpenAEC (6 stars, MIT, 2026-09-15) | Same reasoning; 27 skills |
| `hypothesi/mcp-server-tauri` (349 stars, MIT, 2026-12-10) | The best Tauri candidate, but it requires a bridge plugin in the app that serves a WebSocket (port 9223). `e2e-native` already drives the app |
| `sentry` ([getsentry/plugin-claude](https://github.com/getsentry/plugin-claude), MIT, v1.4.8) | Vendor-owned and sound, but duplicates the Sentry connector |
| `supabase` ([supabase-community/supabase-plugin](https://github.com/supabase-community/supabase-plugin), v0.1.17) | Duplicates the connector. The desktop uses `@supabase/auth-js` for sign-in only |
| `mintlify` ([mintlify/mintlify-claude-plugin](https://github.com/mintlify/mintlify-claude-plugin), MIT) | Duplicates the connector, which serves the writing guide |
| `playwright` (official marketplace) | Runs `npx @playwright/mcp@latest`, unpinned; overlaps browser tools you have |
| `serena` (official marketplace) | Runs `uvx` from the Git default branch, unpinned. If you want it, pin a release yourself. Do not run it beside `rust-analyzer-lsp` |
| `github`, `context7` | Needs a token / a further remote service; `gh api` and Firecrawl search cover it |
| `commit-commands` | `commit-push-pr` does everything in one message with `gh pr create`, which cloud sessions refuse (GraphQL); ignores draft-first and the commit footer |
| `code-review`, `pr-review-toolkit`, `code-simplifier`, `feature-dev` | Already covered. `code-review` uses `gh pr` commands |
| `superpowers` | A whole methodology that overlaps `supermatt` and would compete with CLAUDE.md |
| `hookify` | Runs `python3` on every tool call and prompt. Write the few hooks you need directly |
| `ralph-loop`, `remember` | Unattended loops sit badly with auto-squash-merge; a second memory system duplicates the existing one |
| `coderabbit`, `sonarqube`, `semgrep`, `aikido` | The CI bots already cover review and scanning |
| `claude-code-setup` | Recommends automations; this report does that job |
| `example-skills` from anthropics/skills | Twelve mostly unrelated skills in one plugin |

## 5. Not verified

- I installed nothing, so no plugin's runtime behaviour, token estimate or Windows behaviour is
  tested. `/plugin` shows per-plugin "every turn" and "when invoked" token estimates; check there.
- What is enabled on the Windows machine's `~/.claude`. Everything here about it is inference.
- Whether project-level `@synced: false` affects cloud sessions; the docs promise terminal only.
- No GitHub Actions skill was audited. Search found small or aggregator-hosted ones; I reviewed none
  in code, so I recommend none. Running `actionlint` and `zizmor` directly is the alternative
  (a CI change, out of scope here).
- Star counts and push dates come from a GitHub data provider on 2026-12-31. Third-party code was
  only skimmed (manifests, hooks, READMEs), not audited.
- `delphi-dev` ships a `hooks/fix-encoding.ts`; I saw no `hooks.json` registering it.

## 6. Connectors (claude.ai MCP connectors)

Added by the main session after the subagent's report, from this session's connector list, a
`git grep` of the repo for each service on 2026-12-31, and the project's hosting decisions.

**How removal works (observed).** Connectors are set per claude.ai account at
https://claude.ai/customize/connectors, not per repo, and each tool can be turned off there. This
account is shared, so removing a connector removes it from every chat on the account, including work
that has nothing to do with edytlab. Turning a connector's tools off is the reversible step.

| Connector | edytlab use (evidence) | Verdict |
|---|---|---|
| Supabase | Hosted sign-in, project `edytlab` | Keep |
| Sentry | Release workflows, 30 files | Keep |
| Vercel | `website/` hosting | Keep |
| Resend | Supabase custom SMTP | Keep |
| Cloudflare | DNS for the app domain; Turnstile bot check (19 files) | Keep one; `Cloudflare_Developer_Platform` duplicates it now the Workers move is off |
| Mintlify | Docs site | Keep |
| DeepSource, FOSSA | Advisory bots in CLAUDE.md | Keep |
| Groq | An app provider (62 files) | Keep |
| Hugging Face | Model downloads (30 files, `ml.yml`) | Keep |
| Firecrawl | Research and scraping | Keep |
| ElevenLabs, Higgsfield | Marketing voice and video (marketing/) | Keep one of each: both are connected twice (`ElevenLabs` + `Elevenlabs_MCP`, `Higgsfield_AI` + `Higgsfield_MCP`) |
| Render, Railway, Neon | No repo use; hosting options rejected 23 Dec (Oracle chosen) | Turn off for this work |
| Modal | Rejected for hosting, but the fallback if the Mumbai capacity check ends on 6 Jan 2027 without a server | Keep until 6 Jan, then decide |
| PostHog | Only in old plans (3 files), no code | Turn off unless analytics is planned |
| AWS Marketplace, Adaption, Advait AI, Kaggle | No repo use | Not needed for edytlab |
| Ahrefs, OpenSEO | No repo use; could serve edytlab.com SEO | Not needed for coding; keep if SEO work is planned |
| Gmail, Google Calendar, Google Drive, Kiwi.com, PubMed, Clinical Trials, Lacuna Research | Not edytlab; likely used by other chats on the account | Leave as they are |

Inference: the context cost of a connector in a session is its tool names (deferred until searched),
so unused connectors cost less than unused plugins, whose skill descriptions load every turn.

## Before committing this file

`docs.json` publishes `docs/` through Mintlify, and `.mintignore` does not exclude `docs/research/`.
Add `/docs/research/` to `.mintignore` (and run the docs and `tools` crate tests) or keep this file
out of the repo.

## Appendix: the official marketplace

316 entries on 2026-12-31. Full list with descriptions:
[marketplace.json](https://github.com/anthropics/claude-plugins-official/blob/main/.claude-plugin/marketplace.json).

**Anthropic-owned (`plugins/`, 41), with what each is:**

- `agent-sdk-dev`: Development kit for working with the Claude Agent SDK
- `champion-kit`: Help Claude Code champions run hackathons and office hours, find patterns worth ...
- `clangd-lsp`: C/C++ language server (clangd) for code intelligence
- `claude-code-setup`: Analyze codebases and recommend tailored Claude Code automations such as hooks, ...
- `claude-md-management`: Tools to maintain and improve CLAUDE.md files - audit quality, capture session ...
- `claude-security`: Find and fix vulnerabilities before attackers exploit them
- `code-modernization`: Guided modernization for any legacy codebase: start with /modernize, get an ...
- `code-review`: Automated code review for pull requests using multiple specialized agents with ...
- `code-simplifier`: Agent that simplifies and refines code for clarity, consistency, and ...
- `commit-commands`: Commands for git commit workflows including commit, push, and PR creation
- `csharp-lsp`: C# language server for code intelligence
- `cwc-makers`: Onboard a Code-with-Claude Makers Cardputer with one /maker-setup command
- `explanatory-output-style`: Adds educational insights about implementation choices and codebase patterns ...
- `feature-dev`: Comprehensive feature development workflow with specialized agents for codebase ...
- `frontend-design`: Create distinctive, production-grade frontend interfaces with high design ...
- `gopls-lsp`: Go language server for code intelligence and refactoring
- `hookify`: Easily create custom hooks to prevent unwanted behaviors by analyzing ...
- `jdtls-lsp`: Java language server (Eclipse JDT.LS) for code intelligence
- `kotlin-lsp`: Kotlin language server for code intelligence
- `learning-output-style`: Interactive learning mode that requests meaningful code contributions at ...
- `lua-lsp`: Lua language server for code intelligence
- `math-olympiad`: Solve competition math (IMO, Putnam, USAMO) with adversarial verification that ...
- `math-proof`: Two skills for hard mathematics problems, each ending in a self-contained ...
- `mcp-server-dev`: Skills for designing and building MCP servers that work seamlessly with Claude
- `mcp-tunnels`: Connect Claude to a private MCP server through an Anthropic MCP tunnel
- `php-lsp`: PHP language server (Intelephense) for code intelligence
- `playground`: Creates interactive HTML playgrounds
- `plugin-dev`: Comprehensive toolkit for developing Claude Code plugins
- `pr-review-toolkit`: Comprehensive PR review agents specializing in comments, tests, error handling, ...
- `project-artifact`: Generate and publish a living project status page
- `pyright-lsp`: Python language server (Pyright) for type checking and code intelligence
- `ralph-loop`: Interactive self-referential AI loops for iterative development, implementing ...
- `receipts`: A personal Claude Code impact report for justifying your usage to a manager or ...
- `ruby-lsp`: Ruby language server for code intelligence and analysis
- `rust-analyzer-lsp`: Rust language server for code intelligence and analysis
- `security-guidance`: Security review for Claude-generated code
- `session-report`: Generate an explorable HTML report of Claude Code session usage
- `skill-creator`: Create new skills, improve existing skills, and measure skill performance
- `swift-lsp`: Swift language server (SourceKit-LSP) for code intelligence
- `theme-examples`: An example plugin to read, copy and change: thirty-eight animated backdrops ...
- `typescript-lsp`: TypeScript/JavaScript language server for enhanced code intelligence

**Third-party, vendored in `external_plugins/` (14):** asana, context7, discord, fakechat, firebase, github, gitlab, imessage, laravel-boost, linear,
playwright, serena, telegram, terraform

**Third-party, fetched from the vendor's repo (261), by category (a name says what product it serves):**

*automation*: browser-use, synthflow, zyte-web-data

*database*: aiven, alloydb, alloydb-omni, altimate-code, azure-cosmos-db-assistant,
azure-sql-developer, bigdata-com, bigquery-data-analytics, clickhouse, clickhouse-best-practices,
cloud-sql-mysql, cloud-sql-postgresql, cloud-sql-sqlserver, cockroachdb, databases-on-aws,
databricks, datahub-skills, dataproc, dataverse, duckdb-skills, firestore-native,
informatica-for-claude-platform, knowledge-catalog, looker, mongodb, mongodb-atlas, neon, oracledb,
pinecone, planetscale, qdrant-skills, redis-development, sap-hana-cli, spanner, supabase,
vsql-extension-builder, zilliz

*deployment*: azure, cloudflare, deploy-on-aws, google-cloud-storage, hostinger, railway, render,
valtown, vercel

*design*: adobe-for-creativity, canva, figma, hyperframes, miro, runway-api, superdesign,
ui-theme-designer

*development*: agentforce-adlc, amd-skills, apollo-skills, appwrite, astronomer-data-agents,
atomic-agents, aws-agents, aws-agents-for-devsecops, aws-amplify, aws-core, aws-data-analytics,
aws-serverless, aws-startup-advisor, base44, boltz, buildkite, catalyst-by-zoho, cds-mcp,
chrome-devtools-mcp, circle-skills, ckeditor, codspeed, confidence, data, data-agent-kit,
datarobot-agent-skills, deepeval, dominodatalab, expo, firecrawl, forge-skills, gitkraken, greptile,
huggingface-skills, idmp-plugin, liquid-lsp, liquid-skills, lovable, lumen, mattpocock-skills,
mcp-apps, mercadopago, mergify, microsoft-docs, migration-to-aws, mintlify, modern-web-guidance,
netlify-skills, netsuite-suitecloud, nvidia-skills,
oracle-ai-data-platform-workbench-databricks-migrator,
oracle-ai-data-platform-workbench-engineer-agent,
oracle-ai-data-platform-workbench-spark-connectors, outputai, paypal, pixeltable, postman,
preset-cli-skills, pydantic-ai, qodo, qodo-standards, qt-development-skills, quarkus-agent, rc,
resend, revenuecat, rill, sagemaker-ai, salesforce-development, sanity, sap-cds-mcp,
sap-ux-fiori-tools, sap-mdk-server, scandit-sdk, servicenow-sdk, setup-agent-analytics,
setup-mcp-agent-analytics, shopify-ai-toolkit, snowflake-cortex-code, sourcegraph,
streaming-skills-plugin, stripe, sumup, superpowers, tavily, teamcity-cli, togetherai-skills,
twilio-developer-kit, ui5, ui5-modernization, ui5-typescript-conversion, unity,
unreal-engine-skills-for-claude-code, wix, xcode, zoom-plugin

*learning*: learn-with-coursera

*location*: amazon-location-service, mapbox

*migration*: aws-transform

*monitoring*: amplitude, dash0, datadog, fullstory, grafana-assistant, grafana-cloud-mcp,
grafana-mcp, honeycomb, incident-io, langfuse-observability, logfire, logrocket, mlflow, newrelic,
noibu, pagerduty, posthog, rootly, sentry, sentry-cli, langfuse, dynatrace

*productivity*: airtable, airwallex-agentos, apollo, atlassian, atlassian-twg-cli,
blackrock-advisor-center-plugin, box, carbone-skill, carta-cap-table, carta-crm, carta-investors,
chronograph-gp, chronograph-lp, circleback, clay, coderabbit, desktop-commander, dropbox, exa,
gc-ai, govtribe, hunter, intercom, intuit-quickbooks, leadfeeder, legalzoom, linq-alpha, lusha,
monday-crm, netsuite-ai-companion, netsuite-finance-analyst, notion, pendo-analytics, pendo-guides,
pendo-orchestrate, pigment, save-to-spotify, shippo, slack, spotify-ads-api, vanguard-advisor-tools,
vibe-prospecting, windsor-ai, youdotcom-agent-skills, zapier, zocks-advisor, zoominfo,
activecampaign, hubspot-sales, wingspan, amazon-selling-partner

*security*: 42crunch-api-security-testing, auth0, crowdsec, crowdstrike-falcon-foundry,
crowdstrike-falcon-fusion, duende-skills, jfrog, semgrep, sonarqube, sonatype-guide,
stackhawk-hawkscan, stackhawk-api, vanta, vanta-mcp-plugin, workos, zscaler

*testing*: growthbook

*uncategorised*: ai-plugins, aikido, atlan, brightdata-plugin, cloudinary, data-engineering,
fastly-agent-toolkit, fiftyone, nightvision, nimble, postiz, prisma, remember, build-with-wordpress

