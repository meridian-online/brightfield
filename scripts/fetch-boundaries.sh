#!/usr/bin/env bash
# Fetch the two Parquet files the map backdrop and choropleths bundle, from
# Meridian's open lake, and check them.
#
#   scripts/fetch-boundaries.sh [DUCKDB]
#       downloads Natural Earth's 1:110m countries (one row per country with
#       its outline as GeoJSON text) and a table of the names and aliases
#       people write for them, into crates/brightfield-shell/assets/boundaries/,
#       and checks the row counts and the size.
#       DUCKDB is the DuckDB shell to check with, `target/duckdb-cli/duckdb`
#       when omitted (scripts/fetch-duckdb-cli.sh puts the pinned one there).
#
# WHY BUNDLED. A map draws with no network, so the outlines ship inside the
# app and are copied into a Protocol that needs them. Natural Earth is in the
# public domain, which permits shipping it.
#
# WHEN TO RUN IT. Once, to make the files; again only when the lake publishes a
# revised cut. Update EXPECTED_COUNTRIES then, and commit the files.
set -euo pipefail

BASE="https://openlake.meridian.online/naturalearth"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DUCKDB="${1:-$ROOT/target/duckdb-cli/duckdb}"
OUT="$ROOT/crates/brightfield-shell/assets/boundaries"
EXPECTED_COUNTRIES=177
# The two files together stay under this, so the app's size barely moves.
MAX_BYTES=400000

if [ ! -x "$DUCKDB" ]; then
  echo "no DuckDB shell at $DUCKDB: run scripts/fetch-duckdb-cli.sh or name one" >&2
  exit 1
fi
# A DuckDB shell that thinks an agent is driving it changes its output format.
unset AI_AGENT CLAUDECODE

mkdir -p "$OUT"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
for file in countries_110m.parquet country_names.parquet; do
  curl --fail --silent --show-error --location --output "$WORK/$file" "$BASE/$file"
done

count() { "$DUCKDB" -noheader -list -c "$1"; }
countries="$WORK/countries_110m.parquet"
names="$WORK/country_names.parquet"

rows=$(count "SELECT count(*) FROM read_parquet('$countries')")
nulls=$(count "SELECT count(*) FROM read_parquet('$countries') WHERE iso_a3 IS NULL")
dupes=$(count "SELECT coalesce(string_agg(iso_a3, ', '), '') FROM (SELECT iso_a3 FROM read_parquet('$countries') GROUP BY iso_a3 HAVING count(*) > 1)")
unset_codes=$(count "SELECT coalesce(string_agg(name, ', '), '') FROM read_parquet('$countries') WHERE iso_a3 = '-99'")
name_rows=$(count "SELECT count(*) FROM read_parquet('$names')")
name_keys=$(count "SELECT count(DISTINCT name_key) FROM read_parquet('$names')")
bytes=$(( $(wc -c <"$countries") + $(wc -c <"$names") ))
echo "countries: $rows rows, $nulls without iso_a3; country_names: $name_rows rows, $name_keys distinct keys; $bytes bytes"

if [ "$rows" != "$EXPECTED_COUNTRIES" ]; then
  echo "expected $EXPECTED_COUNTRIES countries and the file has $rows" >&2
  exit 1
fi
if [ "$nulls" != 0 ]; then
  echo "$nulls countries have no iso_a3" >&2
  exit 1
fi
if [ -n "$dupes" ]; then
  echo "iso_a3 repeats across countries: $dupes" >&2
  exit 1
fi
if [ -n "$unset_codes" ]; then
  echo "countries with iso_a3 -99: $unset_codes" >&2
  exit 1
fi
if [ "$name_rows" != "$name_keys" ]; then
  echo "country_names has duplicate name_key values" >&2
  exit 1
fi
if [ "$bytes" -ge "$MAX_BYTES" ]; then
  echo "the two files are $bytes bytes and must stay under $MAX_BYTES" >&2
  exit 1
fi

cp "$countries" "$names" "$OUT/"
echo "wrote $OUT"
