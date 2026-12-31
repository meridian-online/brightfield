### Changed

- A step's screen shows what the step makes first, under its SQL sized to fit: a filter says how many of its table's rows it kept.
- A filter's condition and a sort's order can be changed in plain words in Details, and the SQL follows; change the SQL and the words follow.
- A step's Details lists what it reads, does and writes as labelled rows in sentence case, with each explanation on hover.

### Fixed

- Saving an edited sort keeps it a sort, instead of turning it into a SQL step. If it has to be saved as SQL, the window says so and why.
- A generated step's read-only SQL is labelled SQL, not YAML.
- The "columns start with" headings in the join and address forms are no longer cut off.
- A step's name stays in its header on a narrow window.
- A step's preview no longer stays on "run in progress" when nothing is running.
