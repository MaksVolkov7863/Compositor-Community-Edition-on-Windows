/**
 * PerspectiveCropTool — Interactive 4-corner Perspective Crop tool with projective 3x3 grid,
 * corner drag hit-testing, convexity validation, output dimensions calculation, and JS/Rust
 * rectification (matching upstream `PerspectiveCropTests.swift`).
 */
(function (root) {
    function createQuad(width, height, insetFrac = 0.1) {
        const w = Math.max(2, Number(width) || 100);
        const h = Math.max(2, Number(height) || 100);
        const ix = Math.round(w * insetFrac);
        const iy = Math.round(h * insetFrac);
        return [
            { x: ix, y: iy },
            { x: w - ix, y: iy },
            { x: w - ix, y: h - iy },
            { x: ix, y: h - iy }
        ];
    }

    function isConvex(corners) {
        if (!Array.isArray(corners) || corners.length !== 4) return false;
        let sign = 0;
        for (let i = 0; i < 4; i++) {
            const a = corners[i];
            const b = corners[(i + 1) % 4];
            const c = corners[(i + 2) % 4];
            const cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
            if (Math.abs(cross) < 1e-2) return false;
            const cur = cross < 0 ? -1 : 1;
            if (sign === 0) sign = cur;
            else if (cur !== sign) return false;
        }
        return true;
    }

    function homographyFromUnitSquare(c) {
        const sx = c[0].x - c[1].x + c[2].x - c[3].x;
        const sy = c[0].y - c[1].y + c[2].y - c[3].y;
        let g = 0;
        let h = 0;
        if (Math.abs(sx) > 1e-9 || Math.abs(sy) > 1e-9) {
            const dx1 = c[1].x - c[2].x;
            const dx2 = c[3].x - c[2].x;
            const dy1 = c[1].y - c[2].y;
            const dy2 = c[3].y - c[2].y;
            const den = dx1 * dy2 - dx2 * dy1;
            if (Math.abs(den) > 1e-12) {
                g = (sx * dy2 - dx2 * sy) / den;
                h = (dx1 * sy - sx * dy1) / den;
            }
        }
        return {
            a: c[1].x - c[0].x + g * c[1].x,
            b: c[3].x - c[0].x + h * c[3].x,
            x0: c[0].x,
            d: c[1].y - c[0].y + g * c[1].y,
            e: c[3].y - c[0].y + h * c[3].y,
            y0: c[0].y,
            g,
            h
        };
    }

    function mapPoint(H, u, v) {
        const w = H.g * u + H.h * v + 1;
        return {
            x: (H.a * u + H.b * v + H.x0) / w,
            y: (H.d * u + H.e * v + H.y0) / w
        };
    }

    function estimateOutputSize(corners) {
        const dist = (a, b) => Math.hypot(b.x - a.x, b.y - a.y);
        const w = Math.max(1, Math.round(Math.max(dist(corners[0], corners[1]), dist(corners[3], corners[2]))));
        const h = Math.max(1, Math.round(Math.max(dist(corners[0], corners[3]), dist(corners[1], corners[2]))));
        return { width: w, height: h };
    }

    function hitTestCorner(corners, docX, docY, threshold = 14) {
        if (!Array.isArray(corners)) return -1;
        let best = -1;
        let bestDist = threshold;
        for (let i = 0; i < corners.length; i++) {
            const d = Math.hypot(docX - corners[i].x, docY - corners[i].y);
            if (d <= bestDist) {
                bestDist = d;
                best = i;
            }
        }
        return best;
    }

    function rectifyRgbaJS(src, srcW, srcH, corners, outW, outH) {
        const out = new Uint8ClampedArray(outW * outH * 4);
        if (!isConvex(corners)) return out;
        const H = homographyFromUnitSquare(corners);
        for (let y = 0; y < outH; y++) {
            const v = (y + 0.5) / outH;
            for (let x = 0; x < outW; x++) {
                const u = (x + 0.5) / outW;
                const p = mapPoint(H, u, v);
                const sx = p.x - 0.5;
                const sy = p.y - 0.5;
                if (sx < -0.5 || sy < -0.5 || sx > srcW - 0.5 || sy > srcH - 0.5) continue;
                const x0 = Math.max(0, Math.min(srcW - 1, Math.floor(sx)));
                const y0 = Math.max(0, Math.min(srcH - 1, Math.floor(sy)));
                const x1 = Math.min(srcW - 1, x0 + 1);
                const y1 = Math.min(srcH - 1, y0 + 1);
                const fx = Math.max(0, Math.min(1, sx - x0));
                const fy = Math.max(0, Math.min(1, sy - y0));
                const i00 = (y0 * srcW + x0) * 4;
                const i10 = (y0 * srcW + x1) * 4;
                const i01 = (y1 * srcW + x0) * 4;
                const i11 = (y1 * srcW + x1) * 4;
                const w00 = (1 - fx) * (1 - fy);
                const w10 = fx * (1 - fy);
                const w01 = (1 - fx) * fy;
                const w11 = fx * fy;
                const o = (y * outW + x) * 4;
                for (let c = 0; c < 4; c++) {
                    out[o + c] = Math.round(
                        src[i00 + c] * w00 + src[i10 + c] * w10 + src[i01 + c] * w01 + src[i11 + c] * w11
                    );
                }
            }
        }
        return out;
    }

    function drawOverlay(ctx, corners, { zoom = 1, activeCorner = -1, width = 0, height = 0 } = {}) {
        if (!ctx || !Array.isArray(corners) || corners.length !== 4) return;
        const invZoom = 1 / Math.max(0.1, zoom || 1);
        const valid = isConvex(corners);
        ctx.save();

        // Dim outside quad via even-odd fill
        if (width > 0 && height > 0) {
            ctx.fillStyle = 'rgba(0, 0, 0, 0.5)';
            ctx.beginPath();
            ctx.rect(0, 0, width, height);
            ctx.moveTo(corners[0].x, corners[0].y);
            ctx.lineTo(corners[1].x, corners[1].y);
            ctx.lineTo(corners[2].x, corners[2].y);
            ctx.lineTo(corners[3].x, corners[3].y);
            ctx.closePath();
            ctx.fill('evenodd');
        }

        // Projective 3x3 grid
        if (valid) {
            const H = homographyFromUnitSquare(corners);
            ctx.strokeStyle = 'rgba(255, 255, 255, 0.45)';
            ctx.lineWidth = Math.max(1, invZoom);
            ctx.beginPath();
            for (const t of [1 / 3, 2 / 3]) {
                const p0 = mapPoint(H, t, 0);
                const p1 = mapPoint(H, t, 1);
                ctx.moveTo(p0.x, p0.y);
                ctx.lineTo(p1.x, p1.y);
                const q0 = mapPoint(H, 0, t);
                const q1 = mapPoint(H, 1, t);
                ctx.moveTo(q0.x, q0.y);
                ctx.lineTo(q1.x, q1.y);
            }
            ctx.stroke();
        }

        // Quad outline
        ctx.strokeStyle = valid ? '#38bdf8' : '#ef4444';
        ctx.lineWidth = Math.max(1.5, 1.8 * invZoom);
        ctx.beginPath();
        ctx.moveTo(corners[0].x, corners[0].y);
        for (let i = 1; i < 4; i++) ctx.lineTo(corners[i].x, corners[i].y);
        ctx.closePath();
        ctx.stroke();

        // Corner handles
        const r = Math.max(5, 6 * invZoom);
        for (let i = 0; i < 4; i++) {
            ctx.fillStyle = i === activeCorner ? '#38bdf8' : '#ffffff';
            ctx.strokeStyle = '#0f172a';
            ctx.lineWidth = Math.max(1, 1.5 * invZoom);
            ctx.beginPath();
            ctx.arc(corners[i].x, corners[i].y, r, 0, Math.PI * 2);
            ctx.fill();
            ctx.stroke();
        }
        ctx.restore();
    }

    const PerspectiveCropTool = {
        createQuad,
        isConvex,
        homographyFromUnitSquare,
        mapPoint,
        estimateOutputSize,
        hitTestCorner,
        rectifyRgbaJS,
        drawOverlay
    };

    root.PerspectiveCropTool = PerspectiveCropTool;
    if (typeof module !== 'undefined') module.exports = PerspectiveCropTool;
})(globalThis);
