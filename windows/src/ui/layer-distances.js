/**
 * LayerDistances — Alt-hover distance measurement between the active layer and either
 * a hovered target layer or the canvas edges (matching upstream `LayerDistances.swift`
 * and `LayerDistancesTests.swift`).
 */
(function (root) {
    function rectOfLayer(layer) {
        if (!layer) return null;
        const x = Number(layer.x) || 0;
        const y = Number(layer.y) || 0;
        const width = Math.max(0, Number(layer.width) || (layer.canvas ? layer.canvas.width : 0) || 0);
        const height = Math.max(0, Number(layer.height) || (layer.canvas ? layer.canvas.height : 0) || 0);
        return {
            x,
            y,
            width,
            height,
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
            cx: x + width / 2,
            cy: y + height / 2
        };
    }

    function normalizeRect(r) {
        if (!r) return null;
        const x = Number(r.x !== undefined ? r.x : r.left) || 0;
        const y = Number(r.y !== undefined ? r.y : r.top) || 0;
        const width = Math.max(0, Number(r.width !== undefined ? r.width : (r.right - x)) || 0);
        const height = Math.max(0, Number(r.height !== undefined ? r.height : (r.bottom - y)) || 0);
        return {
            x,
            y,
            width,
            height,
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
            cx: x + width / 2,
            cy: y + height / 2
        };
    }

    /**
     * Computes measurement segments between `source` and `target` (or the canvas bounds
     * when `target` is null or identical to `source`).
     * Each segment has `{ axis: 'h'|'v', x1, y1, x2, y2, distance, label, kind }`.
     */
    function computeDistances(sourceRect, targetRect, canvasSize) {
        const src = normalizeRect(sourceRect);
        if (!src || src.width <= 0 || src.height <= 0) return { segments: [], source: null, target: null };

        const canvasRect = canvasSize
            ? normalizeRect({ x: 0, y: 0, width: canvasSize.width, height: canvasSize.height })
            : null;
        const tgt = targetRect ? normalizeRect(targetRect) : canvasRect;
        if (!tgt) return { segments: [], source: src, target: null };

        const segments = [];
        const addSeg = (axis, x1, y1, x2, y2, kind) => {
            const dist = Math.round(axis === 'h' ? Math.abs(x2 - x1) : Math.abs(y2 - y1));
            if (dist <= 0) return;
            segments.push({
                axis,
                x1,
                y1,
                x2,
                y2,
                distance: dist,
                label: `${dist}px`,
                kind
            });
        };

        const srcInsideTgt =
            src.left >= tgt.left &&
            src.right <= tgt.right &&
            src.top >= tgt.top &&
            src.bottom <= tgt.bottom;

        const tgtInsideSrc =
            tgt.left >= src.left &&
            tgt.right <= src.right &&
            tgt.top >= src.top &&
            tgt.bottom <= src.bottom;

        if (srcInsideTgt) {
            addSeg('h', tgt.left, src.cy, src.left, src.cy, 'inset-left');
            addSeg('h', src.right, src.cy, tgt.right, src.cy, 'inset-right');
            addSeg('v', src.cx, tgt.top, src.cx, src.top, 'inset-top');
            addSeg('v', src.cx, src.bottom, src.cx, tgt.bottom, 'inset-bottom');
        } else if (tgtInsideSrc) {
            addSeg('h', src.left, tgt.cy, tgt.left, tgt.cy, 'inset-left');
            addSeg('h', tgt.right, tgt.cy, src.right, tgt.cy, 'inset-right');
            addSeg('v', tgt.cx, src.top, tgt.cx, tgt.top, 'inset-top');
            addSeg('v', tgt.cx, tgt.bottom, tgt.cx, src.bottom, 'inset-bottom');
        } else {
            // Horizontal gap or overlap offset
            if (src.right <= tgt.left) {
                const midY = (Math.max(src.top, tgt.top) + Math.min(src.bottom, tgt.bottom)) / 2;
                const y = Number.isFinite(midY) && Math.max(src.top, tgt.top) <= Math.min(src.bottom, tgt.bottom)
                    ? midY
                    : src.cy;
                addSeg('h', src.right, y, tgt.left, y, 'gap-h');
            } else if (tgt.right <= src.left) {
                const midY = (Math.max(src.top, tgt.top) + Math.min(src.bottom, tgt.bottom)) / 2;
                const y = Number.isFinite(midY) && Math.max(src.top, tgt.top) <= Math.min(src.bottom, tgt.bottom)
                    ? midY
                    : src.cy;
                addSeg('h', tgt.right, y, src.left, y, 'gap-h');
            } else {
                // Overlapping horizontally — report edge delta
                const leftGap = Math.abs(src.left - tgt.left);
                const rightGap = Math.abs(src.right - tgt.right);
                if (leftGap > 0) addSeg('h', Math.min(src.left, tgt.left), src.cy, Math.max(src.left, tgt.left), src.cy, 'edge-left');
                if (rightGap > 0) addSeg('h', Math.min(src.right, tgt.right), src.cy, Math.max(src.right, tgt.right), src.cy, 'edge-right');
            }

            // Vertical gap or overlap offset
            if (src.bottom <= tgt.top) {
                const midX = (Math.max(src.left, tgt.left) + Math.min(src.right, tgt.right)) / 2;
                const x = Number.isFinite(midX) && Math.max(src.left, tgt.left) <= Math.min(src.right, tgt.right)
                    ? midX
                    : src.cx;
                addSeg('v', x, src.bottom, x, tgt.top, 'gap-v');
            } else if (tgt.bottom <= src.top) {
                const midX = (Math.max(src.left, tgt.left) + Math.min(src.right, tgt.right)) / 2;
                const x = Number.isFinite(midX) && Math.max(src.left, tgt.left) <= Math.min(src.right, tgt.right)
                    ? midX
                    : src.cx;
                addSeg('v', x, tgt.bottom, x, src.top, 'gap-v');
            } else {
                const topGap = Math.abs(src.top - tgt.top);
                const bottomGap = Math.abs(src.bottom - tgt.bottom);
                if (topGap > 0) addSeg('v', src.cx, Math.min(src.top, tgt.top), src.cx, Math.max(src.top, tgt.top), 'edge-top');
                if (bottomGap > 0) addSeg('v', src.cx, Math.min(src.bottom, tgt.bottom), src.cx, Math.max(src.bottom, tgt.bottom), 'edge-bottom');
            }
        }

        return { segments, source: src, target: tgt };
    }

    /**
     * Finds the topmost visible non-active layer under `(docX, docY)`.
     */
    function hitTestHoverLayer(layers, activeLayerId, docX, docY) {
        if (!Array.isArray(layers)) return null;
        for (let i = layers.length - 1; i >= 0; i--) {
            const l = layers[i];
            if (!l || l.id === activeLayerId || l.visible === false || l.isGroup) continue;
            const r = rectOfLayer(l);
            if (!r) continue;
            if (docX >= r.left && docX <= r.right && docY >= r.top && docY <= r.bottom) {
                return l;
            }
        }
        return null;
    }

    function drawDistances(ctx, measurement, zoom = 1) {
        if (!ctx || !measurement || !measurement.segments || measurement.segments.length === 0) return;
        const invZoom = 1 / Math.max(0.1, zoom || 1);
        ctx.save();
        ctx.strokeStyle = '#ff3b7f';
        ctx.fillStyle = '#ff3b7f';
        ctx.lineWidth = Math.max(1, 1.25 * invZoom);

        if (measurement.target) {
            ctx.save();
            ctx.setLineDash([4 * invZoom, 3 * invZoom]);
            ctx.strokeRect(
                measurement.target.left,
                measurement.target.top,
                measurement.target.width,
                measurement.target.height
            );
            ctx.restore();
        }

        const fontSize = Math.max(10, Math.round(11 * invZoom));
        ctx.font = `600 ${fontSize}px "Segoe UI", sans-serif`;
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';

        for (const seg of measurement.segments) {
            ctx.beginPath();
            ctx.moveTo(seg.x1, seg.y1);
            ctx.lineTo(seg.x2, seg.y2);
            ctx.stroke();

            // End caps
            const cap = 4 * invZoom;
            ctx.beginPath();
            if (seg.axis === 'h') {
                ctx.moveTo(seg.x1, seg.y1 - cap);
                ctx.lineTo(seg.x1, seg.y1 + cap);
                ctx.moveTo(seg.x2, seg.y2 - cap);
                ctx.lineTo(seg.x2, seg.y2 + cap);
            } else {
                ctx.moveTo(seg.x1 - cap, seg.y1);
                ctx.lineTo(seg.x1 + cap, seg.y1);
                ctx.moveTo(seg.x2 - cap, seg.y2);
                ctx.lineTo(seg.x2 + cap, seg.y2);
            }
            ctx.stroke();

            const mx = (seg.x1 + seg.x2) / 2;
            const my = (seg.y1 + seg.y2) / 2;
            const padX = 4 * invZoom;
            const padY = 2 * invZoom;
            const textW = typeof ctx.measureText === 'function'
                ? ctx.measureText(seg.label).width
                : seg.label.length * fontSize * 0.6;
            const boxW = textW + padX * 2;
            const boxH = fontSize + padY * 2;
            ctx.fillStyle = '#ff3b7f';
            ctx.fillRect(mx - boxW / 2, my - boxH / 2, boxW, boxH);
            ctx.fillStyle = '#ffffff';
            ctx.fillText(seg.label, mx, my);
        }
        ctx.restore();
    }

    const LayerDistances = {
        rectOfLayer,
        computeDistances,
        hitTestHoverLayer,
        drawDistances
    };

    root.LayerDistances = LayerDistances;
    if (typeof module !== 'undefined') module.exports = LayerDistances;
})(globalThis);
