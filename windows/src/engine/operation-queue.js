/**
 * Per-document serialized async operation queue.
 *
 * Ensures raster operations (brush strokes, gradients, filters, selections)
 * execute in strict order for a single document, cannot mutate another tab
 * after tab switch/close, and can be awaited (`flush()`) before Save or Close.
 */
(function (root) {
    let nextDocId = 1;

    class DocumentOperationQueue {
        constructor(docId = nextDocId++) {
            this.docId = docId;
            this._tail = Promise.resolve();
            this._opSeq = 0;
            this._pending = 0;
            this._generation = 0;
            this._closed = false;
        }

        get pendingCount() {
            return this._pending;
        }

        get isClosed() {
            return this._closed;
        }

        /**
         * Enqueues an async operation tagged with `(docId, layerId, baseRevision, opId)`.
         * `task` receives `{ docId, opId, generation, isStale }`.
         */
        enqueue(meta, task) {
            if (this._closed) {
                return Promise.resolve({ skipped: true, reason: 'closed' });
            }
            const opId = ++this._opSeq;
            const generation = this._generation;
            const docId = this.docId;
            const isStale = () => this._closed || this._generation !== generation;

            this._pending++;
            const run = this._tail.then(async () => {
                if (isStale()) {
                    return { skipped: true, reason: 'cancelled', docId, opId };
                }
                return await task({
                    docId,
                    opId,
                    generation,
                    layerId: meta?.layerId ?? null,
                    baseRevision: meta?.baseRevision ?? null,
                    label: meta?.label ?? 'Operation',
                    isStale
                });
            }).finally(() => {
                this._pending = Math.max(0, this._pending - 1);
            });

            // Keep chain alive even if an individual task rejects.
            this._tail = run.catch(() => {});
            return run;
        }

        /**
         * Waits for all currently queued operations to finish (used before Save / Tab switch).
         */
        async flush() {
            await this._tail;
        }

        /**
         * Invalidates any pending or in-flight operations without throwing.
         */
        cancelAll() {
            this._generation++;
        }

        /**
         * Permanently closes this document's queue (on tab close).
         */
        close() {
            this._closed = true;
            this._generation++;
        }
    }

    root.DocumentOperationQueue = DocumentOperationQueue;
    root.CompositorEngineModules = root.CompositorEngineModules || {};
    root.CompositorEngineModules.DocumentOperationQueue = DocumentOperationQueue;
    if (typeof module !== 'undefined') {
        module.exports = DocumentOperationQueue;
    }
})(typeof globalThis !== 'undefined' ? globalThis : this);
