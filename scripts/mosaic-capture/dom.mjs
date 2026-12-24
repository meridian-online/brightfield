// The parts of a browser Mosaic's plots touch, over jsdom. Load this before any
// Mosaic module.
import { JSDOM } from 'jsdom';

const { window } = new JSDOM('<!DOCTYPE html><body></body>', { pretendToBeVisual: true });
const names = ['document', 'HTMLElement', 'SVGElement', 'Node', 'Event', 'MouseEvent',
  'CustomEvent', 'navigator', 'NodeList', 'HTMLCollection', 'XMLSerializer'];
for (const [name, value] of [['window', window], ...names.map(n => [n, window[n]])]) {
  Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
}
globalThis.requestAnimationFrame = f => setTimeout(() => f(performance.now()), 0);

// Pixels are never compared, so a canvas only has to accept them.
const blank = (width, height) => ({ width, height, data: new Uint8ClampedArray(width * height * 4) });
window.HTMLCanvasElement.prototype.getContext = function () {
  return {
    canvas: this, fillStyle: '', fillRect() {}, clearRect() {}, drawImage() {}, putImageData() {},
    createImageData: blank, getImageData: (_x, _y, w, h) => blank(w, h)
  };
};
window.HTMLCanvasElement.prototype.toDataURL = () => 'data:,';

// The region interactor reads an SVG's size through the animated-length
// properties jsdom leaves out.
for (const side of ['width', 'height']) {
  Object.defineProperty(window.SVGSVGElement.prototype, side, {
    configurable: true,
    get() { return { baseVal: { value: Number.parseFloat(this.getAttribute(side)) || 0 } }; }
  });
}
