### Fixed

- A CSV, TSV, Parquet, JSON or Excel file added from a folder named like `data [2024]` loads its own rows. Before, a folder beside it whose name fitted the brackets, such as `data 2`, could be read in its place without an error. A load step saved before this keeps the path it has.
