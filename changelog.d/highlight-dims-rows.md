### Fixed

- In a chart file, `select: highlight` dims the dots, labels, ticks, links, arrows, bars and rectangles the selection leaves out. Before, only a bar that counts or adds up its rows showed the selection.
- A bar that counts or adds up its rows is dimmed in the `opacity`, `fill` or `stroke` the highlight writes. Before, it was dimmed the same way whatever the highlight wrote, so a file that writes one of them looks different during a selection.
