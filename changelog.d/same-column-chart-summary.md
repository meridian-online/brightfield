### Fixed

- Hand-written or imported charts that summarise a column against itself (such as `x: wind, y: { sum: wind }`) now report an uncomputed-transform notice instead of silently drawing the group value on the summary axis.
