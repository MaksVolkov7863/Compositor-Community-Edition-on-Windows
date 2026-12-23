const { test, describe } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

function loadBridge(invokeImpl) {
    const src = fs.readFileSync(path.resolve(__dirname, '../src/tauri-bridge.js'), 'utf8');
    const win = {
        __TAURI__: {
            core: { invoke: invokeImpl },
            event: { listen: () => {} }
        }
    };
    vm.runInNewContext(src, {
        window: win,
        TextEncoder,
        TextDecoder,
        DataView,
        Uint8Array,
        Uint8ClampedArray,
        ArrayBuffer
    });
    return win;
}

function packServerResponse(meta, payload) {
    const hdr = new TextEncoder().encode(JSON.stringify(meta));
    const buf = new Uint8Array(4 + hdr.length + payload.length);
    new DataView(buf.buffer).setUint32(0, hdr.length, true);
    buf.set(hdr, 4);
    buf.set(payload, 4 + hdr.length);
    return buf.buffer;
}

describe('P4 R6-R7 Zero-Base64 Pixel IPC & Rust-First Dispatch', () => {
    test('tauri-bridge.js contains zero Base64 pixel encode/decode helpers or fields', () => {
        const src = fs.readFileSync(path.resolve(__dirname, '../src/tauri-bridge.js'), 'utf8');
        assert.ok(!src.includes('uint8ToBase64'), 'uint8ToBase64 must be eliminated');
        assert.ok(!src.includes('base64ToUint8'), 'base64ToUint8 must be eliminated');
        assert.ok(!src.includes('rgba_base64'), 'rgba_base64 must not be sent');
        assert.ok(!src.includes('rgbaBase64'), 'rgbaBase64 must not be sent');
        assert.ok(!src.includes('btoa('), 'btoa must not be used for pixel IPC');
        assert.ok(!src.includes('atob('), 'atob must not be used for pixel IPC');
    });

    test('All media, PSD, GIF, trim, and Vision IPC calls transfer raw binary packets cleanly', async () => {
        const calls = [];
        const win = loadBridge(async (cmd, payload) => {
            calls.push({ cmd, payload });
            if (cmd === 'image_decode_raw') {
                return packServerResponse(
                    { success: true, width: 1, height: 1, name: 'sample', format: 'png' },
                    new Uint8Array([10, 20, 30, 255])
                );
            }
            if (cmd === 'psd_decode_layers_raw') {
                return packServerResponse(
                    { success: true, width: 1, height: 1, resolution: 72, layers: [{ name: 'L1', byteLen: 4 }, { name: 'L2', byteLen: 4 }] },
                    new Uint8Array([1, 2, 3, 255, 4, 5, 6, 255])
                );
            }
            if (cmd === 'gif_decode_frames_raw') {
                return packServerResponse(
                    { success: true, width: 1, height: 1, loopCount: 0, frames: [{ delayMs: 80, byteLen: 4 }] },
                    new Uint8Array([9, 8, 7, 255])
                );
            }
            if (cmd === 'movie_extract_frame_raw') {
                return packServerResponse(
                    { success: true, width: 1, height: 1 },
                    new Uint8Array([11, 22, 33, 255])
                );
            }
            if (cmd === 'rust_remove_background_raw') {
                return new Uint8Array([1, 2, 3, 0]).buffer;
            }
            if (cmd === 'rust_calculate_trim_rect_raw') {
                return { minX: 0, minY: 0, width: 1, height: 1 };
            }
            return { success: true, canceled: false, path: '/tmp/out' };
        });

        const img = await win.electronAPI.decodeImage('/tmp/sample.png');
        assert.deepEqual([...img.data], [10, 20, 30, 255]);

        const psd = await win.compositorRust.decodePsdLayers('/tmp/doc.psd');
        assert.equal(psd.layers.length, 2);
        assert.deepEqual([...psd.layers[0].rgba], [1, 2, 3, 255]);
        assert.deepEqual([...psd.layers[1].rgba], [4, 5, 6, 255]);

        const gif = await win.compositorRust.decodeGifFrames('/tmp/anim.gif');
        assert.deepEqual([...gif.frames[0].rgba], [9, 8, 7, 255]);

        const frame = await win.compositorRust.extractMovieFrame('/tmp/clip.mp4', 1.5);
        assert.deepEqual([...frame.rgba], [11, 22, 33, 255]);

        await win.electronAPI.exportTIFF({ width: 1, height: 1, rgba: new Uint8Array([1, 2, 3, 255]) });
        await win.electronAPI.exportWebP({ width: 1, height: 1, rgba: new Uint8Array([1, 2, 3, 255]) });
        await win.compositorRust.exportGif({ width: 1, height: 1, frames: [{ delayMs: 100, rgba: new Uint8Array([1, 2, 3, 255]) }] });
        const trim = await win.compositorRust.calculateTrimRect(new Uint8Array([1, 2, 3, 255]), 1, 1, 0);
        assert.equal(trim.width, 1);
        const bgRemoved = await win.compositorRust.removeBackground(new Uint8Array([1, 2, 3, 255]), 1, 1);
        assert.deepEqual([...bgRemoved], [1, 2, 3, 0]);

        for (const c of calls) {
            if (c.cmd.endsWith('_raw') && c.payload instanceof Uint8Array) {
                assert.ok(c.payload.length >= 4, `${c.cmd} sends raw Uint8Array binary packet`);
            }
        }
    });
});
