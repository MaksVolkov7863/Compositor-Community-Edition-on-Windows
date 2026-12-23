/**
 * CMYKProofing — CMYK Soft Proof, Gamut Warning, ICC Profile selection,
 * CMYK PSD profile adoption, and CMYK JPEG/TIFF/PDF export helper.
 */
(function (root) {
    const DEFAULT_PROFILE_ID = 'builtin:generic-cmyk';
    const DEFAULT_PROFILE_NAME = 'Generic CMYK Profile';

    function createState() {
        return {
            proofColors: false,
            gamutWarning: false,
            profileId: DEFAULT_PROFILE_ID,
            profileName: DEFAULT_PROFILE_NAME,
            profiles: [{
                id: DEFAULT_PROFILE_ID,
                name: DEFAULT_PROFILE_NAME,
                path: null,
                builtin: true
            }]
        };
    }

    function setProfiles(state, profiles) {
        if (!Array.isArray(profiles) || profiles.length === 0) return state;
        state.profiles = profiles.slice();
        const exists = state.profiles.some(p => p.id === state.profileId || p.name === state.profileName);
        if (!exists) {
            state.profileId = state.profiles[0].id;
            state.profileName = state.profiles[0].name;
        }
        return state;
    }

    function selectProfile(state, idOrName) {
        if (!idOrName) return false;
        const q = String(idOrName).toLowerCase();
        const hit = (state.profiles || []).find(
            p => String(p.id).toLowerCase() === q || String(p.name).toLowerCase() === q
        );
        if (hit) {
            state.profileId = hit.id;
            state.profileName = hit.name;
            return true;
        }
        // Keep unknown embedded profile name (e.g., from an opened CMYK PSD)
        state.profileId = String(idOrName);
        state.profileName = String(idOrName);
        return true;
    }

    /**
     * Adopts an opened CMYK PSD's profile so proofing and CMYK export target the same inks.
     */
    function adoptFromOpenedPsd(state, psd) {
        if (!psd || psd.colorMode !== 4) return false;
        const name = psd.cmykProfileName || DEFAULT_PROFILE_NAME;
        return selectProfile(state, name);
    }

    function buildExportOptions(format, { rgba, width, height, dpi = 300, quality = 92, profileId = DEFAULT_PROFILE_ID, defaultPath = null }) {
        const fmt = String(format || 'tiff').toLowerCase();
        if (!['tiff', 'jpeg', 'pdf'].includes(fmt)) {
            throw new Error(`Unsupported CMYK export format: ${format}`);
        }
        return {
            format: fmt,
            rgba,
            width,
            height,
            dpi: Math.max(1, Math.round(dpi || 300)),
            quality: Math.max(1, Math.min(100, Math.round(quality || 92))),
            profileId: profileId || DEFAULT_PROFILE_ID,
            defaultPath
        };
    }

    const CMYKProofing = {
        DEFAULT_PROFILE_ID,
        DEFAULT_PROFILE_NAME,
        createState,
        setProfiles,
        selectProfile,
        adoptFromOpenedPsd,
        buildExportOptions
    };

    root.CMYKProofing = CMYKProofing;
    if (typeof module !== 'undefined') module.exports = CMYKProofing;
})(globalThis);
