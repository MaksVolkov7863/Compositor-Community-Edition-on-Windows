/**
 * CameraRawScopes — Fast RGB Histogram & Luma Waveform scope analyzer and canvas renderer
 * for live Camera Raw adjustments (matching upstream `CameraRawScopePerformanceTests.swift`).
 */
(function (root) {
    /**
     * Computes 256-bin R, G, B, and Luma histograms from an RGBA8 buffer.
     * Supports `stride` subsampling on large images for sub-2ms live UI refresh.
     */
    function computeHistogram(rgba, { maxSamples = 65536 } = {}) {
        const r = new Uint32Array(256);
        const g = new Uint32Array(256);
        const b = new Uint32Array(256);
        const luma = new Uint32Array(256);
        if (!rgba || rgba.length < 4) return { r, g, b, luma, total: 0, peak: 1 };

        const totalPixels = Math.floor(rgba.length / 4);
        const step = Math.max(1, Math.floor(totalPixels / Math.max(1, maxSamples)));
        let total = 0;

        for (let p = 0; p < totalPixels; p += step) {
            const o = p * 4;
            if (rgba[o + 3] === 0) continue;
            const rv = rgba[o];
            const gv = rgba[o + 1];
            const bv = rgba[o + 2];
            r[rv]++;
            g[gv]++;
            b[bv]++;
            const lv = Math.min(255, (77 * rv + 150 * gv + 29 * bv) >> 8);
            luma[lv]++;
            total++;
        }

        let peak = 1;
        for (let i = 1; i < 255; i++) {
            if (r[i] > peak) peak = r[i];
            if (g[i] > peak) peak = g[i];
            if (b[i] > peak) peak = b[i];
        }
        return { r, g, b, luma, total, peak };
    }

    /**
     * Computes a compact Luma Waveform matrix (`cols x rows`) for broadcast-style exposure inspection.
     */
    function computeWaveform(rgba, width, height, { cols = 64, rows = 32 } = {}) {
        const bins = new Uint32Array(cols * rows);
        if (!rgba || width <= 0 || height <= 0) return { bins, cols, rows, peak: 1 };
        const stepX = Math.max(1, Math.floor(width / (cols * 2)));
        const stepY = Math.max(1, Math.floor(height / (rows * 2)));
        let peak = 1;
        for (let y = 0; y < height; y += stepY) {
            for (let x = 0; x < width; x += stepX) {
                const o = (y * width + x) * 4;
                if (rgba[o + 3] === 0) continue;
                const lv = (77 * rgba[o] + 150 * rgba[o + 1] + 29 * rgba[o + 2]) >> 8;
                const col = Math.min(cols - 1, Math.floor((x * cols) / width));
                const row = Math.min(rows - 1, Math.floor((lv * rows) / 256));
                const idx = row * cols + col;
                bins[idx]++;
                if (bins[idx] > peak) peak = bins[idx];
            }
        }
        return { bins, cols, rows, peak };
    }

    function drawHistogram(canvas, hist) {
        if (!canvas || !hist) return;
        const ctx = canvas.getContext('2d');
        if (!ctx) return;
        const w = canvas.width;
        const h = canvas.height;
        ctx.clearRect(0, 0, w, h);
        ctx.fillStyle = '#121318';
        ctx.fillRect(0, 0, w, h);

        // Subtle gridlines at 25%, 50%, 75%
        ctx.strokeStyle = 'rgba(255,255,255,0.08)';
        ctx.lineWidth = 1;
        for (const frac of [0.25, 0.5, 0.75]) {
            const x = Math.round(w * frac) + 0.5;
            ctx.beginPath();
            ctx.moveTo(x, 0);
            ctx.lineTo(x, h);
            ctx.stroke();
        }

        const drawChannel = (arr, color) => {
            ctx.fillStyle = color;
            ctx.beginPath();
            ctx.moveTo(0, h);
            for (let i = 0; i < 256; i++) {
                const x = (i / 255) * w;
                const y = h - Math.min(1, arr[i] / hist.peak) * (h - 4);
                ctx.lineTo(x, y);
            }
            ctx.lineTo(w, h);
            ctx.closePath();
            ctx.fill();
        };

        ctx.globalCompositeOperation = 'lighter';
        drawChannel(hist.r, 'rgba(235, 72, 72, 0.55)');
        drawChannel(hist.g, 'rgba(72, 220, 110, 0.55)');
        drawChannel(hist.b, 'rgba(72, 136, 245, 0.55)');
        ctx.globalCompositeOperation = 'source-over';
    }

    function drawWaveform(canvas, wf) {
        if (!canvas || !wf) return;
        const ctx = canvas.getContext('2d');
        if (!ctx) return;
        const w = canvas.width;
        const h = canvas.height;
        ctx.clearRect(0, 0, w, h);
        ctx.fillStyle = '#121318';
        ctx.fillRect(0, 0, w, h);
        const cw = w / wf.cols;
        const ch = h / wf.rows;
        for (let r = 0; r < wf.rows; r++) {
            const y = h - (r + 1) * ch;
            for (let c = 0; c < wf.cols; c++) {
                const v = wf.bins[r * wf.cols + c];
                if (v === 0) continue;
                const alpha = Math.min(1, Math.pow(v / wf.peak, 0.55));
                ctx.fillStyle = `rgba(110, 231, 183, ${alpha.toFixed(3)})`;
                ctx.fillRect(c * cw, y, cw + 0.5, ch + 0.5);
            }
        }
    }

    const CameraRawScopes = {
        computeHistogram,
        computeWaveform,
        drawHistogram,
        drawWaveform
    };

    root.CameraRawScopes = CameraRawScopes;
    if (typeof module !== 'undefined') module.exports = CameraRawScopes;
})(globalThis);
