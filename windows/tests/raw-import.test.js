const test = require('node:test');
const assert = require('node:assert/strict');
const CompositorEngine = require('../src/engine.js');
const RawImporter = require('../src/importers/raw-importer.js');

// Upstream RawImportTests.onlyWhatFitsEasilyInMemoryIsPrepared
test('only RAW images that fit comfortably in memory budget are pre-prepared', () => {
    const GiB = 1024 * 1024 * 1024;
    assert.equal(RawImporter.canPrepare(20_000_000, 8 * GiB), true);
    assert.equal(RawImporter.canPrepare(100_000_000, 8 * GiB), false);
    assert.equal(RawImporter.canPrepare(100_000_000, 64 * GiB), true);
});

test('recognizes all supported camera RAW file extensions', () => {
    for (const ext of ['dng', 'CR2', 'cr3', 'NEF', 'arw', 'raf', 'orf', 'rw2']) {
        assert.equal(RawImporter.isRawPath(`IMG_0001.${ext}`), true);
    }
    assert.equal(RawImporter.isRawPath('photo.jpg'), false);
    assert.equal(RawImporter.isRawPath('project.comp'), false);
});

// Upstream RawImportTests.aFileThatIsNotARAWFailsWithoutALayer
test('a failed / non-RAW decode throws without adding or mutating layers', () => {
    const engine = CompositorEngine.createHeadless(64, 64);
    const beforeCount = engine.layers.length;
    assert.throws(() => {
        RawImporter.applyDevelopedRawToEngine(engine, { success: false, error: 'Failed to decode RAW file' });
    }, /Failed to decode RAW file/);
    assert.equal(engine.layers.length, beforeCount);
});

// Upstream RawImportTests 16-bit deep layer import
test('developed RAW creates a 16-bit deep layer with rgba16 data and clean filename', () => {
    const engine = CompositorEngine.createHeadless(32, 32);
    const w = 4, h = 2;
    const rgba8 = new Uint8ClampedArray(w * h * 4).fill(200);
    const rgba16 = new Uint16Array(w * h * 4).fill(51400);

    const layer = RawImporter.applyDevelopedRawToEngine(engine, {
        success: true,
        width: w,
        height: h,
        rgba8,
        rgba16
    }, { name: 'DSC_1234.NEF', intoExistingCanvas: false });

    assert.equal(engine.width, w);
    assert.equal(engine.height, h);
    assert.equal(layer.name, 'DSC_1234');
    assert.equal(layer.bitDepth, 16);
    assert.equal(layer.rgba16.length, w * h * 4);
    assert.equal(layer.rgba16[0], 51400);
    assert.equal(engine.activeLayerId, layer.id);
});
