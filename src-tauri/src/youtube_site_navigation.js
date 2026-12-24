// Leanback handles normal television navigation. Aster exits from the TV root
// or the account selector. Google's web consent keeps its own directional controls.
(() => {
    const youtube = location.hostname === "www.youtube.com" || location.hostname === "youtube.com";
    const tv = youtube && /^\/tv\/?$/.test(location.pathname);
    const consent = location.hostname === "consent.youtube.com" || location.hostname === "consent.google.com";
    if (!tv && !consent) return;

    const controls = 'button, a[href], input:not([type="hidden"]), select, textarea, [role="button"], [tabindex]:not([tabindex="-1"])';
    const modal = 'dialog[open], [role="dialog"], [aria-modal="true"]';
    const consentFrame = 'iframe[src^="https://consent.google.com/"], iframe[src^="https://consent.youtube.com/"]';
    const directions = { ArrowUp: [0, -1], ArrowDown: [0, 1], ArrowLeft: [-1, 0], ArrowRight: [1, 0] };

    if (tv || consent) {
        const style = document.createElement("style");
        style.textContent = "html[data-aster-hide-pointer], html[data-aster-hide-pointer] * { cursor: none !important; }";
        let hidden = true;
        const apply = () => {
            const root = document.documentElement;
            if (!root) return;
            if (!style.isConnected) root.append(style);
            if (root.hasAttribute("data-aster-hide-pointer") !== hidden)
                root.toggleAttribute("data-aster-hide-pointer", hidden);
        };
        // The same rest as Aster's own pages (MOUSE_IDLE_MS in input.ts): a mouse left alone loses its pointer.
        const rest = 2500;
        let idle = 0;
        let nudged = 0, nudgedAt = 0;
        const reset = () => { clearTimeout(idle); nudged = 0; hidden = true; apply(); };
        const watch = new MutationObserver(apply);
        function start() {
            if (!document.documentElement) return;
            watch.disconnect();
            watch.observe(document.documentElement, { childList: true, attributes: true, attributeFilter: ["data-aster-hide-pointer"] });
            apply();
        }
        if (document.documentElement) start();
        else new MutationObserver((_, observer) => {
            if (document.documentElement) { observer.disconnect(); start(); }
        }).observe(document, { childList: true });
        // The pad reaches the page as keys. Page changes inside the TV app, the player going full screen and the
        // viewer coming back must never bring back a pointer the mouse did not ask for.
        for (const event of ["keydown", "pageshow", "aster-viewer-show", "hashchange", "popstate", "focus"]) addEventListener(event, reset, true);
        document.addEventListener?.("fullscreenchange", reset, true);
        document.addEventListener?.("visibilitychange", reset, true);
        // The native viewer reuses the page. Its show event only reaches the top document.
        const hideConsentPointer = "aster-youtube-hide-consent-pointer";
        if (tv && window === window.top) {
            const resetConsent = () => {
                for (const frame of document.querySelectorAll(consentFrame)) {
                    frame.contentWindow?.postMessage(hideConsentPointer, new URL(frame.src).origin);
                }
            };
            addEventListener("aster-viewer-show", resetConsent, true);
            addEventListener("keydown", resetConsent, true);
        } else if (consent && window !== window.top) {
            addEventListener("message", event => {
                if (event.source !== window.top || event.data !== hideConsentPointer) return;
                if (event.origin === "https://www.youtube.com" || event.origin === "https://youtube.com") reset();
            });
        }
        addEventListener("pointermove", event => {
            if (!event.isTrusted || event.pointerType !== "mouse") return;
            const travelled = Math.abs(event.movementX || 0) + Math.abs(event.movementY || 0);
            if (!travelled) return;
            if (hidden) {
                // A mouse nudged on the sofa is not someone reaching for it: a few pixels in a short while are needed.
                const now = Date.now();
                if (now - nudgedAt > 400) nudged = 0;
                nudgedAt = now;
                nudged += travelled;
                if (nudged < 4) return;
                nudged = 0;
                hidden = false;
                apply();
            }
            clearTimeout(idle);
            idle = setTimeout(() => { hidden = true; apply(); }, rest);
        }, { capture: true, passive: true });
    }

    function visible(node) {
        if (!node || node.closest('[hidden], [inert], [aria-hidden="true"]')) return false;
        const bounds = node.getBoundingClientRect();
        const style = getComputedStyle(node);
        return bounds.width > 2 && bounds.height > 2 && style.visibility === "visible" && Number(style.opacity) > 0;
    }

    function onScreen(node) {
        if (!visible(node)) return false;
        const bounds = node.getBoundingClientRect();
        return bounds.right > 0 && bounds.bottom > 0 && bounds.left < innerWidth && bounds.top < innerHeight;
    }

    function position(node) {
        const bounds = node.getBoundingClientRect();
        return [bounds.x + bounds.width / 2, bounds.y + bounds.height / 2];
    }

    function moveWithin(scope, active, dx, dy) {
        const candidates = Array.from(scope.querySelectorAll(controls)).filter(node =>
            visible(node) && !node.matches(':disabled, [aria-disabled="true"]'));
        if (!candidates.length) return;
        let next = candidates[0];
        if (scope.contains(active) && candidates.includes(active)) {
            const [x, y] = position(active);
            let best = Infinity;
            next = undefined;
            for (const candidate of candidates) {
                if (candidate === active) continue;
                const [cx, cy] = position(candidate);
                const forward = dx * (cx - x) + dy * (cy - y);
                if (forward < 2) continue;
                const across = Math.abs(dx * (cy - y) + dy * (cx - x));
                const score = forward + 2.4 * across;
                if (score < best) { next = candidate; best = score; }
            }
        }
        next?.focus();
    }

    addEventListener("keydown", (event) => {
        const active = document.activeElement;
        const dialog = Array.from(document.querySelectorAll(modal)).findLast(onScreen);
        const frame = Array.from((dialog ?? document).querySelectorAll(consentFrame)).findLast(onScreen);
        const webDialog = dialog && !dialog.querySelector("yt-focus-container, yt-button-container, ytlr-button, [hybridnavfocusable]");
        const scope = webDialog ? dialog : consent ? document : null;
        const direction = directions[event.key];
        if ((direction || event.key === "Enter") && frame && active !== frame) {
            event.preventDefault();
            event.stopImmediatePropagation();
            frame.focus();
            return;
        }
        // A TV renderer already implements the four directions. The web consent
        // modal and Google's dedicated consent page use ordinary HTML controls.
        if (direction && scope) {
            if (scope.contains(active) && active?.matches('input, textarea, select, [contenteditable="true"]')) return;
            event.preventDefault();
            event.stopImmediatePropagation();
            moveWithin(scope, active, ...direction);
            return;
        }
        if (event.key === "Enter" && scope && !scope.contains(active)) {
            event.preventDefault();
            event.stopImmediatePropagation();
            if (frame) frame.focus();
            else moveWithin(scope, active, 0, 1);
            return;
        }
        if (event.key !== "Escape" || event.repeat || !tv || window !== window.top || frame || document.fullscreenElement ||
            active?.closest('input,textarea,[contenteditable="true"]') || !window.chrome?.webview) return;
        if (!["", "#", "#/", "#/feed/home"].includes(location.hash.split("?")[0])) return;

        const accountSelector = "ytlr-account-selector";
        const chooser = active === document.body
            ? Array.from(document.querySelectorAll(accountSelector)).findLast(onScreen)
            : active?.closest(accountSelector);
        const choosingAccount = onScreen(chooser) && (!dialog || dialog === chooser || dialog.contains(chooser));
        const home = "ytlr-welcome-immersive-value-prop,ytlr-surface-page";
        const atHome = !chooser && !dialog && !active?.closest("yt-unified-overlay-stage,ytlr-guide-response") &&
            (active?.closest(home) || (active === document.body && Array.from(document.querySelectorAll(home)).some(onScreen)));
        if (!choosingAccount && !atHome) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        window.chrome.webview.postMessage("aster-youtube-exit");
    }, { capture: true });
})();
