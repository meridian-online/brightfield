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

// What a pair of scales does with the settings a chart writes for them, by the
// names Mosaic gives those settings. A case holds the pixel of each value, the
// value under each pixel, the width and distance of its bands, and the text on
// its axis.
const NUMBERS = [-5, 0, 1, 2.5, 4, 7.3, 9, 50];
const NAMES = ['a', 'b', 'c', 'd', 'e'];
const PIXELS = [10, 60, 133, 210, 295];
const settle = (written, axis, type) => {
  const options = type ? {type} : {};
  for (const [key, value] of Object.entries(written)) {
    if (!key.startsWith(axis)) continue;
    const name = key[1].toLowerCase() + key.slice(2);
    options[name === 'scale' ? 'type' : name] = value;
  }
  return options;
};
const plain = (value) => (value === undefined || Number.isNaN(value) ? null : value);
const scaled = (written, axis, kind) => {
  const other = axis === 'x' ? 'y' : 'x';
  const names = kind !== 'number';
  const plot = Plot.plot({
    document, width: 300, height: 200, marginLeft: 40, marginRight: 20, marginTop: 20, marginBottom: 30,
    padding: written.padding, align: written.align,
    [axis]: {...(names ? {domain: NAMES} : {}), ...settle(written, axis, names ? kind : undefined)},
    [other]: {domain: [0, 10], axis: null}
  });
  const scale = plot.scale(axis);
  const values = names ? NAMES : NUMBERS;
  return {
    kind, axis, written,
    positions: values.map((v) => [v, plain(scale.apply(names || !scale.percent ? v : v * 100))]),
    values: names ? [] : PIXELS.map((p) => [p, plain(scale.invert(p) / (scale.percent ? 100 : 1))]),
    bandwidth: plain(scale.bandwidth), step: plain(scale.step),
    ticks: elements(plot).filter((e) => e.tag === 'text' && e.text).map((e) => e.text)
  };
};
const D = {xDomain: [0, 10]};
const CASES = [
  ...[
    {...D, xRange: [60, 220]}, {...D, xRange: [220, 60]}, {...D, xRange: [60, 220], xReverse: true},
    {xDomain: [2, 8], xClamp: true}, {xDomain: [2, 8], xClamp: true, xReverse: true},
    {xDomain: [0, 7], xRound: true}, {xDomain: [0, 500], xPercent: true, xTicks: 5},
    {...D, xScale: 'pow', xExponent: 2, xTicks: 5}, {xDomain: [-4, 9], xScale: 'pow', xExponent: 0.5},
    {...D, xScale: 'pow'}, {xDomain: [0, 9], xScale: 'sqrt'}, {xDomain: [0, 9], xScale: 'sqrt', xExponent: 3},
    {xDomain: [0, 9], xScale: 'sqrt', xClamp: true, xRound: true, xRange: [250, 50]},
    {xDomain: [-100, 100], xScale: 'symlog', xConstant: 10},
    {xDomain: [-100, 100], xScale: 'symlog', xConstant: 10, xPercent: true},
    {xDomain: [1, 64], xScale: 'log', xBase: 2, xTicks: 5}, {xDomain: [1, 81], xScale: 'log', xBase: 3, xClamp: true},
    {xDomain: [2, 32], xScale: 'log'}, {xDomain: [2, 32], xScale: 'log', xClamp: true, xReverse: true}
  ].map((written) => ['x', 'number', written]),
  ...[
    {yDomain: [0, 10], yRange: [150, 40]}, {yDomain: [2, 8], yClamp: true}, {yDomain: [0, 7], yRound: true},
    {yDomain: [0, 10], yScale: 'pow', yExponent: 3}, {yDomain: [0, 1000], yPercent: true, yTicks: 5}
  ].map((written) => ['y', 'number', written]),
  ...[
    {xPadding: 0.3, xRound: false}, {xPaddingInner: 0.5, xRound: false}, {xPaddingOuter: 1, xRound: false},
    {xPaddingOuter: 1, xAlign: 0, xRound: true}, {xPadding: 0.2, xAlign: 1, xRound: true},
    {xPadding: 0.2, xAlign: 1, xRound: true, xReverse: true}, {padding: 0.4, align: 0, xRound: true},
    {padding: 0.6, xPadding: 0.2, xRound: false}, {xPadding: 0.2, xRange: [60, 207], xRound: false},
    {xPadding: 0.2, xAlign: 0, xRange: [207, 60], xRound: true}
  ].map((written) => ['x', 'band', written]),
  ...[{xPadding: 1, xRound: false}, {xAlign: 0, xRound: true}, {align: 1, xRound: true}]
    .map((written) => ['x', 'point', written]),
  ...[{yPadding: 0.4, yRound: false}, {yPadding: 0.4, yAlign: 0, yRound: true}]
    .map((written) => ['y', 'band', written])
];
files.scales = Object.fromEntries(
  CASES.map(([axis, kind, written]) => [`${kind} ${JSON.stringify(written)}`, scaled(written, axis, kind)])
);

for (const [name, cases] of Object.entries(files)) {
  writeFileSync(join(out, `${name}.json`), `${JSON.stringify(cases, null, 1)}\n`);
  console.log(name, Object.keys(cases).length);
}
