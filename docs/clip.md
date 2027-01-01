# The clip of the first hour

`brightfield-shot --clip` records a short video of Brightfield being used on one data file, by driving the real window with no display. It exists so that a published clip is a build output, as the published still is: cut again at each release tag, it shows what that release does. The code is `crates/brightfield-shell/src/clip.rs`.

## Recording one

From a checkout of the release tag:

```sh
scripts/stage-finetype-bundle-for-source-run.sh
cargo build -p brightfield-shell --bin brightfield-shot --bin brightfield-shell
target/debug/brightfield-shot \
  --clip crates/brightfield-shell/tests/data/california_housing_sample.csv \
  --out brightfield-first-hour-light.mp4 --theme light
```

- `--out` ends in `.mp4` (H.264) or `.webm` (VP9). `--theme dark` records the dark window.
- `--scale` is 2 unless it is given, as it is for a still.
- The window is the size `--spec` photographs the same file at, so that still has the clip's shape and can be its poster. `--size WxH` records another size.
- It needs `ffmpeg` on the path, the `brightfield-shell` binary beside `brightfield-shot` (the window makes the file's Protocol with it), and the FineType bundle. It stops and says so when one is missing.
- The Protocol, its database, versions and settings go to a temporary folder that is removed after. Nothing in `~/Documents/Protocols` or `~/.arcform` is written.
- It prints the second each beat starts at, which is where a caption goes. The clip carries no captions of its own.

## The four beats

1. **Open.** The file is dropped on the front door and opens on its grid, each column headed with the type FineType gave it.
2. **Dashboard.** `New chart` is clicked, the suggestions draw one by one as each is ready, the dashboard is picked, and it draws at the canvas's full width. Split (`⌘\`) then sets the grid beside it; it is not pressed when the canvas is split already.
3. **Brush.** A drag across the first chart filters the other charts and the grid.
4. **Copy.** `⌘⇧C` puts the chart on the clipboard as a picture, and the window says so.

The beats are Hugh's: open a file, the dashboard assembles, a brush filters the other charts, the chart is copied. The second one goes through New chart because a dropped file opens on its grid, and the chart kept behind that grid draws its map alone. The suggested dashboard is the one with other charts for a brush to filter.

## Why it can be trusted

- **It aims at what the window drew.** The recording holds no coordinates. It asks the window where the button, the suggestion or the chart is, so a release that moves one still records.
- **A beat that did not happen is an error.** Each beat ends by asking the window whether it did what the beat shows: rows in the grid, more than one chart on the page, fewer rows after the brush, a picture on the clipboard. When one did not, the command stops with the beat's name and an earlier clip at `--out` is left as it was. If a release changes the first hour, change the beats here.
- **Only the pointer is added.** The system draws a window's pointer over it, so a capture has none, and the recording draws an arrow where the pointer is. Everything else in a frame is the window's own.

## It is not a measure of speed

The clip runs on the window's clock at 30 frames a second. While a worker reads, that clock stands still and nothing is recorded, apart from a moment for each suggestion as it draws, so a busy machine does not make a longer or emptier clip. The time a file takes to open is left out, so do not quote a time from the clip or present it as real time.
