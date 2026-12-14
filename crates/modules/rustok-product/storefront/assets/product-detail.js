// Product visual adapter for the native photo dialog, portable-link clipboard
// action, and progressive information tabs. Never changes buyer or Cart state.
const galleries = new WeakMap();

const inlineGalleries = new WeakSet();

function enhanceInlineGallery(root) {
    if (inlineGalleries.has(root)) return;
    const rail = root.querySelector("[data-product-gallery-rail]");
    const controls = root.querySelector("[data-product-gallery-inline-controls]");
    if (!rail || !controls) return;
    const previous = controls.querySelector("[data-product-gallery-inline-prev]");
    const next = controls.querySelector("[data-product-gallery-inline-next]");
    const status = controls.querySelector("[data-product-gallery-inline-position]");
    const radios = Array.from(rail.querySelectorAll("input[data-product-gallery-radio]"));
    if (!previous || !next || radios.length < 2) return;

    function reveal(radio) {
        const label = radio.labels?.[0];
        if (!label || !rail.contains(label)) return;
        const outer = rail.getBoundingClientRect();
        const inner = label.getBoundingClientRect();
        const left = outer.left + rail.clientLeft;
        const top = outer.top + rail.clientTop;
        const right = left + rail.clientWidth;
        const bottom = top + rail.clientHeight;
        // Adjust only this scroll container: scrollIntoView could also move
        // the storefront document. Physical deltas work for RTL scrollLeft.
        if (inner.left < left) rail.scrollLeft += inner.left - left;
        else if (inner.right > right) rail.scrollLeft += inner.right - right;
        if (inner.top < top) rail.scrollTop += inner.top - top;
        else if (inner.bottom > bottom) rail.scrollTop += inner.bottom - bottom;
    }

    function move(step) {
        const current = radios.findIndex((radio) => radio.checked);
        const origin = current < 0 ? (step > 0 ? radios.length - 1 : 0) : current;
        const target = radios[(origin + step + radios.length) % radios.length];
        // The visible inline photo is the native radio projection. Keep
        // existing buyer/lightbox handoffs without creating selection state.
        target.click();
    }

    function announce(radio) {
        const position = radio.nextElementSibling?.dataset.productGalleryPosition;
        if (status && position && status.textContent !== position) status.textContent = position;
    }

    previous.addEventListener("click", () => move(-1));
    next.addEventListener("click", () => move(1));
    rail.addEventListener("change", (event) => {
        if (!radios.includes(event.target) || !event.target.checked) return;
        reveal(event.target);
        announce(event.target);
    });
    inlineGalleries.add(root);
    const active = radios.find((radio) => radio.checked);
    if (active) announce(active);
    controls.hidden = false;
    if (active) reveal(active);
}

function enhance(root) {
    if (galleries.has(root)) return galleries.get(root);
    const dialog = root.querySelector("[data-product-gallery-lightbox]");
    if (!(dialog instanceof HTMLDialogElement) || typeof dialog.showModal !== "function") return null;

    const frames = Array.from(root.querySelectorAll("[data-product-gallery-frame]"));
    const image = dialog.querySelector("[data-lightbox-image]");
    const viewport = dialog.querySelector("[data-lightbox-viewport]");
    const zoomButton = dialog.querySelector("[data-lightbox-zoom]");
    const status = dialog.querySelector("[data-lightbox-position]");
    const counter = dialog.querySelector("[data-lightbox-counter]");
    const close = dialog.querySelector("[data-lightbox-close]");
    const original = dialog.querySelector("[data-lightbox-original]");
    const originalShell = original?.parentElement;
    if (!frames.length || !image || !viewport || !zoomButton || !status || !close) return null;

    let selected = 0;
    let opener = null;
    let zoomed = false;
    let swipe = null;

    function setZoom(value) {
        swipe = null;
        zoomed = value;
        viewport.dataset.zoomed = String(value);
        zoomButton.setAttribute("aria-pressed", String(value));
        viewport.tabIndex = value ? 0 : -1;
        if (value) {
            viewport.setAttribute("role", "region");
            viewport.setAttribute("aria-label", image.dataset.lightboxPanLabel || "");
            // Center the doubled canvas. An RTL scrollport grows toward the left.
            const direction = getComputedStyle(viewport).direction === "rtl" ? -1 : 1;
            viewport.scrollLeft = direction * (viewport.scrollWidth - viewport.clientWidth) / 2;
            viewport.scrollTop = (viewport.scrollHeight - viewport.clientHeight) / 2;
        } else {
            viewport.removeAttribute("role");
            viewport.removeAttribute("aria-label");
            viewport.scrollLeft = 0;
            viewport.scrollTop = 0;
            if (dialog.open && document.activeElement === viewport) zoomButton.focus({ preventScroll: true });
        }
    }

    function select(index) {
        const next = (index + frames.length) % frames.length;
        const frame = frames[next];
        const photo = frame.querySelector("img");
        const src = photo?.getAttribute("src");
        if (!src) return false;

        setZoom(false);
        image.alt = photo.alt;
        image.setAttribute("src", src);
        status.textContent = frame.dataset.productGalleryPosition ?? "";
        if (counter) counter.textContent = frame.dataset.productGalleryCounter ?? "";
        const href = frame.querySelector("[data-product-gallery-open]")?.getAttribute("href");
        if (original && originalShell) {
            if (href) original.setAttribute("href", href);
            else original.removeAttribute("href");
            originalShell.hidden = !href;
        }
        selected = next;
        return true;
    }

    function navigateHorizontally(direction) {
        const rtl = getComputedStyle(dialog).direction === "rtl";
        select(selected + (rtl ? -direction : direction));
    }

    if (frames.length > 1) {
        // Touch-only, scoped to the photo. Native vertical scrolling and pinch
        // remain available; zoomed photos keep their ordinary two-axis pan.
        viewport.addEventListener("pointerdown", (event) => {
            if (event.pointerType !== "touch" || !dialog.open || zoomed) return;
            if (!event.isPrimary || event.button !== 0 || swipe) {
                swipe = null;
                return;
            }
            swipe = { id: event.pointerId, x: event.clientX, y: event.clientY };
        });
        viewport.addEventListener("pointerup", (event) => {
            if (event.pointerId !== swipe?.id) return;
            const start = swipe;
            swipe = null;
            if (!dialog.open || zoomed || event.pointerType !== "touch" || !event.isPrimary) return;
            const dx = event.clientX - start.x;
            const dy = event.clientY - start.y;
            if (Math.abs(dx) >= 48 && Math.abs(dx) > 1.5 * Math.abs(dy)) {
                navigateHorizontally(dx < 0 ? 1 : -1);
            }
        });
        // A second finger anywhere in this modal cancels the stage gesture,
        // including when the second finger lands on the header or controls.
        dialog.addEventListener("pointerdown", (event) => {
            if (event.pointerType === "touch" && swipe && swipe.id !== event.pointerId) swipe = null;
        });
        const cancelSwipe = (event) => {
            if (event.pointerId === swipe?.id) swipe = null;
        };
        viewport.addEventListener("pointercancel", cancelSwipe);
        viewport.addEventListener("lostpointercapture", cancelSwipe);
    }

    const controls = {
        open(link) {
            const index = frames.indexOf(link.closest("[data-product-gallery-frame]"));
            if (index < 0 || dialog.open || !select(index)) return false;
            try {
                dialog.showModal();
            } catch {
                return false;
            }
            opener = link;
            close.focus();
            return true;
        },
    };

    dialog.addEventListener("click", (event) => {
        const button = event.target instanceof Element
            ? event.target.closest("[data-lightbox-close], [data-lightbox-prev], [data-lightbox-next], [data-lightbox-zoom]")
            : null;
        if (!button || !dialog.contains(button)) return;
        if (button.hasAttribute("data-lightbox-close")) dialog.close();
        if (button.hasAttribute("data-lightbox-prev")) select(selected - 1);
        if (button.hasAttribute("data-lightbox-next")) select(selected + 1);
        if (button === zoomButton) setZoom(!zoomed);
    });
    dialog.addEventListener("keydown", (event) => {
        // Keep native keyboard panning when the zoomable scrollport holds focus.
        if (zoomed && viewport.contains(event.target)) return;
        if (frames.length < 2 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
            || (event.key !== "ArrowLeft" && event.key !== "ArrowRight")) return;
        event.preventDefault();
        navigateHorizontally(event.key === "ArrowRight" ? 1 : -1);
    });
    function syncSelectedPhoto(event) {
        // Manual gallery selection and the existing SKU owner both use the
        // same native radio. This does not dispatch buyer/Cart mutations.
        const radio = event.target;
        if (!dialog.open || !(radio instanceof HTMLInputElement)
            || radio.type !== "radio" || !radio.checked) return;
        const next = frames.indexOf(radio.nextElementSibling);
        if (next >= 0 && (next !== selected || zoomed)) select(next);
    }
    // The SKU owner can click an already checked radio; that still resets zoom.
    root.addEventListener("click", syncSelectedPhoto);
    root.addEventListener("change", syncSelectedPhoto);
    if (frames.length === 1) {
        const singlePhotoSku = new MutationObserver(() => {
            if (dialog.open && zoomed) setZoom(false);
        });
        singlePhotoSku.observe(root, { attributes: true, attributeFilter: ["data-product-gallery-sku"] });
    }

    dialog.addEventListener("close", () => {
        setZoom(false);
        if (opener?.isConnected && opener.getClientRects().length) {
            opener.focus({ preventScroll: true });
        } else {
            // Another scoped owner (such as the active SKU) may have hidden the opener.
            root.querySelector("input[type=radio]:checked")?.focus({ preventScroll: true });
        }
        opener = null;
        image.removeAttribute("src");
    });

    for (const link of root.querySelectorAll("[data-product-gallery-open]")) {
        const label = root.dataset.productGalleryLabel;
        if (label) {
            const alt = link.querySelector("img")?.alt.trim();
            link.setAttribute("aria-label", alt ? `${label}: ${alt}` : label);
            link.title = label;
        }
        link.setAttribute("aria-haspopup", "dialog");
        link.setAttribute("aria-controls", dialog.id);
    }
    galleries.set(root, controls);
    return controls;
}

const shares = new WeakMap();
const uuidShape = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;

function publicProductUrl(root) {
    const href = root.dataset.productShareHref;
    if (!href?.startsWith("/") || href.startsWith("//")) return null;

    try {
        const url = new URL(href, window.location.origin);
        if (url.origin !== window.location.origin || url.hash || url.username || url.password) return null;
        const product = url.searchParams.getAll("product_id");
        const variant = url.searchParams.getAll("variant_id");
        if (product.length !== 1 || variant.length > 1 || !uuidShape.test(product[0])
            || (variant.length && !uuidShape.test(variant[0]))) return null;
        if (product[0] !== root.closest("[data-product-detail-id]")?.dataset.productDetailId
            || Array.from(url.searchParams.keys()).some((key) => key !== "product_id" && key !== "variant_id")) return null;
        return url.href;
    } catch {
        return null;
    }
}

function enhanceShare(root) {
    if (shares.has(root)) return shares.get(root);
    const direct = root.querySelector("[data-product-share-direct]");
    const directShell = root.querySelector("[data-product-share-direct-shell]");
    const buttonShell = root.querySelector("[data-product-share-copy-shell]");
    const button = root.querySelector("[data-product-share-copy]");
    const status = root.querySelector("[data-product-share-status]");
    const fallback = root.querySelector("[data-product-share-fallback]");
    const input = root.querySelector("[data-product-share-input]");
    if (!direct || !directShell || !buttonShell || !button || !status || !fallback || !input || !publicProductUrl(root)) return null;

    let ticket = 0;
    let lastGeneration = root.dataset.productShareGeneration;
    function clearFeedback() {
        status.textContent = "";
        fallback.hidden = true;
        input.value = "";
    }
    const controls = {
        async copy() {
            const url = publicProductUrl(root);
            if (!url) return;

            const current = ++ticket;
            const generation = root.dataset.productShareGeneration;
            lastGeneration = generation;
            const feedbackCurrent = () => root.isConnected && current === ticket
                && generation === root.dataset.productShareGeneration && url === publicProductUrl(root);
            clearFeedback();
            try {
                if (typeof navigator.clipboard?.writeText !== "function") throw new Error("Clipboard unavailable");
                await navigator.clipboard.writeText(url);
                if (feedbackCurrent()) status.textContent = root.dataset.productShareCopied ?? "";
            } catch {
                if (!feedbackCurrent()) return;
                status.textContent = root.dataset.productShareManualMessage ?? "";
                input.value = url;
                fallback.hidden = false;
                // Do not steal focus if the shopper moved on while the system prompt was open.
                if (document.activeElement === button) {
                    input.focus();
                    input.select();
                }
            }
        },
    };
    shares.set(root, controls);
    const directFocused = document.activeElement === direct;
    buttonShell.hidden = false;
    directShell.hidden = true;
    if (directFocused) button.focus();

    const change = new MutationObserver(() => {
        if (lastGeneration !== root.dataset.productShareGeneration) {
            lastGeneration = root.dataset.productShareGeneration;
            clearFeedback();
        }
    });
    change.observe(root, { attributes: true, attributeFilter: ["data-product-share-generation"] });
    return controls;
}

const detailTabRoots = "[data-product-detail-tabs]";
const detailTabs = new WeakMap();

function enhanceDetailTabs(root) {
    if (detailTabs.has(root)) return detailTabs.get(root);
    const list = root.querySelector("[data-product-detail-tab-list]");
    const tabs = Array.from(list?.querySelectorAll("[data-product-detail-tab]") ?? []);
    const panels = Array.from(root.querySelectorAll("[data-product-detail-tab-panel]"));
    if (!list || tabs.length !== 2 || panels.length !== 2) return null;

    const pairs = tabs.map((tab) => [
        tab,
        panels.find((panel) => panel.id === tab.dataset.productDetailTab),
    ]);
    if (pairs.some(([tab, panel]) => !tab.id || !panel || !panel.id)
        || pairs[0][1] === pairs[1][1]) return null;

    function activate(index, focus = false) {
        pairs.forEach(([tab, panel], tabIndex) => {
            const active = tabIndex === index;
            tab.tabIndex = active ? 0 : -1;
            tab.setAttribute("aria-selected", String(active));
            panel.hidden = !active;
            panel.tabIndex = active ? 0 : -1;
        });
        if (focus) tabs[index].focus();
    }

    function syncHash(initial = false) {
        let fragment = "";
        try {
            fragment = decodeURIComponent(window.location.hash.slice(1));
        } catch {
            // Invalid escapes never become a selector or trigger a panel change.
        }
        const index = pairs.findIndex(([, panel]) => fragment === panel.id);
        if (index < 0) {
            if (initial) activate(Math.max(0, tabs.indexOf(document.activeElement)));
            return;
        }
        const panel = pairs[index][1];
        const shouldScroll = initial || panel.hidden;
        activate(index);
        if (shouldScroll) panel.scrollIntoView({ block: "start" });
    }

    const controls = {
        click(tab) {
            const index = tabs.indexOf(tab);
            if (index < 0) return false;
            activate(index, true);
            return true;
        },
        syncHash,
    };
    detailTabs.set(root, controls);

    list.setAttribute("role", "tablist");
    list.setAttribute("aria-orientation", "horizontal");
    pairs.forEach(([tab, panel]) => {
        tab.setAttribute("role", "tab");
        tab.setAttribute("aria-controls", panel.id);
        panel.setAttribute("role", "tabpanel");
        panel.setAttribute("aria-labelledby", tab.id);
    });
    list.addEventListener("keydown", (event) => {
        if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
            || !(event.target instanceof Element)) return;
        const index = tabs.indexOf(event.target.closest("[data-product-detail-tab]"));
        if (index < 0) return;
        const rtl = getComputedStyle(list).direction === "rtl";
        switch (event.key) {
            case "ArrowLeft":
            case "ArrowRight": {
                event.preventDefault();
                const step = (event.key === "ArrowRight") !== rtl ? 1 : -1;
                activate((index + step + tabs.length) % tabs.length, true);
                break;
            }
            case "Home":
            case "End":
                event.preventDefault();
                activate(event.key === "Home" ? 0 : tabs.length - 1, true);
                break;
            case "Enter":
            case " ":
                event.preventDefault();
                activate(index, true);
                break;
        }
    });
    syncHash(true);
    return controls;
}

for (const root of document.querySelectorAll(detailTabRoots)) enhanceDetailTabs(root);
// Trunk can insert a detail after the independent browser adapter loads.
// Hosted SSR already contains its Product DOM in #app.
if (!document.getElementById("app")) {
    const productTabMounts = new MutationObserver((records) => {
        for (const record of records) {
            for (const node of record.addedNodes) {
                if (!(node instanceof Element)) continue;
                const root = node.closest(detailTabRoots);
                if (root) enhanceDetailTabs(root);
                else for (const nested of node.querySelectorAll(detailTabRoots)) enhanceDetailTabs(nested);
                const gallery = node.closest("[data-product-gallery]");
                if (gallery) enhanceInlineGallery(gallery);
                else for (const nested of node.querySelectorAll("[data-product-gallery]")) enhanceInlineGallery(nested);
            }
        }
    });
    productTabMounts.observe(document.body, { childList: true, subtree: true });
}
window.addEventListener("hashchange", () => {
    for (const root of document.querySelectorAll(detailTabRoots)) enhanceDetailTabs(root)?.syncHash();
});

const dialogAvailable = typeof HTMLDialogElement !== "undefined";
for (const root of document.querySelectorAll("[data-product-gallery]")) {
    enhanceInlineGallery(root);
    if (dialogAvailable) enhance(root);
}
for (const root of document.querySelectorAll("[data-product-share]")) enhanceShare(root);

document.addEventListener("focusin", (event) => {
    if (!(event.target instanceof Element)) return;
    const tabs = event.target.closest(detailTabRoots);
    if (tabs) enhanceDetailTabs(tabs);
    const gallery = event.target.closest("[data-product-gallery]");
    if (gallery) {
        enhanceInlineGallery(gallery);
        if (dialogAvailable) enhance(gallery);
    }
    const share = event.target.closest("[data-product-share]");
    if (share) enhanceShare(share);
});
document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.altKey || event.ctrlKey
        || event.metaKey || event.shiftKey || !(event.target instanceof Element)) return;
    const tab = event.target.closest("[data-product-detail-tab]");
    const tabs = tab?.closest(detailTabRoots);
    if (tabs && enhanceDetailTabs(tabs)?.click(tab)) {
        event.preventDefault();
        return;
    }
    const shareTrigger = event.target.closest("[data-product-share-copy], [data-product-share-direct]");
    const share = shareTrigger?.closest("[data-product-share]");
    const shareControls = share && enhanceShare(share);
    if (shareControls) {
        event.preventDefault();
        void shareControls.copy();
        return;
    }
    if (!dialogAvailable) return;
    const link = event.target.closest("[data-product-gallery-open]");
    const root = link?.closest("[data-product-gallery]");
    if (root && enhance(root)?.open(link)) event.preventDefault();
});
