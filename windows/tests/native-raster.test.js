const test = require('node:test');
const assert = require('node:assert/strict');
const NativeRaster = require('../src/native-raster');
const Engine = require('../src/engine');

function setup() {
    const e = Engine.createHeadless(259, 1);
    const frames = new Map(), tiles = new Map(), commits = [];
    let fail = false, closed = false;
    const invoke = async (command, args) => {
        if (command === 'raster_close') { closed = true; return; }
        if (command === 'raster_commit') {
            if (fail) throw new Error('test failure');
            const n = new DataView(args.buffer).getUint32(0, true);
            const [doc, rev] = JSON.parse(new TextDecoder().decode(args.slice(4,4+n)));
            assert.equal(doc, e.nativeRaster.doc);
            let offset = n + 4;
            for (const [k, length] of rev.uploads) {
                tiles.set(k, args.slice(offset, offset+length));
                offset += length;
            }
            assert.equal(offset, args.length);
            frames.set(rev.id, rev.planes.flatMap(p => p.tiles.map(k => tiles.get(k))));
            commits.push(rev);
            return;
        }
        assert.equal(command, 'raster_read');
        if (args.composite) return new Uint8Array(259*4+1).buffer;
        return Uint8Array.from(frames.get(args.id).flatMap(x => Array.from(x))).buffer;
    };
    e.history = [];
    e.historyIndex = -1;
    e.nativeRaster = new NativeRaster(invoke);
    e.nativeRaster.present = () => {};
    const save = async name => {
        e.recordHistory(name);
        await e.nativeRaster.queue;
    };
    return {e, save, commits, fail: () => {fail = true;}, closed: () => closed};
}

test('native revisions transfer only changed edge tiles, recover spilled pixels and truncate redo', async () => {
    const {e, save, commits, closed} = setup();
    await save('blank');
    e.getActiveLayer().ctx.fillRect(258,0,1,1);
    await save('edge');
    assert.equal(commits[1].uploads.length, 1);
    assert.equal(commits[1].uploads[0][1], 12);
    assert.equal(e.history[0].layers[0].tiles[1].image, null);
    e.getActiveLayer().opacity = 0.3;
    await save('opacity');
    assert.equal(commits[2].uploads.length, 0);
    const alpha = () => e.getActiveLayer().ctx.getImageData(258,0,1,1).data[3];
    await e.seekHistory(0);
    assert.equal(alpha(), 0);
    await e.redo();
    assert.equal(alpha(), 255);
    await e.undo();
    await save('branch');
    assert.equal(e.history.length, 2);
    assert.deepEqual(commits.at(-1).retain, [commits[0].id]);
    await e.nativeRaster.close();
    assert.equal(closed(), true);
});

test('failed uploads retain the local undo snapshot and stale seeks cannot replace new edits', async () => {
    const {e, save, fail} = setup();
    await save('blank');
    e.getActiveLayer().ctx.fillRect(0,0,1,1);
    await save('paint');
    const pending = e.undo();
    fail();
    e.getActiveLayer().opacity = 0.4;
    await save('new edit');
    await pending;
    assert.equal(e.historyIndex, 2);
    assert.equal(e.getActiveLayer().opacity, 0.4);
    assert.ok(e.history.at(-1).layers[0].tiles[0].image);
    await e.undo();
    assert.equal(e.getActiveLayer().opacity, 1);
});

test('rotated layers and outer glow render natively while unknown blend mode falls back cleanly', async () => {
    const {e, save, commits} = setup();
    e.getActiveLayer().rotation = 90;
    await save('rotate');
    assert.ok(Array.isArray(commits[0].scene));
    assert.equal(commits[0].scene[0].rotation_deg, 90);
    e.getActiveLayer().rotation = 0;
    e.getActiveLayer().effects = { outerGlow: { enabled: true, size: 4, opacity: 0.8 } };
    await save('effect');
    assert.ok(Array.isArray(commits[1].scene));
    assert.ok(commits[1].scene[0].effects.outerGlow);
    e.getActiveLayer().blendMode = 'UnsupportedCustomBlend';
    await save('unsupported-blend');
    assert.equal(commits[2].scene, null);
});
