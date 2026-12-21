#!/bin/sh
# Capture the homepage's picture of Brightfield, light and dark, at 2x:
#
#   scripts/homepage-plate.sh <brightfield-shot> <out-dir>
#
# The picture is the dashboard Brightfield generates for the California Housing
# sample, on the whole canvas. homepage-plate.ndjson reaches it as a person
# would: close the right rail, New chart, pick the dashboard, close the split.
#
# Its clicks are positions in a 1320x814 point window, so a change to the
# window's layout can send one astray, and the capture still succeeds. Look at
# both pictures before publishing them.
#
# 1320x814 is about as small as the window goes with all nine column names
# drawn whole; a smaller one would make the text larger on the page but clips
# them. The crop leaves out the run log and status bands, for 2640x1516.
set -eu

if [ $# -ne 2 ]; then
    echo "usage: $0 <brightfield-shot> <out-dir>" >&2
    exit 2
fi
shot=$1
out=$2
here=$(cd "$(dirname "$0")" && pwd)

# Opened from a folder of its own, so nothing is written beside the fixture.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$here/../crates/brightfield-shell/tests/data/california_housing_sample.csv" "$work/"
mkdir -p "$out"

for theme in light dark; do
    "$shot" --spec "$work/california_housing_sample.csv" \
        --script "$here/homepage-plate.ndjson" \
        --size 1320x814 --scale 2 --crop 2640x1516+0+0 \
        --theme "$theme" --out "$out/brightfield-dashboard-$theme.png"
done
