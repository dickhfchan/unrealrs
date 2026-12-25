// Draws a frame with play.html's renderFrame and writes its pixels, so a test
// can check that unrealrs_engine::render draws the same picture:
//   node play_render_test.js play.html frame.json width height out.rgb
// (`cargo test` runs it when node is installed.) The output is RGB, rows top
// to bottom.
"use strict";
const fs = require("fs");
const [html, framePath, w, h, out] = process.argv.slice(2);
const page = fs.readFileSync(html, "utf8");
const src = page.slice(page.indexOf("// ---- scene begin"), page.indexOf("// ---- scene end"));
const { makeRaster, renderFrame } = new Function(src + "; return { makeRaster, renderFrame };")();
const raster = makeRaster(Number(w), Number(h));
renderFrame(raster, JSON.parse(fs.readFileSync(framePath, "utf8")));
const rgb = Buffer.alloc(raster.w * raster.h * 3);
for (let i = 0; i < raster.w * raster.h; i++) {
  rgb[i * 3] = raster.data[i * 4];
  rgb[i * 3 + 1] = raster.data[i * 4 + 1];
  rgb[i * 3 + 2] = raster.data[i * 4 + 2];
}
fs.writeFileSync(out, rgb);
