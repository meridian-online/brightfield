### Added

- A text mark on a chart has a label cell on the chart shelf (`t`), and a dot has a size cell (`s`). Add a layer over bars and make it text, and each bar carries its value; put a number on a scatter's size, and it sizes the dots.
- A text mark can print an average, total, smallest, largest or count for each group, such as `text: { avg: wind }`.

### Changed

- A label moved off its place with `dx` or `dy` has room inside the plot, so the figure over the tallest bar is no longer cut away. A chart that already has such labels is drawn slightly smaller to make that room.
