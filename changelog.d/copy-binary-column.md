### Fixed

- Copying a binary (`BLOB`) column or cell from the grid now puts DuckDB's text representation on the clipboard instead of an empty value when the bytes are not valid UTF-8, while missing values still copy as empty.
