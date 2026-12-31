// JXA: drive the edytlab window through the macOS accessibility tree (WKWebView has no WebDriver).
// Throwaway helper for the #866 simulated-microphone run.
//   osascript -l JavaScript ax.js click <regex> [role]     press the first matching control
//   osascript -l JavaScript ax.js has <regex> [role]       "yes" or "no"
//   osascript -l JavaScript ax.js texts                    every static text and field value, one per line
//   osascript -l JavaScript ax.js type <regex> <text>      focus a text field, replace its text by typing
//   osascript -l JavaScript ax.js popup <regex> <item>     open a pop-up button, pick the item
//   osascript -l JavaScript ax.js open <path>              answer an open panel: Go to Folder, the path, Return, Return
//   osascript -l JavaScript ax.js save <dir> <name>        answer a save panel: type the name, go to the folder, Return
//   osascript -l JavaScript ax.js keys <text>              type into whatever has focus
// A control matches on its title, description or value (its label in the page).
function run(argv) {
  const se = Application("System Events");
  const procs = se.processes.whose({ name: { _beginsWith: "edytlab" } });
  if (procs.length === 0) throw new Error("no edytlab process");
  const p = procs[0];
  p.frontmost = true;
  delay(0.2);
  const attr = (e, k) => { try { const v = e.attributes.byName(k).value(); return v === null || v === undefined ? "" : String(v); } catch (_) { return ""; } };
  const role = (e) => { try { return e.role(); } catch (_) { return ""; } };
  const label = (e) => [attr(e, "AXTitle"), attr(e, "AXDescription"), attr(e, "AXValue")].join(" ").trim();
  // A control matches when its title, description or value does, each on its own (WebKit often
  // repeats an aria-label as both title and description, and a radio's value is "0" or "1").
  const matches = (e, re) => ["AXTitle", "AXDescription", "AXValue"].some((k) => { const v = attr(e, k); return v !== "" && re.test(v.trim()); });
  function find(re, wantRole) {
    let n = 0, hit = null;
    function walk(e, d) {
      if (hit || n++ > 6000 || d > 45) return;
      const r = role(e);
      if ((!wantRole || r === wantRole) && r !== "AXStaticText" && r !== "AXGroup" && r !== "AXWindow" && matches(e, re)) { hit = e; return; }
      let kids = [];
      try { kids = e.uiElements(); } catch (_) {}
      for (const k of kids) walk(k, d + 1);
    }
    for (const w of p.windows()) walk(w, 0);
    return hit;
  }
  function press(e) {
    try { e.actions.byName("AXPress").perform(); return; } catch (_) {}
    const q = e.position(), s = e.size();
    se.click({ at: [q[0] + s[0] / 2, q[1] + s[1] / 2] });
  }
  const [cmd, a, b] = argv;
  const re = a ? new RegExp(a, "i") : null;
  if (cmd === "click") {
    const e = find(re, b);
    if (!e) throw new Error(`no control matching /${a}/${b ? " (" + b + ")" : ""}`);
    press(e);
    return `pressed ${role(e)} "${label(e).slice(0, 60)}"`;
  }
  if (cmd === "has") return find(re, b) ? "yes" : "no";
  if (cmd === "texts") {
    const out = [];
    let n = 0;
    function walk(e, d) {
      if (n++ > 8000 || d > 45) return;
      const r = role(e);
      if (r === "AXStaticText" || r === "AXTextField" || r === "AXHeading") { const v = attr(e, "AXValue") || attr(e, "AXTitle"); if (v) out.push(v); }
      let kids = [];
      try { kids = e.uiElements(); } catch (_) {}
      for (const k of kids) walk(k, d + 1);
    }
    for (const w of p.windows()) walk(w, 0);
    return out.join("\n");
  }
  if (cmd === "type") {
    const e = find(re, "AXTextField") || find(re, "AXTextArea");
    if (!e) throw new Error(`no text field matching /${a}/`);
    try { e.focused = true; } catch (_) { press(e); }
    delay(0.2);
    se.keystroke("a", { using: "command down" });
    se.keystroke(b);
    return `typed into "${label(e).slice(0, 40)}"`;
  }
  if (cmd === "popup") {
    const e = find(re, "AXPopUpButton");
    if (!e) throw new Error(`no pop-up matching /${a}/`);
    press(e);
    delay(0.6);
    const want = new RegExp(b, "i");
    let item = null;
    for (const w of [e, ...p.windows()]) {
      try { for (const m of w.menus()) for (const it of m.menuItems()) if (!item && want.test(it.title())) item = it; } catch (_) {}
    }
    if (item) { item.click(); return `picked "${b}"`; }
    // WebKit's <select> menu has no accessible items here (run 11), so step through it with the
    // arrow keys and read the pop-up's value back after each try.
    se.keyCode(53);
    for (let k = 1; k <= 6; k++) {
      delay(0.4);
      press(e);
      delay(0.6);
      for (let i = 0; i < k; i++) { se.keyCode(125); delay(0.15); }
      se.keyCode(36);
      delay(0.6);
      const v = String(attr(e, "AXValue") || attr(e, "AXTitle") || "");
      if (want.test(v)) return `picked "${v}" with the arrow keys`;
    }
    throw new Error(`no menu item /${b}/`);
  }
  if (cmd === "open" || cmd === "save") {
    delay(1.0);
    if (cmd === "save") { se.keystroke("a", { using: "command down" }); se.keystroke(b); delay(0.3); }
    se.keystroke("g", { using: ["command down", "shift down"] });
    delay(1.0);
    // Set the Go to Folder field's value through its accessibility element: typed keys lost the
    // leading "/" to the field's completion in run 2. Fall back to typing if that is refused.
    let set = "";
    try {
      const f = p.attributes.byName("AXFocusedUIElement").value();
      f.value = a;
      delay(0.3);
      set = String(f.value());
    } catch (e) { set = "error: " + e.message; }
    if (set !== a) { se.keystroke("a", { using: "command down" }); se.keystroke(a); }
    delay(0.5);
    se.keyCode(36); // Return: go to the folder (or select the file)
    delay(1.0);
    se.keyCode(36); // Return: the panel's default button
    delay(1.0);
    return `${cmd} panel answered with ${a}${b ? " / " + b : ""} (go-to field read back "${set}")`;
  }
  if (cmd === "keys") { se.keystroke(a); return "typed"; }
  if (cmd === "allow-mic") {
    // macOS's own microphone prompt, if the pre-grant did not take: press Allow (stated in the results).
    for (const name of ["UserNotificationCenter", "CoreServicesUIAgent", "tccd", "SecurityAgent"]) {
      const ps = se.processes.whose({ name: name });
      if (ps.length === 0) continue;
      for (const w of ps[0].windows()) {
        try {
          for (const b of w.buttons()) if (/^Allow$/i.test(b.title() || b.name() || "")) {
            // An AX press on this system alert is ignored, so hand back its centre for a real click.
            const [x, y] = b.position(), [bw, bh] = b.size();
            return `at ${Math.round(x + bw / 2)},${Math.round(y + bh / 2)} in ${name}`;
          }
        } catch (_) {}
      }
    }
    // Fallback: the prompt in front of the app's own window.
    const e = find(/^Allow$/i, "AXButton");
    if (e) { press(e); return "pressed Allow (found under the app)"; }
    return "no microphone prompt";
  }
  throw new Error("unknown command " + cmd);
}
