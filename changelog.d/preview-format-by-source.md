### Fixed

- A SQL preview no longer gives a computed column the format of a source column with the same name: `SELECT share*100 AS share` reads `4500`, not `4500%`. A column taken as it is keeps its format under a new name.
