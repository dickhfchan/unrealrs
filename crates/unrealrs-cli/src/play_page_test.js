// Runs play.html's whole page script under node with stub browser objects and
// draws one frame, so an error outside the raster code shows up in `cargo test`:
//   node play_page_test.js play.html frame.json
const fs = require("fs");
const html = fs.readFileSync(process.argv[2], "utf8");
const src = html.slice(html.indexOf("<script>") + 8, html.indexOf("</script>"));
const frame = fs.readFileSync(process.argv[3], "utf8");
const el = () => ({ textContent: "", style: {}, classList: { add() {}, remove() {}, toggle() {} }, addEventListener() {},
  getContext: () => ({ putImageData() {}, drawImage() {} }), requestPointerLock() {}, width: 800, height: 450,
  clientWidth: 800, clientHeight: 450, focus() {} });
let raf = null;
Object.assign(globalThis, {
  document: { getElementById: el, createElement: el, addEventListener() {}, querySelector: el, pointerLockElement: null },
  addEventListener() {}, innerWidth: 800, innerHeight: 450, devicePixelRatio: 1,
  requestAnimationFrame: (cb) => { raf = cb; }, EventSource: class { close() {} }, ImageData: class {},
  fetch: async () => ({ ok: true, json: async () => JSON.parse(frame), text: async () => frame }),
  setInterval: () => 0, setTimeout: () => 0, location: { host: "x" }, window: globalThis,
});
const set = new Function(src + "; return (j) => { frame = JSON.parse(j); dirty = true; };")();
set(frame);
raf();
console.log("drew a frame without error");
