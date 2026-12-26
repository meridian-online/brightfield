### Added

- Publish tables directly from the window with four file-publishing forms under Publish: Write a file, Write delimited text, Write JSON, and Write columnar file (Avro, ORC, Feather, and Delta Lake). Each opens the destination picker for local files or cloud object stores, previews the rows to be written without writing to disk, records the step through arc on Save, and supports editing saved steps in place.
- Export Parquet files with custom schema metadata and optional JSON descriptors using the Export Parquet operator under Publish, with destination picking for both the Parquet output and descriptor paths.
