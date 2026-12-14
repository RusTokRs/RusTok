// Product visual adapter for the native photo dialog and portable-link clipboard
// action. It deliberately does not change buyer, thumbnail, URL or Cart state.
const galleries = new WeakMap();

function enhance(root) {
    if (galleries.has(root)) return galleries.get(root);
    const dialog = root.querySelector("[data-product-gallery-lightbox]");
    if (!(dialog instanceof HTMLDialogElement) || typeof dialog.showModal !== "function") return null;

    const frames = Array.from(root.querySelectorAll("[data-product-gallery-frame]"));
    const image = dialog.querySelector("[data-lightbox-image]");
    const status = dialog.querySelector("[data-lightbox-position]");
    const close = dialog.querySelector("[data-lightbox-close]");
    const original = dialog.querySelector("[data-lightbox-original]");
    const originalShell = original?.parentElement;
    if (!frames.length || !image || !status || !close) return null;

    let selected = 0;
    let opener = null;
    function select(index) {
        const next = (index + frames.length) % frames.length;
        const frame = frames[next];
        const photo = frame.querySelector("img");
        const src = photo?.getAttribute("src");
        if (!src) return false;

        image.alt = photo.alt;
        image.setAttribute("src", src);
        status.textContent = frame.dataset.productGalleryPosition ?? "";
        const href = frame.querySelector("[data-product-gallery-open]")?.getAttribute("href");
        if (original && originalShell) {
            if (href) original.setAttribute("href", href);
            else original.removeAttribute("href");
            originalShell.hidden = !href;
        }
        selected = next;
        return true;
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
            ? event.target.closest("[data-lightbox-close], [data-lightbox-prev], [data-lightbox-next]")
            : null;
        if (!button || !dialog.contains(button)) return;
        if (button.hasAttribute("data-lightbox-close")) dialog.close();
        if (button.hasAttribute("data-lightbox-prev")) select(selected - 1);
        if (button.hasAttribute("data-lightbox-next")) select(selected + 1);
    });
    dialog.addEventListener("keydown", (event) => {
        if (frames.length < 2 || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
            || (event.key !== "ArrowLeft" && event.key !== "ArrowRight")) return;
        event.preventDefault();
        const rtl = getComputedStyle(dialog).direction === "rtl";
        const forward = (event.key === "ArrowRight") !== rtl;
        select(selected + (forward ? 1 : -1));
    });
    dialog.addEventListener("close", () => {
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
            link.setAttribute("aria-label", label);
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

const dialogAvailable = typeof HTMLDialogElement !== "undefined";
if (dialogAvailable) {
    for (const root of document.querySelectorAll("[data-product-gallery]")) enhance(root);
}
for (const root of document.querySelectorAll("[data-product-share]")) enhanceShare(root);

document.addEventListener("focusin", (event) => {
    if (!(event.target instanceof Element)) return;
    const gallery = event.target.closest("[data-product-gallery]");
    if (dialogAvailable && gallery) enhance(gallery);
    const share = event.target.closest("[data-product-share]");
    if (share) enhanceShare(share);
});
document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.altKey || event.ctrlKey
        || event.metaKey || event.shiftKey || !(event.target instanceof Element)) return;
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
