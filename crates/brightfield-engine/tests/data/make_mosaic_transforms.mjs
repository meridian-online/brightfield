// Writes mosaic_transforms.json: for each case below, the SQL that Mosaic's own
// packages write for the mark. `mosaic_transform_oracle.rs` runs that SQL and
// Brightfield's over the same table and compares the rows.
//
// In an empty folder outside this repository:
//   npm install --ignore-scripts @uwdata/mosaic-spec@0.36.0 @uwdata/vgplot@0.36.0
//   cp <this file> . && node make_mosaic_transforms.mjs > mosaic_transforms.json
//
// A case is a mark's channels, and the params its spec declares. Each channel
// comes back as a column of the channel's own name.
import * as vg from '@uwdata/vgplot';
import { parseSpec } from '@uwdata/mosaic-spec';
import { column } from '@uwdata/mosaic-sql';
import { markQuery } from './node_modules/@uwdata/mosaic-plot/src/marks/Mark.js';

const win = { partitionby: 'g', orderby: 'd' };
const cases = [];
const add = (name, options, { params, mark = 'dot' } = {}) =>
  cases.push({ name, mark, ...(params ? { params } : {}), options });

// Row by row.
add('sql', { x: { sql: 'v * 2 + 1' }, y: 'w' });
add('sql over a struct field', { x: { sql: `s."name"` }, y: 'w' });
add('sql with a param', { x: { sql: 'v + $p' }, y: 'w' }, { params: { p: 3 } });
add('sql with a text param', { x: { sql: `concat(g, $p, '$p')` }, y: 'w' }, { params: { p: "it's" } });
add('sql with a column param', { x: { sql: '$$c * 2' }, y: 'w' }, { params: { c: 'v' } });
add('sql over source', {
  x: 'd',
  y: { sql: 'v / (SELECT max(v) FROM t WHERE g = source.g AND d = $point)' },
  stroke: 'g',
}, { mark: 'lineY', params: { point: '2024-01-15' } });
add('sql with a window', { x: 'd', y: { sql: 'sum(v) OVER (ORDER BY d)' } });
add('column', { x: { column: 'v' }, y: { column: 'odd name' } });
add('column from a param', { x: { column: '$c' }, y: 'w' }, { params: { c: 'v' } });
for (const name of ['dateMonth', 'dateMonthDay', 'dateDay']) {
  add(name, { x: { [name]: 'd' }, y: 'v' });
  add(`${name} over a timestamp`, { x: { [name]: 'at' }, y: 'v' });
}

// Grouped.
for (const name of ['avg', 'count', 'first', 'geomean', 'last', 'max', 'median', 'min', 'mode',
  'product', 'stddev', 'stddevPop', 'sum', 'variance', 'varPop']) {
  add(name, { x: 'g', y: { [name]: 'v' } });
  add(`${name} by an expression`, { x: { sql: 'upper(h)' }, y: { [name]: 'v' }, fill: 'g' });
}
for (const name of ['argmax', 'argmin', 'covariance', 'covarPop']) {
  add(name, { x: 'g', y: { [name]: ['v', 'w'] } });
}
add('quantile', { x: 'g', y: { quantile: ['v', 0.9] } });
add('quantile with a param', { x: 'g', y: { quantile: ['v', '$q'] } }, { params: { q: 0.25 } });
add('count of rows', { x: { dateMonth: 'd' }, y: { count: null } });
add('count distinct', { x: 'g', y: { count: 'h', distinct: true } });
add('sum distinct', { x: { sql: 'h' }, y: { sum: 'v', distinct: true } });
add('min and max of dates', { x: { min: 'd' }, y: { max: 'd' }, fill: 'g' });
add('aggregate of an expression', { x: 'g', y: { avg: { sql: 'v * w' } } });
add('expression that aggregates', { x: 'g', y: { sql: 'sum(v) / count(*)' } });
add('expression that aggregates over source', { x: { sql: 'source.g' }, y: { sql: 'sum(source.v)' } });
add('no group', { x: { avg: 'v' }, y: { median: 'w' } });
add('grouped bars', { x: { sql: 'lower(g)' }, y: { median: 'v' } }, { mark: 'barY' });
add('grouped lines', { x: { dateMonth: 'd' }, y: { avg: 'v' }, stroke: 'g' }, { mark: 'lineY' });
add('grouped cells', { x: 'g', y: { sql: 'month(d)' }, fill: { stddev: 'v' } }, { mark: 'cell' });

// Windows.
for (const name of ['row_number', 'rank', 'dense_rank', 'percent_rank', 'cume_dist']) {
  add(name, { x: 'd', y: { [name]: null, ...win } });
}
add('ntile', { x: 'd', y: { ntile: 3, ...win } });
for (const name of ['lag', 'lead']) {
  add(name, { x: 'd', y: { [name]: 'v', ...win } });
  add(`${name} by two`, { x: 'd', y: { [name]: ['v', 2, 0], ...win } });
}
add('first_value', { x: 'd', y: { first_value: 'v', ...win } });
add('last_value', { x: 'd', y: { last_value: 'v', ...win, rows: [0, null] } });
add('nth_value', { x: 'd', y: { nth_value: ['v', 2], ...win } });
add('running total', { x: 'd', y: { sum: 'v', orderby: 'd' }, fill: 'g' });
add('moving average', { x: 'd', y: { avg: 'v', orderby: 'd', rows: [-2, 0] } });
add('moving average with a param', { x: 'd', y: { avg: 'v', orderby: 'd', rows: '$frame' } }, { params: { frame: [-1, 1] } });
add('centred frame', { x: 'd', y: { avg: 'v', orderby: 'd', rows: [1, 1] } });
add('range in days', { x: 'd', y: { sum: 'v', orderby: 'd', range: [{ days: 20 }, { days: 0 }] } });
add('share of a group', { x: 'd', y: { sum: 'v', partitionby: 'g' } });
add('two partitions', { x: 'd', y: { count: 'v', partitionby: ['g', 'h'] } });

// Bins. Mosaic writes these from the plot's extent, which `EXTENTS` stands in
// for.
for (const [name, options] of Object.entries({
  bin: {},
  'bin in ten': { steps: 10 },
  'bin by a step': { step: 3 },
  'bin by a least step': { minstep: 4 },
  'bin not rounded': { nice: false, steps: 7 },
  'bin offset': { offset: 1 },
})) {
  add(name, { x: { bin: 'v', ...options }, y: 'w' });
  add(`${name}, counted`, { x: { bin: 'v', ...options }, y: { count: null } });
}
for (const [name, options] of Object.entries({
  'bin of dates': {},
  'bin of dates in five': { steps: 5 },
  'bin by month': { interval: 'month' },
  'bin by two weeks': { interval: 'day', step: 14 },
  'bin by month offset': { interval: 'month', offset: 1 },
})) {
  add(name, { x: { bin: 'd', ...options }, y: 'v' });
  add(`${name}, counted`, { x: { bin: 'd', ...options }, y: { count: null } });
  add(`${name}, over times`, { x: { bin: 'at', ...options }, y: 'v' });
}
add('bars by month', { x: { bin: 'd', interval: 'month' }, y: { median: 'v' } }, { mark: 'rectY' });
add('bars of dates', { x: { bin: 'd' }, y: { max: 'v' } }, { mark: 'rectY' });
add('bars of numbers', { x: { bin: 'v', steps: 8 }, y: { median: 'w' } }, { mark: 'rectY' });

// These need an extension of DuckDB's.
add('centroid', { x: { centroid: 'geom' }, y: 'v' });
add('centroidX', { x: { centroidX: 'geom' }, y: { centroidY: 'geom' } });
add('geojson', { x: { geojson: 'geom' }, y: 'v' });
add('hll', { x: 'g', y: { hllEstimate: { hllSketch: 'i' } } });
add('hll merged', { x: 'g', y: { hllEstimate: { hllUnion: 'hll' } } });
add('cpc', { x: 'g', y: { cpcEstimate: { cpcSketch: 'i' } } });
add('cpc merged', { x: 'g', y: { cpcEstimate: { cpcUnion: 'cpc' } } });
add('kll', { x: 'g', y: { kllQuantile: [{ kllSketch: 'v' }, 0.5] } });

// The table's own extents: the test checks them against its table.
const EXTENTS = {
  v: { type: 'number', min: 1.5, max: 41.5 },
  d: { type: 'date', min: Date.UTC(2024, 0, 15), max: Date.UTC(2024, 6, 28) },
  at: { type: 'date', min: Date.UTC(2024, 0, 15, 9, 30), max: Date.UTC(2024, 2, 5, 18, 30) },
};
// A bin comes back as a function of the mark it is on.
const binned = (fn, c, channel) => fn({
  type: c.mark,
  plot: { getAttribute: () => undefined },
  channelField: () => EXTENTS[c.options[channel].bin],
}, channel);

const read = (value) =>
  value !== null && typeof value === 'object' && !Array.isArray(value) && 'value' in value && !value.type
    ? value.value : value;
const out = cases.map((c) => {
  const spec = {
    ...(c.params ? { params: c.params } : {}),
    data: { t: { file: 't.parquet' } },
    plot: [{ mark: c.mark, data: { from: 't' }, ...c.options }],
  };
  try {
    const ast = parseSpec(spec);
    const activeParams = new Map(Object.entries(c.params ?? {})
      .map(([k, v]) => [k, vg.Param.value(v)]));
    const mark = (ast.root.children ?? [ast.root])[0];
    const channels = Object.entries(mark.options.options).flatMap(([channel, node]) => {
      const field = read(node.instantiate({ api: vg, activeParams }));
      const fields = typeof field === 'function' ? binned(field, c, channel) : { [channel]: field };
      return Object.entries(fields).map(([as, value]) => (
        { channel: as, as, field: typeof value === 'string' ? column(value) : value }));
    });
    return { ...c, sql: String(markQuery(channels, 't')) };
  } catch (error) {
    return { ...c, sql: null, error: String(error.message ?? error) };
  }
});
console.log(JSON.stringify(out, null, 1));
