### Changed

- Brightfield reads Protocols with the newer arc, so a Protocol that uses one of arc's newer operators, such as `statsforecast`, `surprise`, `analyse_text`, `find_topics` or `describe_write`, opens instead of being refused as unknown.
- A preview reads which statements of a step write a file, and whether a step rebuilds its tables, the way `arc run` reads them, so the steps a preview leaves to Run match what Run will do. A `describe_write` step is left to Run, as other steps that write files are.
