const test = require('node:test');
const assert = require('node:assert/strict');
const Engine = require('../src/engine');
const Store = require('../src/project-store');

test('unlinked mask moves independently, follows after relinking and survives undo', () => {
    const e = Engine.createHeadless(16, 16);
    e.renderOverlay = () => {}; // Headless canvas has no transform handles.
    const l = e.addLayer('mask');
    e.addMaskToLayer(l);
    e.toggleMaskLink(l);
    e.currentTool = 'move';
    e.maskMoveTarget = l;
    e.pointerDown(1, 1);
    e.pointerMove(4, 3);
    e.pointerUp();
    assert.deepEqual(e.maskPosition(l), { x: 3, y: 2 });
    assert.equal(l.x, 0);
    e.toggleMaskLink(l);
    e.selectLayerUnderPoint = () => {};
    e.pointerDown(1, 1);
    e.pointerMove(3, 1);
    e.pointerUp();
    assert.deepEqual(e.maskPosition(l), { x: 5, y: 2 });
    e.undo();
    assert.equal(e.maskPosition(e.getActiveLayer()).x, 3);
    e.undo();
    assert.equal(e.getActiveLayer().maskLinked, false);
});

test('both project readers retain detached mask metadata', async () => {
    const canvas = { toDataURL: () => 'data:image/png;base64,AA==' };
    const maskPlacement = { origin: [-7, 9], size: [2, 2], rotation: 0 };
    const layer = {id:'L', name:'mask', width:2, height:2, canvas, hasMask:true,
        maskCanvas:canvas, maskLinked:false, maskPlacement, maskEnabled:false};
    const project = {width:2, height:2, layers:[layer]};
    const {manifest} = Store.buildCompPayload(project);
    assert.equal(manifest.version, 25);
    const zip = require('jszip');
    const original = Store.loadImage;
    Store.loadImage = async () => Store.createCanvas(2, 2);
    try {
        for (const restored of [await Store.reconstructFromManifest(manifest, {}),
            await Store.deserializeProject(await Store.serializeProject(project, zip), zip)]) {
            assert.equal(restored.layers[0].maskLinked, false);
            assert.equal(restored.layers[0].maskEnabled, false);
            assert.deepEqual(restored.layers[0].maskPlacement, maskPlacement);
        }
    } finally { Store.loadImage = original; }
});

test('crop, canvas and image resize move detached mask coordinates with the document', () => {
    const e = Engine.createHeadless(20, 20);
    const l = e.addLayer('mask');
    e.addMaskToLayer(l);
    e.toggleMaskLink(l);
    e.shiftMask(l, 4, 3);
    e.crop(2, 1, 16, 16);
    assert.deepEqual(e.maskPosition(l), { x: 2, y: 2 });
    e.resizeCanvas(20, 20, 4);
    assert.deepEqual(e.maskPosition(l), { x: 4, y: 4 });
    e.resizeImage(40, 60);
    assert.deepEqual(e.maskPosition(l), { x: 8, y: 12 });
    assert.deepEqual(l.maskPlacement.size, [40, 60]);
    e.undo();
    assert.deepEqual(e.getActiveLayer().maskPlacement.size, [20, 20]);
});
