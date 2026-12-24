# Role scores, provenance and combined tables in the Model view

What the Model view says about how sure discovery was, and how a table combined from several files is split again. Read this before changing `Dataset::role_is_marginal`, `RoleScores::ranked`, `Edit::Split`, how `merge_discovery` treats a combination, or `model_inspector.rs`'s `role_score_lines`, `combination_line` and `provenance_line`.

## Marginal roles

dovetail scores each of the five roles a table can have and calls the highest. It calls none, leaving the table `unclear`, when the best score is under 0.5 or leads the next by less than 0.15. A role is **marginal** when it was called with less than one more 0.15 to spare: a score under 0.65, or a lead under 0.30.

- **The list** writes `reference (marginal)`, **the diagram** outlines the card's role marker instead of filling it, and **the inspector** says to check the role and lists the scores that are not zero, highest first.
- **A role is not marginal** when it is unclear, which says so itself, or when the explorer decided the table, which settles it.
- **A part of a combined table shows no scores and is never marginal.** dovetail copies the combined table's scores onto it, so the combined table is where they are said.

## Where the model came from

Under the summary, one line says how much of the data the last discovery pass read and where the column types came from. A full pass that checked a sample's proposal keeps `sample_rows`, because the roles were scored on that sample, so the line says that the joins were checked on every row and the roles were not. A model with no recorded pass has no such line.

## Splitting a combined table

Split, in the inspector or on `Shift+S` (`split-combined-table`), takes the combined table out of the model and makes each part a table of its own.

- **Its joins go to each part that has the columns,** marked unmeasured until the run that follows the split measures them. A join that pointed at the combined table becomes `possible`, since a part may hold only some of the keys. A join on the column taken from the file names is not carried, because the parts do not have it.
- **A column type the explorer chose** is kept in each part. The role stays too, but its scores and evidence go, as they were measured on the combined rows.
- **A table folded into the combined one** must be unfolded first.
- **A step already made from the combined table** is left in the Protocol, as it is when a table is left out, though the table it reads is gone. The explorer changes or removes it.

## Rulings

- **The parts are the explorer's after a split, and that is what records it.** `merge_discovery` drops a proposed combination when the model does not hold it and one of its parts stands alone by the explorer's decision. Taking it would put that part's rows in two tables. No new key is written to the Ossie file.
- **Joins are carried rather than dropped.** The explorer can drop one that does not fit; one that vanished would have to be found again.
- **The marginal limit is dovetail's own margin used twice,** rather than a new threshold. It decides only what is drawn, never the role.
