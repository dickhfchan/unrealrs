// Runs play.html's whole page script under node with stub browser objects and
// draws one frame, so an error outside the raster code shows up in `cargo test`:
//   node play_page_test.js play.html frame.json [models.json]
// There is no WebGL here, so the page uses its software renderer; the frame's
// widgets are laid out into the stub elements and checked.
"use strict";
const fs = require("fs");
const html = fs.readFileSync(process.argv[2], "utf8");
const src = html.slice(html.indexOf("<script>") + 8, html.indexOf("</script>"));
const frameText = fs.readFileSync(process.argv[3], "utf8");
const modelFiles = process.argv[4] ? JSON.parse(fs.readFileSync(process.argv[4], "utf8")) : {};
const fetched = [];
function check(ok, what) { if (!ok) { console.error("FAILED: " + what); process.exit(1); } }
const boxes = new Map();
function element() {
  const e = {
    textContent: "", className: "", style: {}, dataset: {}, children: [], parent: null,
    classList: { add() {}, remove() {}, toggle() {} },
    addEventListener() {}, requestPointerLock() {}, focus() {},
    getContext: (kind) => (kind === "2d" ? { putImageData() {}, drawImage() {}, clearRect() {}, fillRect() {}, createRadialGradient: () => ({ addColorStop() {} }) } : null),
    width: 800, height: 450,
    appendChild(c) { if (c.parent) c.remove(); c.parent = e; e.children.push(c); return c; },
    remove() { if (e.parent) e.parent.children.splice(e.parent.children.indexOf(e), 1); e.parent = null; },
    get firstChild() { return e.children[0]; },
    get lastChild() { return e.children[e.children.length - 1]; },
  };
  return e;
}
let raf = null;
Object.assign(globalThis, {
  document: {
    getElementById: element, createElement: element, addEventListener() {}, pointerLockElement: null,
    querySelector: (q) => { if (!boxes.has(q)) boxes.set(q, element()); return boxes.get(q); },
  },
  addEventListener() {}, innerWidth: 800, innerHeight: 450, devicePixelRatio: 1,
  requestAnimationFrame: (cb) => { raf = cb; }, EventSource: class { close() {} }, ImageData: class {},
  fetch: async (url) => {
    const m = /^\/model\?f=(.*)$/.exec(url);
    if (m) fetched.push(decodeURIComponent(m[1]));
    const body = m ? modelFiles[decodeURIComponent(m[1])] : {};
    return { ok: body !== undefined, status: body ? 200 : 404, json: async () => body, text: async () => "" };
  },
  setInterval: () => 0, setTimeout: () => 0, location: { host: "x", search: "" },
});
globalThis.window = globalThis;
const set = new Function(src + "; return (f) => { frame = f; dirty = true; playSounds(f); fetchModels(f); };")();
const frame = JSON.parse(frameText);
set(frame);
raf();
for (const w of frame.ui || []) {
  const box = boxes.get('.stack[data-a="' + w.a + '"] .w');
  check(box && box.children.some((c) => c.dataset.k === w.k), "widget " + w.n + " is laid out at " + w.a);
}
const named = new Set(frame.shapes.filter((s) => s.k === "model").map((s) => s.m));
check(fetched.length === named.size && fetched.every((f) => named.has(f)), "each model is fetched once: " + fetched);
set(frame);
check(fetched.length === named.size, "a model is not fetched again");
setImmediate(() => { raf && raf(); console.log("drew a frame without error"); });
