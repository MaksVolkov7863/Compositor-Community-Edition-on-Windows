/**
 * NumericScrub — Click-and-drag scrubbing on numeric field labels/inputs
 * (Shift = 10x step, Alt = 0.1x precision, double-click = reset default),
 * matching upstream `NumericScrub.swift`.
 */
(function (root) {
    function computeScrubValue({ startValue, deltaX, step = 1, min = -Infinity, max = Infinity, shiftKey = false, altKey = false, pixelsPerStep = 2 }) {
        const baseStep = Number(step) > 0 ? Number(step) : 1;
        const mult = shiftKey ? 10 : (altKey ? 0.1 : 1);
        const steps = deltaX / Math.max(1, pixelsPerStep);
        let next = (Number(startValue) || 0) + steps * baseStep * mult;
        if (Number.isFinite(min)) next = Math.max(min, next);
        if (Number.isFinite(max)) next = Math.min(max, next);
        // Round to sensible precision based on effective step
        const effStep = baseStep * mult;
        const decimals = effStep < 1 ? Math.min(4, Math.ceil(-Math.log10(effStep))) : 0;
        const factor = Math.pow(10, decimals);
        return Math.round(next * factor) / factor;
    }

    function attach(labelEl, inputEl, options = {}) {
        if (!labelEl || !inputEl || labelEl.dataset?.scrubBound) return () => {};
        if (labelEl.dataset) labelEl.dataset.scrubBound = '1';
        labelEl.style.cursor = 'ew-resize';
        labelEl.style.userSelect = 'none';

        const readBounds = () => ({
            min: inputEl.min !== '' ? parseFloat(inputEl.min) : (options.min ?? -Infinity),
            max: inputEl.max !== '' ? parseFloat(inputEl.max) : (options.max ?? Infinity),
            step: inputEl.step && inputEl.step !== 'any' ? parseFloat(inputEl.step) : (options.step ?? 1)
        });

        const dispatch = (val) => {
            inputEl.value = String(val);
            inputEl.dispatchEvent(new Event('input', { bubbles: true }));
            inputEl.dispatchEvent(new Event('change', { bubbles: true }));
            if (typeof options.onScrub === 'function') options.onScrub(val);
        };

        const onMouseDown = (e) => {
            if (e.button !== 0) return;
            e.preventDefault();
            const startX = e.clientX;
            const startValue = parseFloat(inputEl.value) || 0;
            const bounds = readBounds();
            const onMove = (me) => {
                const next = computeScrubValue({
                    startValue,
                    deltaX: me.clientX - startX,
                    step: bounds.step,
                    min: bounds.min,
                    max: bounds.max,
                    shiftKey: me.shiftKey,
                    altKey: me.altKey,
                    pixelsPerStep: options.pixelsPerStep || 2
                });
                dispatch(next);
            };
            const onUp = () => {
                window.removeEventListener('mousemove', onMove);
                window.removeEventListener('mouseup', onUp);
            };
            window.addEventListener('mousemove', onMove);
            window.addEventListener('mouseup', onUp);
        };

        const onDblClick = () => {
            const def = options.defaultValue !== undefined
                ? options.defaultValue
                : (inputEl.defaultValue !== '' ? parseFloat(inputEl.defaultValue) : 0);
            if (Number.isFinite(def)) dispatch(def);
        };

        labelEl.addEventListener('mousedown', onMouseDown);
        labelEl.addEventListener('dblclick', onDblClick);
        return () => {
            labelEl.removeEventListener('mousedown', onMouseDown);
            labelEl.removeEventListener('dblclick', onDblClick);
        };
    }

    function autoAttach(rootEl = null) {
        const scope = rootEl || (typeof document !== 'undefined' ? document : null);
        if (!scope || typeof scope.querySelectorAll !== 'function') return 0;
        let bound = 0;
        scope.querySelectorAll('.form-row').forEach(row => {
            const label = row.querySelector('.form-label');
            const num = row.querySelector('input[type="number"], input[type="range"]');
            if (label && num && !label.dataset?.scrubBound) {
                attach(label, num);
                bound += 1;
            }
        });
        scope.querySelectorAll('[data-scrub-target]').forEach(label => {
            const target = document.getElementById(label.getAttribute('data-scrub-target'));
            if (target && !label.dataset?.scrubBound) {
                attach(label, target);
                bound += 1;
            }
        });
        return bound;
    }

    const NumericScrub = {
        computeScrubValue,
        attach,
        autoAttach
    };

    root.NumericScrub = NumericScrub;
    if (typeof module !== 'undefined') module.exports = NumericScrub;
})(globalThis);
