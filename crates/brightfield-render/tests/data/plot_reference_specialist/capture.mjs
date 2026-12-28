// Writes reference.json: the shapes Observable Plot draws for Brightfield's
// specialist marks, over fixed inputs.
//
//   npm install --ignore-scripts @observablehq/plot@0.6.17 jsdom@31
//   node capture.mjs > reference.json
import * as Plot from "@observablehq/plot";
import { JSDOM } from "jsdom";

const document = new JSDOM("").window.document;
const W = 200, H = 160, margin = 10;
const base = { document, width: W, height: H, margin, axis: null };
const pixel = { ...base, x: { type: "identity" }, y: { type: "identity" } };

// A fixed scatter, from a small linear congruential generator.
let s = 7;
const next = () => (s = (s * 1103515245 + 12345) % 2147483648) / 2147483648;
const scatter = Array.from({ length: 24 }, (_, i) => ({
  x: Math.round(1500 + next() * 17000) / 100,
  y: Math.round(1500 + next() * 13000) / 100,
  g: i % 3 ? "a" : "b",
  l: Math.round(next() * 900) / 100,
  r: Math.round(next() * 360),
}));

const paths = (svg) =>
  [...svg.querySelectorAll("path")].map((p) => ({
    d: p.getAttribute("d"),
    transform: p.getAttribute("transform"),
  }));
const draw = (mark, opts = pixel) => paths(Plot.plot({ ...opts, marks: [mark] }));
const xy = { x: "x", y: "y" };
const cases = {};
const sets = {
  scatter,
  collinear: [10, 40, 90, 150].map((v) => ({ x: v, y: v, g: "a" })),
  coincident: [[20, 20], [20, 20], [120, 40], [70, 120]].map(([x, y]) => ({ x, y, g: "a" })),
  pair: [{ x: 40, y: 50, g: "a" }, { x: 140, y: 90, g: "a" }],
  single: [{ x: 60, y: 70, g: "a" }],
};
for (const mark of ["voronoi", "voronoiMesh", "delaunayMesh", "delaunayLink", "hull"])
  for (const [name, data] of Object.entries(sets)) {
    cases[`${mark}/${name}`] = draw(Plot[mark](data, xy));
    if (name === "scatter") cases[`${mark}/${name}/z`] = draw(Plot[mark](data, { ...xy, z: "g" }));
  }
for (const shape of ["arrow", "spike"])
  for (const anchor of ["start", "middle", "end"])
    cases[`vector/${shape}/${anchor}`] = draw(
      Plot.vector(scatter, { ...xy, shape, anchor, r: 5, length: 20, rotate: "r" }));
cases["vector/length"] = draw(Plot.vector(scatter, { ...xy, length: "l" }));
cases["spike/length"] = draw(Plot.spike(scatter, { ...xy, length: "l" }));
cases["hexagon"] = draw(Plot.hexagon(scatter, { ...xy, r: 6 }));

const waffle = (type, values, options) => {
  const band = type === "waffleY" ? "x" : "y", value = type === "waffleY" ? "y" : "x";
  const data = values.map((v, i) => ({ k: "abc"[i % 3], v, s: i }));
  const svg = Plot.plot({ ...base, [value]: { domain: [0, 120] }, [band]: { type: "band" },
    marks: [Plot[type](data, { [band]: "k", [value]: "v", ...options })] });
  const rect = svg.querySelector("pattern rect"), pattern = svg.querySelector("pattern");
  const num = (e, a) => +e.getAttribute(a);
  return { cell: [num(pattern, "width"), num(pattern, "height")],
    rect: ["x", "y", "width", "height"].map((a) => num(rect, a)),
    paths: [...svg.querySelectorAll("g > path")].map((p) => ({
      d: p.getAttribute("d"), transform: p.getAttribute("transform") })) };
};
const values = [37, 80.4, 12.75];
for (const type of ["waffleY", "waffleX"]) {
  cases[`${type}/plain`] = waffle(type, values, {});
  cases[`${type}/unit`] = waffle(type, values, { unit: 5, gap: 2 });
  cases[`${type}/round`] = waffle(type, values, { round: true });
  cases[`${type}/multiple`] = waffle(type, values, { multiple: 4 });
  cases[`${type}/stacked`] = waffle(type, [20.5, 31, 9, 14.25, 22, 40], { fill: "s" });
}

// The globe in each projection, over a plot 400 by 300: the box its outline
// fills, and how long its graticule is altogether. A line drawn twice in one
// path looks as it does drawn once, so it is counted once.
const globes = {};
for (const projection of ["equirectangular", "mercator", "transverse-mercator", "orthographic",
  "stereographic", "gnomonic", "azimuthal-equal-area", "azimuthal-equidistant", "equal-earth",
  "conic-equal-area", "conic-conformal", "conic-equidistant", "albers"]) {
  const lines = (mark) => paths(Plot.plot({ document, width: 400, height: 300, margin: 0,
    projection, marks: [mark] })).flatMap(({ d }) => (d ?? "").split("M").slice(1).map((line) =>
    line.replace(/Z.*/, "").split("L").map((point) => point.split(",").map(Number))));
  const outline = lines(Plot.sphere()).flat(), seen = new Set();
  const [xs, ys] = [0, 1].map((i) => outline.map((point) => point[i]));
  let graticule = 0;
  for (const line of lines(Plot.graticule())) {
    const box = [0, 1].flatMap((i) => [Math.min, Math.max].map((f) =>
      Math.round(f(...line.map((point) => point[i])))));
    const key = `${line[0]} ${line.at(-1)} ${box}`;
    if (seen.has(key)) continue;
    seen.add(key);
    for (let i = 1; i < line.length; ++i)
      graticule += Math.hypot(line[i][0] - line[i - 1][0], line[i][1] - line[i - 1][1]);
  }
  globes[projection] = { outline: [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)], graticule };
}
console.log(JSON.stringify({ globes, width: W, height: H, margin, scatter, sets, values, cases }));
