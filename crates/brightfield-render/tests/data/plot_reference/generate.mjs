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

// Where an axis stands and what it draws, by the names Mosaic gives its
// settings: the ends of its line and tick marks, and each text with the point
// it hangs from, the side of it that is there and its turn. Every case writes
// its tick size, which Brightfield starts from one pixel shorter.
const LINE_ANCHORS = {'0.71em': 'top', '0.32em': 'middle'};
const moved = (transform) => {
  const [, x, y] = /translate\(([^,]+),([^)]+)\)/.exec(transform ?? '') ?? [0, 0, 0];
  return [Number(x), Number(y)];
};
const placed = ({group, attrs, text}) => {
  const [a, b] = [moved(group.transform), moved(attrs.transform)];
  return {
    text, x: a[0] + b[0], y: a[1] + b[1],
    rotate: Number(/rotate\(([^)]+)\)/.exec(attrs.transform)?.[1] ?? 0),
    anchor: group['text-anchor'] ?? 'middle', line: LINE_ANCHORS[attrs.y] ?? 'bottom'
  };
};
const stood = (written) => {
  const options = {x: {domain: [0, 10], axis: null}, y: {domain: [0, 10], axis: null}};
  for (const [key, value] of Object.entries(written)) {
    const name = key.slice(1);
    options[key[0]][name[0].toLowerCase() + name.slice(1)] = value;
  }
  const drawn = elements(Plot.plot({...FRAME, ...options}));
  const of = (label) => drawn.filter((e) => e.group['aria-label']?.endsWith(label));
  return {
    written,
    line: drawn.filter((e) => e.tag === 'line').map(({attrs: a}) => [a.x1, a.y1, a.x2, a.y2].map(Number)),
    ticks: of('axis tick').map(({attrs}) => {
      const [x, y] = moved(attrs.transform);
      const [dx, dy] = /L(.+)$/.exec(attrs.d)[1].split(',').map(Number);
      return [x, y, x + dx, y + dy];
    }),
    labels: of('axis tick label').map(placed),
    title: of('axis label').map(placed)[0]
  };
};
const X = {xAxis: 'bottom', xTicks: 2, xTickSize: 6, xLabel: 'Speed'};
const Y = {yAxis: 'left', yTicks: 2, yTickSize: 6, yLabel: 'Height'};
files.axes = Object.fromEntries([
  {...X}, {...X, xLine: true}, {...X, xAxis: 'top', xLine: true}, {...X, xAxis: 'both'}, {...X, xTickSize: 0},
  {...X, xTickSize: 14}, {...X, xTickSize: -6}, {...X, xTickPadding: 10}, {...X, xTickRotate: 45},
  {...X, xTickRotate: -45}, {...X, xTickRotate: 5}, {...X, xAxis: 'top', xTickRotate: 30},
  {...X, xAxis: 'top', xTickRotate: -90}, {...X, xTickRotate: 60, xTickPadding: 2},
  {...X, xLabelAnchor: 'left'}, {...X, xLabelAnchor: 'center', xLabelOffset: 24},
  {...X, xAxis: 'top', xLabelAnchor: 'left', xLabelOffset: 12}, {...X, xLabelArrow: 'none'},
  {...X, xLabelArrow: 'up'}, {...X, xLabelArrow: 'left'}, {...X, xReverse: true},
  {...X, xLabel: 'Speed \u2192'}, {...X, xLabelAnchor: 'left', xLabelArrow: 'down'},
  {...Y}, {...Y, yLine: true}, {...Y, yAxis: 'right', yLine: true}, {...Y, yAxis: 'both'}, {...Y, yTickSize: 0},
  {...Y, yTickSize: 12, yTickPadding: 1}, {...Y, yTickRotate: 45}, {...Y, yTickRotate: 90},
  {...Y, yAxis: 'right', yTickRotate: -90}, {...Y, yLabelAnchor: 'center'},
  {...Y, yAxis: 'right', yLabelAnchor: 'center'}, {...Y, yLabelAnchor: 'bottom', yLabelOffset: 20},
  {...Y, yAxis: 'right', yLabelAnchor: 'top', yLabelOffset: 8}, {...Y, yLabelAnchor: 'center', yReverse: true},
  {...Y, yReverse: true}, {...Y, yAxis: 'right', yLabelAnchor: 'bottom'},
  {...Y, yLabelArrow: false}, {...Y, yLabelArrow: 'right'}
].map((written) => {
  // Mosaic's names are the plot's; Plot itself takes a reversal and an anchor
  // under the same names, and starts a label at the end this case writes.
  const anchored = {[written.xAxis ? 'xLabelAnchor' : 'yLabelAnchor']: written.xAxis ? 'right' : 'top', ...written};
  return [JSON.stringify(anchored), stood(anchored)];
}));

// How tall Plot makes a chart that writes a ratio and no height.
const shaped = (written) => {
  const {width = 300, aspectRatio, inset = 0, ...axes} = written;
  const options = {x: {axis: null}, y: {axis: null}};
  for (const [key, value] of Object.entries(axes)) options[key[0]][key.slice(1).toLowerCase()] = value;
  const plot = Plot.plot({
    document, width, aspectRatio, inset, marginLeft: 40, marginRight: 20, marginTop: 20, marginBottom: 30, ...options
  });
  return {written, height: Number(plot.getAttribute('height'))};
};
const SPAN = {xDomain: [0, 10], yDomain: [0, 5]};
files.aspects = Object.fromEntries([
  {...SPAN, aspectRatio: 1}, {...SPAN, aspectRatio: 2}, {...SPAN, aspectRatio: 0.5}, {...SPAN, aspectRatio: true},
  {...SPAN, aspectRatio: 1, inset: 10}, {xDomain: [10, 0], yDomain: [-5, 5], aspectRatio: 1},
  {xDomain: [1, 100], xType: 'log', yDomain: [1, 10], yType: 'log', aspectRatio: 1},
  {xDomain: [0, 9], xType: 'sqrt', yDomain: [0, 4], yType: 'sqrt', aspectRatio: 1},
  {xDomain: ['a', 'b', 'c', 'd'], xType: 'band', yDomain: ['p', 'q'], yType: 'band', aspectRatio: 1}
].map((written) => [JSON.stringify(written), shaped(written)]));

// Small charts: where each panel stands, in the order it is drawn, and how far
// out the names hang. Plot rounds a scale of panels unless it is told not to, so
// a case that does not ask for it says so.
const facetCase = (written) => {
  const split = Object.keys(written).some((key) => key.startsWith('fy')) ? 'fy' : 'fx';
  const own = {round: false};
  for (const [key, value] of Object.entries(written)) {
    if (key.startsWith(split)) own[key[2].toLowerCase() + key.slice(3)] = value;
  }
  const rows = ['a', 'b', 'c'].map((k, i) => ({k, x: i, y: i}));
  const svg = Plot.plot({
    ...FRAME, padding: written.padding, [split]: own,
    marks: [Plot.frame(), Plot.dot(rows, {x: 'x', y: 'y', [split]: 'k'})]
  });
  const scale = svg.scale(split);
  const label = svg.querySelector(`g[aria-label="${split}-axis tick label"] text`);
  let [x, y] = [0, 0];
  for (let at = label; at !== svg; at = at.parentNode) {
    const found = /translate\(([-\d.]+),?\s*([-\d.]+)?\)/.exec(at.getAttribute('transform') ?? '');
    if (found) [x, y] = [x + Number(found[1]), y + Number(found[2] ?? 0)];
  }
  // The names stand below or at the left where no axis of x or y is drawn.
  const side = own.axis ?? (split === 'fx' ? 'bottom' : 'left');
  const out = {top: 20 - y, bottom: y - 170, right: x - 280, left: 40 - x}[side];
  return {[split]: {
    panels: scale.domain.map((k) => [k, scale.apply(k), scale.bandwidth]), nameOffset: out
  }};
};
files.facets = Object.fromEntries([
  {}, {fxPadding: 0.3}, {fxPaddingInner: 0.4, fxPaddingOuter: 0.2}, {fxPaddingOuter: 0.5, fxAlign: 0},
  {fxPadding: 0.2, fxRound: true}, {fxPadding: 0.2, fxRange: [60, 207]},
  {fxPadding: 0.2, fxRange: [207, 60]}, {fxPadding: 0.2, fxInset: 10},
  {fxPadding: 0.2, fxInset: 10, fxInsetRight: 25}, {fxPadding: 0.2, fxReverse: true},
  {fxPadding: 0.2, fxReverse: true, fxRange: [207, 60]}, {fxPadding: 0.2, fxDomain: ['c', 'a']},
  {fxPadding: 0.2, fxDomain: ['b', 'z', 'a'], fxReverse: true}, {padding: 0.3}, {padding: 0.3, fxPadding: 0.1},
  {fyPadding: 0.3}, {fyPaddingInner: 0.2, fyPaddingOuter: 0.4, fyAlign: 1},
  {fyPadding: 0.2, fyInsetTop: 12, fyInsetBottom: 5}, {fyPadding: 0.2, fyReverse: true},
  {fyPadding: 0.2, fyRange: [30, 150]}, {fxPadding: 0.1, fxTickSize: 6}, {fxPadding: 0.1, fxTickPadding: 4},
  {fxPadding: 0.1, fxTickRotate: -45}, {fxPadding: 0.1, fxTickRotate: 90, fxTickSize: 6},
  {fyPadding: 0.1, fyTickSize: 8}, {fyPadding: 0.1, fyTickRotate: 90},
  {fxPadding: 0.1, fxTickSize: 6, fxTickPadding: 2, fxAxis: 'top'},
  {fyPadding: 0.1, fyTickPadding: 12, fyAxis: 'right'},
  {fxPadding: 0.2, fxInsetLeft: 17}, {fxPadding: 0.2, fxInsetLeft: -30}, {fyPadding: 0.2, fyInset: 8},
  {fyPadding: 0.2, fyInset: 8, fyInsetBottom: 20}, {fyPadding: 0.2, fyRound: true},
  {fyPadding: 0.2, fyDomain: ['c', 'a']}, {fyPaddingOuter: 0.3, fyAlign: 0}
].map((written) => [JSON.stringify(written), facetCase(written)]));

// Which of three panels by two, with rows in four, a frame, an x axis and a dot
// split as the rows are, are
// drawn in for each facetAnchor. A panel is its column, then its row.
const anchorCase = (facetAnchor) => {
  const rows = [['a', 'p'], ['b', 'p'], ['b', 'q'], ['c', 'q']].map(([i, j], x) => ({i, j, x, y: x}));
  const marks = {
    frame: Plot.frame({facetAnchor, ariaLabel: 'probe'}),
    axisX: Plot.axisX({facetAnchor, tickSize: 0, label: null, ariaLabel: 'probe'}),
    dot: Plot.dot(rows, {x: 'x', y: 'y', fx: 'i', fy: 'j', facetAnchor, stroke: 'red'})
  };
  return Object.fromEntries(Object.entries(marks).map(([name, mark]) => {
    const svg = Plot.plot({
      ...FRAME, axis: null, marks: [Plot.dot(rows, {x: 'x', y: 'y', fx: 'i', fy: 'j'}), mark]
    });
    const [fx, fy] = [svg.scale('fx'), svg.scale('fy')];
    const places = [...svg.querySelectorAll('[aria-label^="probe"], [stroke="red"]')]
      .flatMap((g) => [g, ...g.querySelectorAll('[transform]')])
      .map((at) => /^translate\(([-\d.]+),([-\d.]+)\)$/.exec(at.getAttribute('transform') ?? ''))
      .filter(Boolean).map((found) => [Number(found[1]), Number(found[2])]);
    const panels = [];
    for (const [row, j] of fy.domain.entries()) {
      for (const [column, i] of fx.domain.entries()) {
        const at = [fx.apply(i) - FRAME.marginLeft, fy.apply(j) - FRAME.marginTop];
        // A dot is drawn half a pixel off its place.
        if (places.some(([x, y]) => Math.abs(x - at[0]) < 0.6 && Math.abs(y - at[1]) < 0.6)) {
          panels.push([column, row]);
        }
      }
    }
    return [name, panels];
  }));
};
files.facet_anchors = Object.fromEntries([
  null, 'top', 'right', 'bottom', 'left', 'top-left', 'top-right', 'bottom-left', 'bottom-right',
  'top-empty', 'right-empty', 'bottom-empty', 'left-empty', 'empty'
].map((written) => [JSON.stringify(written), anchorCase(written)]));

// What a colour, opacity or radius scale makes of a number, by the names Mosaic
// gives its settings. Every colour case writes its range, since the schemes are
// each program's own, and every colour and opacity case says whether it clamps,
// since Brightfield holds a value at the ends unless it is told not to.
const MEASURES = [2.5, 4, 7.3, 9, 31];
const PROBES = [-20, -3, 0, 1, 2.5, 4, 7.3, 9, 31, 64];
const ramped = (written) => {
  const key = ['color', 'opacity', 'r'].find((name) => Object.keys(written)[0].startsWith(name));
  const options = {};
  for (const [name, value] of Object.entries(written)) {
    const ending = name[key.length].toLowerCase() + name.slice(key.length + 1);
    options[ending === 'scale' ? 'type' : ending] = value;
  }
  const channel = key === 'color' ? 'fill' : key;
  const plot = Plot.plot({
    ...FRAME, [key]: options, marks: [Plot.dot(MEASURES, {x: () => 5, y: () => 5, [channel]: (d) => d})]
  });
  const scale = plot.scale(key);
  const shown = scale.percent ? 100 : 1;
  const read = (v) => {
    // A value with no logarithm has no place on a log scale.
    if (/(^|-)log$/.test(scale.type) && v <= 0) return null;
    const out = scale.apply(v * shown);
    if (key !== 'color') return plain(out);
    const channels = /^rgba?\(([^)]+)\)$/.exec(out ?? '');
    return channels && channels[1].split(',').slice(0, 3).map(Number);
  };
  return {written, values: PROBES.map((v) => [v, read(v)])};
};
const GREYS = ['#000000', '#ffffff'];
const WARM = ['#1d3557', '#f1a208', '#d62828'];
const HELD = {colorRange: GREYS, colorClamp: true};
// Plot reads three colours and no domain as names, unless the scale is named.
const LOOSE = {colorScale: 'linear', colorRange: WARM, colorClamp: false};
const DIVERGING = {colorRange: WARM, colorClamp: true, colorPivot: 7.3};
const CLEAR = {opacityClamp: true};
files.ramps = Object.fromEntries([
  {...HELD}, {...LOOSE}, {...LOOSE, colorReverse: true}, {...LOOSE, colorDomain: [1, 9]},
  {...HELD, colorZero: true}, {...HELD, colorNice: true}, {...HELD, colorNice: 3}, {...HELD, colorZero: true, colorNice: true},
  {...HELD, colorDomain: [-31, -4], colorZero: true}, {...HELD, colorDomain: [-9, 31], colorZero: true},
  {...HELD, colorScale: 'pow', colorExponent: 2}, {...HELD, colorScale: 'pow'}, {...HELD, colorScale: 'sqrt'},
  {...HELD, colorScale: 'sqrt', colorExponent: 3}, {...HELD, colorScale: 'symlog'},
  {...HELD, colorScale: 'symlog', colorConstant: 10}, {...HELD, colorScale: 'symlog', colorConstant: 10, colorPercent: true},
  {...HELD, colorScale: 'log'}, {...HELD, colorScale: 'log', colorNice: true},
  {...HELD, colorScale: 'log', colorNice: true, colorBase: 2}, {...LOOSE, colorScale: 'log', colorDomain: [2, 16]},
  {...LOOSE, colorScale: 'symlog', colorReverse: true, colorNice: true},
  {...HELD, colorDomain: [100, 900], colorPercent: true}, {...HELD, colorPercent: true, colorNice: true},
  ...['rgb', 'hsl', 'hcl', 'lab'].flatMap((colorInterpolate) => [
    {...LOOSE, colorClamp: true, colorInterpolate}, {...HELD, colorRange: ['#ffffff', '#1d3557'], colorInterpolate},
    {...LOOSE, colorDomain: [2, 16], colorInterpolate}
  ]),
  {...DIVERGING, colorScale: 'diverging'}, {...DIVERGING, colorScale: 'diverging', colorSymmetric: false},
  {...DIVERGING, colorScale: 'diverging', colorNice: true}, {...DIVERGING, colorScale: 'diverging', colorSymmetric: false, colorNice: true},
  {...DIVERGING, colorScale: 'diverging', colorReverse: true, colorSymmetric: false},
  {...DIVERGING, colorScale: 'diverging', colorPivot: 730, colorPercent: true, colorSymmetric: false},
  {...DIVERGING, colorScale: 'diverging-log'}, {...DIVERGING, colorScale: 'diverging-log', colorSymmetric: false},
  {...DIVERGING, colorScale: 'diverging-log', colorNice: true, colorBase: 2},
  {...DIVERGING, colorScale: 'diverging-sqrt'}, {...DIVERGING, colorScale: 'diverging-pow', colorExponent: 2},
  {...DIVERGING, colorScale: 'diverging-symlog', colorConstant: 5},
  {...DIVERGING, colorScale: 'diverging', colorInterpolate: 'lab'},
  {...DIVERGING, colorScale: 'diverging', colorClamp: false, colorSymmetric: false},
  {...CLEAR}, {opacityClamp: false, opacityRange: [0.2, 0.8]}, {opacityClamp: false, opacityRange: [0.2, 0.8], opacityDomain: [4, 9]},
  {...CLEAR, opacityReverse: true}, {...CLEAR, opacityNice: true}, {...CLEAR, opacityDomain: [4, 31], opacityZero: true},
  {...CLEAR, opacityScale: 'pow', opacityExponent: 2}, {...CLEAR, opacityScale: 'sqrt'},
  {...CLEAR, opacityScale: 'symlog', opacityConstant: 4}, {...CLEAR, opacityScale: 'log', opacityNice: true},
  {...CLEAR, opacityScale: 'log', opacityNice: true, opacityBase: 2}, {...CLEAR, opacityPercent: true, opacityDomain: [200, 900]},
  {...CLEAR, opacityPercent: true, opacityNice: true}, {...CLEAR, opacityRange: [0.1, 0.9], opacityReverse: true, opacityNice: true},
  {rClamp: false}, {rDomain: [1, 9], rClamp: true}, {rDomain: [1, 9], rRange: [2, 12], rClamp: true}, {rNice: true}, {rNice: 2},
  {rDomain: [4, 31], rZero: true}, {rDomain: [4, 31], rZero: true, rRange: [0, 20]},
  {rScale: 'linear'}, {rScale: 'pow', rExponent: 2}, {rScale: 'pow'}, {rScale: 'log'}, {rScale: 'log', rRange: [1, 10]},
  {rScale: 'log', rRange: [1, 10], rNice: true}, {rScale: 'log', rRange: [1, 10], rNice: true, rBase: 2},
  {rScale: 'symlog', rConstant: 5}, {rPercent: true, rDomain: [0, 900]}, {rPercent: true, rScale: 'symlog', rConstant: 50},
  {rScale: 'sqrt', rExponent: 3}
].map((written) => [JSON.stringify(written), ramped(written)]));

// Where a map puts five places, by the room the plot keeps round the globe.
const PLACES = [[0, 0], [-120, 50], [150, -35], [20, 65], [-60, -20]];
const MAP = {
  document, width: 300, height: 200, marginLeft: 40, marginRight: 20, marginTop: 20, marginBottom: 30
};
files.map_insets = Object.fromEntries(
  ['equirectangular', 'mercator', 'equal-earth'].flatMap((type) => [
    {projectionInset: 0}, {projectionInset: 12}, {projectionInset: 5, projectionInsetLeft: 60},
    {inset: 30, projectionInset: 5}, {inset: 0, projectionInsetRight: 90},
    {inset: 0, projectionInsetTop: 70}, {inset: 0, projectionInsetBottom: 70}
  ].map((written) => {
    const projection = {type};
    for (const [key, value] of Object.entries(written)) {
      if (key.startsWith('projection')) projection[key[10].toLowerCase() + key.slice(11)] = value;
    }
    const svg = Plot.plot({
      ...MAP, ...(written.inset === undefined ? {} : {inset: written.inset}), projection,
      marks: [Plot.dot(PLACES, {r: 1})]
    });
    const places = [...svg.querySelectorAll('circle')].map((c) => [+c.getAttribute('cx'), +c.getAttribute('cy')]);
    return [`${type} ${JSON.stringify(written)}`, {type, written, places}];
  }))
);

// What a map is fitted to, and the parallels a conic one is cut at. The places
// are drawn past the frame as well (`clip: null`), so each has a position.
//
// Plot thins each edge's curve to what shows at the size it first draws the map,
// so the box it fits can miss a bulge. It is given each edge's places close
// together here, and the file each corner, so both fit the curve itself.
const {geoDistance, geoInterpolate} = await load('d3-geo');
const along = (ring) => ring.flatMap((from, i) => {
  if (i === 0) return [from];
  const steps = Math.ceil(geoDistance(ring[i - 1], from) / (Math.PI / 720));
  const at = geoInterpolate(ring[i - 1], from);
  return Array.from({length: steps}, (_, k) => (k + 1 === steps ? from : at((k + 1) / steps)));
});
const followed = (shape) => shape.geometry ? {...shape, geometry: followed(shape.geometry)}
  : shape.type === 'LineString' ? {...shape, coordinates: along(shape.coordinates)}
  : shape.type === 'Polygon' ? {...shape, coordinates: shape.coordinates.map(along)}
  : shape;
const MAP_PLACES = [[0, 0], [20, 30], [-35, 10], [40, -25]];
const AREAS = {
  places: {type: 'MultiPoint', coordinates: [[-30, -20], [45, 35], [10, 50]]},
  line: {type: 'Feature', properties: {}, geometry: {type: 'LineString', coordinates: [[-40, -10], [0, 0], [25, 40]]}},
  triangle: {type: 'Polygon', coordinates: [[[-20, 0], [0, 40], [20, 0], [-20, 0]]]},
  across: {type: 'Polygon', coordinates: [[[170, -10], [170, 30], [-170, 30], [-170, -10], [170, -10]]]},
  rest: {type: 'Polygon', coordinates: [[[-20, 0], [20, 0], [0, 40], [-20, 0]]]},
  // One side passes through the place opposite the centre of a round map.
  opposite: {type: 'Polygon', coordinates: [[[90, -45], [90, 45], [180, 45], [180, -45], [90, -45]]]},
  sphere: {type: 'Sphere'}
};
const mapCase = (type, projectionParallels, area) => {
  const written = {
    ...(projectionParallels && {projectionParallels}), ...(area && {projectionDomain: AREAS[area]})
  };
  const svg = Plot.plot({
    ...MAP,
    projection: {
      type, clip: null, ...(projectionParallels && {parallels: projectionParallels}), ...(area && {domain: followed(AREAS[area])})
    },
    marks: [Plot.dot(MAP_PLACES, {r: 1})]
  });
  const places = [...svg.querySelectorAll('circle')].map((c) => [+c.getAttribute('cx'), +c.getAttribute('cy')]);
  return [`${type} ${projectionParallels ?? 'own'} ${area ?? 'globe'}`, {type, written, places}];
};
files.map_shapes = Object.fromEntries([
  // No conformal case shows the globe: Plot fits the outline out to the pole
  // opposite the cone, which stands so far off that every place lands on one
  // point. Brightfield keeps the frame of a conformal map with no parallels.
  ...['albers', 'conic-equal-area', 'conic-equidistant', 'conic-conformal'].flatMap((type) =>
    // Plot draws nothing from a conformal cone as flat as the last pair makes it.
    [[20, 50], [10, 40], [-35, -10], [45, 45], ...(type === 'conic-conformal' ? [] : [[-30, 30]])].flatMap((pair) => [
      ...(type === 'conic-conformal' ? [] : [mapCase(type, pair)]), mapCase(type, pair, 'places'), mapCase(type, pair, 'triangle')
    ])
  ),
  ...['equirectangular', 'mercator', 'transverse-mercator', 'equal-earth', 'orthographic', 'stereographic', 'gnomonic',
    'azimuthal-equal-area', 'azimuthal-equidistant', 'conic-equal-area', 'albers'
  ].flatMap((type) => ['places', 'line', 'triangle', 'rest', 'sphere'].map((area) => mapCase(type, null, area))),
  ...['equirectangular', 'mercator', 'equal-earth'].map((type) => mapCase(type, null, 'across')),
  ...['equirectangular', 'azimuthal-equal-area', 'azimuthal-equidistant'].map((type) => mapCase(type, null, 'opposite'))
]);

// Where the ticks of an axis in percent stand and what they read, over rows of
// 0 to 1: a list or an interval is in percent, and a tick that data places is the
// data's own number. `by` is who asks for them, and `grid` the lines a grid mark
// with the same options draws.
const percentCase = (by, options, scale = {}) => {
  const placed = by === 'data' ? [options.data] : [];
  const {data, ...rest} = options;
  const plot = Plot.plot({
    ...FRAME, marks: by === 'plot' ? [] : [Plot.axisX(...placed, rest), Plot.gridX(...placed, rest)],
    x: {domain: [0, 100], percent: true, ...(by === 'plot' ? options : {axis: null}), ...scale}
  });
  const drawn = elements(plot);
  return {
    by, options, scale,
    ticks: drawn.filter((e) => e.group['aria-label'] === 'x-axis tick label')
      .map((e) => [e.text, moved(e.attrs.transform)[0]]),
    grid: drawn.filter((e) => e.group['aria-label'] === 'x-grid').map((e) => Number(e.attrs.x1))
  };
};
const SHARES = [0, 0.25, 0.5, 1];
files.percent_ticks = Object.fromEntries([
  ['plot', {ticks: [0, 50, 100]}], ['plot', {ticks: [0, 50, 100], tickFormat: '.1f'}],
  ['plot', {ticks: [10, 50]}, {type: 'symlog'}], ['plot', {ticks: [10, 50, 90]}, {type: 'sqrt'}],
  ['mark', {ticks: [0, 50, 100]}], ['mark', {ticks: [20, 40], tickFormat: '.1f'}],
  ['mark', {interval: 25}], ['mark', {interval: 20}, {domain: [10, 90]}], ['mark', {interval: 25}, {type: 'sqrt'}],
  ['data', {data: SHARES}], ['data', {data: SHARES, tickFormat: '.2f'}], ['data', {data: SHARES}, {type: 'sqrt'}]
].map((written) => [JSON.stringify(written), percentCase(...written)]));

for (const [name, cases] of Object.entries(files)) {
  writeFileSync(join(out, `${name}.json`), `${JSON.stringify(cases, null, 1)}\n`);
  console.log(name, Object.keys(cases).length);
}
