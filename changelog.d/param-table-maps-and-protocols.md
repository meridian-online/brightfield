### Fixed

- Keyed choropleth maps whose layer reads its table through a parameter (`from: $data`) now resolve the country key, select on click, note unmatched rows, and name the table if its relationship is missing.
- Charts and panels inside a Protocol that read their table through a parameter (`from: $data`) now supply the declared table and every table an input can switch to, and pass the chart check.
