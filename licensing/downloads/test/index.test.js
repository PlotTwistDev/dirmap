// node --test test/   (Node 22 or later; uses the built-in SQLite with the real migration)
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { handler as worker, PAUSED_TEXT, parseLink, channelOf, kindOf, sourceOf, referrerOf, countryOf, isResume, record, _reset } from "../src/lib.js";
import entry from "../src/index.js";

const MIGRATION_1 = readFileSync(new URL("../migrations/0001_downloads.sql", import.meta.url), "utf8");
const MIGRATION_2 = MIGRATION_1 + readFileSync(new URL("../migrations/0002_where_from.sql", import.meta.url), "utf8");
const MIGRATION = MIGRATION_2 + readFileSync(new URL("../migrations/0003_switch.sql", import.meta.url), "utf8");
const CHROME = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/** D1's prepare/bind/run/all over node:sqlite. */
function d1(fail = false, migration = MIGRATION) {
  const db = new DatabaseSync(":memory:");
  db.exec(migration);
  return {
    raw: db,
    prepare(sql) {
      let args = [];
      const st = {
        bind: (...a) => ((args = a), st),
        run: async () => {
          if (fail) throw new Error("D1 is down");
          return db.prepare(sql).run(...args);
        },
        all: async () => {
          if (fail) throw new Error("D1 is down");
          return { results: db.prepare(sql).all(...args) };
        },
      };
      return st;
    },
  };
}

function envelope(version) {
  const payload = Buffer.from(JSON.stringify({ version, released_at: 1, signed_at: 1 })).toString("base64url");
  return { release: { format: "filescape-signed/1", purpose: "release", key_id: "k", payload, signature: "s" } };
}

function env({ fail = false, version = "0.3.0", objects = { "latest/macos": "e1", "0.3.0/macos": "e1" } } = {}) {
  return {
    DB: d1(fail),
    LICENCE: { fetch: async () => new Response(JSON.stringify(envelope(version)), { status: 200 }) },
    BUCKET: { head: async (k) => (k in objects ? { etag: objects[k], size: 10 } : null) },
  };
}

function req(path, headers = {}, method = "GET", cf = undefined) {
  const r = new Request(`https://dl.filescape.app${path}`, { method, headers: { "user-agent": CHROME, "cf-connecting-ip": "203.0.113.9", ...headers } });
  if (cf) Object.defineProperty(r, "cf", { value: cf });
  return r;
}

import { beforeEach } from "node:test";
beforeEach(() => _reset());

async function call(e, r) {
  const waits = [];
  const resp = await worker.fetch(r, e, { waitUntil: (p) => waits.push(p) });
  const rows = await Promise.all(waits);
  return { resp, rows };
}

test("links map to fixed R2 files only", () => {
  const l = parseLink(new URL("https://dl.filescape.app/macos"));
  assert.equal(l.target, "https://downloads.filescape.app/latest/macos");
  assert.deepEqual([l.os, l.arch, l.package, l.version], ["macos", "universal", "dmg", null]);
  assert.equal(parseLink(new URL("https://dl.filescape.app/latest/linux-deb")).target, "https://downloads.filescape.app/latest/linux-deb");
  assert.equal(parseLink(new URL("https://dl.filescape.app/0.3.0/windows")).target, "https://downloads.filescape.app/0.3.0/windows");
  for (const bad of ["/evil.com", "/latest/../secret", "/0.3.0/windows/x", "//evil.com/macos", "/https:%2F%2Fevil.com", "/__proto__", "/constructor", "/latest/toString", "/1.2/macos/.."]) {
    assert.equal(parseLink(new URL(`https://dl.filescape.app${bad}`)), null, bad);
  }
});

test("channel comes from the version", () => {
  assert.equal(channelOf("0.3.0"), "stable");
  assert.equal(channelOf("0.4.0-beta.1"), "beta");
  assert.equal(channelOf("0.4.0-rc1"), "beta");
  assert.equal(channelOf("0.4.0-dev.3"), "development");
  assert.equal(channelOf(null), "stable");
});

test("bots, previews, prefetches and command-line tools are told apart", () => {
  const k = (h, via = "") => kindOf(req("/macos", h), via);
  assert.equal(k({}), "download");
  assert.equal(k({}, "app"), "update");
  assert.equal(k({ "user-agent": "Slackbot-LinkExpanding 1.0 (+https://api.slack.com/robots)" }), "preview");
  assert.equal(k({ "user-agent": "Mozilla/5.0 (compatible; Googlebot/2.1)" }), "bot");
  assert.equal(k({ "user-agent": "" }), "bot");
  assert.equal(k({ "user-agent": "curl/8.4.0" }), "cli");
  assert.equal(k({ "sec-purpose": "prefetch;prerender" }), "prefetch");
  assert.equal(k({ cookie: "a=b; fs_internal=1" }), "internal");
  assert.equal(k({}, "test"), "internal");
});

test("source is a kind of site, never an address", () => {
  assert.equal(sourceOf(req("/macos", { referer: "https://filescape.app/" }), ""), "website");
  assert.equal(sourceOf(req("/macos", { referer: "https://account.filescape.app/versions" }), ""), "account");
  assert.equal(sourceOf(req("/macos", { referer: "https://www.reddit.com/r/x" }), ""), "referral");
  assert.equal(sourceOf(req("/macos"), ""), "direct");
  assert.equal(sourceOf(req("/macos"), "app"), "app");
  assert.equal(sourceOf(req("/macos"), "https://evil"), "direct");
  assert.ok(isResume(req("/macos", { range: "bytes=1000-" })));
  assert.ok(!isResume(req("/macos", { range: "bytes=0-" })));
});

test("a download redirects at once and is recorded anonymously", async () => {
  const e = env();
  await e.DB.prepare("INSERT INTO dl_campaigns (id, label, channel, created_at, actor) VALUES ('reddit-launch', 'Reddit', 'reddit', 1, 'a')").run();
  const { resp, rows } = await call(e, req("/macos?via=website&c=reddit-launch&utm_source=secret&email=a@b.c"));
  assert.equal(resp.status, 302);
  assert.equal(resp.headers.get("location"), "https://downloads.filescape.app/latest/macos");
  assert.match(resp.headers.get("cache-control"), /no-store/);
  assert.equal(rows[0].version, "0.3.0");
  assert.equal(rows[0].version_from, "release");
  const stored = e.DB.raw.prepare("SELECT * FROM dl_events").all();
  assert.equal(stored.length, 1);
  const r = stored[0];
  assert.deepEqual([r.os, r.arch, r.package, r.channel, r.source, r.campaign, r.kind, r.repeat], ["macos", "universal", "dmg", "stable", "website", "reddit-launch", "download", 0]);
  const all = JSON.stringify(r);
  assert.ok(!all.includes("203.0.113.9") && !all.includes("Chrome") && !all.includes("secret") && !all.includes("a@b.c"), all);
});

test("an unknown campaign is dropped, a repeat is flagged, HEAD isn't counted", async () => {
  const e = env();
  await call(e, req("/windows?c=made-up"));
  await call(e, req("/windows"));
  await call(e, req("/windows", {}, "HEAD"));
  const rows = e.DB.raw.prepare("SELECT campaign, repeat, version, version_from FROM dl_events ORDER BY id").all();
  assert.equal(rows.length, 2);
  assert.equal(rows[0].campaign, null);
  assert.equal(rows[1].repeat, 1);
  // latest/windows has no versioned twin in this bucket: the announced version, unchecked.
  assert.deepEqual([rows[0].version, rows[0].version_from], ["0.3.0", "announced"]);
});

test("latest that isn't the announced file records no version", async () => {
  const e = env({ objects: { "latest/macos": "old", "0.3.0/macos": "new" } });
  await call(e, req("/macos", { "cf-connecting-ip": "198.51.100.1" }));
  const r = e.DB.raw.prepare("SELECT version, version_from FROM dl_events").get();
  assert.deepEqual([r.version, r.version_from], [null, "unknown"]);
});

test("the database being down never stops a download", async () => {
  const e = env({ fail: true });
  const { resp, rows } = await call(e, req("/linux-appimage", { "cf-connecting-ip": "198.51.100.2" }));
  assert.equal(resp.status, 302);
  assert.equal(resp.headers.get("location"), "https://downloads.filescape.app/latest/linux-appimage");
  assert.equal(rows[0], null);
  // And with no database bound at all.
  const r2 = await worker.fetch(req("/linux-deb"), {}, { waitUntil: () => assert.fail("nothing to record") });
  assert.equal(r2.status, 302);
});

test("the licence server being down records an unknown version", async () => {
  const e = env();
  e.LICENCE = { fetch: async () => { throw new Error("down"); } };
  // A fresh module cache would be needed to drop the 5-minute cache, so call record() directly
  // far enough in the future.
  const later = Date.now() + 10 * 60_000;
  const row = await record(e, req("/macos", { "cf-connecting-ip": "198.51.100.3" }), parseLink(new URL("https://dl.filescape.app/macos")), new URL("https://dl.filescape.app/macos"), later);
  assert.deepEqual([row.version, row.version_from], [null, "unknown"]);
});

test("versioned links, unknown paths and other methods", async () => {
  const e = env();
  const { resp, rows } = await call(e, req("/0.2.0/windows?via=account", { "cf-connecting-ip": "198.51.100.4" }));
  assert.equal(resp.headers.get("location"), "https://downloads.filescape.app/0.2.0/windows");
  assert.deepEqual([rows[0].version, rows[0].version_from, rows[0].source], ["0.2.0", "link", "account"]);
  assert.equal((await call(e, req("/nothing"))).resp.status, 404);
  assert.equal((await call(e, req("/macos", {}, "POST"))).resp.status, 405);
  assert.equal((await call(e, req("/"))).resp.headers.get("location"), "https://filescape.app/#download");
});

test("one client hammering a link stops being recorded", async () => {
  const e = env();
  for (let i = 0; i < 30; i++) await call(e, req("/linux-rpm", { "cf-connecting-ip": "192.0.2.77" }));
  const n = e.DB.raw.prepare("SELECT COUNT(*) AS n FROM dl_events").get().n;
  assert.ok(n <= 12, `${n}`);
});

test("the Worker's main module exports only its handler", () => {
  assert.equal(typeof entry.fetch, "function");
});

test("where a download came from: country and referring page, nothing personal", async () => {
  const ref = (r) => referrerOf(req("/macos", r === undefined ? {} : { referer: r }));
  assert.deepEqual(ref("https://www.reddit.com/r/macapps/comments/1abc2d/filescape_a_disk_map/?utm_source=share&user=bob#c"), { host: "reddit.com", path: "/r/macapps/comments/1abc2d/filescape_a_disk_map" });
  assert.deepEqual(ref("https://www.producthunt.com/"), { host: "producthunt.com", path: null });
  assert.deepEqual(ref("https://m.youtube.com/watch?v=abc"), { host: "youtube.com", path: "/watch" });
  assert.deepEqual(ref("https://example.com/users/bob@example.com/links"), { host: "example.com", path: null });
  assert.deepEqual(ref("https://example.com/share/abcdefghijklmnopqrstuvwxyz0123456789"), { host: "example.com", path: null });
  assert.deepEqual(ref("android-app://com.reddit.frontpage/"), { host: "com.reddit.frontpage", path: null });
  assert.deepEqual(ref("javascript:alert(1)"), { host: null, path: null });
  assert.deepEqual(ref("not a url"), { host: null, path: null });
  assert.deepEqual(ref(undefined), { host: null, path: null });
  assert.equal(ref("https://example.com/" + "a/".repeat(100)).path.length, 120);

  assert.equal(countryOf(req("/macos", {}, "GET", { country: "GB" })), "GB");
  assert.equal(countryOf(req("/macos", {}, "GET", { country: "T1" })), "T1");
  assert.equal(countryOf(req("/macos", {}, "GET", { country: "<script>" })), null);
  assert.equal(countryOf(req("/macos")), null);

  const e = env();
  await call(e, req("/windows", { referer: "https://www.reddit.com/r/windows/comments/9x/post/?share_id=abc" }, "GET", { country: "DE" }));
  const r = e.DB.raw.prepare("SELECT source, country, ref_host, ref_path FROM dl_events").get();
  assert.deepEqual({ ...r }, { source: "referral", country: "DE", ref_host: "reddit.com", ref_path: "/r/windows/comments/9x/post" });
  assert.ok(!JSON.stringify(r).includes("share_id"));
});

test("before migration 0002 downloads are still counted, without where from", async () => {
  const e = env();
  e.DB = d1(false, MIGRATION_1);
  const { rows } = await call(e, req("/macos", { referer: "https://news.ycombinator.com/item" }, "GET", { country: "US" }));
  assert.equal(rows[0].ref_host, "news.ycombinator.com");
  assert.equal(e.DB.raw.prepare("SELECT COUNT(*) AS n FROM dl_events").get().n, 1);
});

// ---- The downloads switch ----

function pauseIn(e, paused, message = null) {
  e.DB.raw.prepare("INSERT INTO dl_switch (id, paused, message, changed_at, actor) VALUES (1, ?, ?, 1, 'rich') ON CONFLICT(id) DO UPDATE SET paused = excluded.paused, message = excluded.message").run(paused ? 1 : 0, message);
  _reset();
}

test("while paused, every download link shows the paused page and nothing is recorded", async () => {
  const e = env();
  pauseIn(e, true, "Back on <Friday>.");
  const { resp, rows } = await call(e, req("/macos?via=website", { "cf-connecting-ip": "198.51.100.20" }));
  assert.equal(resp.status, 503);
  assert.equal(resp.headers.get("location"), null);
  assert.equal(resp.headers.get("cache-control"), "no-store, private");
  assert.match(resp.headers.get("content-type"), /text\/html/);
  const html = await resp.text();
  assert.ok(html.includes("Downloads are paused") && html.includes("Back on &lt;Friday&gt;."), html);
  assert.equal(rows.length, 0);
  assert.equal(e.DB.raw.prepare("SELECT COUNT(*) AS n FROM dl_events").get().n, 0);
  // Versioned links and HEAD too; unknown links are still a 404.
  assert.equal((await call(e, req("/0.3.0/windows"))).resp.status, 503);
  const head = (await call(e, req("/linux-deb", {}, "HEAD"))).resp;
  assert.equal(head.status, 503);
  assert.equal(await head.text(), "");
  assert.equal((await call(e, req("/nothing"))).resp.status, 404);
  // The standard text when no message was given.
  pauseIn(e, true, null);
  assert.ok((await (await call(e, req("/macos"))).resp.text()).includes(PAUSED_TEXT));
});

test("a browser marked for internal testing can still download while paused", async () => {
  const e = env();
  pauseIn(e, true);
  const { resp, rows } = await call(e, req("/macos", { cookie: "theme=dark; fs_internal=1", "cf-connecting-ip": "198.51.100.21" }));
  assert.equal(resp.status, 302);
  assert.equal(rows[0].kind, "internal");
});

test("turning downloads back on, and /status for the website", async () => {
  const e = env();
  const on = (await call(e, req("/status"))).resp;
  assert.equal(on.headers.get("access-control-allow-origin"), "*");
  assert.deepEqual(await on.json(), { downloads: "on" });
  pauseIn(e, true, "Fixing the macOS build.");
  assert.deepEqual(await (await call(e, req("/status"))).resp.json(), { downloads: "paused", message: "Fixing the macOS build." });
  pauseIn(e, false, "Fixing the macOS build.");
  assert.deepEqual(await (await call(e, req("/status"))).resp.json(), { downloads: "on" });
  assert.equal((await call(e, req("/macos", { "cf-connecting-ip": "198.51.100.22" }))).resp.status, 302);
});

test("the switch is read at most every 30 seconds, and a database problem keeps downloads on", async () => {
  const e = env();
  assert.equal((await call(e, req("/macos", { "cf-connecting-ip": "198.51.100.23" }))).resp.status, 302);
  // Paused just now: this instance finds out within 30 seconds, not on the very next request.
  e.DB.raw.prepare("INSERT INTO dl_switch (id, paused, changed_at, actor) VALUES (1, 1, 1, 'rich')").run();
  assert.equal((await call(e, req("/macos", { "cf-connecting-ip": "198.51.100.23" }))).resp.status, 302);
  _reset();
  assert.equal((await call(e, req("/macos"))).resp.status, 503);
  // D1 down from the start (a new instance): downloads stay on.
  _reset();
  const down = env({ fail: true });
  assert.equal((await call(down, req("/windows"))).resp.status, 302);
  // Before migration 0003 there's no switch: downloads stay on.
  _reset();
  const old = env();
  old.DB = d1(false, MIGRATION_2);
  assert.equal((await call(old, req("/windows"))).resp.status, 302);
  assert.deepEqual(await (await call(old, req("/status"))).resp.json(), { downloads: "on" });
});
