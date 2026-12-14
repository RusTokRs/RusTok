// Native dialog adapter for the SSR Product gallery. It deliberately does not
// read or mutate the Product buyer, thumbnail radios, URL, or Cart state.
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

if (typeof HTMLDialogElement !== "undefined") {
    for (const root of document.querySelectorAll("[data-product-gallery]")) enhance(root);
    document.addEventListener("focusin", (event) => {
        if (!(event.target instanceof Element)) return;
        const root = event.target.closest("[data-product-gallery]");
        if (root) enhance(root);
    });
    document.addEventListener("click", (event) => {
        if (event.defaultPrevented || event.button !== 0 || event.altKey || event.ctrlKey
            || event.metaKey || event.shiftKey || !(event.target instanceof Element)) return;
        const link = event.target.closest("[data-product-gallery-open]");
        const root = link?.closest("[data-product-gallery]");
        if (root && enhance(root)?.open(link)) event.preventDefault();
    });
}
