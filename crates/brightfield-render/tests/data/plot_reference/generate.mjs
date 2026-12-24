// Draws small charts with Observable Plot and writes the geometry it made, as
// the reference Brightfield's own drawing is compared with.
//
// Run it in a folder of its own, so nothing is installed in this repository:
//
//   npm install --ignore-scripts @observablehq/plot@0.6.17 jsdom@31.3.0
//   node generate.mjs <this folder>
//
// `@observablehq/plot` is the release Mosaic's own lockfile names at vgplot
// spec 0.36.0. Output is written in a fixed order, so a run that changes
// nothing leaves the files as they were.
import {createRequire} from 'node:module';
import {writeFileSync} from 'node:fs';
import {join, resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const require = createRequire(join(process.cwd(), 'package.json'));
const load = (name) => import(pathToFileURL(require.resolve(name)).href);
const Plot = await import(
  pathToFileURL(join(process.cwd(), 'node_modules/@observablehq/plot/src/index.js')).href
);
const {JSDOM} = (await load('jsdom')).default ?? (await load('jsdom'));
const document = new JSDOM('').window.document;
const out = resolve(process.argv[2] ?? '.');

// Every chart shares one frame and one pair of linear scales, so a test can
// place its points without inferring anything.
const FRAME = {
  document, width: 300, height: 200, marginLeft: 40, marginRight: 20, marginTop: 20,
  marginBottom: 30, x: {domain: [0, 10], axis: null}, y: {domain: [0, 10], axis: null}
};

function elements(svg) {
  const found = [];
  const walk = (node, inherited) => {
    const attrs = {};
    for (const a of node.attributes) attrs[a.name] = a.value;
    const tag = node.tagName.toLowerCase();
    if (tag === 'style') return;
    const group = tag === 'g' ? {...inherited, ...attrs} : inherited;
    if (tag !== 'g' && tag !== 'svg') {
      const element = {tag, group: inherited, attrs};
      if (tag === 'text') element.text = node.textContent;
      found.push(element);
    }
    if (tag !== 'text') for (const child of node.children) walk(child, group);
  };
  walk(svg, {});
  return found;
}

const draw = (marks, options = {}) => elements(Plot.plot({...FRAME, ...options, marks}));
const POINTS = [[1, 2], [3, 8], [4, 3], [7, 6], [9, 1]];
const files = {};

files.curves = Object.fromEntries(
  ['linear', 'linear-closed', 'step', 'step-before', 'step-after', 'basis', 'basis-open',
    'basis-closed', 'bundle', 'bump-x', 'bump-y', 'cardinal', 'cardinal-open', 'cardinal-closed',
    'catmull-rom', 'catmull-rom-open', 'catmull-rom-closed', 'monotone-x', 'monotone-y', 'natural']
    .flatMap((curve) => [
      [curve, draw([Plot.line(POINTS, {curve})])],
      ...(/^(bundle|cardinal|catmull)/.test(curve)
        ? [[`${curve}:tension=0.3`, draw([Plot.line(POINTS, {curve, tension: 0.3})])]] : [])
    ])
);
files.areas = Object.fromEntries(
  ['linear', 'step', 'basis', 'cardinal', 'catmull-rom', 'monotone-x', 'natural'].map((curve) =>
    [curve, draw([Plot.areaY(POINTS, {x: '0', y1: () => 0.5, y2: '1', curve})])])
);
files.markers = Object.fromEntries(
  ['arrow', 'arrow-reverse', 'dot', 'circle', 'circle-fill', 'circle-stroke', 'tick', 'tick-x', 'tick-y']
    .map((marker) => [marker, draw([Plot.line(POINTS, {marker, stroke: 'red', strokeWidth: 2})])])
);
files.symbols = Object.fromEntries(
  ['asterisk', 'circle', 'cross', 'diamond', 'diamond2', 'hexagon', 'plus', 'square', 'square2',
    'star', 'times', 'triangle', 'triangle2', 'wye']
    .map((symbol) => [symbol, draw([Plot.dot([[5, 5]], {symbol, r: 6})])])
);
const ENDS = {x1: 1, y1: 2, x2: 8, y2: 7};
files.arrows = Object.fromEntries(
  [{}, {bend: true}, {bend: -30}, {headAngle: 30, headLength: 12}, {inset: 6},
    {insetStart: 4, insetEnd: 9, bend: 20}, {bend: 20, sweep: '-x'}, {bend: 20, sweep: '+y'},
    {strokeWidth: 3, bend: true}]
    .map((o) => [JSON.stringify(o), draw([Plot.arrow([0], {...ENDS, ...o})])])
);
files.links = Object.fromEntries(
  [{}, {curve: 'bump-x'}, {curve: 'step'}, {markerEnd: 'arrow'}]
    .map((o) => [JSON.stringify(o), draw([Plot.link([0], {...ENDS, ...o})])])
);
const BANDS = {x: {type: 'band', domain: ['a', 'b', 'c'], axis: null}};
const ROWS = [{k: 'a', v: 2}, {k: 'b', v: 7}, {k: 'c', v: 4}];
const INSETS = [{}, {inset: 3}, {insetTop: 2, insetLeft: 5}, {insetBottom: 4, insetRight: 1}];
files.rects = Object.fromEntries([
  ...INSETS.map((o) => [`barY ${JSON.stringify(o)}`, draw([Plot.barY(ROWS, {x: 'k', y: 'v', ...o})], BANDS)]),
  ...INSETS.map((o) => [`rect ${JSON.stringify(o)}`, draw([Plot.rect([0], {...ENDS, ...o})])]),
  ...INSETS.map((o) => [`frame ${JSON.stringify(o)}`, draw([Plot.frame(o)])]),
  ...['top', 'right', 'bottom', 'left'].map((anchor) => [`frame ${anchor}`, draw([Plot.frame({anchor})])]),
  ['barY rx', draw([Plot.barY(ROWS, {x: 'k', y: 'v', rx: 4})], BANDS)],
  ['tickY', draw([Plot.tickY(ROWS, {x: 'k', y: 'v'})], BANDS)],
  ['tickY insets', draw([Plot.tickY(ROWS, {x: 'k', y: 'v', insetLeft: 3, insetRight: 5})], BANDS)],
  ['tickX no band', draw([Plot.tickX([2, 5], {x: (d) => d})])],
  ['ruleX y1 y2', draw([Plot.ruleX([0], {x: 4, y1: 2, y2: 7, insetTop: 3})])],
  ['cellX', draw([Plot.cellX(ROWS, {x: 'k'})], BANDS)]
]);
const ANCHORS = ['middle', 'top-left', 'top', 'top-right', 'right', 'bottom-right', 'bottom', 'bottom-left', 'left'];
files.anchors = Object.fromEntries([
  ...ANCHORS.map((frameAnchor) => [`dot ${frameAnchor}`, draw([Plot.dot([0], {x: null, y: null, frameAnchor})])]),
  ...ANCHORS.map((frameAnchor) => [`text ${frameAnchor}`, draw([Plot.text(['Label'], {frameAnchor})])]),
  ...['top', 'middle', 'bottom'].map((lineAnchor) =>
    [`text lineAnchor ${lineAnchor}`, draw([Plot.text([[5, 5]], {text: () => 'one\ntwo', lineAnchor})])]),
  ['text rotate', draw([Plot.text([[5, 5]], {text: () => 'one', rotate: -30, dx: 4, dy: 6})])],
  ['textX', draw([Plot.textX([2, 6], {text: (d) => `${d}`})])],
  ['dotX', draw([Plot.dotX([2, 6])])],
  ['dot rotate', draw([Plot.dot([[5, 5]], {symbol: 'triangle', rotate: 45, r: 6})])]
]);

for (const [name, cases] of Object.entries(files)) {
  writeFileSync(join(out, `${name}.json`), `${JSON.stringify(cases, null, 1)}\n`);
  console.log(name, Object.keys(cases).length);
}
