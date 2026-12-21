**edytlab v0.10.0.** Edit a project from another AI app with edytlab-mcp, and import Apple Lossless.

- **New: `edytlab-mcp`** serves edytlab's tools to Claude Desktop, Claude Code or any other MCP client, one project at a time. `--mode read` only looks, `edit` (the default) changes the project with every edit undoable in the app, `full` also exports. It makes no network request and needs no API key. It reports progress, can be cancelled, and offers your skills as prompts. While it edits a project, an edytlab window cannot open the same project, and the other way round. It ships in every installer (macOS `/Applications/edytlab.app/Contents/MacOS/edytlab-mcp`, Linux `.deb` `/usr/bin/edytlab-mcp`, Windows beside the app) and as the `edytlab-mcp-0.10.0-<platform>` archives below. Setup: [README](https://github.com/laadtushar/edytlab#use-edytlab-from-another-agent-mcp-server).
- **New:** Apple Lossless (ALAC) M4A files import on every platform, Linux included.
- **Fixed:** a model refusal shows a notice instead of an empty reply and runs none of that step's tool calls; M4A files with a long edit list decode correctly on Windows; stem separation gives back its memory on macOS; the track and capabilities menus ease in.

Full changelog: https://edytlab.com/changelog

---

**Unsigned build.** The Apple Developer ID and Authenticode certificates are not provisioned yet, so these installers and the `edytlab-mcp` archives are not signed or notarized. They are built from a commit that passes the full test suite on all three platforms.

**macOS — “edytlab is damaged and can’t be opened.”** It is not damaged: macOS refuses a quarantined app that Apple has not notarized. Drag the app to Applications, then clear the flag (once per install):

```
xattr -dr com.apple.quarantine /Applications/edytlab.app
```

If you get the milder “unidentified developer” message instead, System Settings → Privacy & Security → **Open Anyway** is enough. The `.dmg` is a universal binary (Apple Silicon and Intel).

**Windows** — SmartScreen blocks the installer: click **More info → Run anyway**.
