/**
 * A local stand-in for Supabase Auth, for the browser suite against the real
 * server (ADR 0013 §9 rows 7 and 10). No Supabase project exists yet, and the
 * suite must not need the network, so this answers the few endpoints that
 * `@supabase/auth-js` (PKCE email link) and `edytlab-server` call:
 *
 * - `POST /auth/v1/otp`: "sends" the link. Nothing is emailed; the link is
 *   kept and `GET /__test/link?email=` hands it to the test, which opens it
 *   as a person would from their inbox.
 * - `POST /auth/v1/token?grant_type=pkce|refresh_token`, `GET /auth/v1/user`,
 *   `POST /auth/v1/logout`: the session, as Supabase answers it
 *   (https://supabase.com/docs/reference/api, GoTrue's routes).
 * - `GET /auth/v1/.well-known/jwks.json`: one ES256 key; tokens are signed
 *   with it and carry the claims the server checks (`iss`, `aud`, `role`,
 *   `sub` as a UUID, `is_anonymous`, `amr`).
 * - `DELETE /auth/v1/admin/users/:id`: account deletion's admin call, with
 *   the secret key in `apikey` as Supabase requires; the test reads
 *   `GET /__test/deleted` to see it was made.
 * - `POST /__test/user {email}`: makes the user now and answers their id, so
 *   a test can put a project in their folder before they first sign in.
 *
 * `node supabase-standin.mjs <port> [secret-key]`. Plain HTTP on loopback, which the
 * server accepts for a loopback project URL only.
 */

import { createHash, generateKeyPairSync, randomBytes, randomUUID, sign } from "node:crypto";
import { createServer } from "node:http";

const port = Number(process.argv[2] ?? 54321);
const secretKey = process.argv[3] ?? "";
const origin = `http://127.0.0.1:${port}`;
const issuer = `${origin}/auth/v1`;

const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
const kid = randomUUID();
const jwk = { ...publicKey.export({ format: "jwk" }), kid, alg: "ES256", use: "sig" };

const b64 = (b) => Buffer.from(b).toString("base64url");
const users = new Map(); // email -> {id, email}
const links = new Map(); // email -> latest link
const codes = new Map(); // auth code -> {email, challenge, method}
const refresh = new Map(); // refresh token -> email
const deleted = [];

function userFor(email) {
  if (!users.has(email)) users.set(email, { id: randomUUID(), email });
  return users.get(email);
}

function jwt(user, method) {
  const now = Math.floor(Date.now() / 1000);
  const head = b64(JSON.stringify({ alg: "ES256", typ: "JWT", kid }));
  const body = b64(
    JSON.stringify({
      iss: issuer,
      aud: "authenticated",
      role: "authenticated",
      sub: user.id,
      email: user.email,
      iat: now,
      exp: now + 3600,
      is_anonymous: false,
      session_id: randomUUID(),
      aal: "aal1",
      amr: [{ method, timestamp: now }],
      app_metadata: { provider: "email", providers: ["email"] },
      user_metadata: {},
    }),
  );
  const sig = sign("sha256", Buffer.from(`${head}.${body}`), { key: privateKey, dsaEncoding: "ieee-p1363" });
  return `${head}.${body}.${b64(sig)}`;
}

function userJson(user) {
  const at = new Date().toISOString();
  return {
    id: user.id,
    aud: "authenticated",
    role: "authenticated",
    email: user.email,
    email_confirmed_at: at,
    confirmed_at: at,
    last_sign_in_at: at,
    app_metadata: { provider: "email", providers: ["email"] },
    user_metadata: {},
    identities: [],
    created_at: at,
    updated_at: at,
    is_anonymous: false,
  };
}

function session(email, method) {
  const user = userFor(email);
  const rt = b64(randomBytes(24));
  refresh.set(rt, email);
  return {
    access_token: jwt(user, method),
    token_type: "bearer",
    expires_in: 3600,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
    refresh_token: rt,
    user: userJson(user),
  };
}

/** The test sites' origins: http on 127.0.0.1 or localhost, any port. */
const LOOPBACK_ORIGIN = /^http:\/\/(127\.0\.0\.1|localhost):\d{1,5}$/;

function send(res, status, body) {
  res.writeHead(status, { "Content-Type": "application/json" });
  res.end(body === undefined ? "" : JSON.stringify(body));
}

const server = createServer(async (req, res) => {
  // The page calls Supabase from its own origin, as it does in production.
  // Only the test sites, all on loopback, are let in.
  const from = req.headers.origin;
  if (typeof from === "string" && LOOPBACK_ORIGIN.test(from)) {
    res.setHeader("Access-Control-Allow-Origin", from);
    res.setHeader("Vary", "Origin");
  }
  res.setHeader("Access-Control-Allow-Headers", "apikey, authorization, content-type, x-client-info, x-supabase-api-version");
  res.setHeader("Access-Control-Allow-Methods", "GET, POST, PUT, DELETE, OPTIONS");
  if (req.method === "OPTIONS") return send(res, 204);
  const url = new URL(req.url, origin);
  let raw = "";
  for await (const chunk of req) raw += chunk;
  const body = raw ? JSON.parse(raw) : {};

  if (req.method === "GET" && url.pathname === "/auth/v1/.well-known/jwks.json") {
    return send(res, 200, { keys: [jwk] });
  }
  if (req.method === "POST" && url.pathname === "/auth/v1/otp") {
    const email = String(body.email ?? "").toLowerCase();
    if (!email.includes("@")) return send(res, 400, { code: "validation_failed", msg: "Invalid email" });
    const code = randomUUID();
    codes.set(code, { email, challenge: body.code_challenge, method: body.code_challenge_method });
    const redirect = url.searchParams.get("redirect_to") ?? "/";
    const link = new URL(redirect);
    link.searchParams.set("code", code);
    links.set(email, link.toString());
    return send(res, 200, {});
  }
  if (req.method === "POST" && url.pathname === "/auth/v1/token") {
    const grant = url.searchParams.get("grant_type");
    if (grant === "pkce") {
      const entry = codes.get(body.auth_code);
      codes.delete(body.auth_code);
      if (!entry) return send(res, 400, { code: "flow_state_not_found", msg: "invalid flow state" });
      const verifier = String(body.code_verifier ?? "");
      const expected =
        entry.method === "s256" || entry.method === "S256"
          ? createHash("sha256").update(verifier).digest("base64url")
          : verifier;
      if (expected !== entry.challenge) return send(res, 403, { code: "bad_code_verifier", msg: "code challenge does not match" });
      return send(res, 200, session(entry.email, "otp"));
    }
    if (grant === "refresh_token") {
      const email = refresh.get(body.refresh_token);
      refresh.delete(body.refresh_token);
      if (!email) return send(res, 400, { code: "refresh_token_not_found", msg: "Invalid Refresh Token" });
      return send(res, 200, session(email, "token_refresh"));
    }
    return send(res, 400, { code: "unsupported_grant_type", msg: grant });
  }
  if (req.method === "GET" && url.pathname === "/auth/v1/user") {
    const token = (req.headers.authorization ?? "").replace(/^Bearer /, "");
    const sub = JSON.parse(Buffer.from(token.split(".")[1] ?? "", "base64url").toString() || "{}").sub;
    const user = [...users.values()].find((u) => u.id === sub);
    return user ? send(res, 200, userJson(user)) : send(res, 401, { code: "bad_jwt", msg: "invalid JWT" });
  }
  if (req.method === "POST" && url.pathname === "/auth/v1/logout") return send(res, 204);
  const admin = /^\/auth\/v1\/admin\/users\/([0-9a-f-]{36})$/.exec(url.pathname);
  if (req.method === "DELETE" && admin) {
    // As Supabase: the admin API takes only the project's secret key.
    if (!secretKey || req.headers.apikey !== secretKey) {
      return send(res, 401, { code: "no_authorization", msg: "This endpoint requires a valid secret key" });
    }
    deleted.push(admin[1]);
    for (const [email, u] of users) if (u.id === admin[1]) users.delete(email);
    return send(res, 200, {});
  }
  if (req.method === "GET" && url.pathname === "/__test/link") {
    const link = links.get(String(url.searchParams.get("email")).toLowerCase());
    return link ? send(res, 200, { link }) : send(res, 404, { error: "no link sent" });
  }
  // A user made before they sign in, so a test can seed their folder on the server.
  if (req.method === "POST" && url.pathname === "/__test/user") {
    return send(res, 200, { id: userFor(String(body.email ?? "").toLowerCase()).id });
  }
  if (req.method === "GET" && url.pathname === "/__test/deleted") return send(res, 200, { deleted });
  if (req.method === "GET" && url.pathname === "/health") return send(res, 200, {});
  return send(res, 404, { code: "not_found", msg: `${req.method} ${url.pathname}` });
});

server.listen(port, "127.0.0.1", () => process.stdout.write(`supabase stand-in on ${origin}\n`));
