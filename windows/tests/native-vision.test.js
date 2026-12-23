const test = require('node:test');
const assert = require('node:assert/strict');
const Engine = require('../src/engine');

test('binary subject bridge respects typed array offsets, reports provider and rejects truncated masks', async () => {
    const window = { __TAURI__: { event: {}, core: { invoke(command, bytes, options) {
        assert.equal(command, 'rust_subject_raw');
        assert.deepEqual([...bytes], [1, 2, 3, 4]);
        assert.equal(JSON.parse(options.headers['x-compositor-op']).width, 1);
        return new Uint8Array([2, 173]).buffer;
    } } } };
    const source = require('node:fs').readFileSync(require.resolve('../src/tauri-bridge'), 'utf8');
    require('node:vm').runInNewContext(source, { window, Uint8Array });
    const pixels = new Uint8ClampedArray([0, 1, 2, 3, 4, 5]).subarray(1, 5);
    const mask = await window.compositorRust.selectSubject(pixels, 1, 1);
    assert.equal(mask.provider, 'DirectML session');
    assert.deepEqual([...mask], [173]);
    await assert.rejects(window.compositorRust.selectSubject(pixels, 1, 2), /Invalid native/);
});

test('a late native result cannot overwrite a subsequent edit', async () => {
    const engine = Engine.createHeadless(8, 8);
    engine.addLayer('first');
    engine._rustBackend = () => ({ selectSubject: async () => new Uint8Array(64) });
    const pending = engine.removeBackground();
    engine.recordHistory('edit');
    await assert.rejects(pending, /document changed/);
    assert.ok(!engine.getActiveLayer().hasMask);
});
