### Changed

- Brightfield knows arc's newer operators, such as `statsforecast`, `surprise`, `analyse_text`, `find_topics`, `image_embed` and `describe_write`, so a Protocol that uses one is no longer held restricted as needing a newer Brightfield (usual trust and edition limits still apply).
- A preview reads which statements of a step write a file, and whether a step rebuilds its tables, the way `arc run` reads them, so the steps a preview leaves to Run match what Run will do. A `describe_write` step is left to Run, as other steps that write files are.
