/**
 * SampleRingOverlay — Eyedropper zoomed color-ring loupe showing a pixel grid,
 * upper half = previous foreground color, lower half = sampled color, and HEX label
 * (matching upstream `SampleRingOverlay.swift`).
 */
(function (root) {
    function rgbToHex(r, g, b) {
        const toHex = (n) => Math.max(0, Math.min(255, Math.round(n || 0))).toString(16).padStart(2, '0');
        return `#${toHex(r)}${toHex(g)}${toHex(b)}`.toUpperCase();
    }

    function sampleGridFromContext(ctx, width, height, docX, docY, radius = 5) {
        if (!ctx || typeof ctx.getImageData !== 'function') return null;
        const cx = Math.floor(docX);
        const cy = Math.floor(docY);
        const size = radius * 2 + 1;
        const pixels = new Uint8ClampedArray(size * size * 4);
        const startX = cx - radius;
        const startY = cy - radius;

        const rx0 = Math.max(0, startX);
        const ry0 = Math.max(0, startY);
        const rx1 = Math.min(width, startX + size);
        const ry1 = Math.min(height, startY + size);

        if (rx1 > rx0 && ry1 > ry0) {
            const img = ctx.getImageData(rx0, ry0, rx1 - rx0, ry1 - ry0);
            for (let y = ry0; y < ry1; y++) {
                for (let x = rx0; x < rx1; x++) {
                    const srcOff = ((y - ry0) * (rx1 - rx0) + (x - rx0)) * 4;
                    const dstOff = ((y - startY) * size + (x - startX)) * 4;
                    pixels[dstOff] = img.data[srcOff];
                    pixels[dstOff + 1] = img.data[srcOff + 1];
                    pixels[dstOff + 2] = img.data[srcOff + 2];
                    pixels[dstOff + 3] = img.data[srcOff + 3];
                }
            }
        }
        const centerOff = (radius * size + radius) * 4;
        const r = pixels[centerOff];
        const g = pixels[centerOff + 1];
        const b = pixels[centerOff + 2];
        const a = pixels[centerOff + 3];
        return {
            cx,
            cy,
            radius,
            size,
            pixels,
            centerColor: { r, g, b, a, hex: rgbToHex(r, g, b) }
        };
    }

    function drawSampleRing(ctx, sample, { previousColor = '#000000', zoom = 1 } = {}) {
        if (!ctx || !sample || !sample.pixels) return;
        const invZoom = 1 / Math.max(0.1, zoom || 1);
        const outerR = 46 * invZoom;
        const innerR = 35 * invZoom;
        const cx = sample.cx + 0.5;
        const cy = sample.cy + 0.5;
        const cellSize = (innerR * 2) / sample.size;

        ctx.save();

        // Clip interior to inner circle and render zoomed pixel grid
        ctx.save();
        ctx.beginPath();
        ctx.arc(cx, cy, innerR, 0, Math.PI * 2);
        ctx.clip();

        // Checkerboard backdrop for transparent pixels
        ctx.fillStyle = '#d0d0d0';
        ctx.fillRect(cx - innerR, cy - innerR, innerR * 2, innerR * 2);

        const topLeftX = cx - innerR;
        const topLeftY = cy - innerR;
        for (let gy = 0; gy < sample.size; gy++) {
            for (let gx = 0; gx < sample.size; gx++) {
                const off = (gy * sample.size + gx) * 4;
                const a = sample.pixels[off + 3] / 255;
                if (a > 0) {
                    ctx.fillStyle = `rgba(${sample.pixels[off]},${sample.pixels[off + 1]},${sample.pixels[off + 2]},${a.toFixed(3)})`;
                    ctx.fillRect(topLeftX + gx * cellSize, topLeftY + gy * cellSize, cellSize + 0.25 * invZoom, cellSize + 0.25 * invZoom);
                }
            }
        }

        // Center pixel highlight reticle
        const midX = topLeftX + sample.radius * cellSize;
        const midY = topLeftY + sample.radius * cellSize;
        ctx.strokeStyle = '#000000';
        ctx.lineWidth = Math.max(1, 1.5 * invZoom);
        ctx.strokeRect(midX, midY, cellSize, cellSize);
        ctx.strokeStyle = '#ffffff';
        ctx.lineWidth = Math.max(0.75, 0.8 * invZoom);
        ctx.strokeRect(midX + invZoom * 0.5, midY + invZoom * 0.5, cellSize - invZoom, cellSize - invZoom);
        ctx.restore();

        // Dual comparison ring: top semicircle = sampled color, bottom semicircle = previous color
        const ringMidR = (innerR + outerR) / 2;
        const ringWidth = outerR - innerR;
        ctx.lineWidth = ringWidth;

        ctx.beginPath();
        ctx.arc(cx, cy, ringMidR, Math.PI, Math.PI * 2);
        ctx.strokeStyle = sample.centerColor.hex;
        ctx.stroke();

        ctx.beginPath();
        ctx.arc(cx, cy, ringMidR, 0, Math.PI);
        ctx.strokeStyle = previousColor || '#000000';
        ctx.stroke();

        // Crisp outer/inner borders
        ctx.lineWidth = Math.max(1, 1.2 * invZoom);
        ctx.strokeStyle = 'rgba(0,0,0,0.85)';
        ctx.beginPath();
        ctx.arc(cx, cy, outerR, 0, Math.PI * 2);
        ctx.stroke();
        ctx.beginPath();
        ctx.arc(cx, cy, innerR, 0, Math.PI * 2);
        ctx.stroke();

        // HEX pill beneath ring
        const fontSize = Math.max(10, Math.round(11 * invZoom));
        ctx.font = `600 ${fontSize}px Consolas, monospace`;
        const label = sample.centerColor.hex;
        const pillW = Math.max(62 * invZoom, (label.length * fontSize * 0.65) + 10 * invZoom);
        const pillH = fontSize + 6 * invZoom;
        const pillY = cy + outerR + 6 * invZoom;
        ctx.fillStyle = 'rgba(20, 20, 24, 0.88)';
        ctx.fillRect(cx - pillW / 2, pillY, pillW, pillH);
        ctx.fillStyle = '#ffffff';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText(label, cx, pillY + pillH / 2);

        ctx.restore();
    }

    const SampleRingOverlay = {
        rgbToHex,
        sampleGridFromContext,
        drawSampleRing
    };

    root.SampleRingOverlay = SampleRingOverlay;
    if (typeof module !== 'undefined') module.exports = SampleRingOverlay;
})(globalThis);
