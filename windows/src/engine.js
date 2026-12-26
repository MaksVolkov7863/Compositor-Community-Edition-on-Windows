/**
 * Compositor Engine for Windows
 * Comprehensive Canvas, Layer, Tool, Adjustment & Selection Pipeline
 */

// Headless mock canvas implementation and submodules
const {
    createMockCanvas,
    initHeadlessPolyfills,
    BLEND_MODES,
    mapBlendMode,
    applyDither: moduleApplyDither,
    applyScanlines: moduleApplyScanlines,
    applyVignette: moduleApplyVignette,
    applySharpen: moduleApplySharpen,
    applyBloomGlow: moduleApplyBloomGlow,
    applyBlurBrush: moduleApplyBlurBrush,
    normalizeRotation: moduleNormalizeRotation,
    snappedResize: moduleSnappedResize,
    cropLayerToCanvas: moduleCropLayerToCanvas,
    validateOuterGlow: moduleValidateOuterGlow,
    validateInnerGlow: moduleValidateInnerGlow,
    validateColorOverlay: moduleValidateColorOverlay,
    unitToPixels: moduleUnitToPixels,
    pixelsToUnitText: modulePixelsToUnitText,
    rasterizePolygon,
    invertMask,
    maskBounds,
    featherMask,
    growMask,
    DocumentOperationQueue,
    LayerSource
} = loadEngineSubmodules();

// The renderer runs with contextIsolation and without nodeIntegration, so there is no
// `require` there: index.html loads the engine/*.js files with <script> tags first and
// they register themselves on globalThis.CompositorEngineModules. Node tests use require.
function loadEngineSubmodules() {
    if (typeof require === 'function') return require('./engine/index');
    const modules = globalThis.CompositorEngineModules;
    if (!modules || !modules.createMockCanvas) {
        throw new Error('Compositor engine submodules are missing: load src/engine/*.js before engine.js');
    }
    return modules;
}

// Node-only helpers (TIFF, HEIC, file importers, Vision) are available in tests and in the
// main process, but not in the sandboxed renderer. Fail with a clear message there.
function requireNodeModule(modulePath, feature) {
    if (typeof require !== 'function') {
        // Pure-JS modules the renderer loads with a <script> tag
        if (modulePath === './vision-segmentation' && globalThis.VisionSegmentation) {
            return { VisionSegmentation: globalThis.VisionSegmentation, VisionFailure: globalThis.VisionFailure };
        }
        throw new Error(`${feature} is not available in the Windows renderer yet`);
    }
    return require(modulePath);
}

function cloneHistoryValue(value) {
    if (value == null || typeof value !== 'object') return value;
    if (typeof structuredClone === 'function') return structuredClone(value);
    if (ArrayBuffer.isView(value)) return value.slice();
    if (Array.isArray(value)) return value.map(cloneHistoryValue);
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, cloneHistoryValue(v)]));
}

// Retain immutable 256px tiles across revisions. Compare actual pixels because
// external tools can write directly to a canvas without reporting dirty bounds.
function snapshotTiles(canvas, previous) {
    if (!canvas) return [];
    const ctx = canvas.getContext('2d');
    const tiles = [];
    for (let y = 0; y < canvas.height; y += 256) {
        for (let x = 0; x < canvas.width; x += 256) {
            const image = ctx.getImageData(x, y, Math.min(256, canvas.width - x), Math.min(256, canvas.height - y));
            const old = previous?.[tiles.length];
            if (old?.image && old.x === x && old.y === y &&
                old.image.width === image.width && old.image.height === image.height) {
                const a = new Uint32Array(image.data.buffer, image.data.byteOffset, image.data.length / 4);
                const b = new Uint32Array(old.image.data.buffer, old.image.data.byteOffset, a.length);
                let i = 0;
                while (i < a.length && a[i] === b[i]) i++;
                if (i === a.length) {
                    tiles.push(old);
                    continue;
                }
            }
            tiles.push({ x, y, image, bytes: image.data.byteLength });
        }
    }
    return tiles;
}

// A step only stores a source that still matches its tiles; unchanged tiles need no new check
function currentSource(canvas, source, tiles, priorTiles, priorSource, createCanvas) {
    if (!source || !canvas) return null;
    if (source === priorSource && tiles.length === priorTiles.length &&
        tiles.every((tile, i) => tile === priorTiles[i])) return source;
    const valid = LayerSource.valid(canvas, source);
    // Edited on the canvas: the changed pixels move into the original, the rest of it stays
    return valid || (LayerSource.same(source, priorSource)
        ? LayerSource.carry(canvas, source, priorTiles, tiles, createCanvas) : null);
}

// Frames' pixel arrays and sources are replaced, never written into, so steps share them
function cloneGif(gif) {
    if (!gif) return gif;
    const { frames = [], ...rest } = gif;
    return { ...cloneHistoryValue(rest), frames: frames.map(frame => ({ ...frame })) };
}

// Where a pixel operation runs: on the layer as displayed, or on its larger original
const NEEDS_EVEN_SCALE = Symbol('needs even scale');

function pixelGrid(layer, source) {
    const width = source ? source.width : layer.width, height = source ? source.height : layer.height;
    const sx = width / layer.width, sy = height / layer.height;
    return {
        width, height,
        isOriginal: !!source,
        scale: source ? Math.sqrt(sx * sy) : 1,
        // A length given in displayed pixels, at most `max` of them. On an unevenly stretched
        // original a round brush would become an oval, so that is evened out first.
        length(value, max = Infinity) {
            if (source && Math.abs(sx / sy - 1) > 0.02) throw NEEDS_EVEN_SCALE;
            return Math.min(value, max) * this.scale;
        },
        steps(value, max) { return source ? Math.max(1, Math.round(this.length(value, max))) : value; },
        x: value => value * sx,
        y: value => value * sy,
        points: list => source ? list.map(p => ({ ...p, x: p.x * sx, y: p.y * sy })) : list,
        // A selection mask of the layer's displayed size, for `area` of this grid
        mask(mask, area = { x: 0, y: 0, width, height }) {
            if (!mask || !source) return mask;
            const out = new Uint8Array(area.width * area.height);
            const w = layer.width, h = layer.height;
            for (let y = 0; y < area.height; y++) {
                const v = Math.max(0, Math.min(h - 1, (area.y + y + 0.5) / sy - 0.5));
                const y0 = Math.floor(v), ty = v - y0, r0 = y0 * w, r1 = Math.min(h - 1, y0 + 1) * w;
                for (let x = 0; x < area.width; x++) {
                    const u = Math.max(0, Math.min(w - 1, (area.x + x + 0.5) / sx - 0.5));
                    const x0 = Math.floor(u), tx = u - x0, x1 = Math.min(w - 1, x0 + 1);
                    out[y * area.width + x] = Math.round(
                        (mask[r0 + x0] * (1 - tx) + mask[r0 + x1] * tx) * (1 - ty) +
                        (mask[r1 + x0] * (1 - tx) + mask[r1 + x1] * tx) * ty);
                }
            }
            return out;
        }
    };
}

function restoreTiles(canvas, tiles) {
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    for (const tile of tiles) ctx.putImageData(tile.image, tile.x, tile.y);
}

class CompositorEngine {
    constructor(canvasElement, overlayElement) {
        this.canvas = canvasElement;
        this.ctx = canvasElement.getContext('2d', { willReadFrequently: true });
        this.overlay = overlayElement;
        this.overlayCtx = overlayElement.getContext('2d');

        // Document Properties
        this.documentUUID = null;
        this.sourceVersion = null;
        this.extraMetadata = null;
        this.hasUnsupportedMetadata = false;
        this.opQueue = typeof DocumentOperationQueue === 'function' ? new DocumentOperationQueue() : null;
        this.width = 1200;
        this.height = 800;
        this.resolution = 72;
        this.layers = [];
        this.activeLayerId = null;

        // Viewport / Navigation
        this.viewport = {
            zoom: 1.0,
            panX: 0,
            panY: 0
        };

        // Tools
        this.currentTool = 'pointer'; // pointer, move, marquee, lasso, wand, object-select, crop, perspective-crop, eyedropper, heal, brush, eraser, gradient, blur, type, shape, hand, zoom
        this.toolSettings = {
            brush: { size: 30, hardness: 80, opacity: 100, smoothing: 0 },
            pen: { size: 8, hardness: 90, taperStart: 0, taperEnd: 0 },
            pencil: { size: 6, grain: 65, opacity: 85 },
            smudge: { size: 24, strength: 60 },
            eraser: { size: 30, hardness: 80, opacity: 100 },
            cloneStamp: { size: 40, hardness: 0, opacity: 100 },
            spotHealing: { size: 24, hardness: 100, opacity: 100 },
            marquee: { type: 'rect', feather: 0 },
            lasso: { type: 'freehand' },
            wand: { tolerance: 32, contiguous: true },
            gradient: { type: 'linear' },
            shape: { type: 'rectangle', fill: true, stroke: false, strokeWidth: 2, radius: 10 },
            type: { text: 'Compositor', font: 'Segoe UI', size: 48, bold: false, italic: false },
            crop: { aspect: 'free' }
        };
        this.cloneSettings = { aligned: true };
        this.spotHealingMode = 'proximity';
        this.clipboard = null;
        this.shapeLayerCounter = 1;
        this.textLayerCounter = 1;

        // Palette
        this.foregroundColor = '#000000';
        this.backgroundColor = '#ffffff';

        // Selection
        this.selection = null; // { mask: Uint8Array, width, height, bounds: {x0, y0, x1, y1} }
        this.selectionPath = null;
        this.selectionOffset = 0; // for marching ants

        // Guides and Snapping
        this.guides = { horizontal: [], vertical: [] };
        this.locksGuides = false;
        this.showRulers = true;
        this.showGuides = true;
        this.showGrid = false;
        this.snapEnabled = true;
        this.snapToDocumentBounds = true;
        this.snapToLayers = true;
        this.snapToGuides = true;
        this.snapToGrid = false;
        // View > Grid Settings…: 64 px majors split in eight, as on the Mac
        const gridModule = typeof require === 'function' ? require('./layout-grid') : globalThis;
        this.layoutGrid = gridModule.LayoutGrid ? new gridModule.LayoutGrid(64, 8) : null;

        // History
        this.history = [];
        this.historyIndex = -1;
        this.maxHistory = 40;

        // Interactive states
        this.isInteracting = false;
        this.lastPointer = { x: 0, y: 0 };
        this.samplePoint = null; // for clone stamp / healing
        this.cropBox = null;
        this.transformBox = null;

        // Callbacks for UI updates
        this.onLayerListChange = null;
        this.onActiveLayerChange = null;
        this.onHistoryChange = null;
        this.onColorChange = null;
        this.onStatusChange = null;
        this.onZoomChange = null;

        this.init();
    }

    init() {
        this.newCanvas(1200, 800, '#ffffff');
        this.startMarchingAntsLoop();
    }

    // --- Document & Layers ---

    newCanvas(width, height, background = '#ffffff') {
        this.width = Math.max(1, Math.min(width, 50000));
        this.height = Math.max(1, Math.min(height, 50000));
        this.layers = [];
        this.selection = null;
        this.history = [];
        this.historyIndex = -1;

        this.canvas.width = this.width;
        this.canvas.height = this.height;
        this.overlay.width = this.width;
        this.overlay.height = this.height;

        // Create Background Layer
        const bgLayer = this.createLayer('Background', this.width, this.height);
        if (background !== 'transparent') {
            bgLayer.ctx.fillStyle = background;
            bgLayer.ctx.fillRect(0, 0, this.width, this.height);
        }
        this.layers.push(bgLayer);
        this.activeLayerId = bgLayer.id;

        this.recordHistory('New Canvas');
        this.fitToScreen();
        this.render();
        this.notifyUI();
    }

    createLayer(name = 'New Layer', w = this.width, h = this.height) {
        const id = 'layer_' + Math.random().toString(36).substring(2, 11);
        const canvas = this.createCanvas(w, h);
        canvas.width = w;
        canvas.height = h;
        const ctx = canvas.getContext('2d', { willReadFrequently: true });

        return {
            id,
            name,
            visible: true,
            opacity: 1.0,
            blendMode: 'Normal',
            x: 0,
            y: 0,
            width: w,
            height: h,
            rotation: 0,
            flipX: false,
            flipY: false,
            canvas,
            ctx,
            hasMask: false,
            maskCanvas: null,
            maskCtx: null,
            maskEnabled: true,
            maskSourceId: null, // clipping mask
            isGroup: false,
            parentId: null
        };
    }

    getActiveLayer() {
        return this.layers.find(l => l.id === this.activeLayerId) || null;
    }

    addLayer(name = 'Layer', w = this.width, h = this.height) {
        const newLayer = this.createLayer(name, w, h);
        const activeIdx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (activeIdx !== -1) {
            this.layers.splice(activeIdx + 1, 0, newLayer);
        } else {
            this.layers.push(newLayer);
        }
        this.activeLayerId = newLayer.id;
        this.recordHistory('Add Layer');
        this.render();
        this.notifyUI();
        return newLayer;
    }

    duplicateLayer(layerId = null) {
        const active = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!active) return null;
        const dup = this.createLayer(active.name + ' copy', active.width, active.height);
        dup.ctx.drawImage(active.canvas, 0, 0);
        dup.pixelSource = active.pixelSource || null;
        dup.opacity = active.opacity;
        dup.blendMode = active.blendMode;
        dup.x = active.x;
        dup.y = active.y;
        dup.rotation = active.rotation;
        dup.flipX = active.flipX;
        dup.flipY = active.flipY;
        if (active.liveText) dup.liveText = JSON.parse(JSON.stringify(active.liveText));
        if (active.shapeType) {
            dup.shapeType = active.shapeType;
            dup.shapeCornerRadius = active.shapeCornerRadius;
        }
        if (active.effects) dup.effects = JSON.parse(JSON.stringify(active.effects));
        if (active.isFilterLayer && active.filterLayerSettings) {
            dup.isFilterLayer = true;
            dup.filterLayerSettings = JSON.parse(JSON.stringify(active.filterLayerSettings));
        }
        if (active.gif) {
            dup.gif = {
                loopCount: active.gif.loopCount || 0,
                activeFrame: active.gif.activeFrame || 0,
                frames: (active.gif.frames || []).map(f => ({
                    delayMs: f.delayMs,
                    rgba: f.rgba,
                    source: f.source
                }))
            };
        }
        if (active.movie) dup.movie = JSON.parse(JSON.stringify(active.movie));
        if (active.hasMask && active.maskCanvas) {
            this.addMaskToLayer(dup);
            dup.maskLinked = active.maskLinked !== false;
            dup.maskPlacement = cloneHistoryValue(active.maskPlacement);
            dup.maskCtx.clearRect(0, 0, dup.width, dup.height);
            dup.maskCtx.drawImage(active.maskCanvas, 0, 0);
            dup.maskPixelSource = active.maskPixelSource || null;
            dup.maskEnabled = active.maskEnabled;
        }

        const idx = this.layers.findIndex(l => l.id === active.id);
        this.layers.splice(idx + 1, 0, dup);
        this.activeLayerId = dup.id;
        this.recordHistory('Duplicate Layer');
        this.render();
        this.notifyUI();
        return dup;
    }

    addLayerMask(layerId) {
        const layer = typeof layerId === 'object' ? layerId : this.layers.find(l => l.id === layerId);
        if (!layer) return false;
        this.addMaskToLayer(layer);
        return true;
    }

    beginBrush(x, y) {
        this.currentTool = 'brush';
        if (this.pointerDown) this.pointerDown(x, y);
    }

    drawBrush(x, y) {
        if (this.pointerMove) this.pointerMove(x, y);
    }

    endBrush() {
        if (this.pointerUp) this.pointerUp();
    }

    addGroup(name = 'Group') {
        const group = this.createLayer(name, this.width, this.height);
        group.isGroup = true;
        group.collapsed = false;
        const activeIdx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (activeIdx !== -1) {
            this.layers.splice(activeIdx + 1, 0, group);
        } else {
            this.layers.push(group);
        }
        this.activeLayerId = group.id;
        this.recordHistory('Add Group');
        this.render();
        this.notifyUI();
        return group;
    }

    setSelectedLayers(layerIds = []) {
        const valid = new Set(this.layers.map(l => l.id));
        this.selectedLayerIds = new Set(layerIds.filter(id => valid.has(id)));
        if (this.selectedLayerIds.size > 0 && !this.selectedLayerIds.has(this.activeLayerId)) {
            this.activeLayerId = [...this.selectedLayerIds][this.selectedLayerIds.size - 1];
        }
    }

    groupSelectedLayers(layerIds = null, name = 'Group') {
        const candidateIds = Array.isArray(layerIds) && layerIds.length
            ? layerIds
            : (this.selectedLayerIds && this.selectedLayerIds.size > 0
                ? [...this.selectedLayerIds]
                : (this.activeLayerId ? [this.activeLayerId] : []));
        const targets = this.layers.filter(l => candidateIds.includes(l.id));
        if (!targets.length) {
            return this.addGroup(name);
        }

        const topTarget = targets[targets.length - 1];
        const insertAt = this.layers.findIndex(l => l.id === topTarget.id) + 1;
        const sharedParent = topTarget.parentId || null;

        const group = this.createLayer(name, this.width, this.height);
        group.isGroup = true;
        group.collapsed = false;
        group.parentId = sharedParent;

        this.layers.splice(insertAt, 0, group);
        for (const layer of targets) {
            if (layer.id === group.id) continue;
            // Prevent cycles: ensure group is not a descendant of layer
            let cur = group;
            let createsCycle = false;
            while (cur && cur.parentId) {
                if (cur.parentId === layer.id) { createsCycle = true; break; }
                cur = this.layers.find(l => l.id === cur.parentId);
            }
            if (!createsCycle) {
                layer.parentId = group.id;
            }
        }
        this.activeLayerId = group.id;
        this.selectedLayerIds = new Set([group.id]);
        this.recordHistory('Group Layers');
        this.render();
        this.notifyUI();
        return group;
    }

    ungroupLayers(groupId = null) {
        const target = groupId
            ? this.layers.find(l => l.id === groupId)
            : this.getActiveLayer();
        if (!target || !target.isGroup) return false;
        const parentOfGroup = target.parentId || null;
        let lastChildId = null;
        for (const layer of this.layers) {
            if (layer.parentId === target.id) {
                layer.parentId = parentOfGroup;
                lastChildId = layer.id;
            }
        }
        const idx = this.layers.findIndex(l => l.id === target.id);
        if (idx !== -1) this.layers.splice(idx, 1);
        this.activeLayerId = lastChildId || this.layers[Math.max(0, Math.min(idx, this.layers.length - 1))]?.id || null;
        this.selectedLayerIds = this.activeLayerId ? new Set([this.activeLayerId]) : new Set();
        this.recordHistory('Ungroup Layers');
        this.render();
        this.notifyUI();
        return true;
    }

    moveActiveLayerStep(delta) {
        const idx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (idx === -1) return false;
        const next = Math.max(0, Math.min(this.layers.length - 1, idx + (delta > 0 ? 1 : -1)));
        if (next === idx) return false;
        this.moveLayer(idx, next);
        return true;
    }

    alignLayers(alignment, layerIds = null) {
        const ids = Array.isArray(layerIds) && layerIds.length
            ? layerIds
            : (this.selectedLayerIds && this.selectedLayerIds.size > 0
                ? [...this.selectedLayerIds]
                : (this.activeLayerId ? [this.activeLayerId] : []));
        const targets = this.layers.filter(l => ids.includes(l.id) && !l.isGroup);
        if (!targets.length) return false;

        let ref;
        if (this.selection?.bounds) {
            ref = this.selection.bounds;
        } else if (targets.length === 1) {
            ref = { x: 0, y: 0, width: this.width, height: this.height };
        } else {
            const minX = Math.min(...targets.map(l => l.x));
            const minY = Math.min(...targets.map(l => l.y));
            const maxX = Math.max(...targets.map(l => l.x + l.width));
            const maxY = Math.max(...targets.map(l => l.y + l.height));
            ref = { x: minX, y: minY, width: maxX - minX, height: maxY - minY };
        }

        for (const l of targets) {
            let nx = l.x, ny = l.y;
            if (alignment === 'left') nx = ref.x;
            else if (alignment === 'center') nx = Math.round(ref.x + (ref.width - l.width) / 2);
            else if (alignment === 'right') nx = ref.x + ref.width - l.width;
            else if (alignment === 'top') ny = ref.y;
            else if (alignment === 'middle') ny = Math.round(ref.y + (ref.height - l.height) / 2);
            else if (alignment === 'bottom') ny = ref.y + ref.height - l.height;
            const dx = nx - l.x, dy = ny - l.y;
            if (dx !== 0 || dy !== 0) {
                if (l.maskLinked !== false && l.maskPlacement) this.shiftMask(l, dx, dy);
                l.x = nx;
                l.y = ny;
            }
        }
        this.recordHistory(`Align Layers (${alignment})`);
        this.render();
        this.notifyUI();
        return true;
    }

    distributeLayers(axis = 'horizontal', layerIds = null) {
        const ids = Array.isArray(layerIds) && layerIds.length
            ? layerIds
            : (this.selectedLayerIds && this.selectedLayerIds.size > 0 ? [...this.selectedLayerIds] : []);
        const targets = this.layers.filter(l => ids.includes(l.id) && !l.isGroup);
        if (targets.length < 3) return false;

        if (axis === 'horizontal') {
            targets.sort((a, b) => (a.x + a.width / 2) - (b.x + b.width / 2));
            const first = targets[0].x + targets[0].width / 2;
            const last = targets[targets.length - 1].x + targets[targets.length - 1].width / 2;
            const step = (last - first) / (targets.length - 1);
            for (let i = 1; i < targets.length - 1; i++) {
                const targetCenter = first + step * i;
                const nx = Math.round(targetCenter - targets[i].width / 2);
                const dx = nx - targets[i].x;
                if (targets[i].maskLinked !== false && targets[i].maskPlacement) this.shiftMask(targets[i], dx, 0);
                targets[i].x = nx;
            }
        } else {
            targets.sort((a, b) => (a.y + a.height / 2) - (b.y + b.height / 2));
            const first = targets[0].y + targets[0].height / 2;
            const last = targets[targets.length - 1].y + targets[targets.length - 1].height / 2;
            const step = (last - first) / (targets.length - 1);
            for (let i = 1; i < targets.length - 1; i++) {
                const targetCenter = first + step * i;
                const ny = Math.round(targetCenter - targets[i].height / 2);
                const dy = ny - targets[i].y;
                if (targets[i].maskLinked !== false && targets[i].maskPlacement) this.shiftMask(targets[i], 0, dy);
                targets[i].y = ny;
            }
        }
        this.recordHistory(`Distribute Layers (${axis})`);
        this.render();
        this.notifyUI();
        return true;
    }

    deleteSelectionOrLayer() {
        const layer = this.getActiveLayer();
        if (this.selection && layer && !layer.isGroup && layer.ctx) {
            const mask = this._activeMaskForLayer(layer);
            if (mask) {
                const { data: d, at, apply } = this._pixelsToEdit(layer);
                const selected = at.mask(mask);
                let changed = false;
                for (let i = 0; i < selected.length; i++) {
                    const m = selected[i];
                    if (m === 0) continue;
                    const p = i * 4;
                    if (d[p + 3] === 0) continue;
                    const remain = 1 - m / 255;
                    d[p + 3] = Math.round(d[p + 3] * remain);
                    if (d[p + 3] === 0) {
                        d[p] = 0; d[p + 1] = 0; d[p + 2] = 0;
                    }
                    changed = true;
                }
                if (changed) {
                    apply();
                    this.recordHistory('Clear Selection');
                    this.render();
                    this.notifyUI();
                }
                return 'selection';
            }
        }
        this.deleteActiveLayer();
        return 'layer';
    }

    layerViaCopy() {
        const active = this.getActiveLayer();
        if (!active) return null;
        if (!this.selection || active.isGroup || !active.ctx) {
            return this.duplicateLayer();
        }
        const mask = this._activeMaskForLayer(active);
        if (!mask) return this.duplicateLayer();

        const bounds = maskBounds(mask, active.width, active.height, 1);
        if (!bounds) {
            this.notifyStatus('Selection does not overlap active layer pixels.');
            return null;
        }
        const src = active.ctx.getImageData(0, 0, active.width, active.height).data;
        const copyLayer = this.createLayer(`${active.name} via Copy`, bounds.width, bounds.height);
        copyLayer.x = active.x + bounds.x;
        copyLayer.y = active.y + bounds.y;
        copyLayer.opacity = active.opacity;
        copyLayer.blendMode = active.blendMode;
        const dstImg = copyLayer.ctx.createImageData(bounds.width, bounds.height);
        const dst = dstImg.data;
        for (let y = 0; y < bounds.height; y++) {
            for (let x = 0; x < bounds.width; x++) {
                const sx = bounds.x + x;
                const sy = bounds.y + y;
                const m = mask[sy * active.width + sx];
                if (m === 0) continue;
                const si = (sy * active.width + sx) * 4;
                const di = (y * bounds.width + x) * 4;
                dst[di] = src[si];
                dst[di + 1] = src[si + 1];
                dst[di + 2] = src[si + 2];
                dst[di + 3] = Math.round(src[si + 3] * (m / 255));
            }
        }
        copyLayer.ctx.putImageData(dstImg, 0, 0);
        const idx = this.layers.findIndex(l => l.id === active.id);
        this.layers.splice(idx + 1, 0, copyLayer);
        this.activeLayerId = copyLayer.id;
        this.recordHistory('Layer via Copy');
        this.render();
        this.notifyUI();
        return copyLayer;
    }

    rotateCanvas90(clockwise = true) {
        const oldW = this.width;
        const oldH = this.height;
        const newW = oldH;
        const newH = oldW;

        const rotateSurface = (srcCanvas) => {
            const w = srcCanvas.width;
            const h = srcCanvas.height;
            const srcData = srcCanvas.getContext('2d').getImageData(0, 0, w, h).data;
            const dstCanvas = this.createCanvas(h, w);
            const dstCtx = dstCanvas.getContext('2d');
            const dstImg = dstCtx.createImageData(h, w);
            const dst = dstImg.data;
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    const nx = clockwise ? (h - 1 - y) : y;
                    const ny = clockwise ? x : (w - 1 - x);
                    const si = (y * w + x) * 4;
                    const di = (ny * h + nx) * 4;
                    dst[di] = srcData[si];
                    dst[di + 1] = srcData[si + 1];
                    dst[di + 2] = srcData[si + 2];
                    dst[di + 3] = srcData[si + 3];
                }
            }
            dstCtx.putImageData(dstImg, 0, 0);
            return { canvas: dstCanvas, ctx: dstCtx };
        };

        const rotateSource = (canvas, source) => {
            const valid = LayerSource.valid(canvas, source);
            if (!valid || (valid.width === canvas.width && valid.height === canvas.height)) return null;
            const { canvas: image } = rotateSurface(LayerSource.imageOf(valid));
            return { image, width: image.width, height: image.height, png: null, keepExact: false };
        };

        const mapRect = (x, y, w, h) => clockwise
            ? { x: oldH - (y + h), y: x, width: h, height: w }
            : { x: y, y: oldW - (x + w), width: h, height: w };

        for (const layer of this.layers) {
            if (layer.isGroup) continue;
            const mapped = mapRect(layer.x, layer.y, layer.width, layer.height);
            if (layer.canvas) {
                const source = rotateSource(layer.canvas, layer.pixelSource);
                const rot = rotateSurface(layer.canvas);
                layer.canvas = rot.canvas;
                layer.ctx = rot.ctx;
                layer.pixelSource = LayerSource.restored(rot.canvas, source);
            }
            if (layer.hasMask && layer.maskCanvas) {
                const source = rotateSource(layer.maskCanvas, layer.maskPixelSource);
                const rotMask = rotateSurface(layer.maskCanvas);
                layer.maskCanvas = rotMask.canvas;
                layer.maskCtx = rotMask.ctx;
                layer.maskPixelSource = LayerSource.restored(rotMask.canvas, source);
                if (layer.maskPlacement) {
                    const mp = layer.maskPlacement;
                    const mx = mp.origin?.[0] ?? mp.x ?? layer.x;
                    const my = mp.origin?.[1] ?? mp.y ?? layer.y;
                    const mw = mp.size?.[0] ?? mp.width ?? layer.width;
                    const mh = mp.size?.[1] ?? mp.height ?? layer.height;
                    const rm = mapRect(mx, my, mw, mh);
                    layer.maskPlacement = {
                        ...mp,
                        origin: [rm.x, rm.y],
                        size: [rm.width, rm.height],
                        x: rm.x,
                        y: rm.y,
                        width: rm.width,
                        height: rm.height
                    };
                }
            }
            layer.x = mapped.x;
            layer.y = mapped.y;
            layer.width = mapped.width;
            layer.height = mapped.height;
        }

        // Rotate guides
        if (this.guides) {
            const oldHGuides = this.guides.horizontal || [];
            const oldVGuides = this.guides.vertical || [];
            if (clockwise) {
                this.guides = {
                    horizontal: oldVGuides.slice(),
                    vertical: oldHGuides.map(y => oldH - y)
                };
            } else {
                this.guides = {
                    horizontal: oldVGuides.map(x => oldW - x),
                    vertical: oldHGuides.slice()
                };
            }
        }

        // Rotate active selection mask
        const prevMask = this.selection ? this.selectionMask() : null;
        this.width = newW;
        this.height = newH;
        if (this.canvas) { this.canvas.width = newW; this.canvas.height = newH; }
        if (this.overlay) { this.overlay.width = newW; this.overlay.height = newH; }
        if (prevMask && prevMask.length === oldW * oldH) {
            const rotMask = new Uint8Array(newW * newH);
            for (let y = 0; y < oldH; y++) {
                for (let x = 0; x < oldW; x++) {
                    const nx = clockwise ? (oldH - 1 - y) : y;
                    const ny = clockwise ? x : (oldW - 1 - x);
                    rotMask[ny * newW + nx] = prevMask[y * oldW + x];
                }
            }
            this.setMaskSelection(rotMask, this.selection.type);
        }

        this.recordHistory(clockwise ? 'Rotate Canvas 90° CW' : 'Rotate Canvas 90° CCW');
        this.render();
        this.notifyUI();
        return true;
    }

    toggleGroupExpansion(groupId) {
        const group = this.layers.find(l => l.id === groupId);
        if (group && group.isGroup) {
            group.collapsed = !group.collapsed;
            this.notifyUI();
        }
    }

    placeLayer(layerId, inGroupId, atBottom = false) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer) return false;
        if (inGroupId) {
            const group = this.layers.find(l => l.id === inGroupId);
            if (!group || !group.isGroup) return false;
            // Prevent placing group into itself or descendants
            if (layer.id === inGroupId) return false;
            let cur = group;
            while (cur && cur.parentId) {
                if (cur.parentId === layer.id) return false;
                cur = this.layers.find(l => l.id === cur.parentId);
            }
        }
        layer.parentId = inGroupId || null;
        this.recordHistory('Move Layer Into Group');
        this.render();
        this.notifyUI();
        return true;
    }

    moveActiveLayerOutOfGroup() {
        const active = this.getActiveLayer();
        if (!active || !active.parentId) return;
        const parent = this.layers.find(l => l.id === active.parentId);
        active.parentId = parent ? (parent.parentId || null) : null;
        this.recordHistory('Move Layer Out of Group');
        this.render();
        this.notifyUI();
    }

    deleteActiveLayer() {
        if (this.layers.length <= 1) return;
        const idx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (idx !== -1) {
            const toDelete = this.layers[idx];
            if (toDelete.isGroup) {
                const childIds = new Set();
                const findChildren = (pid) => {
                    for (const l of this.layers) {
                        if (l.parentId === pid) {
                            childIds.add(l.id);
                            if (l.isGroup) findChildren(l.id);
                        }
                    }
                };
                findChildren(toDelete.id);
                this.layers = this.layers.filter(l => l.id !== toDelete.id && !childIds.has(l.id));
            } else {
                this.layers.splice(idx, 1);
            }
            if (this.layers.length === 0) {
                const base = this.createLayer('Background', this.width, this.height);
                this.layers.push(base);
            }
            const nextIdx = Math.max(0, Math.min(idx, this.layers.length - 1));
            this.activeLayerId = this.layers[nextIdx]?.id || null;
            this.recordHistory('Delete Layer');
            this.render();
            this.notifyUI();
        }
    }

    moveLayer(fromIndex, toIndex) {
        if (fromIndex < 0 || fromIndex >= this.layers.length || toIndex < 0 || toIndex >= this.layers.length) return;
        const item = this.layers.splice(fromIndex, 1)[0];
        this.layers.splice(toIndex, 0, item);
        this.recordHistory('Reorder Layers');
        this.render();
        this.notifyUI();
    }

    mergeLayers() {
        const idx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (idx <= 0) return; // Cannot merge bottom layer down
        const upper = this.layers[idx];
        const lower = this.layers[idx - 1];
        if (upper.isGroup || lower.isGroup) return;

        const tempCanvas = this.createCanvas(this.width, this.height);
        tempCanvas.width = this.width;
        tempCanvas.height = this.height;
        const tempCtx = tempCanvas.getContext('2d');

        // Draw lower (mask baked once via maskedSurface)
        tempCtx.save();
        tempCtx.globalAlpha = lower.opacity;
        tempCtx.globalCompositeOperation = this.mapBlendMode(lower.blendMode);
        tempCtx.drawImage(this.maskedSurface(lower), lower.x, lower.y);
        tempCtx.restore();

        // Draw upper (mask baked once via maskedSurface)
        tempCtx.save();
        tempCtx.globalAlpha = upper.opacity;
        tempCtx.globalCompositeOperation = this.mapBlendMode(upper.blendMode);
        tempCtx.drawImage(this.maskedSurface(upper), upper.x, upper.y);
        tempCtx.restore();

        // Replace lower with merged; clear lower mask so it is never applied a second time.
        lower.hasMask = false;
        lower.maskCanvas = lower.maskCtx = lower.maskPlacement = null;
        lower.maskLinked = true;
        lower.opacity = 1.0;
        lower.blendMode = 'Normal';
        lower.canvas = tempCanvas;
        lower.ctx = tempCtx;
        lower.x = 0;
        lower.y = 0;
        lower.width = this.width;
        lower.height = this.height;

        // Re-point any layers that were clipped to upper onto the merged lower layer
        for (const l of this.layers) {
            if (l.maskSourceId === upper.id) l.maskSourceId = lower.id;
        }

        this.layers.splice(idx, 1);
        this.activeLayerId = lower.id;
        this.recordHistory('Merge Layers');
        this.render();
        this.notifyUI();
    }

    flattenImage() {
        const flatCanvas = this.createCanvas(this.width, this.height);
        flatCanvas.width = this.width;
        flatCanvas.height = this.height;
        const flatCtx = flatCanvas.getContext('2d');
        flatCtx.fillStyle = '#ffffff';
        flatCtx.fillRect(0, 0, this.width, this.height);
        flatCtx.drawImage(this.canvas, 0, 0);

        const baseLayer = this.createLayer('Background', this.width, this.height);
        baseLayer.canvas = flatCanvas;
        baseLayer.ctx = flatCtx;

        this.layers = [baseLayer];
        this.activeLayerId = baseLayer.id;
        this.recordHistory('Flatten Image');
        this.render();
        this.notifyUI();
    }

    maskPosition(layer) {
        const p = layer.maskPlacement;
        return { x: p?.origin?.[0] ?? p?.x ?? layer.x, y: p?.origin?.[1] ?? p?.y ?? layer.y };
    }

    shiftMask(layer, dx, dy) {
        const { x, y } = this.maskPosition(layer);
        const p = layer.maskPlacement ?? { size: [layer.width, layer.height],
            rotation: layer.rotation || 0, flipX: !!layer.flipX, flipY: !!layer.flipY, sampling: 'high' };
        layer.maskPlacement = p.origin || p.x == null
            ? { ...p, origin: [x + dx, y + dy] }
            : { ...p, x: x + dx, y: y + dy };
    }

    toggleMaskLink(layer) {
        if (!layer?.hasMask) return;
        layer.maskLinked = layer.maskLinked === false;
        if (!layer.maskLinked && !layer.maskPlacement) this.shiftMask(layer, 0, 0);
        this.maskMoveTarget = null;
        this.recordHistory(layer.maskLinked ? 'Link mask' : 'Unlink mask');
        this.notifyUI();
    }

    // Independent mask transforms are expressed in document coordinates.
    // Undo the layer transform before drawing into its local pixel grid.
    drawMask(ctx, layer, local = false) {
        const p = layer.maskPlacement;
        if (!p && local) {
            ctx.drawImage(layer.maskCanvas, 0, 0);
            return;
        }
        const { x, y } = this.maskPosition(layer);
        const t = p || layer;
        const w = t.size?.[0] ?? t.width ?? layer.width;
        const h = t.size?.[1] ?? t.height ?? layer.height;
        ctx.save();
        if (local) {
            ctx.translate(layer.width / 2, layer.height / 2);
            ctx.scale(layer.flipX ? -1 : 1, layer.flipY ? -1 : 1);
            ctx.rotate(-(layer.rotation || 0) * Math.PI / 180);
            ctx.translate(-layer.x - layer.width / 2, -layer.y - layer.height / 2);
        }
        ctx.translate(x + w / 2, y + h / 2);
        ctx.rotate((t.rotation || 0) * Math.PI / 180);
        ctx.scale(t.flipX ? -1 : 1, t.flipY ? -1 : 1);
        ctx.drawImage(layer.maskCanvas, -w / 2, -h / 2, w, h);
        ctx.restore();
    }

    maskedSurface(layer) {
        if (!layer.hasMask || !layer.maskEnabled || !layer.maskCanvas) return layer.canvas;
        const surface = this.createCanvas(layer.width, layer.height);
        const ctx = surface.getContext('2d');
        ctx.drawImage(layer.canvas, 0, 0);
        ctx.globalCompositeOperation = 'destination-in';
        this.drawMask(ctx, layer, true);
        return surface;
    }

    addMaskToLayer(layer) {
        if (!layer || layer.hasMask) return;
        layer.hasMask = true;
        layer.maskLinked = true;
        layer.maskPlacement = null;
        layer.maskCanvas = this.createCanvas(layer.width, layer.height);
        layer.maskCanvas.width = layer.width;
        layer.maskCanvas.height = layer.height;
        layer.maskCtx = layer.maskCanvas.getContext('2d', { willReadFrequently: true });
        layer.maskCtx.fillStyle = '#ffffff'; // White reveals
        layer.maskCtx.fillRect(0, 0, layer.width, layer.height);
        layer.maskEnabled = true;
        this.render();
        this.notifyUI();
    }

    toggleClippingMask() {
        const layer = this.getActiveLayer();
        if (!layer) return;
        const idx = this.layers.findIndex(l => l.id === layer.id);
        if (idx <= 0) return; // Cannot clip bottom layer

        if (layer.maskSourceId) {
            layer.maskSourceId = null;
        } else {
            layer.maskSourceId = this.layers[idx - 1].id;
        }
        this.recordHistory('Toggle Clipping Mask');
        this.render();
        this.notifyUI();
    }

    // --- Rendering Pipeline ---

    mapBlendMode(mode) {
        return mapBlendMode(mode);
    }

    render(options = null) {
        this.paintSerial = (this.paintSerial || 0) + 1;

        // R5: When Rust NativeRaster owns and supports the current revision (and we are not in
        // a live interactive drag/mask-alone/preview session), skip redundant Canvas 2D pixel
        // compositing and let Rust/wgpu present the frame directly.
        const forceCanvas = Boolean(options && options.forceCanvas);
        if (!forceCanvas && this.nativeRaster && typeof this.nativeRaster.canPresent === 'function' && this.nativeRaster.canPresent(this)) {
            this.skippedCanvasRenders = (this.skippedCanvasRenders || 0) + 1;
            this.nativeRaster.requestPresent(this);
            this.renderOverlay();
            return;
        }

        this.renderBackend = 'Canvas preview';
        this.ctx.clearRect(0, 0, this.width, this.height);

        // Mask Alone View (Mac MaskAlone parity)
        if (this.isMaskAlone && this.maskAloneLayerId) {
            const mLayer = this.layers.find(l => l.id === this.maskAloneLayerId);
            if (mLayer && mLayer.hasMask && mLayer.maskCanvas) {
                this.ctx.fillStyle = '#000000';
                this.ctx.fillRect(0, 0, this.width, this.height);
                this.drawMask(this.ctx, mLayer);
                this.renderOverlay();
                return;
            }
        }

        for (let i = 0; i < this.layers.length; i++) {
            const layer = this.layers[i];
            if (!layer.visible) continue;
            if (layer.isGroup) continue;

            // Check ancestor group visibility and cascade group opacity
            let cur = layer;
            let ancestorVisible = true;
            let effectiveOpacity = layer.opacity !== undefined ? layer.opacity : 1.0;
            while (cur && cur.parentId) {
                const parent = this.layers.find(l => l.id === cur.parentId);
                if (!parent) break;
                if (!parent.visible) {
                    ancestorVisible = false;
                    break;
                }
                effectiveOpacity *= (parent.opacity !== undefined ? parent.opacity : 1.0);
                cur = parent;
            }
            if (!ancestorVisible) continue;

            // Non-destructive Filter Layer (.comp v16–v25): applies filter to accumulated composite below
            if (layer.isFilterLayer && layer.filterLayerSettings) {
                this._renderFilterLayerOnComposite(layer, effectiveOpacity);
                continue;
            }

            this.ctx.save();
            this.ctx.globalAlpha = Math.max(0, Math.min(1, effectiveOpacity));
            this.ctx.globalCompositeOperation = this.mapBlendMode(layer.blendMode);

            // Layer Transformations
            const cx = layer.x + layer.width / 2;
            const cy = layer.y + layer.height / 2;
            this.ctx.translate(cx, cy);
            if (layer.rotation) this.ctx.rotate((layer.rotation * Math.PI) / 180);
            this.ctx.scale(layer.flipX ? -1 : 1, layer.flipY ? -1 : 1);
            this.ctx.translate(-cx, -cy);

            const surface = this.maskedSurface(layer);
            // Layer Effects: Drop Shadow. The canvas doesn't turn it with the layer, so that is done here.
            const ds = layer.effects?.dropShadow;
            if (ds && ds.enabled !== false && (ds.opacity ?? 0.75) > 0) {
                const light = (Number.isFinite(ds.angle) ? ds.angle : 90) * Math.PI / 180;
                const turn = (layer.rotation || 0) * Math.PI / 180;
                const dx = -Math.cos(light) * (ds.distance || 0) * (layer.flipX ? -1 : 1);
                const dy = Math.sin(light) * (ds.distance || 0) * (layer.flipY ? -1 : 1);
                const [r, g, b] = [ds.red, ds.green, ds.blue].map(v => Math.round((v || 0) * 255));
                this.ctx.save();
                this.ctx.shadowColor = `rgba(${r}, ${g}, ${b}, ${ds.opacity ?? 0.75})`;
                this.ctx.shadowBlur = ds.blur || 0;
                this.ctx.shadowOffsetX = dx * Math.cos(turn) - dy * Math.sin(turn);
                this.ctx.shadowOffsetY = dx * Math.sin(turn) + dy * Math.cos(turn);
                this.ctx.drawImage(surface, layer.x, layer.y);
                this.ctx.restore();
            }

            // Layer Effects: Outer Glow
            if (layer.effects && layer.effects.outerGlow && layer.effects.outerGlow.enabled !== false) {
                const og = layer.effects.outerGlow;
                if (og.size > 0 && og.opacity > 0) {
                    this.ctx.save();
                    const r = Math.round((og.red !== undefined ? og.red : 1) * 255);
                    const g = Math.round((og.green !== undefined ? og.green : 1) * 255);
                    const b = Math.round((og.blue !== undefined ? og.blue : 1) * 255);
                    this.ctx.shadowColor = `rgba(${r}, ${g}, ${b}, ${og.opacity})`;
                    this.ctx.shadowBlur = og.size;
                    this.ctx.shadowOffsetX = 0;
                    this.ctx.shadowOffsetY = 0;
                    this.ctx.drawImage(surface, layer.x, layer.y);
                    this.ctx.restore();
                }
            }

            this.ctx.drawImage(surface, layer.x, layer.y);

            // Layer Effects: Inner Glow
            if (layer.effects && layer.effects.innerGlow && layer.effects.innerGlow.enabled !== false) {
                const ig = layer.effects.innerGlow;
                if (ig.size > 0 && ig.opacity > 0) {
                    const igCanvas = this.createCanvas(layer.width, layer.height);
                    igCanvas.width = layer.width;
                    igCanvas.height = layer.height;
                    const igCtx = igCanvas.getContext('2d');

                    const r = Math.round((ig.red !== undefined ? ig.red : 1) * 255);
                    const g = Math.round((ig.green !== undefined ? ig.green : 1) * 255);
                    const b = Math.round((ig.blue !== undefined ? ig.blue : 1) * 255);

                    igCtx.fillStyle = `rgba(${r}, ${g}, ${b}, ${ig.opacity})`;
                    igCtx.fillRect(0, 0, layer.width, layer.height);

                    igCtx.globalCompositeOperation = 'destination-out';
                    igCtx.filter = `blur(${ig.size}px)`;
                    igCtx.drawImage(surface, 0, 0);

                    igCtx.filter = 'none';
                    igCtx.globalCompositeOperation = 'destination-in';
                    igCtx.drawImage(surface, 0, 0);

                    this.ctx.drawImage(igCanvas, layer.x, layer.y);
                }
            }

            // Layer Effects: Color Overlay
            if (layer.effects && layer.effects.colorOverlay && layer.effects.colorOverlay.enabled !== false) {
                const co = layer.effects.colorOverlay;
                const coOp = co.opacity !== undefined ? co.opacity : 1.0;
                if (coOp > 0) {
                    const coCanvas = this.createCanvas(layer.width, layer.height);
                    coCanvas.width = layer.width;
                    coCanvas.height = layer.height;
                    const coCtx = coCanvas.getContext('2d');

                    const r = Math.round((co.red !== undefined ? co.red : 1) * 255);
                    const g = Math.round((co.green !== undefined ? co.green : 0) * 255);
                    const b = Math.round((co.blue !== undefined ? co.blue : 0) * 255);

                    coCtx.fillStyle = `rgba(${r}, ${g}, ${b}, ${coOp})`;
                    coCtx.fillRect(0, 0, layer.width, layer.height);

                    coCtx.globalCompositeOperation = 'destination-in';
                    coCtx.drawImage(surface, 0, 0);

                    this.ctx.save();
                    if (co.blendMode) {
                        this.ctx.globalCompositeOperation = this.mapBlendMode(co.blendMode);
                    }
                    this.ctx.drawImage(coCanvas, layer.x, layer.y);
                    this.ctx.restore();
                }
            }

            this.ctx.restore();
        }

        this.renderOverlay();
    }

    renderOverlay() {
        this.overlayCtx.clearRect(0, 0, this.width, this.height);

        // Marching ants for selection (and live Lasso contour while dragging)
        if ((this.selection || (this.isInteracting && this.currentTool === 'lasso')) && this.selectionPath) {
            this.overlayCtx.save();
            this.overlayCtx.lineWidth = 1;
            this.overlayCtx.lineDashOffset = this.selectionOffset;
            this.overlayCtx.setLineDash([4, 4]);

            this.overlayCtx.strokeStyle = '#000000';
            this.overlayCtx.stroke(this.selectionPath);

            this.overlayCtx.strokeStyle = '#ffffff';
            this.overlayCtx.lineDashOffset = this.selectionOffset + 4;
            this.overlayCtx.stroke(this.selectionPath);
            this.overlayCtx.restore();
        }

        // Transform bounding box
        if (this.currentTool === 'move' && this.transformBox) {
            const b = this.transformBox;
            this.overlayCtx.save();
            this.overlayCtx.strokeStyle = '#0078d4';
            this.overlayCtx.lineWidth = 1.5;
            this.overlayCtx.strokeRect(b.x, b.y, b.width, b.height);

            // Corner & Edge Handles
            const handleSize = 8;
            this.overlayCtx.fillStyle = '#ffffff';
            this.overlayCtx.strokeStyle = '#0078d4';
            const handles = [
                { x: b.x, y: b.y },
                { x: b.x + b.width / 2, y: b.y },
                { x: b.x + b.width, y: b.y },
                { x: b.x + b.width, y: b.y + b.height / 2 },
                { x: b.x + b.width, y: b.y + b.height },
                { x: b.x + b.width / 2, y: b.y + b.height },
                { x: b.x, y: b.y + b.height },
                { x: b.x, y: b.y + b.height / 2 }
            ];

            for (const h of handles) {
                this.overlayCtx.fillRect(h.x - handleSize / 2, h.y - handleSize / 2, handleSize, handleSize);
                this.overlayCtx.strokeRect(h.x - handleSize / 2, h.y - handleSize / 2, handleSize, handleSize);
            }
            this.overlayCtx.restore();
        }

        // Crop bounding box
        if (this.currentTool === 'crop' && this.cropBox) {
            const c = this.cropBox;
            this.overlayCtx.save();
            // Dim outside area
            this.overlayCtx.fillStyle = 'rgba(0, 0, 0, 0.55)';
            this.overlayCtx.fillRect(0, 0, this.width, c.y);
            this.overlayCtx.fillRect(0, c.y + c.height, this.width, this.height - (c.y + c.height));
            this.overlayCtx.fillRect(0, c.y, c.x, c.height);
            this.overlayCtx.fillRect(c.x + c.width, c.y, this.width - (c.x + c.width), c.height);

            // Rule of thirds grid
            this.overlayCtx.strokeStyle = 'rgba(255, 255, 255, 0.4)';
            this.overlayCtx.lineWidth = 1;
            this.overlayCtx.beginPath();
            this.overlayCtx.moveTo(c.x + c.width / 3, c.y);
            this.overlayCtx.lineTo(c.x + c.width / 3, c.y + c.height);
            this.overlayCtx.moveTo(c.x + (c.width * 2) / 3, c.y);
            this.overlayCtx.lineTo(c.x + (c.width * 2) / 3, c.y + c.height);
            this.overlayCtx.moveTo(c.x, c.y + c.height / 3);
            this.overlayCtx.lineTo(c.x + c.width, c.y + c.height / 3);
            this.overlayCtx.moveTo(c.x, c.y + (c.height * 2) / 3);
            this.overlayCtx.lineTo(c.x + c.width, c.y + (c.height * 2) / 3);
            this.overlayCtx.stroke();

            // Border
            this.overlayCtx.strokeStyle = '#ffffff';
            this.overlayCtx.lineWidth = 1.5;
            if (typeof this.overlayCtx.strokeRect === 'function') {
                this.overlayCtx.strokeRect(c.x, c.y, c.width, c.height);
            }
            this.overlayCtx.restore();
        }

        // Guides
        if (this.showGuides) {
            this.overlayCtx.save();
            this.overlayCtx.strokeStyle = '#00ffff';
            this.overlayCtx.lineWidth = 1;
            for (const h of this.guides.horizontal) {
                this.overlayCtx.beginPath();
                this.overlayCtx.moveTo(0, h);
                this.overlayCtx.lineTo(this.width, h);
                this.overlayCtx.stroke();
            }
            for (const v of this.guides.vertical) {
                this.overlayCtx.beginPath();
                this.overlayCtx.moveTo(v, 0);
                this.overlayCtx.lineTo(v, this.height);
                this.overlayCtx.stroke();
            }
            this.overlayCtx.restore();
        }

        const overlayStrokes = [];
        if (Array.isArray(this._pendingNativeBrushStrokes) && this._pendingNativeBrushStrokes.length > 0) {
            overlayStrokes.push(...this._pendingNativeBrushStrokes);
        }
        if (this._nativeBrushStroke && this._nativeBrushStroke.points.length > 0) {
            overlayStrokes.push(this._nativeBrushStroke);
        }
        if (this.isInteracting && this._activeStrokePoints && this._activeStrokePoints.length > 0) {
            const activeLayer = this.getActiveLayer();
            if (activeLayer && (this.currentTool === 'pen' || this.currentTool === 'pencil' || this.currentTool === 'smudge')) {
                const rgb = this.currentTool === 'smudge'
                    ? { r: 160, g: 180, b: 210 }
                    : this.hexToRgb(this.foregroundColor || '#ffffff');
                const toolCfg = this.toolSettings[this.currentTool] || {};
                const size = toolCfg.size || (this.currentTool === 'pencil' ? 6 : (this.currentTool === 'pen' ? 8 : 24));
                const opacity = this.currentTool === 'pencil'
                    ? (toolCfg.opacity !== undefined ? toolCfg.opacity / 100 : 0.85)
                    : (this.currentTool === 'smudge' ? 0.22 : 1.0);
                const hardness = this.currentTool === 'pen'
                    ? (toolCfg.hardness !== undefined ? toolCfg.hardness / 100 : 0.9)
                    : (this.currentTool === 'smudge' ? 0.15 : 0.9);
                const taperStart = this.currentTool === 'pen'
                    ? (toolCfg.taperStart !== undefined ? toolCfg.taperStart / 100 : 0)
                    : 0;
                const taperEnd = this.currentTool === 'pen'
                    ? (toolCfg.taperEnd !== undefined ? toolCfg.taperEnd / 100 : 0)
                    : 0;
                overlayStrokes.push({
                    kind: this.currentTool,
                    originX: activeLayer.x || 0,
                    originY: activeLayer.y || 0,
                    color: [rgb.r | 0, rgb.g | 0, rgb.b | 0],
                    radius: Math.max(0.5, size / 2),
                    hardness,
                    opacity,
                    taperStart,
                    taperEnd,
                    isEraser: false,
                    points: this._activeStrokePoints.map(p => [p.x, p.y, p.pressure ?? 1.0])
                });
            }
        }
        if (overlayStrokes.length > 0) {
            const ctx = this.overlayCtx;
            if (ctx && typeof ctx.save === 'function') {
                for (const s of overlayStrokes) {
                    this._drawOverlayStroke(ctx, s);
                }
            }
        }

        // Live preview for Shape tool while dragging (matches drawShape 1:1)
        if (this.isInteracting && this.currentTool === 'shape' && this.shapeStart && this.lastPointer) {
            const ctx = this.overlayCtx;
            if (ctx && typeof ctx.save === 'function') {
                const x1 = this.shapeStart.x, y1 = this.shapeStart.y;
                const x2 = this.lastPointer.x, y2 = this.lastPointer.y;
                const x = Math.min(x1, x2), y = Math.min(y1, y2);
                const w = Math.abs(x2 - x1), h = Math.abs(y2 - y1);
                const shapeCfg = this.toolSettings.shape || { type: 'rectangle', fill: true, stroke: false, strokeWidth: 2, radius: 10 };
                ctx.save();
                ctx.fillStyle = this.foregroundColor || '#000000';
                ctx.strokeStyle = shapeCfg.type === 'line'
                    ? (this.foregroundColor || '#000000')
                    : (this.backgroundColor || '#ffffff');
                ctx.lineWidth = Math.max(1, shapeCfg.strokeWidth || 2);
                ctx.globalAlpha = 1.0;
                if (typeof ctx.beginPath === 'function') {
                    ctx.beginPath();
                    if (shapeCfg.type === 'line') {
                        ctx.moveTo(x1, y1);
                        ctx.lineTo(x2, y2);
                    } else if (shapeCfg.type === 'ellipse' && typeof ctx.ellipse === 'function') {
                        ctx.ellipse(x + w / 2, y + h / 2, Math.max(0.5, w / 2), Math.max(0.5, h / 2), 0, 0, Math.PI * 2);
                    } else if (shapeCfg.type === 'rounded' && typeof ctx.roundRect === 'function') {
                        const rad = Math.min(shapeCfg.radius || 10, w / 2, h / 2);
                        ctx.roundRect(x, y, w, h, Math.max(0, rad));
                    } else if (typeof ctx.rect === 'function') {
                        ctx.rect(x, y, w, h);
                    }
                    if (shapeCfg.fill && shapeCfg.type !== 'line' && typeof ctx.fill === 'function') ctx.fill();
                    if ((shapeCfg.stroke || shapeCfg.type === 'line') && typeof ctx.stroke === 'function') ctx.stroke();
                } else if (shapeCfg.fill && shapeCfg.type !== 'line' && typeof ctx.fillRect === 'function') {
                    ctx.fillRect(x, y, w, h);
                }
                ctx.restore();
            }
        }

        // Live preview guide for Gradient tool while dragging
        if (this.isInteracting && this.currentTool === 'gradient' && this.gradientStart && this.lastPointer) {
            const ctx = this.overlayCtx;
            if (ctx && typeof ctx.save === 'function' && typeof ctx.beginPath === 'function' && typeof ctx.stroke === 'function') {
                const x1 = this.gradientStart.x, y1 = this.gradientStart.y;
                const x2 = this.lastPointer.x, y2 = this.lastPointer.y;
                ctx.save();
                ctx.strokeStyle = '#000000';
                ctx.lineWidth = 3;
                ctx.beginPath();
                ctx.moveTo(x1, y1);
                ctx.lineTo(x2, y2);
                ctx.stroke();
                ctx.strokeStyle = '#ffffff';
                ctx.lineWidth = 1.5;
                ctx.beginPath();
                ctx.moveTo(x1, y1);
                ctx.lineTo(x2, y2);
                ctx.stroke();
                if (this.toolSettings.gradient && this.toolSettings.gradient.type === 'radial' && typeof ctx.arc === 'function') {
                    const rad = Math.hypot(x2 - x1, y2 - y1);
                    if (typeof ctx.setLineDash === 'function') ctx.setLineDash([4, 4]);
                    ctx.beginPath();
                    ctx.arc(x1, y1, rad, 0, Math.PI * 2);
                    ctx.stroke();
                    if (typeof ctx.setLineDash === 'function') ctx.setLineDash([]);
                }
                if (typeof ctx.arc === 'function' && typeof ctx.fill === 'function') {
                    ctx.fillStyle = this.foregroundColor || '#ffffff';
                    ctx.beginPath();
                    ctx.arc(x1, y1, 5, 0, Math.PI * 2);
                    ctx.fill();
                    ctx.stroke();
                    ctx.fillStyle = this.backgroundColor || '#000000';
                    ctx.beginPath();
                    ctx.arc(x2, y2, 5, 0, Math.PI * 2);
                    ctx.fill();
                    ctx.stroke();
                }
                ctx.restore();
            }
        }

        if (this.interactiveSession) {
            this._renderInteractiveOverlay();
        }

        if (this._distanceMeasurement && typeof LayerDistances !== 'undefined') {
            LayerDistances.drawDistances(this.overlayCtx, this._distanceMeasurement, this.viewport ? this.viewport.zoom : 1);
        }

        if (this._eyedropperSample && typeof SampleRingOverlay !== 'undefined') {
            SampleRingOverlay.drawSampleRing(this.overlayCtx, this._eyedropperSample, {
                previousColor: this.foregroundColor || '#000000',
                zoom: this.viewport ? this.viewport.zoom : 1
            });
        }

        if (this.currentTool === 'perspective-crop' && this.perspectiveCropQuad && typeof PerspectiveCropTool !== 'undefined') {
            PerspectiveCropTool.drawOverlay(this.overlayCtx, this.perspectiveCropQuad, {
                zoom: this.viewport ? this.viewport.zoom : 1,
                activeCorner: this._perspectiveCropCorner ?? -1,
                width: this.width,
                height: this.height
            });
        }
    }

    startMarchingAntsLoop() {
        if (this.isHeadless || typeof window === 'undefined' || typeof process !== 'undefined') return;
        let lastTick = 0;
        const loop = (now) => {
            if (this.selection && (now - lastTick >= 110)) {
                lastTick = now;
                this.selectionOffset = (this.selectionOffset + 1) % 8;
                this.renderOverlay();
            }
            if (typeof requestAnimationFrame === 'function') {
                requestAnimationFrame(loop);
            }
        };
        if (typeof requestAnimationFrame === 'function') {
            requestAnimationFrame(loop);
        }
    }

    _canUseNativeBrush() {
        const rust = this._rustBackend();
        return !!(rust && typeof rust.paintBrush === 'function');
    }

    _beginNativeBrushStroke(layer, docX, docY, isEraser) {
        const settings = isEraser ? this.toolSettings.eraser : this.toolSettings.brush;
        const targetMask = !!(layer.hasMask && layer.maskCtx && (this.isMaskAlone || this.maskMoveTarget === layer));
        const pos = targetMask ? this.maskPosition(layer) : { x: layer.x, y: layer.y };
        const rgb = this.hexToRgb(this.foregroundColor || '#ffffff');
        this._nativeBrushStroke = {
            layer,
            isEraser,
            targetMask,
            originX: pos.x,
            originY: pos.y,
            color: [rgb.r | 0, rgb.g | 0, rgb.b | 0],
            radius: Math.max(0.5, (settings.size || 20) / 2),
            hardness: Math.max(0, Math.min(1, (settings.hardness ?? 80) / 100)),
            opacity: Math.max(0, Math.min(1, (settings.opacity ?? 100) / 100)),
            points: [[docX - pos.x, docY - pos.y]]
        };
    }

    _drawOverlayStroke(ctx, s) {
        if (!ctx || !s || !s.points || s.points.length === 0) return;
        const ox = s.originX || 0;
        const oy = s.originY || 0;
        const r = Math.max(0.5, s.radius || 4);
        const hardness = s.hardness !== undefined ? Math.max(0, Math.min(1, s.hardness)) : 0.8;
        const opacity = s.isEraser
            ? Math.max(0.25, Math.min(0.7, s.opacity ?? 1))
            : Math.max(0.05, Math.min(1.0, s.opacity ?? 1));
        const rgbStr = s.isEraser
            ? '255, 255, 255'
            : `${s.color[0]}, ${s.color[1]}, ${s.color[2]}`;

        ctx.save();
        // Match Rust `paint.rs` & `brushes_warp.rs` geometry 1:1:
        // - Brush & Eraser: outer = (hardness >= 0.95) ? r + 0.5 : r; edge = max(1, r * (1 - hardness))
        // - Pen: r_base * clamp(pressure, 0.1, 1.5) * min(taper_s, taper_e), parabolic falloff from hard*rad to rad, step = max(0.5, r*0.25)
        // - Pencil: r_base * (0.5 + 0.5 * pressure) + parabolic falloff (1 - (d/rad)^2)
        // - Smudge: soft neutral trail matching smudge radius
        const useSoftDabs = (hardness < 0.98 || opacity < 0.99 || s.kind === 'pen' || s.kind === 'pencil' || s.kind === 'smudge') && typeof ctx.createRadialGradient === 'function';
        if (useSoftDabs) {
            const stampDab = (x, y, rad, p) => {
                if (s.kind === 'pencil') {
                    const outer = Math.max(0.5, rad);
                    const effOp = opacity * Math.max(0.15, Math.min(1.0, p));
                    const grad = ctx.createRadialGradient(x, y, 0, x, y, outer);
                    grad.addColorStop(0, `rgba(${rgbStr}, ${effOp.toFixed(3)})`);
                    grad.addColorStop(0.5, `rgba(${rgbStr}, ${(effOp * 0.72).toFixed(3)})`);
                    grad.addColorStop(1, `rgba(${rgbStr}, 0)`);
                    ctx.fillStyle = grad;
                    ctx.beginPath();
                    ctx.arc(x, y, outer, 0, Math.PI * 2);
                    ctx.fill();
                    return;
                }
                if (s.kind === 'pen') {
                    const outer = Math.max(0.5, rad);
                    const inner = Math.max(0, Math.min(outer, outer * hardness));
                    const grad = ctx.createRadialGradient(x, y, inner, x, y, outer);
                    grad.addColorStop(0, `rgba(${rgbStr}, ${opacity.toFixed(3)})`);
                    grad.addColorStop(0.5, `rgba(${rgbStr}, ${(opacity * 0.75).toFixed(3)})`);
                    grad.addColorStop(1, `rgba(${rgbStr}, 0)`);
                    ctx.fillStyle = grad;
                    ctx.beginPath();
                    ctx.arc(x, y, outer, 0, Math.PI * 2);
                    ctx.fill();
                    return;
                }
                const outer = hardness >= 0.95 ? rad + 0.5 : rad;
                const edge = Math.max(1, rad * (1 - hardness));
                const inner = Math.max(0, outer - edge);
                const grad = ctx.createRadialGradient(x, y, inner, x, y, outer);
                grad.addColorStop(0, `rgba(${rgbStr}, ${opacity.toFixed(3)})`);
                grad.addColorStop(1, `rgba(${rgbStr}, 0)`);
                ctx.fillStyle = grad;
                ctx.beginPath();
                ctx.arc(x, y, outer, 0, Math.PI * 2);
                ctx.fill();
            };

            if (s.kind === 'pen') {
                const rBase = Math.max(0.5, Math.min(200, r));
                const ts = Math.max(0, Math.min(0.45, s.taperStart ?? 0));
                const te = Math.max(0, Math.min(0.45, s.taperEnd ?? 0));
                const hasTaper = ts > 1e-4 || te > 1e-4;
                // Fast, crisp path when no tapering is active: exact diameter 2 * rBase, zero lag
                if (!hasTaper) {
                    ctx.lineCap = 'round';
                    ctx.lineJoin = 'round';
                    ctx.lineWidth = Math.max(1, rBase * 2);
                    ctx.globalAlpha = opacity;
                    ctx.strokeStyle = `rgb(${rgbStr})`;
                    ctx.fillStyle = ctx.strokeStyle;
                    if (s.points.length === 1) {
                        ctx.beginPath();
                        ctx.arc(s.points[0][0] + ox, s.points[0][1] + oy, rBase, 0, Math.PI * 2);
                        ctx.fill();
                    } else {
                        ctx.beginPath();
                        ctx.moveTo(s.points[0][0] + ox, s.points[0][1] + oy);
                        for (let i = 1; i < s.points.length; i++) {
                            ctx.lineTo(s.points[i][0] + ox, s.points[i][1] + oy);
                        }
                        ctx.stroke();
                    }
                    ctx.restore();
                    return;
                }
                // Tapered pen: fast solid circles (no per-dab radialGradient overhead) matching Rust rad
                ctx.fillStyle = `rgba(${rgbStr}, ${opacity.toFixed(3)})`;
                if (s.points.length === 1) {
                    const first = s.points[0];
                    const p = Math.max(0.1, Math.min(1.5, first[2] ?? 1));
                    ctx.beginPath();
                    ctx.arc(first[0] + ox, first[1] + oy, Math.max(0.5, rBase * p), 0, Math.PI * 2);
                    ctx.fill();
                } else {
                    const cumLen = new Float64Array(s.points.length);
                    for (let i = 1; i < s.points.length; i++) {
                        cumLen[i] = cumLen[i - 1] + Math.hypot(s.points[i][0] - s.points[i - 1][0], s.points[i][1] - s.points[i - 1][1]);
                    }
                    const totalLen = Math.max(1e-3, cumLen[s.points.length - 1]);
                    const stepDenom = Math.max(1.0, rBase * 0.4);
                    ctx.beginPath();
                    for (let i = 1; i < s.points.length; i++) {
                        const p0 = s.points[i - 1];
                        const p1 = s.points[i];
                        const segLen = Math.hypot(p1[0] - p0[0], p1[1] - p0[1]);
                        const steps = Math.max(1, Math.ceil(segLen / stepDenom));
                        const p0Pr = p0[2] ?? 1;
                        const p1Pr = p1[2] ?? 1;
                        for (let st = 0; st <= steps; st++) {
                            const t = st / steps;
                            const x = p0[0] + (p1[0] - p0[0]) * t + ox;
                            const y = p0[1] + (p1[1] - p0[1]) * t + oy;
                            const pr = Math.max(0.1, Math.min(1.5, p0Pr + (p1Pr - p0Pr) * t));
                            const arc = (cumLen[i - 1] + segLen * t) / totalLen;
                            const taperS = (ts > 1e-4 && arc < ts) ? (arc / ts) : 1.0;
                            const taperE = (te > 1e-4 && arc > 1.0 - te) ? ((1.0 - arc) / te) : 1.0;
                            const rad = Math.max(0.5, rBase * pr * Math.min(taperS, taperE));
                            ctx.moveTo(x + rad, y);
                            ctx.arc(x, y, rad, 0, Math.PI * 2);
                        }
                    }
                    ctx.fill();
                }
                ctx.restore();
                return;
            }

            const radiusForPoint = (p) => {
                if (s.kind === 'pencil') return Math.max(0.5, r * (0.5 + 0.5 * p));
                return r;
            };
            const first = s.points[0];
            const firstP = first[2] ?? 1;
            stampDab(first[0] + ox, first[1] + oy, radiusForPoint(firstP), firstP);
            const spacing = s.kind === 'pencil' ? Math.max(0.75, r * 0.35) : Math.max(1, r * 0.4);
            let prevX = first[0], prevY = first[1], prevP = firstP;
            let carry = 0;
            for (let i = 1; i < s.points.length; i++) {
                const pt = s.points[i];
                const dx = pt[0] - prevX;
                const dy = pt[1] - prevY;
                const dist = Math.hypot(dx, dy);
                if (dist <= 1e-4) continue;
                const curP = pt[2] ?? 1;
                let d = spacing - carry;
                while (d <= dist) {
                    const t = d / dist;
                    const p = prevP + (curP - prevP) * t;
                    stampDab(prevX + dx * t + ox, prevY + dy * t + oy, radiusForPoint(p), p);
                    d += spacing;
                }
                carry = dist - (d - spacing);
                prevX = pt[0]; prevY = pt[1]; prevP = curP;
            }
            ctx.restore();
            return;
        }

        ctx.lineCap = 'round';
        ctx.lineJoin = 'round';
        ctx.lineWidth = Math.max(1, (hardness >= 0.95 ? r + 0.5 : r) * 2);
        ctx.globalAlpha = opacity;
        ctx.strokeStyle = `rgb(${rgbStr})`;
        ctx.fillStyle = ctx.strokeStyle;
        if (s.points.length === 1) {
            if (typeof ctx.beginPath === 'function' && typeof ctx.arc === 'function') {
                ctx.beginPath();
                ctx.arc(s.points[0][0] + ox, s.points[0][1] + oy, r, 0, Math.PI * 2);
                ctx.fill();
            }
        } else if (typeof ctx.beginPath === 'function') {
            ctx.beginPath();
            ctx.moveTo(s.points[0][0] + ox, s.points[0][1] + oy);
            for (let i = 1; i < s.points.length; i++) {
                ctx.lineTo(s.points[i][0] + ox, s.points[i][1] + oy);
            }
            ctx.stroke();
        }
        ctx.restore();
    }

    _removePendingBrushStroke(stroke) {
        if (!Array.isArray(this._pendingNativeBrushStrokes)) return;
        const idx = this._pendingNativeBrushStrokes.indexOf(stroke);
        if (idx !== -1) {
            this._pendingNativeBrushStrokes.splice(idx, 1);
            this.renderOverlay();
        }
    }

    _clearPendingBrushStrokesFor(snapshot = null) {
        if (!Array.isArray(this._pendingNativeBrushStrokes) || this._pendingNativeBrushStrokes.length === 0) return;
        const before = this._pendingNativeBrushStrokes.length;
        if (!snapshot) {
            this._pendingNativeBrushStrokes = [];
        } else {
            const targetRev = snapshot.revision;
            this._pendingNativeBrushStrokes = this._pendingNativeBrushStrokes.filter(
                s => !s._committed || (s._targetRevision !== undefined && targetRev !== undefined && s._targetRevision > targetRev)
            );
        }
        if (this._pendingNativeBrushStrokes.length !== before) {
            this.renderOverlay();
        }
    }

    _commitNativeBrushStroke(stroke) {
        if (!stroke || !stroke.layer || !stroke.points.length) return false;
        const layer = stroke.layer;
        const label = stroke.isEraser ? 'ERASER stroke' : 'BRUSH stroke';
        const mask = stroke.targetMask ? null : this._activeMaskForLayer(layer);
        const brushSpec = {
            color: stroke.color,
            radius: stroke.radius,
            hardness: stroke.hardness,
            opacity: stroke.opacity,
            erase: stroke.isEraser,
            points: stroke.points,
            spacing: 0.2
        };
        if (!Array.isArray(this._pendingNativeBrushStrokes)) {
            this._pendingNativeBrushStrokes = [];
        }
        this._pendingNativeBrushStrokes.push(stroke);
        const started = this._applyRustPixelOp(
            layer,
            label,
            (rust, px, _, at) => this._paintStroke(rust, px, at, brushSpec, mask),
            {
                targetMask: stroke.targetMask,
                onApplied: () => {
                    stroke._committed = true;
                    const snap = this.history[this.historyIndex];
                    stroke._targetRevision = snap ? snap.revision : undefined;
                    // If Canvas 2D rendered synchronously (no async NativeRaster present pending), clear immediately.
                    const awaitingNative = Boolean(
                        this.nativeRaster &&
                        typeof this.nativeRaster.canPresent === 'function' &&
                        this.nativeRaster.canPresent(this)
                    );
                    if (!awaitingNative) {
                        this._removePendingBrushStroke(stroke);
                    }
                },
                onCancelled: () => this._removePendingBrushStroke(stroke)
            }
        );
        if (!started) {
            this._removePendingBrushStroke(stroke);
        }
        return started;
    }

    // On a large original only the square around the stroke travels to Rust and back
    async _paintStroke(rust, px, at, spec, mask) {
        if (!at.isOriginal) return rust.paintBrush(px, at.width, at.height, spec, mask);
        const radius = at.length(spec.radius);
        const points = spec.points.map(([x, y, ...rest]) => [at.x(x), at.y(y), ...rest]);
        const pad = Math.ceil(radius) + 2;
        const xs = points.map(p => p[0]), ys = points.map(p => p[1]);
        const least = list => list.reduce((a, b) => Math.min(a, b)), most = list => list.reduce((a, b) => Math.max(a, b));
        const x = Math.max(0, Math.floor(least(xs)) - pad), y = Math.max(0, Math.floor(least(ys)) - pad);
        const width = Math.min(at.width, Math.ceil(most(xs)) + pad) - x;
        const height = Math.min(at.height, Math.ceil(most(ys)) + pad) - y;
        if (width <= 0 || height <= 0) return px;
        const patch = new Uint8ClampedArray(width * height * 4);
        const row = i => ((y + i) * at.width + x) * 4;
        for (let i = 0; i < height; i++) patch.set(px.subarray(row(i), row(i) + width * 4), i * width * 4);
        const out = await rust.paintBrush(patch, width, height, {
            ...spec, radius, points: points.map(([a, b, ...rest]) => [a - x, b - y, ...rest])
        }, at.mask(mask, { x, y, width, height }));
        if (out?.length !== patch.length) throw new Error('Invalid brush output');
        for (let i = 0; i < height; i++) px.set(out.subarray(i * width * 4, (i + 1) * width * 4), row(i));
        return px;
    }

    pointerCancel() {
        this._recordBlurStroke();
        this._endCloneStroke();
        this._nativeBrushStroke = null;
        this._activeStrokePoints = null;
        this.isInteracting = false;
        this.renderOverlay();
    }

    // --- Interactive Tool Handlers ---

    pointerDown(docX, docY, button = 0, shift = false, alt = false) {
        this.isInteracting = true;
        this.lastPointer = { x: docX, y: docY };

        if (button === 1 || this.currentTool === 'hand') {
            // Middle button or hand tool -> Pan
            return;
        }

        if (this.interactiveSession) {
            this._handleInteractivePointerDown(docX, docY);
            return;
        }

        const activeLayer = this.getActiveLayer();

        switch (this.currentTool) {
            case 'move':
                if (activeLayer && this.maskMoveTarget === activeLayer && activeLayer.maskLinked === false) break;
                if (alt && activeLayer) {
                    // Alt+drag duplicates layer
                    this.duplicateLayer();
                }
                // Auto-select top layer under cursor if not clicked on active
                this.selectLayerUnderPoint(docX, docY);
                this.updateTransformBox();
                break;

            case 'brush':
                if (activeLayer) {
                    if (this._canUseNativeBrush()) {
                        this._beginNativeBrushStroke(activeLayer, docX, docY, false);
                        this.renderOverlay();
                        return;
                    }
                    this.drawBrushStroke(docX, docY, false);
                }
                break;

            case 'pen':
            case 'pencil':
            case 'smudge':
                if (activeLayer) {
                    this._activeStrokePoints = [{ x: docX - activeLayer.x, y: docY - activeLayer.y, pressure: 1.0 }];
                    this.renderOverlay();
                }
                break;

            case 'eraser':
                if (activeLayer) {
                    if (this._canUseNativeBrush()) {
                        this._beginNativeBrushStroke(activeLayer, docX, docY, true);
                        this.renderOverlay();
                        return;
                    }
                    this.drawBrushStroke(docX, docY, true);
                }
                break;

            case 'eyedropper':
                this.sampleColorAt(docX, docY);
                break;

            case 'clone':
                if (alt) {
                    this.setCloneSource(docX, docY);
                    this.notifyStatus(`Clone source set to (${Math.round(docX)}, ${Math.round(docY)})`);
                } else if (this.samplePoint && activeLayer && !activeLayer.isGroup) {
                    this._cloneStroke = this._beginCloneStroke(activeLayer, docX, docY);
                    this._cloneTo(this._cloneStroke, docX, docY);
                } else {
                    this.notifyStatus('Hold Alt and click to set Clone Stamp source first.');
                }
                break;

            case 'heal':
                if (alt) {
                    this.samplePoint = { x: docX, y: docY };
                    this.notifyStatus(`Sample point set to (${Math.round(docX)}, ${Math.round(docY)})`);
                } else if (activeLayer) {
                    const radius = Math.max(2, (this.toolSettings.spotHealing?.size || 24) / 2);
                    this.applySpotHealing(docX, docY, radius);
                }
                break;

            case 'blur':
                if (activeLayer) {
                    const radius = Math.max(2, (this.toolSettings.brush?.size || 24) / 2);
                    const targetMask = !!(activeLayer.hasMask && (this.isMaskAlone || this.maskMoveTarget === activeLayer));
                    this.applyBlurBrush(docX, docY, radius, 0.8, targetMask);
                }
                break;

            case 'marquee':
                this.dragStart = { x: docX, y: docY };
                break;

            case 'lasso':
                this.lassoPoints = [{ x: docX, y: docY }];
                break;

            case 'wand':
                this.magicWandSelect(docX, docY, this.toolSettings.wand.tolerance, this.toolSettings.wand.contiguous);
                break;

            case 'object-select':
                this.selectObjectAt(docX, docY);
                break;

            case 'perspective-crop':
                if (typeof PerspectiveCropTool !== 'undefined') {
                    if (!this.perspectiveCropQuad) {
                        this.perspectiveCropQuad = PerspectiveCropTool.createQuad(this.width, this.height, 0.1);
                    }
                    const zoom = this.viewport ? this.viewport.zoom : 1;
                    this._perspectiveCropCorner = PerspectiveCropTool.hitTestCorner(
                        this.perspectiveCropQuad, docX, docY, 16 / Math.max(0.1, zoom)
                    );
                    this.renderOverlay();
                }
                break;

            case 'gradient':
                this.gradientStart = { x: docX, y: docY };
                break;

            case 'shape':
                this.shapeStart = { x: docX, y: docY };
                break;

            case 'crop':
                if (!this.cropBox) {
                    this.cropBox = { x: 0, y: 0, width: this.width, height: this.height };
                }
                this.cropStart = { x: docX, y: docY };
                break;

            case 'type':
                this.placeText(docX, docY);
                break;
        }

        this.render();
    }

    pointerMove(docX, docY, buttons = 1, shift = false, alt = false) {
        if (this.interactiveSession) {
            this._handleInteractivePointerMove(docX, docY);
            this.lastPointer = { x: docX, y: docY };
            return;
        }
        if (!this.isInteracting) {
            let needsOverlay = false;
            if (alt && this.currentTool === 'move' && typeof LayerDistances !== 'undefined') {
                const active = this.getActiveLayer();
                const hovered = LayerDistances.hitTestHoverLayer(this.layers, active ? active.id : null, docX, docY);
                this._distanceMeasurement = LayerDistances.computeDistances(
                    LayerDistances.rectOfLayer(active),
                    hovered ? LayerDistances.rectOfLayer(hovered) : null,
                    { width: this.width, height: this.height }
                );
                needsOverlay = true;
            } else if (this._distanceMeasurement) {
                this._distanceMeasurement = null;
                needsOverlay = true;
            }

            if (this.currentTool === 'eyedropper' && typeof SampleRingOverlay !== 'undefined' &&
                docX >= 0 && docY >= 0 && docX < this.width && docY < this.height) {
                this._eyedropperSample = SampleRingOverlay.sampleGridFromContext(this.ctx, this.width, this.height, docX, docY, 5);
                needsOverlay = true;
            } else if (this._eyedropperSample) {
                this._eyedropperSample = null;
                needsOverlay = true;
            }
            if (needsOverlay) this.renderOverlay();
            return;
        }
        if (this._distanceMeasurement) {
            this._distanceMeasurement = null;
        }
        const dx = docX - this.lastPointer.x;
        const dy = docY - this.lastPointer.y;

        const activeLayer = this.getActiveLayer();

        switch (this.currentTool) {
            case 'move':
                if (activeLayer) {
                    if (activeLayer.maskLinked === false && this.maskMoveTarget === activeLayer) {
                        this.shiftMask(activeLayer, dx, dy);
                        this.render();
                        break;
                    }
                    if (activeLayer.hasMask && activeLayer.maskLinked === false && !activeLayer.maskPlacement) {
                        this.shiftMask(activeLayer, 0, 0);
                    } else if (activeLayer.maskLinked !== false && activeLayer.maskPlacement) {
                        this.shiftMask(activeLayer, dx, dy);
                    }
                    activeLayer.x += dx;
                    activeLayer.y += dy;
                    this.updateTransformBox();
                    this.render();
                }
                break;

            case 'brush':
                if (activeLayer) {
                    const smoothing = this.toolSettings.brush?.smoothing || 0;
                    let targetX = docX, targetY = docY;
                    if (smoothing > 0) {
                        const factor = 1 - Math.min(0.95, smoothing / 100);
                        targetX = this.lastPointer.x + (docX - this.lastPointer.x) * factor;
                        targetY = this.lastPointer.y + (docY - this.lastPointer.y) * factor;
                    }
                    if (this._nativeBrushStroke && this._nativeBrushStroke.layer === activeLayer) {
                        this._nativeBrushStroke.points.push([
                            targetX - this._nativeBrushStroke.originX,
                            targetY - this._nativeBrushStroke.originY
                        ]);
                        this.renderOverlay();
                        this.lastPointer = { x: targetX, y: targetY };
                        return;
                    }
                    this.drawBrushLine(this.lastPointer.x, this.lastPointer.y, targetX, targetY, false);
                    this.render();
                    this.lastPointer = { x: targetX, y: targetY };
                    return;
                }
                break;

            case 'eraser':
                if (activeLayer) {
                    if (this._nativeBrushStroke && this._nativeBrushStroke.layer === activeLayer) {
                        this._nativeBrushStroke.points.push([
                            docX - this._nativeBrushStroke.originX,
                            docY - this._nativeBrushStroke.originY
                        ]);
                        this.renderOverlay();
                        this.lastPointer = { x: docX, y: docY };
                        return;
                    }
                    this.drawBrushLine(this.lastPointer.x, this.lastPointer.y, docX, docY, true);
                    this.render();
                }
                break;

            case 'pen':
            case 'pencil':
            case 'smudge':
                if (activeLayer && this._activeStrokePoints) {
                    const lx = docX - activeLayer.x, ly = docY - activeLayer.y;
                    const last = this._activeStrokePoints[this._activeStrokePoints.length - 1];
                    const dist = Math.hypot(lx - last.x, ly - last.y);
                    // Keep full consistent pressure for Pen with mouse so diameter never shrinks unexpectedly;
                    // Pencil uses mild velocity modulation for natural graphite shading.
                    const pressure = this.currentTool === 'pencil'
                        ? Math.max(0.5, Math.min(1.0, 1.0 - dist / 120))
                        : 1.0;
                    this._activeStrokePoints.push({ x: lx, y: ly, pressure });
                    this.renderOverlay();
                }
                break;

            case 'shape':
            case 'gradient':
                this.lastPointer = { x: docX, y: docY };
                this.renderOverlay();
                return;

            case 'clone':
                if (this._cloneStroke) this._cloneTo(this._cloneStroke, docX, docY);
                break;

            case 'heal':
                if (activeLayer && !alt) {
                    const radius = Math.max(2, (this.toolSettings.spotHealing?.size || 24) / 2);
                    this.applySpotHealing(docX, docY, radius);
                    this.render();
                }
                break;

            case 'blur':
                if (activeLayer) {
                    const radius = Math.max(2, (this.toolSettings.brush?.size || 24) / 2);
                    const targetMask = !!(activeLayer.hasMask && (this.isMaskAlone || this.maskMoveTarget === activeLayer));
                    this.applyBlurBrush(docX, docY, radius, 0.8, targetMask);
                    this.render();
                }
                break;

            case 'marquee':
                if (this.dragStart) {
                    const x = Math.min(this.dragStart.x, docX);
                    const y = Math.min(this.dragStart.y, docY);
                    let w = Math.abs(docX - this.dragStart.x);
                    let h = Math.abs(docY - this.dragStart.y);
                    if (shift) {
                        const s = Math.max(w, h);
                        w = s;
                        h = s;
                    }
                    this.setRectSelection(x, y, w, h, this.toolSettings.marquee.type === 'ellipse');
                }
                break;

            case 'lasso':
                if (this.lassoPoints) {
                    this.lassoPoints.push({ x: docX, y: docY });
                    this.updateLassoSelection();
                }
                break;

            case 'crop':
                if (this.cropStart) {
                    const cx0 = Math.max(0, Math.min(this.width, this.cropStart.x));
                    const cy0 = Math.max(0, Math.min(this.height, this.cropStart.y));
                    let cx1 = Math.max(0, Math.min(this.width, docX));
                    let cy1 = Math.max(0, Math.min(this.height, docY));
                    let cw = Math.abs(cx1 - cx0);
                    let ch = Math.abs(cy1 - cy0);
                    if (shift) {
                        const side = Math.max(cw, ch);
                        cw = side;
                        ch = side;
                        cx1 = cx0 + (docX >= cx0 ? side : -side);
                        cy1 = cy0 + (docY >= cy0 ? side : -side);
                    }
                    const x = Math.max(0, Math.min(cx0, cx1));
                    const y = Math.max(0, Math.min(cy0, cy1));
                    this.cropBox = {
                        x: Math.round(x),
                        y: Math.round(y),
                        width: Math.max(1, Math.min(this.width - Math.round(x), Math.round(cw))),
                        height: Math.max(1, Math.min(this.height - Math.round(y), Math.round(ch)))
                    };
                    this.renderOverlay();
                }
                break;

            case 'perspective-crop':
                if (this.perspectiveCropQuad && this._perspectiveCropCorner >= 0 && this._perspectiveCropCorner < 4) {
                    this.perspectiveCropQuad[this._perspectiveCropCorner] = {
                        x: Math.max(0, Math.min(this.width, docX)),
                        y: Math.max(0, Math.min(this.height, docY))
                    };
                    this.renderOverlay();
                }
                break;
        }

        this.lastPointer = { x: docX, y: docY };
    }

    pointerUp() {
        // First, so that switching tools mid-stroke can't leave it without an undo step
        this._recordBlurStroke();
        this._endCloneStroke();
        if (this.currentTool === 'perspective-crop') {
            this._perspectiveCropCorner = -1;
            this.isInteracting = false;
            this.renderOverlay();
            return;
        }
        if (this.interactiveSession) {
            this.isInteracting = false;
            this._handleInteractivePointerUp();
            return;
        }
        if (!this.isInteracting) return;
        this.isInteracting = false;

        switch (this.currentTool) {
            case 'brush':
            case 'eraser':
                if (this._nativeBrushStroke) {
                    const stroke = this._nativeBrushStroke;
                    this._nativeBrushStroke = null;
                    this._commitNativeBrushStroke(stroke);
                    this.renderOverlay();
                    return;
                }
                this.recordHistory(this.currentTool.toUpperCase() + ' stroke');
                break;
            case 'clone':
                // Recorded by _endCloneStroke above
                break;
            case 'heal':
                // applySpotHealing records its own history step when applied
                break;
            case 'blur':
                // Recorded by _recordBlurStroke above
                break;

            case 'pen':
                if (this._activeStrokePoints && this._activeStrokePoints.length > 0) {
                    const s = this.toolSettings.pen || { size: 8, hardness: 90, taperStart: 0, taperEnd: 0 };
                    const pts = this._activeStrokePoints;
                    this._activeStrokePoints = null;
                    this.applyPenStroke(pts, {
                        radius: Math.max(0.5, s.size / 2),
                        hardness: (s.hardness !== undefined ? s.hardness : 90) / 100,
                        taperStart: (s.taperStart !== undefined ? s.taperStart : 0) / 100,
                        taperEnd: (s.taperEnd !== undefined ? s.taperEnd : 0) / 100
                    });
                    this.renderOverlay();
                }
                break;

            case 'pencil':
                if (this._activeStrokePoints && this._activeStrokePoints.length > 0) {
                    const s = this.toolSettings.pencil || { size: 6, grain: 65, opacity: 85 };
                    const pts = this._activeStrokePoints;
                    this._activeStrokePoints = null;
                    this.applyPencilStroke(pts, {
                        radius: Math.max(0.5, s.size / 2),
                        grain: (s.grain !== undefined ? s.grain : 65) / 100,
                        opacity: (s.opacity !== undefined ? s.opacity : 85) / 100
                    });
                    this.renderOverlay();
                }
                break;

            case 'smudge':
                if (this._activeStrokePoints && this._activeStrokePoints.length >= 2) {
                    const s = this.toolSettings.smudge || { size: 24, strength: 60 };
                    const pts = this._activeStrokePoints;
                    this._activeStrokePoints = null;
                    this.applySmudgeStroke(pts, {
                        radius: Math.max(1, s.size / 2),
                        strength: (s.strength !== undefined ? s.strength : 60) / 100
                    });
                    this.renderOverlay();
                } else {
                    this._activeStrokePoints = null;
                    this.renderOverlay();
                }
                break;

            case 'move':
                this.recordHistory(this.maskMoveTarget === this.getActiveLayer() ? 'Move mask' : 'Move layer');
                break;

            case 'gradient':
                if (this.gradientStart && this.lastPointer) {
                    this.applyGradient(this.gradientStart.x, this.gradientStart.y, this.lastPointer.x, this.lastPointer.y);
                    this.gradientStart = null;
                }
                break;

            case 'shape':
                if (this.shapeStart && this.lastPointer) {
                    this.drawShape(this.shapeStart.x, this.shapeStart.y, this.lastPointer.x, this.lastPointer.y);
                    this.shapeStart = null;
                }
                break;

            case 'lasso':
                if (this.lassoPoints && this.lassoPoints.length > 2) {
                    this.finalizeLassoSelection();
                    this.lassoPoints = null;
                }
                break;
        }

        this.render();
    }

    // --- Brush & Drawing Algorithms ---

    drawBrushStroke(x, y, isEraser = false) {
        const layer = this.getActiveLayer();
        if (!layer) return;

        const ctx = layer.ctx;
        const localX = x - layer.x;
        const localY = y - layer.y;
        const settings = isEraser ? this.toolSettings.eraser : this.toolSettings.brush;

        ctx.save();
        if (isEraser) {
            ctx.globalCompositeOperation = 'destination-out';
        } else {
            ctx.globalCompositeOperation = 'source-over';
        }

        const radius = settings.size / 2;
        const opacity = (settings.opacity / 100);

        if (settings.hardness >= 95) {
            ctx.fillStyle = isEraser ? `rgba(0,0,0,${opacity})` : this.foregroundColor;
            ctx.globalAlpha = opacity;
            ctx.beginPath();
            ctx.arc(localX, localY, radius, 0, Math.PI * 2);
            ctx.fill();
        } else {
            const radGrad = ctx.createRadialGradient(localX, localY, radius * (settings.hardness / 100), localX, localY, radius);
            if (isEraser) {
                radGrad.addColorStop(0, `rgba(0,0,0,${opacity})`);
                radGrad.addColorStop(1, 'rgba(0,0,0,0)');
            } else {
                const color = this.hexToRgb(this.foregroundColor);
                radGrad.addColorStop(0, `rgba(${color.r},${color.g},${color.b},${opacity})`);
                radGrad.addColorStop(1, `rgba(${color.r},${color.g},${color.b},0)`);
            }
            ctx.fillStyle = radGrad;
            ctx.beginPath();
            ctx.arc(localX, localY, radius, 0, Math.PI * 2);
            ctx.fill();
        }
        ctx.restore();
    }

    drawBrushLine(x0, y0, x1, y1, isEraser = false) {
        const dist = Math.hypot(x1 - x0, y1 - y0);
        const settings = isEraser ? this.toolSettings.eraser : this.toolSettings.brush;
        const step = Math.max(1, settings.size * 0.2);
        const count = Math.ceil(dist / step);

        for (let i = 0; i <= count; i++) {
            const t = count === 0 ? 0 : i / count;
            const x = x0 + (x1 - x0) * t;
            const y = y0 + (y1 - y0) * t;
            this.drawBrushStroke(x, y, isEraser);
        }
    }

    // Clone Stamp copies the layer's own pixels, as they were when the stroke began, from a fixed
    // offset. Aligned strokes keep the first one's offset, others start at the source point again.
    _beginCloneStroke(layer, x, y) {
        const offset = (this.cloneSettings.aligned && this.cloneOffset) ||
            { x: Math.round(x - this.samplePoint.x), y: Math.round(y - this.samplePoint.y) };
        this.cloneOffset = offset;
        const stroke = this._newStroke(layer, { keepBefore: true });
        Object.assign(stroke, {
            offset, x, y, radius: (this.toolSettings.cloneStamp?.size || this.toolSettings.brush.size) / 2,
            mask: this._activeMaskForLayer(layer)
        });
        return stroke;
    }

    // Stamps along the line from the stroke's last point to this one
    _cloneTo(stroke, docX, docY) {
        const { layer, offset, radius, mask } = stroke;
        const x0 = stroke.x - layer.x, y0 = stroke.y - layer.y, x1 = docX - layer.x, y1 = docY - layer.y;
        stroke.x = docX;
        stroke.y = docY;
        this._inOrder(layer, 'Clone Stamp', () => {
            const patches = this._strokePatches(stroke);
            if (!patches) return;
            const { sx, sy } = patches, scale = Math.sqrt(sx * sy);
            const area = patches.clip((Math.min(x0, x1) - radius) * sx - 1, (Math.min(y0, y1) - radius) * sy - 1,
                (Math.max(x0, x1) + radius) * sx + 1, (Math.max(y0, y1) + radius) * sy + 1);
            if (!area) return;
            const image = patches.read(area), to = image.data;
            const from = patches.before({
                ...area, x: area.x - Math.round(offset.x * sx), y: area.y - Math.round(offset.y * sy)
            }).data;
            const selected = pixelGrid(layer, patches.isOriginal ? patches : null).mask(mask, area);
            const stride = patches.isOriginal ? area.width : layer.width;
            const start = patches.isOriginal ? 0 : area.y * stride + area.x;
            const dx = x1 - x0, dy = y1 - y0, length = dx * dx + dy * dy;
            for (let py = 0; py < area.height; py++) {
                const v = (area.y + py + 0.5) / sy;
                for (let px = 0; px < area.width; px++) {
                    const u = (area.x + px + 0.5) / sx;
                    const t = length ? Math.max(0, Math.min(1, ((u - x0) * dx + (v - y0) * dy) / length)) : 0;
                    let a = (radius - Math.hypot(u - x0 - dx * t, v - y0 - dy * t)) * scale + 0.5;
                    if (a <= 0) continue;
                    const i = (py * area.width + px) * 4;
                    a = Math.min(1, a) * from[i + 3] / 255;
                    if (selected) a *= selected[start + py * stride + px] / 255;
                    if (a <= 0) continue;
                    const under = to[i + 3] / 255 * (1 - a), sum = a + under;
                    for (let c = 0; c < 3; c++) to[i + c] = (from[i + c] * a + to[i + c] * under) / sum;
                    to[i + 3] = sum * 255;
                }
            }
            patches.write(area, image);
            stroke.changed = true;
            this.render();
        });
    }

    _endCloneStroke() {
        const stroke = this._cloneStroke;
        this._cloneStroke = null;
        if (stroke) this._endStroke(stroke, 'Clone Stamp');
    }

    applyGradient(x0, y0, x1, y1) {
        const layer = this.getActiveLayer();
        if (!layer) return;
        const lx0 = x0 - layer.x, ly0 = y0 - layer.y;
        const lx1 = x1 - layer.x, ly1 = y1 - layer.y;

        const rust = this._rustBackend();
        if (rust && typeof rust.paintGradient === 'function') {
            const fromRgb = this.hexToRgb(this.foregroundColor || '#ffffff');
            const toRgb = this.hexToRgb(this.backgroundColor || '#000000');
            const mask = this._activeMaskForLayer(layer);
            const gradientSpec = {
                start: [lx0, ly0],
                end: [lx1, ly1],
                from: [fromRgb.r | 0, fromRgb.g | 0, fromRgb.b | 0],
                to: [toRgb.r | 0, toRgb.g | 0, toRgb.b | 0],
                radial: this.toolSettings.gradient?.type === 'radial'
            };
            if (this._applyRustPixelOp(layer, 'Gradient', (r, px, _, at) =>
                r.paintGradient(px, at.width, at.height, {
                    ...gradientSpec,
                    start: [at.x(lx0), at.y(ly0)],
                    end: [at.x(lx1), at.y(ly1)]
                }, at.mask(mask))
            )) return;
        }

        const ctx = layer.ctx;
        const mask = this._activeMaskForLayer(layer);
        const before = mask ? new Uint8ClampedArray(ctx.getImageData(0, 0, layer.width, layer.height).data) : null;

        ctx.save();
        let grad;
        if (this.toolSettings.gradient.type === 'radial') {
            const r = Math.hypot(lx1 - lx0, ly1 - ly0);
            grad = ctx.createRadialGradient(lx0, ly0, 0, lx0, ly0, r);
        } else {
            grad = ctx.createLinearGradient(lx0, ly0, lx1, ly1);
        }

        grad.addColorStop(0, this.foregroundColor);
        grad.addColorStop(1, this.backgroundColor);
        ctx.fillStyle = grad;

        if (!mask && this.selection && this.selectionPath) {
            ctx.translate(-layer.x, -layer.y);
            ctx.clip(this.selectionPath);
            ctx.translate(layer.x, layer.y);
        }

        ctx.fillRect(0, 0, layer.width, layer.height);
        ctx.restore();

        if (mask && before) {
            const img = ctx.getImageData(0, 0, layer.width, layer.height);
            const d = img.data;
            for (let i = 0; i < mask.length; i++) {
                const a = mask[i] / 255;
                if (a >= 1) continue;
                const p = i * 4;
                if (a <= 0) {
                    d[p] = before[p];
                    d[p + 1] = before[p + 1];
                    d[p + 2] = before[p + 2];
                    d[p + 3] = before[p + 3];
                } else {
                    const inv = 1 - a;
                    d[p] = Math.round(d[p] * a + before[p] * inv);
                    d[p + 1] = Math.round(d[p + 1] * a + before[p + 1] * inv);
                    d[p + 2] = Math.round(d[p + 2] * a + before[p + 2] * inv);
                    d[p + 3] = Math.round(d[p + 3] * a + before[p + 3] * inv);
                }
            }
            ctx.putImageData(img, 0, 0);
        }

        this.recordHistory('Gradient');
    }

    drawShape(x0, y0, x1, y1) {
        const layer = this.getActiveLayer();
        if (!layer) return;
        const s = this.toolSettings.shape;

        const x = Math.min(x0, x1) - layer.x;
        const y = Math.min(y0, y1) - layer.y;
        const w = Math.abs(x1 - x0);
        const h = Math.abs(y1 - y0);
        const lineWidth = Math.max(1, s.strokeWidth || 2);
        const pad = lineWidth + 2;

        this._drawOnLayer(layer, [x - pad, y - pad, x + w + pad, y + h + pad], ctx => {
            ctx.fillStyle = this.foregroundColor;
            ctx.strokeStyle = s.type === 'line' ? this.foregroundColor : this.backgroundColor;
            ctx.lineWidth = lineWidth;

            ctx.beginPath();
            if (s.type === 'ellipse') {
                ctx.ellipse(x + w / 2, y + h / 2, w / 2, h / 2, 0, 0, Math.PI * 2);
            } else if (s.type === 'line') {
                ctx.moveTo(x0 - layer.x, y0 - layer.y);
                ctx.lineTo(x1 - layer.x, y1 - layer.y);
            } else if (s.type === 'rounded') {
                ctx.roundRect(x, y, w, h, s.radius);
            } else {
                ctx.rect(x, y, w, h);
            }

            if (s.fill && s.type !== 'line') ctx.fill();
            if (s.stroke || s.type === 'line') ctx.stroke();
        });
        this.recordHistory('Shape');
    }

    placeText(x, y) {
        const t = this.toolSettings.type;
        const layer = this.addLayer('Text - ' + t.text.substring(0, 12));
        const ctx = layer.ctx;

        ctx.save();
        ctx.font = `${t.italic ? 'italic ' : ''}${t.bold ? 'bold ' : ''}${t.size}px ${t.font}`;
        ctx.fillStyle = this.foregroundColor;
        ctx.textBaseline = 'top';
        ctx.fillText(t.text, x, y);
        ctx.restore();

        this.recordHistory('Add Text');
        this.render();
    }

    sampleColorAt(docX, docY) {
        const imgData = this.ctx.getImageData(Math.round(docX), Math.round(docY), 1, 1).data;
        const hex = this.rgbToHex(imgData[0], imgData[1], imgData[2]);
        this.foregroundColor = hex;
        if (this.onColorChange) this.onColorChange(this.foregroundColor, this.backgroundColor);
        this.notifyStatus(`Sampled color: ${hex}`);
    }

    // --- Selections ---

    setRectSelection(x, y, w, h, isEllipse = false) {
        const path = new Path2D();
        if (isEllipse) {
            path.ellipse(x + w / 2, y + h / 2, w / 2, h / 2, 0, 0, Math.PI * 2);
        } else {
            path.rect(x, y, w, h);
        }
        const mask = new Uint8Array(this.width * this.height);
        const x0 = Math.max(0, Math.floor(x));
        const y0 = Math.max(0, Math.floor(y));
        const x1 = Math.min(this.width, Math.ceil(x + w));
        const y1 = Math.min(this.height, Math.ceil(y + h));
        const rx = w / 2, ry = h / 2, cx = x + rx, cy = y + ry;
        for (let py = y0; py < y1; py++) {
            for (let px = x0; px < x1; px++) {
                if (isEllipse) {
                    const dx = (px + 0.5 - cx) / rx;
                    const dy = (py + 0.5 - cy) / ry;
                    if (dx * dx + dy * dy <= 1.0) {
                        mask[py * this.width + px] = 255;
                    }
                } else {
                    mask[py * this.width + px] = 255;
                }
            }
        }
        this.selection = {
            type: isEllipse ? 'ellipse' : 'rect',
            bounds: { x, y, width: w, height: h },
            mask,
            width: this.width,
            height: this.height
        };
        this.selectionPath = path;
    }

    updateLassoSelection() {
        if (!this.lassoPoints || this.lassoPoints.length < 2) return;
        const path = new Path2D();
        path.moveTo(this.lassoPoints[0].x, this.lassoPoints[0].y);
        for (let i = 1; i < this.lassoPoints.length; i++) {
            path.lineTo(this.lassoPoints[i].x, this.lassoPoints[i].y);
        }
        this.selectionPath = path;
        this.renderOverlay();
    }

    finalizeLassoSelection() {
        if (!this.lassoPoints || this.lassoPoints.length < 3) return;
        const path = new Path2D();
        path.moveTo(this.lassoPoints[0].x, this.lassoPoints[0].y);
        for (let i = 1; i < this.lassoPoints.length; i++) {
            path.lineTo(this.lassoPoints[i].x, this.lassoPoints[i].y);
        }
        path.closePath();
        const mask = rasterizePolygon(this.lassoPoints, this.width, this.height);
        this.selection = {
            type: 'lasso',
            mask,
            width: this.width,
            height: this.height,
            bounds: maskBounds(mask, this.width, this.height) || { x: 0, y: 0, width: 0, height: 0 }
        };
        this.selectionPath = path;
    }

    // Replace the selection with a 0..255 mask; outlines it for the marching ants.
    setMaskSelection(mask, type = 'mask', extra = {}) {
        const bounds = maskBounds(mask, this.width, this.height, 128);
        if (!bounds) {
            this.deselect();
            return false;
        }
        this.selection = Object.assign({ type, mask, width: this.width, height: this.height, bounds }, extra);
        this.createPathFromMask(mask, this.width, this.height);
        this.render();
        return true;
    }

    // The selection as a document-sized mask, rasterizing older path-only selections.
    selectionMask() {
        if (!this.selection) return null;
        const sel = this.selection;
        if (sel.mask && sel.width === this.width && sel.height === this.height) return sel.mask;
        let mask = null;
        if (sel.bounds) {
            const b = sel.bounds;
            mask = rasterizePolygon([
                { x: b.x, y: b.y }, { x: b.x + b.width, y: b.y },
                { x: b.x + b.width, y: b.y + b.height }, { x: b.x, y: b.y + b.height }
            ], this.width, this.height);
        }
        if (mask) {
            sel.mask = mask;
            sel.width = this.width;
            sel.height = this.height;
        }
        return mask;
    }

    selectAll() {
        this.setRectSelection(0, 0, this.width, this.height, false);
        this.render();
    }

    deselect() {
        this.selection = null;
        this.selectionPath = null;
        this.render();
    }

    _runNativeSelectionOp(type, promiseFactory, extra = {}) {
        const seq = (this._selectionSeq = (this._selectionSeq || 0) + 1);
        const opQueue = this._ensureOpQueue();
        const w = this.width, h = this.height;
        const run = async () => {
            const mask = await promiseFactory();
            if (seq !== this._selectionSeq || this.opQueue !== opQueue) return false;
            if (!mask || mask.length !== w * h) return false;
            this.setMaskSelection(mask, type, extra);
            this.renderOverlay();
            this.notifyUI();
            return true;
        };
        const task = opQueue
            ? opQueue.enqueue({ label: `Selection ${type}` }, () => run())
            : run();
        task.catch(err => {
            if (this.opQueue === opQueue) this.notifyStatus(`Selection ${type} failed: ${err}`);
        });
        return true;
    }

    invertSelection() {
        if (!this.selection) return false;
        const mask = this.selectionMask();
        const rust = this._rustBackend();
        if (mask && rust && typeof rust.selectionOp === 'function') {
            return this._runNativeSelectionOp('inverse', () =>
                rust.selectionOp(mask, this.width, this.height, 'invert', 0)
            );
        }
        // Invert path using evenodd filling
        const path = new Path2D();
        path.rect(0, 0, this.width, this.height);
        if (this.selectionPath) path.addPath(this.selectionPath);
        if (mask) {
            const inverted = invertMask(mask);
            const bounds = maskBounds(inverted, this.width, this.height, 128);
            if (!bounds) {
                this.deselect();
                return true;
            }
            this.selection = { type: 'inverse', mask: inverted, width: this.width, height: this.height, bounds };
        }
        this.selectionPath = path;
        this.render();
        return true;
    }

    selectColorRange(colorHexOrRgb = null, fuzziness = 40) {
        const rgb = Array.isArray(colorHexOrRgb)
            ? { r: colorHexOrRgb[0], g: colorHexOrRgb[1], b: colorHexOrRgb[2] }
            : (colorHexOrRgb && typeof colorHexOrRgb === 'object'
                ? colorHexOrRgb
                : this.hexToRgb(colorHexOrRgb || this.foregroundColor || '#ffffff'));
        const target = [rgb.r | 0, rgb.g | 0, rgb.b | 0];
        const w = this.width, h = this.height;
        const data = this.ctx.getImageData(0, 0, w, h).data;

        const rust = this._rustBackend();
        if (rust && typeof rust.selectColorRange === 'function') {
            return this._runNativeSelectionOp('color-range', () =>
                rust.selectColorRange(data, w, h, target, fuzziness)
            );
        }

        const tol = Math.max(1, Math.min(255, Number(fuzziness) || 40));
        const inner = tol * 0.5;
        const outer = tol * 1.5;
        const span = Math.max(1, outer - inner);
        const mask = new Uint8Array(w * h);
        for (let i = 0; i < w * h; i++) {
            const p = i * 4;
            if (data[p + 3] === 0) continue;
            const dist = Math.hypot(data[p] - target[0], data[p + 1] - target[1], data[p + 2] - target[2]);
            const weight = dist <= inner ? 1 : (dist >= outer ? 0 : 1 - (dist - inner) / span);
            mask[i] = Math.round(weight * data[p + 3]);
        }
        return this.setMaskSelection(mask, 'color-range');
    }

    selectLayerPixels(layerId = null) {
        const layer = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const w = this.width, h = this.height;
        const data = layer.ctx.getImageData(0, 0, layer.width, layer.height).data;
        const mask = new Uint8Array(w * h);
        const ox = Math.round(layer.x || 0);
        const oy = Math.round(layer.y || 0);
        for (let y = 0; y < layer.height; y++) {
            const dy = oy + y;
            if (dy < 0 || dy >= h) continue;
            for (let x = 0; x < layer.width; x++) {
                const dx = ox + x;
                if (dx < 0 || dx >= w) continue;
                mask[dy * w + dx] = data[(y * layer.width + x) * 4 + 3];
            }
        }
        return this.setMaskSelection(mask, 'layer-pixels');
    }

    selectMaskBlackAreas(layerId = null) {
        const layer = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!layer || !layer.hasMask || !layer.maskCtx) return false;
        const w = this.width, h = this.height;
        const data = layer.maskCtx.getImageData(0, 0, layer.width, layer.height).data;
        const mask = new Uint8Array(w * h);
        const pos = this.maskPosition(layer);
        const ox = Math.round(pos.x || 0);
        const oy = Math.round(pos.y || 0);
        for (let y = 0; y < layer.height; y++) {
            const dy = oy + y;
            if (dy < 0 || dy >= h) continue;
            for (let x = 0; x < layer.width; x++) {
                const dx = ox + x;
                if (dx < 0 || dx >= w) continue;
                const p = (y * layer.width + x) * 4;
                // Mask alpha/luminance: black (0) -> selected (255), white (255) -> unselected (0)
                const val = data[p + 3] < 255 ? data[p + 3] : Math.round(0.299 * data[p] + 0.587 * data[p + 1] + 0.114 * data[p + 2]);
                mask[dy * w + dx] = 255 - val;
            }
        }
        return this.setMaskSelection(mask, 'mask-black');
    }

    magicWandSelect(x, y, tolerance = 32, contiguous = true) {
        const imgData = this.ctx.getImageData(0, 0, this.width, this.height);
        const data = imgData.data;
        const w = this.width, h = this.height;
        const sx = Math.floor(x), sy = Math.floor(y);
        if (sx < 0 || sy < 0 || sx >= w || sy >= h) return;

        const rust = this._rustBackend();
        if (rust && rust.magicWand) {
            this._runNativeSelectionOp('wand', () =>
                rust.magicWand(data, w, h, sx, sy, tolerance, contiguous)
            );
            return;
        }

        const targetIdx = (sy * w + sx) * 4;
        const tr = data[targetIdx], tg = data[targetIdx + 1], tb = data[targetIdx + 2], ta = data[targetIdx + 3];

        const mask = new Uint8Array(w * h);
        const matches = (idx) => {
            return Math.abs(data[idx] - tr) <= tolerance &&
                   Math.abs(data[idx + 1] - tg) <= tolerance &&
                   Math.abs(data[idx + 2] - tb) <= tolerance &&
                   Math.abs(data[idx + 3] - ta) <= tolerance;
        };

        if (!contiguous) {
            for (let i = 0; i < w * h; i++) {
                if (matches(i * 4)) mask[i] = 255;
            }
        } else {
            // Flood fill scanline queue
            const queue = [sx + sy * w];
            mask[sx + sy * w] = 255;
            while (queue.length > 0) {
                const pos = queue.pop();
                const px = pos % w, py = Math.floor(pos / w);
                const neighbors = [
                    px > 0 ? pos - 1 : -1,
                    px < w - 1 ? pos + 1 : -1,
                    py > 0 ? pos - w : -1,
                    py < h - 1 ? pos + w : -1
                ];
                for (const n of neighbors) {
                    if (n !== -1 && mask[n] === 0 && matches(n * 4)) {
                        mask[n] = 255;
                        queue.push(n);
                    }
                }
            }
        }

        // Trace bounding contour for selection path
        this.selection = { type: 'wand', mask, width: w, height: h, bounds: maskBounds(mask, w, h) };
        this.createPathFromMask(mask, w, h);
        this.render();
    }

    createPathFromMask(mask, w, h) {
        const path = new Path2D();
        const isSel = (x, y) => x >= 0 && y >= 0 && x < w && y < h && mask[y * w + x] >= 128;

        // Emit ONLY true boundary edges (merged horizontal & vertical segments) — NEVER interior fill rects!
        // Top & bottom horizontal boundary runs
        for (let y = 0; y < h; y++) {
            let topStart = -1;
            let botStart = -1;
            for (let x = 0; x <= w; x++) {
                const cur = x < w && isSel(x, y);
                const topEdge = cur && !isSel(x, y - 1);
                if (topEdge) {
                    if (topStart === -1) topStart = x;
                } else if (topStart !== -1) {
                    path.moveTo(topStart, y);
                    path.lineTo(x, y);
                    topStart = -1;
                }

                const botEdge = cur && !isSel(x, y + 1);
                if (botEdge) {
                    if (botStart === -1) botStart = x;
                } else if (botStart !== -1) {
                    path.moveTo(botStart, y + 1);
                    path.lineTo(x, y + 1);
                    botStart = -1;
                }
            }
        }

        // Left & right vertical boundary runs
        for (let x = 0; x < w; x++) {
            let leftStart = -1;
            let rightStart = -1;
            for (let y = 0; y <= h; y++) {
                const cur = y < h && isSel(x, y);
                const leftEdge = cur && !isSel(x - 1, y);
                if (leftEdge) {
                    if (leftStart === -1) leftStart = y;
                } else if (leftStart !== -1) {
                    path.moveTo(x, leftStart);
                    path.lineTo(x, y);
                    leftStart = -1;
                }

                const rightEdge = cur && !isSel(x + 1, y);
                if (rightEdge) {
                    if (rightStart === -1) rightStart = y;
                } else if (rightStart !== -1) {
                    path.moveTo(x + 1, rightStart);
                    path.lineTo(x + 1, y);
                    rightStart = -1;
                }
            }
        }

        this.selectionPath = path;
    }

    // --- Native Rust Acceleration Helpers (active inside Tauri v2) ---

    _rustBackend() {
        if (!this.isHeadless && typeof window !== 'undefined' && window.compositorRust) {
            return window.compositorRust;
        }
        return null;
    }

    _ensureOpQueue() {
        if (!this.opQueue && typeof DocumentOperationQueue === 'function') {
            this.opQueue = new DocumentOperationQueue();
        }
        return this.opQueue;
    }

    async flushPendingOperations() {
        if (this.opQueue) {
            await this.opQueue.flush();
        }
        if (this.nativeRaster?.queue) {
            await this.nativeRaster.queue;
        }
    }

    /**
     * Runs `fn(rust, pixels, ctx, at)` on a layer's pixels in the document's operation order and
     * records the result. A layer shown smaller than its original is edited in the original's own
     * pixels, so `fn` must take sizes, positions and masks from `at` (see pixelGrid). It may be
     * called a second time with another grid.
     */
    _applyRustPixelOp(layer, historyLabel, fn, options = {}) {
        const rust = this._rustBackend();
        const targetCtx = options.targetMask ? layer?.maskCtx : layer?.ctx;
        if (!rust || !layer || !targetCtx) return false;
        const opQueue = this._ensureOpQueue();
        this._filterQueues ??= new WeakMap();
        const runTask = async (ctx = null) => {
            if (ctx && (ctx.isStale() || this.opQueue !== opQueue)) {
                if (options.onCancelled) options.onCancelled();
                return;
            }
            if (!this.layers.includes(layer)) {
                if (options.onCancelled) options.onCancelled();
                return;
            }
            const revision = this.history[this.historyIndex];
            const canvas = options.targetMask ? layer.maskCanvas : layer.canvas;
            const sourceKey = options.targetMask ? 'maskPixelSource' : 'pixelSource';
            const newCanvas = (w, h) => this.createCanvas(w, h);
            const native = layer[sourceKey];
            let original = LayerSource.editable(canvas, native, newCanvas);
            let image, output;
            const runOn = source => fn(rust, LayerSource.pixels(source, newCanvas), ctx, pixelGrid(layer, source));
            if (original) {
                try {
                    output = await runOn(original);
                } catch (error) {
                    if (error !== NEEDS_EVEN_SCALE) throw error;
                    original = LayerSource.even(original, layer.width, layer.height, newCanvas);
                    if (original) output = await runOn(original);
                }
            }
            if (!original) {
                image = targetCtx.getImageData(0, 0, layer.width, layer.height);
                output = await fn(rust, image.data, ctx, pixelGrid(layer, null));
            }
            if ((ctx && (ctx.isStale() || this.opQueue !== opQueue)) ||
                !this.layers.includes(layer) ||
                this.history[this.historyIndex] !== revision) {
                if (this.opQueue === opQueue) {
                    this.notifyStatus(`${historyLabel} cancelled because the document changed.`);
                }
                if (options.onCancelled) options.onCancelled();
                return;
            }
            const expected = original ? original.width * original.height * 4 : image.data.length;
            if (output?.length !== expected) throw new Error('Invalid filter output');
            if (original) {
                layer[sourceKey] = this._showSource(layer, canvas, LayerSource.edited(original, output, newCanvas), native);
            } else {
                image.data.set(output);
                targetCtx.putImageData(image, 0, 0);
            }
            if (options.recordHistory !== false) {
                this.recordHistory(historyLabel);
            }
            this.render();
            if (options.onApplied) options.onApplied();
        };

        const task = (opQueue
            ? opQueue.enqueue(
                { layerId: layer.id, baseRevision: this.history[this.historyIndex]?.revision ?? this.historyIndex, label: historyLabel },
                runTask
            )
            : (this._filterQueues.get(layer) || Promise.resolve()).then(() => runTask(null))
        ).catch(error => {
            if (options.onCancelled) options.onCancelled();
            if (this.opQueue === opQueue) {
                this.notifyStatus(historyLabel + ' failed: ' + error);
            }
        });
        this._filterQueues.set(layer, task);
        return true;
    }

    // Draws an edited original on its canvas and returns the source to remember
    _showSource(layer, canvas, source, native) {
        // All frames of an animation have one size
        if (layer.gif && native && (source.width !== native.width || source.height !== native.height)) {
            source = LayerSource.resized(source, native.width, native.height, (w, h) => this.createCanvas(w, h));
        }
        return LayerSource.show(canvas, source);
    }

    // The same for corrections computed here: change `data`, then call `apply()`
    _pixelsToEdit(layer) {
        const newCanvas = (w, h) => this.createCanvas(w, h);
        const original = LayerSource.editable(layer.canvas, layer.pixelSource, newCanvas);
        if (original) {
            const data = LayerSource.pixels(original, newCanvas);
            return {
                data, at: pixelGrid(layer, original),
                apply: () => {
                    layer.pixelSource = this._showSource(layer, layer.canvas,
                        LayerSource.edited(original, data, newCanvas), layer.pixelSource);
                }
            };
        }
        const image = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        return { data: image.data, at: pixelGrid(layer, null), apply: () => layer.ctx.putImageData(image, 0, 0) };
    }

    // Runs `draw(ctx)`, which draws in displayed layer pixels inside `box` ([x0, y0, x1, y1],
    // or null for all), on the layer or on its larger original
    _drawOnLayer(layer, box, draw) {
        const newCanvas = (w, h) => this.createCanvas(w, h);
        const patches = LayerSource.patches(layer.canvas, layer.pixelSource, newCanvas);
        if (!patches.isOriginal) {
            layer.ctx.save();
            draw(layer.ctx);
            layer.ctx.restore();
            return;
        }
        const { sx, sy } = patches;
        const [x0, y0, x1, y1] = box || [0, 0, layer.width, layer.height];
        const area = patches.clip(x0 * sx, y0 * sy, x1 * sx, y1 * sy);
        if (!area) return;
        const ctx = newCanvas(area.width, area.height).getContext('2d', { willReadFrequently: true });
        ctx.putImageData(patches.read(area), 0, 0);
        ctx.setTransform(sx, 0, 0, sy, -area.x, -area.y);
        draw(ctx);
        patches.write(area, ctx.getImageData(0, 0, area.width, area.height));
        layer.pixelSource = this._showSource(layer, layer.canvas, patches.finish(), layer.pixelSource);
    }

    // --- Strokes that change a layer dab by dab (Clone Stamp, Blur, Liquify) ---

    // `options` are those of LayerSource.patches. One stroke makes one undo step.
    _newStroke(layer, { isMask = false, ...options } = {}) {
        return { layer, options, canvasKey: isMask ? 'maskCanvas' : 'canvas', sourceKey: isMask ? 'maskPixelSource' : 'pixelSource',
            patches: null, changed: false };
    }

    // The layer's pixels for a stroke; null if the document changed under it
    _strokePatches(stroke) {
        const { layer } = stroke, canvas = layer[stroke.canvasKey];
        if (!canvas || !this.layers.includes(layer)) return null;
        if (!stroke.patches) {
            stroke.canvas = canvas;
            stroke.native = layer[stroke.sourceKey];
            stroke.revision = this.history[this.historyIndex];
            stroke.patches = LayerSource.patches(canvas, stroke.native, (w, h) => this.createCanvas(w, h), stroke.options);
        }
        return stroke.canvas === canvas && stroke.native === layer[stroke.sourceKey] &&
            stroke.revision === this.history[this.historyIndex] ? stroke.patches : null;
    }

    // Runs `work` in the document's operation order. It may return a function that applies its
    // result, skipped if the document or the layer went away meanwhile.
    _inOrder(layer, label, work) {
        if (!this._rustBackend()) {
            work()?.();
            return;
        }
        const opQueue = this._ensureOpQueue();
        opQueue.enqueue({ layerId: layer.id, label }, async (ctx) => {
            const alive = () => !ctx.isStale() && this.opQueue === opQueue && this.layers.includes(layer);
            if (!alive()) return;
            const apply = await work();
            if (apply && alive()) apply();
        }).catch(error => this.notifyStatus(`${label} failed: ${error}`));
    }

    // After the stroke's last dab
    _endStroke(stroke, label) {
        this._inOrder(stroke.layer, label, () => {
            if (!stroke.changed) return;
            if (stroke.patches) {
                const patches = this._strokePatches(stroke);
                if (!patches) return;
                if (patches.isOriginal) {
                    stroke.layer[stroke.sourceKey] = this._showSource(stroke.layer, stroke.canvas, patches.finish(), stroke.native);
                }
            }
            this.recordHistory(label);
            this.render();
        });
    }

    // --- Color Adjustments & Filters ---

    applyLevels(blackPoint = 0, gamma = 1.0, whitePoint = 255, outBlack = 0, outWhite = 255) {
        const layer = this.getActiveLayer();
        if (!layer) return;

        if (this._applyRustPixelOp(layer, 'Levels', (rust, px, _, at) =>
            rust.applyLevels(px, blackPoint, gamma, whitePoint, outBlack, outWhite)
        )) return;

        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;

        // Build 256-entry lookup table matching LevelsPixels.c
        const lut = new Uint8Array(256);
        const scale = 1.0 / Math.max(1, whitePoint - blackPoint);
        const invGamma = 1.0 / Math.max(0.01, gamma);

        for (let i = 0; i < 256; i++) {
            let val = (i - blackPoint) * scale;
            val = Math.max(0, Math.min(1, val));
            val = Math.pow(val, invGamma);
            val = outBlack + val * (outWhite - outBlack);
            lut[i] = Math.max(0, Math.min(255, Math.round(val)));
        }

        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            data[i] = lut[data[i]];
            data[i + 1] = lut[data[i + 1]];
            data[i + 2] = lut[data[i + 2]];
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Levels');
        this.render();
    }

    computeHistogram() {
        const layer = this.getActiveLayer();
        if (!layer) return null;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height).data;

        const red = new Float32Array(256);
        const green = new Float32Array(256);
        const blue = new Float32Array(256);
        const lum = new Float32Array(256);

        for (let i = 0; i < imgData.length; i += 4) {
            if (imgData[i + 3] === 0) continue;
            const r = imgData[i];
            const g = imgData[i + 1];
            const b = imgData[i + 2];
            const l = Math.round(0.2126 * r + 0.7152 * g + 0.0722 * b);
            red[r]++;
            green[g]++;
            blue[b]++;
            lum[l]++;
        }

        return { red, green, blue, lum };
    }

    rgbToHsl(r, g, b) {
        r /= 255;
        g /= 255;
        b /= 255;
        const max = Math.max(r, g, b);
        const min = Math.min(r, g, b);
        let h = 0;
        let s = 0;
        const l = (max + min) / 2;

        if (max !== min) {
            const d = max - min;
            s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
            switch (max) {
                case r: h = ((g - b) / d + (g < b ? 6 : 0)); break;
                case g: h = ((b - r) / d + 2); break;
                case b: h = ((r - g) / d + 4); break;
            }
            h *= 60;
        }

        return {
            h: Math.round(h),
            s: Math.round(s * 100),
            l: Math.round(l * 100)
        };
    }

    hslToRgb(h, s, l) {
        h = ((h % 360) + 360) % 360;
        s = Math.max(0, Math.min(100, s)) / 100;
        l = Math.max(0, Math.min(100, l)) / 100;

        const c = (1 - Math.abs(2 * l - 1)) * s;
        const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
        const m = l - c / 2;
        let r1 = 0, g1 = 0, b1 = 0;

        if (h >= 0 && h < 60) {
            r1 = c; g1 = x; b1 = 0;
        } else if (h >= 60 && h < 120) {
            r1 = x; g1 = c; b1 = 0;
        } else if (h >= 120 && h < 180) {
            r1 = 0; g1 = c; b1 = x;
        } else if (h >= 180 && h < 240) {
            r1 = 0; g1 = x; b1 = c;
        } else if (h >= 240 && h < 300) {
            r1 = x; g1 = 0; b1 = c;
        } else {
            r1 = c; g1 = 0; b1 = x;
        }

        return {
            r: Math.round((r1 + m) * 255),
            g: Math.round((g1 + m) * 255),
            b: Math.round((b1 + m) * 255)
        };
    }

    hexToRgb(hex) {
        if (!hex || typeof hex !== 'string') return { r: 0, g: 0, b: 0 };
        hex = hex.trim();
        if (hex.startsWith('#')) hex = hex.slice(1);
        if (hex.length === 3) hex = hex.split('').map(c => c + c).join('');
        const num = parseInt(hex, 16);
        if (isNaN(num)) return { r: 0, g: 0, b: 0 };
        return {
            r: (num >> 16) & 255,
            g: (num >> 8) & 255,
            b: num & 255
        };
    }

    rgbToHex(r, g, b) {
        const toHex = c => Math.max(0, Math.min(255, Math.round(c))).toString(16).padStart(2, '0');
        return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
    }

    applyHueSaturation(hueShift = 0, satShift = 0, lightShift = 0) {
        const layer = this.getActiveLayer();
        if (!layer) return;

        if (this._applyRustPixelOp(layer, 'Hue/Saturation', (rust, px, _, at) =>
            rust.applyHueSaturation(px, hueShift, satShift, lightShift)
        )) return;

        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;

        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            let hsl = this.rgbToHsl(data[i], data[i + 1], data[i + 2]);
            hsl.h = (hsl.h + hueShift + 360) % 360;
            hsl.s = Math.max(0, Math.min(100, hsl.s + satShift));
            hsl.l = Math.max(0, Math.min(100, hsl.l + lightShift));
            const rgb = this.hslToRgb(hsl.h, hsl.s, hsl.l);
            data[i] = rgb.r;
            data[i + 1] = rgb.g;
            data[i + 2] = rgb.b;
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Hue/Saturation');
        this.render();
    }

    applyInvert() {
        const layer = this.getActiveLayer();
        if (!layer) return;

        if (this._applyRustPixelOp(layer, 'Invert', (rust, px, _, at) => rust.applyInvert(px))) return;

        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;

        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            data[i] = 255 - data[i];
            data[i + 1] = 255 - data[i + 1];
            data[i + 2] = 255 - data[i + 2];
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Invert');
        this.render();
    }

    applyGaussianBlur(radius = 5) {
        if (radius <= 0) return;
        const layer = this.getActiveLayer();
        if (!layer) return;

        if (this._applyRustPixelOp(layer, `Gaussian Blur (${radius}px)`, (rust, px, _, at) =>
            rust.applyGaussianBlur(px, at.width, at.height, at.length(radius), true)
        )) return;

        // Fast canvas blur using CSS filter rendering
        const tempCanvas = this.createCanvas(layer.width, layer.height);
        tempCanvas.width = layer.width;
        tempCanvas.height = layer.height;
        const tempCtx = tempCanvas.getContext('2d');

        tempCtx.filter = `blur(${radius}px)`;
        tempCtx.drawImage(layer.canvas, 0, 0);

        layer.ctx.clearRect(0, 0, layer.width, layer.height);
        layer.ctx.drawImage(tempCanvas, 0, 0);

        this.recordHistory(`Gaussian Blur (${radius}px)`);
        this.render();
    }

    applyAddNoise(amount = 20) {
        const layer = this.getActiveLayer();
        if (!layer) return;

        if (this._applyRustPixelOp(layer, 'Add Noise', (rust, px, _, at) =>
            rust.applyAddNoise(px, amount, Date.now() >>> 0)
        )) return;

        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const factor = (amount / 100) * 255;

        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            const noise = (Math.random() - 0.5) * factor;
            data[i] = Math.max(0, Math.min(255, data[i] + noise));
            data[i + 1] = Math.max(0, Math.min(255, data[i + 1] + noise));
            data[i + 2] = Math.max(0, Math.min(255, data[i + 2] + noise));
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Add Noise');
        this.render();
    }

    applyMotionBlur(angle = 0, distance = 10) {
        if (distance <= 0) return;
        const layer = this.getActiveLayer();
        if (!layer) return;

        if (this._applyRustPixelOp(layer, `Motion Blur (${distance}px)`, (rust, px, _, at) =>
            rust.applyMotionBlur(px, at.width, at.height, angle, at.length(distance))
        )) return;

        const rad = (angle * Math.PI) / 180;
        const dx = Math.cos(rad);
        const dy = -Math.sin(rad);
        const steps = Math.max(1, Math.round(distance));

        const srcData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const dstData = layer.ctx.createImageData ? layer.ctx.createImageData(layer.width, layer.height) : { data: new Uint8ClampedArray(layer.width * layer.height * 4), width: layer.width, height: layer.height };
        const src = srcData.data;
        const dst = dstData.data;
        const w = layer.width, h = layer.height;

        const half = steps / 2;
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                let r = 0, g = 0, b = 0, a = 0, count = 0;
                for (let s = -half; s <= half; s++) {
                    const sx = Math.round(x + s * dx);
                    const sy = Math.round(y + s * dy);
                    if (sx >= 0 && sx < w && sy >= 0 && sy < h) {
                        const idx = (sy * w + sx) * 4;
                        r += src[idx];
                        g += src[idx + 1];
                        b += src[idx + 2];
                        a += src[idx + 3];
                        count++;
                    }
                }
                const outIdx = (y * w + x) * 4;
                if (count > 0) {
                    dst[outIdx] = Math.round(r / count);
                    dst[outIdx + 1] = Math.round(g / count);
                    dst[outIdx + 2] = Math.round(b / count);
                    dst[outIdx + 3] = Math.round(a / count);
                }
            }
        }

        layer.ctx.putImageData(dstData, 0, 0);
        this.recordHistory(`Motion Blur (${distance}px)`);
        this.render();
    }

    applyFilmGrain(amount = 25, size = 1.5, roughness = 50) {
        const layer = this.getActiveLayer();
        if (!layer) return;

        if (this._applyRustPixelOp(layer, 'Film Grain', (rust, px, _, at) =>
            rust.applyFilmGrain(px, at.width, at.height, amount, at.length(size), roughness)
        )) return;

        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;

        // Improved grain size behavior matching commit 59b5040:
        // Co-scale detail roughness with size: fmax(0.5, size * 0.35)
        const detailSize = Math.max(0.5, size * 0.35);
        const strength = (amount > 100 ? 1.0 : amount / 100.0) * 0.35 * 255.0;
        const rough = Math.max(0, Math.min(1.0, roughness / 100.0));

        const lattice = (ix, iy, s) => {
            let h = Math.imul(ix ^ Math.imul(iy, 0x85ebca6b), 0x9e3779b9) ^ s;
            h ^= h >>> 16;
            h = Math.imul(h, 0x85ebca6b);
            h ^= h >>> 13;
            return ((h & 0xffff) / 65535.0) + (((h >>> 16) & 0xffff) / 65535.0) - 1.0;
        };

        const grainField = (u, v, scale, s) => {
            const cellX = Math.floor(u / scale), cellY = Math.floor(v / scale);
            let tx = u / scale - cellX, ty = v / scale - cellY;
            tx = tx * tx * (3.0 - 2.0 * tx);
            ty = ty * ty * (3.0 - 2.0 * ty);
            const ix = cellX, iy = cellY;
            const n00 = lattice(ix, iy, s), n10 = lattice(ix + 1, iy, s);
            const n01 = lattice(ix, iy + 1, s), n11 = lattice(ix + 1, iy + 1, s);
            const top = n00 + (n10 - n00) * tx;
            const bottom = n01 + (n11 - n01) * tx;
            return (top + (bottom - top) * ty) * 1.6;
        };

        const seed = 0x4d5a6b7c;
        const fineSeed = seed ^ 0xa511e9b3;

        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const idx = (y * w + x) * 4;
                const a = data[idx + 3];
                if (a === 0) continue;

                const smooth = grainField(x + 0.5, y + 0.5, size, seed);
                const fine = grainField(x + 0.5, y + 0.5, detailSize, fineSeed);
                const noise = (smooth + (fine - smooth) * rough) * strength;

                data[idx] = Math.max(0, Math.min(255, data[idx] + noise));
                data[idx + 1] = Math.max(0, Math.min(255, data[idx + 1] + noise));
                data[idx + 2] = Math.max(0, Math.min(255, data[idx + 2] + noise));
            }
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Film Grain');
        this.render();
    }

    applyCameraRaw(settings = {}) {
        const layer = this.getActiveLayer();
        if (!layer) return;

        const selMask = this._activeMaskForLayer(layer);
        if ((!this.selection || selMask) && this._applyRustPixelOp(layer, 'Camera Raw Filter', (rust, px, _, at) =>
            rust.applyCameraRaw(px, settings, at.mask(selMask), at.width, at.height)
        )) return;

        const temperature = Math.max(-100, Math.min(100, settings.temperature || 0));
        const tint = Math.max(-100, Math.min(100, settings.tint || 0));
        const exposure = Math.max(-5, Math.min(5, settings.exposure || 0));
        const contrast = Math.max(-100, Math.min(100, settings.contrast || 0));
        const highlights = Math.max(-100, Math.min(100, settings.highlights || 0));
        const shadows = Math.max(-100, Math.min(100, settings.shadows || 0));
        const whites = Math.max(-100, Math.min(100, settings.whites || 0));
        const blacks = Math.max(-100, Math.min(100, settings.blacks || 0));
        const vibrance = Math.max(-100, Math.min(100, settings.vibrance || 0));
        const saturation = Math.max(-100, Math.min(100, settings.saturation || 0));
        const texture = Math.max(-100, Math.min(100, settings.texture || 0));
        const clarity = Math.max(-100, Math.min(100, settings.clarity || 0));
        const dehaze = Math.max(-100, Math.min(100, settings.dehaze || 0));

        // Temperature & Tint multipliers
        const tempGain = (temperature / 100) * 0.35;
        const tintGain = (tint / 100);
        const rGain = 1.0 + tempGain + tintGain * 0.15;
        const gGain = 1.0 - tintGain * 0.30;
        const bGain = 1.0 - tempGain + tintGain * 0.15;

        // Exposure multiplier: 2^stops
        const expMult = Math.pow(2.0, exposure);
        const contrastFactor = (100 + contrast) / 100;

        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;

        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            if (this.selection) {
                const px = (i / 4) % layer.width;
                const py = Math.floor((i / 4) / layer.width);
                const docX = Math.round(layer.x + px);
                const docY = Math.round(layer.y + py);
                if (this.selection.mask) {
                    if (docX < 0 || docX >= this.width || docY < 0 || docY >= this.height || this.selection.mask[docY * this.width + docX] === 0) {
                        continue;
                    }
                } else if (this.selection.bounds) {
                    const b = this.selection.bounds;
                    if (docX < b.x || docX >= b.x + b.width || docY < b.y || docY >= b.y + b.height) {
                        continue;
                    }
                }
            }

            let r = data[i];
            let g = data[i + 1];
            let b = data[i + 2];

            // 1. White balance
            r = Math.min(255, Math.max(0, r * rGain));
            g = Math.min(255, Math.max(0, g * gGain));
            b = Math.min(255, Math.max(0, b * bGain));

            // 2. Exposure
            r = Math.min(255, Math.max(0, r * expMult));
            g = Math.min(255, Math.max(0, g * expMult));
            b = Math.min(255, Math.max(0, b * expMult));

            // 3. Tone controls (highlights, shadows, whites, blacks)
            const lum = 0.299 * r + 0.587 * g + 0.114 * b;
            const normLum = lum / 255;

            if (shadows !== 0 && normLum < 0.5) {
                const shadowWeight = (1.0 - normLum * 2);
                const shift = (shadows / 100) * 35 * shadowWeight;
                r = Math.min(255, Math.max(0, r + shift));
                g = Math.min(255, Math.max(0, g + shift));
                b = Math.min(255, Math.max(0, b + shift));
            }

            if (highlights !== 0 && normLum > 0.5) {
                const highlightWeight = (normLum - 0.5) * 2;
                const shift = (highlights / 100) * 35 * highlightWeight;
                r = Math.min(255, Math.max(0, r + shift));
                g = Math.min(255, Math.max(0, g + shift));
                b = Math.min(255, Math.max(0, b + shift));
            }

            if (whites !== 0) {
                r = Math.min(255, Math.max(0, r + (whites / 100) * 20 * normLum));
                g = Math.min(255, Math.max(0, g + (whites / 100) * 20 * normLum));
                b = Math.min(255, Math.max(0, b + (whites / 100) * 20 * normLum));
            }
            if (blacks !== 0) {
                const blackWeight = 1.0 - normLum;
                r = Math.min(255, Math.max(0, r + (blacks / 100) * 20 * blackWeight));
                g = Math.min(255, Math.max(0, g + (blacks / 100) * 20 * blackWeight));
                b = Math.min(255, Math.max(0, b + (blacks / 100) * 20 * blackWeight));
            }

            // 4. Contrast
            if (contrast !== 0) {
                r = Math.min(255, Math.max(0, (r - 128) * contrastFactor + 128));
                g = Math.min(255, Math.max(0, (g - 128) * contrastFactor + 128));
                b = Math.min(255, Math.max(0, (b - 128) * contrastFactor + 128));
            }

            // 5. Vibrance & Saturation
            if (vibrance !== 0 || saturation !== 0) {
                const maxC = Math.max(r, g, b);
                const minC = Math.min(r, g, b);
                const currentSat = maxC === 0 ? 0 : (maxC - minC) / maxC;
                const vibWeight = 1.0 - currentSat;
                const totalSatShift = (saturation / 100) + (vibrance / 100) * vibWeight;
                const avg = 0.299 * r + 0.587 * g + 0.114 * b;
                r = Math.min(255, Math.max(0, avg + (r - avg) * (1.0 + totalSatShift)));
                g = Math.min(255, Math.max(0, avg + (g - avg) * (1.0 + totalSatShift)));
                b = Math.min(255, Math.max(0, avg + (b - avg) * (1.0 + totalSatShift)));
            }

            // 6. Clarity & Dehaze
            if (clarity !== 0 || dehaze !== 0) {
                const punch = ((clarity * 0.4 + dehaze * 0.6) / 100) * 25;
                const distFromMid = 1.0 - Math.abs(normLum - 0.5) * 2;
                const shift = punch * distFromMid;
                r = Math.min(255, Math.max(0, r + shift * (r > 128 ? 1 : -1)));
                g = Math.min(255, Math.max(0, g + shift * (g > 128 ? 1 : -1)));
                b = Math.min(255, Math.max(0, b + shift * (b > 128 ? 1 : -1)));
            }

            data[i] = Math.round(r);
            data[i + 1] = Math.round(g);
            data[i + 2] = Math.round(b);
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Camera Raw Filter');
        this.render();
    }

    calculateTrimRect(options = {}) {
        const basedOn = options.basedOn || 'transparentPixels';
        const top = options.top !== false;
        const bottom = options.bottom !== false;
        const left = options.left !== false;
        const right = options.right !== false;
        const tolerance = typeof options.tolerance === 'number' ? options.tolerance : 0;

        if (!top && !bottom && !left && !right) return null;
        if (this.width <= 0 || this.height <= 0) return null;

        // Composite visible layers into temporary canvas to sample full canvas pixels
        const compCanvas = this.createCanvas(this.width, this.height);
        const compCtx = compCanvas.getContext('2d');
        for (const layer of this.layers) {
            if (!layer.visible) continue;
            compCtx.save();
            compCtx.globalAlpha = Math.max(0, Math.min(1, layer.opacity));
            compCtx.globalCompositeOperation = this.mapBlendMode(layer.blendMode);
            compCtx.drawImage(this.maskedSurface(layer), layer.x, layer.y);
            compCtx.restore();
        }

        const imgData = compCtx.getImageData(0, 0, this.width, this.height);
        const data = imgData.data;
        const w = this.width, h = this.height;

        if (basedOn === 'transparentPixels' || basedOn === 'transparent') {
            let minX = w, maxX = 0, minY = h, maxY = 0;
            let hasContent = false;
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    const idx = (y * w + x) * 4;
                    if (data[idx + 3] > tolerance) {
                        hasContent = true;
                        if (x < minX) minX = x;
                        if (x + 1 > maxX) maxX = x + 1;
                        if (y < minY) minY = y;
                        if (y + 1 > maxY) maxY = y + 1;
                    }
                }
            }
            if (!hasContent) return null;
            const cropL = left ? minX : 0;
            const cropT = top ? minY : 0;
            const cropR = right ? maxX : w;
            const cropB = bottom ? maxY : h;
            if (cropR <= cropL || cropB <= cropT) return null;
            return { x: cropL, y: cropT, width: cropR - cropL, height: cropB - cropT };
        } else {
            let sampleX = 0, sampleY = 0;
            if (basedOn === 'bottomRightPixelColor' || basedOn === 'bottomRight') {
                sampleX = w - 1;
                sampleY = h - 1;
            }
            const sIdx = (sampleY * w + sampleX) * 4;
            const tr = data[sIdx], tg = data[sIdx + 1], tb = data[sIdx + 2], ta = data[sIdx + 3];

            const pixelMatches = (x, y) => {
                const idx = (y * w + x) * 4;
                return Math.abs(data[idx] - tr) <= tolerance &&
                       Math.abs(data[idx + 1] - tg) <= tolerance &&
                       Math.abs(data[idx + 2] - tb) <= tolerance &&
                       Math.abs(data[idx + 3] - ta) <= tolerance;
            };

            let minX = w, maxX = 0, minY = h, maxY = 0;
            let hasContent = false;
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    if (!pixelMatches(x, y)) {
                        hasContent = true;
                        if (x < minX) minX = x;
                        if (x + 1 > maxX) maxX = x + 1;
                        if (y < minY) minY = y;
                        if (y + 1 > maxY) maxY = y + 1;
                    }
                }
            }
            if (!hasContent) return null;
            const cropL = left ? minX : 0;
            const cropT = top ? minY : 0;
            const cropR = right ? maxX : w;
            const cropB = bottom ? maxY : h;
            if (cropR <= cropL || cropB <= cropT) return null;
            return { x: cropL, y: cropT, width: cropR - cropL, height: cropB - cropT };
        }
    }

    trimCanvas(options = {}) {
        const rect = this.calculateTrimRect(options);
        if (!rect) return false;
        if (rect.x === 0 && rect.y === 0 && rect.width === this.width && rect.height === this.height) {
            return true;
        }

        const oldW = this.width, oldH = this.height;
        if (this.historyIndex >= 0 && this.history[this.historyIndex]) {
            this.history[this.historyIndex].width = oldW;
            this.history[this.historyIndex].height = oldH;
            this.history[this.historyIndex].layers.forEach((snapL, idx) => {
                const liveL = this.layers[idx];
                if (liveL && snapL) {
                    snapL.x = liveL.x;
                    snapL.y = liveL.y;
                }
            });
        }

        this.width = rect.width;
        this.height = rect.height;
        const dx = -rect.x;
        const dy = -rect.y;

        for (const layer of this.layers) {
            if (layer.maskPlacement) this.shiftMask(layer, dx, dy);
            layer.x += dx;
            layer.y += dy;
            if (layer.movie) {
                this._applyMovieCropMeta(layer, rect.x, rect.y, rect.width, rect.height);
            }
        }

        if (this.canvas) {
            this.canvas.width = this.width;
            this.canvas.height = this.height;
        }
        if (this.overlay) {
            this.overlay.width = this.width;
            this.overlay.height = this.height;
        }

        this.recordHistory('Trim Canvas');
        this.render();
        this.notifyUI();
        return true;
    }

    addAdjustmentLayer(kind, settings = {}) {
        const layer = this.addLayer(`${kind} Adjustment`);
        layer.isAdjustment = true;
        layer.adjustment = {
            kind,
            ...settings
        };
        this.recordHistory(`Add ${kind} Adjustment Layer`);
        this.render();
        this.notifyUI();
        return layer;
    }

    applyContentAwareFill() {
        const layer = this.getActiveLayer();
        if (!layer || !this.selection) return;

        const mask = this._activeMaskForLayer(layer);
        if (mask && mask.length === layer.width * layer.height &&
            this._applyRustPixelOp(layer, 'Content-Aware Fill', (rust, px, _, at) =>
                rust.applyContentAwareFill(px, at.mask(mask), at.width, at.height, 24)
            )) return;

        // Matching ContentFill.c patch synthesis
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;
        // Sample neighboring boundary pixels and initialize hole
        let sumR = 0, sumG = 0, sumB = 0, borderCount = 0;
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const isSelected = this.selection.mask ? (this.selection.mask[y * w + x] > 0) : true;
                if (!isSelected) {
                    let isBorder = false;
                    for (const [dy, dx] of [[-1, 0], [1, 0], [0, -1], [0, 1]]) {
                        const ny = y + dy, nx = x + dx;
                        if (ny >= 0 && ny < h && nx >= 0 && nx < w) {
                            if (this.selection.mask && this.selection.mask[ny * w + nx] > 0) {
                                isBorder = true;
                                break;
                            }
                        }
                    }
                    if (isBorder) {
                        const idx = (y * w + x) * 4;
                        sumR += data[idx];
                        sumG += data[idx + 1];
                        sumB += data[idx + 2];
                        borderCount++;
                    }
                }
            }
        }

        const avgR = borderCount > 0 ? Math.round(sumR / borderCount) : 128;
        const avgG = borderCount > 0 ? Math.round(sumG / borderCount) : 128;
        const avgB = borderCount > 0 ? Math.round(sumB / borderCount) : 128;

        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                if (this.selection.mask && this.selection.mask[y * w + x] > 0) {
                    const idx = (y * w + x) * 4;
                    data[idx] = avgR;
                    data[idx + 1] = avgG;
                    data[idx + 2] = avgB;
                    data[idx + 3] = 255;
                }
            }
        }

        // Diffuse inward with Laplace smoothing
        for (let iter = 0; iter < 20; iter++) {
            for (let y = 1; y < h - 1; y++) {
                for (let x = 1; x < w - 1; x++) {
                    const idx = (y * w + x) * 4;
                    if (data[idx + 3] === 0 || (this.selection.mask && this.selection.mask[y * w + x] > 0)) {
                        const top = ((y - 1) * w + x) * 4;
                        const bot = ((y + 1) * w + x) * 4;
                        const left = (y * w + x - 1) * 4;
                        const right = (y * w + x + 1) * 4;

                        data[idx] = (data[top] + data[bot] + data[left] + data[right]) >> 2;
                        data[idx + 1] = (data[top + 1] + data[bot + 1] + data[left + 1] + data[right + 1]) >> 2;
                        data[idx + 2] = (data[top + 2] + data[bot + 2] + data[left + 2] + data[right + 2]) >> 2;
                        data[idx + 3] = 255;
                    }
                }
            }
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Content-Aware Fill');
        this.render();
    }

    // --- Transforms & Utilities ---

    selectLayerUnderPoint(x, y) {
        for (let i = this.layers.length - 1; i >= 0; i--) {
            const l = this.layers[i];
            if (!l.visible) continue;
            if (x >= l.x && x <= l.x + l.width && y >= l.y && y <= l.y + l.height) {
                // Check non-transparent pixel
                const lx = Math.floor(x - l.x);
                const ly = Math.floor(y - l.y);
                const alpha = l.ctx.getImageData(lx, ly, 1, 1).data[3];
                if (alpha > 5) {
                    this.activeLayerId = l.id;
                    this.notifyUI();
                    return l;
                }
            }
        }
        return null;
    }

    updateTransformBox() {
        const l = this.getActiveLayer();
        if (l) {
            this.transformBox = { x: l.x, y: l.y, width: l.width, height: l.height };
        } else {
            this.transformBox = null;
        }
    }

    flipLayer(horizontally = true) {
        const l = this.getActiveLayer();
        if (!l) return;
        if (horizontally) l.flipX = !l.flipX;
        else l.flipY = !l.flipY;
        this.recordHistory(`Flip Layer ${horizontally ? 'Horizontal' : 'Vertical'}`);
        this.render();
    }

    flipCanvas(horizontally = true) {
        for (const l of this.layers) {
            if (horizontally) {
                l.x = this.width - (l.x + l.width);
                l.flipX = !l.flipX;
            } else {
                l.y = this.height - (l.y + l.height);
                l.flipY = !l.flipY;
            }
        }
        if (horizontally) {
            this.guides.vertical = this.guides.vertical.map(v => this.width - v);
        } else {
            this.guides.horizontal = this.guides.horizontal.map(h => this.height - h);
        }
        this.recordHistory(`Flip Canvas ${horizontally ? 'Horizontal' : 'Vertical'}`);
        this.render();
    }

    // --- Viewport Navigation ---

    fitToScreen(containerWidth = window.innerWidth - 360, containerHeight = window.innerHeight - 120) {
        const scaleX = (containerWidth - 60) / this.width;
        const scaleY = (containerHeight - 60) / this.height;
        const fitScale = Math.min(scaleX, scaleY, 1.0);
        this.zoomTo(Math.max(0.05, fitScale));
        this.viewport.panX = (containerWidth - this.width * this.viewport.zoom) / 2;
        this.viewport.panY = (containerHeight - this.height * this.viewport.zoom) / 2;
        if (this.onZoomChange) this.onZoomChange(this.viewport.zoom);
    }

    zoomTo(level) {
        this.viewport.zoom = Math.max(0.05, Math.min(32.0, level));
        if (this.onZoomChange) this.onZoomChange(this.viewport.zoom);
    }

    zoomIn() { this.zoomTo(this.viewport.zoom * 1.25); }
    zoomOut() { this.zoomTo(this.viewport.zoom / 1.25); }

    // --- History / Undo ---

    recordHistory(name = 'Action') {
        this.pendingSeek = null;
        if (!this.history.length && !this.isHeadless && globalThis.__TAURI__?.core && globalThis.NativeRaster) {
            this.nativeRaster?.close();
            this.nativeRaster = new globalThis.NativeRaster(globalThis.__TAURI__.core.invoke);
        }
        // Discard future redos
        this.history = this.history.slice(0, this.historyIndex + 1);

        const previous = new Map(this.history[this.historyIndex]?.layers.map(l => [l.id, l]));
        const newCanvas = (w, h) => this.createCanvas(w, h);
        const snapshot = {
            name,
            activeLayerId: this.activeLayerId,
            width: this.width,
            height: this.height,
            layers: this.layers.map(l => {
                const prior = previous.get(l.id);
                const tiles = snapshotTiles(l.canvas, prior?.tiles);
                const maskTiles = l.hasMask ? snapshotTiles(l.maskCanvas, prior?.maskTiles) : [];
                // An edit since the last step makes the kept original outdated
                l.pixelSource = currentSource(l.canvas, l.pixelSource, tiles, prior?.tiles, prior?.pixelSource, newCanvas);
                l.maskPixelSource = currentSource(l.maskCanvas, l.maskPixelSource, maskTiles, prior?.maskTiles, prior?.maskPixelSource, newCanvas);
                return {
                    isGroup: l.isGroup, parentId: l.parentId, collapsed: l.collapsed,
                    adjustment: cloneHistoryValue(l.adjustment), shape: cloneHistoryValue(l.shape),
                    movie: cloneHistoryValue(l.movie), gif: cloneGif(l.gif),
                    isFilterLayer: l.isFilterLayer, filterLayerSettings: cloneHistoryValue(l.filterLayerSettings),
                    id: l.id,
                    name: l.name,
                    visible: l.visible,
                    opacity: l.opacity,
                    blendMode: l.blendMode,
                    x: l.x,
                    y: l.y,
                    width: l.width,
                    height: l.height,
                    rotation: l.rotation,
                    flipX: l.flipX,
                    flipY: l.flipY,
                    tiles,
                    hasMask: l.hasMask,
                    maskTiles,
                    maskEnabled: l.maskEnabled,
                    maskLinked: l.maskLinked !== false,
                    maskPlacement: cloneHistoryValue(l.maskPlacement),
                    maskSourceId: l.maskSourceId,
                    liveText: l.liveText ? JSON.parse(JSON.stringify(l.liveText)) : null,
                    shapeType: l.shapeType || null,
                    shapeCornerRadius: l.shapeCornerRadius || 0,
                    effects: l.effects ? JSON.parse(JSON.stringify(l.effects)) : null,
                    fillOpacity: l.fillOpacity,
                    sampling: l.sampling,
                    imageFile: l.imageFile,
                    _extra: cloneHistoryValue(l._extra),
                    vectorMask: cloneHistoryValue(l.vectorMask),
                    fillLayer: cloneHistoryValue(l.fillLayer),
                    // Replaced as a whole, never written into, so every step can share them
                    bitDepth: l.bitDepth,
                    pixels16: l.pixels16,
                    pixelSource: l.pixelSource,
                    maskPixelSource: l.maskPixelSource
                };
            })
        };

        snapshot.guides = cloneHistoryValue(this.guides);
        this.history.push(snapshot);
        // Count each shared tile once, assigning it to the newest retaining revision.
        const seen = new Set();
        let bytes = 0;
        for (let i = this.history.length - 1; i >= 0; i--) {
            const item = this.history[i];
            item.bytes = 0;
            for (const layer of item.layers) {
                for (const tiles of [layer.tiles, layer.maskTiles]) {
                    for (const tile of tiles) {
                        if (seen.has(tile)) continue;
                        seen.add(tile);
                        item.bytes += tile.bytes;
                    }
                }
                const frames = layer.gif?.frames || [];
                for (const source of [layer.pixelSource, layer.maskPixelSource, layer.pixels16,
                    ...frames.flatMap(frame => [frame.rgba, frame.source])]) {
                    if (source?.tiles) {
                        for (const tile of source.tiles) {
                            if (seen.has(tile)) continue;
                            seen.add(tile);
                            item.bytes += tile.bytes;
                        }
                        continue;
                    }
                    const data = source?.image || source;
                    if (!data || seen.has(data)) continue;
                    seen.add(data);
                    item.bytes += source.byteLength || source.width * source.height * 4;
                }
            }
            bytes += item.bytes;
            if ((bytes > 512 * 1024 * 1024 || this.history.length - i > this.maxHistory)
                && this.history.length - i > 2) {
                this.history.splice(0, i + 1);
                break;
            }
        }
        this.historyIndex = this.history.length - 1;

        this.nativeRaster?.commit(this, snapshot);
        if (this.onHistoryChange) this.onHistoryChange(this.history, this.historyIndex);
    }

    undo() { return this.seekHistory((this.pendingSeek?.index ?? this.historyIndex) - 1); }
    redo() { return this.seekHistory((this.pendingSeek?.index ?? this.historyIndex) + 1); }

    seekHistory(index) {
        const snapshot = this.history[index];
        if (!snapshot) return;
        const native = this.nativeRaster;
        const request = this.pendingSeek = { index };
        const apply = () => {
            if (this.pendingSeek !== request || this.history[index] !== snapshot ||
                native !== this.nativeRaster || this.isInteracting) return;
            this.pendingSeek = null;
            this.historyIndex = index;
            this.restoreSnapshot(snapshot);
            native?.evict(this, snapshot);
        };
        if (!native || !snapshot.stored || snapshot.layers.every(l =>
            l.tiles.every(t => t.image) && l.maskTiles.every(t => t.image))) return apply();
        return native.load(this, snapshot).then(apply).catch(error => {
            if (this.pendingSeek === request) {
                this.pendingSeek = null;
                this.notifyStatus('Unable to restore history. ' + error);
            }
        });
    }

    restoreSnapshot(snapshot) {
        this.guides = cloneHistoryValue(snapshot.guides || this.guides);
        this.activeLayerId = snapshot.activeLayerId;
        if ((snapshot.width && snapshot.width !== this.width) || (snapshot.height && snapshot.height !== this.height)) {
            // A selection has the size of the canvas it was made on
            this.selection = null;
            this.selectionPath = null;
        }
        if (snapshot.width) this.width = snapshot.width;
        if (snapshot.height) this.height = snapshot.height;
        if (this.canvas) {
            this.canvas.width = this.width;
            this.canvas.height = this.height;
        }
        if (this.overlay) {
            this.overlay.width = this.width;
            this.overlay.height = this.height;
        }
        this.maskMoveTarget = null;
        this.layers = snapshot.layers.map(({ tiles, maskTiles, ...l }) => {
            const canvas = this.createCanvas(l.width, l.height);
            canvas.width = l.width;
            canvas.height = l.height;
            restoreTiles(canvas, tiles);

            let maskCanvas = null;
            if (l.hasMask && maskTiles.length) {
                maskCanvas = this.createCanvas(l.width, l.height);
                maskCanvas.width = l.width;
                maskCanvas.height = l.height;
                restoreTiles(maskCanvas, maskTiles);
            }

            return {
                ...l,
                adjustment: cloneHistoryValue(l.adjustment), shape: cloneHistoryValue(l.shape),
                movie: cloneHistoryValue(l.movie), gif: cloneGif(l.gif),
                filterLayerSettings: cloneHistoryValue(l.filterLayerSettings),
                liveText: l.liveText ? JSON.parse(JSON.stringify(l.liveText)) : null,
                shapeType: l.shapeType || null,
                shapeCornerRadius: l.shapeCornerRadius || 0,
                effects: l.effects ? JSON.parse(JSON.stringify(l.effects)) : null,
                _extra: cloneHistoryValue(l._extra),
                vectorMask: cloneHistoryValue(l.vectorMask),
                fillLayer: cloneHistoryValue(l.fillLayer),
                canvas,
                ctx: canvas.getContext('2d', { willReadFrequently: true }),
                pixelSource: LayerSource.restored(canvas, l.pixelSource),
                maskPixelSource: LayerSource.restored(maskCanvas, l.maskPixelSource),
                maskCanvas,
                maskCtx: maskCanvas ? maskCanvas.getContext('2d', { willReadFrequently: true }) : null
            };
        });

        this.render();
        this.notifyUI();
        if (this.onHistoryChange) this.onHistoryChange(this.history, this.historyIndex);
    }

    // --- Helpers ---

    notifyUI() {
        if (this.onLayerListChange) this.onLayerListChange(this.layers);
        if (this.onActiveLayerChange) this.onActiveLayerChange(this.getActiveLayer());
    }

    notifyStatus(message) {
        if (this.onStatusChange) this.onStatusChange(message);
    }

    createCanvas(w, h) {
        if (!this.isHeadless && typeof window !== 'undefined' && typeof HTMLCanvasElement !== 'undefined' && typeof document !== 'undefined' && document.createElement) {
            const canvas = document.createElement('canvas');
            canvas.width = w;
            canvas.height = h;
            return canvas;
        }
        return createMockCanvas(w, h);
    }

    // --- Extended Feature Parity Methods ---

    static get BLEND_MODES() {
        return BLEND_MODES;
    }

    cycleBlendMode(forward = true) {
        const active = this.getActiveLayer();
        if (!active) return;
        const modes = CompositorEngine.BLEND_MODES;
        let idx = modes.indexOf(active.blendMode);
        if (idx === -1) idx = 0;

        if (forward) {
            idx = (idx + 1) % modes.length;
        } else {
            idx = (idx - 1 + modes.length) % modes.length;
        }

        active.blendMode = modes[idx];
        this.recordHistory('Change Blend Mode');
        this.render();
        this.notifyUI();
    }

    resizeCanvas(newWidth, newHeight, anchor = 'center') {
        const oldW = this.width, oldH = this.height;
        if (this.historyIndex >= 0 && this.history[this.historyIndex]) {
            this.history[this.historyIndex].width = oldW;
            this.history[this.historyIndex].height = oldH;
            this.history[this.historyIndex].layers.forEach((snapL, idx) => {
                const liveL = this.layers[idx];
                if (liveL && snapL) {
                    snapL.x = liveL.x;
                    snapL.y = liveL.y;
                }
            });
        }

        this.width = Math.max(1, Math.min(30000, newWidth));
        this.height = Math.max(1, Math.min(30000, newHeight));

        let dx = 0, dy = 0;
        if (typeof anchor === 'number') {
            // Anchors 0..8 matching Mac CanvasSizeOptions (anchor % 3 for x, anchor / 3 for y)
            const ax = anchor % 3; // 0: left, 1: center, 2: right
            const ay = Math.floor(anchor / 3); // 0: top, 1: center, 2: bottom
            dx = ax === 0 ? 0 : (ax === 1 ? Math.round((this.width - oldW) / 2) : this.width - oldW);
            dy = ay === 0 ? 0 : (ay === 1 ? Math.round((this.height - oldH) / 2) : this.height - oldH);
        } else {
            switch (anchor) {
                case 'center':
                    dx = Math.round((this.width - oldW) / 2);
                    dy = Math.round((this.height - oldH) / 2);
                    break;
                case 'top-left':
                    dx = 0; dy = 0;
                    break;
                case 'top-right':
                    dx = this.width - oldW; dy = 0;
                    break;
                case 'bottom-left':
                    dx = 0; dy = this.height - oldH;
                    break;
                case 'bottom-right':
                    dx = this.width - oldW; dy = this.height - oldH;
                    break;
            }
        }

        for (const layer of this.layers) {
            if (layer.maskPlacement) this.shiftMask(layer, dx, dy);
            layer.x += dx;
            layer.y += dy;
        }

        if (dx !== 0) {
            this.guides.vertical = this.guides.vertical.map(v => v + dx);
        }
        if (dy !== 0) {
            this.guides.horizontal = this.guides.horizontal.map(h => h + dy);
        }

        if (this.canvas) {
            this.canvas.width = this.width;
            this.canvas.height = this.height;
        }
        if (this.overlay) {
            this.overlay.width = this.width;
            this.overlay.height = this.height;
        }

        this.recordHistory('Canvas Size');
        this.render();
        this.notifyUI();
    }

    // Scales a layer from its original pixels, which it keeps (see engine/layer-source.js)
    resampleLayer(layer, width, height) {
        LayerSource.resample(layer, width, height, (w, h) => this.createCanvas(w, h));
    }

    resizeImage(newWidth, newHeight) {
        const scaleX = newWidth / this.width;
        const scaleY = newHeight / this.height;

        this.width = Math.max(1, Math.min(30000, newWidth));
        this.height = Math.max(1, Math.min(30000, newHeight));

        for (const layer of this.layers) {
            if (layer.maskPlacement) {
                const { x, y } = this.maskPosition(layer);
                this.shiftMask(layer, x * (scaleX - 1), y * (scaleY - 1));
                const p = layer.maskPlacement;
                if (Array.isArray(p.size)) p.size = [p.size[0] * scaleX, p.size[1] * scaleY];
                if (Number.isFinite(p.width)) p.width *= scaleX;
                if (Number.isFinite(p.height)) p.height *= scaleY;
            }
            layer.x = Math.round(layer.x * scaleX);
            layer.y = Math.round(layer.y * scaleY);
            const newLayerW = Math.max(1, Math.round(layer.width * scaleX));
            const newLayerH = Math.max(1, Math.round(layer.height * scaleY));

            this.resampleLayer(layer, newLayerW, newLayerH);

            if (layer.movie) {
                layer.movie.targetWidth = newLayerW;
                layer.movie.targetHeight = newLayerH;
            }
        }

        this.guides.vertical = this.guides.vertical.map(v => Math.round(v * scaleX));
        this.guides.horizontal = this.guides.horizontal.map(h => Math.round(h * scaleY));

        if (this.canvas) {
            this.canvas.width = this.width;
            this.canvas.height = this.height;
        }
        if (this.overlay) {
            this.overlay.width = this.width;
            this.overlay.height = this.height;
        }

        this.recordHistory('Image Size');
        this.render();
        this.notifyUI();
    }

    crop(x, y, width, height) {
        const clampedX = Math.max(0, Math.min(this.width, x));
        const clampedY = Math.max(0, Math.min(this.height, y));
        const clampedW = Math.max(1, Math.min(this.width - clampedX, width));
        const clampedH = Math.max(1, Math.min(this.height - clampedY, height));
        if (clampedW === this.width && clampedH === this.height) {
            this.cropBox = null;
            this.renderOverlay();
            return false;
        }

        this.width = clampedW;
        this.height = clampedH;

        for (const layer of this.layers) {
            if (layer.maskPlacement) this.shiftMask(layer, -clampedX, -clampedY);
            layer.x -= clampedX;
            layer.y -= clampedY;
            if (layer.movie) {
                this._applyMovieCropMeta(layer, clampedX, clampedY, clampedW, clampedH);
            }
        }

        if (this.canvas) {
            this.canvas.width = this.width;
            this.canvas.height = this.height;
        }
        if (this.overlay) {
            this.overlay.width = this.width;
            this.overlay.height = this.height;
        }

        this.guides.vertical = this.guides.vertical.map(v => v - clampedX).filter(v => v >= 0 && v <= this.width);
        this.guides.horizontal = this.guides.horizontal.map(h => h - clampedY).filter(h => h >= 0 && h <= this.height);
        // It belonged to the old canvas
        this.selection = null;
        this.selectionPath = null;
        this.cropBox = null;
        this.recordHistory('Crop');
        this.render();
        this.notifyUI();
        return true;
    }

    applyCurves(curveTable, channel = 'rgb') {
        const layer = this.getActiveLayer();
        if (!layer) return;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;

        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            if (channel === 'rgb' || channel === 'red') data[i] = curveTable[data[i]];
            if (channel === 'rgb' || channel === 'green') data[i + 1] = curveTable[data[i + 1]];
            if (channel === 'rgb' || channel === 'blue') data[i + 2] = curveTable[data[i + 2]];
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Curves');
        this.render();
    }

    // Curves… with a CurvesSettings (composite and per-channel curves).
    applyCurvesSettings(settings) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || !settings || !settings.isValid) return false;
        if (this._applyRustPixelOp(layer, 'Curves', (rust, px, _, at) =>
            rust.applyCurves(px, settings)
        )) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        settings.applyTo(imgData);
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Curves');
        this.render();
        return true;
    }

    applyExposure(exposure = 0, offset = 0, gamma = 1.0) {
        const layer = this.getActiveLayer();
        if (!layer) return;
        if (this._applyRustPixelOp(layer, 'Exposure', (rust, px, _, at) =>
            rust.applyExposure(px, exposure, offset, gamma)
        )) return;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const scale = Math.pow(2, exposure);
        const invGamma = 1.0 / Math.max(0.01, gamma);

        const lut = new Uint8Array(256);
        for (let i = 0; i < 256; i++) {
            let v = (i / 255.0) * scale + (offset / 255.0);
            v = Math.max(0, Math.min(1, v));
            v = Math.pow(v, invGamma);
            lut[i] = Math.round(v * 255);
        }

        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            data[i] = lut[data[i]];
            data[i + 1] = lut[data[i + 1]];
            data[i + 2] = lut[data[i + 2]];
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Exposure');
        this.render();
    }

    applyGradientMap(gradientTable) {
        const layer = this.getActiveLayer();
        if (!layer) return;
        if (Array.isArray(gradientTable) && gradientTable.length === 256 &&
            this._applyRustPixelOp(layer, 'Gradient Map', (rust, px, _, at) =>
                rust.applyGradientMap(px, gradientTable)
            )) return;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;

        // Matching AdjustPixels.c: level = (2126*r + 7152*g + 722*b + 5000) / 10000
        for (let i = 0; i < data.length; i += 4) {
            const a = data[i + 3];
            if (a === 0) continue;
            const r = data[i], g = data[i + 1], b = data[i + 2];
            const level = Math.min(255, Math.floor((2126 * r + 7152 * g + 722 * b + 5000) / 10000));
            const color = gradientTable[level]; // { r, g, b }
            data[i] = color.r;
            data[i + 1] = color.g;
            data[i + 2] = color.b;
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Gradient Map');
        this.render();
    }

    // --- Brush Stepping & Tool Properties ---

    stepBrushSize(delta = 5) {
        const current = this.toolSettings.brush.size;
        const next = Math.max(1, Math.min(1000, current + delta));
        this.toolSettings.brush.size = next;
        return next;
    }

    stepBrushHardness(delta = 25) {
        const current = this.toolSettings.brush.hardness;
        const next = Math.max(0, Math.min(100, current + delta));
        this.toolSettings.brush.hardness = next;
        return next;
    }

    // --- Guides & Snapping Pipeline ---

    addGuide(guideOrAxis, maybePos) {
        if (this.locksGuides) return null;
        let axis, position, id;
        if (typeof guideOrAxis === 'object') {
            axis = guideOrAxis.axis;
            position = guideOrAxis.position;
            id = guideOrAxis.id || 'g_' + Math.random().toString(36).substring(2, 9);
        } else {
            axis = guideOrAxis;
            position = maybePos;
            id = 'g_' + Math.random().toString(36).substring(2, 9);
        }
        const guide = { id, axis, position: Math.round(position) };
        if (axis === 'vertical') {
            this.guides.vertical.push(guide.position);
        } else {
            this.guides.horizontal.push(guide.position);
        }
        this.recordHistory('Add Guide');
        this.render();
        return guide;
    }

    removeGuide(guideOrPosition, axis) {
        if (this.locksGuides) return false;
        let pos = typeof guideOrPosition === 'object' ? guideOrPosition.position : guideOrPosition;
        let ax = typeof guideOrPosition === 'object' ? guideOrPosition.axis : axis;
        if (ax === 'vertical') {
            const idx = this.guides.vertical.indexOf(pos);
            if (idx !== -1) {
                this.guides.vertical.splice(idx, 1);
                this.recordHistory('Remove Guide');
                this.render();
                return true;
            }
        } else if (ax === 'horizontal') {
            const idx = this.guides.horizontal.indexOf(pos);
            if (idx !== -1) {
                this.guides.horizontal.splice(idx, 1);
                this.recordHistory('Remove Guide');
                this.render();
                return true;
            }
        }
        return false;
    }

    clearGuides() {
        // Clear Guides works even when locked (matching GuideTests.swift)
        this.guides.horizontal = [];
        this.guides.vertical = [];
        this.recordHistory('Clear Guides');
        this.render();
    }

    cropSnapTargets() {
        if (!this.snapEnabled) return { xs: [], ys: [] };
        const xs = new Set();
        const ys = new Set();

        if (this.snapToDocumentBounds) {
            xs.add(0);
            xs.add(this.width);
            ys.add(0);
            ys.add(this.height);
        }

        if (this.snapToLayers) {
            for (const l of this.layers) {
                if (!l.visible) continue;
                xs.add(l.x);
                xs.add(l.x + l.width);
                ys.add(l.y);
                ys.add(l.y + l.height);
            }
        }

        if (this.snapToGuides && this.showGuides) {
            for (const v of this.guides.vertical) xs.add(v);
            for (const h of this.guides.horizontal) ys.add(h);
        }

        if (this.snapToGrid && this.showGrid) {
            if (this.layoutGrid) {
                for (const x of this.layoutGrid.lines(this.width)) xs.add(x);
                for (const y of this.layoutGrid.lines(this.height)) ys.add(y);
            } else {
                for (let x = 0; x <= this.width; x += 8) xs.add(x);
                for (let y = 0; y <= this.height; y += 8) ys.add(y);
            }
        }

        return { xs: Array.from(xs).sort((a, b) => a - b), ys: Array.from(ys).sort((a, b) => a - b) };
    }

    transformSnapTargets(excluding = []) {
        if (!this.snapEnabled) return { xs: [], ys: [] };
        const snap = this.cropSnapTargets();
        const xs = new Set(snap.xs);
        const ys = new Set(snap.ys);

        if (this.snapToDocumentBounds) {
            xs.add(Math.round(this.width / 2));
            ys.add(Math.round(this.height / 2));
        }

        if (this.snapToLayers) {
            for (const l of this.layers) {
                if (!l.visible || excluding.includes(l.id)) continue;
                xs.add(Math.round(l.x + l.width / 2));
                ys.add(Math.round(l.y + l.height / 2));
            }
        }

        return { xs: Array.from(xs).sort((a, b) => a - b), ys: Array.from(ys).sort((a, b) => a - b) };
    }

    // --- Clone Stamp & Spot Healing Pipeline ---

    setCloneSource(x, y) {
        this.samplePoint = { x: Math.round(x), y: Math.round(y) };
        this.cloneOffset = null;
    }

    applyCloneStampStroke(startX, startY, endX = startX, endY = startY) {
        const layer = this.getActiveLayer();
        if (!layer) return false;
        if (!this.samplePoint) {
            throw new Error('Clone Stamp requires a source point. Set sample point first.');
        }
        const stroke = this._beginCloneStroke(layer, startX, startY);
        this._cloneTo(stroke, endX, endY);
        this._endStroke(stroke, 'Clone Stamp');
        return true;
    }

    applySpotHealing(targetX, targetY, radius = 12) {
        const layer = this.getActiveLayer();
        if (!layer) return false;
        const lx = targetX - (layer.x || 0);
        const ly = targetY - (layer.y || 0);

        if (this._applyRustPixelOp(layer, 'Spot Healing', (rust, px, _, at) =>
            rust.applySpotHealing(px, at.width, at.height, at.x(lx), at.y(ly), at.length(radius))
        )) return true;

        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;

        // Collect boundary pixel colors just outside radius
        let sumR = 0, sumG = 0, sumB = 0, count = 0;
        const outerR = radius + 2;
        for (let angle = 0; angle < Math.PI * 2; angle += 0.2) {
            const bx = Math.round(lx + Math.cos(angle) * outerR);
            const by = Math.round(ly + Math.sin(angle) * outerR);
            if (bx >= 0 && bx < w && by >= 0 && by < h) {
                const idx = (by * w + bx) * 4;
                if (data[idx + 3] > 0) {
                    sumR += data[idx];
                    sumG += data[idx + 1];
                    sumB += data[idx + 2];
                    count++;
                }
            }
        }

        const avgR = count > 0 ? Math.round(sumR / count) : 128;
        const avgG = count > 0 ? Math.round(sumG / count) : 128;
        const avgB = count > 0 ? Math.round(sumB / count) : 128;

        for (let dy = -radius; dy <= radius; dy++) {
            for (let dx = -radius; dx <= radius; dx++) {
                const distSq = dx * dx + dy * dy;
                if (distSq <= radius * radius) {
                    const px = Math.round(lx + dx);
                    const py = Math.round(ly + dy);
                    if (px >= 0 && px < w && py >= 0 && py < h) {
                        const idx = (py * w + px) * 4;
                        const weight = Math.min(1.0, 1.2 * (1.0 - Math.sqrt(distSq) / radius));
                        data[idx] = Math.round(data[idx] * (1 - weight) + avgR * weight);
                        data[idx + 1] = Math.round(data[idx + 1] * (1 - weight) + avgG * weight);
                        data[idx + 2] = Math.round(data[idx + 2] * (1 - weight) + avgB * weight);
                        data[idx + 3] = 255;
                    }
                }
            }
        }

        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Spot Healing');
        this.render();
        return true;
    }

    // --- Vector Shapes Pipeline ---

    addShapeLayer(type, rect = {}, options = {}) {
        const x = rect.x !== undefined ? rect.x : 0;
        const y = rect.y !== undefined ? rect.y : 0;
        const width = rect.width !== undefined ? rect.width : 100;
        const height = rect.height !== undefined ? rect.height : 100;
        const cornerRadius = options.cornerRadius || 0;
        const fill = options.fill !== undefined ? options.fill : true;
        const stroke = options.stroke !== undefined ? options.stroke : false;
        const strokeWidth = options.strokeWidth || 2;
        const color = options.color || this.foregroundColor;

        const typeCap = type.charAt(0).toUpperCase() + type.slice(1);
        const layerName = `${typeCap} ${this.shapeLayerCounter++}`;
        const layer = this.createLayer(layerName, width, height);
        layer.x = x;
        layer.y = y;
        layer.width = width;
        layer.height = height;

        const ctx = layer.ctx;
        ctx.save();
        ctx.fillStyle = color;
        ctx.strokeStyle = options.strokeColor || this.backgroundColor;
        ctx.lineWidth = strokeWidth;

        if (type === 'ellipse') {
            const rx = width / 2;
            const ry = height / 2;
            ctx.beginPath();
            ctx.ellipse(rx, ry, rx, ry, 0, 0, Math.PI * 2);
            if (fill) ctx.fill();
            if (stroke) ctx.stroke();
        } else if (type === 'rounded' || cornerRadius > 0) {
            const maxR = Math.min(width, height) / 2;
            const effectiveR = Math.min(cornerRadius, maxR);
            ctx.beginPath();
            if (ctx.roundRect) {
                ctx.roundRect(0, 0, width, height, effectiveR);
            } else {
                ctx.rect(0, 0, width, height);
            }
            if (fill) ctx.fill();
            if (stroke) ctx.stroke();
            layer.shapeCornerRadius = effectiveR;
        } else {
            ctx.beginPath();
            ctx.rect(0, 0, width, height);
            if (fill) ctx.fill();
            if (stroke) ctx.stroke();
        }

        ctx.restore();
        layer.shapeType = type;

        const activeIdx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (activeIdx !== -1) {
            this.layers.splice(activeIdx + 1, 0, layer);
        } else {
            this.layers.push(layer);
        }
        this.activeLayerId = layer.id;
        this.recordHistory('Shape');
        this.render();
        this.notifyUI();
        return layer;
    }

    // --- Live Text Pipeline ---

    addTextLayer(options = {}) {
        const text = options.text || 'Text';
        const x = options.x !== undefined ? options.x : 0;
        const y = options.y !== undefined ? options.y : 0;
        const fontSize = options.fontSize || 48;
        const font = options.font || 'Segoe UI';
        const color = options.color || this.foregroundColor;
        const alignment = options.alignment || 'left';
        const tracking = options.tracking || 0;
        const boxSize = options.boxSize || null;

        const layer = this.createLayer(`Text - ${text.substring(0, 12)}`, 100, 40);
        layer.x = x;
        layer.y = y;
        layer.liveText = {
            content: text,
            font,
            fontSize,
            color,
            alignment,
            tracking,
            boxSize
        };

        this.renderTextLayerCanvas(layer);

        const activeIdx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (activeIdx !== -1) {
            this.layers.splice(activeIdx + 1, 0, layer);
        } else {
            this.layers.push(layer);
        }
        this.activeLayerId = layer.id;
        this.recordHistory('Add Text');
        this.render();
        this.notifyUI();
        return layer;
    }

    editTextLayer(layerId, newContent, newStyle = {}) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer || !layer.liveText) return false;

        layer.liveText.content = newContent;
        Object.assign(layer.liveText, newStyle);
        this.renderTextLayerCanvas(layer);
        this.recordHistory('Edit Text');
        this.render();
        return true;
    }

    renderTextLayerCanvas(layer) {
        const t = layer.liveText;
        const w = t.boxSize ? t.boxSize.width : Math.max(100, Math.round(t.content.length * t.fontSize * 0.7));
        const h = t.boxSize ? t.boxSize.height : Math.max(40, Math.round(t.fontSize * 1.5));

        layer.width = w;
        layer.height = h;
        layer.canvas = this.createCanvas(w, h);
        layer.ctx = layer.canvas.getContext('2d', { willReadFrequently: true });

        const ctx = layer.ctx;
        ctx.save();
        ctx.font = `${t.fontSize}px ${t.font}`;
        ctx.fillStyle = t.color;
        ctx.textAlign = t.alignment;
        ctx.textBaseline = 'top';

        const drawX = t.alignment === 'right' ? w : (t.alignment === 'center' ? w / 2 : 0);
        ctx.fillText(t.content, drawX, 0);
        ctx.restore();
    }

    // --- Outer Glow & Layer Effects ---

    validateOuterGlow(effect) {
        return moduleValidateOuterGlow(effect);
    }

    setOuterGlow(layerId, effect) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer) return false;
        if (effect === null) {
            if (layer.effects) delete layer.effects.outerGlow;
            this.recordHistory('Remove Outer Glow');
            this.render();
            return true;
        }
        if (!this.validateOuterGlow(effect)) {
            throw new Error('Invalid Outer Glow effect parameters');
        }
        layer.effects = layer.effects || {};
        layer.effects.outerGlow = { ...effect };
        this.recordHistory('Layer Effect: Outer Glow');
        this.render();
        return true;
    }

    validateInnerGlow(effect) {
        return moduleValidateInnerGlow(effect);
    }

    setInnerGlow(layerId, effect) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer) return false;
        if (effect === null) {
            if (layer.effects) delete layer.effects.innerGlow;
            this.recordHistory('Remove Inner Glow');
            this.render();
            return true;
        }
        if (!this.validateInnerGlow(effect)) {
            throw new Error('Invalid Inner Glow effect parameters');
        }
        layer.effects = layer.effects || {};
        layer.effects.innerGlow = {
            enabled: effect.enabled !== false,
            size: effect.size !== undefined ? effect.size : 10,
            opacity: effect.opacity !== undefined ? effect.opacity : 0.75,
            red: effect.red !== undefined ? effect.red : 1.0,
            green: effect.green !== undefined ? effect.green : 1.0,
            blue: effect.blue !== undefined ? effect.blue : 1.0
        };
        this.recordHistory('Layer Effect: Inner Glow');
        this.render();
        return true;
    }

    validateColorOverlay(effect) {
        return moduleValidateColorOverlay(effect);
    }

    setColorOverlay(layerId, effect) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer) return false;
        if (effect === null) {
            if (layer.effects) delete layer.effects.colorOverlay;
            this.recordHistory('Remove Color Overlay');
            this.render();
            return true;
        }
        if (!this.validateColorOverlay(effect)) {
            throw new Error('Invalid Color Overlay parameters');
        }
        layer.effects = layer.effects || {};
        layer.effects.colorOverlay = {
            enabled: effect.enabled !== false,
            opacity: effect.opacity !== undefined ? effect.opacity : 1.0,
            blendMode: effect.blendMode || 'Normal',
            red: effect.red !== undefined ? effect.red : 1.0,
            green: effect.green !== undefined ? effect.green : 0.0,
            blue: effect.blue !== undefined ? effect.blue : 0.0
        };
        this.recordHistory('Layer Effect: Color Overlay');
        this.render();
        return true;
    }

    recordLastFilter(name, runner) {
        this.lastFilter = { name, run: runner };
    }

    repeatLastFilter() {
        if (!this.lastFilter || typeof this.lastFilter.run !== 'function') {
            this.notifyStatus('No previous filter to repeat.');
            return false;
        }
        return this.lastFilter.run();
    }

    _blendMaskedResult(layer, beforeData, mask) {
        if (!mask || !beforeData) return;
        const img = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const d = img.data;
        for (let i = 0; i < mask.length; i++) {
            const a = mask[i] / 255;
            if (a >= 1) continue;
            const p = i * 4;
            if (a <= 0) {
                d[p] = beforeData[p];
                d[p + 1] = beforeData[p + 1];
                d[p + 2] = beforeData[p + 2];
                d[p + 3] = beforeData[p + 3];
            } else {
                const inv = 1 - a;
                d[p] = Math.round(d[p] * a + beforeData[p] * inv);
                d[p + 1] = Math.round(d[p + 1] * a + beforeData[p + 1] * inv);
                d[p + 2] = Math.round(d[p + 2] * a + beforeData[p + 2] * inv);
                d[p + 3] = Math.round(d[p + 3] * a + beforeData[p + 3] * inv);
            }
        }
        layer.ctx.putImageData(img, 0, 0);
    }

    // --- Dither Filter (Mac RawDither / Dither parity) ---
    applyDither(layerId = null, options = {}) {
        const layer = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Dither', () => this.applyDither(null, options));
        const method = typeof options === 'string' ? options : (options.method || 'bayer4');
        const opts = typeof options === 'object' ? options : {};
        const palette = opts.palette || 'mono';
        const spread = opts.spread !== undefined ? opts.spread : 64;
        const chunky = Math.max(1, parseInt(opts.chunky, 10) || 1);
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Dither', (rust, px, _, at) =>
            rust.applyDither(px, at.width, at.height, method, palette, spread, at.steps(chunky), at.mask(mask))
        )) return true;
        const before = mask ? new Uint8ClampedArray(layer.ctx.getImageData(0, 0, layer.width, layer.height).data) : null;
        const ok = moduleApplyDither(layer, options);
        if (ok) {
            this._blendMaskedResult(layer, before, mask);
            this.recordHistory('Filter: Dither');
            this.render();
        }
        return ok;
    }

    // --- Scanlines Filter (Mac Scanlines parity) ---
    applyScanlines(layerId = null, options = {}) {
        const layer = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Scanlines', () => this.applyScanlines(null, options));
        const spacing = Math.max(2, parseInt(options.lineSpacing || options.spacing, 10) || 4);
        const lineWidth = Math.max(1, parseInt(options.lineWidth || options.thickness, 10) || 1);
        const intensity = options.intensity !== undefined ? options.intensity : (options.opacity !== undefined ? options.opacity : 0.5);
        const horizontal = (options.orientation || 'horizontal') === 'horizontal';
        const glow = options.glow || 0;
        const blackLevel = options.blackLevel || 0;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Scanlines', (rust, px, _, at) =>
            rust.applyScanlines(px, at.width, at.height, at.steps(spacing), at.steps(lineWidth), intensity, horizontal, glow, blackLevel, at.mask(mask))
        )) return true;
        const before = mask ? new Uint8ClampedArray(layer.ctx.getImageData(0, 0, layer.width, layer.height).data) : null;
        const ok = moduleApplyScanlines(layer, options);
        if (ok) {
            this._blendMaskedResult(layer, before, mask);
            this.recordHistory('Filter: Scanlines');
            this.render();
        }
        return ok;
    }

    // --- Finishing Filters (Vignette, Sharpen, Bloom/Glow) ---
    applyVignette(layerId = null, options = {}) {
        const layer = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Vignette', () => this.applyVignette(null, options));
        const amount = options.amount !== undefined ? options.amount : 0.5;
        const radius = options.radius !== undefined ? options.radius : 0.8;
        const roundness = options.roundness !== undefined ? options.roundness : 1.0;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Vignette', (rust, px, _, at) =>
            rust.applyVignette(px, at.width, at.height, amount, radius, roundness, at.mask(mask))
        )) return true;
        const before = mask ? new Uint8ClampedArray(layer.ctx.getImageData(0, 0, layer.width, layer.height).data) : null;
        const ok = moduleApplyVignette(layer, options);
        if (ok) {
            this._blendMaskedResult(layer, before, mask);
            this.recordHistory('Filter: Vignette');
            this.render();
        }
        return ok;
    }

    applySharpen(layerId = null, amount = 0.5) {
        const layer = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Sharpen', () => this.applySharpen(null, amount));
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Sharpen', (rust, px, _, at) =>
            rust.applySharpen(px, at.width, at.height, amount, at.mask(mask))
        )) return true;
        const before = mask ? new Uint8ClampedArray(layer.ctx.getImageData(0, 0, layer.width, layer.height).data) : null;
        const ok = moduleApplySharpen(layer, amount);
        if (ok) {
            this._blendMaskedResult(layer, before, mask);
            this.recordHistory('Filter: Sharpen');
            this.render();
        }
        return ok;
    }

    applyBloomGlow(layerId = null, options = {}) {
        const layer = layerId ? this.layers.find(l => l.id === layerId) : this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Bloom / Glow', () => this.applyBloomGlow(null, options));
        const threshold = options.threshold !== undefined ? options.threshold : 180;
        const intensity = options.intensity !== undefined ? options.intensity : 0.6;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Bloom / Glow', (rust, px, _, at) =>
            rust.applyBloomGlow(px, threshold, intensity, at.mask(mask))
        )) return true;
        const before = mask ? new Uint8ClampedArray(layer.ctx.getImageData(0, 0, layer.width, layer.height).data) : null;
        const ok = moduleApplyBloomGlow(layer, options);
        if (ok) {
            this._blendMaskedResult(layer, before, mask);
            this.recordHistory('Filter: Bloom / Glow');
            this.render();
        }
        return ok;
    }

    applyRimLight(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Rim Light', () => this.applyRimLight(options));
        const angleDeg = options.angle !== undefined ? Number(options.angle) : 0;
        const widthPx = options.width !== undefined ? Number(options.width) : 8;
        const intensity = options.intensity !== undefined ? Number(options.intensity) : 65;
        const rgb = Array.isArray(options.color)
            ? options.color
            : (() => {
                const c = this.hexToRgb(options.color || '#fff0dc');
                return [c.r | 0, c.g | 0, c.b | 0];
            })();
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Rim Light', (rust, px, _, at) =>
            rust.applyRimLight(px, at.width, at.height, angleDeg, at.length(widthPx, 64), intensity, rgb, at.mask(mask), at.scale)
        )) return true;

        const w = layer.width, h = layer.height;
        const img = layer.ctx.getImageData(0, 0, w, h);
        const src = new Uint8ClampedArray(img.data);
        const d = img.data;
        const rad = angleDeg * Math.PI / 180;
        const dx = Math.cos(rad) * Math.min(8, Math.max(1, widthPx));
        const dy = Math.sin(rad) * Math.min(8, Math.max(1, widthPx));
        const strength = Math.max(0, Math.min(2, intensity / 100));
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const i = (y * w + x) * 4;
                if (src[i + 3] === 0) continue;
                const sx = Math.round(x + dx), sy = Math.round(y + dy);
                const sampleA = (sx >= 0 && sy >= 0 && sx < w && sy < h) ? src[(sy * w + sx) * 4 + 3] / 255 : 0;
                const edge = Math.max(0, src[i + 3] / 255 - sampleA);
                const glow = Math.min(1, edge * strength);
                if (glow <= 0) continue;
                for (let ch = 0; ch < 3; ch++) {
                    const base = src[i + ch] / 255;
                    const g = glow * (rgb[ch] / 255);
                    d[i + ch] = Math.round((1 - (1 - base) * (1 - g)) * 255);
                }
            }
        }
        layer.ctx.putImageData(img, 0, 0);
        this._blendMaskedResult(layer, src, mask);
        this.recordHistory('Filter: Rim Light');
        this.render();
        return true;
    }

    applyLensCorrection(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Lens Correction', () => this.applyLensCorrection(options));
        const distortion = Number(options.distortion || 0);
        const chromatic = Number(options.chromatic || 0);
        const vignette = Number(options.vignette || 0);
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Lens Correction', (rust, px, _, at) =>
            rust.applyLensCorrection(px, at.width, at.height, distortion, chromatic, vignette, at.mask(mask))
        )) return true;

        const w = layer.width, h = layer.height;
        const img = layer.ctx.getImageData(0, 0, w, h);
        const src = new Uint8ClampedArray(img.data);
        const d = img.data;
        const k = Math.max(-100, Math.min(100, distortion)) / 100 * 0.45;
        const vig = Math.max(-100, Math.min(100, vignette)) / 100;
        const cx = (w - 1) * 0.5, cy = (h - 1) * 0.5;
        const invR = 1 / Math.max(1, Math.hypot(cx, cy));
        for (let y = 0; y < h; y++) {
            const ny = (y - cy) * invR;
            for (let x = 0; x < w; x++) {
                const nx = (x - cx) * invR;
                const r2 = nx * nx + ny * ny;
                const warp = 1 + k * r2;
                const sx = Math.round(cx + (x - cx) * warp);
                const sy = Math.round(cy + (y - cy) * warp);
                const i = (y * w + x) * 4;
                if (sx < 0 || sy < 0 || sx >= w || sy >= h) {
                    d[i] = d[i + 1] = d[i + 2] = d[i + 3] = 0;
                } else {
                    const si = (sy * w + sx) * 4;
                    const gain = Math.max(0.1, Math.min(2.5, 1 + vig * r2 * 0.85));
                    d[i] = Math.min(255, Math.round(src[si] * gain));
                    d[i + 1] = Math.min(255, Math.round(src[si + 1] * gain));
                    d[i + 2] = Math.min(255, Math.round(src[si + 2] * gain));
                    d[i + 3] = src[si + 3];
                }
            }
        }
        layer.ctx.putImageData(img, 0, 0);
        this._blendMaskedResult(layer, src, mask);
        this.recordHistory('Filter: Lens Correction');
        this.render();
        return true;
    }

    applyBlackAndWhite(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Black & White', () => this.applyBlackAndWhite(options));
        const reds = options.reds !== undefined ? Number(options.reds) : 40;
        const yellows = options.yellows !== undefined ? Number(options.yellows) : 60;
        const greens = options.greens !== undefined ? Number(options.greens) : 40;
        const cyans = options.cyans !== undefined ? Number(options.cyans) : 60;
        const blues = options.blues !== undefined ? Number(options.blues) : 20;
        const magentas = options.magentas !== undefined ? Number(options.magentas) : 80;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Black & White', (rust, px, _, at) =>
            rust.applyBlackAndWhite(px, reds, yellows, greens, cyans, blues, magentas, at.mask(mask))
        )) return true;

        const img = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const before = mask ? new Uint8ClampedArray(img.data) : null;
        const d = img.data;
        const wR = reds / 100, wY = yellows / 100, wG = greens / 100, wC = cyans / 100, wB = blues / 100, wM = magentas / 100;
        for (let i = 0; i < d.length; i += 4) {
            if (d[i + 3] === 0) continue;
            const r = d[i] / 255, g = d[i + 1] / 255, b = d[i + 2] / 255;
            const maxC = Math.max(r, g, b), minC = Math.min(r, g, b);
            let gray = minC;
            if (maxC - minC > 1e-6) {
                let midC, pw, sw;
                if (r >= g && g >= b) { midC = g; pw = wR; sw = wY; }
                else if (g >= r && r >= b) { midC = r; pw = wG; sw = wY; }
                else if (g >= b && b >= r) { midC = b; pw = wG; sw = wC; }
                else if (b >= g && g >= r) { midC = g; pw = wB; sw = wC; }
                else if (b >= r && r >= g) { midC = r; pw = wB; sw = wM; }
                else { midC = b; pw = wR; sw = wM; }
                gray = minC + (maxC - midC) * pw + (midC - minC) * sw;
            }
            const out = Math.max(0, Math.min(255, Math.round(gray * 255)));
            d[i] = d[i + 1] = d[i + 2] = out;
        }
        layer.ctx.putImageData(img, 0, 0);
        this._blendMaskedResult(layer, before, mask);
        this.recordHistory('Filter: Black & White');
        this.render();
        return true;
    }

    applyColorBalance(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.canvas) return false;
        this.recordLastFilter('Color Balance', () => this.applyColorBalance(options));
        const shadows = options.shadows || [0, 0, 0];
        const midtones = options.midtones || [0, 0, 0];
        const highlights = options.highlights || [0, 0, 0];
        const preserveLuminosity = options.preserveLuminosity !== false;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Color Balance', (rust, px, _, at) =>
            rust.applyColorBalance(px, shadows, midtones, highlights, preserveLuminosity, at.mask(mask))
        )) return true;

        const img = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const before = mask ? new Uint8ClampedArray(img.data) : null;
        const d = img.data;
        const s = shadows.map(v => Math.max(-100, Math.min(100, Number(v) || 0)) / 100);
        const m = midtones.map(v => Math.max(-100, Math.min(100, Number(v) || 0)) / 100);
        const h = highlights.map(v => Math.max(-100, Math.min(100, Number(v) || 0)) / 100);
        for (let i = 0; i < d.length; i += 4) {
            if (d[i + 3] === 0) continue;
            const r0 = d[i] / 255, g0 = d[i + 1] / 255, b0 = d[i + 2] / 255;
            const lum0 = 0.299 * r0 + 0.587 * g0 + 0.114 * b0;
            const ws = Math.max(0, Math.min(1, 1 - lum0 * 1.5));
            const wh = Math.max(0, Math.min(1, (lum0 - 0.33) * 1.5));
            const wm = Math.max(0, Math.min(1, 1 - Math.abs(lum0 - 0.5) * 2));
            let r = Math.max(0, Math.min(1, r0 + (s[0] * ws + m[0] * wm + h[0] * wh) * 0.5));
            let g = Math.max(0, Math.min(1, g0 + (s[1] * ws + m[1] * wm + h[1] * wh) * 0.5));
            let b = Math.max(0, Math.min(1, b0 + (s[2] * ws + m[2] * wm + h[2] * wh) * 0.5));
            if (preserveLuminosity) {
                const diff = lum0 - (0.299 * r + 0.587 * g + 0.114 * b);
                r = Math.max(0, Math.min(1, r + diff));
                g = Math.max(0, Math.min(1, g + diff));
                b = Math.max(0, Math.min(1, b + diff));
            }
            d[i] = Math.round(r * 255);
            d[i + 1] = Math.round(g * 255);
            d[i + 2] = Math.round(b * 255);
        }
        layer.ctx.putImageData(img, 0, 0);
        this._blendMaskedResult(layer, before, mask);
        this.recordHistory('Filter: Color Balance');
        this.render();
        return true;
    }

    // --- Compositor 2.x Filters & Fill Opacity (Rust-accelerated in Tauri v2, JS fallback in Electron/Node) ---

    _activeMaskForLayer(layer) {
        if (!this.selection || !layer) return null;
        const docMask = typeof this.selectionMask === 'function' ? this.selectionMask() : null;
        if (!docMask || docMask.length !== this.width * this.height) return null;
        const lx0 = Math.round(layer.x || 0);
        const ly0 = Math.round(layer.y || 0);
        if (lx0 === 0 && ly0 === 0 && layer.width === this.width && layer.height === this.height) {
            return docMask;
        }
        const out = new Uint8Array(layer.width * layer.height);
        for (let y = 0; y < layer.height; y++) {
            const dy = ly0 + y;
            if (dy < 0 || dy >= this.height) continue;
            const srcRow = dy * this.width;
            const dstRow = y * layer.width;
            for (let x = 0; x < layer.width; x++) {
                const dx = lx0 + x;
                if (dx >= 0 && dx < this.width) {
                    out[dstRow + x] = docMask[srcRow + dx];
                }
            }
        }
        return out;
    }

    applyPixelate(cellSize = 8) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const size = Math.max(1, Math.round(cellSize));
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Pixelate', (rust, px, _, at) =>
            rust.applyPixelate(px, at.width, at.height, at.steps(size), at.mask(mask))
        )) return true;
        if (size <= 1) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;
        for (let by = 0; by < h; by += size) {
            const y1 = Math.min(h, by + size);
            for (let bx = 0; bx < w; bx += size) {
                const x1 = Math.min(w, bx + size);
                let sr = 0, sg = 0, sb = 0, sa = 0, cnt = 0;
                for (let y = by; y < y1; y++) {
                    for (let x = bx; x < x1; x++) {
                        const i = (y * w + x) * 4;
                        const a = data[i + 3];
                        sr += data[i] * a; sg += data[i + 1] * a; sb += data[i + 2] * a; sa += a; cnt++;
                    }
                }
                const r = sa > 0 ? Math.round(sr / sa) : 0;
                const g = sa > 0 ? Math.round(sg / sa) : 0;
                const b = sa > 0 ? Math.round(sb / sa) : 0;
                const a = cnt > 0 ? Math.round(sa / cnt) : 0;
                for (let y = by; y < y1; y++) {
                    for (let x = bx; x < x1; x++) {
                        if (mask && mask[y * w + x] === 0) continue;
                        const i = (y * w + x) * 4;
                        data[i] = r; data[i + 1] = g; data[i + 2] = b; data[i + 3] = a;
                    }
                }
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Filter: Pixelate');
        this.render();
        return true;
    }

    applyRgbSplit(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const distance = options.distance !== undefined ? options.distance : 8;
        const angle = options.angle !== undefined ? options.angle : 0;
        const radial = !!options.radial;
        const cx = options.cx !== undefined ? options.cx : 0.5;
        const cy = options.cy !== undefined ? options.cy : 0.5;
        const reach = options.reach !== undefined ? options.reach : 1.0;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: RGB Split', (rust, px, _, at) =>
            rust.applyRgbSplit(px, at.width, at.height, at.length(distance), angle, radial, cx, cy, reach, at.mask(mask))
        )) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const src = new Uint8ClampedArray(data);
        const w = layer.width, h = layer.height;
        const rad = angle * Math.PI / 180;
        const dirX = Math.cos(rad) * distance, dirY = Math.sin(rad) * distance;
        const centerX = cx * (w - 1), centerY = cy * (h - 1);
        const maxDist = Math.max(1, Math.hypot(w, h) * 0.5);
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const idx = (y * w + x) * 4;
                if (src[idx + 3] === 0 || (mask && mask[y * w + x] === 0)) continue;
                let ox = dirX, oy = dirY;
                if (radial) {
                    const dx = x - centerX, dy = y - centerY;
                    const d = Math.hypot(dx, dy);
                    if (d > 1e-4) {
                        const mag = distance * Math.pow(Math.min(1.5, d / maxDist), reach);
                        ox = (dx / d) * mag; oy = (dy / d) * mag;
                    } else { ox = 0; oy = 0; }
                }
                const rx = Math.max(0, Math.min(w - 1, Math.round(x + ox)));
                const ry = Math.max(0, Math.min(h - 1, Math.round(y + oy)));
                const bx = Math.max(0, Math.min(w - 1, Math.round(x - ox)));
                const by = Math.max(0, Math.min(h - 1, Math.round(y - oy)));
                data[idx] = src[(ry * w + rx) * 4];
                data[idx + 2] = src[(by * w + bx) * 4 + 2];
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Filter: RGB Split');
        this.render();
        return true;
    }

    applyProgressiveBlur(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const fromRadius = options.fromRadius !== undefined ? options.fromRadius : 0;
        const toRadius = options.toRadius !== undefined ? options.toRadius : 16;
        const startX = options.startX !== undefined ? options.startX : 0.5;
        const startY = options.startY !== undefined ? options.startY : 0.0;
        const endX = options.endX !== undefined ? options.endX : 0.5;
        const endY = options.endY !== undefined ? options.endY : 1.0;
        const radial = !!options.radial;
        const inverted = !!options.inverted;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Progressive Blur', (rust, px, _, at) =>
            rust.applyProgressiveBlur(px, at.width, at.height, at.length(fromRadius, 150), at.length(toRadius, 150), startX, startY, endX, endY, radial, inverted, at.mask(mask))
        )) return true;
        // JS fallback: blend original with Gaussian-blurred copy along gradient
        const w = layer.width, h = layer.height;
        const origData = layer.ctx.getImageData(0, 0, w, h);
        const orig = new Uint8ClampedArray(origData.data);
        const maxR = Math.max(fromRadius, toRadius);
        if (maxR >= 0.5) this.applyGaussianBlur(maxR);
        const blurredData = layer.ctx.getImageData(0, 0, w, h);
        const out = blurredData.data;
        const sx = startX * w, sy = startY * h, ex = endX * w, ey = endY * h;
        const vx = ex - sx, vy = ey - sy;
        const vLenSq = Math.max(1e-4, vx * vx + vy * vy);
        const vLen = Math.sqrt(vLenSq);
        const ascending = toRadius >= fromRadius;
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const i = (y * w + x) * 4;
                if (mask && mask[y * w + x] === 0) {
                    out[i] = orig[i]; out[i + 1] = orig[i + 1]; out[i + 2] = orig[i + 2]; out[i + 3] = orig[i + 3];
                    continue;
                }
                let t = radial
                    ? Math.max(0, Math.min(1, Math.hypot(x - sx, y - sy) / vLen))
                    : Math.max(0, Math.min(1, ((x - sx) * vx + (y - sy) * vy) / vLenSq));
                if (inverted) t = 1 - t;
                const blend = ascending ? t * t * (3 - 2 * t) : 1 - t * t * (3 - 2 * t);
                for (let c = 0; c < 4; c++) out[i + c] = Math.round(orig[i + c] + (out[i + c] - orig[i + c]) * blend);
            }
        }
        layer.ctx.putImageData(blurredData, 0, 0);
        this.recordHistory('Filter: Progressive Blur');
        this.render();
        return true;
    }

    applyTonalContrast(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const amount = options.amount !== undefined ? options.amount : 0.5;
        const radius = options.radius !== undefined ? options.radius : 8;
        const shadows = options.shadows !== undefined ? options.shadows : 1.0;
        const midtones = options.midtones !== undefined ? options.midtones : 1.0;
        const highlights = options.highlights !== undefined ? options.highlights : 1.0;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Tonal Contrast', (rust, px, _, at) =>
            rust.applyTonalContrast(px, at.width, at.height, amount, at.length(radius, 64), shadows, midtones, highlights, at.mask(mask))
        )) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;
        const src = new Uint8ClampedArray(data);
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const i = (y * w + x) * 4;
                if (src[i + 3] === 0 || (mask && mask[y * w + x] === 0)) continue;
                let sr = 0, sg = 0, sb = 0, cnt = 0;
                for (let dy = -1; dy <= 1; dy++) {
                    const ny = Math.max(0, Math.min(h - 1, y + dy));
                    for (let dx = -1; dx <= 1; dx++) {
                        const nx = Math.max(0, Math.min(w - 1, x + dx));
                        const ni = (ny * w + nx) * 4;
                        sr += src[ni]; sg += src[ni + 1]; sb += src[ni + 2]; cnt++;
                    }
                }
                const r = src[i] / 255, g = src[i + 1] / 255, b = src[i + 2] / 255;
                const lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                const ws = (1 - lum) * (1 - lum), wh = lum * lum, wm = Math.max(0, 1 - ws - wh);
                const gain = amount * (ws * shadows + wm * midtones + wh * highlights);
                data[i] = Math.max(0, Math.min(255, Math.round(src[i] + (src[i] - sr / cnt) * gain)));
                data[i + 1] = Math.max(0, Math.min(255, Math.round(src[i + 1] + (src[i + 1] - sg / cnt) * gain)));
                data[i + 2] = Math.max(0, Math.min(255, Math.round(src[i + 2] + (src[i + 2] - sb / cnt) * gain)));
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Filter: Tonal Contrast');
        this.render();
        return true;
    }

    applyReduceNoise(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const strength = options.strength !== undefined ? options.strength : 0.5;
        const details = options.details !== undefined ? options.details : 0.3;
        const color = options.color !== undefined ? options.color : 0.5;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Reduce Noise', (rust, px, _, at) =>
            rust.applyReduceNoise(px, at.width, at.height, strength, details, color, at.mask(mask))
        )) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;
        const src = new Uint8ClampedArray(data);
        const sigmaR = (12 + strength * 55) * (1 - details * 0.6);
        const inv2R = 1 / Math.max(1, 2 * sigmaR * sigmaR);
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const i = (y * w + x) * 4;
                if (src[i + 3] === 0 || (mask && mask[y * w + x] === 0)) continue;
                let sr = 0, sg = 0, sb = 0, sw = 0;
                const cr = src[i], cg = src[i + 1], cb = src[i + 2];
                for (let dy = -1; dy <= 1; dy++) {
                    const ny = Math.max(0, Math.min(h - 1, y + dy));
                    for (let dx = -1; dx <= 1; dx++) {
                        const nx = Math.max(0, Math.min(w - 1, x + dx));
                        const ni = (ny * w + nx) * 4;
                        const dr = src[ni] - cr, dg = src[ni + 1] - cg, db = src[ni + 2] - cb;
                        const wgt = Math.exp(-(dr * dr + dg * dg + db * db) * inv2R);
                        sr += src[ni] * wgt; sg += src[ni + 1] * wgt; sb += src[ni + 2] * wgt; sw += wgt;
                    }
                }
                if (sw > 0) {
                    data[i] = Math.round(cr + (sr / sw - cr) * strength);
                    data[i + 1] = Math.round(cg + (sg / sw - cg) * strength);
                    data[i + 2] = Math.round(cb + (sb / sw - cb) * strength);
                }
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Filter: Reduce Noise');
        this.render();
        return true;
    }

    applyRetroPrint(options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const dotSize = options.dotSize !== undefined ? options.dotSize : 6;
        const inkWear = options.inkWear !== undefined ? options.inkWear : 0.2;
        const grain = options.grain !== undefined ? options.grain : 0.15;
        const glow = options.glow !== undefined ? options.glow : 0.1;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Retro Print', (rust, px, _, at) =>
            rust.applyRetroPrint(px, at.width, at.height, at.length(dotSize, 32), inkWear, grain, glow, at.mask(mask))
        )) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;
        const period = Math.max(2, dotSize);
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const i = (y * w + x) * 4;
                if (data[i + 3] === 0 || (mask && mask[y * w + x] === 0)) continue;
                const r = data[i] / 255, g = data[i + 1] / 255, b = data[i + 2] / 255;
                const k = 1 - Math.max(r, g, b);
                const du = (x / period) - Math.floor(x / period) - 0.5;
                const dv = (y / period) - Math.floor(y / period) - 0.5;
                const dot = Math.hypot(du, dv) * Math.SQRT2 < Math.sqrt(k) ? 1 : 0;
                const shade = 1 - dot * (0.85 - inkWear * 0.25);
                data[i] = Math.max(0, Math.min(255, Math.round(r * 250 * shade)));
                data[i + 1] = Math.max(0, Math.min(255, Math.round(g * 246 * shade)));
                data[i + 2] = Math.max(0, Math.min(255, Math.round(b * 238 * shade)));
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Filter: Retro Print');
        this.render();
        return true;
    }

    applyFillOpacity(opacity = 1.0) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const factor = Math.max(0, Math.min(1, opacity));
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Fill Opacity', (rust, px, _, at) =>
            rust.applyFillOpacity(px, factor, at.mask(mask))
        )) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width;
        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] === 0) continue;
            if (mask && mask[i >> 2] === 0) continue;
            data[i + 3] = Math.round(data[i + 3] * factor);
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Fill Opacity');
        this.render();
        return true;
    }

    // --- Stage 2: Lens Effects, Volumetric Light, Pen/Pencil/Smudge, Liquify, Mesh Warp, Animated GIF ---

    applyLensEffects(settings = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Lens Effects', (rust, px, _, at) =>
            rust.applyLensEffects(px, at.width, at.height, {
                ...settings,
                flareLength: at.length(settings.flareLength ?? 48, 200),
                starburstLength: at.length(settings.starburstLength ?? 28, 120),
                mistRadius: at.length(settings.mistRadius ?? 12, 64),
                bokehRadius: at.length(settings.bokehRadius ?? 0, 24)
            }, at.mask(mask))
        )) return true;
        // JS fallback for Electron/Node: apply mist/flare highlight boost
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const boost = (settings.mist || 0) * 0.4 + (settings.anamorphicFlare || 0) * 0.35 + (settings.starburst || 0) * 0.3;
        const thresh = (settings.threshold !== undefined ? settings.threshold : 0.72) * 255;
        if (boost > 0.01) {
            for (let i = 0; i < data.length; i += 4) {
                if (data[i + 3] === 0 || (mask && mask[i >> 2] === 0)) continue;
                const lum = 0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2];
                if (lum > thresh) {
                    const add = (lum - thresh) * boost;
                    data[i] = Math.min(255, Math.round(data[i] + add));
                    data[i + 1] = Math.min(255, Math.round(data[i + 1] + add));
                    data[i + 2] = Math.min(255, Math.round(data[i + 2] + add));
                }
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Filter: Lens Effects');
        this.render();
        return true;
    }

    applyVolumetricLight(settings = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Filter: Volumetric Light', (rust, px, _, at) =>
            rust.applyVolumetricLight(px, at.width, at.height, settings, at.mask(mask))
        )) return true;
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const src = new Uint8ClampedArray(data);
        const w = layer.width, h = layer.height;
        const lx = (settings.lightX !== undefined ? settings.lightX : 0.5) * (w - 1);
        const ly = (settings.lightY !== undefined ? settings.lightY : 0.2) * (h - 1);
        const samples = Math.max(8, Math.min(32, settings.samples || 16));
        const density = settings.density !== undefined ? settings.density : 0.85;
        const decay = settings.decay !== undefined ? settings.decay : 0.95;
        const exposure = settings.exposure !== undefined ? settings.exposure : 0.75;
        const thresh = (settings.threshold !== undefined ? settings.threshold : 0.55) * 255;
        for (let y = 0; y < h; y++) {
            for (let x = 0; x < w; x++) {
                const i = (y * w + x) * 4;
                if (src[i + 3] === 0 || (mask && mask[y * w + x] === 0)) continue;
                let sx = x, sy = y, illum = 1.0, ar = 0, ag = 0, ab = 0;
                const dx = (x - lx) * density / samples, dy = (y - ly) * density / samples;
                for (let s = 0; s < samples; s++) {
                    sx -= dx; sy -= dy;
                    const ix = Math.max(0, Math.min(w - 1, Math.round(sx)));
                    const iy = Math.max(0, Math.min(h - 1, Math.round(sy)));
                    const si = (iy * w + ix) * 4;
                    const lum = 0.2126 * src[si] + 0.7152 * src[si + 1] + 0.0722 * src[si + 2];
                    if (lum > thresh) {
                        const f = ((lum - thresh) / Math.max(1, 255 - thresh)) * illum;
                        ar += src[si] * f; ag += src[si + 1] * f; ab += src[si + 2] * f;
                    }
                    illum *= decay;
                }
                const sc = exposure / (samples * 0.35);
                data[i] = Math.min(255, Math.round(src[i] + ar * sc));
                data[i + 1] = Math.min(255, Math.round(src[i + 1] + ag * sc));
                data[i + 2] = Math.min(255, Math.round(src[i + 2] + ab * sc));
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Filter: Volumetric Light');
        this.render();
        return true;
    }

    _hexToRgba(hex, alpha = 255) {
        const clean = (hex || '#000000').replace('#', '');
        const n = parseInt(clean.length === 3 ? clean.split('').map(c => c + c).join('') : clean, 16) || 0;
        return [(n >> 16) & 255, (n >> 8) & 255, n & 255, alpha];
    }

    applyPenStroke(points, options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || !points || points.length === 0) return false;
        const color = options.color || this._hexToRgba(this.foregroundColor, 255);
        const radius = options.radius !== undefined ? options.radius : Math.max(1, (this.brushSize || 8) * 0.5);
        const taperStart = options.taperStart !== undefined ? options.taperStart : 0.2;
        const taperEnd = options.taperEnd !== undefined ? options.taperEnd : 0.2;
        const hardness = options.hardness !== undefined ? options.hardness : 0.85;
        const mask = this._activeMaskForLayer(layer);
        const pendingStroke = {
            kind: 'pen',
            originX: layer.x || 0,
            originY: layer.y || 0,
            color: [color[0], color[1], color[2]],
            radius,
            hardness,
            opacity: color[3] / 255,
            taperStart,
            taperEnd,
            isEraser: false,
            points: points.map(p => [p.x, p.y, p.pressure ?? 1.0])
        };
        if (this._rustBackend()) {
            this._pendingNativeBrushStrokes = this._pendingNativeBrushStrokes || [];
            this._pendingNativeBrushStrokes.push(pendingStroke);
        }
        if (this._applyRustPixelOp(layer, 'Pen Stroke', (rust, px, _, at) =>
            rust.applyPenStroke(px, at.width, at.height, at.points(points), color, at.length(radius, 200), taperStart, taperEnd, hardness, at.mask(mask)),
            {
                onApplied: () => {
                    pendingStroke._committed = true;
                    const snap = this.history[this.historyIndex];
                    pendingStroke._targetRevision = snap ? snap.revision : undefined;
                    if (!(this.nativeRaster && typeof this.nativeRaster.canPresent === 'function' && this.nativeRaster.canPresent(this))) {
                        this._removePendingBrushStroke(pendingStroke);
                    }
                },
                onCancelled: () => this._removePendingBrushStroke(pendingStroke)
            }
        )) return true;
        this._removePendingBrushStroke(pendingStroke);
        layer.ctx.save();
        layer.ctx.strokeStyle = `rgba(${color[0]},${color[1]},${color[2]},${color[3] / 255})`;
        layer.ctx.lineCap = 'round';
        layer.ctx.lineJoin = 'round';
        layer.ctx.lineWidth = radius * 2;
        layer.ctx.beginPath();
        layer.ctx.moveTo(points[0].x, points[0].y);
        for (let i = 1; i < points.length; i++) layer.ctx.lineTo(points[i].x, points[i].y);
        layer.ctx.stroke();
        layer.ctx.restore();
        this.recordHistory('Pen Stroke');
        this.render();
        return true;
    }

    applyPencilStroke(points, options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || !points || points.length === 0) return false;
        const color = options.color || this._hexToRgba(this.foregroundColor, 255);
        const radius = options.radius !== undefined ? options.radius : Math.max(1, (this.brushSize || 6) * 0.4);
        const grain = options.grain !== undefined ? options.grain : 0.65;
        const opacity = options.opacity !== undefined ? options.opacity : 0.85;
        const mask = this._activeMaskForLayer(layer);
        const pendingStroke = {
            kind: 'pencil',
            originX: layer.x || 0,
            originY: layer.y || 0,
            color: [color[0], color[1], color[2]],
            radius,
            hardness: 0.9,
            opacity,
            isEraser: false,
            points: points.map(p => [p.x, p.y, p.pressure ?? 1.0])
        };
        if (this._rustBackend()) {
            this._pendingNativeBrushStrokes = this._pendingNativeBrushStrokes || [];
            this._pendingNativeBrushStrokes.push(pendingStroke);
        }
        if (this._applyRustPixelOp(layer, 'Pencil Stroke', (rust, px, _, at) =>
            rust.applyPencilStroke(px, at.width, at.height, at.points(points), color, at.length(radius, 120), grain, opacity, at.mask(mask)),
            {
                onApplied: () => {
                    pendingStroke._committed = true;
                    const snap = this.history[this.historyIndex];
                    pendingStroke._targetRevision = snap ? snap.revision : undefined;
                    if (!(this.nativeRaster && typeof this.nativeRaster.canPresent === 'function' && this.nativeRaster.canPresent(this))) {
                        this._removePendingBrushStroke(pendingStroke);
                    }
                },
                onCancelled: () => this._removePendingBrushStroke(pendingStroke)
            }
        )) return true;
        this._removePendingBrushStroke(pendingStroke);
        layer.ctx.save();
        layer.ctx.strokeStyle = `rgba(${color[0]},${color[1]},${color[2]},${(color[3] / 255) * opacity})`;
        layer.ctx.lineCap = 'round';
        layer.ctx.lineWidth = radius * 2;
        layer.ctx.beginPath();
        layer.ctx.moveTo(points[0].x, points[0].y);
        for (let i = 1; i < points.length; i++) layer.ctx.lineTo(points[i].x, points[i].y);
        layer.ctx.stroke();
        layer.ctx.restore();
        this.recordHistory('Pencil Stroke');
        this.render();
        return true;
    }

    applySmudgeStroke(points, options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || !points || points.length < 2) return false;
        const radius = options.radius !== undefined ? options.radius : Math.max(2, (this.brushSize || 20) * 0.5);
        const strength = options.strength !== undefined ? options.strength : 0.6;
        const mask = this._activeMaskForLayer(layer);
        const pendingStroke = {
            kind: 'smudge',
            originX: layer.x || 0,
            originY: layer.y || 0,
            color: [160, 180, 210],
            radius,
            hardness: 0.15,
            opacity: 0.22,
            isEraser: false,
            points: points.map(p => [p.x, p.y, p.pressure ?? 1.0])
        };
        if (this._rustBackend()) {
            this._pendingNativeBrushStrokes = this._pendingNativeBrushStrokes || [];
            this._pendingNativeBrushStrokes.push(pendingStroke);
        }
        if (this._applyRustPixelOp(layer, 'Smudge', (rust, px, _, at) =>
            rust.applySmudgeStroke(px, at.width, at.height, at.points(points), at.length(radius, 150), strength, at.mask(mask)),
            {
                onApplied: () => {
                    pendingStroke._committed = true;
                    const snap = this.history[this.historyIndex];
                    pendingStroke._targetRevision = snap ? snap.revision : undefined;
                    if (!(this.nativeRaster && typeof this.nativeRaster.canPresent === 'function' && this.nativeRaster.canPresent(this))) {
                        this._removePendingBrushStroke(pendingStroke);
                    }
                },
                onCancelled: () => this._removePendingBrushStroke(pendingStroke)
            }
        )) return true;
        this._removePendingBrushStroke(pendingStroke);
        // JS pixel smudge fallback for Electron/Node
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const w = layer.width, h = layer.height;
        const rI = Math.ceil(Math.max(1, radius));
        const diam = rI * 2 + 1;
        const str = Math.max(0.05, Math.min(0.98, strength));
        const carry = new Float32Array(diam * diam * 4);
        const p0Start = points[0];
        for (let dy = -rI; dy <= rI; dy++) {
            for (let dx = -rI; dx <= rI; dx++) {
                const sx = Math.max(0, Math.min(w - 1, Math.round(p0Start.x) + dx));
                const sy = Math.max(0, Math.min(h - 1, Math.round(p0Start.y) + dy));
                const si = (sy * w + sx) * 4, ci = ((dy + rI) * diam + (dx + rI)) * 4;
                carry[ci] = data[si]; carry[ci + 1] = data[si + 1]; carry[ci + 2] = data[si + 2]; carry[ci + 3] = data[si + 3];
            }
        }
        for (let i = 1; i < points.length; i++) {
            const p0 = points[i - 1], p1 = points[i];
            const seg = Math.hypot(p1.x - p0.x, p1.y - p0.y);
            const steps = Math.max(1, Math.ceil(seg / Math.max(1, radius * 0.35)));
            for (let s = 1; s <= steps; s++) {
                const t = s / steps;
                const cx = Math.round(p0.x + (p1.x - p0.x) * t);
                const cy = Math.round(p0.y + (p1.y - p0.y) * t);
                for (let dy = -rI; dy <= rI; dy++) {
                    const py = cy + dy;
                    if (py < 0 || py >= h) continue;
                    for (let dx = -rI; dx <= rI; dx++) {
                        const px = cx + dx;
                        if (px < 0 || px >= w) continue;
                        if (mask && mask[py * w + px] === 0) continue;
                        const dist = Math.hypot(dx, dy);
                        if (dist > radius) continue;
                        const f = Math.pow(1 - dist / radius, 2) * str;
                        const pi = (py * w + px) * 4, ci = ((dy + rI) * diam + (dx + rI)) * 4;
                        for (let c = 0; c < 4; c++) {
                            const dv = data[pi + c], cv = carry[ci + c];
                            data[pi + c] = Math.round(dv + (cv - dv) * f);
                            carry[ci + c] = cv * str + dv * (1 - str);
                        }
                    }
                }
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Smudge');
        this.render();
        return true;
    }

    applyLiquifyDab(cx, cy, dx, dy, options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx) return false;
        const radius = options.radius !== undefined ? options.radius : 40;
        const strength = options.strength !== undefined ? options.strength : 0.5;
        const mode = options.mode || 'push';
        const mask = this._activeMaskForLayer(layer);
        const session = this.interactiveSession?.kind === 'liquify' ? this.interactiveSession : null;
        const rust = this._rustBackend();
        if (rust) {
            // Dabs of a session, or of a drag (`options.stroke`, ended by endLiquifyStroke), add up
            const newStroke = () => this._newStroke(layer, { even: true });
            const stroke = session ? session.stroke ??= newStroke()
                : options.stroke ? this._liquifyStroke ??= newStroke() : newStroke();
            this._liquifyDab(rust, stroke, { cx, cy, dx, dy, radius, strength, mode, mask });
            if (!session && !options.stroke) this._endStroke(stroke, 'Liquify');
            return true;
        }
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const src = new Uint8ClampedArray(data);
        const w = layer.width, h = layer.height;
        const r = Math.max(2, radius), r2 = r * r;
        const x0 = Math.max(0, Math.floor(cx - r)), y0 = Math.max(0, Math.floor(cy - r));
        const x1 = Math.min(w - 1, Math.ceil(cx + r)), y1 = Math.min(h - 1, Math.ceil(cy + r));
        for (let y = y0; y <= y1; y++) {
            const ry = y - cy;
            for (let x = x0; x <= x1; x++) {
                const rx = x - cx, d2 = rx * rx + ry * ry;
                if (d2 >= r2 || (mask && mask[y * w + x] === 0)) continue;
                const falloff = Math.pow(1 - d2 / r2, 2) * strength;
                let sx = x, sy = y;
                if (mode === 'push') { sx = x - dx * falloff; sy = y - dy * falloff; }
                else if (mode === 'bloat') { sx = cx + rx * (1 - 0.55 * falloff); sy = cy + ry * (1 - 0.55 * falloff); }
                else if (mode === 'pinch') { sx = cx + rx * (1 + 0.75 * falloff); sy = cy + ry * (1 + 0.75 * falloff); }
                else {
                    const th = (mode === 'twirl-ccw' ? -1 : 1) * falloff * 1.25;
                    sx = cx + rx * Math.cos(th) - ry * Math.sin(th);
                    sy = cy + rx * Math.sin(th) + ry * Math.cos(th);
                }
                const ix = Math.max(0, Math.min(w - 1, Math.round(sx)));
                const iy = Math.max(0, Math.min(h - 1, Math.round(sy)));
                const di = (y * w + x) * 4, si = (iy * w + ix) * 4;
                data[di] = src[si]; data[di + 1] = src[si + 1]; data[di + 2] = src[si + 2]; data[di + 3] = src[si + 3];
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        if (!session) this.recordHistory('Liquify');
        this.render();
        return true;
    }

    _liquifyDab(rust, stroke, { cx, cy, dx, dy, radius, strength, mode, mask }) {
        const { layer } = stroke;
        this._inOrder(layer, 'Liquify', async () => {
            const patches = this._strokePatches(stroke);
            if (!patches) return;
            const at = pixelGrid(layer, patches.isOriginal ? patches : null);
            const x = cx * patches.sx, y = cy * patches.sy, r = at.length(Math.max(2, radius), 400);
            const mx = dx * patches.sx, my = dy * patches.sy;
            // Pixels come from under the brush and, when pushing, from as far behind it as it moved
            const padX = r + Math.abs(mx) + 2, padY = r + Math.abs(my) + 2;
            const area = patches.clip(x - padX, y - padY, x + padX, y + padY);
            if (!area) return;
            const image = patches.read(area);
            let selected = mask;
            if (mask && patches.isOriginal) selected = at.mask(mask, area);
            else if (mask) {
                selected = new Uint8Array(area.width * area.height);
                for (let row = 0; row < area.height; row++) {
                    const start = (area.y + row) * layer.width + area.x;
                    selected.set(mask.subarray(start, start + area.width), row * area.width);
                }
            }
            const out = await rust.applyLiquifyDab(image.data, area.width, area.height, x - area.x, y - area.y, mx, my, r, strength, mode, selected);
            if (out?.length !== image.data.length) throw new Error('Invalid Liquify output');
            return () => {
                if (this._strokePatches(stroke) !== patches) return;
                image.data.set(out);
                patches.write(area, image);
                stroke.changed = true;
                this.render();
            };
        });
    }

    endLiquifyStroke() {
        const stroke = this._liquifyStroke;
        this._liquifyStroke = null;
        if (stroke) this._endStroke(stroke, 'Liquify');
    }

    applyMeshWarp(grid) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || !grid || !Array.isArray(grid.points)) return false;
        const mask = this._activeMaskForLayer(layer);
        if (this._applyRustPixelOp(layer, 'Mesh Warp', (rust, px, _, at) =>
            rust.applyMeshWarp(px, at.width, at.height, grid, at.mask(mask))
        )) return true;
        // JS bilinear fallback for Electron/Node
        const imgData = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const data = imgData.data;
        const src = new Uint8ClampedArray(data);
        const w = layer.width, h = layer.height;
        const cols = grid.cols, rows = grid.rows, pts = grid.points;
        const evalDisp = (u, v) => {
            const fu = Math.max(0, Math.min(1, u)) * (cols - 1);
            const fv = Math.max(0, Math.min(1, v)) * (rows - 1);
            const c0 = Math.min(cols - 2, Math.floor(fu)), r0 = Math.min(rows - 2, Math.floor(fv));
            const tu = fu - c0, tv = fv - r0;
            const p00 = pts[r0 * cols + c0], p10 = pts[r0 * cols + c0 + 1];
            const p01 = pts[(r0 + 1) * cols + c0], p11 = pts[(r0 + 1) * cols + c0 + 1];
            const tx = (p00[0] + (p10[0] - p00[0]) * tu) * (1 - tv) + (p01[0] + (p11[0] - p01[0]) * tu) * tv;
            const ty = (p00[1] + (p10[1] - p00[1]) * tu) * (1 - tv) + (p01[1] + (p11[1] - p01[1]) * tu) * tv;
            return [tx - u, ty - v];
        };
        for (let y = 0; y < h; y++) {
            const v = y / Math.max(1, h - 1);
            for (let x = 0; x < w; x++) {
                if (mask && mask[y * w + x] === 0) continue;
                const u = x / Math.max(1, w - 1);
                let su = u, sv = v;
                for (let it = 0; it < 3; it++) { const d = evalDisp(su, sv); su = u - d[0]; sv = v - d[1]; }
                const sx = Math.round(su * (w - 1)), sy = Math.round(sv * (h - 1));
                const di = (y * w + x) * 4;
                if (sx < 0 || sy < 0 || sx >= w || sy >= h) {
                    data[di] = data[di + 1] = data[di + 2] = data[di + 3] = 0;
                } else {
                    const si = (sy * w + sx) * 4;
                    data[di] = src[si]; data[di + 1] = src[si + 1]; data[di + 2] = src[si + 2]; data[di + 3] = src[si + 3];
                }
            }
        }
        layer.ctx.putImageData(imgData, 0, 0);
        this.recordHistory('Mesh Warp');
        this.render();
        return true;
    }

    // --- Animated GIF Layer (.comp v17) frame management ---

    initGifLayer(layer, frames = null, loopCount = 0) {
        if (!layer || !layer.ctx) return null;
        if (!frames || frames.length === 0) {
            const img = layer.ctx.getImageData(0, 0, layer.width, layer.height);
            frames = [{ delayMs: 100, rgba: new Uint8ClampedArray(img.data) }];
        }
        layer.gif = {
            loopCount: loopCount || 0,
            activeFrame: -1,
            frames: frames.map(f => ({
                delayMs: Math.max(10, parseInt(f.delayMs, 10) || 100),
                rgba: new Uint8ClampedArray(f.rgba)
            }))
        };
        this.selectGifFrame(layer, 0);
        return layer.gif;
    }

    _syncNativeFrameForLayer(layer) {
        if (!layer || !layer.canvas || !this.nativeRaster) return;
        const snap = this.history && this.history[this.historyIndex];
        if (!snap || !Array.isArray(snap.layers)) return;
        const entry = snap.layers.find(l => l.id === layer.id);
        if (!entry) return;
        entry.tiles = snapshotTiles(layer.canvas, null);
        // Undo must bring this frame back as this frame, not as the one shown before it
        entry.gif = cloneGif(layer.gif);
        entry.pixelSource = layer.pixelSource;
        this.nativeRaster.commit(this, snap);
    }

    selectGifFrame(layer, index) {
        if (!layer || !layer.gif || !layer.ctx) return false;
        const frames = layer.gif.frames;
        if (!frames || frames.length === 0) return false;
        // Save current canvas edits back to previous active frame
        const prev = layer.gif.activeFrame;
        if (prev >= 0 && prev < frames.length) LayerSource.keepFrame(layer);
        const idx = Math.max(0, Math.min(frames.length - 1, index));
        layer.gif.activeFrame = idx;
        layer.pixelSource = LayerSource.putFrame(layer.canvas, frames[idx]);
        this._syncNativeFrameForLayer(layer);
        this.render();
        return true;
    }

    reorderGifFrame(layer, fromIndex, toIndex) {
        if (!layer || !layer.gif) return false;
        const frames = layer.gif.frames;
        if (fromIndex < 0 || fromIndex >= frames.length || toIndex < 0 || toIndex >= frames.length) return false;
        const current = frames[layer.gif.activeFrame];
        const [moved] = frames.splice(fromIndex, 1);
        frames.splice(toIndex, 0, moved);
        layer.gif.activeFrame = frames.indexOf(current);
        this.recordHistory('Reorder GIF Frame');
        return true;
    }

    setGifFrameDelay(layer, index, delayMs) {
        if (!layer || !layer.gif || !layer.gif.frames[index]) return false;
        layer.gif.frames[index].delayMs = Math.max(10, Math.min(10000, parseInt(delayMs, 10) || 100));
        return true;
    }

    duplicateGifFrame(layer, index) {
        if (!layer || !layer.gif || !layer.gif.frames[index]) return false;
        this.selectGifFrame(layer, index);
        const src = layer.gif.frames[index];
        layer.gif.frames.splice(index + 1, 0, {
            ...src
        });
        this.selectGifFrame(layer, index + 1);
        this.recordHistory('Duplicate GIF Frame');
        return true;
    }

    deleteGifFrame(layer, index) {
        if (!layer || !layer.gif || layer.gif.frames.length <= 1) return false;
        layer.gif.frames.splice(index, 1);
        const nextIdx = Math.min(index, layer.gif.frames.length - 1);
        layer.gif.activeFrame = -1;
        this.selectGifFrame(layer, nextIdx);
        this.recordHistory('Delete GIF Frame');
        return true;
    }

    // --- Movie Layers (.comp v23): playback/scrubbing + Crop/Resize/Trim preservation ---

    _applyMovieCropMeta(layer, cropX, cropY, cropW, cropH) {
        const m = layer && layer.movie;
        if (!m) return;
        const base = m.cropRect || { x: 0, y: 0, width: m.width || layer.width, height: m.height || layer.height };
        const curW = Math.max(1, m.targetWidth || base.width);
        const curH = Math.max(1, m.targetHeight || base.height);
        const scaleX = base.width / curW;
        const scaleY = base.height / curH;
        const nx = Math.max(0, Math.min((m.width || base.width) - 1, base.x + Math.round(cropX * scaleX)));
        const ny = Math.max(0, Math.min((m.height || base.height) - 1, base.y + Math.round(cropY * scaleY)));
        const nw = Math.max(1, Math.min((m.width || base.width) - nx, Math.round(cropW * scaleX)));
        const nh = Math.max(1, Math.min((m.height || base.height) - ny, Math.round(cropH * scaleY)));
        m.cropRect = { x: nx, y: ny, width: nw, height: nh };
        if (m.targetWidth) m.targetWidth = Math.max(1, cropW);
        if (m.targetHeight) m.targetHeight = Math.max(1, cropH);
    }

    addMovieLayer(meta, frameRgba = null, name = null) {
        const w = Math.max(1, meta.width || this.width);
        const h = Math.max(1, meta.height || this.height);
        const layer = this.addLayer(name || (meta.sourcePath ? meta.sourcePath.split(/[\\/]/).pop() : 'Movie Layer'));
        layer.movie = {
            sourcePath: meta.sourcePath || '',
            width: w,
            height: h,
            durationSec: Math.max(0, Number(meta.durationSec) || 0),
            fps: Math.max(1, Number(meta.fps) || 30),
            currentTimeSec: Math.max(0, Number(meta.currentTimeSec) || 0),
            trimStartSec: Math.max(0, Number(meta.trimStartSec) || 0),
            trimEndSec: meta.trimEndSec !== undefined && meta.trimEndSec !== null ? Number(meta.trimEndSec) : null,
            cropRect: meta.cropRect || null,
            targetWidth: meta.targetWidth || null,
            targetHeight: meta.targetHeight || null,
            muted: !!meta.muted,
            looped: meta.looped !== false
        };
        if (frameRgba && layer.ctx && frameRgba.length === layer.width * layer.height * 4) {
            const img = layer.ctx.createImageData(layer.width, layer.height);
            img.data.set(frameRgba);
            layer.ctx.putImageData(img, 0, 0);
        }
        this.recordHistory('Import Movie Layer');
        this.render();
        this.notifyUI();
        return layer;
    }

    setMovieTrimRange(layer, startSec, endSec = null) {
        if (!layer || !layer.movie) return false;
        const dur = Math.max(0, layer.movie.durationSec || 0);
        const s = Math.max(0, Math.min(dur, Number(startSec) || 0));
        const e = endSec !== null && endSec !== undefined ? Math.max(s, Math.min(dur, Number(endSec))) : null;
        layer.movie.trimStartSec = s;
        layer.movie.trimEndSec = e;
        if (layer.movie.currentTimeSec < s) layer.movie.currentTimeSec = s;
        if (e !== null && layer.movie.currentTimeSec > e) layer.movie.currentTimeSec = e;
        return true;
    }

    async scrubMovieLayer(layer, timeSec) {
        if (!layer || !layer.movie || !layer.ctx) return false;
        const m = layer.movie;
        const minT = m.trimStartSec || 0;
        const maxT = m.trimEndSec !== null && m.trimEndSec !== undefined ? m.trimEndSec : (m.durationSec || 0);
        const clamped = Math.max(minT, Math.min(maxT, Number(timeSec) || 0));
        m.currentTimeSec = clamped;
        const rust = this._rustBackend();
        if (rust && rust.extractMovieFrame && m.sourcePath) {
            const res = await rust.extractMovieFrame(m.sourcePath, clamped, layer.width, layer.height);
            if (res && res.success && res.rgba && res.rgba.length === layer.width * layer.height * 4) {
                const img = layer.ctx.createImageData(layer.width, layer.height);
                img.data.set(res.rgba);
                layer.ctx.putImageData(img, 0, 0);
                this._syncNativeFrameForLayer(layer);
                this.render();
                return true;
            }
        }
        this.render();
        return true;
    }

    // --- Non-Destructive Filter Layers (.comp v16–v25) ---

    addFilterLayer(kind, params = {}, name = null) {
        const labels = {
            'pixelate': 'Pixelate Filter',
            'rgb-split': 'RGB Split Filter',
            'progressive-blur': 'Progressive Blur Filter',
            'tonal-contrast': 'Tonal Contrast Filter',
            'reduce-noise': 'Reduce Noise Filter',
            'retro-print': 'Retro Print Filter',
            'lens-effects': 'Lens Effects Filter',
            'volumetric-light': 'Volumetric Light Filter'
        };
        const layer = this.addLayer(name || labels[kind] || `Filter: ${kind}`);
        layer.isFilterLayer = true;
        layer.filterLayerSettings = {
            kind,
            params: JSON.parse(JSON.stringify(params || {}))
        };
        this.recordHistory(`Add ${layer.name}`);
        this.render();
        this.notifyUI();
        return layer;
    }

    updateFilterLayer(layerId, params) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer || !layer.isFilterLayer || !layer.filterLayerSettings) return false;
        layer.filterLayerSettings.params = Object.assign({}, layer.filterLayerSettings.params, params || {});
        this.recordHistory(`Edit ${layer.name}`);
        this.render();
        this.notifyUI();
        return true;
    }

    _runFilterOnCanvasSync(tempCanvas, kind, params = {}) {
        const tempCtx = tempCanvas.getContext('2d');
        const w = tempCanvas.width, h = tempCanvas.height;
        const imgData = tempCtx.getImageData(0, 0, w, h);
        const data = imgData.data;
        const src = new Uint8ClampedArray(data);

        if (kind === 'pixelate') {
            const size = Math.max(2, Math.round(params.cellSize || 8));
            for (let by = 0; by < h; by += size) {
                const y1 = Math.min(h, by + size);
                for (let bx = 0; bx < w; bx += size) {
                    const x1 = Math.min(w, bx + size);
                    let sr = 0, sg = 0, sb = 0, sa = 0, cnt = 0;
                    for (let y = by; y < y1; y++) {
                        for (let x = bx; x < x1; x++) {
                            const i = (y * w + x) * 4, a = src[i + 3];
                            sr += src[i] * a; sg += src[i + 1] * a; sb += src[i + 2] * a; sa += a; cnt++;
                        }
                    }
                    const r = sa > 0 ? Math.round(sr / sa) : 0;
                    const g = sa > 0 ? Math.round(sg / sa) : 0;
                    const b = sa > 0 ? Math.round(sb / sa) : 0;
                    const a = cnt > 0 ? Math.round(sa / cnt) : 0;
                    for (let y = by; y < y1; y++) {
                        for (let x = bx; x < x1; x++) {
                            const i = (y * w + x) * 4;
                            data[i] = r; data[i + 1] = g; data[i + 2] = b; data[i + 3] = a;
                        }
                    }
                }
            }
        } else if (kind === 'rgb-split') {
            const distance = params.distance !== undefined ? params.distance : 8;
            const angle = (params.angle || 0) * Math.PI / 180;
            const radial = !!params.radial;
            const dirX = Math.cos(angle) * distance, dirY = Math.sin(angle) * distance;
            const cx = (w - 1) * 0.5, cy = (h - 1) * 0.5, maxD = Math.max(1, Math.hypot(w, h) * 0.5);
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    const i = (y * w + x) * 4;
                    if (src[i + 3] === 0) continue;
                    let ox = dirX, oy = dirY;
                    if (radial) {
                        const dx = x - cx, dy = y - cy, d = Math.hypot(dx, dy);
                        if (d > 1e-4) { const m = distance * (d / maxD); ox = (dx / d) * m; oy = (dy / d) * m; }
                        else { ox = 0; oy = 0; }
                    }
                    const rx = Math.max(0, Math.min(w - 1, Math.round(x + ox)));
                    const ry = Math.max(0, Math.min(h - 1, Math.round(y + oy)));
                    const bx = Math.max(0, Math.min(w - 1, Math.round(x - ox)));
                    const by = Math.max(0, Math.min(h - 1, Math.round(y - oy)));
                    data[i] = src[(ry * w + rx) * 4];
                    data[i + 2] = src[(by * w + bx) * 4 + 2];
                }
            }
        } else if (kind === 'tonal-contrast') {
            const amount = params.amount !== undefined ? params.amount : 0.6;
            const sh = params.shadows !== undefined ? params.shadows : 1.0;
            const mid = params.midtones !== undefined ? params.midtones : 1.0;
            const hi = params.highlights !== undefined ? params.highlights : 1.0;
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    const i = (y * w + x) * 4;
                    if (src[i + 3] === 0) continue;
                    let sr = 0, sg = 0, sb = 0, cnt = 0;
                    for (let dy = -1; dy <= 1; dy++) {
                        const ny = Math.max(0, Math.min(h - 1, y + dy));
                        for (let dx = -1; dx <= 1; dx++) {
                            const nx = Math.max(0, Math.min(w - 1, x + dx));
                            const ni = (ny * w + nx) * 4;
                            sr += src[ni]; sg += src[ni + 1]; sb += src[ni + 2]; cnt++;
                        }
                    }
                    const lum = (0.2126 * src[i] + 0.7152 * src[i + 1] + 0.0722 * src[i + 2]) / 255;
                    const ws = (1 - lum) * (1 - lum), wh = lum * lum, wm = Math.max(0, 1 - ws - wh);
                    const g = amount * (ws * sh + wm * mid + wh * hi);
                    data[i] = Math.max(0, Math.min(255, Math.round(src[i] + (src[i] - sr / cnt) * g)));
                    data[i + 1] = Math.max(0, Math.min(255, Math.round(src[i + 1] + (src[i + 1] - sg / cnt) * g)));
                    data[i + 2] = Math.max(0, Math.min(255, Math.round(src[i + 2] + (src[i + 2] - sb / cnt) * g)));
                }
            }
        } else if (kind === 'reduce-noise') {
            const strength = params.strength !== undefined ? params.strength : 0.5;
            const details = params.details !== undefined ? params.details : 0.3;
            const sigmaR = (12 + strength * 55) * (1 - details * 0.6);
            const inv2R = 1 / Math.max(1, 2 * sigmaR * sigmaR);
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    const i = (y * w + x) * 4;
                    if (src[i + 3] === 0) continue;
                    let sr = 0, sg = 0, sb = 0, sw = 0;
                    const cr = src[i], cg = src[i + 1], cb = src[i + 2];
                    for (let dy = -1; dy <= 1; dy++) {
                        const ny = Math.max(0, Math.min(h - 1, y + dy));
                        for (let dx = -1; dx <= 1; dx++) {
                            const nx = Math.max(0, Math.min(w - 1, x + dx));
                            const ni = (ny * w + nx) * 4;
                            const dr = src[ni] - cr, dg = src[ni + 1] - cg, db = src[ni + 2] - cb;
                            const wgt = Math.exp(-(dr * dr + dg * dg + db * db) * inv2R);
                            sr += src[ni] * wgt; sg += src[ni + 1] * wgt; sb += src[ni + 2] * wgt; sw += wgt;
                        }
                    }
                    if (sw > 0) {
                        data[i] = Math.round(cr + (sr / sw - cr) * strength);
                        data[i + 1] = Math.round(cg + (sg / sw - cg) * strength);
                        data[i + 2] = Math.round(cb + (sb / sw - cb) * strength);
                    }
                }
            }
        } else if (kind === 'retro-print') {
            const period = Math.max(2, params.dotSize || 6);
            const wear = params.inkWear !== undefined ? params.inkWear : 0.2;
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    const i = (y * w + x) * 4;
                    if (src[i + 3] === 0) continue;
                    const r = src[i] / 255, g = src[i + 1] / 255, b = src[i + 2] / 255;
                    const k = 1 - Math.max(r, g, b);
                    const du = (x / period) - Math.floor(x / period) - 0.5;
                    const dv = (y / period) - Math.floor(y / period) - 0.5;
                    const dot = Math.hypot(du, dv) * Math.SQRT2 < Math.sqrt(k) ? 1 : 0;
                    const shade = 1 - dot * (0.85 - wear * 0.25);
                    data[i] = Math.max(0, Math.min(255, Math.round(r * 250 * shade)));
                    data[i + 1] = Math.max(0, Math.min(255, Math.round(g * 246 * shade)));
                    data[i + 2] = Math.max(0, Math.min(255, Math.round(b * 238 * shade)));
                }
            }
        } else if (kind === 'volumetric-light') {
            const lx = (params.lightX !== undefined ? params.lightX : 0.5) * (w - 1);
            const ly = (params.lightY !== undefined ? params.lightY : 0.2) * (h - 1);
            const samples = 14;
            const density = params.density !== undefined ? params.density : 0.85;
            const decay = params.decay !== undefined ? params.decay : 0.94;
            const exposure = params.exposure !== undefined ? params.exposure : 0.75;
            const thresh = (params.threshold !== undefined ? params.threshold : 0.55) * 255;
            for (let y = 0; y < h; y++) {
                for (let x = 0; x < w; x++) {
                    const i = (y * w + x) * 4;
                    if (src[i + 3] === 0) continue;
                    let sx = x, sy = y, illum = 1.0, ar = 0, ag = 0, ab = 0;
                    const dx = (x - lx) * density / samples, dy = (y - ly) * density / samples;
                    for (let s = 0; s < samples; s++) {
                        sx -= dx; sy -= dy;
                        const ix = Math.max(0, Math.min(w - 1, Math.round(sx)));
                        const iy = Math.max(0, Math.min(h - 1, Math.round(sy)));
                        const si = (iy * w + ix) * 4;
                        const lum = 0.2126 * src[si] + 0.7152 * src[si + 1] + 0.0722 * src[si + 2];
                        if (lum > thresh) {
                            const f = ((lum - thresh) / Math.max(1, 255 - thresh)) * illum;
                            ar += src[si] * f; ag += src[si + 1] * f; ab += src[si + 2] * f;
                        }
                        illum *= decay;
                    }
                    const sc = exposure / (samples * 0.35);
                    data[i] = Math.min(255, Math.round(src[i] + ar * sc));
                    data[i + 1] = Math.min(255, Math.round(src[i + 1] + ag * sc));
                    data[i + 2] = Math.min(255, Math.round(src[i + 2] + ab * sc));
                }
            }
        } else if (kind === 'lens-effects') {
            const boost = (params.mist || 0) * 0.4 + (params.anamorphicFlare || 0) * 0.35 + (params.starburst || 0) * 0.3;
            const thresh = (params.threshold !== undefined ? params.threshold : 0.72) * 255;
            for (let i = 0; i < data.length; i += 4) {
                if (src[i + 3] === 0) continue;
                const lum = 0.2126 * src[i] + 0.7152 * src[i + 1] + 0.0722 * src[i + 2];
                if (lum > thresh && boost > 0) {
                    const add = (lum - thresh) * boost;
                    data[i] = Math.min(255, Math.round(src[i] + add));
                    data[i + 1] = Math.min(255, Math.round(src[i + 1] + add));
                    data[i + 2] = Math.min(255, Math.round(src[i + 2] + add));
                }
            }
        } else if (kind === 'progressive-blur') {
            const toR = Math.max(1, Math.round(params.toRadius !== undefined ? params.toRadius : 8));
            const inv = !!params.inverted;
            for (let y = 0; y < h; y++) {
                let t = y / Math.max(1, h - 1);
                if (inv) t = 1 - t;
                const rad = Math.round(t * Math.min(4, toR));
                if (rad <= 0) continue;
                for (let x = 0; x < w; x++) {
                    const i = (y * w + x) * 4;
                    let sr = 0, sg = 0, sb = 0, sa = 0, cnt = 0;
                    for (let dy = -rad; dy <= rad; dy++) {
                        const ny = Math.max(0, Math.min(h - 1, y + dy));
                        for (let dx = -rad; dx <= rad; dx++) {
                            const nx = Math.max(0, Math.min(w - 1, x + dx));
                            const ni = (ny * w + nx) * 4;
                            sr += src[ni]; sg += src[ni + 1]; sb += src[ni + 2]; sa += src[ni + 3]; cnt++;
                        }
                    }
                    data[i] = Math.round(sr / cnt); data[i + 1] = Math.round(sg / cnt);
                    data[i + 2] = Math.round(sb / cnt); data[i + 3] = Math.round(sa / cnt);
                }
            }
        }
        tempCtx.putImageData(imgData, 0, 0);
    }

    _renderFilterLayerOnComposite(layer, effectiveOpacity) {
        const op = Math.max(0, Math.min(1, effectiveOpacity));
        if (op <= 0) return;
        const { kind, params } = layer.filterLayerSettings;
        const w = this.width, h = this.height;
        const origData = this.ctx.getImageData(0, 0, w, h);
        const tempCanvas = this.createCanvas(w, h);
        const tempCtx = tempCanvas.getContext('2d');
        tempCtx.putImageData(origData, 0, 0);
        this._runFilterOnCanvasSync(tempCanvas, kind, params || {});

        const filtData = tempCtx.getImageData(0, 0, w, h).data;
        const outData = this.ctx.getImageData(0, 0, w, h);
        const out = outData.data;
        let maskData = null;
        if (layer.hasMask && layer.maskEnabled && layer.maskCanvas) {
            const maskCtx = this.createCanvas(w, h).getContext('2d');
            this.drawMask(maskCtx, layer);
            maskData = maskCtx.getImageData(0, 0, w, h).data;
        }
        for (let i = 0; i < out.length; i += 4) {
            const m = maskData ? (maskData[i] / 255) : 1.0;
            const alpha = op * m;
            if (alpha <= 0) continue;
            out[i] = Math.round(out[i] + (filtData[i] - out[i]) * alpha);
            out[i + 1] = Math.round(out[i + 1] + (filtData[i + 1] - out[i + 1]) * alpha);
            out[i + 2] = Math.round(out[i + 2] + (filtData[i + 2] - out[i + 2]) * alpha);
            out[i + 3] = Math.round(out[i + 3] + (filtData[i + 3] - out[i + 3]) * alpha);
        }
        this.ctx.putImageData(outData, 0, 0);
    }

    // --- Interactive Main-Canvas Live Preview & Handles (Volumetric Light, Liquify, Mesh Warp) ---

    startInteractiveSession(kind, options = {}) {
        if (this.interactiveSession) {
            this.cancelInteractiveSession();
        }
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || layer.isGroup) return false;
        const backup = new Uint8ClampedArray(layer.ctx.getImageData(0, 0, layer.width, layer.height).data);
        const session = {
            kind,
            layerId: layer.id,
            backupPixels: backup,
            backupSource: LayerSource.valid(layer.canvas, layer.pixelSource),
            dragging: false,
            activePin: -1,
            cursorX: layer.x + layer.width / 2,
            cursorY: layer.y + layer.height / 2,
            params: {}
        };
        if (kind === 'volumetric-light') {
            session.params = {
                lightX: options.lightX !== undefined ? options.lightX : 0.5,
                lightY: options.lightY !== undefined ? options.lightY : 0.2,
                exposure: options.exposure !== undefined ? options.exposure : 0.75,
                density: options.density !== undefined ? options.density : 0.85,
                threshold: options.threshold !== undefined ? options.threshold : 0.55
            };
        } else if (kind === 'liquify') {
            session.params = {
                mode: options.mode || 'push',
                radius: options.radius || 40,
                strength: options.strength !== undefined ? options.strength : 0.5
            };
        } else if (kind === 'mesh-warp') {
            const n = Math.max(2, parseInt(options.gridSize, 10) || 3);
            const points = [];
            for (let r = 0; r < n; r++) {
                for (let c = 0; c < n; c++) points.push([c / (n - 1), r / (n - 1)]);
            }
            session.params = {
                cols: n,
                rows: n,
                points,
                tension: options.tension !== undefined ? options.tension : 0.5
            };
        }
        this.interactiveSession = session;
        if (kind === 'volumetric-light') {
            this._refreshInteractivePreview();
        } else {
            this.render();
        }
        return true;
    }

    updateInteractiveSessionParams(partial = {}) {
        const s = this.interactiveSession;
        if (!s) return false;
        if (s.kind === 'mesh-warp' && partial.gridSize && partial.gridSize !== s.params.cols) {
            const n = Math.max(2, parseInt(partial.gridSize, 10) || 3);
            const points = [];
            for (let r = 0; r < n; r++) {
                for (let c = 0; c < n; c++) points.push([c / (n - 1), r / (n - 1)]);
            }
            s.params.cols = n;
            s.params.rows = n;
            s.params.points = points;
            s.activePin = -1;
        }
        Object.assign(s.params, partial);
        if (s.kind === 'volumetric-light' || s.kind === 'mesh-warp') {
            this._refreshInteractivePreview();
        } else {
            this.renderOverlay();
        }
        return true;
    }

    resetInteractiveSession() {
        const s = this.interactiveSession;
        if (!s) return false;
        const layer = this.layers.find(l => l.id === s.layerId);
        if (layer && layer.ctx && s.backupPixels) {
            const { stroke } = s;
            s.stroke = null;
            if (stroke) {
                // After the dabs still on their way
                this._inOrder(layer, 'Liquify', () => {
                    this._restoreSessionPixels(s, layer);
                    this.render();
                });
            } else this._restoreSessionPixels(s, layer);
        }
        if (s.kind === 'mesh-warp') {
            const n = s.params.cols;
            const points = [];
            for (let r = 0; r < n; r++) {
                for (let c = 0; c < n; c++) points.push([c / (n - 1), r / (n - 1)]);
            }
            s.params.points = points;
            s.activePin = -1;
        } else if (s.kind === 'volumetric-light') {
            s.params.lightX = 0.5;
            s.params.lightY = 0.2;
            this._refreshInteractivePreview();
            return true;
        }
        this.render();
        return true;
    }

    _refreshInteractivePreview() {
        const s = this.interactiveSession;
        if (!s) return;
        const layer = this.layers.find(l => l.id === s.layerId);
        if (!layer || !layer.ctx) return;

        // Restore original backup pixels before applying preview
        const img = layer.ctx.createImageData(layer.width, layer.height);
        img.data.set(s.backupPixels);
        layer.ctx.putImageData(img, 0, 0);

        const rust = this._rustBackend();
        const seq = (this._previewSeq = (this._previewSeq || 0) + 1);
        const mask = this._activeMaskForLayer(layer);

        if (s.kind === 'volumetric-light') {
            if (rust && rust.applyVolumetricLight) {
                rust.applyVolumetricLight(s.backupPixels, layer.width, layer.height, s.params, mask)
                    .then((out) => {
                        if (this._previewSeq !== seq || !this.interactiveSession) return;
                        const d = layer.ctx.createImageData(layer.width, layer.height);
                        d.data.set(out);
                        layer.ctx.putImageData(d, 0, 0);
                        this.render();
                    }).catch(() => {});
                return;
            }
            this._runFilterOnCanvasSync(layer.canvas, 'volumetric-light', s.params);
            this.render();
        } else if (s.kind === 'mesh-warp') {
            if (rust && rust.applyMeshWarp) {
                rust.applyMeshWarp(s.backupPixels, layer.width, layer.height, s.params, mask)
                    .then((out) => {
                        if (this._previewSeq !== seq || !this.interactiveSession) return;
                        const d = layer.ctx.createImageData(layer.width, layer.height);
                        d.data.set(out);
                        layer.ctx.putImageData(d, 0, 0);
                        this.render();
                    }).catch(() => {});
                return;
            }
            // Fast JS preview warp
            const data = img.data;
            const src = s.backupPixels;
            const w = layer.width, h = layer.height;
            const { cols, rows, points } = s.params;
            const evalDisp = (u, v) => {
                const fu = Math.max(0, Math.min(1, u)) * (cols - 1);
                const fv = Math.max(0, Math.min(1, v)) * (rows - 1);
                const c0 = Math.min(cols - 2, Math.floor(fu)), r0 = Math.min(rows - 2, Math.floor(fv));
                const tu = fu - c0, tv = fv - r0;
                const p00 = points[r0 * cols + c0], p10 = points[r0 * cols + c0 + 1];
                const p01 = points[(r0 + 1) * cols + c0], p11 = points[(r0 + 1) * cols + c0 + 1];
                const tx = (p00[0] + (p10[0] - p00[0]) * tu) * (1 - tv) + (p01[0] + (p11[0] - p01[0]) * tu) * tv;
                const ty = (p00[1] + (p10[1] - p00[1]) * tu) * (1 - tv) + (p01[1] + (p11[1] - p01[1]) * tu) * tv;
                return [tx - u, ty - v];
            };
            for (let y = 0; y < h; y++) {
                const v = y / Math.max(1, h - 1);
                for (let x = 0; x < w; x++) {
                    const u = x / Math.max(1, w - 1);
                    let su = u, sv = v;
                    for (let it = 0; it < 2; it++) { const d = evalDisp(su, sv); su = u - d[0]; sv = v - d[1]; }
                    const sx = Math.round(su * (w - 1)), sy = Math.round(sv * (h - 1));
                    const di = (y * w + x) * 4;
                    if (sx < 0 || sy < 0 || sx >= w || sy >= h) {
                        data[di] = data[di + 1] = data[di + 2] = data[di + 3] = 0;
                    } else {
                        const si = (sy * w + sx) * 4;
                        data[di] = src[si]; data[di + 1] = src[si + 1]; data[di + 2] = src[si + 2]; data[di + 3] = src[si + 3];
                    }
                }
            }
            layer.ctx.putImageData(img, 0, 0);
            this.render();
        }
    }

    _restoreSessionPixels(session, layer) {
        const img = layer.ctx.createImageData(layer.width, layer.height);
        img.data.set(session.backupPixels);
        layer.ctx.putImageData(img, 0, 0);
        layer.pixelSource = LayerSource.restored(layer.canvas, session.backupSource);
    }

    commitInteractiveSession() {
        const s = this.interactiveSession;
        if (!s) return false;
        if (s.stroke) {
            this.interactiveSession = null;
            this._endStroke(s.stroke, 'Liquify');
            this.renderOverlay();
            this.notifyUI();
            return true;
        }
        const target = this.getActiveLayer();
        const apply = { 'volumetric-light': 'applyVolumetricLight', 'mesh-warp': 'applyMeshWarp' }[s.kind];
        if (apply && this._rustBackend() && target?.id === s.layerId && s.backupSource) {
            // The preview was made at the displayed size; the result is made from the original
            this.interactiveSession = null;
            this._restoreSessionPixels(s, target);
            this[apply](s.params);
            this.renderOverlay();
            this.notifyUI();
            return true;
        }
        const labels = {
            'volumetric-light': 'Filter: Volumetric Light',
            'liquify': 'Liquify',
            'mesh-warp': 'Mesh Warp'
        };
        this.interactiveSession = null;
        this.recordHistory(labels[s.kind] || 'Interactive Filter');
        this.render();
        this.notifyUI();
        return true;
    }

    cancelInteractiveSession() {
        const s = this.interactiveSession;
        if (!s) return false;
        const layer = this.layers.find(l => l.id === s.layerId);
        if (layer && layer.ctx && s.backupPixels) {
            const { stroke } = s;
            s.stroke = null;
            if (stroke) {
                // After the dabs still on their way
                this._inOrder(layer, 'Liquify', () => {
                    this._restoreSessionPixels(s, layer);
                    this.render();
                });
            } else this._restoreSessionPixels(s, layer);
        }
        this.interactiveSession = null;
        this.render();
        this.notifyUI();
        return true;
    }

    _handleInteractivePointerDown(docX, docY) {
        const s = this.interactiveSession;
        if (!s) return;
        const layer = this.layers.find(l => l.id === s.layerId);
        if (!layer) return;
        s.dragging = true;
        s.cursorX = docX;
        s.cursorY = docY;
        const u = (docX - layer.x) / Math.max(1, layer.width);
        const v = (docY - layer.y) / Math.max(1, layer.height);

        if (s.kind === 'volumetric-light') {
            s.params.lightX = Math.max(0, Math.min(1, u));
            s.params.lightY = Math.max(0, Math.min(1, v));
            this._refreshInteractivePreview();
        } else if (s.kind === 'mesh-warp') {
            let best = -1, bestDist = 0.08;
            s.params.points.forEach((p, idx) => {
                const d = Math.hypot(p[0] - u, p[1] - v);
                if (d < bestDist) { bestDist = d; best = idx; }
            });
            s.activePin = best;
            this.renderOverlay();
        }
    }

    _handleInteractivePointerMove(docX, docY) {
        const s = this.interactiveSession;
        if (!s) return;
        const layer = this.layers.find(l => l.id === s.layerId);
        if (!layer) return;
        const dx = docX - (s.cursorX || docX);
        const dy = docY - (s.cursorY || docY);
        s.cursorX = docX;
        s.cursorY = docY;

        if (!s.dragging) {
            if (s.kind === 'liquify') this.renderOverlay();
            return;
        }
        const u = (docX - layer.x) / Math.max(1, layer.width);
        const v = (docY - layer.y) / Math.max(1, layer.height);

        if (s.kind === 'volumetric-light') {
            s.params.lightX = Math.max(0, Math.min(1, u));
            s.params.lightY = Math.max(0, Math.min(1, v));
            this._refreshInteractivePreview();
        } else if (s.kind === 'liquify') {
            this.applyLiquifyDab(docX - layer.x, docY - layer.y, dx, dy, s.params);
        } else if (s.kind === 'mesh-warp' && s.activePin >= 0) {
            s.params.points[s.activePin] = [
                Math.max(-0.25, Math.min(1.25, u)),
                Math.max(-0.25, Math.min(1.25, v))
            ];
            this._refreshInteractivePreview();
        }
    }

    _handleInteractivePointerUp() {
        const s = this.interactiveSession;
        if (!s) return;
        s.dragging = false;
        if (s.kind === 'mesh-warp') {
            s.activePin = -1;
            this.renderOverlay();
        }
    }

    _renderInteractiveOverlay() {
        const s = this.interactiveSession;
        if (!s || !this.overlayCtx) return;
        const layer = this.layers.find(l => l.id === s.layerId);
        if (!layer) return;
        const ctx = this.overlayCtx;
        ctx.save();

        if (s.kind === 'volumetric-light') {
            const px = layer.x + s.params.lightX * layer.width;
            const py = layer.y + s.params.lightY * layer.height;
            ctx.strokeStyle = '#fbbf24';
            ctx.lineWidth = 2;
            ctx.beginPath();
            ctx.arc(px, py, 12, 0, Math.PI * 2);
            ctx.stroke();
            for (let a = 0; a < 8; a++) {
                const rad = (a * Math.PI) / 4;
                ctx.beginPath();
                ctx.moveTo(px + Math.cos(rad) * 16, py + Math.sin(rad) * 16);
                ctx.lineTo(px + Math.cos(rad) * 26, py + Math.sin(rad) * 26);
                ctx.stroke();
            }
        } else if (s.kind === 'liquify') {
            ctx.strokeStyle = '#38bdf8';
            ctx.lineWidth = 1.5;
            ctx.setLineDash([4, 3]);
            ctx.beginPath();
            ctx.arc(s.cursorX, s.cursorY, s.params.radius || 40, 0, Math.PI * 2);
            ctx.stroke();
        } else if (s.kind === 'mesh-warp') {
            const { cols, rows, points, tension } = s.params;
            const ten = (tension !== undefined ? tension : 0.5) / 3;
            const toX = (u) => layer.x + u * layer.width;
            const toY = (v) => layer.y + v * layer.height;
            const drawBezier = (seq) => {
                ctx.beginPath();
                for (let i = 0; i < seq.length - 1; i++) {
                    const p0 = seq[Math.max(0, i - 1)];
                    const p1 = seq[i];
                    const p2 = seq[i + 1];
                    const p3 = seq[Math.min(seq.length - 1, i + 2)];
                    const cp1x = toX(p1[0] + (p2[0] - p0[0]) * ten);
                    const cp1y = toY(p1[1] + (p2[1] - p0[1]) * ten);
                    const cp2x = toX(p2[0] - (p3[0] - p1[0]) * ten);
                    const cp2y = toY(p2[1] - (p3[1] - p1[1]) * ten);
                    if (i === 0) ctx.moveTo(toX(p1[0]), toY(p1[1]));
                    if (typeof ctx.bezierCurveTo === 'function') {
                        ctx.bezierCurveTo(cp1x, cp1y, cp2x, cp2y, toX(p2[0]), toY(p2[1]));
                    } else {
                        ctx.lineTo(toX(p2[0]), toY(p2[1]));
                    }
                }
                ctx.stroke();
            };
            ctx.strokeStyle = 'rgba(59, 130, 246, 0.9)';
            ctx.lineWidth = 1.5;
            for (let r = 0; r < rows; r++) {
                const rowPts = [];
                for (let c = 0; c < cols; c++) rowPts.push(points[r * cols + c]);
                drawBezier(rowPts);
            }
            for (let c = 0; c < cols; c++) {
                const colPts = [];
                for (let r = 0; r < rows; r++) colPts.push(points[r * cols + c]);
                drawBezier(colPts);
            }
            if (s.activePin >= 0) {
                const ar = Math.floor(s.activePin / cols), ac = s.activePin % cols;
                const p = points[s.activePin];
                const left = points[ar * cols + Math.max(0, ac - 1)];
                const right = points[ar * cols + Math.min(cols - 1, ac + 1)];
                const tx = (right[0] - left[0]) * ten, ty = (right[1] - left[1]) * ten;
                ctx.strokeStyle = '#fbbf24';
                ctx.lineWidth = 1.5;
                ctx.beginPath();
                ctx.moveTo(toX(p[0] - tx), toY(p[1] - ty));
                ctx.lineTo(toX(p[0] + tx), toY(p[1] + ty));
                ctx.stroke();
            }
            points.forEach((p, idx) => {
                ctx.fillStyle = idx === s.activePin ? '#f59e0b' : '#3b82f6';
                ctx.strokeStyle = '#ffffff';
                ctx.lineWidth = 1.5;
                ctx.beginPath();
                ctx.arc(toX(p[0]), toY(p[1]), 6, 0, Math.PI * 2);
                ctx.fill();
                ctx.stroke();
            });
        }

        ctx.restore();
    }

    // --- Blur Brush Tool (Mac BlurBrush parity) ---
    applyBlurBrush(x, y, radius = 20, strength = 0.8, isMask = false) {
        const layer = this.getActiveLayer();
        if (!layer) return false;

        const targetCanvas = isMask ? layer.maskCanvas : layer.canvas;
        if (!targetCanvas) return false;

        const rust = this._rustBackend();
        if (rust && rust.applyBlurBrush) {
            // The brush only touches its own square, so only that travels to Rust and back
            const lx = Math.round(x - layer.x), ly = Math.round(y - layer.y);
            const size = Math.max(1, Math.round(radius));
            if (Math.min(targetCanvas.width, lx + size) - Math.max(0, lx - size) < 3 ||
                Math.min(targetCanvas.height, ly + size) - Math.max(0, ly - size) < 3) return false;
            const stroke = this._blurStroke ??= this._newStroke(layer, { isMask, even: true });
            // In order: each dab must read what the one before it wrote
            this._inOrder(layer, 'Blur Brush', async () => {
                const patches = this._strokePatches(stroke);
                if (!patches) return;
                const cx = Math.round(lx * patches.sx), cy = Math.round(ly * patches.sy);
                const r = Math.round(size * patches.sx);
                // Softens over as wide an area as it would at the displayed size
                const reach = Math.max(1, Math.round((3 * patches.sx - 1) / 2));
                const pad = patches.isOriginal ? r + reach : r;
                const area = patches.clip(cx - pad, cy - pad, cx + pad, cy + pad);
                if (!area) return;
                const image = patches.read(area);
                const out = await rust.applyBlurBrush(image.data, area.width, area.height, cx - area.x, cy - area.y, r, strength, reach);
                if (out?.length !== image.data.length) throw new Error('Invalid blur output');
                return () => {
                    if (this._strokePatches(stroke) !== patches) return;
                    image.data.set(out);
                    patches.write(area, image);
                    stroke.changed = true;
                    this.render();
                };
            });
            return true;
        }

        const ok = moduleApplyBlurBrush(targetCanvas, layer.x, layer.y, layer.width, layer.height, x, y, radius, strength);
        if (ok) {
            if (this._blurStroke) this._blurStroke.changed = true;
            else if (this.isInteracting) this._blurStroke = Object.assign(this._newStroke(layer, { isMask }), { changed: true });
            this.render();
        }
        return ok;
    }

    // One undo step for the whole stroke, after its last dab
    _recordBlurStroke() {
        const stroke = this._blurStroke;
        this._blurStroke = null;
        if (stroke) this._endStroke(stroke, 'Blur Brush');
    }

    // --- Canvas Viewport Rotation (Mac CanvasRotation parity) ---
    setCanvasRotation(angle) {
        this.canvasRotation = moduleNormalizeRotation(angle);
        this.render();
        return this.canvasRotation;
    }

    getCanvasRotation() {
        return this.canvasRotation || 0;
    }

    resetCanvasRotation() {
        this.canvasRotation = 0;
        this.render();
        return 0;
    }

    // --- Oversized Layer Cropping (Mac CropToCanvasImport parity) ---
    cropLayerToCanvas(layerId) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer || !layer.canvas) return false;

        const ok = moduleCropLayerToCanvas(layer, this.width, this.height, (w, h) => this.createCanvas(w, h));
        if (ok) {
            this.recordHistory('Crop Layer to Canvas');
            this.render();
        }
        return ok;
    }

    // --- Mask Alone Mode (Mac MaskAlone parity) ---
    setMaskAlone(layerId, alone = true) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer || !layer.hasMask) {
            this.isMaskAlone = false;
            this.maskAloneLayerId = null;
            this.render();
            return false;
        }

        this.isMaskAlone = alone;
        this.maskAloneLayerId = alone ? layerId : null;
        this.render();
        return this.isMaskAlone;
    }

    toggleMaskAlone(layerId) {
        if (this.isMaskAlone && this.maskAloneLayerId === layerId) {
            return this.setMaskAlone(layerId, false);
        }
        return this.setMaskAlone(layerId, true);
    }

    isMaskAloneMode() {
        return !!this.isMaskAlone;
    }

    getMaskAloneLayer() {
        return this.isMaskAlone ? this.layers.find(l => l.id === this.maskAloneLayerId) : null;
    }

    // --- Middle Mouse Pan & Navigation (Mac MiddleButton parity) ---
    setPan(panX, panY) {
        this.panX = panX;
        this.panY = panY;
        this.render();
    }

    getPan() {
        return { x: this.panX || 0, y: this.panY || 0 };
    }

    startMiddlePan(x, y) {
        this.isMiddlePanning = true;
        this.middlePanStart = { x, y };
        this.previousToolBeforePan = this.currentTool;
    }

    endMiddlePan() {
        this.isMiddlePanning = false;
        if (this.previousToolBeforePan) {
            this.currentTool = this.previousToolBeforePan;
            this.previousToolBeforePan = null;
        }
    }

    middlePanDrag(deltaX, deltaY, isZoom = false) {
        if (isZoom) {
            // Drag up zooms in, drag down zooms out
            const factor = 1 + (deltaY / 100);
            this.zoom = Math.max(0.1, Math.min(32, (this.zoom || 1.0) * factor));
        } else {
            this.panX = (this.panX || 0) + deltaX;
            this.panY = (this.panY || 0) + deltaY;
        }
        this.render();
    }

    // --- Snapping for Resizing (Mac ResizeSnap parity) ---
    snappedResize(layerId, handle, point, options = {}) {
        const layer = this.layers.find(l => l.id === layerId);
        if (!layer) return point;
        return moduleSnappedResize(layer, this.width, this.height, this.layers, handle, point, options);
    }

    // --- New Canvas Units & Presets (Mac NewCanvasUnit parity) ---
    static unitToPixels(value, unit = 'pixels', resolution = 72) {
        return moduleUnitToPixels(value, unit, resolution);
    }

    static pixelsToUnitText(pixels, unit = 'pixels', resolution = 72) {
        return modulePixelsToUnitText(pixels, unit, resolution);
    }

    // --- Export Pipeline ---

    exportPNG() {
        if (this.width > 30000 || this.height > 30000) {
            throw new Error('Canvas size exceeds maximum export dimensions of 30,000 pixels');
        }

        const outCanvas = this.createCanvas(this.width, this.height);
        const outCtx = outCanvas.getContext('2d');

        for (const layer of this.layers) {
            if (!layer.visible) continue;
            outCtx.save();
            outCtx.globalAlpha = layer.opacity;
            outCtx.globalCompositeOperation = this.mapBlendMode(layer.blendMode);
            outCtx.drawImage(this.maskedSurface(layer), layer.x, layer.y);
            outCtx.restore();
        }

        return {
            width: this.width,
            height: this.height,
            format: 'image/png',
            canvas: outCanvas,
            dataUrl: outCanvas.toDataURL ? outCanvas.toDataURL('image/png') : null
        };
    }

    exportJPEG(options = {}) {
        if (this.width > 30000 || this.height > 30000) {
            throw new Error('Canvas size exceeds maximum export dimensions of 30,000 pixels');
        }

        const quality = options.quality !== undefined ? options.quality : 0.92;
        const matte = options.matte || '#ffffff';

        const outCanvas = this.createCanvas(this.width, this.height);
        const outCtx = outCanvas.getContext('2d');

        // Draw matte background
        outCtx.fillStyle = matte;
        outCtx.fillRect(0, 0, this.width, this.height);

        for (const layer of this.layers) {
            if (!layer.visible) continue;
            outCtx.save();
            outCtx.globalAlpha = layer.opacity;
            outCtx.globalCompositeOperation = this.mapBlendMode(layer.blendMode);
            outCtx.drawImage(this.maskedSurface(layer), layer.x, layer.y);
            outCtx.restore();
        }

        return {
            width: this.width,
            height: this.height,
            format: 'image/jpeg',
            quality,
            matte,
            canvas: outCanvas,
            dataUrl: outCanvas.toDataURL ? outCanvas.toDataURL('image/jpeg', quality) : null
        };
    }

    exportTIFF(options = {}) {
        if (this.width > 30000 || this.height > 30000) {
            throw new Error('Canvas size exceeds maximum export dimensions of 30,000 pixels');
        }

        const outCanvas = this.createCanvas(this.width, this.height);
        const outCtx = outCanvas.getContext('2d');

        for (const layer of this.layers) {
            if (!layer.visible) continue;
            outCtx.save();
            outCtx.globalAlpha = layer.opacity;
            outCtx.globalCompositeOperation = this.mapBlendMode(layer.blendMode);
            outCtx.drawImage(this.maskedSurface(layer), layer.x, layer.y);
            outCtx.restore();
        }

        const imgData = outCtx.getImageData(0, 0, this.width, this.height);
        const { encodeTIFF } = requireNodeModule('./importers/tiff-importer', 'TIFF export');
        const buffer = encodeTIFF(imgData.data, this.width, this.height);

        return {
            width: this.width,
            height: this.height,
            format: 'image/tiff',
            canvas: outCanvas,
            buffer,
            dataUrl: 'data:image/tiff;base64,' + buffer.toString('base64')
        };
    }

    async importImage(input, options = {}) {
        const { ImageImporter } = requireNodeModule('./image-importer', 'Image import');
        const imported = await ImageImporter.shared.decode(input, options);
        const layer = this.createLayer(imported.name || 'Imported Layer', imported.width, imported.height);
        layer.x = options.x !== undefined ? options.x : 0;
        layer.y = options.y !== undefined ? options.y : 0;

        const imgData = layer.ctx.createImageData(imported.width, imported.height);
        imgData.data.set(imported.data);
        layer.ctx.putImageData(imgData, 0, 0);

        this.layers.push(layer);
        this.activeLayerId = layer.id;
        this.recordHistory(`Import ${imported.name}`);
        this.render();
        this.notifyUI();
        return layer;
    }

    /**
     * Select Subject (Mac Vision / SubjectRemoval parity)
     * Detects foreground subject silhouette and sets it as the active selection mask.
     */
    async selectSubject(settings = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.canvas) return false;

        const ctx = layer.ctx || layer.canvas.getContext('2d');
        const imgData = ctx.getImageData(0, 0, layer.width, layer.height);
        const rust = this._rustBackend();
        let refinedMask;
        if (rust && rust.selectSubject) {
            const revision = this.history[this.historyIndex];
            refinedMask = await rust.selectSubject(imgData.data, layer.width, layer.height, settings);
            if (layer !== this.getActiveLayer() || revision !== this.history[this.historyIndex]) {
                throw new Error('Selection cancelled because the document changed.');
            }
            this.lastVisionProvider = refinedMask.provider || 'Native';
        } else {
            const { VisionSegmentation } = requireNodeModule('./vision-segmentation', 'Select Subject');
            const rawMask = VisionSegmentation.detectSubject(imgData, layer.width, layer.height, settings);
            refinedMask = VisionSegmentation.refineMatte(rawMask, imgData, layer.width, layer.height, settings);
        }

        // Map layer mask to document canvas selection coordinates
        const docMask = new Uint8Array(this.width * this.height);
        let minX = this.width, minY = this.height, maxX = 0, maxY = 0;
        let count = 0;

        for (let ly = 0; ly < layer.height; ly++) {
            const dy = layer.y + ly;
            if (dy < 0 || dy >= this.height) continue;
            for (let lx = 0; lx < layer.width; lx++) {
                const dx = layer.x + lx;
                if (dx < 0 || dx >= this.width) continue;
                const val = refinedMask[ly * layer.width + lx];
                docMask[dy * this.width + dx] = val;
                if (val > 128) {
                    if (dx < minX) minX = dx;
                    if (dx > maxX) maxX = dx;
                    if (dy < minY) minY = dy;
                    if (dy > maxY) maxY = dy;
                    count++;
                }
            }
        }

        if (count === 0) {
            const { VisionFailure } = requireNodeModule('./vision-segmentation', 'Select Subject');
            throw new VisionFailure();
        }

        this.setMaskSelection(docMask, 'subject');

        this.recordHistory('Select Subject');
        this.render();
        this.notifyUI();
        return true;
    }

    /**
     * Remove Background (Mac SubjectRemoval parity)
     * Creates a non-destructive layer mask isolating the detected subject.
     */
    async removeBackground(settings = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.canvas) return false;

        const { VisionSegmentation } = requireNodeModule('./vision-segmentation', 'Remove Background');
        const ctx = layer.ctx || layer.canvas.getContext('2d');
        const imgData = ctx.getImageData(0, 0, layer.width, layer.height);
        const rust = this._rustBackend();
        let refinedMask;
        if (rust && rust.selectSubject) {
            const revision = this.history[this.historyIndex];
            refinedMask = await rust.selectSubject(imgData.data, layer.width, layer.height, settings);
            if (layer !== this.getActiveLayer() || revision !== this.history[this.historyIndex]) {
                throw new Error('Selection cancelled because the document changed.');
            }
            this.lastVisionProvider = refinedMask.provider || 'Native';
        } else {
            const rawMask = VisionSegmentation.detectSubject(imgData, layer.width, layer.height, settings);
            refinedMask = VisionSegmentation.refineMatte(rawMask, imgData, layer.width, layer.height, settings);
        }

        if (layer.hasMask && layer.maskCanvas) {
            const existing = this.createCanvas(layer.width, layer.height);
            this.drawMask(existing.getContext('2d'), layer, true);
            refinedMask = VisionSegmentation.combineWithExisting(refinedMask, existing, layer.width, layer.height);
        }

        // Apply as raster layer mask
        const maskCanvas = this.createCanvas(layer.width, layer.height);
        const maskCtx = maskCanvas.getContext('2d');
        const maskImgData = maskCtx.createImageData(layer.width, layer.height);

        for (let i = 0; i < refinedMask.length; i++) {
            const alpha = refinedMask[i];
            const idx = i * 4;
            maskImgData.data[idx] = alpha;
            maskImgData.data[idx + 1] = alpha;
            maskImgData.data[idx + 2] = alpha;
            maskImgData.data[idx + 3] = alpha;
        }

        maskCtx.putImageData(maskImgData, 0, 0);
        layer.maskCanvas = maskCanvas;
        layer.maskCtx = maskCtx;
        layer.hasMask = true;
        layer.maskLinked = true;
        layer.maskPlacement = null;
        layer.maskEnabled = true;

        this.recordHistory('Remove Background');
        this.render();
        this.notifyUI();
        return true;
    }

    // --- Selection Clipboard & Feathering ---

    copySelection() {
        const layer = this.getActiveLayer();
        if (!layer || !this.selection) return null;

        const bounds = this.selection.bounds || { x: 0, y: 0, width: this.width, height: this.height };
        const clipCanvas = this.createCanvas(bounds.width, bounds.height);
        const clipCtx = clipCanvas.getContext('2d');

        clipCtx.drawImage(layer.canvas, bounds.x - layer.x, bounds.y - layer.y, bounds.width, bounds.height, 0, 0, bounds.width, bounds.height);
        this.clipboard = {
            width: bounds.width,
            height: bounds.height,
            canvas: clipCanvas,
            x: bounds.x,
            y: bounds.y
        };
        return this.clipboard;
    }

    cutSelection() {
        const clip = this.copySelection();
        if (!clip) return null;

        const layer = this.getActiveLayer();
        const bounds = this.selection.bounds || { x: 0, y: 0, width: this.width, height: this.height };
        const x = bounds.x - layer.x, y = bounds.y - layer.y;
        this._drawOnLayer(layer, [x, y, x + bounds.width, y + bounds.height],
            ctx => ctx.clearRect(x, y, bounds.width, bounds.height));

        this.recordHistory('Cut');
        this.render();
        return clip;
    }

    pasteSelection() {
        if (!this.clipboard) return null;
        const newLayer = this.createLayer('Pasted Layer', this.clipboard.width, this.clipboard.height);
        newLayer.x = this.clipboard.x || 0;
        newLayer.y = this.clipboard.y || 0;
        newLayer.width = this.clipboard.width;
        newLayer.height = this.clipboard.height;
        newLayer.canvas = this.clipboard.canvas;
        newLayer.ctx = newLayer.canvas.getContext('2d');

        const activeIdx = this.layers.findIndex(l => l.id === this.activeLayerId);
        if (activeIdx !== -1) {
            this.layers.splice(activeIdx + 1, 0, newLayer);
        } else {
            this.layers.push(newLayer);
        }
        this.activeLayerId = newLayer.id;
        this.recordHistory('Paste');
        this.render();
        this.notifyUI();
        return newLayer;
    }

    // Fill the active layer with a color, inside the selection when there is one.
    fillActiveLayer(color) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || layer.isGroup) return false;
        const mask = this.selection ? this._activeMaskForLayer(layer) : null;
        if (mask) {
            this.fillThroughMask(layer, color, mask);
            this.recordHistory('Fill');
            this.render();
            this.notifyUI();
            return true;
        }
        this._drawOnLayer(layer, null, ctx => {
            ctx.fillStyle = color;
            if (this.selection && this.selectionPath) {
                ctx.translate(-layer.x, -layer.y);
                ctx.fill(this.selectionPath, 'evenodd');
            } else if (this.selection && this.selection.bounds) {
                const b = this.selection.bounds;
                ctx.fillRect(b.x - layer.x, b.y - layer.y, b.width, b.height);
            } else {
                ctx.fillRect(0, 0, layer.width, layer.height);
            }
        });
        this.recordHistory('Fill');
        this.render();
        this.notifyUI();
        return true;
    }

    // Blend `color` into the layer weighted by a mask of the layer's size (soft feathered edges included).
    fillThroughMask(layer, color, mask) {
        const probe = this.createCanvas(1, 1).getContext('2d');
        probe.fillStyle = color;
        probe.fillRect(0, 0, 1, 1);
        const [cr, cg, cb] = probe.getImageData(0, 0, 1, 1).data;
        const { data: d, at, apply } = this._pixelsToEdit(layer);
        const selected = at.mask(mask);
        for (let p = 0, i = 0; p < selected.length; p++, i += 4) {
            const a = selected[p] / 255;
            if (a === 0) continue;
            const da = d[i + 3] / 255;
            const outA = a + da * (1 - a);
            d[i] = Math.round((cr * a + d[i] * da * (1 - a)) / outA);
            d[i + 1] = Math.round((cg * a + d[i + 1] * da * (1 - a)) / outA);
            d[i + 2] = Math.round((cb * a + d[i + 2] * da * (1 - a)) / outA);
            d[i + 3] = Math.round(outA * 255);
        }
        apply();
    }

    // Copy Merged: the visible composite inside the selection (or the whole canvas).
    copyMergedSelection() {
        const bounds = (this.selection && this.selection.bounds) || { x: 0, y: 0, width: this.width, height: this.height };
        const composite = this.createCanvas(this.width, this.height);
        const compCtx = composite.getContext('2d');
        for (const layer of this.layers) {
            if (!layer.visible || layer.isGroup || !layer.canvas) continue;
            compCtx.save();
            compCtx.globalAlpha = layer.opacity !== undefined ? layer.opacity : 1.0;
            compCtx.globalCompositeOperation = this.mapBlendMode(layer.blendMode);
            compCtx.drawImage(this.maskedSurface(layer), layer.x, layer.y);
            compCtx.restore();
        }
        const clipCanvas = this.createCanvas(bounds.width, bounds.height);
        clipCanvas.getContext('2d').drawImage(composite, bounds.x, bounds.y, bounds.width, bounds.height, 0, 0, bounds.width, bounds.height);
        this.clipboard = { width: bounds.width, height: bounds.height, canvas: clipCanvas, x: bounds.x, y: bounds.y };
        return this.clipboard;
    }

    // Expand (radius > 0) or contract (radius < 0) any selection, as Select > Modify does.
    growSelection(radius) {
        const mask = this.selectionMask();
        if (!mask || !radius) return false;
        const type = this.selection.type;
        const rust = this._rustBackend();
        if (rust && typeof rust.selectionOp === 'function') {
            return this._runNativeSelectionOp(type, () =>
                rust.selectionOp(mask, this.width, this.height, 'grow', radius)
            );
        }
        const grown = growMask(mask, this.width, this.height, radius);
        this.setMaskSelection(grown, type);
        return true;
    }

    featherSelection(radius = 5) {
        if (!this.selection) return false;
        const w = this.selection.mask && this.selection.width ? this.selection.width : this.width;
        const h = this.selection.mask && this.selection.height ? this.selection.height : this.height;
        const mask = this.selection.mask || this.selectionMask();
        if (!mask) return false;
        const type = this.selection.type;
        const r = Math.max(1, radius);
        const rust = this._rustBackend();
        if (w === this.width && h === this.height && rust && typeof rust.selectionOp === 'function') {
            return this._runNativeSelectionOp(type, () =>
                rust.selectionOp(mask, w, h, 'feather', r),
                { feather: radius }
            );
        }
        const feathered = featherMask(mask, w, h, r);
        if (w === this.width && h === this.height) {
            if (!this.setMaskSelection(feathered, type)) return true;
        } else {
            this.selection.mask = feathered;
        }
        this.selection.feather = radius;
        return true;
    }

    /**
     * Converts the active layer between 8-bit (`RGBA8`) and 16-bit (`RGBA16`, Uint16Array)
     * with exact 257x expansion on 8->16 and 4x4 ordered Bayer dithering on 16->8.
     */
    convertLayerBitDepth(targetDepth = null) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.canvas || layer.isGroup) return false;
        const current = layer.bitDepth === 16 ? 16 : 8;
        const next = targetDepth === 16 || targetDepth === 8 ? targetDepth : (current === 16 ? 8 : 16);
        if (next === current) return true;

        const w = layer.width;
        const h = layer.height;
        if (next === 16) {
            const img = layer.ctx.getImageData(0, 0, w, h);
            const px16 = new Uint16Array(img.data.length);
            for (let i = 0; i < img.data.length; i++) {
                px16[i] = img.data[i] * 257;
            }
            layer.pixels16 = px16;
            layer.bitDepth = 16;
        } else {
            if (layer.pixels16 && layer.pixels16.length === w * h * 4) {
                const BAYER4 = [
                    [0 / 16, 8 / 16, 2 / 16, 10 / 16],
                    [12 / 16, 4 / 16, 14 / 16, 6 / 16],
                    [3 / 16, 11 / 16, 1 / 16, 9 / 16],
                    [15 / 16, 7 / 16, 13 / 16, 5 / 16]
                ];
                const img = layer.ctx.createImageData(w, h);
                const out = img.data;
                const src = layer.pixels16;
                for (let y = 0; y < h; y++) {
                    for (let x = 0; x < w; x++) {
                        const idx = (y * w + x) * 4;
                        const dither = BAYER4[y & 3][x & 3] - 0.5;
                        for (let ch = 0; ch < 3; ch++) {
                            const v = (src[idx + ch] / 65535) * 255 + dither;
                            out[idx + ch] = Math.max(0, Math.min(255, Math.round(v)));
                        }
                        out[idx + 3] = Math.round((src[idx + 3] * 255) / 65535);
                    }
                }
                layer.ctx.putImageData(img, 0, 0);
            }
            layer.pixels16 = null;
            layer.bitDepth = 8;
        }
        this.recordHistory(`Convert Layer to ${next}-bit`);
        this.render();
        this.notifyStatus(`Layer "${layer.name}" converted to ${next}-bit (${next === 16 ? 'RGBA16' : 'RGBA8'}).`);
        this.notifyUI?.();
        return true;
    }

    /**
     * Builds the multi-layer binary export payload for Adobe PSD v1 (`8BPS`) export,
     * reporting any non-raster layers (filter, adjustment, text) that require rasterization.
     */
    buildPsdExportPayload() {
        this.render({ forceCanvas: true });
        const compositeRgba = new Uint8Array(this.ctx.getImageData(0, 0, this.width, this.height).data);
        const layers = [];
        const rasterizedWarnings = [];
        for (const l of this.layers) {
            if (l.isGroup) continue;
            if (l.isFilterLayer) {
                rasterizedWarnings.push(`Filter layer "${l.name}" (baked into composite)`);
                continue;
            }
            if (!l.canvas || l.width <= 0 || l.height <= 0) continue;
            if (l.adjustment) rasterizedWarnings.push(`Adjustment layer "${l.name}" rasterized`);
            if (l.text) rasterizedWarnings.push(`Text layer "${l.name}" rasterized`);
            const rgba = new Uint8Array(l.ctx.getImageData(0, 0, l.width, l.height).data);
            let maskAlpha = null;
            if (l.hasMask && l.maskCanvas && l.maskEnabled !== false) {
                const mData = l.maskCanvas.getContext('2d').getImageData(0, 0, l.width, l.height).data;
                maskAlpha = new Uint8Array(l.width * l.height);
                for (let i = 0; i < maskAlpha.length; i++) {
                    maskAlpha[i] = mData[i * 4 + 3];
                }
            }
            layers.push({
                name: l.name || 'Layer',
                x: Math.round(l.x || 0),
                y: Math.round(l.y || 0),
                width: l.width,
                height: l.height,
                opacity: l.opacity !== undefined ? l.opacity : 1.0,
                blendMode: l.blendMode || 'Normal',
                visible: l.visible !== false,
                clipping: Boolean(l.maskSourceId),
                rgba,
                maskAlpha
            });
        }
        return {
            width: this.width,
            height: this.height,
            resolution: this.resolution || 72,
            compositeRgba,
            layers,
            rasterizedWarnings
        };
    }

    splitChannels(layerIndex = null) {
        const layer = layerIndex !== null && layerIndex !== undefined
            ? this.layers[layerIndex]
            : this.getActiveLayer();
        if (!layer || !layer.ctx || layer.isGroup) return null;
        const w = layer.width || (layer.canvas ? layer.canvas.width : 0);
        const h = layer.height || (layer.canvas ? layer.canvas.height : 0);
        if (w <= 0 || h <= 0) return null;

        const src = layer.ctx.getImageData(0, 0, w, h).data;
        const specs = [
            { name: `${layer.name} (Red)`, ch: 0 },
            { name: `${layer.name} (Green)`, ch: 1 },
            { name: `${layer.name} (Blue)`, ch: 2 },
            { name: `${layer.name} (Alpha)`, ch: 3 }
        ];
        const created = [];
        for (const s of specs) {
            const chLayer = this.createLayer(s.name, w, h);
            chLayer.x = layer.x || 0;
            chLayer.y = layer.y || 0;
            const img = chLayer.ctx.createImageData(w, h);
            const dst = img.data;
            for (let i = 0; i < src.length; i += 4) {
                const v = src[i + s.ch];
                dst[i] = v;
                dst[i + 1] = v;
                dst[i + 2] = v;
                dst[i + 3] = 255;
            }
            chLayer.ctx.putImageData(img, 0, 0);
            this.layers.push(chLayer);
            created.push(chLayer);
        }
        this.activeLayerId = created[created.length - 1].id;
        this.recordHistory('Split Channels');
        this.render();
        this.notifyUI();
        return created;
    }

    computeAutoLevelsBounds(rgba, clipPercent = 0.1) {
        const hr = new Uint32Array(256);
        const hg = new Uint32Array(256);
        const hb = new Uint32Array(256);
        const hl = new Uint32Array(256);
        let total = 0;
        for (let i = 0; i < rgba.length; i += 4) {
            if (rgba[i + 3] === 0) continue;
            hr[rgba[i]]++;
            hg[rgba[i + 1]]++;
            hb[rgba[i + 2]]++;
            const lum = Math.max(0, Math.min(255, Math.round(0.299 * rgba[i] + 0.587 * rgba[i + 1] + 0.114 * rgba[i + 2])));
            hl[lum]++;
            total++;
        }
        const bounds = (hist) => {
            if (total === 0) return [0, 255];
            const clip = Math.floor(total * (Math.max(0, Math.min(49, clipPercent)) / 100));
            let lo = 0, acc = 0;
            for (let i = 0; i < 256; i++) { acc += hist[i]; if (acc > clip) { lo = i; break; } }
            let hi = 255, accH = 0;
            for (let i = 255; i >= 0; i--) { accH += hist[i]; if (accH > clip) { hi = i; break; } }
            return hi <= lo ? [0, 255] : [lo, hi];
        };
        const [rBlack, rWhite] = bounds(hr);
        const [gBlack, gWhite] = bounds(hg);
        const [bBlack, bWhite] = bounds(hb);
        const [lumBlack, lumWhite] = bounds(hl);
        return { rBlack, rWhite, gBlack, gWhite, bBlack, bWhite, lumBlack, lumWhite };
    }

    applyAutoLevels(clipPercent = 0.1) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || layer.isGroup) return null;
        const edit = this._pixelsToEdit(layer);
        const data = edit.data;
        const b = this.computeAutoLevelsBounds(data, clipPercent);
        const makeLut = (lo, hi) => {
            const range = Math.max(1, hi - lo);
            const lut = new Uint8Array(256);
            for (let i = 0; i < 256; i++) lut[i] = Math.round(Math.max(0, Math.min(1, (i - lo) / range)) * 255);
            return lut;
        };
        const lr = makeLut(b.rBlack, b.rWhite);
        const lg = makeLut(b.gBlack, b.gWhite);
        const lb = makeLut(b.bBlack, b.bWhite);
        const mask = edit.at.mask(this._activeMaskForLayer(layer));
        for (let p = 0, i = 0; i < data.length; p++, i += 4) {
            if (data[i + 3] === 0) continue;
            const w = mask ? mask[p] / 255 : 1;
            if (w <= 0) continue;
            data[i] = Math.round(data[i] * (1 - w) + lr[data[i]] * w);
            data[i + 1] = Math.round(data[i + 1] * (1 - w) + lg[data[i + 1]] * w);
            data[i + 2] = Math.round(data[i + 2] * (1 - w) + lb[data[i + 2]] * w);
        }
        edit.apply();
        if (layer.tiles) layer.tiles = null;
        this.recordHistory('Auto Levels');
        this.render();
        this.notifyUI();
        return b;
    }

    applyAutoContrast(clipPercent = 0.1) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || layer.isGroup) return null;
        const edit = this._pixelsToEdit(layer);
        const data = edit.data;
        const b = this.computeAutoLevelsBounds(data, clipPercent);
        const range = Math.max(1, b.lumWhite - b.lumBlack);
        const lut = new Uint8Array(256);
        for (let i = 0; i < 256; i++) lut[i] = Math.round(Math.max(0, Math.min(1, (i - b.lumBlack) / range)) * 255);
        const mask = edit.at.mask(this._activeMaskForLayer(layer));
        for (let p = 0, i = 0; i < data.length; p++, i += 4) {
            if (data[i + 3] === 0) continue;
            const w = mask ? mask[p] / 255 : 1;
            if (w <= 0) continue;
            data[i] = Math.round(data[i] * (1 - w) + lut[data[i]] * w);
            data[i + 1] = Math.round(data[i + 1] * (1 - w) + lut[data[i + 1]] * w);
            data[i + 2] = Math.round(data[i + 2] * (1 - w) + lut[data[i + 2]] * w);
        }
        edit.apply();
        if (layer.tiles) layer.tiles = null;
        this.recordHistory('Auto Contrast');
        this.render();
        this.notifyUI();
        return b;
    }

    async commitPerspectiveCrop(corners = null) {
        const quad = corners || this.perspectiveCropQuad;
        if (!quad || quad.length !== 4 || typeof PerspectiveCropTool === 'undefined' || !PerspectiveCropTool.isConvex(quad)) {
            return false;
        }
        const { width: outW, height: outH } = PerspectiveCropTool.estimateOutputSize(quad);
        this.render();
        const flat = this.ctx.getImageData(0, 0, this.width, this.height).data;
        let outRgba = null;
        const rust = this._rustBackend ? this._rustBackend() : null;
        if (rust && typeof rust.perspectiveCrop === 'function') {
            try {
                const res = await rust.perspectiveCrop(
                    flat, this.width, this.height,
                    quad.map(p => [p.x, p.y]), outW, outH
                );
                if (res && res.success && res.rgba) outRgba = res.rgba;
            } catch (_) {}
        }
        if (!outRgba) {
            outRgba = PerspectiveCropTool.rectifyRgbaJS(flat, this.width, this.height, quad, outW, outH);
        }
        this.newCanvas(outW, outH, 'transparent');
        const layer = this.getActiveLayer();
        if (layer && layer.ctx) {
            const img = layer.ctx.createImageData(outW, outH);
            img.data.set(outRgba);
            layer.ctx.putImageData(img, 0, 0);
        }
        this.perspectiveCropQuad = null;
        this._perspectiveCropCorner = -1;
        this.recordHistory('Perspective Crop');
        this.render();
        this.renderOverlay();
        this.notifyUI();
        return true;
    }

    cancelPerspectiveCrop() {
        this.perspectiveCropQuad = null;
        this._perspectiveCropCorner = -1;
        this.renderOverlay();
    }

    async selectObjectAt(docX, docY, options = {}) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || layer.isGroup) return false;
        const lx = Math.floor(docX - (layer.x || 0));
        const ly = Math.floor(docY - (layer.y || 0));
        if (lx < 0 || ly < 0 || lx >= layer.width || ly >= layer.height) return false;
        const img = layer.ctx.getImageData(0, 0, layer.width, layer.height);
        const rust = this._rustBackend ? this._rustBackend() : null;
        if (rust && typeof rust.objectSelect === 'function') {
            const res = await rust.objectSelect(img.data, layer.width, layer.height, lx, ly, options);
            if (res && res.success && res.mask) {
                this.lastVisionProvider = res.provider || 'Rust Object Select';
                this.applyMaskAsSelection(res.mask, layer);
                this.notifyStatus(`Object selected · ${this.lastVisionProvider}`);
                return true;
            }
        }
        // Fallback: magic wand tolerance + feather
        this.magicWandSelect(docX, docY, options.tolerance || 42, true);
        return true;
    }

    async refineActiveMaskGuided(radius = 6, eps = 0.002) {
        const layer = this.getActiveLayer();
        if (!layer || !layer.ctx || !layer.hasMask || !layer.maskCtx) return false;
        const rust = this._rustBackend ? this._rustBackend() : null;
        if (!rust || typeof rust.refineGuidedMatte !== 'function') return false;
        const rgba = layer.ctx.getImageData(0, 0, layer.width, layer.height).data;
        const mImg = layer.maskCtx.getImageData(0, 0, layer.width, layer.height);
        const alpha = new Uint8Array(layer.width * layer.height);
        for (let i = 0; i < alpha.length; i++) alpha[i] = mImg.data[i * 4 + 3];
        const res = await rust.refineGuidedMatte(rgba, alpha, layer.width, layer.height, radius, eps);
        if (!res || !res.success || !res.mask) return false;
        for (let i = 0; i < res.mask.length; i++) {
            mImg.data[i * 4] = 255;
            mImg.data[i * 4 + 1] = 255;
            mImg.data[i * 4 + 2] = 255;
            mImg.data[i * 4 + 3] = res.mask[i];
        }
        layer.maskCtx.putImageData(mImg, 0, 0);
        this.recordHistory('Refine Mask (Guided Matte)');
        this.render();
        this.notifyUI();
        return true;
    }

    static createHeadless(width = 800, height = 600) {
        const dummyCanvas = createMockCanvas(width, height);
        const dummyOverlay = createMockCanvas(width, height);
        const eng = new CompositorEngine(dummyCanvas, dummyOverlay);
        eng.isHeadless = true;
        eng.newCanvas(width, height, 'transparent');
        eng.width = width;
        eng.height = height;
        return eng;
    }
}

CompositorEngine.createMockCanvas = createMockCanvas;

if (typeof module !== 'undefined') {
    module.exports = CompositorEngine;
}

