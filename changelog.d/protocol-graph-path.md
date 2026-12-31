### Changed

- The Protocol graph now has a title that says what it does, such as `From two files to one dashboard`, with its steps, charts and dashboards counted beside it.
- Choosing a table or a step in the Protocol graph fades everything that is not on its path. Click the empty ground, or press `Escape`, to see the whole graph in full again.
- Colour in the Protocol graph now means state alone: ran, changed since it ran, or failed. Cards are flat and grey, edges turn rounded corners, and an edge into a step the last run skipped on a condition is dashed.
- The status band no longer lists the graph's keys. Press `?` to see them. `t`, which flips the graph between top to bottom and left to right, is now listed there and in the command palette as `Flip graph flow`.
- `Run` says how many steps it will run while it is the next thing to do, such as `Run 1 step`.
- A table that has not run says `Not run yet` once in the Details tab, in place of a paragraph.
- The notice for a Protocol you have not trusted now says what trusting it allows, and a table that cannot be read from the database says how to make it again.
