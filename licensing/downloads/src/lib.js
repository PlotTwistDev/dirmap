// Filescape downloads Worker: dl.filescape.app.
//
// Every official download link points here. The Worker answers straight away with a redirect to
// the file on R2 (downloads.filescape.app), and only afterwards, in the background, writes one
// anonymous row to its own D1 database (filescape-downloads). So:
//
// - a download never waits for, or fails because of, the database: the redirect is decided from
//   the address alone, with no I/O at all;
// - it can't touch licensing: this is a separate Worker with a separate database. It only reads
//   the public release announcement (api.filescape.app/v1/release), to know which version
//   "latest" is, and that read happens after the redirect has been sent;
// - only the files in FILES can be redirected to, always on downloads.filescape.app, so it can't
//   be used as an open redirect;
// - nothing about the person is stored: no IP address, user agent, cookie or licence. Where the
//   download came from is kept only as the country Cloudflare gives the request and the site
//   (and, when the site sends it, the page path) the link was clicked on. The IP and
//   user agent are only used in memory, for a few minutes, to tell a repeated request or a bot
//   from a new download (see `seen`).
//
// The admin site (licence Worker, admin.filescape.app/downloads) reads the same database, and
// can pause downloads there (the dl_switch table, migration 0003). While they're paused every
// download link answers with a "downloads are paused" page instead of the file (`pausedPage`),
// and GET /status tells the website to hide its download buttons. That is the one read this
// Worker makes before answering, at most every 30 seconds per instance; if the database can't be
// read, the last known state stands (on, for a new instance), so a database problem never stops
// downloads.
//
// The Worker entry point is index.js (a Worker's main module may only export handlers); this file
// holds the rest, so the tests can reach it.

export const R2_BASE = "https://downloads.filescape.app";
export const SITE_DOWNLOADS = "https://filescape.app/#download";
const RELEASE_URL = "https://api.filescape.app/v1/release";

// The downloads there are. The key is the R2 object name after `latest/` or `<version>/`. Add a
// line here (and upload the file under that name) to offer a new one, such as an ARM64 build.
export const FILES = {
  // The installer from 0.3.1 on (0.3.0 and earlier: the zip); the zip is windows-portable.
  windows: { os: "windows", arch: "x64", package: "installer" },
  "windows-portable": { os: "windows", arch: "x64", package: "zip" },
  "windows-arm64": { os: "windows", arch: "arm64", package: "zip" },
  macos: { os: "macos", arch: "universal", package: "dmg" },
  "linux-appimage": { os: "linux", arch: "x64", package: "appimage" },
  "linux-deb": { os: "linux", arch: "x64", package: "deb" },
  "linux-rpm": { os: "linux", arch: "x64", package: "rpm" },
  linux: { os: "linux", arch: "x64", package: "tar.gz" },
  "linux-arm64-appimage": { os: "linux", arch: "arm64", package: "appimage" },
};

// `?via=` values that are kept. Anything else falls back to what the Referer says.
const SOURCES = new Set(["website", "app", "account", "docs"]);
const VERSION_RE = /^\d{1,4}\.\d{1,4}\.\d{1,4}(?:-[0-9A-Za-z.]{1,20})?$/;
const CAMPAIGN_RE = /^[a-z0-9][a-z0-9-]{0,39}$/;

// Known automated clients. Link previews (chat apps, social sites) are kept apart from crawlers.
const PREVIEW_RE = /facebookexternalhit|facebot|twitterbot|slackbot|slack-imgproxy|discordbot|linkedinbot|whatsapp|telegrambot|skypeuripreview|redditbot|embedly|iframely|pinterest|vkshare|w3c_validator|mastodon|bluesky|cardyb|applebot|google-pageRenderer|snapchat|viber|line\/|kakaotalk|teams|outlook|microsoft office|zoom/i;
const BOT_RE = /bot\b|bot\/|crawl|spider|slurp|archiver|headless|phantom|python-requests|python-urllib|aiohttp|httpx|go-http-client|okhttp|java\/|apache-httpclient|libwww|scrapy|node-fetch|undici|axios|guzzle|ruby|lighthouse|pingdom|uptime|monitor|check|scan|preview|github-camo|virustotal|wordpress/i;
const CLI_RE = /^(curl|wget|aria2|powershell|winhttp|homebrew|chocolatey|scoop)/i;

// Abuse limits, per Worker instance. Above them the download still works; it just isn't recorded.
const PER_CLIENT_PER_10_MIN = 12;
const PER_INSTANCE_PER_MIN = 1200;

/** What a link asks for, or null when it isn't one of ours. Decided from the address only. */
export function parseLink(url) {
  const parts = url.pathname.split("/").filter(Boolean);
  let version = null;
  let file;
  if (parts.length === 1) {
    file = parts[0];
  } else if (parts.length === 2 && parts[0] === "latest") {
    file = parts[1];
  } else if (parts.length === 2 && VERSION_RE.test(parts[0])) {
    version = parts[0];
    file = parts[1];
  } else {
    return null;
  }
  if (!Object.prototype.hasOwnProperty.call(FILES, file)) return null;
  const object = `${version ?? "latest"}/${file}`;
  return { file, version, object, target: `${R2_BASE}/${object}`, ...FILES[file] };
}

/** stable, beta or development, from a version's pre-release part. */
export function channelOf(version) {
  if (!version) return "stable";
  const pre = version.split("-")[1]?.toLowerCase();
  if (!pre) return "stable";
  if (pre.startsWith("beta") || pre.startsWith("rc")) return "beta";
  return "development";
}

/** Which kind of request this is. Only `download` and `update` count as estimated real ones. */
export function kindOf(request, via) {
  const h = request.headers;
  const purpose = `${h.get("sec-purpose") ?? ""} ${h.get("purpose") ?? ""} ${h.get("x-moz") ?? ""}`.toLowerCase();
  if (/prefetch|prerender|preview/.test(purpose)) return "prefetch";
  if (isInternal(request) || via === "test") return "internal";
  const ua = h.get("user-agent") ?? "";
  if (!ua.trim()) return "bot";
  if (PREVIEW_RE.test(ua)) return "preview";
  if (CLI_RE.test(ua)) return "cli";
  if (BOT_RE.test(ua)) return "bot";
  return via === "app" ? "update" : "download";
}

/** website, app, account, docs, referral or direct. Only the kind of site, never its address. */
export function sourceOf(request, via) {
  if (via && SOURCES.has(via)) return via;
  const ref = request.headers.get("referer");
  if (!ref) return "direct";
  try {
    const host = new URL(ref).hostname.toLowerCase();
    if (host === "filescape.app" || host === "www.filescape.app") return "website";
    if (host === "account.filescape.app") return "account";
    if (host.endsWith(".filescape.app")) return "website";
    return "referral";
  } catch {
    return "direct";
  }
}

/** The two-letter country Cloudflare gives the request (no address is ever looked at here). */
export function countryOf(request) {
  const c = String(request.cf?.country ?? "").toUpperCase();
  return /^[A-Z][A-Z0-9]$/.test(c) ? c : null;
}

// A path part that could be a token, a key or an id someone wouldn't want kept.
const TOKENISH_RE = /^[A-Za-z0-9_-]{32,}$/;

/**
 * The site and page the link was clicked on, from the Referer: host (without www. or m.) and,
 * when the site sends it, the path only. Never the query string or fragment.
 */
export function referrerOf(request) {
  const ref = request.headers.get("referer");
  if (!ref) return { host: null, path: null };
  let u;
  try {
    u = new URL(ref);
  } catch {
    return { host: null, path: null };
  }
  if (u.protocol === "android-app:") return { host: u.hostname.toLowerCase().slice(0, 100) || null, path: null };
  if (u.protocol !== "https:" && u.protocol !== "http:") return { host: null, path: null };
  const host = u.hostname.toLowerCase().replace(/^(?:www|m|mobile)\./, "").slice(0, 100);
  if (!host) return { host: null, path: null };
  let path = null;
  try {
    const p = decodeURIComponent(u.pathname);
    const parts = p.split("/").filter(Boolean);
    const personal = p.includes("@") || parts.some((x) => TOKENISH_RE.test(x));
    if (parts.length && !personal) path = ("/" + parts.join("/")).slice(0, 120);
  } catch {
    path = null;
  }
  return { host, path };
}

/** A resumed download: a range that doesn't start at the beginning. */
export function isResume(request) {
  const m = /bytes=(\d+)-/.exec(request.headers.get("range") ?? "");
  return !!m && Number(m[1]) > 0;
}

export function day(ms) {
  return new Date(ms).toISOString().slice(0, 10);
}

// ---- In-memory state, per Worker instance (instances come and go; nothing here is stored) ----

// A random value made on the instance's first request (Workers don't allow it at start-up), so
// the short-lived keys below can't be matched to anything outside this instance.
let SALT = null;
const seen = new Map(); // key -> last time (ms)
const counts = new Map(); // client key -> [window start, n]
let minute = [0, 0];

async function hash(s) {
  SALT ??= crypto.getRandomValues(new Uint8Array(16)).join(".");
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(SALT + s));
  return [...new Uint8Array(d).slice(0, 12)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function prune(now) {
  if (seen.size < 5000 && counts.size < 5000) return;
  for (const [k, t] of seen) if (now - t > 30 * 60_000) seen.delete(k);
  for (const [k, [t]] of counts) if (now - t > 10 * 60_000) counts.delete(k);
}

/** Whether to record, and whether it's a repeat, from a client key kept only in memory. */
export async function throttle(request, link, now) {
  if (now - minute[0] > 60_000) minute = [now, 0];
  if (++minute[1] > PER_INSTANCE_PER_MIN) return { record: false, repeat: false };
  const ip = request.headers.get("cf-connecting-ip") ?? "";
  const ua = request.headers.get("user-agent") ?? "";
  const client = await hash(`${ip}|${ua}`);
  prune(now);
  const c = counts.get(client);
  if (!c || now - c[0] > 10 * 60_000) counts.set(client, [now, 1]);
  else if (++c[1] > PER_CLIENT_PER_10_MIN) return { record: false, repeat: false };
  const key = `${client}|${link.object}`;
  const last = seen.get(key);
  seen.set(key, now);
  return { record: true, repeat: last !== undefined && now - last < 30 * 60_000 };
}

// ---- What version "latest" is: the announced release, checked against R2 ----

let release = { at: 0, version: null };
const heads = new Map(); // object -> { at, etag }
const CACHE_MS = 5 * 60_000;

function b64urlJson(s) {
  const b = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4));
  return JSON.parse(new TextDecoder().decode(Uint8Array.from(b, (c) => c.charCodeAt(0))));
}

async function announced(env, now) {
  if (now - release.at < CACHE_MS) return release.version;
  let version = null;
  try {
    const req = new Request(RELEASE_URL, { headers: { accept: "application/json" } });
    const r = env.LICENCE ? await env.LICENCE.fetch(req) : await fetch(req, { signal: AbortSignal.timeout(3000) });
    if (r.ok) {
      const env_ = (await r.json()).release;
      if (env_?.purpose === "release") {
        const v = b64urlJson(env_.payload)?.version;
        if (typeof v === "string" && VERSION_RE.test(v.replace(/^v/i, ""))) version = v.replace(/^v/i, "");
      }
    }
  } catch {
    // Unknown for now; asked again in 5 minutes.
  }
  release = { at: now, version };
  return version;
}

async function etag(env, object, now) {
  const c = heads.get(object);
  if (c && now - c.at < CACHE_MS) return c.etag;
  let e = null;
  try {
    const h = await env.BUCKET.head(object);
    e = h ? `${h.etag}:${h.size}` : null;
  } catch {
    e = undefined; // couldn't ask
  }
  heads.set(object, { at: now, etag: e });
  return e;
}

/** The version a link gives, and how sure that is. */
export async function versionOf(env, link, now) {
  if (link.version) return { version: link.version, from: "link" };
  const v = await announced(env, now);
  if (!v) return { version: null, from: "unknown" };
  if (!env.BUCKET) return { version: v, from: "announced" };
  const [latest, versioned] = await Promise.all([etag(env, link.object, now), etag(env, `${v}/${link.file}`, now)]);
  if (latest && versioned) return latest === versioned ? { version: v, from: "release" } : { version: null, from: "unknown" };
  return { version: v, from: "announced" };
}

// ---- Recognised campaigns, from the admin site ----

let campaigns = { at: 0, ids: new Set() };

async function campaignOf(env, c, now) {
  if (!c || !CAMPAIGN_RE.test(c)) return null;
  if (now - campaigns.at > 60_000) {
    try {
      const r = await env.DB.prepare("SELECT id FROM dl_campaigns WHERE archived_at IS NULL").all();
      campaigns = { at: now, ids: new Set(r.results.map((x) => x.id)) };
    } catch {
      campaigns = { at: now, ids: campaigns.ids };
    }
  }
  return campaigns.ids.has(c) ? c : null;
}

/** Works out and writes the row. Runs after the redirect has gone; never throws. */
export async function record(env, request, link, url, now) {
  try {
    const t = await throttle(request, link, now);
    if (!t.record) return null;
    const via = (url.searchParams.get("via") ?? "").toLowerCase().slice(0, 20);
    const ref = referrerOf(request);
    const [v, campaign] = await Promise.all([versionOf(env, link, now), campaignOf(env, (url.searchParams.get("c") ?? "").toLowerCase(), now)]);
    const row = {
      at: Math.floor(now / 1000),
      day: day(now),
      file: link.file,
      os: link.os,
      arch: link.arch,
      package: link.package,
      version: v.version,
      version_from: v.from,
      channel: channelOf(v.version),
      source: sourceOf(request, via),
      campaign,
      kind: kindOf(request, via),
      repeat: t.repeat ? 1 : 0,
      resume: isResume(request) ? 1 : 0,
      country: countryOf(request),
      ref_host: ref.host,
      ref_path: ref.path,
    };
    const base = [row.at, row.day, row.file, row.os, row.arch, row.package, row.version, row.version_from, row.channel, row.source, row.campaign, row.kind, row.repeat, row.resume];
    try {
      await env.DB.prepare(
        "INSERT INTO dl_events (at, day, file, os, arch, package, version, version_from, channel, source, campaign, kind, repeat, resume, country, ref_host, ref_path) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
      )
        .bind(...base, row.country, row.ref_host, row.ref_path)
        .run();
    } catch (e) {
      // Migration 0002 not applied yet: still count the download, without where it came from.
      if (!/no (?:such )?column|has no column/i.test(String(e))) throw e;
      await env.DB.prepare(
        "INSERT INTO dl_events (at, day, file, os, arch, package, version, version_from, channel, source, campaign, kind, repeat, resume) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
      )
        .bind(...base)
        .run();
    }
    return row;
  } catch (e) {
    console.error("download not recorded:", String(e));
    return null;
  }
}

// ---- The downloads switch, from the admin site ----

export const PAUSED_TEXT = "Filescape downloads are paused for a little while. Please check back soon.";
const SWITCH_MS = 30_000;
let pause = { at: 0, paused: false, message: null, since: null };

/** Whether downloads are paused, and the message to show. Never throws. */
export async function switchState(env, now) {
  if (!env.DB || now - pause.at < SWITCH_MS) return pause;
  try {
    let timer;
    const read = env.DB.prepare("SELECT paused, message, changed_at FROM dl_switch WHERE id = 1").all();
    const timeout = new Promise((_, no) => (timer = setTimeout(() => no(new Error("timed out")), 2000)));
    const r = (await Promise.race([read, timeout]).finally(() => clearTimeout(timer))).results?.[0];
    const message = typeof r?.message === "string" && r.message.trim() ? r.message.trim().slice(0, 500) : null;
    pause = { at: now, paused: !!r?.paused, message, since: r?.changed_at ?? null };
  } catch (e) {
    // Migration 0003 not applied (no table: on), or D1 unreachable: keep what was known.
    if (!/no such table/i.test(String(e))) console.error("downloads switch not read:", String(e));
    pause = { ...pause, at: now };
  }
  return pause;
}

/** Whether this browser was marked for internal testing on the admin site (it can still download while paused). */
export function isInternal(request) {
  return /(?:^|;\s*)fs_internal=1(?:;|$)/.test(request.headers.get("cookie") ?? "");
}

function escHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

/** The page every download link shows while downloads are paused. */
export function pausedPage(state, method = "GET") {
  const text = escHtml(state.message ?? PAUSED_TEXT);
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>Downloads paused · Filescape</title>
<style>:root{color-scheme:light dark;--bg:#f6f7f9;--card:#fff;--fg:#16181c;--mute:#5d6470;--line:#e3e6ea;--key:#ff6363}@media (prefers-color-scheme:dark){:root{--bg:#0d0e10;--card:#16181c;--fg:#eceef1;--mute:#9aa1ad;--line:#2a2e35}}
body{margin:0;min-height:100vh;display:grid;place-items:center;background:var(--bg);color:var(--fg);font:16px/1.6 system-ui,-apple-system,"Segoe UI",sans-serif;padding:16px;box-sizing:border-box}
main{max-width:480px;background:var(--card);border:1px solid var(--line);border-radius:16px;padding:32px}h1{font-size:22px;margin:0 0 12px}p{margin:0 0 14px;color:var(--mute)}p.msg{color:var(--fg)}a{color:var(--fg)}a.btn{display:inline-block;margin-top:6px;padding:9px 16px;border-radius:999px;background:var(--key);color:#fff;text-decoration:none;font-weight:600}</style></head>
<body><main><h1>Downloads are paused</h1><p class="msg">${text}</p><p>If you already have Filescape, it keeps working as usual, Pro included.</p><a class="btn" href="https://filescape.app/">Back to filescape.app</a></main></body></html>`;
  return new Response(method === "HEAD" ? null : html, {
    status: 503,
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store, private",
      "retry-after": "3600",
      "x-robots-tag": "noindex",
      "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    },
  });
}

/** GET /status, for the website: whether to show the download buttons. */
function status(state) {
  const body = state.paused ? { downloads: "paused", message: state.message ?? PAUSED_TEXT } : { downloads: "on" };
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { "content-type": "application/json", "cache-control": "public, max-age=30", "access-control-allow-origin": "*" },
  });
}

/** Forgets the in-memory caches (tests). */
export function _reset() {
  pause = { at: 0, paused: false, message: null, since: null };
  release = { at: 0, version: null };
  heads.clear();
  campaigns = { at: 0, ids: new Set() };
  seen.clear();
  counts.clear();
  minute = [0, 0];
}

function plain(status, text, extra = {}) {
  return new Response(text, { status, headers: { "content-type": "text/plain; charset=utf-8", "cache-control": "no-store", ...extra } });
}

export const handler = {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    if (url.pathname === "/" || url.pathname === "") return plain(302, "", { location: SITE_DOWNLOADS });
    if (url.pathname === "/health") return plain(200, "ok");
    if (url.pathname === "/status") return status(await switchState(env, Date.now()));
    if (request.method !== "GET" && request.method !== "HEAD") return plain(405, "Method not allowed.", { allow: "GET, HEAD" });
    const link = parseLink(url);
    if (!link) return plain(404, "There's no such Filescape download. See https://filescape.app/#download");
    // Paused on the admin site: a page saying so instead of the file (not counted). A browser
    // marked for internal testing still gets the file, so a fixed build can be checked first.
    const sw = await switchState(env, Date.now());
    if (sw.paused && !isInternal(request)) return pausedPage(sw, request.method);
    // HEAD (link checkers, `curl -I`) gets the same answer but isn't counted.
    if (request.method === "GET" && env.DB) ctx.waitUntil(record(env, request, link, url, Date.now()));
    // 302, not 301, and never cached, so every click comes back here to be counted. The file
    // itself (on R2) keeps its own caching, ranges and resumable downloads.
    return new Response(null, {
      status: 302,
      headers: { location: link.target, "cache-control": "no-store, private", "referrer-policy": "no-referrer", "x-robots-tag": "noindex" },
    });
  },
};
