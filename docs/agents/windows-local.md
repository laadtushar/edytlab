# Windows local machine

The owner's Windows 11 checkout. Read before running git, pnpm or cargo there. A Linux cloud session follows `cloud-sessions.md` instead.

This repo lives at `C:\Users\tusha\Work\Playground\Edytlab\edytlab` on Windows 11.

- **Run `git`, `pnpm` and `cargo` with the PowerShell tool only.** The Bash tool's git binary cannot resolve `/c/...` paths reliably on this machine, and `pnpm` is not on the Bash PATH.
- In PowerShell, prefix every command with `cd "C:\Users\tusha\Work\Playground\Edytlab\edytlab";` or chain with `;`.
- Use the Bash tool for read-only file operations (`find`, `ls`, path inspection), with `/c/Users/tusha/...` Unix-style paths.
