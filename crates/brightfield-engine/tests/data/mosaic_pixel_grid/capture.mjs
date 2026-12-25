// Writes reference.json beside this file: the cells Mosaic's own SQL returns
// for the cases in `brightfield-engine`'s `pixel_grid` tests.
//
//   npm install --ignore-scripts @uwdata/mosaic-sql@0.36.0
//   DUCKDB=<the DuckDB CLI> node capture.mjs
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { Query, lineDensity } from '@uwdata/mosaic-sql';
import { sql } from '@uwdata/mosaic-sql';

const rows = `CREATE TABLE t AS SELECT
  (i * 37 % 101) / 4.0 AS x, (i * i * 13 % 97) - 20.5 AS y,
  'l' || (i % 3) AS k, 'g' || (i % 2) AS g, i % 5 + 0.5 AS w,
  DATE '2020-01-01' + CAST(i * 37 % 101 AS INTEGER) AS d
  FROM range(60) AS r(i);`;

const run = text => JSON.parse(
  execFileSync(process.env.DUCKDB ?? 'duckdb', ['-json', '-c', rows + text], { encoding: 'utf8' }) || '[]'
);

// `binExpr` with `bin1d`: (v - lo) * ((bins - pad) / (hi - lo)).
const place = (column, lo, hi, bins, pad) =>
  sql`((${column})::DOUBLE - ${lo}) * ${(bins - pad) / (hi - lo)}::DOUBLE`;

const [{ x0, x1, y0, y1, d0, d1 }] = run(`SELECT min(x) AS x0, max(x) AS x1,
  min(y)::DOUBLE AS y0, max(y)::DOUBLE AS y1, epoch_ms(min(d)) AS d0, epoch_ms(max(d)) AS d1 FROM t`);
const ends = { x: [x0, x1], y: [y0, y1], d: [d0, d1] };

function lines({ x = 'x', nx, ny, pad = 1, z = ['k'], groupby = [], normalize = true, xe, ye }) {
  const [xl, xh] = xe ?? ends[x];
  const [yl, yh] = ye ?? ends.y;
  const q = Query.from('t').select(z.concat(groupby));
  const at = x === 'd' ? sql`epoch_ms(d)` : sql`x`;
  return String(lineDensity(q, place(at, xl, xh, nx, pad), place(sql`y`, yl, yh, ny, pad),
    z, nx, ny, groupby, normalize));
}

// `bin2d` and `binLinear2d` as RasterTileMark runs them over the one tile that
// covers the data, its origin at the data's low corner.
function points({ nx, ny, pad = 1, weight, linear }) {
  const x = `(x - ${x0}) * ${(nx - pad) / (x1 - x0)}::DOUBLE`;
  const y = `(y - ${y0}) * ${(ny - pad) / (y1 - y0)}::DOUBLE`;
  const inside = pad ? '' : ` WHERE x < ${x1} AND y < ${y1}`;
  if (!linear) {
    return `SELECT FLOOR(${x})::INTEGER + FLOOR(${y})::INTEGER * ${nx} AS index,
      ${weight ? 'sum(w)' : 'count(*)'} AS density FROM t${inside} GROUP BY index`;
  }
  const by = weight ? ' * w' : '';
  const corner = (a, b) => `SELECT FLOOR(xp)::INTEGER + ${a} + (FLOOR(yp)::INTEGER + ${b}) * ${nx} AS i,
    ${a ? '(xp - FLOOR(xp)::INTEGER)' : '(FLOOR(xp)::INTEGER + 1 - xp)'}
    * ${b ? '(yp - FLOOR(yp)::INTEGER)' : '(FLOOR(yp)::INTEGER + 1 - yp)'}${by} AS w FROM q`;
  return `WITH q AS (SELECT ${x} AS xp, ${y} AS yp, w FROM t${inside})
    SELECT i AS index, sum(w) AS density FROM (${[[0, 0], [0, 1], [1, 0], [1, 1]]
    .map(c => corner(...c)).join(' UNION ALL ')}) GROUP BY i HAVING sum(w) <> 0`;
}

// 101 columns give each of a line's points a column of its own. Mosaic sorts a
// line by column alone, so points that share one come in no fixed order.
const cases = {
  lines: [{ nx: 101, ny: 12 }, lines],
  lines_unnormalised: [{ nx: 101, ny: 12, normalize: false }, lines],
  lines_unpadded: [{ nx: 101, ny: 12, pad: 0 }, lines],
  lines_grouped: [{ nx: 101, ny: 10, groupby: ['g'] }, lines],
  lines_one_series: [{ nx: 101, ny: 10, z: [] }, lines],
  lines_dates: [{ x: 'd', nx: 101, ny: 9 }, lines],
  lines_cut: [{ nx: 101, ny: 12, xe: [5, 15], ye: [0, 40] }, lines],
  // The ends d3's scaleLinear().domain([-20.5, 71.5]).nice() gives.
  lines_nice: [{ nx: 101, ny: 12, ye: [-30, 80] }, lines],
  points: [{ nx: 20, ny: 12 }, points],
  points_unpadded: [{ nx: 20, ny: 12, pad: 0 }, points],
  points_weighted: [{ nx: 20, ny: 12, weight: true }, points],
  points_linear: [{ nx: 20, ny: 12, linear: true }, points]
};

const out = {};
for (const [name, [options, query]] of Object.entries(cases)) {
  const { nx } = options;
  out[name] = run(query(options))
    .map(r => [r.g ?? '', r.index % nx, Math.floor(r.index / nx), Number(r.density)])
    .sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : a[2] - b[2] || a[1] - b[1]);
}
writeFileSync(new URL('./reference.json', import.meta.url),
  `{\n${Object.entries(out).map(([k, v]) => `  ${JSON.stringify(k)}: ${JSON.stringify(v)}`).join(',\n')}\n}\n`);
