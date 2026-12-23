### Fixed

- A bar over several rows that share a category ends at their total, as Mosaic draws it, where it stopped at the largest row. Rows below zero stack downwards, `sort` and `limit` rank and keep whole categories, and a table too large to draw row by row is added up rather than sampled.
