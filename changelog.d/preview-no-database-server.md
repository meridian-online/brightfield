### Fixed

- Previews no longer contact database servers or write to attached databases (including local SQLite and DuckDB files), and opening an unrun table backed by a database server now shows which database it reads and prompts you to click Run.
- Adding a local data file to a Protocol that also declares a password-protected database connection now previews and loads the new file without asking for database credentials.
