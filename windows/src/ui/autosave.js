/**
 * Recovery copies of unsaved documents. Every minute a document with new unsaved work is
 * written to the application's own recovery folder, never over the user's file. The copies are
 * removed when the document is saved or closed and when the program closes normally, so finding
 * some at start means the last run ended badly: they are offered then.
 */
(function (root) {
    const INTERVAL = 60 * 1000;
    // Not in the middle of drawing: wait for a pause, but not forever
    const IDLE = 2000;
    const RETRY = 3000;
    const PATIENCE = 3 * 60 * 1000;

    function create({ tabs, store, backend, notify = () => {}, now = Date.now, idle = () => Infinity, encode = encodeCanvas }) {
        const written = new Map(); // tab id -> the revision its copy holds
        const encoded = new Map(); // tab id + layer -> { key, png }
        let running = null;
        let warned = false;
        let waiting = null; // since when a copy is overdue

        const nameOf = tab => `tab-${tab.id}`;

        // Encodes what changed since the last copy off the main thread. PNGs of untouched layers are reused.
        async function encodeLayers(tab) {
            const ready = new Map();
            const step = tab.revision.step;
            for (const layer of tab.state.layers) {
                const kept = step?.layers.find(l => l.id === layer.id);
                for (const [canvas, source, tiles, part] of [
                    [layer.canvas, layer.pixelSource, kept?.tiles, 'image'],
                    [layer.hasMask ? layer.maskCanvas : null, layer.maskPixelSource, kept?.maskTiles, 'mask']
                ]) {
                    if (!canvas || layer.isGroup) continue;
                    const id = `${tab.id}/${layer.id}/${part}`;
                    const key = source ? [source.image || source.tiles] : tiles || [];
                    const old = encoded.get(id);
                    if (old && key.length && old.key.length === key.length && old.key.every((k, i) => k === key[i])) {
                        ready.set(canvas, old.png);
                        continue;
                    }
                    const png = await encode(canvas, source, part === 'mask');
                    encoded.set(id, { key, png });
                    ready.set(canvas, png);
                }
            }
            return ready;
        }

        async function write(tab) {
            const ready = await encodeLayers(tab);
            // Edited or closed while the pictures were being encoded: the next round takes it
            if (!tabs.holds(tab)) return false;
            const { manifest, assets } = store.buildCompPayload(store.projectOf(tab.state), { encoded: ready });
            const res = await backend.save(nameOf(tab), tab.title, manifest, assets,
                { filePath: tab.filePath || null, writtenHere: !!tab.writtenHere });
            if (!res?.success) throw new Error(res?.error || 'unknown error');
            written.set(tab.id, tab.revision);
            return true;
        }

        async function sweep() {
            const dirty = new Set(tabs.unsaved().map(tab => tab.id));
            for (const id of [...written.keys()]) {
                if (dirty.has(id)) continue;
                written.delete(id);
                for (const key of [...encoded.keys()]) if (key.startsWith(`${id}/`)) encoded.delete(key);
                await backend.discard(null, `tab-${id}`);
            }
        }

        async function run(force) {
            await sweep();
            let complete = true;
            for (const tab of tabs.unsaved()) {
                const last = written.get(tab.id);
                if (last && last.step === tab.revision.step && last.panel === tab.revision.panel) continue;
                if (!force) {
                    const pause = idle();
                    waiting ??= now();
                    if (pause === 0 || (pause < IDLE && now() - waiting < PATIENCE)) return 'busy';
                }
                waiting = null;
                try {
                    complete = await write(tab) && complete;
                    warned = false;
                } catch (error) {
                    complete = false;
                    if (!warned) notify(`Couldn't write a recovery copy: ${error?.message || error}`);
                    warned = true;
                }
            }
            // Saved or closed while its copy was being written
            await sweep();
            return complete;
        }

        // One at a time, in order
        function queue(work) {
            const next = (running ? running.catch(() => {}) : Promise.resolve()).then(work);
            running = next;
            const done = () => { if (running === next) running = null; };
            next.then(done, done);
            return next;
        }

        const autosave = {
            /** Writes the copies that are out of date. True when every unsaved document has one. */
            tick(force = false) { return queue(() => run(force)); },

            /** Drops copies of documents that were saved or closed. */
            sweep() { return queue(sweep).catch(error => console.error('Autosave:', error)); },

            start() {
                const loop = (delay) => setTimeout(async () => {
                    const started = now();
                    const result = await autosave.tick().catch(error => console.error('Autosave:', error));
                    if (result === 'busy') return loop(RETRY);
                    // A huge document must not keep the computer busy: at most 1/20 of the time
                    loop(Math.max(INTERVAL, (now() - started) * 20));
                }, delay);
                loop(INTERVAL);
            },

            /** Offers copies a run that ended badly left behind. */
            async offer(ask = askRecovery) {
                const found = await backend.list();
                if (!found?.length) return 0;
                const answer = await ask(found);
                if (answer === 'later') return 0;
                let restored = 0;
                const taken = [];
                const files = new Set();
                for (const item of found) {
                    if (answer === 'restore') {
                        try {
                            const res = await backend.load(item.session, item.id);
                            if (!res?.success) throw new Error(res?.error || 'unknown error');
                            const project = await store.reconstructFromManifest(res.manifest, res.assets);
                            // Save goes back to the document's own file. The backend names it only if it is
                            // still there and nobody wrote to it since. The newest copy gets it.
                            const file = item.filePath && !files.has(item.filePath) ? item.filePath : null;
                            if (file) files.add(file);
                            await tabs.openRecovered(
                                file ? item.title : `${item.title.replace(/( \(recovered\))+$/, '')} (recovered)`,
                                project, file, file ? item.writtenHere : false);
                            restored++;
                        } catch (error) {
                            // Its file stays, to be tried again
                            notify(`Couldn't restore ${item.title}: ${error?.message || error}`);
                            continue;
                        }
                    }
                    taken.push(item);
                }
                // The old copies go only once the restored documents have new ones
                if (answer === 'discard' || await autosave.tick(true)) {
                    for (const item of taken) await backend.discard(item.session, item.id);
                }
                return restored;
            }
        };
        return autosave;
    }

    function encodeCanvas(canvas, source, isMask) {
        const surface = LayerSource.toEncode(canvas, source, isMask, (w, h) => {
            const next = document.createElement('canvas');
            next.width = w;
            next.height = h;
            return next;
        });
        if (typeof surface === 'string') return surface;
        return new Promise((resolve, reject) => surface.toBlob(blob => {
            if (!blob) return reject(new Error('the picture is too large to encode'));
            const reader = new FileReader();
            reader.onload = () => resolve(reader.result.slice(reader.result.indexOf(',') + 1));
            reader.onerror = () => reject(reader.error);
            reader.readAsDataURL(blob);
        }, 'image/png'));
    }

    // 'restore' | 'discard' | 'later'
    function askRecovery(found) {
        const modal = document.getElementById('modalRecovery');
        const list = document.getElementById('recoveryList');
        list.textContent = '';
        for (const item of found) {
            const row = document.createElement('li');
            row.textContent = `${item.title} — ${new Date(item.savedAt).toLocaleString()}`;
            list.appendChild(row);
        }
        modal.classList.add('active');
        document.getElementById('recoveryRestore').focus();
        return new Promise(resolve => {
            const finish = (answer) => {
                window.removeEventListener('keydown', onKey, true);
                modal.classList.remove('active');
                resolve(answer);
            };
            const onKey = (e) => {
                e.stopPropagation();
                if (e.key === 'Escape') { e.preventDefault(); finish('later'); }
            };
            window.addEventListener('keydown', onKey, true);
            document.getElementById('recoveryRestore').onclick = () => finish('restore');
            document.getElementById('recoveryDiscard').onclick = () => finish('discard');
            document.getElementById('recoveryLater').onclick = () => finish('later');
        });
    }

    root.Autosave = { create };
    if (typeof module !== 'undefined') module.exports = root.Autosave;
})(globalThis);
