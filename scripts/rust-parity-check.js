#!/usr/bin/env node
/**
 * Cross-Language Parity Verifier (JS vs Rust)
 *
 * Runs identical deterministic inputs through both the original Windows JS engine
 * (`windows/src/`) and the native Rust crates (`compositor-core` + `compositor-render`),
 * verifying behavioral equivalence across 15 algorithms.
 */

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const path = require('node:path');

const ROOT = path.resolve(__dirname, '..');
const CompositorEngine = require(path.join(ROOT, 'windows/src/engine.js'));
const { CurvesSettings } = require(path.join(ROOT, 'windows/src/curves.js'));
const DistortWarp = require(path.join(ROOT, 'windows/src/distort-warp.js'));
const {
    rasterizePolygon, invertMask, maskBounds, featherMask, growMask
} = require(path.join(ROOT, 'windows/src/engine/selection-mask.js'));
const { unitToPixels, pixelsToUnitText } = require(path.join(ROOT, 'windows/src/engine/units.js'));
const {
    applyDither, applyScanlines, applyVignette, applySharpen, applyBloomGlow
} = require(path.join(ROOT, 'windows/src/engine/filters.js'));

function makeTestImage(w, h) {
    const data = new Uint8ClampedArray(w * h * 4);
    for (let y = 0; y < h; y++) {
        for (let x = 0; x < w; x++) {
            const i = (y * w + x) * 4;
            data[i] = (x * 37 + y * 13) % 256;
            data[i + 1] = (x * 19 + y * 41) % 256;
            data[i + 2] = (x * 53 + y * 7) % 256;
            data[i + 3] = (x === 0 && y === 0) ? 0 : 255;
        }
    }
    return data;
}

function makeLayer(w, h, pixels) {
    const eng = CompositorEngine.createHeadless(w, h);
    const layer = eng.getActiveLayer();
    const img = layer.ctx.getImageData(0, 0, w, h);
    img.data.set(pixels);
    layer.ctx.putImageData(img, 0, 0);
    return { eng, layer };
}

function assertBytesClose(name, jsBytes, rustBytes, maxTol = 1) {
    assert.equal(jsBytes.length, rustBytes.length, `${name}: length mismatch`);
    let maxDiff = 0;
    let mismatches = 0;
    for (let i = 0; i < jsBytes.length; i++) {
        const diff = Math.abs(jsBytes[i] - rustBytes[i]);
        if (diff > maxDiff) maxDiff = diff;
        if (diff > maxTol) mismatches++;
    }
    assert.equal(
        mismatches,
        0,
        `${name}: ${mismatches} bytes exceeded tolerance ${maxTol} (maxDiff=${maxDiff})`
    );
    console.log(`  PASS  ${name.padEnd(24)} (${jsBytes.length} bytes, maxDiff=${maxDiff}, tol=${maxTol})`);
}

const W = 12;
const H = 10;
const basePixels = makeTestImage(W, H);

const curvesChannels = [
    [{ x: 0, y: 0 }, { x: 128, y: 180 }, { x: 255, y: 255 }],
    [{ x: 0, y: 10 }, { x: 255, y: 245 }],
    [{ x: 0, y: 0 }, { x: 255, y: 255 }],
    [{ x: 0, y: 0 }, { x: 100, y: 60 }, { x: 255, y: 255 }]
];

const polyPoints = [
    { x: 2, y: 2 }, { x: 9, y: 2 }, { x: 8, y: 7 }, { x: 3, y: 8 }
];

const warpCorners = [
    { x: 10, y: 5 }, { x: 110, y: 15 }, { x: 100, y: 95 }, { x: 0, y: 85 }
];

const cameraRawSettings = {
    temperature: 25,
    tint: -15,
    exposure: 0.4,
    contrast: 20,
    highlights: -15,
    shadows: 30,
    whites: 10,
    blacks: -10,
    vibrance: 25,
    saturation: 10,
    clarity: 15,
    dehaze: 10
};

const gradientTable = Array.from({ length: 256 }, (_, i) => ({
    r: 255 - i,
    g: Math.round(i * 0.7),
    b: (i * 3) % 256
}));

const payload = {
    width: W,
    height: H,
    pixels: Array.from(basePixels),
    curves: {
        settings: { channels: curvesChannels },
        pixels: Array.from(basePixels)
    },
    selection: {
        points: polyPoints,
        width: W,
        height: H
    },
    warp: {
        corners: warpCorners
    },
    cameraRaw: cameraRawSettings,
    gradientLut: gradientTable.map(c => [c.r, c.g, c.b])
};

console.log('Running Rust parity_probe via cargo...');
const proc = spawnSync(
    'cargo',
    ['run', '--quiet', '-p', 'compositor-render', '--example', 'parity_probe'],
    {
        cwd: ROOT,
        input: JSON.stringify(payload),
        encoding: 'utf8',
        maxBuffer: 16 * 1024 * 1024
    }
);

if (proc.status !== 0) {
    console.error(proc.stderr);
    process.exit(proc.status || 1);
}

const rust = JSON.parse(proc.stdout);

console.log('Comparing JS vs Rust outputs:');

// 1. Curves
const jsCurves = new CurvesSettings(curvesChannels);
const jsCurvesData = { data: new Uint8ClampedArray(basePixels) };
jsCurves.applyTo(jsCurvesData);
assertBytesClose('Curves (Hermite)', jsCurvesData.data, rust.curves, 0);

// 2. Selection masks
const jsPoly = rasterizePolygon(polyPoints, W, H);
assertBytesClose('Selection: polygon', jsPoly, rust.selection.mask, 0);
assert.deepEqual(maskBounds(jsPoly, W, H, 1), rust.selection.bounds);
assertBytesClose('Selection: grow(+1)', growMask(jsPoly, W, H, 1), rust.selection.grown, 0);
assertBytesClose('Selection: contract(-1)', growMask(jsPoly, W, H, -1), rust.selection.shrunk, 0);
assertBytesClose('Selection: feather(3)', featherMask(jsPoly, W, H, 3), rust.selection.feathered, 0);
assertBytesClose('Selection: invert', invertMask(jsPoly), rust.selection.inverted, 0);

// 3. Units
assert.equal(unitToPixels('2.5', 'inches', 300), rust.units.in_px);
assert.equal(unitToPixels('25.4', 'mm', 300), rust.units.mm_px);
assert.equal(unitToPixels('2.54', 'cm', 300), rust.units.cm_px);
assert.equal(unitToPixels('10.5', 'px', 300), rust.units.bad_px);
assert.equal(pixelsToUnitText(450, 'in', 300), rust.units.fmt_in);
assert.equal(pixelsToUnitText(300, 'mm', 300), rust.units.fmt_mm);
console.log('  PASS  Units (DPI & format)     (6 assertions exact)');

// 4. DistortWarp
assert.equal(DistortWarp.isUsable(warpCorners), rust.warp.isUsable);
assert.equal(DistortWarp.isConvex(warpCorners), rust.warp.isConvex);
const jsMapped = DistortWarp.homography(warpCorners)({ x: 0.25, y: 0.75 });
assert.ok(Math.abs(jsMapped.x - rust.warp.mapped.x) < 1e-9);
assert.ok(Math.abs(jsMapped.y - rust.warp.mapped.y) < 1e-9);
const jsCorners = DistortWarp.corners({ x: 10, y: 20, width: 100, height: 50, rotation: 90 });
for (let i = 0; i < 4; i++) {
    assert.ok(Math.abs(jsCorners[i].x - rust.warp.corners[i].x) < 1e-9);
    assert.ok(Math.abs(jsCorners[i].y - rust.warp.corners[i].y) < 1e-9);
}
console.log('  PASS  DistortWarp (homography) (exact within 1e-9)');

// 5. Levels
{
    const { eng, layer } = makeLayer(W, H, basePixels);
    eng.applyLevels(16, 1.2, 235, 5, 250);
    assertBytesClose('Levels', layer.ctx.getImageData(0, 0, W, H).data, rust.levels, 1);
}

// 6. Exposure & Gradient Map
{
    const { eng, layer } = makeLayer(W, H, basePixels);
    eng.applyExposure(0.5, 10, 1.1);
    assertBytesClose('Exposure', layer.ctx.getImageData(0, 0, W, H).data, rust.exposure, 1);
}
{
    const { eng, layer } = makeLayer(W, H, basePixels);
    eng.applyGradientMap(gradientTable);
    assertBytesClose('Gradient Map', layer.ctx.getImageData(0, 0, W, H).data, rust.gradientMap, 0);
}

// 7. Camera Raw
{
    const { eng, layer } = makeLayer(W, H, basePixels);
    eng.applyCameraRaw(cameraRawSettings);
    assertBytesClose('Camera Raw', layer.ctx.getImageData(0, 0, W, H).data, rust.cameraRaw, 1);
}

// 8. Film Grain & Motion Blur
{
    const { eng, layer } = makeLayer(W, H, basePixels);
    eng.applyFilmGrain(30, 1.5, 50);
    assertBytesClose('Film Grain', layer.ctx.getImageData(0, 0, W, H).data, rust.filmGrain, 1);
}
{
    const { eng, layer } = makeLayer(W, H, basePixels);
    eng.applyMotionBlur(0, 4);
    assertBytesClose('Motion Blur', layer.ctx.getImageData(0, 0, W, H).data, rust.motionBlur, 0);
}

// 9. Finishing Filters
{
    const { layer } = makeLayer(W, H, basePixels);
    applyDither(layer, 'bayer4', { palette: 'mono', spread: 64, chunky: 1 });
    assertBytesClose('Dither (Bayer 4x4)', layer.ctx.getImageData(0, 0, W, H).data, rust.ditherBayer4, 0);
}
{
    const { layer } = makeLayer(W, H, basePixels);
    applyDither(layer, 'atkinson', { palette: 'mono' });
    assertBytesClose('Dither (Atkinson)', layer.ctx.getImageData(0, 0, W, H).data, rust.ditherAtkinson, 0);
}
{
    const { layer } = makeLayer(W, H, basePixels);
    applySharpen(layer, 0.5);
    assertBytesClose('Sharpen', layer.ctx.getImageData(0, 0, W, H).data, rust.sharpen, 0);
}
{
    const { layer } = makeLayer(W, H, basePixels);
    applyVignette(layer, { amount: 0.5, radius: 0.8, roundness: 1.0 });
    assertBytesClose('Vignette', layer.ctx.getImageData(0, 0, W, H).data, rust.vignette, 1);
}
{
    const { layer } = makeLayer(W, H, basePixels);
    applyBloomGlow(layer, { threshold: 180, intensity: 0.6 });
    assertBytesClose('Bloom Glow', layer.ctx.getImageData(0, 0, W, H).data, rust.bloom, 1);
}
{
    const { layer } = makeLayer(W, H, basePixels);
    applyScanlines(layer, { spacing: 4, lineWidth: 1, intensity: 0.5, orientation: 'horizontal', glow: 0, blackLevel: 0 });
    assertBytesClose('Scanlines', layer.ctx.getImageData(0, 0, W, H).data, rust.scanlines, 0);
}

console.log('\nALL JS vs RUST PARITY CHECKS PASSED!');
