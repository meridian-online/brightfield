#!/usr/bin/env bash
# Cut the small extracts the side-by-side check reads in place of the four large
# files Mosaic's examples read over the network: every n-th row, in file order,
# with only the columns the examples name. Run it when Mosaic's examples are
# refreshed. It downloads about 225 MB in all.
#
#   scripts/mosaic-capture/extract-remote.sh <output folder>
set -euo pipefail
out="${1:?name the output folder}"
base=https://pub-1da360b43ceb401c809f68ca37c7f8a4.r2.dev/data
mkdir -p "$out"

extract() { # <file> <every> <columns>
  command duckdb -init /dev/null -c "COPY (
    SELECT $3 FROM read_parquet('$base/$1.parquet', file_row_number = true)
    WHERE file_row_number % $2 = 0 ORDER BY file_row_number
  ) TO '$out/$1.parquet' (FORMAT parquet, COMPRESSION zstd)" >/dev/null
}

# The four read different files, so they run together.
extract flights-10m 500 "ARR_DELAY, DISTANCE, DEP_TIME" & a=$!
extract gaia-5m 250 "l, b, parallax, phot_g_mean_mag, bp_rp" & b=$!
extract nyc-rides-2010 50 "pickup_datetime, pickup_longitude, pickup_latitude, dropoff_longitude, dropoff_latitude" & c=$!
extract observable-latency 40 "\"count\", route, \"time\", latency" & d=$!
for job in $a $b $c $d; do wait "$job"; done
