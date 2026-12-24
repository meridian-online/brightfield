# Data files Mosaic's published examples read

The files the examples in `crates/brightfield-spec/vendor/mosaic-specs/yaml/` name under `data/`, so the side-by-side check reads the same rows Mosaic did without the network.

## Upstream

- **Repo:** https://github.com/uwdata/mosaic
- **Commit SHA:** `17bdd86f5b23ca4735dca4ca9f514b77e897db4e`
- **Date:** 2026-12-22

Each file below is a byte-for-byte copy.

| File | Path in upstream | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| `athletes.parquet` | `data/athletes.parquet` | 377,960 | `4cabea7a11e6f2df9ab3ae5ccddb3b9fa3033f3a2ddfd888d429957c549781ef` |
| `berlin-covid.parquet` | `data/berlin-covid.parquet` | 988 | `9555f68824a7df5855e7457b55195a51e4c9dc49137f474570dbc83a12452d81` |
| `bls-metro-unemployment.parquet` | `data/bls-metro-unemployment.parquet` | 17,528 | `e08f22c2d20361a7fabe0d0c35223d3771cca7cf5a87a10d9b590cdc898b29f6` |
| `ca55-south.parquet` | `data/ca55-south.parquet` | 162,866 | `0a026d2277a39cc4d601400b08c71178c750e72ae47d29335e3d135d64fb7805` |
| `countries-110m.json` | `data/countries-110m.json` | 107,760 | `cc301d10340aafd18e2d75510620cf34b9f4b22644d05d603d72c760824ad665` |
| `driving.parquet` | `data/driving.parquet` | 1,658 | `6ceb41019f6cc865bbaca431dcd26ec0de04f7a273ef933d77f655a5315ce883` |
| `earthquakes.parquet` | `data/earthquakes.parquet` | 6,809 | `c4c935baf8ce5315eb682e89489ea60cb50fc3ef5c78c86b04722d99edb8cae7` |
| `flights-200k.parquet` | `data/flights-200k.parquet` | 1,129,931 | `6057fc59877fa24f0b9ece1e1807ec2709348cc7e687a871293a96b1040f4976` |
| `m4-area-sine.csv` | `data/m4-area-sine.csv` | 1,770,668 | `665cfbff8525a9a465130e634b4bc6019daa1acfe57d480d2f8e9df2508483c6` |
| `metros.parquet` | `data/metros.parquet` | 12,176 | `fa95a98458905fdf04694679ac2f043916a14096a814b2e0fccb27ae35781d40` |
| `penguins.parquet` | `data/penguins.parquet` | 5,135 | `8b76b6d1033bffc14bae5bc21dd7cc733c257b020275e0914fa24a94a3366c15` |
| `protein-design.parquet` | `data/protein-design.parquet` | 1,536,210 | `45db3afeef5c9a97e3cf32a6751793e5858a901ffd44f36d081edd0095c4458d` |
| `random-walk.parquet` | `data/random-walk.parquet` | 600,325 | `72834d0729ea8f57efdeac7aee49564d673fd3c4ed9dcb70c35c1ed0bf07d4ea` |
| `seattle-weather.parquet` | `data/seattle-weather.parquet` | 20,802 | `054d29b59337d806bccf4e66d731020d3172c94c60cfd2e44d4086c6fc036a05` |
| `stocks.parquet` | `packages/examples/vanilla-example/public/stocks.parquet` | 180,790 | `d7054f1518b986b11057b3f0a316bda066919cfb60f5b8975a0417a3ac589e48` |
| `stocks_after_2006.parquet` | `data/stocks_after_2006.parquet` | 6,288,079 | `621a5c2c50ff2032092549419e9e10fc1130c1d2a13f0c4260d3b09ff4d829fd` |
| `travelers.parquet` | `data/travelers.parquet` | 3,987 | `30db33998b0c8852636076ade8714ddf3b5707fc75622d91454a1f4824f9205a` |
| `triangle-wave-day.csv` | `data/triangle-wave-day.csv` | 604,851 | `e21177824fc1b8f5f0efc6c7ef68762a6446eb0ac833b39814300fbdaa3c9aba` |
| `us-counties-10m.json` | `data/us-counties-10m.json` | 842,143 | `145aaf5d1433352a6a1d8e86b5f149c7c653f9171baf14aaf75ee66575def1b0` |
| `us-county-unemployment.parquet` | `data/us-county-unemployment.parquet` | 47,603 | `9b2a218115164bef5d7695a49b23278508f4d0ca9ad38d46712b3f92b30a0fd3` |
| `us-president-favorability.parquet` | `data/us-president-favorability.parquet` | 5,421 | `bb8272f1c1dedb37d4f9f5d51669dff4726618706b69fdd652820836cc590562` |
| `usgs-feed.geojson` | `data/usgs-feed.geojson` | 246,386 | `d2d4f66ce50438f1fd7f1df02721bb36ab988c9f526755573e3e66c0617901f6` |
| `walmarts.parquet` | `data/walmarts.parquet` | 56,793 | `d5cd1e070760f61289e69595a9692620ea9c8849d97a54daf80dcb62e4e3782e` |
| `wind.parquet` | `data/wind.parquet` | 81,508 | `b6b92cb3dd15af70fc994aa58e5026bf2de7c4830f5573c526b0e6eee25c43c0` |
| `wnba-half-court.parquet` | `data/wnba-half-court.parquet` | 16,772 | `5b2d0be289fe6f9917bc8563fd972eccc12edf48a04f309ccc36c89421f4cab3` |
| `wnba-shots-2023.parquet` | `data/wnba-shots-2023.parquet` | 782,852 | `af8e3ed4aac54b4418756b746266b27f3bf8509d33a57e84cfabd2cbc96624ad` |

## Extracts of the large remote files

Five examples read four files, 225 MB in all, over the network. `remote/` holds a small extract of each: every n-th row in file order, with only the columns the examples name. Mosaic and Brightfield both read the extract, so the comparison is like for like, but neither side is drawing the whole file. `scripts/mosaic-capture/extract-remote.sh` cuts them.

| File | Rows kept | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| `remote/flights-10m.parquet` | every 500th row | 88,305 | `fe928fdec3439fadd24b267aaf4402946c6a2ac88725037c63f3013e02804349` |
| `remote/gaia-5m.parquet` | every 250th row | 333,699 | `d04b5ac3e935e68d3ec8dee9043446c1d35d4ff4ac964e9666688c4a771a235c` |
| `remote/nyc-rides-2010.parquet` | every 50th row | 496,993 | `cffa7b760a10cb765548f32bdd084934c33ea268f75928aa94663dc74dd5e4e7` |
| `remote/observable-latency.parquet` | every 40th row | 70,791 | `65d1237baa2c08d46074e823f4d2a07073baf75a890b3f4b1400d4cf47e26db5` |

## Refresh procedure

Follow `scripts/mosaic-capture/README.md`, which refreshes the examples, these files and Mosaic's output together.

## Licensing

Upstream Mosaic is BSD-3-Clause (Copyright (c) 2023-2025, UW Interactive Data Lab). The files are reproduced under the same licence terms, for testing.
