### Added

- Five forms for matching records and tidying contact details, each found from the palette (`Space`):
  - **Split US addresses** (over a column, from the palette or the Shape tab) adds street number, street name, unit, city, state, ZIP code and nine other parts as columns, previewed as you set it up. It needs Brightfield Studio: the Mac App Store edition cannot install the DuckDB extension it uses.
  - **Split international addresses** does the same for addresses from any country. It needs an address model that is downloaded once (763 MB, 1.9 GB on disk): Brightfield names it and its size once the step is saved, and Run asks before downloading.
  - **Standardise names and phone numbers** splits people's names into title, given, middle and family names, and writes phone numbers in international and national form with a valid flag.
  - **Match names to a reference service** looks up each value of a column in a service that answers the Reconciliation Service API, such as Wikidata's, and keeps the best match, its score and whether it needs review. The form says which column's values are sent and to which host.
  - **Score record pairs with Splink** takes Parquet inputs, a Splink settings file and a threshold. Running it needs Brightfield Studio: the Mac App Store edition cannot start Python.
