### Fixed

- A step that makes a table and writes a file no longer runs twice when you open the Protocol and then Run it. Before, a plain `CREATE TABLE` failed on the table already there, and an `INSERT INTO` added its rows again. Such a step now waits for Run unless it rebuilds its tables from scratch.
