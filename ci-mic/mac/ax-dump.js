// JXA: dump the accessibility tree of the edytlab window (role, subrole, title, description, value, position).
// Usage: osascript -l JavaScript ax-dump.js > tree.txt
function run() {
  const se = Application("System Events");
  const procs = se.processes.whose({ name: { _beginsWith: "edytlab" } });
  if (procs.length === 0) return "no edytlab process";
  const p = procs[0];
  const out = [`process: ${p.name()} frontmost=${p.frontmost()} windows=${p.windows.length}`];
  let n = 0;
  function attr(e, k) { try { const v = e.attributes.byName(k).value(); return v === null ? "" : String(v); } catch (_) { return ""; } }
  function walk(e, depth) {
    if (n++ > 4000 || depth > 40) return;
    let role = "", pos = "";
    try { role = e.role(); } catch (_) {}
    try { const q = e.position(), s = e.size(); pos = `@${q[0]},${q[1]} ${s[0]}x${s[1]}`; } catch (_) {}
    const bits = [role, attr(e, "AXSubrole"), JSON.stringify(attr(e, "AXTitle")), JSON.stringify(attr(e, "AXDescription")),
      JSON.stringify(attr(e, "AXValue").slice(0, 60)), JSON.stringify(attr(e, "AXDOMIdentifier")), pos];
    out.push("  ".repeat(depth) + bits.join(" | "));
    let kids = [];
    try { kids = e.uiElements(); } catch (_) {}
    for (const k of kids) walk(k, depth + 1);
  }
  for (const w of p.windows()) walk(w, 0);
  return out.join("\n");
}
