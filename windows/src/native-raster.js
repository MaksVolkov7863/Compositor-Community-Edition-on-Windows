// One ordered stream per tab. Rust owns immutable revisions, COW plane mutations,
// and full CPU + band-sliced wgpu compositing; the editor skips redundant Canvas 2D
// compositing whenever Rust can present the scene natively.
(function (root) {
    const modes = [
        'Normal', 'Multiply', 'Screen', 'Overlay', 'Darken', 'Lighten',
        'Color Dodge', 'Color Burn', 'Difference', 'Soft Light', 'Hard Light', 'Exclusion',
        'Hue', 'Saturation', 'Color', 'Luminosity'
    ];
    let sequence = 0;

    function tilesOf(snapshot) {
        return snapshot.layers.flatMap(layer => layer.tiles.concat(layer.maskTiles));
    }

    function effectsOf(effects, fillOpacity) {
        let colorOverlay = null;
        let complex = null;
        const hasFillOpacity = fillOpacity !== undefined && fillOpacity !== null && Math.abs(Number(fillOpacity) - 1.0) > 1e-4;
        if (effects && typeof effects === 'object') {
            for (const [name, cfg] of Object.entries(effects)) {
                if (!cfg || cfg.enabled === false) continue;
                if (name === 'colorOverlay' && (!cfg.blendMode || cfg.blendMode === 'Normal')) {
                    colorOverlay = [
                        cfg.red !== undefined ? Number(cfg.red) : 1.0,
                        cfg.green !== undefined ? Number(cfg.green) : 0.0,
                        cfg.blue !== undefined ? Number(cfg.blue) : 0.0,
                        cfg.opacity !== undefined ? Number(cfg.opacity) : 1.0
                    ];
                } else {
                    if (!complex) complex = {};
                    if (name === 'outerGlow') {
                        complex.outerGlow = {
                            size: Number(cfg.size) || 0,
                            red: cfg.red !== undefined ? Number(cfg.red) : 1.0,
                            green: cfg.green !== undefined ? Number(cfg.green) : 1.0,
                            blue: cfg.blue !== undefined ? Number(cfg.blue) : 1.0,
                            opacity: cfg.opacity !== undefined ? Number(cfg.opacity) : 0.75,
                            enabled: true
                        };
                    } else if (name === 'innerGlow') {
                        complex.innerGlow = {
                            size: Number(cfg.size) || 0,
                            red: cfg.red !== undefined ? Number(cfg.red) : 1.0,
                            green: cfg.green !== undefined ? Number(cfg.green) : 1.0,
                            blue: cfg.blue !== undefined ? Number(cfg.blue) : 1.0,
                            opacity: cfg.opacity !== undefined ? Number(cfg.opacity) : 0.75,
                            enabled: true
                        };
                    } else if (name === 'stroke') {
                        complex.stroke = {
                            size: Number(cfg.size) || 0,
                            red: cfg.red !== undefined ? Number(cfg.red) : 0.0,
                            green: cfg.green !== undefined ? Number(cfg.green) : 0.0,
                            blue: cfg.blue !== undefined ? Number(cfg.blue) : 0.0,
                            opacity: cfg.opacity !== undefined ? Number(cfg.opacity) : 1.0,
                            inside: Boolean(cfg.inside),
                            enabled: true
                        };
                    } else if (name === 'dropShadow') {
                        complex.dropShadow = {
                            angle: Number.isFinite(cfg.angle) ? cfg.angle : 90,
                            distance: Number(cfg.distance) || 0,
                            blur: Number(cfg.blur) || 0,
                            red: cfg.red !== undefined ? Number(cfg.red) : 0.0,
                            green: cfg.green !== undefined ? Number(cfg.green) : 0.0,
                            blue: cfg.blue !== undefined ? Number(cfg.blue) : 0.0,
                            opacity: cfg.opacity !== undefined ? Number(cfg.opacity) : 0.75,
                            enabled: true
                        };
                    } else if (name === 'innerShadow') {
                        complex.innerShadow = {
                            angle: Number.isFinite(cfg.angle) ? cfg.angle : 90,
                            distance: Number(cfg.distance) || 0,
                            blur: Number(cfg.blur) || 0,
                            red: cfg.red !== undefined ? Number(cfg.red) : 0.0,
                            green: cfg.green !== undefined ? Number(cfg.green) : 0.0,
                            blue: cfg.blue !== undefined ? Number(cfg.blue) : 0.0,
                            opacity: cfg.opacity !== undefined ? Number(cfg.opacity) : 0.75,
                            enabled: true
                        };
                    } else if (name === 'colorOverlay') {
                        complex.colorOverlay = {
                            red: cfg.red !== undefined ? Number(cfg.red) : 1.0,
                            green: cfg.green !== undefined ? Number(cfg.green) : 0.0,
                            blue: cfg.blue !== undefined ? Number(cfg.blue) : 0.0,
                            opacity: cfg.opacity !== undefined ? Number(cfg.opacity) : 1.0,
                            enabled: true
                        };
                    }
                }
            }
        }
        if (hasFillOpacity) {
            if (!complex) complex = {};
            complex.fillOpacity = Math.max(0, Math.min(1, Number(fillOpacity)));
        }
        if (complex && colorOverlay) {
            complex.colorOverlay = {
                red: colorOverlay[0],
                green: colorOverlay[1],
                blue: colorOverlay[2],
                opacity: colorOverlay[3],
                enabled: true
            };
            colorOverlay = null;
        }
        return { colorOverlay, effects: complex };
    }

    function filterOpOf(layer) {
        if (layer.isFilterLayer && layer.filterLayerSettings && layer.filterLayerSettings.kind) {
            return {
                kind: String(layer.filterLayerSettings.kind),
                params: layer.filterLayerSettings.params || {}
            };
        }
        if (layer.adjustment && layer.adjustment.kind) {
            const { kind, ...params } = layer.adjustment;
            return { kind: String(kind), params };
        }
        return null;
    }

    function describe(snapshot) {
        const planes = [];
        const groups = new Map(snapshot.layers.map(l => [l.id, l]));
        const sceneIndexByLayerId = new Map();
        const reasons = new Set();
        const scene = [];
        for (const l of snapshot.layers) {
            function plane(tiles) {
                if (!tiles || !tiles.length) return null;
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
            const offset = [Number(l.x) || 0, Number(l.y) || 0];
            const maskOffset = p?.origin
                ? [Number(p.origin[0]) || 0, Number(p.origin[1]) || 0]
                : (p ? [Number(p.x) || 0, Number(p.y) || 0] : offset);
            const maskSize = (p?.size && Array.isArray(p.size) && p.size.length === 2)
                ? [Number(p.size[0]) || l.width, Number(p.size[1]) || l.height]
                : null;
            const mode = modes.indexOf(l.blendMode || 'Normal');
            const filterOp = filterOpOf(l);

            if (pixels === null && !filterOp) reasons.add('empty');
            if (mode < 0) reasons.add('blendMode');

            const fx = effectsOf(l.effects, l.fillOpacity);

            let clipTo = null;
            if (l.maskSourceId) {
                if (sceneIndexByLayerId.has(l.maskSourceId)) {
                    clipTo = sceneIndexByLayerId.get(l.maskSourceId);
                } else {
                    reasons.add('clipping');
                }
            }

            const sceneIdx = scene.length;
            sceneIndexByLayerId.set(l.id, sceneIdx);
            scene.push({
                pixels: pixels === null ? 0 : pixels,
                mask: l.maskEnabled ? mask : null,
                offset,
                mask_offset: maskOffset,
                mode: Math.max(0, mode),
                opacity: Math.max(0, Math.min(1, opacity)),
                rotation_deg: Number(l.rotation) || 0,
                flip_x: Boolean(l.flipX),
                flip_y: Boolean(l.flipY),
                mask_size: maskSize,
                mask_rotation_deg: Number(p?.rotation) || 0,
                mask_flip_x: Boolean(p?.flipX),
                mask_flip_y: Boolean(p?.flipY),
                clip_to: clipTo,
                color_overlay: fx.colorOverlay,
                effects: fx.effects,
                filter_op: filterOp
            });
        }
        const reasonList = [...reasons];
        return { planes, scene: reasonList.length === 0 ? scene : null, fallbackReason: reasonList.join(', ') || null };
    }

    function planesSignature(planes) {
        return planes.map(p => `${p.width}x${p.height}:${p.tiles.join(',')}`).join('|');
    }

    class NativeRaster {
        constructor(invoke) {
            this.invoke = invoke;
            this.doc = ++sequence;
            this.queue = Promise.resolve();
            this.known = new Set();
            this.lastRevisionId = null;
            this.lastPlanesSig = null;
            this.lastSceneSupported = false;
            this.lastErrorFallback = false;
        }

        canPresent(engine) {
            if (this.closed || this.lastErrorFallback) return false;
            if (!engine || engine.isInteracting || engine.isMaskAlone || engine.interactiveSession) return false;
            const snap = engine.history && engine.history[engine.historyIndex];
            if (!snap || !snap.revision) return false;
            return Boolean(snap.nativeSceneSupported);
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
            snapshot.nativeSceneSupported = Boolean(scene);
            this.lastSceneSupported = Boolean(scene);
            this.lastErrorFallback = false;
            if (!scene) {
                engine.renderBackend = null;
                engine.renderFallbackReason = fallbackReason;
            }
            const retain = history.map(s => s.revision).filter(n => n && n !== id);
            const sig = planesSignature(planes);
            this.queue = this.queue.then(async () => {
                if (this.closed) return;
                const changed = tiles.filter(t => !this.known.has(t.key));
                const uploads = changed.map(t => [t.key, t.bytes]);
                const header = new TextEncoder().encode(JSON.stringify([this.doc, {
                    id, width: snapshot.width, height: snapshot.height, planes, scene, retain, uploads
                }]));
                const packet = new Uint8Array(4 + header.length + changed.reduce((n, t) => n + t.bytes, 0));
                new DataView(packet.buffer).setUint32(0, header.length, true);
                packet.set(header, 4);
                let start = 4 + header.length;
                for (const tile of changed) {
                    packet.set(tile.image.data, start);
                    start += tile.bytes;
                }
                await this.invoke('raster_commit', packet);
                this.known = new Set(tiles.map(t => t.key));
                this.lastRevisionId = id;
                this.lastPlanesSig = sig;
                snapshot.stored = true;
                if (this.closed || engine.nativeRaster !== this || engine.history[engine.historyIndex] !== snapshot) return;
                this.evict(engine, snapshot);
                if (scene && !engine.isMaskAlone && !engine.interactiveSession && !engine.isInteracting) {
                    this.present(engine, snapshot);
                }
            }).catch(error => {
                this.known.clear();
                this.lastRevisionId = null;
                this.lastPlanesSig = null;
                this.lastErrorFallback = true;
                snapshot.nativeSceneSupported = false;
                engine.renderBackend = null;
                engine.renderFallbackReason = 'ipc-error';
                engine.notifyStatus('Native snapshot unavailable. Retaining local pixels. ' + error);
            });
        }

        /**
         * O(1) zero-copy scene update directly on Rust-owned revisions (transforms, opacity, visibility, order).
         */
        updateScene(baseId, scene, retain = []) {
            const newId = ++sequence;
            return this.queue = this.queue.then(async () => {
                if (this.closed) return null;
                await this.invoke('raster_update_scene', {
                    req: { doc: this.doc, baseId, newId, scene, retain }
                });
                this.lastRevisionId = newId;
                return newId;
            });
        }

        /**
         * Mutates a plane directly on a Rust-owned revision via COW dirty-tile tracking,
         * avoiding full RGBA upload from JS.
         */
        mutatePlane(baseId, planeIndex, spec, retain = [], maskBytes = null) {
            const newId = ++sequence;
            const nextTileId = ++sequence;
            const mask = maskBytes ? new Uint8Array(maskBytes.buffer, maskBytes.byteOffset, maskBytes.byteLength) : new Uint8Array(0);
            const header = new TextEncoder().encode(JSON.stringify({
                doc: this.doc,
                baseId,
                newId,
                planeIndex,
                retain,
                nextTileId,
                spec
            }));
            const packet = new Uint8Array(4 + header.length + mask.length);
            new DataView(packet.buffer).setUint32(0, header.length, true);
            packet.set(header, 4);
            if (mask.length) packet.set(mask, 4 + header.length);
            return this.queue = this.queue.then(async () => {
                if (this.closed) return null;
                const summary = await this.invoke('raster_mutate', packet);
                if (summary && summary.nextTileId && summary.nextTileId > sequence) {
                    sequence = summary.nextTileId;
                }
                if (summary && Array.isArray(summary.tileIds)) {
                    for (const tid of summary.tileIds) this.known.add(tid);
                    this.lastRevisionId = summary.revisionId;
                }
                return summary;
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

        requestPresent(engine) {
            const snapshot = engine.history && engine.history[engine.historyIndex];
            if (!snapshot || !snapshot.revision || !snapshot.nativeSceneSupported) return;
            if (snapshot.stored) {
                this.present(engine, snapshot);
            }
            // If not yet stored, the in-flight commit() callback will call present() once done.
        }

        async present(engine, snapshot) {
            const serial = engine.paintSerial;
            const { width, height } = snapshot;
            try {
                const data = await this.invoke('raster_read', { doc: this.doc, id: snapshot.revision, composite: true });
                if (this.closed || engine.nativeRaster !== this || serial !== engine.paintSerial ||
                    engine.history[engine.historyIndex] !== snapshot || engine.isInteracting ||
                    engine.isMaskAlone || engine.interactiveSession || engine.width !== width || engine.height !== height) return;
                const bytes = new Uint8ClampedArray(data);
                if (bytes.length !== width * height * 4 + 1) throw new Error('Invalid frame size');
                const pixels = bytes.subarray(0, -1);
                let img;
                if (typeof ImageData !== 'undefined') {
                    img = new ImageData(pixels, width, height);
                } else {
                    img = engine.ctx.createImageData(width, height);
                    img.data.set(pixels);
                }
                engine.ctx.putImageData(img, 0, 0);
                engine.renderBackend = bytes.at(-1) ? 'Rust · wgpu' : 'Rust · CPU';
                engine.renderFallbackReason = null;
                engine._clearPendingBrushStrokesFor?.(snapshot);
                engine.notifyUI?.();
            } catch (error) {
                this.lastErrorFallback = true;
                snapshot.nativeSceneSupported = false;
                engine.renderBackend = null;
                engine.renderFallbackReason = 'render-error';
                engine._clearPendingBrushStrokesFor?.(null);
                engine.notifyStatus('Using canvas preview. ' + error);
                engine.render?.();
            }
        }

        async presentRegion(engine, snapshot, x, y, width, height) {
            const serial = engine.paintSerial;
            const data = await this.invoke('raster_read_region', {
                doc: this.doc, id: snapshot.revision, x, y, width, height
            });
            if (this.closed || engine.nativeRaster !== this || serial !== engine.paintSerial) return false;
            const bytes = new Uint8ClampedArray(data);
            if (bytes.length !== width * height * 4 + 1) throw new Error('Invalid region frame size');
            const pixels = bytes.subarray(0, -1);
            let img;
            if (typeof ImageData !== 'undefined') {
                img = new ImageData(pixels, width, height);
            } else {
                img = engine.ctx.createImageData(width, height);
                img.data.set(pixels);
            }
            engine.ctx.putImageData(img, x, y);
            engine.renderBackend = bytes.at(-1) ? 'Rust · wgpu' : 'Rust · CPU';
            engine.renderFallbackReason = null;
            return true;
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

    NativeRaster.describe = describe;
    NativeRaster.MODES = modes;
    root.NativeRaster = NativeRaster;
    if (typeof module !== 'undefined') module.exports = NativeRaster;
})(globalThis);
