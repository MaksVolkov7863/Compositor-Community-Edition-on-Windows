/**
 * Original pixels of a scaled layer.
 *
 * The editor works on canvases of the layer's displayed size. When a layer is shown smaller
 * (or larger) than its image, the image itself is kept here so that saving writes it back
 * untouched and further scaling starts from it instead of from an already scaled copy.
 *
 * A source is only valid while the canvas still holds exactly the pixels that were drawn from
 * it. Edits either run on the source itself and are shown on the canvas afterwards
 * (`pixels` + `edited` + `show`, or `patches` for strokes that touch it bit by bit), or are made
 * on the canvas and carried up into the source, where they replace only the pixels that
 * changed (`carry`).
 *
 * Sources are immutable, so layers, their copies and history steps can share one. A loaded
 * source holds an `image`; an edited one holds 256px `tiles` and shares the untouched ones
 * with the source it came from, which keeps undo steps small.
 */
(function (root) {
    const ROWS = 1024;
    const TILE = 256;
    // Above this an edit is made at the displayed size and carried up instead
    const MAX_EDIT_PIXELS = 64 * 1024 * 1024;

    function fingerprint(canvas) {
        const ctx = canvas.getContext('2d', { willReadFrequently: true });
        let a = 0x811c9dc5, b = 0x9e3779b9;
        for (let y = 0; y < canvas.height; y += ROWS) {
            const { data } = ctx.getImageData(0, y, canvas.width, Math.min(ROWS, canvas.height - y));
            const px = new Uint32Array(data.buffer, data.byteOffset, data.length >> 2);
            for (let i = 0; i < px.length; i++) {
                a = Math.imul(a ^ px[i], 0x01000193);
                b = Math.imul(b ^ px[i], 0x85ebca6b);
                b ^= b >>> 13;
            }
        }
        return `${canvas.width}x${canvas.height}:${a >>> 0}:${b >>> 0}`;
    }

    function imageSize(image) {
        return { width: image.naturalWidth || image.width, height: image.naturalHeight || image.height };
    }

    // Bit depth lives in byte 24 of a PNG
    function isDeepPng(png) {
        if (!png) return false;
        try { return atob(png.slice(0, 36)).charCodeAt(24) === 16; } catch (_) { return false; }
    }

    function draw(canvas, image) {
        const ctx = canvas.getContext('2d', { willReadFrequently: true });
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = 'high';
        ctx.clearRect(0, 0, canvas.width, canvas.height);
        ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
        return ctx;
    }

    // Holds no more than the canvas itself does
    function redundant(canvas, width, height, png, keepExact) {
        return width === canvas.width && height === canvas.height && !(png && (keepExact || isDeepPng(png)));
    }

    /**
     * Draws `image` over the whole canvas. Returns its context and the source to remember,
     * or null when the canvas already holds everything the image does.
     * `keepExact` keeps the file even at the same size (a mask's grayscale PNG).
     */
    function place(canvas, image, png = null, keepExact = false) {
        const ctx = draw(canvas, image);
        const { width, height } = imageSize(image);
        if (redundant(canvas, width, height, png, keepExact)) return { ctx, source: null };
        return { ctx, source: { image, width, height, png, keepExact, fingerprint: fingerprint(canvas) } };
    }

    function valid(canvas, source) {
        return canvas && source && fingerprint(canvas) === source.fingerprint ? source : null;
    }

    /**
     * The source for a canvas rebuilt from a history step. Browsers may round semi-transparent
     * pixels when they are written back, so the match is taken anew from the rebuilt canvas.
     */
    function restored(canvas, source) {
        return canvas && source ? { ...source, fingerprint: fingerprint(canvas) } : null;
    }

    /** Whether two sources hold the same pixels (their fingerprints may differ after undo). */
    function same(a, b) {
        return !!a && !!b && (a.image || a.tiles) === (b.image || b.tiles);
    }

    function imageOf(source) {
        if (source.image) return source.image;
        const canvas = source.createCanvas(source.width, source.height);
        const ctx = canvas.getContext('2d', { willReadFrequently: true });
        for (const tile of source.tiles) ctx.putImageData(tile.image, tile.x, tile.y);
        return canvas;
    }

    /** Draws a source over the whole canvas and returns the source to remember for it. */
    function show(canvas, source) {
        draw(canvas, imageOf(source));
        if (redundant(canvas, source.width, source.height, source.png, source.keepExact)) return null;
        return { ...source, fingerprint: fingerprint(canvas) };
    }

    /** The same picture at another size. */
    function resized(source, width, height, createCanvas) {
        const image = createCanvas(width, height);
        draw(image, imageOf(source));
        return { image, width, height, png: null, keepExact: false, fingerprint: source.fingerprint };
    }

    /**
     * The source with one scale for both axes against a canvas of `w`x`h`, so that a round brush
     * stays round on a stretched layer. The axis with less detail is enlarged, nothing is lost.
     * Null when that would be too large.
     */
    function even(source, w, h, createCanvas) {
        const sx = source.width / w, sy = source.height / h, scale = Math.max(sx, sy);
        if (Math.min(sx, sy) >= 1 && Math.abs(sx / sy - 1) <= 0.02) return source;
        if (scale * scale * w * h > MAX_EDIT_PIXELS) return null;
        return resized(source, Math.round(w * scale), Math.round(h * scale), createCanvas);
    }

    // The valid source if it holds more than the canvas, with at least the canvas's detail on both axes
    function larger(canvas, source, createCanvas) {
        if (!canvas || !source || (source.width <= canvas.width && source.height <= canvas.height)) return null;
        const found = valid(canvas, source);
        if (!found || (source.width >= canvas.width && source.height >= canvas.height)) return found;
        return even(found, canvas.width, canvas.height, createCanvas);
    }

    /** The source to run an edit on, or null when the canvas has all the detail there is. */
    function editable(canvas, source, createCanvas) {
        if (source && source.width * source.height > MAX_EDIT_PIXELS) return null;
        return larger(canvas, source, createCanvas);
    }

    /** A fresh RGBA copy of a source's pixels. */
    function pixels(source, createCanvas) {
        const { width, height } = source;
        if (!source.tiles) {
            const canvas = createCanvas(width, height);
            return draw(canvas, source.image).getImageData(0, 0, width, height).data;
        }
        const out = new Uint8ClampedArray(width * height * 4);
        for (const { x, y, image } of source.tiles) {
            for (let row = 0; row < image.height; row++) {
                out.set(image.data.subarray(row * image.width * 4, (row + 1) * image.width * 4), ((y + row) * width + x) * 4);
            }
        }
        return out;
    }

    function samePixels(a, b) {
        const x = new Uint32Array(a.buffer, a.byteOffset, a.length >> 2);
        const y = new Uint32Array(b.buffer, b.byteOffset, b.length >> 2);
        for (let i = 0; i < x.length; i++) if (x[i] !== y[i]) return false;
        return x.length === y.length;
    }

    function withTiles(tiles, width, height, createCanvas) {
        return { tiles, width, height, png: null, keepExact: false, fingerprint: null, createCanvas };
    }

    /** The source that replaces `from` after an edit produced `data` (RGBA at its size). */
    function edited(from, data, createCanvas) {
        const { width, height } = from;
        const ctx = createCanvas(1, 1).getContext('2d');
        const tiles = [];
        for (let y = 0; y < height; y += TILE) {
            for (let x = 0; x < width; x += TILE) {
                const image = ctx.createImageData(Math.min(TILE, width - x), Math.min(TILE, height - y));
                for (let row = 0; row < image.height; row++) {
                    const start = ((y + row) * width + x) * 4;
                    image.data.set(data.subarray(start, start + image.width * 4), row * image.width * 4);
                }
                const old = from.tiles?.[tiles.length];
                tiles.push(old && samePixels(old.image.data, image.data)
                    ? old : { x, y, image, bytes: image.data.byteLength });
            }
        }
        return withTiles(tiles, width, height, createCanvas);
    }

    function cut(image, x, y, w, h, createCanvas) {
        const ctx = createCanvas(w, h).getContext('2d', { willReadFrequently: true });
        ctx.drawImage(image, x, y, w, h, 0, 0, w, h);
        return ctx.getImageData(0, 0, w, h);
    }

    function split(source, createCanvas, loaded = null) {
        if (source.tiles) return source.tiles;
        const tiles = [];
        for (let y = 0; y < source.height; y += TILE) {
            for (let x = 0; x < source.width; x += TILE) {
                const w = Math.min(TILE, source.width - x), h = Math.min(TILE, source.height - y);
                const image = loaded?.get(tiles.length) || cut(source.image, x, y, w, h, createCanvas);
                tiles.push({ x, y, image, bytes: image.data.byteLength });
            }
        }
        return tiles;
    }

    /**
     * Carries an edit made on the canvas up into its source: pixels the edit changed are
     * enlarged into the source, all others keep their full detail. `before` and `after` are
     * the canvas's 256px tiles, which are the same object where nothing changed.
     */
    function carry(canvas, source, before, after, createCanvas) {
        const w = canvas.width, h = canvas.height;
        // A source with less detail than the canvas would lose the edit's own
        if (source.width <= w && source.height <= h) return null;
        if (source.width < w || source.height < h) source = even(source, w, h, createCanvas);
        if (!source) return null;
        const { width, height } = source;
        if (!before || before.length !== after.length) return null;

        const changed = new Uint8Array(w * h);
        const columns = Math.ceil(w / TILE);
        const dirty = after.map((tile, i) => {
            const old = before[i];
            if (old === tile) return false;
            const { data, width: tw, height: th } = tile.image;
            if (old.x !== tile.x || old.y !== tile.y || (old.image && old.image.width !== tw)) return null;
            const a = new Uint32Array(data.buffer, data.byteOffset, data.length >> 2);
            const b = old.image && new Uint32Array(old.image.data.buffer, old.image.data.byteOffset, a.length);
            for (let j = 0; j < a.length; j++) {
                if (!b || a[j] !== b[j]) changed[(tile.y + (j / tw | 0)) * w + tile.x + j % tw] = 1;
            }
            return true;
        });
        if (dirty.includes(null)) return null;

        const now = canvas.getContext('2d', { willReadFrequently: true }).getImageData(0, 0, w, h).data;
        const kx = w / width, ky = h / height;
        const clamp = (v, max) => v < 0 ? 0 : v > max ? max : v;
        const ctx = createCanvas(1, 1).getContext('2d');
        const tiles = split(source, createCanvas).map(tile => {
            const { x, y, image } = tile;
            const c0 = clamp(Math.floor(x * kx) - 1, w - 1) / TILE | 0;
            const c1 = clamp(Math.ceil((x + image.width) * kx) + 1, w - 1) / TILE | 0;
            const r0 = clamp(Math.floor(y * ky) - 1, h - 1) / TILE | 0;
            const r1 = clamp(Math.ceil((y + image.height) * ky) + 1, h - 1) / TILE | 0;
            let touched = false;
            for (let r = r0; r <= r1; r++) for (let c = c0; c <= c1; c++) touched ||= dirty[r * columns + c];
            if (!touched) return tile;

            const next = ctx.createImageData(image.width, image.height);
            const d = next.data;
            d.set(image.data);
            touched = false;
            for (let py = 0; py < image.height; py++) {
                const v = (y + py + 0.5) * ky - 0.5, fy = Math.floor(v), ty = v - fy;
                const y0 = clamp(fy, h - 1) * w, y1 = clamp(fy + 1, h - 1) * w;
                for (let px = 0; px < image.width; px++) {
                    const u = (x + px + 0.5) * kx - 0.5, fx = Math.floor(u), tx = u - fx;
                    const x0 = clamp(fx, w - 1), x1 = clamp(fx + 1, w - 1);
                    const p00 = y0 + x0, p10 = y0 + x1, p01 = y1 + x0, p11 = y1 + x1;
                    if (!(changed[p00] | changed[p10] | changed[p01] | changed[p11])) continue;
                    // Only the changed neighbours count: the others belong to the source's own detail
                    const w00 = changed[p00] * (1 - tx) * (1 - ty), w10 = changed[p10] * tx * (1 - ty);
                    const w01 = changed[p01] * (1 - tx) * ty, w11 = changed[p11] * tx * ty;
                    const weight = w00 + w10 + w01 + w11;
                    if (weight <= 0) continue;
                    touched = true;
                    const a00 = w00 * now[p00 * 4 + 3], a10 = w10 * now[p10 * 4 + 3];
                    const a01 = w01 * now[p01 * 4 + 3], a11 = w11 * now[p11 * 4 + 3];
                    const i = (py * image.width + px) * 4;
                    const keep = (1 - weight) * d[i + 3];
                    const alpha = a00 + a10 + a01 + a11 + keep;
                    for (let k = 0; k < 3; k++) {
                        d[i + k] = alpha > 0 ? (now[p00 * 4 + k] * a00 + now[p10 * 4 + k] * a10 +
                            now[p01 * 4 + k] * a01 + now[p11 * 4 + k] * a11 + d[i + k] * keep) / alpha : 0;
                    }
                    d[i + 3] = alpha;
                }
            }
            return touched ? { x, y, image: next, bytes: d.byteLength } : tile;
        });
        return { ...withTiles(tiles, width, height, createCanvas), fingerprint: fingerprint(canvas) };
    }

    /**
     * Access to a layer's pixels by area, for strokes that change them bit by bit: on the larger
     * original if there is one (`isOriginal`), with the canvas kept up to date, else on the canvas.
     * `even` asks for one scale on both axes. `before` reads the pixels as they were at the start
     * and needs `keepBefore`. `finish` returns the source that holds the result.
     */
    function patches(canvas, source, createCanvas, { even: evenly = false, keepBefore = false } = {}) {
        let base = larger(canvas, source, createCanvas);
        if (base && evenly) base = even(base, canvas.width, canvas.height, createCanvas);
        const { width, height } = base || canvas;
        const sx = width / canvas.width, sy = height / canvas.height;
        const ctx = canvas.getContext('2d', { willReadFrequently: true });

        const clip = (x0, y0, x1, y1) => {
            const x = Math.max(0, Math.floor(x0)), y = Math.max(0, Math.floor(y0));
            const w = Math.min(width, Math.ceil(x1)) - x, h = Math.min(height, Math.ceil(y1)) - y;
            return w > 0 && h > 0 ? { x, y, width: w, height: h } : null;
        };

        if (!base) {
            let start = null;
            if (keepBefore) {
                start = createCanvas(width, height).getContext('2d', { willReadFrequently: true });
                start.drawImage(canvas, 0, 0);
            }
            return {
                width, height, sx, sy, clip, isOriginal: false,
                read: a => ctx.getImageData(a.x, a.y, a.width, a.height),
                before: a => start.getImageData(a.x, a.y, a.width, a.height),
                write: (a, image) => ctx.putImageData(image, a.x, a.y),
                finish: () => null
            };
        }

        const columns = Math.ceil(width / TILE);
        const blank = createCanvas(1, 1).getContext('2d');
        const loaded = new Map(), changed = new Map();
        const original = index => {
            if (base.tiles) return base.tiles[index].image;
            if (!loaded.has(index)) {
                const x = index % columns * TILE, y = Math.floor(index / columns) * TILE;
                loaded.set(index, cut(base.image, x, y, Math.min(TILE, width - x), Math.min(TILE, height - y), createCanvas));
            }
            return loaded.get(index);
        };
        // Calls `row` for every run of pixels an area shares with a tile: tile, offsets into both, length
        const each = (a, row) => {
            const x1 = Math.min(width, a.x + a.width), y1 = Math.min(height, a.y + a.height);
            for (let y = Math.max(0, a.y); y < y1; y++) {
                const ty = Math.floor(y / TILE);
                for (let x = Math.max(0, a.x); x < x1;) {
                    const tx = Math.floor(x / TILE);
                    const w = Math.min(TILE, width - tx * TILE), end = Math.min(x1, tx * TILE + w);
                    row(ty * columns + tx, ((y - ty * TILE) * w + x - tx * TILE) * 4, ((y - a.y) * a.width + x - a.x) * 4, (end - x) * 4);
                    x = end;
                }
            }
        };
        const collect = (a, tileOf) => {
            const image = blank.createImageData(a.width, a.height);
            each(a, (index, from, to, length) => image.data.set(tileOf(index).data.subarray(from, from + length), to));
            return image;
        };
        const read = a => collect(a, index => changed.get(index) || original(index));

        // Redraws the part of the canvas that shows an area
        const refresh = a => {
            const x0 = Math.max(0, Math.floor(a.x / sx) - 1), y0 = Math.max(0, Math.floor(a.y / sy) - 1);
            const x1 = Math.min(canvas.width, Math.ceil((a.x + a.width) / sx) + 1);
            const y1 = Math.min(canvas.height, Math.ceil((a.y + a.height) / sy) + 1);
            const from = clip((x0 - 2) * sx, (y0 - 2) * sy, (x1 + 2) * sx, (y1 + 2) * sy);
            const part = createCanvas(from.width, from.height);
            part.getContext('2d').putImageData(read(from), 0, 0);
            ctx.save();
            ctx.imageSmoothingEnabled = true;
            ctx.imageSmoothingQuality = 'high';
            ctx.clearRect(x0, y0, x1 - x0, y1 - y0);
            ctx.drawImage(part, x0 * sx - from.x, y0 * sy - from.y, (x1 - x0) * sx, (y1 - y0) * sy, x0, y0, x1 - x0, y1 - y0);
            ctx.restore();
        };

        return {
            width, height, sx, sy, clip, isOriginal: true, read,
            before: a => collect(a, original),
            write(a, image) {
                each(a, (index, to, from, length) => {
                    if (!changed.has(index)) {
                        const old = original(index), copy = blank.createImageData(old.width, old.height);
                        copy.data.set(old.data);
                        changed.set(index, copy);
                    }
                    changed.get(index).data.set(image.data.subarray(from, from + length), to);
                });
                refresh(a);
            },
            finish() {
                if (!changed.size) return base;
                const tiles = split(base, createCanvas, loaded).map((tile, index) => changed.has(index)
                    ? { x: tile.x, y: tile.y, image: changed.get(index), bytes: tile.bytes } : tile);
                return withTiles(tiles, width, height, createCanvas);
            }
        };
    }

    /** Scales a layer's pixels and mask to a new size, always from the originals. */
    function resample(layer, width, height, createCanvas) {
        const scale = (canvas, source) => {
            const from = valid(canvas, source);
            const next = createCanvas(width, height);
            return { canvas: next, source: from ? show(next, from) : place(next, canvas).source };
        };
        const context = canvas => canvas.getContext('2d', { willReadFrequently: true });
        // The frame on the canvas is scaled as the layer's own pixels, the others one by one
        const { frames = [], activeFrame = 0 } = layer.gif || {};
        frames.forEach((frame, i) => {
            if (i === activeFrame && layer.canvas) return;
            const canvas = createCanvas(layer.width, layer.height);
            const next = scale(canvas, putFrame(canvas, frame));
            frame.rgba = context(next.canvas).getImageData(0, 0, width, height).data;
            frame.source = next.source;
        });
        if (layer.canvas) {
            const next = scale(layer.canvas, layer.pixelSource);
            layer.canvas = next.canvas;
            layer.ctx = context(next.canvas);
            layer.pixelSource = next.source;
        }
        if (layer.maskCanvas) {
            const next = scale(layer.maskCanvas, layer.maskPixelSource);
            layer.maskCanvas = next.canvas;
            layer.maskCtx = context(next.canvas);
            layer.maskPixelSource = next.source;
        }
        layer.width = width;
        layer.height = height;
        if (frames[activeFrame] && layer.canvas) keepFrame(layer);
    }

    /** Puts a GIF frame on a canvas of the layer's size and returns the frame's source for it. */
    function putFrame(canvas, frame) {
        const ctx = canvas.getContext('2d', { willReadFrequently: true });
        const image = ctx.createImageData(canvas.width, canvas.height);
        if (frame.rgba.length !== image.data.length) throw new Error('GIF frame dimensions changed');
        image.data.set(frame.rgba);
        ctx.putImageData(image, 0, 0);
        return restored(canvas, frame.source);
    }

    /** Stores the pixels on the layer's canvas as its active GIF frame. */
    function keepFrame(layer) {
        const frame = layer.gif.frames[layer.gif.activeFrame];
        // A new array each time: history steps share the old one
        frame.rgba = layer.ctx.getImageData(0, 0, layer.width, layer.height).data;
        frame.source = valid(layer.canvas, layer.pixelSource);
    }

    function encode(canvas) {
        return canvas.toDataURL('image/png').replace(/^data:image\/png;base64,/, '');
    }

    /**
     * Turns a mask picture into the mask the editor works with: white, with the coverage in the
     * alpha channel. The Mac stores coverage as gray (white reveals); older files from here
     * stored it as alpha already, and can be told by having any transparency.
     */
    function maskCoverage(image, createCanvas) {
        const { width, height } = imageSize(image);
        const canvas = createCanvas(width, height);
        const ctx = draw(canvas, image);
        const picture = ctx.getImageData(0, 0, width, height);
        const d = picture.data;
        let transparent = false;
        for (let i = 3; i < d.length && !transparent; i += 4) transparent = d[i] < 255;
        for (let i = 0; i < d.length; i += 4) {
            if (!transparent) d[i + 3] = Math.round(0.299 * d[i] + 0.587 * d[i + 1] + 0.114 * d[i + 2]);
            d[i] = d[i + 1] = d[i + 2] = 255;
        }
        ctx.putImageData(picture, 0, 0);
        return canvas;
    }

    // The other way round, for the file
    function maskPicture(canvas, createCanvas) {
        const { width, height } = canvas;
        const next = createCanvas(width, height);
        const picture = canvas.getContext('2d', { willReadFrequently: true }).getImageData(0, 0, width, height);
        const d = picture.data;
        for (let i = 0; i < d.length; i += 4) {
            d[i] = d[i + 1] = d[i + 2] = d[i + 3];
            d[i + 3] = 255;
        }
        next.getContext('2d').putImageData(picture, 0, 0);
        return next;
    }

    /** What a file needs for a canvas: a ready PNG (base64) or the canvas to encode. */
    function toEncode(canvas, source, isMask, createCanvas) {
        const original = valid(canvas, source);
        if (original?.png) return original.png;
        const image = original ? imageOf(original) : canvas;
        const drawable = typeof image.getContext === 'function' ? image : canvas;
        return isMask && typeof drawable.getContext === 'function' ? maskPicture(drawable, createCanvas) : drawable;
    }

    /** PNG (base64) to save for a canvas: the original when it is still what the canvas shows. */
    function png(canvas, source, isMask = false, createCanvas = null) {
        const surface = toEncode(canvas, source, isMask, createCanvas);
        return typeof surface === 'string' ? surface : encode(surface);
    }

    const LayerSource = {
        fingerprint, place, valid, restored, same, imageOf, show, resized, even, editable, pixels, edited, patches, carry,
        resample, putFrame, keepFrame, maskCoverage, toEncode, png
    };
    root.LayerSource = LayerSource;
    root.CompositorEngineModules = root.CompositorEngineModules || {};
    root.CompositorEngineModules.LayerSource = LayerSource;
    if (typeof module !== 'undefined') module.exports = LayerSource;
})(typeof globalThis !== 'undefined' ? globalThis : this);
