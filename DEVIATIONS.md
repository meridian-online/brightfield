# Deviations

Deliberate divergences from Mosaic-web rendering. Generated from
`deviations.yaml` by `cargo run --bin generate-deviations`.

## DEV-0002 — data source — DuckDB attach

**Mosaic behaviour.** Mosaic web uses ATTACH without a read-only flag, allowing both
read and write access to the attached DuckDB database file.


**Brightfield behaviour.** brightfield emits ATTACH '<path>' AS "<alias>" (READ_ONLY),
enforcing read-only access to prevent accidental corruption of
the user's production database during exploration.


**Rationale.** Exploration safety: the card's scope is read-only analysis. A
user pointing brightfield at a production .duckdb file should not
risk inadvertent writes. The READ_ONLY flag is a deliberate
safety divergence from Mosaic-web's wire shape.


**Conformance layers suppressed:** 2

## DEV-0003 — colour scale — sequential scheme default

**Mosaic behaviour.** Mosaic/Observable Plot default an unspecified quantitative colour
scale's scheme to `turbo` (a rainbow map).


**Brightfield behaviour.** brightfield defaults the sequential colour scheme to `viridis`.
`turbo` remains available by name (`colorScheme: turbo`), so a spec
that names a scheme renders it; only the *unspecified* default differs.


**Rationale.** Perceptual uniformity and colourblind safety: viridis is perceptually
uniform and colourblind-safe, whereas turbo is a rainbow map with known
perceptual artefacts at the extremes. Viridis is the de-facto modern
default (matplotlib, ggplot). Spec portability is preserved — a
`colorScheme: turbo` spec still renders turbo; only the default diverges.


**Conformance layers suppressed:** 3

## DEV-0004 — colour — default categorical palette / default mark colour

**Mosaic behaviour.** Mosaic/Observable Plot default the categorical colour scheme to
observable10 (first slot #4269d0) and an unencoded mark's colour to
"currentColor" resolving in practice to the observable10/Tableau10
steel blue; there is no "meridian" scheme name.


**Brightfield behaviour.** brightfield's default categorical palette is the Meridian design
system's "Harbour" order (8 slots, first slot blue #0083c4) and the
default single-mark colour is Harbour slot 1. Where Plot starts its
scheme again past the tenth category, Harbour is never cycled: with
more categories than its eight hues, the first seven keep their own
and the rest share the eighth, which the legend names "Other". A
plot's own `colorRange` cycles as Plot's does. `colorScheme: meridian`
is Brightfield-local sugar for the Meridian sequential ramp (13
blue-240 stops); the sequential DEFAULT remains viridis (DEV-0003).
Explicit `colorDomain`/`colorRange` literals are honoured, and
`serialise_spec` expands `colorScheme: meridian` into explicit
`colorRange` stops on export, so exported specs stay
vanilla-Mosaic-portable.


**Rationale.** Design-system adoption (Meridian phase 4): Harbour's slot ORDER is a
colourblind-safety mechanism (chosen for maximum adjacent CVD
distance) and its colours are tuned to the warm Meridian chart
surface. Portability is preserved the same way DEV-0003 preserves it:
a spec that names a portable scheme renders it; only renderer DEFAULTS
and a Brightfield-local scheme name (expanded to explicit colours on
export) diverge.


**Conformance layers suppressed:** 3

## DEV-0005 — scales — positional domain pinning (`Domain: Fixed`, and two numbers)

**Mosaic behaviour.** Mosaic accepts `Fixed` at `xDomain`, `yDomain`, the `xyDomain`
both-axes shorthand, and the facet axes `fxDomain` / `fyDomain`, at a
plot and under `plotDefaults`. The domain is fixed after the first
render, on whatever data the marks then hold, and later filtering
leaves it where it is. The same keys also take a two-element array,
Observable Plot's own domain, which sets the axis's ends from the first
render whatever the rows span.


**Brightfield behaviour.** `Fixed` is read from a plot's own `xDomain` and `yDomain`, and from
`xyDomain` for an axis that writes no domain of its own. That
includes whatever `plotDefaults` set and the plot itself left unset,
merged in at parse time before this reading runs. The capture
moment is Mosaic's: the pin is taken from the scales the plot's FIRST
composition drew against, so a plot whose first render is already
filtered pins the filtered domain. The pin holds the domain through a
filter, a selection and a re-query, and a band scale keeps its
category ORDER, so a filtered-away category keeps its slot rather than
closing the gap.

The explicit two-element domain is read, at `xDomain`, `yDomain` and
the `xyDomain` shorthand, from the plot's own keys, from what
`plotDefaults` sets, and from a `$param` that holds the pair now. Two
finite numbers with the low end first fix that axis's ends on every
composition, so the axis keeps them through a filter, a selection and
a re-query, and the ends the file wrote are not captured from the rows.
An axis's own key is read before `xyDomain`. A reader's pan or zoom
takes precedence over the written ends, as it does over a pin. A value
that is not two numbers low first (`[100, 0]`, `[0, "high"]`, `[0]`) is
not read as a reversal or as half a pair: the axis draws as if the key
were absent and the warning banner names the key and the value as
written. A `$param` the file never declares, or one that holds a
selection, holds no value and is read as an absent key. Two numbers on
a date axis or an axis of names change nothing there, and the banner
says so; `xNice` or `xZero` beside two numbers on a linear, power, log
or symlog axis leave the ends as written, and the banner says so.
A row past an end the file wrote is counted at that end, for a dot
(DEV-0015).

`fxDomain` and `fyDomain` hold the small charts of the first draw in the
same way, or list the values that have one (DEV-0021).

A spelling of `Fixed` other than the exact string is not read: the domain
is inferred from the rows the plot is currently drawing, and the warning
banner names the value as not being two numbers.

One brightfield-local rule sits on top: pan and zoom are offered on
any plot with a continuous positional scale, and an axis the reader
has navigated is drawn at the navigated extent rather than the pin,
until the navigation is reset.


**Rationale.** The pin is a portability instruction, so the capture moment is copied
rather than improved on: resolving an unfiltered extent instead would
make a spec render differently here than in Mosaic, which is the one
thing `Fixed` exists to prevent.

Navigation takes precedence because the two instructions come from
different people about different events. `Fixed` is the author saying
the frame must not move when the DASHBOARD moves; a pan is the reader
moving the frame on purpose. A pin that outranked the gesture would
make a plot silently refuse to pan.

Two numbers are read because they are how a file puts several charts on
one axis, 0 to 100 on a score, and without them each chart's axis moves
with its rows and a reader who compares two charts by position is
misled. The high end first is refused and not read as a reversal,
because `xReverse` is the key that turns an axis. A pair on an axis that
cannot take two numbers, or beside a nice or zero request that would
move the ends, is named rather than half-applied, so the file and the
drawing do not disagree in silence.


**Affected specs:** facet-interval.yaml

**Conformance layers suppressed:** 3

## DEV-0006 — scales — log bin space base (`xScale: log` on a binned column)

**Mosaic behaviour.** Mosaic's bin transform applies the scale's transform to the column
before it picks a bin scheme, so a binned column on a log axis is cut
into equal RATIOS rather than equal widths, and the edges are mapped
back to the column's own units for the mark to stand on. The transform
d3 and therefore Mosaic apply for `scale.type = "log"` is the natural
logarithm.


**Brightfield behaviour.** The shape is copied exactly — the same nice 1/2/5 x 10^n step, the same
outward snap of the extent, the same mapping back — but the bin space
is `log10(v)` rather than `ln(v)`. Rows at or below zero are dropped,
as Mosaic drops them, by a predicate that also guards the bin scheme's
own extent query so a dropped row cannot set the low edge either.

`symlog` is NOT rebased: it takes d3's own transform, natural logarithm
included, because the renderer's symlog arm uses exactly that and the
two have to agree for a bar to stand on its edge.

A base the file writes (`xBase: 2`) is the base the bins are cut in,
as it is in Mosaic. Only the unwritten base differs.

On a `symlog` axis in percent (`xPercent: true`) the constant is over
the numbers the axis shows, for the axis and for the bins alike. Mosaic
cuts the bins with the constant over the column's numbers and draws the
axis with it over a hundred times those, so its bars differ in width.


**Rationale.** The log scale normalises by its own domain span, so `ln` and `log10`
place identically.

What the base moves is where the nice step LANDS. In log10 space a
step of 1 is exactly one decade, so the bin edges fall on 1, 10 and
100 — the same values the axis labels, because a log axis is ticked in
decades.
In `ln` space they would fall on e and e squared, and the picture would
carry two grids that never meet: bars standing on one set of edges and
labels naming another.


**Conformance layers suppressed:** 3

## DEV-0007 — stacking — per-stack share on a binned rect (`stackOffset: normalize`)

**Mosaic behaviour.** Mosaic has no per-stack-share option for a binned, stacked rect. Its
own `normalize` name is a `density`-mark option, dividing a kernel
density estimate by its own sum or maximum so the curve integrates to
one — a different feature that happens to share the word. Observable
Plot, which Mosaic's stack transform is drawn from, offers the nearest
native form of a per-stack share: `offset: "normalize"` on the stack
transform itself, sitting beside the mark's channels rather than on
the plot.


**Brightfield behaviour.** brightfield takes Plot's word and Plot's spelling, and moves it: a
column on `fill`, or on any other channel of a binned rect, goes into the
GROUP BY over the two bin edges and the category, then stacked by a
window over the aggregation — `SUM(COUNT(*)) OVER (PARTITION BY <bin
low edge> ORDER BY <category>)` for a slab's top, the same running
total minus the row's own count for its bottom. `stackOffset:
normalize` is a plot-level key, not a mark-level transform argument,
because the control that throws it is a plot's control — one switch
per plot, beside the plot's own scale switch, offered wherever a stack
was drawn and nowhere else. When set, both slab edges divide by a
second window over the same partition with no `ORDER BY` — the bin's
own total rather than the running part of it.


**Rationale.** The two `normalize`s share a name and nothing else: one rescales a
curve, the other rescales a stack. A per-stack share is the feature a
reader reaches for that word to mean, and Plot's own spelling is the
nearest existing precedent to borrow rather than inventing a third
word for the same idea.

Where the key lives follows from what throws it. The control is a
single switch per plot, not a per-mark transform argument, so the AST
carries it on the plot node it is drawn from rather than nested under
the mark that happens to be stacked.


**Conformance layers suppressed:** 2, 3

## DEV-0008 — colour — a diverging scale's pivot (`colorScale: diverging`, `colorPivot`)

**Mosaic behaviour.** Mosaic's diverging colour scale takes its pivot from `colorPivot` and,
with none written, uses 0, whatever the data holds.


**Brightfield behaviour.** With no `colorPivot` the pivot is 0 when the rows drawn hold a negative
value and a positive value, and the median of those rows otherwise. A
`colorPivot` that is written is used as it is. The domain is drawn even
about the pivot, the two ends the same distance from it, the greater of
the two distances the rows reach.


**Rationale.** A change, or a distance from a norm, is read as above or below a value.
Where a column crosses zero, zero is that value; where it does not, a
pivot of 0 puts every point on one arm and the scale reads as a
sequential ramp with a midpoint nobody can see, so the column's median is
the value that splits what is drawn. A spec that writes `colorPivot`
draws as Mosaic would, and only the default differs.


**Conformance layers suppressed:** 3

## DEV-0009 — colour — a diverging scale's default arms (`colorScale: diverging`, no `colorScheme`)

**Mosaic behaviour.** Mosaic's diverging colour scale defaults its scheme to `rdbu`:
ColorBrewer's red at the low end and blue at the high end.


**Brightfield behaviour.** With no `colorScheme` the arms are the Meridian design system's blue arm
at the low end and its brick-red arm at the high end, about the
design system's midpoint for the theme drawn (warm gray step 2 in light,
step 4 in dark). `colorScheme: rdbu` draws ColorBrewer's, red at the low
end and blue at the high end, as Mosaic does. A scheme that is named,
`viridis` or `blues` say, is drawn about the pivot with its middle colour
at the pivot.

On a diverging scale, a `colorRange` that holds the design system's pair
as the shelf writes it, the blue pole, the light theme's middle and the red pole, each within
one 8-bit step, is read as that pair and drawn in the theme the chart is
drawn in, so dark mode gets its dark middle. Any other `colorRange` of two
or more colours is drawn as written.


**Rationale.** The design system's pair has a neutral midpoint so that "nothing" reads
as nothing, and its arms are tuned to the chart surface in both themes.
Blue sits at the low end, where rdbu puts red, so a spec that wants
Mosaic's colours writes `colorScheme: rdbu`, and only the default
differs.
Mosaic has no scheme of that name, so the shelf writes the pair's
colours into the file, which Mosaic on a white page draws as brightfield
draws it in light mode.


**Conformance layers suppressed:** 3

## DEV-0010 — colour — a fixed domain on a diverging scale (`colorScale: diverging`, `colorDomain` as two numbers)

**Mosaic behaviour.** Mosaic's renderer keeps a diverging scale symmetric about its pivot, and
does so for a domain the file wrote as well as one inferred from the rows:
a `colorDomain` that is uneven about the pivot is widened on its short
side until both ends are the same distance from the pivot, so the ends
its legend reads are not the ends the file wrote.


**Brightfield behaviour.** A `colorDomain` of two numbers is drawn as written. With `colorPivot: 2`
and `colorDomain: [0, 10]` the legend's ends read 0 and 10, a point at 0
wears the low pole and a point at 10 the high pole, and each arm of the
ramp runs over its own span: from 0 to 2 below the pivot and from 2 to 10
above it. A diverging scale with no `colorDomain` is drawn even about the
pivot as before (DEV-0008), and so is one whose `colorDomain` is no pair of
numbers, `Fixed` among them.


**Rationale.** A domain is fixed in a file so that a colour means the same value in two
charts, and a renderer that widens it moves the colour of every value on
one side of the pivot by an amount nobody wrote. Drawing the ends as
written keeps the legend true to the file, and the arms' unequal rates are
the cost of an uneven domain that the author chose. A spec that wants
Mosaic's picture writes a domain even about its pivot, and only the uneven
one differs.


**Conformance layers suppressed:** 3

## DEV-0011 — colour — the count of steps of a stepped scale (`colorScale: quantize`, `colorN`)

**Mosaic behaviour.** Mosaic's renderer takes the thresholds of a `quantize` scale from tidy ticks
of the domain, so `colorN` is a target for the count and not the count: a
plot with `colorN: 5` over a column running 0 to 500001 comes out as six
steps there, their edges at round values. With no `colorN` it draws five
steps, and with a `colorRange` it draws as many steps as the range has
colours.


**Brightfield behaviour.** The count asked for is the count drawn. `colorN: 5` over a column running 0
to 500001 is five steps of equal width, each a fifth of the domain, the
domain being the `colorDomain` when the file writes one and the rows' own
otherwise (so `colorDomain: [0, 50]` gives five steps each 10 wide). A
point at an edge is in the step above it, and a point past either end is in
the end step. With no `colorN` it draws five steps, and a `colorRange` of
two or more colours gives the steps their colours and their count, whatever
`colorN` says. A `colorN` that is not a whole number from one to 256 draws
five steps, and the page's warning names the key and the value.


**Rationale.** The scale row of the settings list reads *steps · 5*, written as `colorN`,
and a count the explorer types is a count they expect to see: five colours
they can tell apart and name the band of, with a legend of five blocks.
Rounding the edges to tidy values gives a different count from the one in
the file and edges that are not the equal fifths the legend's labels say.
A spec that wants Mosaic's tidy edges writes a `colorDomain` with round
ends, and only a domain that does not divide into round steps differs.


**Conformance layers suppressed:** 3

## DEV-0012 — axes — the x and y axis keys on a plot with a map projection (`xTicks`, `xTickFormat`, `xGrid`, `grid`, `xZero`, `xNice`, `xReverse` and the `y` of each)

**Mosaic behaviour.** Mosaic hands a plot's axis attributes to Observable Plot, which has no x or
y scale on a plot with a projection: the projection takes their place, so
the planar units a projected point lands on are no axis, and none of these
keys sets a scale option. Mosaic web draws the map and does not report a
key it had no use for.


**Brightfield behaviour.** The map is drawn as the same file draws it without the key, and the
warning banner names each key as changing nothing on a plot with a map
projection, with the key first and then the plot. A tick count, a number
or date tick format and a gridline switch that asks for gridlines have no
frame to act on, because a plot with a projection draws a graticule where
the frame would be. `xZero` and `xNice`, and `yZero` and `yNice`, leave the
map's extent where it is, as `xReverse` and `yReverse` leave its
direction. A key that asks for nothing (a switch set to `false`) is not
named. A plot with no projection reads each of these keys as it did.


**Rationale.** An explorer who opens a Mosaic map that sets one of these keys is looking at
a map that differs from what they wrote only if brightfield acted on the
key, and is owed a line saying the key was not used if it did not. Reading
the key on a projected plot would move the map's extent for a request
Observable Plot has no scale to receive, and say nothing; leaving it
unread and unnamed would be the silence the axis vocabulary exists to
end. The picture is the one Mosaic draws, and the banner is what differs.


**Conformance layers suppressed:** 3

## DEV-0013 — axes — a tick format (`xTickFormat`, `yTickFormat`) of either kind on an axis of names

**Mosaic behaviour.** Mosaic's schema describes a tick format as a d3-format string for a
numeric scale and a d3-time-format string for a temporal one. An axis of
names is neither: Mosaic's band axis prints the names, so a format set on
one has nothing to format.


**Brightfield behaviour.** A band axis of names prints its names as they are, and the warning banner
names `xTickFormat` or `yTickFormat` as changing nothing on a category
axis, with the key first and then the plot. A number format and a date
format are named alike, and whether or not the names read as numbers: an
axis is an axis of names when its categories are neither all calendar
days nor all whole numbers spelled the way an integer prints, so `02134`
and `+7` stay names. A band of calendar days is a date axis and takes a
date format; a number format on it is named as the other kind of format,
as it was. A band of whole numbers is a number axis and takes a number
format (DEV-0019 says what it prints with none). A format that is no format at all is named once, as
such. A plot with no format on an axis of names says nothing.


**Rationale.** An explorer who opens a Mosaic chart that sets a format on an axis of names
sees the names and was told nothing, so a format that looked like it
should change the labels reads as a fault in brightfield. The picture is
the one Mosaic draws, because formatting names as numbers or dates would
draw text Mosaic does not; the banner is what differs, and says the key
had nothing to act on.


**Conformance layers suppressed:** 3

## DEV-0015 — axes — a count of the rows past an end the file fixed (`xDomain`, `yDomain`, `xyDomain` as two numbers)

**Mosaic behaviour.** Mosaic hands two numbers at `xDomain`, `yDomain` or `xyDomain` to
Observable Plot as the scale's domain, and the axis runs between them
whatever the rows span. Nothing on the plot says how many rows lie past
either end.


**Brightfield behaviour.** Each end of an axis whose ends the file wrote as two numbers, that rows
of a counting mark fell past, carries a triangle in the warning ink
pointing past the end and the number of those rows, outside the data
area: in the x title's row at the plot's left and right edges, and in the
y title's column, rotated as the title is, at its top and bottom edges.
The low end is wherever the axis draws its low value, so a reversed axis
draws it at the other side. An end no row lies past draws nothing. An
axis with no title has its title's band reserved only while it draws a
count; an axis with no title and no count reserves no band. A plot with
no fixed ends draws as before.

The count is of the rows the plot then draws, taken from each counting
mark's own batch on every composition, so after a brush on another tile
it counts the rows the brush left, and under a sample it counts the
sample the sampling notice names. A null is past neither end. An axis
the reader has panned or zoomed, an axis two numbers do not fix (dates,
names), and a plot with a map projection count nothing.

Marks that count, when the emitter's plan for the mark returns its rows
one for one, with no aggregate and no bin: `dot`, `dotX`, `dotY`, `circle`.
This build draws `dot` among them and not yet the other three.

Marks that draw no count: `area`, `areaY`, `areaX`, `barY`, `barX`, `cell`,
`cellX`, `cellY`, `line`, `lineX`, `lineY`, `rect`, `rectX`, `rectY`,
`rule`, `ruleX`, `ruleY`, `tickX`, `tickY`, `text`, `textX`, `textY`,
`link`, `vector`, `vectorX`, `vectorY`, `arrow`, `density`, `densityX`,
`densityY`, `denseLine`, `heatmap`, `contour`, `raster`, `rasterTile`,
`hexbin`, `hexgrid`, `hexagon`, `spike`, `waffleX`, `waffleY`, `regressionY`, `regressionX`,
`errorbarX`, `errorbarY`, `frame`, `axisX`, `axisY`, `axisFx`, `axisFy`,
`gridX`, `gridY`, `gridFx`, `gridFy`, `geo`, `sphere`, `graticule`,
`voronoi`, `voronoiMesh`, `delaunayMesh`, `delaunayLink`, `hull`,
`image`. A binned, raster or aggregating
mark among them (a `rectY` or a `barY` over a bin or a reducer, a
`hexbin`, a `heatmap`, a `raster`, a `contour`, the densities, the
regressions) holds bins, cells or summary rows in its batch rather than
rows, so it has nothing to count. A mark among them that draws rows (a
`line`, a `text`, a `ruleX`) is left for a change of its own.


**Rationale.** A reader of a chart whose axis the file fixed at 0 to 100 cannot tell
whether the picture holds every row or whether a hundred lie off the
end, and a chart's readers reach as wide as the general public. The
marks inside the frame are the ones Mosaic draws; the count is drawn
outside it, so the departure is ink brightfield adds and none it
changes. It is drawn for the marks whose batch holds rows, since a count
of bins or groups presented as a count of rows would mislead in the
direction the count exists to correct.


**Conformance layers suppressed:** 3

## DEV-0016 — colour — a pinned colour domain (`colorDomain: Fixed`)

**Mosaic behaviour.** Mosaic accepts `Fixed` at `colorDomain` as it does at `xDomain` and
`yDomain`: the colour scale's domain is fixed after the first render, on
whatever data the marks then hold, and later filtering leaves it where it
is, whether the colour paints numbers or names.


**Brightfield behaviour.** `colorDomain: Fixed` pins a colour that paints numbers and one that
paints names. For numbers the pin holds the two ends of a ramp, a
diverging scale or a stepped one, and a diverging scale's pivot, for the
fill and for the stroke, each of which has a scale of its own. For names
it holds the list of names and their order, on whichever of fill and
stroke carries the colour scale. Both are taken from the scales the
plot's first composition drew against, so a plot whose first render is
already filtered pins the filtered ends or names, as Mosaic does. The pin
keeps the scale's own colours and kind, and a fresh scale of another kind
(the colour moved from a ramp to names, or from a ramp to a diverging
scale) stands as inferred. A name the first composition did not hold is
listed after the pinned names when rows bring it.

Where the shelf's domain row sets `fixed`, the edit rebuilds the
dashboard and the rebuild drops any committed selection, so the pin is
taken from the unfiltered rows.


**Rationale.** A colour is pinned so that a value keeps its colour while another tile
sweeps the rows, which lets a reader compare the subset with the whole,
and so that a legend that filters its own plot goes on listing the names
it has not chosen. The capture moment is copied from Mosaic for the
reason DEV-0005 gives for the positional pins.


**Conformance layers suppressed:** 3

## DEV-0019 — axes — a band of whole numbers with no tick format (`xTickFormat`, `yTickFormat` unset)

**Mosaic behaviour.** Mosaic hands a numeric column on a band to Observable Plot, whose axis prints each number through `toLocaleString`, so with no tick format a year prints `2,024` and a code `12,000`. A text column's categories print as they are written.


**Brightfield behaviour.** A band whose categories are all whole numbers, spelled the way an integer prints, prints each category's text as it is with no format, whether its column holds numbers or text: `2024`, `12000`. With a number format set it is a number axis and prints through that format (DEV-0013). The counts-per-year tile Brightfield generates writes `xTickFormat: "d"`, so it prints `2024` in both; a chart over a numeric column on a band with no format, hand-written or not, draws `2024` here and `2,024` in Plot.


**Rationale.** A band of whole numbers is most often years or codes, which an explorer reads ungrouped, and grouping them by default would print `2,024` on every year axis Brightfield did not write a format for. A chart that wants either reading can say so with a format, which both draw alike.


**Conformance layers suppressed:** 3

## DEV-0020 — axes — a whole-number tick format (`xTickFormat`, `yTickFormat` of `d` or `,d`) on a linear axis whose ticks step by a fraction

**Mosaic behaviour.** Mosaic hands the format to Observable Plot, which rounds each tick to a whole number. Where the range is narrow enough that the ticks step by a fraction, two ticks print alike: `,d` from 1,000 to 1,002 prints `1,001` and `1,002` twice.


**Brightfield behaviour.** The format takes the decimals the step needs, trimmed where a tick is whole: `1,000`, `1,000.5`, `1,001`, `1,001.5`, `1,002`. The ticks are where they were, and a step of one or more prints as the format says. The hover tooltip follows the axis.


**Rationale.** A rounded label names a value its tick is not at, and a repeated one leaves an explorer unable to tell two gridlines apart.


**Conformance layers suppressed:** 3

## DEV-0021 — small multiples — a plot split by `fx` and `fy` on its marks

**Mosaic behaviour.** Mosaic hands `fx` and `fy` to Observable Plot on any mark. Plot draws a panel for each value, shares x and y between them, draws a mark that names neither in every panel, and labels the split with the column's name. Brushes, highlights and tips work in each panel.

Panels stand a tenth of a step apart. A name may run over its neighbour or off the chart, and where the plot's own axis is put on the same side the two are drawn over each other. A `facetMargin` wider than the plot's margin moves the panels' sizes and not their places, so the last ones run past the chart's own margin. `fxTicks` and `fxTickSpacing` choose no names unless `fxTicks` is a list.


**Brightfield behaviour.** Dot, line, area, bar, cell, rect, rule, tick, link, arrow, error bar, text, waffle, hexagon, vector, spike, Voronoi, Delaunay, hull and regression marks are split, as are frames, axes and grids. Panels share x and y, and a mark that names neither column, or sets `facet: null`, is drawn whole in every panel, empty ones included, unless its `facetAnchor` says which. An axis mark with no `facetAnchor` and no rows of its own stands along the whole edge of the grid, and not beside the last panel with rows. A mark of another kind is drawn whole in every panel. The `fx` or `fy` of a `raster` or a `heatmap` is named as acting on rows the mark does not draw (DEV-0040), and that of any other as not supported yet. A plot with a map projection or a `geo`, `hexbin` or `hexgrid` mark is not split, and a note names both keys.

Panels run in ascending order of the value, or in the order `fxDomain` lists. Rows with no value have a panel of their own, last. Each panel has a hairline outline, a combination no row holds included, with the values' names above the columns and at the right of the rows. The column's own name is not drawn; `fxLabel`, `fyLabel` and `facetLabel` write a title. A split bar's `sort` with a `limit` keeps that many bands, ranked by their largest value in any panel.

A plot that sets no padding, `Align` or `Round` for its panels has gaps of a tenth of a panel, no less than 8 pixels and no more than 24. One that sets any has them where Plot puts them, unrounded unless `fxRound` is `true`. Panels too small to read are left out and a note counts them. A range or an inset is kept on the chart, and one that leaves no room for a panel to be read, or a padding that does, is not used and is named in a note. A `frame` whose `fx` or `fy` is a number is drawn in the panel of the same name when the rows hold text, where Plot makes a second panel.

Names stand clear of the plot's own axis on the same side, and a name too long for its place is cut short. `facetMargin` settings are the least room the panels leave round them. A number in `fxTicks`, and `fxTickSpacing`, thin the names as they do an `axisFx` mark's.

Brushes and clicks, pan and zoom, the hover readout and named regions are off on a split plot. A brush or click is named in a note, and a pan or zoom says why it did not move. A filter from another plot does narrow a split one, and a panel it empties is dropped unless `fxDomain` or `fyDomain` is `Fixed` or lists it.


**Rationale.** A split chart is read by comparing panels on one pair of scales, and that part is drawn as Mosaic draws it. What reads a pointer back into data needs to know which panel it is over, so it is refused until it does, because a brush that filtered by the wrong panel's rows would look like it had worked.

A name drawn over an axis or off the chart cannot be read, so the names give way.


**Affected specs:** facet-interval.yaml

**Conformance layers suppressed:** 3

## DEV-0022 — nearest interactors and table inputs — when a hovered row is published

**Mosaic behaviour.** Mosaic publishes the row nearest the pointer (or the hovered table row) on each pointer move that changes it, so a sweep across a plot or table updates every linked view at every row it passes.


**Brightfield behaviour.** `nearest`, `nearestX`, `nearestY` and `input: table` publish once the pointer is still, and only when the row has changed. The clause, the clearing on leaving the plot or table and the value a plain param is set to are Mosaic's.


**Rationale.** A pointer on its way across a chart or table is not a request to query every linked view. It is the rule the hover readout already keeps.


**Conformance layers suppressed:** 4

## DEV-0023 — toggle interactors — a click on a mark drawn behind

**Mosaic behaviour.** Mosaic's toggle answers a click on an element of its own mark. A click on another mark of the plot is a click on empty space and clears the selection.


**Brightfield behaviour.** A click on an earlier mark of the same plot that draws the same columns chooses that element's value. A click on any other mark, or on empty space, clears as Mosaic's does.


**Rationale.** A filtered bar drawn over the whole one is one bar to a reader, and the part of the whole bar that shows is where they click to choose it.


**Conformance layers suppressed:** 4

## DEV-0024 — pan and zoom interactors — when linked plots follow a gesture

**Mosaic behaviour.** Mosaic updates the bound axis selections on every pointer-move and wheel step, so linked plots move frame by frame alongside the plot under the pointer.


**Brightfield behaviour.** The plot under the pointer moves with every drag or wheel step, and linked plots follow once the gesture settles (button release or the end of a wheel turn). The published interval clauses and resulting linked extents are Mosaic's.


**Rationale.** Brightfield's navigation rule issues one query per settled gesture rather than putting DuckDB round trips inside the pointer loop. Moving the plot under the pointer immediately keeps direct manipulation responsive while settling linked plots once.


**Conformance layers suppressed:** 4

## DEV-0025 — pan and zoom — plots that declare no pan or zoom interactor

**Mosaic behaviour.** A plot in Mosaic can be panned or zoomed only when its spec declares one of the pan or panZoom interactors.


**Brightfield behaviour.** A plot that declares no pan or zoom interactor can still be panned with secondary drag and zoomed with the wheel (or from the keyboard), scoped to that plot alone, without publishing to any selection. A plot that does declare one takes exactly the axes and gestures its file names.


**Rationale.** Brightfield offers view navigation on every continuous chart by default so explorers can inspect dense plots without editing the file first. Declaring a pan or zoom interactor opts into Mosaic's exact axis and gesture rules.


**Conformance layers suppressed:** 4

## DEV-0026 — settings for a web page: ariaLabel, ariaDescription, ariaHidden, pointerEvents, href, target and crossOrigin

**Mosaic behaviour.** Mosaic hands these to Observable Plot, which writes them on the SVG elements it makes. `ariaLabel`, `ariaDescription` and `ariaHidden`, and an axis's own forms such as `xAriaLabel`, tell a screen reader about an element. `pointerEvents` tells the browser whether an element takes a click. `href` and `target` wrap a mark in a link. `crossOrigin`, on an `image`, says how the browser asks another site for a picture.


**Brightfield behaviour.** They are kept in the file and change nothing drawn. A note names each one a file sets, once.


**Rationale.** Brightfield draws a chart in its own window, where a mark is not an element a browser can label or link. Opening a web address from a chart file somebody else wrote is a question of safety that a drawing option should not settle.


## DEV-0027 — settings for a browser's drawing: style, imageFilter, shapeRendering and imageRendering

**Mosaic behaviour.** `style` puts CSS on the whole plot and `imageFilter` a CSS filter on a mark. `shapeRendering` and `imageRendering` are hints to the browser about smoothing edges and enlarged pictures.


**Brightfield behaviour.** They are kept in the file and change nothing drawn. A note names each one a file sets, once. `imageRendering` is drawn on the three marks that are pictures read or made a pixel at a time: `image`, `denseLine` and `rasterTile`.


**Rationale.** CSS needs a browser's style engine, and the hints are about a browser's rasteriser. Brightfield draws with neither. What charts set through `style` most, a font size, has an option of its own on a text mark.


## DEV-0028 — typefaces: fontFamily and fontVariant

**Mosaic behaviour.** `fontFamily` names any typeface the reader's machine has, and `fontVariant`, with an axis's own forms such as `xFontVariant`, picks a variant of it, such as figures of equal width.


**Brightfield behaviour.** Text is drawn in the faces Brightfield ships. A note names each of these a file sets, once.


**Rationale.** A chart that uses whichever faces a machine has does not look the same on two machines, and its labels do not take the same room.


## DEV-0029 — specialist marks — `image`, `vector`, `denseLine`, `sphere` and `graticule`

**Mosaic behaviour.** `image` hands each address to the browser, which reads any site and any size, and `crossOrigin` says how it asks another site. `vector` takes a `shape` that is a word (`arrow`, `spike`) or an object with a drawing function of its own. `denseLine` leaves the order of two points of one line in one column of cells to the database. A plot that holds `graticule` draws those lines and labels none of them.


**Brightfield behaviour.** Pictures are read off the window's thread and a chart draws before they land. One picture may be 10 MB, 40 million pixels and 30 seconds, and a chart's together 2,000 addresses, 200 MB, 200 million pixels and 60 seconds. PNG, JPEG, WebP, SVG and the first frame of a GIF are drawn. A path is read from the chart's folder and nowhere above it, and a Protocol nobody has trusted asks nothing of the web. A picture that is not drawn is counted in a note. `crossOrigin` is one of the settings for a web page (DEV-0026).

`vector` draws the two named shapes; another `shape` is named as not used. `denseLine` orders two points of one line in one column by their exact position, so a chart draws the same each time. A `graticule` mark replaces the grid Brightfield draws behind a map by itself, and its lines are labelled at the frame's edges as that grid's are.


**Rationale.** A chart's file and the addresses in its data are often somebody else's, and a desktop app has none of a browser's rules between a page and the machine it runs on, so each read is bounded and none is made for work nobody has trusted. A drawing function is JavaScript, which a chart file cannot hold.


**Conformance layers suppressed:** 3

## DEV-0030 — transforms — a bin with `interval: number` or `interval: date` written

**Mosaic behaviour.** Mosaic documents `number` as numeric binning, even over dates, and `date` as a unit of time picked from the data's extent. Its code passes either word to DuckDB as the unit of time itself, which DuckDB refuses, so the mark does not draw.


**Brightfield behaviour.** Both do what Mosaic documents. `number` over a date column cuts the time in milliseconds, and `date` is the bin a date column has with no interval written.


**Rationale.** The documentation says what an author who writes either word wants, and there is no picture of Mosaic's to match.


## DEV-0031 — transforms — sketches (`hllSketch`, `cpcSketch`, `kllSketch` and those that read them) in the Mac App Store edition

**Mosaic behaviour.** Mosaic writes the functions of DuckDB's `datasketches` extension, and leaves loading it to the author.


**Brightfield behaviour.** The full edition loads the extension for a chart that uses a sketch and installs it the first time. The Mac App Store edition does not run sketches: the mark is refused with the extension's name, and the rest of the page draws.


**Rationale.** An app from the Mac App Store may not download code to run.


## DEV-0032 — selections: a brush, pan or zoom on an axis in percent (`xPercent`, `yPercent`)

**Mosaic behaviour.** Mosaic reads the ends of a brush, a pan or a zoom off an axis in percent as the numbers the axis shows, a hundred times the column's own, and filters the column by them. A brush from 20% to 40% keeps the rows from 20 to 40.


**Brightfield behaviour.** The ends are the column's own numbers. A brush from 20% to 40% keeps the rows from 0.2 to 0.4, which are the rows under it.


**Rationale.** A selection keeps what it is drawn over, on an axis in percent as on any other.


## DEV-0033 — selections: where a brush can be drawn on a plot that writes a range (`xRange`, `yRange`)

**Mosaic behaviour.** Mosaic keeps a brush inside the ranges of the plot's x and y scales, so a brush cannot start in the room a narrow range leaves beside the axis.


**Brightfield behaviour.** A brush can start and end anywhere inside the plot's frame. A side past the end of the axis stands on the value the scale gives that pixel, or on the end of the domain where the axis is clamped.


**Rationale.** Rows past the ends of a written domain are drawn in that room, and a brush drawn over them keeps them.


## DEV-0034 — settings that change nothing in a Mosaic chart: `fxLine` and `fyLine`, markers on an axis mark, picks on a facet grid mark, a margin on a mark, and `frameAnchor` on a density or a `hexbin`

**Mosaic behaviour.** Mosaic hands `fxLine` and `fyLine` to Observable Plot, which draws no line along the names of small charts whatever they are set to. It takes `marker`, `markerStart`, `markerMid` and `markerEnd` on an axis mark, whose ticks wear none, and `select`, `sort`, `reverse` and `z` on `gridFx` and `gridFy`, which draw the same line whichever of a panel's rows is picked. A `margin`, `marginTop`, `marginRight`, `marginBottom` or `marginLeft` on a mark is never used: `DEFAULT_ATTRIBUTES` in Mosaic's `plot.js` writes four margins on every plot, and those stand over what a mark asks for. A `frameAnchor` places a mark that lacks an x or a y, and `Density1DMark.js`, `Density2DMark.js` and `HexbinMark.js` give each place they draw both.


**Brightfield behaviour.** The chart is drawn as it is without them, and a note names each one a file sets, once.


**Rationale.** The chart is Mosaic's own. The note tells an author who expected a line that none is coming.


## DEV-0035 — `text` naming a column on an axis mark whose rows place no ticks

**Mosaic behaviour.** Mosaic hands `text` to Observable Plot, which reads the column from the mark's rows. An axis mark with no `data`, or whose `data` is a list of values, has no such column, so its ticks are drawn with no labels.


**Brightfield behaviour.** The ticks keep the labels they would have without `text`, and a note says `text` was not used. An axis mark over a table that names no column for its ticks is drawn the same way. A list of texts is still given to the ticks in order.


**Rationale.** An axis with no labels cannot be read, and a file that names a column there has most likely left out its `data` or its `x`.


## DEV-0036 — values past the ends of a colour or opacity scale (`colorClamp`, `opacityClamp`)

**Mosaic behaviour.** Mosaic runs a colour or opacity scale on past its ends unless `colorClamp` or `opacityClamp` is `true`. Under a `colorRange` a value past the domain is drawn in a colour past the range's last, and under a named scheme it wears the scheme's end.


**Brightfield behaviour.** A value past an end is drawn as the end is, whether or not the clamp is written. `colorClamp: false` beside a `colorRange`, and `opacityClamp: false` beside an `opacityRange`, run the scale on past its ends as Mosaic does. With no range written, `false` changes nothing and a note says so.


**Rationale.** A colour past the ends of a legend is one the legend does not show, so a reader cannot look it up. A file that wants it says so.


## DEV-0037 — maps fitted to an area (`projectionDomain`) whose edges curve

**Mosaic behaviour.** Mosaic hands the area to Observable Plot, which fits the map to the points it would draw of each edge, thinned to what shows at the size it first draws the map. An edge that bulges past its corners can stand a little outside the frame, and well outside on a conic map with written parallels, which is first drawn very small.


**Brightfield behaviour.** The map is fitted to the curve of each edge, so the whole area is in the frame. Where no edge bulges past its corners the two are the same.


**Rationale.** An author who writes an area means all of it to show.


## DEV-0038 — the whole globe on a `conic-conformal` map that writes `projectionParallels`

**Mosaic behaviour.** Mosaic hands the parallels to Observable Plot, which fits the map to the outline of the whole globe. The pole opposite the cone stands thousands of times further away than the land does, so every place is drawn on one point.


**Brightfield behaviour.** The map keeps the frame it has with no parallels written, so the places stay apart. A `projectionDomain` is fitted as it is on any other map.


**Rationale.** A map drawn on one point shows nothing.


## DEV-0039 — `densityX` and `densityY` over an axis drawn on a log scale

**Mosaic behaviour.** Mosaic smooths the counts over places evenly spaced in the logarithm, and then draws them at places evenly spaced in the data. A peak is drawn to the right of the rows that make it.


**Brightfield behaviour.** Each place of the curve is drawn where the rows it was counted from are.


**Rationale.** A curve whose peak stands away from its rows misreads the data.


## DEV-0040 — `title`, `tip`, `channels`, `sort`, `reverse`, `select`, `filter`, `fx`, `fy` and `facet` on a `raster` or a `heatmap`; `channels`, `sort`, `reverse`, `select` and `filter` on a fitted line or a `frame`; and `channels` on a density or a `contour`

**Mosaic behaviour.** None of them has an effect of its own. One that names a column also splits a raster's cells by it, and draws one picture over another.


**Brightfield behaviour.** They are not used, and a note names each one.


**Rationale.** The picture, the line or the summary has no row for a readout to name, or to order or leave out, and laying pictures over each other hides all but the last.


## DEV-0041 — `fill` on a `line`, `lineX`, `lineY` or `link` with no `fillOpacity`

**Mosaic behaviour.** Mosaic hands `fill` to Observable Plot, which fills the shape the line encloses and draws no line unless a `stroke` is written too. A `fill` naming a column splits a line into one shape for each value.


**Brightfield behaviour.** With no `fillOpacity`, no shape is filled. A `fill` that is a colour, with no `stroke` beside it, is the colour of the line. A `fill` beside a `stroke` is not used: the line has the `stroke`'s colour, except that where the `stroke` names a column and a row has no value in it, that row takes the `fill`. A `fill` naming a column colours each `link` by its row, and is not used on a `line`, `lineX` or `lineY`, which is neither coloured nor split by it. A `stroke` written as `currentColor`, as a function such as `rgb(1, 2, 3)` or through a parameter is not read, and counts as not written. A `fill` written as a function or through a parameter is not used, and one of `currentColor` is the line's own default colour. A note names each `fill` that is not used. `fill: none`, or a hex colour with no opacity such as `#0000`, changes nothing, except that a row with no value in the `stroke`'s column is then not drawn.

With a `fillOpacity`, the shape is filled at that opacity, a column splits a line into shapes as it does in Mosaic, and the line is drawn only where a `stroke` names its colour. A `fill` of `currentColor` fills nothing, and a note names it. A note names a `fillOpacity` with no `fill`.


**Rationale.** A line written with a `fill` is nearly always meant as a line in that colour, and a solid shape across the chart hides what is under it. An author who writes an opacity for the fill is asking for the shape.


## DEV-0042 — a `raster`, `heatmap`, `contour`, `density`, `densityX` or `densityY` split by a column with very many values, and a `denseLine` or a `rasterTile` split into more cells than can be held at once

**Mosaic behaviour.** Mosaic draws a picture or a curve for each value, however many there are.


**Brightfield behaviour.** A density draws up to a hundred values apart, or fewer where its cells are so many that a hundred grids of them would not fit in memory. The values past that are added together and drawn as the last one. A `denseLine` and a `rasterTile` have the limit on memory alone. A note says how many values were drawn on their own. A `densityX` or a `densityY` is not split by the column it takes its values from, where Mosaic draws a curve for each of them.


**Rationale.** A column with that many values holds measurements and not kinds, and a grid for each of them could fill the machine's memory. No row is left out.


## DEV-0043 — `interpolate` as `nearest`, `barycentric` or `random-walk` on a `raster`, `heatmap`, `contour` or `density`

**Mosaic behaviour.** Mosaic hands each cell that holds rows to Observable Plot by its corner, so the values filled in between stand half a cell away from the rows they come from.


**Brightfield behaviour.** Each is handed over by its middle, and a cell that holds rows keeps its own value.


**Rationale.** A filled picture lines up with the one that is not filled.


## DEV-0044 — `filter` by a column on a `densityX` or `densityY`, `sort` by a column a density or a `contour` is not split by, and `sort` or `select` by a place on x or y on a `contour`

**Mosaic behaviour.** These marks draw rows Mosaic works out, which hold the columns the mark is split by and no others (`Density1DMark.js`, `Density2DMark.js` and `ContourMark.js`). Observable Plot is asked for a column that is not there, or for the place of a shape that has none, and the whole chart fails.


**Brightfield behaviour.** A filter column splits the curve, as it already splits a `density` in Mosaic, and the curves it does not hold for are left out. The `sort` and the `select` are not used, and a note names each.


**Rationale.** The chart is drawn, and the filter does what it says.


## DEV-0045 — the labels of the ticks an axis mark's `data` places, with no `text`

**Mosaic behaviour.** An axis mark with `data` has a tick for each row or each value of a list. Mosaic hands Observable Plot the rows of a table as a count and a column, so Plot has no value to label a tick with and writes `NaN` at each. A list is labelled with its own numbers on an axis in percent too: 0.25 stands at 25% and reads 0, since Plot rounds it as it would the axis's 0 to 100.


**Brightfield behaviour.** Each tick reads the value it stands at, in the numbers its axis shows: 0.25 reads 25 on an axis in percent. The ticks stand where Mosaic's do. A `ticks` list and an `interval` are in percent there, as in Mosaic.


**Rationale.** A label says where its tick stands, and one axis writes its numbers in one way.


