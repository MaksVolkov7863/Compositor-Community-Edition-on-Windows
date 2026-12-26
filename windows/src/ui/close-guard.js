/**
 * Asks about unsaved documents before the window closes. The native side holds the close
 * request (title bar button, Alt+F4, taskbar) until this answers.
 */
(function (root) {
    let running = false;

    // 'save' | 'discard' | 'cancel'
    function ask(title) {
        const modal = document.getElementById('modalUnsaved');
        document.getElementById('unsavedMessage').textContent = `Save changes to "${title}" before closing?`;
        modal.classList.add('active');
        document.getElementById('unsavedSave').focus();
        return new Promise(resolve => {
            const finish = (answer) => {
                window.removeEventListener('keydown', onKey, true);
                modal.classList.remove('active');
                resolve(answer);
            };
            // The dialog owns the keyboard: Escape cancels, nothing reaches the editor behind it
            const onKey = (e) => {
                e.stopPropagation();
                if (e.key === 'Escape') { e.preventDefault(); finish('cancel'); }
            };
            window.addEventListener('keydown', onKey, true);
            document.getElementById('unsavedSave').onclick = () => finish('save');
            document.getElementById('unsavedDiscard').onclick = () => finish('discard');
            document.getElementById('unsavedCancel').onclick = () => finish('cancel');
        });
    }

    /** Resolves true when every document is saved or knowingly discarded. */
    async function mayClose({ tabs, save, flush, askUser = ask }) {
        if (running) return false;
        running = true;
        try {
            await flush?.();
            for (const tab of tabs.dirtyTabs()) {
                tabs.select(tab.id);
                const answer = await askUser(tab.title);
                if (answer === 'discard') continue;
                if (answer !== 'save' || !(await save())) return false;
            }
            return true;
        } finally {
            running = false;
        }
    }

    root.CloseGuard = { ask, mayClose };
    if (typeof module !== 'undefined') module.exports = root.CloseGuard;
})(globalThis);
