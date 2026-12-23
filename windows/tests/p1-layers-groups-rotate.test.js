const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const CompositorEngine = require('../src/engine.js');

describe('P1.3 Layer Groups, Context Delete, Ctrl+J, Align/Distribute & Rotate ±90°', () => {
    test('groupSelectedLayers moves selected layers into group and ungroupLayers restores hierarchy', () => {
        const engine = CompositorEngine.createHeadless(64, 64);
        const l1 = engine.addLayer('Layer 1');
        const l2 = engine.addLayer('Layer 2');
        engine.setSelectedLayers([l1.id, l2.id]);

        const group = engine.groupSelectedLayers();
        assert.equal(group.isGroup, true);
        assert.equal(l1.parentId, group.id);
        assert.equal(l2.parentId, group.id);

        // Extract l1 out of group
        engine.activeLayerId = l1.id;
        engine.moveActiveLayerOutOfGroup();
        assert.equal(l1.parentId, null);
        assert.equal(l2.parentId, group.id);

        // Ungroup lifts l2 back to root and removes group
        assert.equal(engine.ungroupLayers(group.id), true);
        assert.equal(l2.parentId, null);
        assert.equal(engine.layers.some(l => l.id === group.id), false);
    });

    test('deleteSelectionOrLayer clears selected pixels when selection active, deletes layer when none', () => {
        const engine = CompositorEngine.createHeadless(8, 8);
        const layer = engine.addLayer('Paint');
        layer.ctx.fillStyle = '#ff0000';
        layer.ctx.fillRect(0, 0, 8, 8);
        const countBefore = engine.layers.length;

        engine.setRectSelection(2, 2, 4, 4, false);
        assert.equal(engine.deleteSelectionOrLayer(), 'selection');
        assert.equal(engine.layers.length, countBefore, 'Layer must NOT be deleted when selection is active');
        const d = layer.ctx.getImageData(0, 0, 8, 8).data;
        assert.equal(d[0 + 3], 255, 'Outside selection remains opaque');
        assert.equal(d[(3 * 8 + 3) * 4 + 3], 0, 'Inside selection cleared to transparent');

        // Without selection, Delete removes active layer
        engine.deselect();
        assert.equal(engine.deleteSelectionOrLayer(), 'layer');
        assert.equal(engine.layers.length, countBefore - 1);
    });

    test('layerViaCopy (Ctrl+J) extracts only selected area into new layer at exact coordinates', () => {
        const engine = CompositorEngine.createHeadless(10, 10);
        const layer = engine.addLayer('Photo');
        layer.ctx.fillStyle = '#00aa55';
        layer.ctx.fillRect(0, 0, 10, 10);

        engine.setRectSelection(3, 4, 4, 3, false);
        const copy = engine.layerViaCopy();
        assert.ok(copy);
        assert.equal(copy.x, 3);
        assert.equal(copy.y, 4);
        assert.equal(copy.width, 4);
        assert.equal(copy.height, 3);
        const px = copy.ctx.getImageData(0, 0, 4, 3).data;
        assert.equal(px[1], 170);
        assert.equal(px[3], 255);
    });

    test('alignLayers and distributeLayers position layers accurately', () => {
        const engine = CompositorEngine.createHeadless(100, 100);
        const a = engine.addLayer('A', 10, 10); a.x = 0; a.y = 5;
        const b = engine.addLayer('B', 10, 10); b.x = 20; b.y = 30;
        const c = engine.addLayer('C', 10, 10); c.x = 90; c.y = 60;

        engine.setSelectedLayers([a.id, b.id, c.id]);
        assert.equal(engine.distributeLayers('horizontal'), true);
        // Centers at 5, 50, 95 -> b.x should be 45
        assert.equal(b.x, 45);

        assert.equal(engine.alignLayers('top'), true);
        assert.equal(a.y, 5);
        assert.equal(b.y, 5);
        assert.equal(c.y, 5);
    });

    test('rotateCanvas90 rotates document dimensions, layer pixels, detached mask, guides, and selection', () => {
        const engine = CompositorEngine.createHeadless(6, 4);
        const layer = engine.getActiveLayer();
        // Paint top-left pixel (0,0) red
        layer.ctx.fillStyle = '#ff0000';
        layer.ctx.fillRect(0, 0, 1, 1);
        engine.addMaskToLayer(layer, 'reveal');
        layer.maskLinked = false;
        layer.maskPlacement = { origin: [1, 0], size: [6, 4], rotation: 0, flipX: false, flipY: false };
        engine.guides = { horizontal: [1], vertical: [2] };
        engine.setRectSelection(0, 0, 1, 1, false);

        assert.equal(engine.rotateCanvas90(true), true);
        assert.equal(engine.width, 4);
        assert.equal(engine.height, 6);
        // CW 90° maps (0, 0) in 6x4 -> (oldH - 1 - 0, 0) = (3, 0) in 4x6
        const rotated = layer.ctx.getImageData(0, 0, 4, 6).data;
        assert.equal(rotated[(0 * 4 + 3) * 4], 255);
        assert.equal(engine.guides.horizontal[0], 2);
        assert.equal(engine.guides.vertical[0], 3);
        assert.equal(engine.selection.mask[0 * 4 + 3], 255);

        // Rotate CCW 90° returns to 6x4 with red pixel back at (0,0)
        assert.equal(engine.rotateCanvas90(false), true);
        assert.equal(engine.width, 6);
        assert.equal(engine.height, 4);
        assert.equal(layer.ctx.getImageData(0, 0, 6, 4).data[0], 255);
    });
});
