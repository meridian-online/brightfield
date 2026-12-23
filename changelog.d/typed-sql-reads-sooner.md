### Changed

- The rows of a SQL statement typed in the palette follow the typing sooner: it is read once the text rests for 100 ms, down from 300 ms. DuckDB's reason for refusing a statement still waits for 300 ms, so it does not flicker while you type.
