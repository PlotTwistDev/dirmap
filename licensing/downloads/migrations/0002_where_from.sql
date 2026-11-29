-- Where downloads come from (29 Nov 2026). Still nothing that identifies a person:
--
-- country   the two-letter country Cloudflare gives every request (request.cf.country), e.g.
--           GB. Worked out by Cloudflare from the connection; the address itself is never seen
--           by this database. T1 is Tor, XX unknown.
-- ref_host  the site the link was clicked on, from the Referer header, lower case, without
--           "www." or "m.". Most sites only send this part (their referrer policy keeps the rest).
-- ref_path  the page on that site, when the site sends it: the path only, never the query string
--           or fragment, cut to 120 characters, and left out when it could hold something personal
--           (an @, or a long token-like part).
ALTER TABLE dl_events ADD COLUMN country TEXT;
ALTER TABLE dl_events ADD COLUMN ref_host TEXT;
ALTER TABLE dl_events ADD COLUMN ref_path TEXT;
CREATE INDEX dl_events_ref ON dl_events(ref_host, day);
