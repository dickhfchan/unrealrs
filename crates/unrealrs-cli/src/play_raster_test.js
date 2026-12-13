// Checks play.html's software depth buffer without a browser:
//   node crates/unrealrs-cli/src/play_raster_test.js crates/unrealrs-cli/src/play.html
// (`cargo test` runs it when node is installed.) Exits non-zero on a failure.
"use strict";
const fs = require("fs");
const html = fs.readFileSync(process.argv[2], "utf8");
const src = html.slice(html.indexOf("// ---- raster begin"), html.indexOf("// ---- raster end"));
const makeRaster = new Function(src + "; return makeRaster;")();
function check(ok, what) { if (!ok) { console.error("FAILED: " + what); process.exit(1); } }
const black = [0, 0, 0];
const square = (x0, y0, x1, y1, iz) => [[x0, y0, iz], [x1, y0, iz], [x1, y1, iz], [x0, y1, iz]];

const r = makeRaster(100, 100);
const col = (x, y) => r.px[y * 100 + x] & 0xffffff; // 0xBBGGRR
r.clear(black, black);
// A far red square, then a near green one: green shows where they overlap.
r.polygon(square(10, 10, 90, 90, 1 / 100), [255, 0, 0], 1, false);
r.polygon(square(40, 40, 60, 60, 1 / 50), [0, 255, 0], 1, false);
check(col(50, 50) === 0x00ff00 && col(20, 20) === 0x0000ff, "a near face covers a far one");
// A farther blue face drawn last stays behind both.
r.polygon(square(0, 0, 100, 100, 1 / 200), [0, 0, 255], 1, false);
check(col(50, 50) === 0x00ff00 && col(20, 20) === 0x0000ff && col(5, 5) === 0xff0000,
  "a far face drawn last stays hidden");
// A slanted face cutting through the red one: behind it on the left, in front on the right.
r.polygon([[0, 20, 1 / 150], [100, 20, 1 / 75], [100, 30, 1 / 75], [0, 30, 1 / 150]], [0, 255, 255], 1, false);
check(col(15, 25) === 0x0000ff && col(95, 25) === 0xffff00, "faces that cut through each other");
// Translucent faces blend over what is nearer than nothing, and do not hide later faces.
r.clear(black, black);
r.polygon(square(0, 0, 100, 100, 1 / 10), [200, 0, 0], 0.5, false);
check(col(50, 50) === 0x000064, "translucent blends");
r.polygon(square(0, 0, 100, 100, 1 / 20), [0, 200, 0], 1, false);
check(col(50, 50) === 0x00c800, "translucent writes no depth");
// Either winding fills; outlines darken the edge pixels.
const q = makeRaster(10, 10);
q.clear(black, black);
q.polygon([[0, 0, 1], [0, 10, 1], [10, 10, 1], [10, 0, 1]], [100, 100, 100], 1, true);
check((q.px[55] & 0xff) === 100 && (q.px[0] & 0xff) === 70, "winding and outline");
// Lines are clipped to the raster, however far their ends.
q.clear(black, black);
q.line([-1e6, 5, 1], [1e6, 5, 1], [255, 255, 255], 1);
check((q.px[55] & 0xff) === 255 && (q.px[45] & 0xff) === 0, "clipped line");
// The sky gradient runs from the top colour to the bottom one.
q.clear([0, 0, 0], [90, 90, 90]);
check((q.px[0] & 0xff) === 0 && (q.px[95] & 0xff) === 90, "gradient");
console.log("ok");
