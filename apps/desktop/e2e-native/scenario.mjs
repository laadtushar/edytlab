/**
 * The real app, driven over WebDriver: the checks the Chromium harness
 * (`e2e/`) cannot make, because they depend on Tauri itself — the
 * `tauri://` protocol that delivers the Content Security Policy, the media
 * server and the read scope it serves (the window's only way to read a
 * file since #1370), and real IPC (#334).
 *
 * Not in CI yet: it needs a built app plus `tauri-driver` and the
 * platform's WebDriver. On Linux:
 *
 *   apt-get install webkit2gtk-driver xvfb
 *   cargo install tauri-driver --locked
 *   pnpm --filter @edytlab/desktop exec tauri build --debug --no-bundle
 *   Xvfb :99 & DISPLAY=:99 HOME=$(mktemp -d) tauri-driver --port 4444 &
 *   OTHER_PROJECT=<empty dir holding inside.wav> DISPLAY=:99 \
 *     node apps/desktop/e2e-native/scenario.mjs target/debug/edytlab-desktop <some.wav>
 *
 * It prints what happened as JSON. Expected: the waveform drawn, no
 * render error, fonts loaded, compare and a project outside app data at
 * status 200, `/etc/hostname` refused by the media server (a 404 without
 * CORS, so `blocked TypeError`), `asset:` not loading at all, and exactly
 * two violations, both deliberate: `connect-src https://example.com/` and
 * `connect-src asset://localhost/...`.
 */
const BASE = "http://127.0.0.1:4444";
async function wd(method, path, body) {
  const r = await fetch(BASE + path, { method, headers: { "content-type": "application/json" }, body: body ? JSON.stringify(body) : undefined });
  const j = await r.json();
  if (!r.ok) throw new Error(`${method} ${path}: ${JSON.stringify(j).slice(0, 500)}`);
  return j.value;
}
export async function session(app) {
  const v = await wd("POST", "/session", { capabilities: { alwaysMatch: { "tauri:options": { application: app } } } });
  const id = v.sessionId;
  return {
    exec: (script, args = []) => wd("POST", `/session/${id}/execute/sync`, { script, args }),
    execAsync: (script, args = []) => wd("POST", `/session/${id}/execute/async`, { script, args }),
    close: () => wd("DELETE", `/session/${id}`),
  };
}

// Full scenario against the real app. Prints a JSON verdict.
export async function scenario(app, wav) {
  const s = await session(app);
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const waitFor = async (script, what, ms = 20000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) { if (await s.exec(script)) return true; await sleep(250); }
    throw new Error("timed out waiting for " + what);
  };
  const recorder = "window.__v = window.__v || []; if (!window.__vOn) { window.__vOn = true; document.addEventListener('securitypolicyviolation', e => window.__v.push(e.violatedDirective + ' ' + e.blockedURI)); } return true;";
  const out = {};
  try {
    await waitFor("return !!window.__TAURI_INTERNALS__ && !!document.querySelector('[data-testid=empty-state], [data-testid=ruler]')", "app");
    // Real IPC: load the file straight into the default project.
    out.load = await s.execAsync("const done = arguments[arguments.length - 1]; window.__TAURI_INTERNALS__.invoke('batch_load', { paths: [arguments[0]] }).then(v => done({ ok: v }), e => done({ err: String(e) }));", [wav]);
    await s.exec("location.reload(); return true;");
    await sleep(1500);
    await waitFor("return !!document.querySelector('[data-testid=ruler]')", "ruler after reload");
    await s.exec(recorder);
    out.csp = await s.exec("return (document.querySelector('meta[http-equiv=\"Content-Security-Policy\"]') || {}).content || null");
    out.cspHeader = await s.execAsync("const done = arguments[arguments.length - 1]; fetch(location.href).then(r => done(r.headers.get('content-security-policy')), e => done('fetch failed ' + e));");
    // The lane drew: WaveSurfer painted bars from the outline the backend sent.
    await waitFor(`const c = [...document.querySelectorAll('[data-testid=timeline-lane-waveform]')].flatMap(el => [...(el.firstElementChild?.shadowRoot?.querySelectorAll('canvas') || [])]);
      return c.some(cv => { const x = cv.width && cv.height && cv.getContext('2d'); if (!x) return false; const d = x.getImageData(0,0,cv.width,cv.height).data; for (let i=3;i<d.length;i+=4) if (d[i]) return true; return false; });`, "waveform ink");
    out.waveform = "drawn";
    // Preview renders through IPC and the mix player streams it from the media server.
    await s.exec("document.querySelector('[data-testid=render-preview-button]').click(); return true;");
    await waitFor("return !document.querySelector('[data-testid=render-error]') && document.body.innerText.includes('preview') || !!document.querySelector('[data-testid=status-bar-mix-stale]') === false", "preview", 30000);
    await sleep(3000);
    out.renderError = await s.exec("return document.querySelector('[data-testid=render-error]')?.innerText || null");
    // Fonts from the bundle.
    out.fonts = await s.execAsync("const done = arguments[arguments.length - 1]; document.fonts.load('400 16px \"Geist Variable\"').then(f => done(f.filter(x => x.status === 'loaded').length), e => done(String(e)));");
    // Spectrogram: the plugin starts a Worker from a blob: URL.
    out.spectrogram = await s.exec("const b = document.querySelector('[data-testid=spectrogram-btn]'); if (!b) return 'no button'; b.click(); return 'clicked';");
    await sleep(3000);
    // What the policy should refuse.
    out.remoteFetch = await s.execAsync("const done = arguments[arguments.length - 1]; fetch('https://example.com/').then(r => done('allowed ' + r.status), e => done('blocked ' + e.name));");
    // Every file read goes through the media server (#1370).
    const media = "const I = window.__TAURI_INTERNALS__; const url = (b, p) => b + '/file?p=' + encodeURIComponent(p);";
    out.outOfScope = await s.execAsync(`const done = arguments[arguments.length - 1]; ${media} I.invoke('media_server_url').then(b => fetch(url(b, '/etc/hostname'))).then(r => done('status ' + r.status), e => done('blocked ' + e.name));`);
    // The asset protocol is gone.
    out.assetGone = await s.execAsync("const done = arguments[arguments.length - 1]; fetch('asset://localhost/%2Fetc%2Fhostname').then(r => done('allowed ' + r.status), e => done('blocked ' + e.name));");
    // A compare render lands in the project's preview cache (#575), which
    // the project's grant covers by name, as it does the transport's.
    out.compare = await s.execAsync("const done = arguments[arguments.length - 1]; " + media + " I.invoke('get_session_head').then(h => I.invoke('prepare_compare', { a: h, b: h })).then(r => I.invoke('media_server_url').then(b => fetch(url(b, r.a_path)))).then(r => done('status ' + r.status), e => done('err ' + e));");
    // A project opened outside app data: its directory is granted on open.
    out.otherProject = await s.execAsync("const done = arguments[arguments.length - 1]; " + media + " I.invoke('open_project', { path: arguments[0] }).then(() => I.invoke('media_server_url')).then(b => fetch(url(b, arguments[0] + '/inside.wav'))).then(r => done('status ' + r.status), e => done('err ' + e));", [process.env.OTHER_PROJECT]);
    await sleep(500);
    out.violations = await s.exec("return window.__v");
  } catch (e) {
    out.error = String(e);
    try { out.violations = await s.exec("return window.__v || null"); out.text = await s.exec("return document.body.innerText.slice(0, 400)"); } catch {}
  } finally {
    await s.close().catch(() => {});
  }
  console.log(JSON.stringify(out, null, 2));
}
await scenario(process.argv[2], process.argv[3]);
