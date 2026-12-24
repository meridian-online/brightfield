// Run Mosaic's published examples and write what Mosaic encoded for each one.
//
//   node capture.mjs [--check] [name ...]
//
// Writes crates/brightfield-conformance/vendor/mosaic-output/<name>.json, which
// Brightfield's side-by-side check compares its own marks, scales and selections
// with. With --check it writes nothing and fails when a file would change.
// README.md says what each file holds and which of Mosaic's choices are set aside.
import './dom.mjs';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import yaml from 'js-yaml';
import { Coordinator, isSelection } from '@uwdata/mosaic-core';
import { NodeConnector } from '@uwdata/mosaic-core/node-connector';
import { DuckDB } from '@uwdata/mosaic-duckdb';
import { astToDOM, parseSpec } from '@uwdata/mosaic-spec';
import { createAPIContext } from '@uwdata/vgplot';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const VENDOR = path.join(HERE, '../../crates/brightfield-conformance/vendor');
const SPECS = path.join(HERE, '../../crates/brightfield-spec/vendor/mosaic-specs/yaml');
const DATA = path.join(VENDOR, 'mosaic-data');
const OUT = path.join(VENDOR, 'mosaic-output');
const REMOTE = 'https://pub-1da360b43ceb401c809f68ca37c7f8a4.r2.dev/data/';
const WORKERS = 4;
/** Results up to this many rows are written whole, and larger ones summarised. */
const WHOLE_ROWS = 300;
const SCALES = ['x', 'y', 'fx', 'fy', 'color', 'opacity', 'r', 'symbol', 'length'];
/** Actions that give different rows on each run, by example and input. */
const LEFT_OUT = {
  'linear-regression-10m': { 0: 'the other choices read tables the example samples at random' }
};
/** What a regression's query returns of each line it fits. */
const FIT = ['intercept', 'slope', 'n', 'xm', 'ssx', 'ssy', 'x0', 'x1'];

/** Marks whose own rows are a pixel grid. */
const isGrid = mark => mark.grids0 != null;

// ---------------------------------------------------------------- the spec

/** Read an example, with its data files where the capture keeps them. */
function readSpec(name) {
  const text = fs.readFileSync(path.join(SPECS, `${name}.yaml`), 'utf8')
    .replaceAll(REMOTE, `${DATA}/remote/`)
    .replaceAll(/(?<=['" ])data\//g, `${DATA}/`);
  return readEveryRow(yaml.load(text));
}

/**
 * Ask line and area marks for every row. Mosaic thins a long line to the rows
 * that change a pixel at the plot's own width, which is a drawing saving and no
 * part of what the chart encodes. An example that sets `optimize` keeps it.
 */
function readEveryRow(node) {
  if (Array.isArray(node)) return node.map(readEveryRow);
  if (node === null || typeof node !== 'object' || node instanceof Date) return node;
  const out = Object.fromEntries(Object.entries(node).map(([k, v]) => [k, readEveryRow(v)]));
  if (/^(line|area)/.test(out.mark ?? '') && out.data?.from && !('optimize' in out.data)) {
    out.data = { ...out.data, optimize: false };
  }
  return out;
}

// ---------------------------------------------------------------- values

const round = v => (Number.isFinite(v) ? Number(v.toPrecision(10)) : null);

/** The box around a GeoJSON geometry: two implementations may order its points differently. */
function box(geometry) {
  const b = [Infinity, Infinity, -Infinity, -Infinity];
  const visit = c => {
    if (typeof c?.[0] === 'number') {
      b[0] = Math.min(b[0], c[0]); b[1] = Math.min(b[1], c[1]);
      b[2] = Math.max(b[2], c[0]); b[3] = Math.max(b[3], c[1]);
    } else c?.forEach(visit);
  };
  visit(geometry.coordinates ?? geometry.geometries?.map(g => g.coordinates));
  return `box ${b.map(v => v.toFixed(4)).join(' ')}`;
}

/** A value as JSON holds it: an instant is written in milliseconds. */
function plain(v) {
  if (v === null || v === undefined) return null;
  if (v instanceof Date) return v.getTime();
  if (typeof v === 'bigint') return Number(v);
  if (typeof v === 'number') return round(v);
  if (typeof v !== 'object') return v;
  if (v.type === 'Feature') return v.geometry ? box(v.geometry) : null;
  if (v.coordinates || v.geometries) return box(v);
  if (ArrayBuffer.isView(v) || Array.isArray(v)) return Array.from(v, plain);
  return JSON.stringify(v);
}

const order = (a, b) => {
  const [p, q] = [JSON.stringify(a), JSON.stringify(b)];
  return typeof a === 'number' && typeof b === 'number' ? a - b : p < q ? -1 : p > q ? 1 : 0;
};

/** A sum of instants is past what a number adds up exactly, so it is added as integers. */
const total = (held, type) => type === 'time'
  ? Number(held.reduce((a, v) => a + BigInt(Math.round(v)), 0n))
  : round(held.reduce((a, b) => a + b, 0));

/** One column of a large result: enough to tell two of them apart. */
function summary(values, type) {
  const held = values.filter(v => v !== null);
  const nulls = values.length - held.length;
  if (held.length && held.every(v => typeof v === 'number')) {
    const [min, max] = held.reduce(([a, b], v) => [Math.min(a, v), Math.max(b, v)], [Infinity, -Infinity]);
    return { type, nulls, min, max, sum: total(held, type) };
  }
  const counts = new Map();
  for (const v of held) counts.set(String(v), (counts.get(String(v)) ?? 0) + 1);
  const common = [...counts].sort((a, b) => b[1] - a[1] || order(a[0], b[0])).slice(0, 5);
  return { type, nulls, distinct: counts.size, common: Object.fromEntries(common) };
}

/** Columns as the check reads them: whole and in one fixed order, or summarised. */
function table(columns, rows, whole = WHOLE_ROWS) {
  const names = Object.keys(columns).sort();
  const kind = c => (Array.from(c).some(v => v instanceof Date) ? 'time' : 'value');
  const types = Object.fromEntries(names.map(n => [n, kind(columns[n])]));
  const held = Object.fromEntries(names.map(n => [n, Array.from(columns[n], plain)]));
  if (rows > whole) {
    return { rows, summary: Object.fromEntries(names.map(n => [n, summary(held[n], types[n])])) };
  }
  const index = Array.from({ length: rows }, (_, i) => i).sort((a, b) => {
    for (const n of names) {
      const c = order(held[n][a], held[n][b]);
      if (c) return c;
    }
    return 0;
  });
  return { rows, columns: Object.fromEntries(names.map(n =>
    [n, { type: types[n], values: index.map(i => held[n][i]) }])) };
}

// ---------------------------------------------------------------- marks and scales

function channels(mark) {
  const out = {};
  for (const c of mark.channels) {
    if (c.channel === 'orderby') continue;
    out[c.channel] = c.field
      ? { column: c.as, expression: String(c.field) }
      : { value: plain(c.value) };
  }
  return out;
}

const countsRows = mark =>
  mark.aggr[0] === 'density' && !mark.channels.some(c => c.channel === 'weight');

/** A pixel grid's non-empty cells, placed by column and row. */
function gridColumns(mark) {
  const [width] = mark.bins;
  const { numRows, columns } = mark.grids0;
  const value = mark.aggr[0];
  const out = { cell_x: [], cell_y: [], value: [] };
  for (const g of mark.groupby) out[g] = [];
  for (let i = 0; i < numRows; ++i) {
    columns[value][i].forEach((v, cell) => {
      if (!v) return;
      out.cell_x.push(cell % width);
      out.cell_y.push(Math.floor(cell / width));
      out.value.push(v);
      for (const g of mark.groupby) out[g].push(columns[g][i]);
    });
  }
  return out;
}

function encodedMark(mark, whole) {
  const out = { type: mark.type, class: mark.constructor.name.replace(/^_/, ''), channels: channels(mark) };
  if (isGrid(mark)) {
    const columns = gridColumns(mark);
    Object.assign(out, {
      // A dense line keeps no extent of its own: it covers the plot's scales.
      // A cell counts rows unless the mark weighs them or draws an aggregate.
      grid: { counts: countsRows(mark), bins: mark.bins, x: mark.extentX?.map(plain), y: mark.extentY?.map(plain) },
      data: table(columns, columns.value.length, whole)
    });
  } else if (mark.modelFit) {
    // A regression draws from the fit the database returned, one row for each line.
    // Each figure of the fit is a channel, so the check compares it as one.
    const { numRows, columns } = mark.modelFit;
    if (!numRows) throw new Error('a regression returned no fit');
    for (const name of FIT) out.channels[name] = { column: name };
    out.data = table(columns, numRows, whole);
  } else if (mark.data) {
    const { numRows, columns, values } = mark.data;
    out.data = columns
      ? table(columns, numRows, whole)
      : table({ value: values ?? [] }, values?.length ?? 0, whole);
  }
  return out;
}

function scales(plot) {
  const svg = plot.element.querySelector('svg');
  const out = {};
  for (const name of SCALES) {
    let s;
    try { s = svg?.scale?.(name); } catch { continue; }
    if (!s?.domain) continue;
    const time = s.domain.some(v => v instanceof Date);
    out[name] = { type: s.type, time, domain: s.domain.map(plain) };
  }
  const projection = plot.getAttribute('projectionType');
  if (projection) out.projection = { type: String(projection) };
  return out;
}

const plotsIn = root => [...root.querySelectorAll('.plot')].map(el => el.value);
/** A table is an input with an id and no class of its own. */
const inputsIn = root => [...root.querySelectorAll('.input, div[id^="table-"]')].map(el => el.value).filter(Boolean);
const encodedPlots = (root, whole) => plotsIn(root).map(plot => ({
  marks: plot.marks.map(m => encodedMark(m, whole)),
  scales: scales(plot)
}));

// ---------------------------------------------------------------- one action for each interaction

/** The row whose values come first, so the same one is chosen on every run. */
function firstRow(columns, as) {
  const rows = Array.from(columns[as[0]], (_, i) => as.map(n => columns[n][i]))
    .filter(row => row.every(v => v !== null && v !== undefined));
  rows.sort((a, b) => order(a.map(plain), b.map(plain)));
  return rows[0];
}

const middle = scale => {
  const [a, b] = [Math.min(...scale.range), Math.max(...scale.range)];
  return [a + (b - a) / 4, b - (b - a) / 4];
};

/** Perform what a person would with one interactor. Returns what was done, or null when it takes no action. */
function act(it) {
  const kind = it.constructor.name.replace(/^_/, '');
  switch (kind) {
    case 'Interval1D': it.publish(middle(it.scale)); return 'brush';
    case 'Interval2D': {
      const [x, y] = [middle(it.xscale), middle(it.yscale)];
      it.publish([[x[0], y[0]], [x[1], y[1]]]);
      return 'brush';
    }
    case 'PanZoom': {
      const [x, y] = [it.xscale.range, it.yscale.range];
      const k = it.zoom[1] > 1 ? 2 : 1;
      const move = r => (k === 1 ? Math.abs(r[1] - r[0]) / 4 : -(r[0] + r[1]) / 2);
      it.publish({ k, x: move(x), y: move(y),
        invertX: p => (p - move(x)) / k, invertY: p => (p - move(y)) / k });
      return k === 1 ? 'pan' : 'zoom';
    }
    case 'Toggle': case 'Region': case 'Nearest': {
      // A legend's swatch has no rows of its own: its values are the scale's.
      const data = it.mark.data?.columns;
      const row = data ? firstRow(data, it.as) : [it.mark.plot.element.querySelector('svg').scale(it.channelName ?? 'color').domain[0]];
      if (!row) return null;
      const single = kind === 'Nearest';
      it.value = single ? row : [row];
      it.selection.update(isSelection(it.selection) ? it.clause(it.value) : single && row.length === 1 ? row[0] : row);
      return kind === 'Nearest' ? 'point at' : kind === 'Region' ? 'sweep over' : 'click';
    }
    case 'Highlight': return null;
    default: throw new Error(`no action for ${kind}`);
  }
}

function actInput(input) {
  const kind = input.constructor.name.replace(/^_/, '').toLowerCase();
  if (!input.selection) return null;
  switch (kind) {
    case 'menu': {
      const now = input.selectedValue();
      const next = input.data.map(d => d.value).find(v => v !== '' && v !== now);
      input.publish(next);
      return 'choose';
    }
    case 'slider': {
      const [min, max, step] = [input.min, input.max, input.step ?? 1].map(Number);
      input.publish(min + Math.round((max - min) / 2 / step) * step);
      return 'move to';
    }
    case 'search': {
      const option = input.data ? Array.from(input.data)[0]?.value : null;
      input.publish(String(option ?? 'a').slice(0, 3));
      return 'type';
    }
    case 'table': input.selection.update(input.clause([0])); return 'point at';
    default: throw new Error(`no action for the input ${kind}`);
  }
}

// ---------------------------------------------------------------- running one example

class Counting extends NodeConnector {
  running = 0;
  async query(q) {
    this.running += 1;
    try { return await super.query(q); } finally { this.running -= 1; }
  }
}

const tick = ms => new Promise(done => setTimeout(done, ms));

/** Wait until no query runs and no plot waits to draw. */
async function settled(name, connector, root, failures) {
  const until = Date.now() + 20_000;
  for (let quiet = 0; quiet < 5;) {
    if (failures.length) throw new Error(`${name}: ${failures[0]}`);
    if (Date.now() > until) throw new Error(`${name}: still working after 20 seconds`);
    await tick(8);
    quiet = connector.running || plotsIn(root).some(p => p.pendingRender) ? 0 : quiet + 1;
  }
}

/** Every rejection while an example runs is that example's failure. */
let current = [];
process.on('unhandledRejection', e => current.push(e?.message ?? String(e)));
process.on('uncaughtException', e => current.push(e?.message ?? String(e)));

async function capture(name) {
  const failures = current = [];
  // One thread, so that a tie is settled the same way on every run.
  const db = new DuckDB(':memory:', { threads: '1' });
  const connector = new Counting(db);
  await db._init;
  // Mosaic's predicates turn an instant into a wall-clock time in the session's
  // time zone, so the capture fixes the zone.
  await db.exec("SET TimeZone = 'UTC'");
  const say = (...a) => failures.push(a.map(x => x?.message ?? String(x)).join(' '));
  const quiet = () => {};
  const coordinator = new Coordinator(connector, {
    logger: { debug: quiet, info: quiet, log: quiet, warn: quiet, error: say, group: quiet, groupCollapsed: quiet, groupEnd: quiet },
    preagg: { enabled: false }
  });
  const spec = readSpec(name);
  const { element, params } = await astToDOM(parseSpec(spec), { api: createAPIContext({ coordinator }) });
  const root = document.createElement('div');
  root.append(element);
  document.body.replaceChildren(root);
  await settled(name, connector, root, failures);

  const nameOf = sel => [...params].find(([, p]) => p === sel)?.[0] ?? null;
  const out = { example: name, mosaic: '0.36.0', plots: encodedPlots(root, WHOLE_ROWS) };
  out.inputs = inputsIn(root).map(input => {
    const kind = input.constructor.name.replace(/^_/, '').toLowerCase();
    const it = { kind, as: nameOf(input.selection) };
    if (kind === 'menu') it.options = Array.from(input.data, d => plain(d.value));
    if (kind === 'slider') Object.assign(it, { min: input.min, max: input.max, step: input.step });
    if (kind === 'table') it.data = table(input.data[0].columns, input.data[0].numRows);
    return it;
  });

  const done = [];
  const perform = async (where, interactor, source, action) => {
    const before = JSON.stringify(encodedPlots(root, 0));
    const targets = [...new Set([interactor.selection, interactor.xsel, interactor.ysel].filter(Boolean))];
    const did = action();
    if (!did) return;
    await settled(name, connector, root, failures);
    const record = { ...where, action: did, selections: [] };
    for (const target of targets) {
      const it = { name: nameOf(target) };
      if (isSelection(target)) {
        const clause = target.active;
        it.value = plain(clause?.value ?? null);
        it.predicate = clause?.predicate ? String(clause.predicate) : null;
        if (it.predicate && source) {
          const [{ n }] = await db.query(`SELECT count(*)::INTEGER AS n FROM ${source} WHERE ${it.predicate}`);
          it.rows = n;
        }
      } else {
        it.value = plain(target.value);
      }
      record.selections.push(it);
    }
    const [was, now] = [JSON.parse(before), encodedPlots(root, 0)];
    // What the action changed: the rows a mark draws, or a constant it is given.
    record.changed = now.flatMap((plot, p) => plot.marks.flatMap((mark, m) => {
      const old = was[p].marks[m];
      const same = key => JSON.stringify(mark[key]) === JSON.stringify(old[key]);
      const it = {};
      if (!same('data')) Object.assign(it, { grid: mark.grid, data: mark.data });
      if (!same('channels')) {
        it.channels = Object.fromEntries(Object.entries(mark.channels)
          .filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(old.channels[k])));
      }
      return Object.keys(it).length ? [{ plot: p, mark: m, ...it }] : [];
    }));
    done.push(record);
    // Put the example back as it opened, for the next action.
    for (const target of targets) {
      if (isSelection(target)) target.reset();
    }
    await settled(name, connector, root, failures);
  };

  for (const [p, plot] of plotsIn(root).entries()) {
    for (const [i, it] of plot.interactors.entries()) {
      await perform({ plot: p, interactor: i }, it, it.mark.sourceTable(), () => act(it));
    }
    for (const [l, { legend }] of plot.legends.entries()) {
      if (!legend.handler) continue;
      legend.handler.channelName = legend.channel;
      const source = plot.marks.find(m => m.sourceTable())?.sourceTable();
      await perform({ plot: p, legend: l, channel: legend.channel }, legend.handler, source, () => act(legend.handler));
    }
  }
  for (const [i, input] of inputsIn(root).entries()) {
    const leftOut = LEFT_OUT[name]?.[i];
    if (leftOut) {
      done.push({ input: i, left_out: leftOut });
      continue;
    }
    const before = isSelection(input.selection) ? null : input.selection?.value;
    await perform({ input: i }, input, typeof input.from === 'string' ? `"${input.from}"` : null, () => actInput(input));
    if (before != null) {
      input.selection.update(before);
      await settled(name, connector, root, failures);
    }
  }
  out.actions = done;
  db.close();
  return out;
}

/** JSON with one line for each column, scale and channel, so a change reads as a diff. */
function print(value, depth = 0) {
  const pad = '  '.repeat(depth);
  const flat = JSON.stringify(value);
  if (value === null || typeof value !== 'object' || depth >= 7 || flat.length < 100) return flat;
  if (Array.isArray(value) && value.every(v => v === null || typeof v !== 'object')) return flat;
  const [open, close] = Array.isArray(value) ? '[]' : '{}';
  const items = Array.isArray(value)
    ? value.map(v => print(v, depth + 1))
    : Object.entries(value).filter(([, v]) => v !== undefined).map(([k, v]) => `${JSON.stringify(k)}: ${print(v, depth + 1)}`);
  return `${open}\n${items.map(i => `${pad}  ${i}`).join(',\n')}\n${pad}${close}`;
}

// ---------------------------------------------------------------- the command

const args = process.argv.slice(2);
const check = args.includes('--check');
const worker = args.includes('--worker');
const named = args.filter(a => !a.startsWith('--'));
const examples = named.length ? named
  : fs.readdirSync(SPECS).filter(f => f.endsWith('.yaml')).map(f => f.slice(0, -5)).sort();

if (!worker) {
  fs.mkdirSync(OUT, { recursive: true });
  const shares = Array.from({ length: WORKERS }, (_, w) => examples.filter((_, i) => i % WORKERS === w)).filter(s => s.length);
  const codes = await Promise.all(shares.map(share => new Promise(done => {
    spawn(process.execPath, [fileURLToPath(import.meta.url), '--worker', ...(check ? ['--check'] : []), ...share], { stdio: 'inherit', env: { ...process.env, TZ: 'UTC' } })
      .on('exit', code => done(code ?? 1));
  })));
  const stale = named.length ? [] : fs.readdirSync(OUT).filter(f => !examples.includes(f.slice(0, -5)));
  for (const file of stale) console.error(`${file}: no example has this name`);
  process.exit(codes.some(Boolean) || stale.length ? 1 : 0);
}

let failed = 0;
for (const name of examples) {
  try {
    const text = `${print(await capture(name))}\n`;
    const file = path.join(OUT, `${name}.json`);
    if (!check) fs.writeFileSync(file, text);
    else if (!fs.existsSync(file) || fs.readFileSync(file, 'utf8') !== text) throw new Error(`${name}: Mosaic's output differs from the committed file`);
  } catch (e) {
    failed += 1;
    console.error(e.message.startsWith(name) ? e.message : `${name}: ${e.message}`);
  }
}
process.exit(failed ? 1 : 0);
