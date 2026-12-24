### Fixed

- Two Brightfield processes opening the same gallery start for the first time no longer run it at once, where the second could delete the database the first was writing. The second waits, then opens on the first one's run. A Run and a preview of one Protocol folder in two processes take turns too.
