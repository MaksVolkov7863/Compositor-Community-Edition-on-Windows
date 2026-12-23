// One ordered stream per tab. Rust owns immutable revisions; the active
// editor keeps only the current tile cache and unacknowledged writes.
(function (root) {
    const modes = ['Normal', 'Multiply', 'Screen', 'Overlay', 'Darken', 'Lighten',
        'Color Dodge', 'Color Burn', 'Difference', 'Soft Light', 'Hard Light', 'Exclusion'];
    let sequence = 0;
    function tilesOf(snapshot) {
        return snapshot.layers.flatMap(layer => layer.tiles.concat(layer.maskTiles));
    }

    function describe(snapshot) {
        const planes = [];
        const groups = new Map(snapshot.layers.map(l => [l.id, l]));
        const reasons = new Set();
        const scene = [];
        for (const l of snapshot.layers) {
            function plane(tiles) {
                if (!tiles.length) return null;
                return planes.push({ width: l.width, height: l.height, tiles: tiles.map(t => t.key) }) - 1;
            }
            const pixels = plane(l.tiles);
            const mask = plane(l.maskTiles);
            if (!l.visible || l.isGroup) continue;
            const visited = new Set([l.id]);
            let opacity = l.opacity ?? 1;
            let parent = groups.get(l.parentId);
            while (parent) {
                if (visited.has(parent.id)) throw new Error('Circular layer group');
                visited.add(parent.id);
                if (!parent.visible) opacity = 0;
                opacity *= parent.opacity ?? 1;
                parent = groups.get(parent.parentId);
            }
            if (!opacity) continue;
            const p = l.maskPlacement;
            const offset = [l.x, l.y];
            const maskOffset = p?.origin ?? (p ? [p.x, p.y] : offset);
            const mode = modes.indexOf(l.blendMode);
            if (pixels === null) reasons.add('empty');
            if (l.rotation) reasons.add('rotation');
            if (l.flipX || l.flipY) reasons.add('flip');
            if (l.isFilterLayer) reasons.add('filterLayer');
            if (l.adjustment) reasons.add('adjustment');
            if (l.maskSourceId) reasons.add('clipping');
            if (l.movie) reasons.add('movie');
            if (l.gif) reasons.add('gif');
            if (mode < 0) reasons.add('blendMode');
            if (Object.values(l.effects || {}).some(f => f && f.enabled !== false)) reasons.add('effects');
            if (p?.rotation || p?.flipX || p?.flipY || (p?.size && (p.size[0] !== l.width || p.size[1] !== l.height))) {
                reasons.add('maskTransform');
            }
            if (!offset.every(Number.isInteger) || !Array.isArray(maskOffset) || !maskOffset.every(Number.isInteger)) {
                reasons.add('fractionalOffset');
            }
            scene.push({ pixels, mask: l.maskEnabled ? mask : null, offset,
                mask_offset: maskOffset, mode, opacity: Math.max(0, Math.min(1, opacity)) });
        }
        const reasonList = [...reasons];
        return { planes, scene: reasonList.length === 0 ? scene : null, fallbackReason: reasonList.join(', ') || null };
    }

    class NativeRaster {
        constructor(invoke) {
            this.invoke = invoke;
            this.doc = ++sequence;
            this.queue = Promise.resolve();
            this.known = new Set();
        }

        commit(engine, snapshot) {
            const id = ++sequence;
            snapshot.revision = id;
            const history = engine.history;
            const tiles = tilesOf(snapshot);
            for (const tile of tiles) {
                if (tile.key) continue;
                tile.key = ++sequence;
                tile.width = tile.image.width;
                tile.height = tile.image.height;
            }
            const { planes, scene, fallbackReason } = describe(snapshot);
            if (!scene) {
                engine.renderBackend = null;
                engine.renderFallbackReason = fallbackReason;
            }
            const retain = history.map(s => s.revision).filter(n => n !== id);
            this.queue = this.queue.then(async () => {
                if (this.closed) return;
                const changed = tiles.filter(t => !this.known.has(t.key));
                const uploads = changed.map(t => [t.key, t.bytes]);
                const header = new TextEncoder().encode(JSON.stringify([this.doc, {
                    id, width: snapshot.width, height: snapshot.height, planes, scene, retain, uploads
                }]));
                const packet = new Uint8Array(4 + header.length + changed.reduce((n,t) => n + t.bytes, 0));
                new DataView(packet.buffer).setUint32(0, header.length, true);
                packet.set(header, 4);
                let start = 4 + header.length;
                for (const tile of changed) {
                    packet.set(tile.image.data, start);
                    start += tile.bytes;
                }
                await this.invoke('raster_commit', packet);
                this.known = new Set(tiles.map(t => t.key));
                snapshot.stored = true;
                if (this.closed || engine.nativeRaster !== this || engine.history[engine.historyIndex] !== snapshot) return;
                this.evict(engine, snapshot);
                if (scene && !engine.isMaskAlone && !engine.interactiveSession && !engine.isInteracting) {
                    this.present(engine, snapshot);
                }
            }).catch(error => {
                this.known.clear();
                engine.renderBackend = null;
                engine.renderFallbackReason = 'ipc-error';
                engine.notifyStatus('Native snapshot unavailable. Retaining local pixels. ' + error);
            });
        }

        evict(engine, current) {
            const pinned = new Set(tilesOf(current));
            for (const s of engine.history) {
                if (!s.stored) for (const t of tilesOf(s)) pinned.add(t);
            }
            for (const s of engine.history) {
                if (s !== current && s.stored) {
                    for (const tile of tilesOf(s)) if (!pinned.has(tile)) tile.image = null;
                }
            }
        }

        async present(engine, snapshot) {
            const serial = engine.paintSerial;
            const {width, height} = snapshot;
            try {
                const data = await this.invoke('raster_read', { doc: this.doc, id: snapshot.revision, composite: true });
                if (this.closed || engine.nativeRaster !== this || serial !== engine.paintSerial ||
                    engine.history[engine.historyIndex] !== snapshot || engine.isInteracting ||
                    engine.isMaskAlone || engine.interactiveSession || engine.width !== width || engine.height !== height) return;
                const bytes = new Uint8ClampedArray(data);
                if (bytes.length !== width * height * 4 + 1) throw new Error('Invalid frame size');
                engine.ctx.putImageData(new ImageData(bytes.subarray(0, -1), width, height), 0, 0);
                engine.renderBackend = bytes.at(-1) ? 'Rust · wgpu' : 'Rust · CPU';
                engine.renderFallbackReason = null;
                engine.notifyUI?.();
            } catch (error) {
                engine.renderBackend = null;
                engine.renderFallbackReason = 'render-error';
                engine.notifyStatus('Using canvas preview. ' + error);
            }
        }

        async load(engine, snapshot) {
            const data = await this.invoke('raster_read', { doc: this.doc, id: snapshot.revision, composite: false });
            const bytes = new Uint8ClampedArray(data);
            const tiles = tilesOf(snapshot);
            if (bytes.length !== tiles.reduce((n, t) => n + t.bytes, 0)) throw new Error('Incomplete history revision');
            let offset = 0;
            for (const tile of tiles) {
                if (!tile.image) {
                    const image = engine.ctx.createImageData(tile.width, tile.height);
                    image.data.set(bytes.subarray(offset, offset + tile.bytes));
                    tile.image = image;
                }
                offset += tile.bytes;
            }
        }

        close() {
            this.closed = true;
            return this.queue.then(() => this.invoke('raster_close', { doc: this.doc })).catch(console.error);
        }
    }
    root.NativeRaster = NativeRaster;
    if (typeof module !== 'undefined') module.exports = NativeRaster;
})(globalThis);
