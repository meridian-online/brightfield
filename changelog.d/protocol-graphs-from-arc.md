### Changed

- Every Protocol graph, including shipped starts and data-file Protocols, is now drawn from arc's reading rather than a separate SQL reader.

### Fixed

- Opening a data file whose name contains capital letters no longer collides on case between the manifest's `produces:` entry and its load model.
