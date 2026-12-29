### Fixed

- Returning to a derived table's grid from its step no longer shows a stale-rows banner when those rows were already read after the last run, while still warning when unsaved edits prevented rereading.
- Opening another file or Protocol, or going Home, dismisses the stale-rows banner instead of leaving it over the new view.
