/**
 * TransformInspector — Live X / Y / W / H / Rotation / Flip inspector synced with
 * the active layer (matching upstream `TransformInspector.swift`).
 */
(function (root) {
    function readLayerTransform(layer) {
        if (!layer) return null;
        return {
            x: Math.round(Number(layer.x) || 0),
            y: Math.round(Number(layer.y) || 0),
            width: Math.max(1, Math.round(Number(layer.width) || (layer.canvas ? layer.canvas.width : 1))),
            height: Math.max(1, Math.round(Number(layer.height) || (layer.canvas ? layer.canvas.height : 1))),
            rotation: Math.round(((Number(layer.rotation) || 0) * 180) / Math.PI * 10) / 10,
            flipX: Boolean(layer.flipX),
            flipY: Boolean(layer.flipY)
        };
    }

    function applyTransformEdit(engine, patch, { lockAspect = true } = {}) {
        if (!engine || typeof engine.getActiveLayer !== 'function') return false;
        const layer = engine.getActiveLayer();
        if (!layer || layer.isGroup) return false;

        const curW = Math.max(1, layer.width || (layer.canvas ? layer.canvas.width : 1));
        const curH = Math.max(1, layer.height || (layer.canvas ? layer.canvas.height : 1));
        const aspect = curW / curH;

        let changed = false;
        if (patch.x !== undefined && Number.isFinite(Number(patch.x))) {
            layer.x = Math.round(Number(patch.x));
            changed = true;
        }
        if (patch.y !== undefined && Number.isFinite(Number(patch.y))) {
            layer.y = Math.round(Number(patch.y));
            changed = true;
        }
        if (patch.rotation !== undefined && Number.isFinite(Number(patch.rotation))) {
            layer.rotation = (Number(patch.rotation) * Math.PI) / 180;
            changed = true;
        }
        if (patch.flipX !== undefined) {
            layer.flipX = Boolean(patch.flipX);
            changed = true;
        }
        if (patch.flipY !== undefined) {
            layer.flipY = Boolean(patch.flipY);
            changed = true;
        }

        let targetW = null;
        let targetH = null;
        if (patch.width !== undefined && Number.isFinite(Number(patch.width))) {
            targetW = Math.max(1, Math.min(32768, Math.round(Number(patch.width))));
            targetH = lockAspect ? Math.max(1, Math.round(targetW / aspect)) : curH;
        } else if (patch.height !== undefined && Number.isFinite(Number(patch.height))) {
            targetH = Math.max(1, Math.min(32768, Math.round(Number(patch.height))));
            targetW = lockAspect ? Math.max(1, Math.round(targetH * aspect)) : curW;
        }

        if (targetW !== null && targetH !== null && (targetW !== curW || targetH !== curH)) {
            if (layer.canvas && layer.ctx && typeof document !== 'undefined') {
                const tmp = document.createElement('canvas');
                tmp.width = targetW;
                tmp.height = targetH;
                const tctx = tmp.getContext('2d');
                tctx.imageSmoothingEnabled = true;
                tctx.imageSmoothingQuality = 'high';
                tctx.drawImage(layer.canvas, 0, 0, targetW, targetH);
                layer.canvas.width = targetW;
                layer.canvas.height = targetH;
                layer.ctx.clearRect(0, 0, targetW, targetH);
                layer.ctx.drawImage(tmp, 0, 0);
            }
            layer.width = targetW;
            layer.height = targetH;
            if (layer.tiles) layer.tiles = null;
            changed = true;
        }

        if (changed) {
            if (typeof engine.recordHistory === 'function') engine.recordHistory('Transform Layer');
            if (typeof engine.render === 'function') engine.render();
            if (typeof engine.renderOverlay === 'function') engine.renderOverlay();
            if (typeof engine.notifyUI === 'function') engine.notifyUI();
        }
        return changed;
    }

    const TransformInspector = {
        readLayerTransform,
        applyTransformEdit
    };

    root.TransformInspector = TransformInspector;
    if (typeof module !== 'undefined') module.exports = TransformInspector;
})(globalThis);
