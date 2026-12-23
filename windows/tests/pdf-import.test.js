const test = require('node:test');
const assert = require('node:assert/strict');
const CompositorEngine = require('../src/engine.js');
const PdfImporter = require('../src/importers/pdf-importer.js');

function createTestEngine() {
    return CompositorEngine.createHeadless(100, 100);
}

function makePageRgba(width, height, fillRect) {
    const rgba = new Uint8ClampedArray(width * height * 4);
    if (fillRect) {
        for (let y = fillRect.y; y < Math.min(height, fillRect.y + fillRect.h); y++) {
            for (let x = fillRect.x; x < Math.min(width, fillRect.x + fillRect.w); x++) {
                const i = (y * width + x) * 4;
                rgba[i] = 255; rgba[i + 1] = 0; rgba[i + 2] = 0; rgba[i + 3] = 255;
            }
        }
    }
    return rgba;
}

// Upstream PDFImportTests.everyPageIsALayerOnANewCanvasAt300DPI
test('every PDF page becomes a layer on a new 300 DPI canvas with Page 1 active', () => {
    const engine = createTestEngine();
    const decoded = {
        success: true,
        dpi: 300,
        pages: [
            { pageNumber: 1, width: 833, height: 417, rgba: makePageRgba(833, 417, { x: 0, y: 0, w: 208, h: 208 }) },
            { pageNumber: 2, width: 208, height: 417, rgba: makePageRgba(208, 417, null) }
        ]
    };

    PdfImporter.applyDecodedPdfToEngine(engine, decoded, { intoExistingCanvas: false });
    assert.equal(engine.width, 833);
    assert.equal(engine.height, 417);
    assert.equal(engine.resolution, 300);
    assert.deepEqual(engine.layers.map(l => l.name), ['Page 2', 'Page 1']);
    assert.equal(engine.activeLayerId, engine.layers[engine.layers.length - 1].id);
    assert.equal(engine.layers[0].width, 208);
    assert.equal(engine.layers[0].height, 417);
    assert.equal(engine.layers[1].width, 833);
    assert.equal(engine.layers[1].height, 417);

    const p1 = engine.layers[1].ctx.getImageData(0, 0, 833, 417).data;
    assert.equal(p1[(40 * 833 + 40) * 4 + 3], 255);
    assert.equal(p1[(300 * 833 + 600) * 4 + 3], 0);
});

// Upstream PDFImportTests.intoACanvasEachPageIsFittedToIt
test('importing PDF into an existing canvas preserves canvas size and adds fitted page layers', () => {
    const engine = createTestEngine();
    engine.newCanvas(1000, 1000, '#ffffff');
    const decoded = {
        success: true,
        dpi: 300,
        pages: [
            { pageNumber: 1, width: 1000, height: 500, rgba: makePageRgba(1000, 500, { x: 0, y: 0, w: 250, h: 250 }) },
            { pageNumber: 2, width: 500, height: 1000, rgba: makePageRgba(500, 1000, null) }
        ]
    };

    PdfImporter.applyDecodedPdfToEngine(engine, decoded, { intoExistingCanvas: true });
    assert.equal(engine.width, 1000);
    assert.equal(engine.height, 1000);
    const names = engine.layers.map(l => l.name);
    assert.equal(names[names.length - 2], 'Page 2');
    assert.equal(names[names.length - 1], 'Page 1');
    assert.equal(engine.layers[engine.layers.length - 1].width, 1000);
    assert.equal(engine.layers[engine.layers.length - 1].height, 500);
    assert.equal(engine.layers[engine.layers.length - 2].width, 500);
    assert.equal(engine.layers[engine.layers.length - 2].height, 1000);
});

// Upstream PDFImportTests.aDamagedPDFIsReported
test('a damaged PDF payload throws without mutating engine layers', () => {
    const engine = createTestEngine();
    const before = engine.layers.length;
    assert.throws(() => {
        PdfImporter.applyDecodedPdfToEngine(engine, { success: false, error: 'Invalid or damaged PDF' });
    }, /Invalid or damaged PDF/);
    assert.equal(engine.layers.length, before);
});
