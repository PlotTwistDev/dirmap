-- The downloads switch (2 Dec 2026): turned on and off on the admin site
-- (admin.filescape.app/downloads). While downloads are paused, dl.filescape.app answers every
-- download link with a "downloads are paused" page instead of the file, and the website hides its
-- download buttons. One row only. No row means downloads are on.
CREATE TABLE dl_switch (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  paused INTEGER NOT NULL DEFAULT 0,  -- 1 while downloads are paused
  message TEXT,                       -- shown to visitors while paused; NULL for the standard text
  changed_at INTEGER NOT NULL,        -- Unix seconds, when it was last turned on or off
  actor TEXT NOT NULL                 -- the admin who did it
);
