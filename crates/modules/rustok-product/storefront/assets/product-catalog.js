// Progressive enhancement for the document-rendered Product catalog.
// Server-rendered GET forms and links remain the source of discovery URLs.
const catalogSelector = '[data-product-catalog-navigation="true"]';
const formSelector = "form[data-product-catalog-form]";
const linkSelector = "a[data-product-catalog-link]";
const resultsFragment = "#product-results";
const controlsSelector = "[data-product-catalog-controls]";
const mobileFiltersSelector = "input[type=checkbox][data-product-catalog-mobile-filters]";
const facetSelector = "[data-product-catalog-facet]";
const facetDisclosureSelector = "details[data-product-catalog-facet-disclosure]";
const facetValueSelector = "a[data-product-catalog-facet-value]";
const allowedKeys = new Set([
    "search", "category_id", "tag_id", "brand_id", "brand_search", "view", "min_price", "max_price", "attribute_filters", "sort_by", "sort_direction", "page", "per_page", "currency",
]);

const route = new URL(location.href);
let renderedUrl = route;
let pending;

function isCatalogUrl(url) {
    if (url.origin !== route.origin || url.pathname !== route.pathname || url.username || url.password) return false;
    const seen = new Set();
    for (const key of url.searchParams.keys()) {
        if (!allowedKeys.has(key) || seen.has(key)) return false;
        seen.add(key);
    }
    return true;
}

function catalogRoot() {
    const roots = document.querySelectorAll(catalogSelector);
    return roots.length === 1 ? roots[0] : null;
}

function decoration(root) {
    const slot = root.querySelector("[data-product-catalog-decoration]");
    return slot?.childElementCount ? slot : null;
}

function sameDecorationScope(a, b) {
    return ["category_id", "tag_id", "brand_id", "currency"].every(
        (key) => a.searchParams.get(key) === b.searchParams.get(key),
    );
}

function busy(root, loading) {
    const results = root.querySelector("#product-results");
    if (loading) results?.setAttribute("aria-busy", "true");
    else results?.removeAttribute("aria-busy");
    const status = root.querySelector("[data-product-catalog-pending]");
    if (status) status.textContent = loading ? status.dataset.productCatalogPending : "";
}

function facetGroups(controls) {
    const byCode = new Map();
    for (const group of controls.querySelectorAll(facetSelector)) {
        const code = group.dataset.productCatalogFacet;
        if (code) byCode.set(code, byCode.has(code) ? null : group);
    }
    return byCode;
}

function restoreFacets(controls, nextControls, active) {
    const previous = facetGroups(controls);
    const incoming = facetGroups(nextControls);
    let focus;
    for (const [code, group] of previous) {
        const nextGroup = incoming.get(code);
        if (!group || !nextGroup) continue;
        const details = group.querySelector(facetDisclosureSelector);
        const nextDetails = nextGroup.querySelector(facetDisclosureSelector);
        if (details?.open && nextDetails) nextDetails.open = true;

        if (!group.contains(active)) continue;
        const summary = nextDetails?.querySelector("summary");
        if (active?.matches(facetValueSelector)) {
            const value = active.dataset.productCatalogFacetValue;
            const matches = Array.from(nextGroup.querySelectorAll(facetValueSelector))
                .filter((link) => link.dataset.productCatalogFacetValue === value);
            const link = matches.length === 1 ? matches[0] : undefined;
            const disclosure = link?.closest(facetDisclosureSelector);
            // An option just deselected can move behind a newly collapsed disclosure.
            focus = link && (!disclosure || disclosure.open) ? link : summary;
        } else if (active === details?.querySelector("summary")) {
            focus = summary;
        }
    }
    return focus;
}

async function visit(url, root, { fromHistory = false, revealPage = false } = {}) {
    pending?.abort();
    const controller = new AbortController();
    let timedOut = false;
    const timeout = setTimeout(() => {
        timedOut = true;
        controller.abort();
    }, 15_000);
    pending = controller;
    const error = root.querySelector("[data-product-catalog-error]");
    if (error) error.hidden = true;
    busy(root, true);

    try {
        const request = new URL(url);
        request.hash = "";
        const response = await fetch(request, {
            credentials: "same-origin",
            headers: { Accept: "text/html" },
            cache: "no-store",
            redirect: "error",
            signal: controller.signal,
        });
        if (!response.ok || response.url !== request.href ||
            !/^text\/html(?:\s*;|$)/i.test(response.headers.get("content-type") ?? "")) {
            throw new Error("Catalog document unavailable");
        }
        const page = new DOMParser().parseFromString(await response.text(), "text/html");
        if (controller.signal.aborted || pending !== controller || !root.isConnected) return;
        const regions = page.querySelectorAll(catalogSelector);
        const incoming = regions.length === 1 ? regions[0] : null;
        const controls = root.querySelector(controlsSelector);
        const nextControls = incoming?.querySelector(controlsSelector);
        const nextResults = nextControls?.querySelector(resultsFragment);
        if (!controls || !nextResults || page.documentElement.lang !== document.documentElement.lang) {
            throw new Error("Catalog region unavailable");
        }
        // A failed Product read may also omit its category decoration. Keep the
        // current view instead of treating that as a layout change and jumping
        // to the results anchor of a failed document.
        if (revealPage && !nextResults.querySelector("[data-product-catalog-results-loaded]")) {
            throw new Error("Catalog results unavailable");
        }
        const existingLayout = decoration(root);
        const nextLayout = decoration(incoming);
        // Published Page Builder layouts may contain per-document CSP styles or
        // live blocks. Keep the mounted layout for ordinary filtering. Opening
        // another published layout is document navigation, not a facet refresh.
        if ((existingLayout || nextLayout) &&
            (!existingLayout || !nextLayout || !sameDecorationScope(renderedUrl, url))) {
            if (fromHistory) location.reload();
            else location.assign(url.href);
            return;
        }
        if (Array.from(incoming.querySelectorAll("script")).some((script) => !nextLayout?.contains(script))) {
            throw new Error("Unexpected executable catalog content");
        }

        const replacement = existingLayout ? nextControls : incoming;
        const replaced = existingLayout ? controls : root;
        const active = document.activeElement;
        const restoreFocus = replaced.contains(active);
        const previousToggle = controls.querySelector(mobileFiltersSelector);
        const nextToggle = nextControls.querySelector(mobileFiltersSelector);
        const panelId = previousToggle?.getAttribute("aria-controls");
        const previousPanel = panelId ? document.getElementById(panelId) : null;
        const wasInFilters = previousPanel?.contains(active);
        const nextField = wasInFilters && active?.id
            ? nextControls.querySelector("#" + CSS.escape(active.id))
            : null;
        const nextFacetFocus = restoreFacets(controls, nextControls, active);
        if (previousToggle && nextToggle) nextToggle.checked = previousToggle.checked;
        if (!fromHistory && url.href !== location.href) history.pushState(null, "", url.href);
        replaced.replaceWith(replacement);
        renderedUrl = url;
        document.title = page.title || document.title;
        if (revealPage) {
            nextResults.focus({ preventScroll: true });
            nextResults.scrollIntoView({ behavior: "instant", block: "start", inline: "nearest" });
        } else if (nextFacetFocus?.getClientRects().length) {
            nextFacetFocus.focus({ preventScroll: true });
        } else if (nextField?.getClientRects().length) {
            nextField.focus({ preventScroll: true });
        } else if ((active === previousToggle || wasInFilters) && nextToggle?.getClientRects().length) {
            nextToggle.focus({ preventScroll: true });
        } else if (restoreFocus) {
            nextResults.focus({ preventScroll: true });
        }
    } catch {
        if ((controller.signal.aborted && !timedOut) || pending !== controller || !root.isConnected) return;
        const retry = error?.querySelector(linkSelector);
        if (retry) {
            const retryUrl = new URL(url);
            if (!revealPage) retryUrl.hash = "";
            retry.href = retryUrl.href;
            retry.toggleAttribute("data-product-catalog-page", revealPage);
        }
        if (error) error.hidden = false;
    } finally {
        clearTimeout(timeout);
        if (pending === controller) {
            pending = undefined;
            if (root.isConnected) busy(root, false);
        }
    }
}

if (isCatalogUrl(route) && catalogRoot()) {
    document.addEventListener("click", (event) => {
        if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey ||
            event.shiftKey || event.altKey || !(event.target instanceof Element)) return;
        const link = event.target.closest(linkSelector);
        const root = catalogRoot();
        if (!link || !root?.contains(link) || (link.target && link.target !== "_self") ||
            link.hasAttribute("download")) return;
        const url = new URL(link.href);
        const revealPage = url.hash === resultsFragment && link.hasAttribute("data-product-catalog-page");
        if (!isCatalogUrl(url) || (url.hash && !revealPage)) return;
        event.preventDefault();
        if (!pending) void visit(url, root, { revealPage });
    });

    document.addEventListener("submit", (event) => {
        const form = event.target;
        const root = catalogRoot();
        if (event.defaultPrevented || !(form instanceof HTMLFormElement) ||
            !form.matches(formSelector) || !root?.contains(form) || form.method !== "get" ||
            (form.target && form.target !== "_self")) return;
        const url = new URL(form.action);
        const fields = new FormData(form);
        // Native patterns check each decimal; compare the exact scaled inputs
        // before navigating, leaving the current results visible on error.
        if (form.hasAttribute("data-product-catalog-price-invalid")) {
            const normalizeAmount = (value) => typeof value === "string" ? value.replace(",", ".") : value;
            const min = normalizeAmount(fields.get("min_price"));
            const max = normalizeAmount(fields.get("max_price"));
            if (typeof min === "string") fields.set("min_price", min);
            if (typeof max === "string") fields.set("max_price", max);
            const units = (value) => {
                const [whole, frac = ""] = value.split(".");
                // 16 decimal digits exceed the range of safe Number integers.
                return BigInt(whole + frac.padEnd(6, "0"));
            };
            if (typeof min === "string" && typeof max === "string" &&
                /^[0-9]{1,10}(\.[0-9]{1,6})?$/.test(min) &&
                /^[0-9]{1,10}(\.[0-9]{1,6})?$/.test(max) && units(min) > units(max)) {
                event.preventDefault();
                const field = form.elements.namedItem("max_price");
                if (field instanceof HTMLInputElement) {
                    field.setCustomValidity(form.dataset.productCatalogPriceInvalid);
                    field.reportValidity();
                }
                return;
            }
        }
        url.search = new URLSearchParams(fields).toString();
        url.hash = "";
        if (!isCatalogUrl(url)) return;
        event.preventDefault();
        if (!pending) void visit(url, root);
    });

    document.addEventListener("input", (event) => {
        const field = event.target;
        if (field instanceof HTMLInputElement && ["min_price", "max_price"].includes(field.name) &&
            field.form?.hasAttribute("data-product-catalog-price-invalid")) {
            const max = field.form.elements.namedItem("max_price");
            if (max instanceof HTMLInputElement) max.setCustomValidity("");
        }
    });

    document.addEventListener("change", (event) => {
        const select = event.target;
        if (select instanceof HTMLSelectElement && select.name === "category_id" &&
            select.form?.matches(formSelector) && catalogRoot()?.contains(select.form)) {
            select.form.requestSubmit();
        }
    });

    addEventListener("popstate", () => {
        const root = catalogRoot();
        const url = new URL(location.href);
        if (!root) return;
        if (!isCatalogUrl(url)) {
            location.reload();
            return;
        }
        if (url.search === renderedUrl.search) {
            pending?.abort();
            pending = undefined;
            busy(root, false);
            const error = root.querySelector("[data-product-catalog-error]");
            if (error) error.hidden = true;
            renderedUrl = url;
            return;
        }
        void visit(url, root, { fromHistory: true });
    });

    addEventListener("pagehide", () => {
        pending?.abort();
        pending = undefined;
        const root = catalogRoot();
        if (root) busy(root, false);
    });
}
