### Fixed

- Joining columns that hold different kinds of value, such as a number and text, now names both columns, what each contains and a value that does not fit, in place of DuckDB's error over generated names. The message also shows when a working join is changed to one that cannot run.
