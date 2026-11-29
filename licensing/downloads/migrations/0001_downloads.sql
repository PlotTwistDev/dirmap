-- Filescape download statistics (29 Nov 2026). A database of its own, apart from the licence
-- database, so nothing here can slow down or break licensing. Written by the downloads Worker
-- (dl.filescape.app); read, and campaigns and history added, by the admin site.
--
-- Nothing here identifies a person or a computer: no IP address, no user agent, no cookie value,
-- no licence. One row is one request for a download link.

CREATE TABLE dl_events (
  id INTEGER PRIMARY KEY,
  at INTEGER NOT NULL,            -- Unix seconds
  day TEXT NOT NULL,              -- YYYY-MM-DD (UTC)
  file TEXT NOT NULL,             -- the download asked for: windows, macos, linux-appimage, ...
  os TEXT NOT NULL,               -- windows, macos, linux
  arch TEXT NOT NULL,             -- x64, arm64, universal
  package TEXT NOT NULL,          -- zip, dmg, appimage, deb, rpm, tar.gz
  version TEXT,                   -- NULL when it couldn't be told for sure
  version_from TEXT NOT NULL,     -- link (a versioned link), release (the announced release, matched
                                  -- against the file in R2), announced (announced release, not
                                  -- checked against R2), unknown
  channel TEXT NOT NULL,          -- stable, beta, development (from the version)
  source TEXT NOT NULL,           -- website, app, account, referral, direct
  campaign TEXT,                  -- a campaign set up on the admin site, else NULL
  kind TEXT NOT NULL,             -- download, update (from the app's update notice), cli (curl,
                                  -- wget...), bot, preview (link previews), prefetch, internal
  repeat INTEGER NOT NULL DEFAULT 0,  -- the same request again within 30 minutes
  resume INTEGER NOT NULL DEFAULT 0   -- a resumed download (Range from past the start)
);
CREATE INDEX dl_events_day ON dl_events(day);
CREATE INDEX dl_events_version ON dl_events(version, day);

-- Campaign identifiers the admin site creates. Only these are kept: any other ?c= is dropped.
CREATE TABLE dl_campaigns (
  id TEXT PRIMARY KEY,            -- a-z, 0-9 and -, up to 40 characters
  label TEXT NOT NULL,
  channel TEXT NOT NULL,          -- reddit, product-hunt, youtube, linkedin, github, newsletter,
                                  -- directory, paid, other
  note TEXT,
  created_at INTEGER NOT NULL,
  archived_at INTEGER,
  actor TEXT NOT NULL
);

-- Estimated downloads from before tracking started, from Cloudflare's R2 analytics (GET requests
-- per object per day). Kept apart from dl_events and always shown as estimates.
CREATE TABLE dl_history (
  day TEXT NOT NULL,
  object TEXT NOT NULL,           -- the R2 object, e.g. latest/macos or 0.3.0/windows
  requests INTEGER NOT NULL,      -- successful GETs (Cloudflare samples these, so they're estimates)
  imported_at INTEGER NOT NULL,
  PRIMARY KEY (day, object)
);

-- When tracking started is the first row of dl_events (shown on the admin site).
