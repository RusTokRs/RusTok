const ADAPTER_PATH = "/richtext/frame/leptos-adapter.mjs";
const MODULE_PATH = "/assets/blog-comment/rustok_storefront.js";
const WASM_PATH = "/assets/blog-comment/rustok_storefront_bg.wasm";
const ROOT_SELECTOR = "[data-blog-comment-island='true']";
const HOST_SELECTOR = "[data-rustok-storefront-tenant]";
// One startup per document, including the interval before the WASM export runs.
const starting = new WeakSet();
const retired = new WeakSet();

function unique(document, selector) {
  const nodes = document.querySelectorAll(selector);
  if (nodes.length > 1) throw new Error("Ambiguous Blog discussion host");
  return nodes[0] ?? null;
}

export async function startBlogCommentClient(win, load = (path) => import(path)) {
  const document = win.document;
  const root = unique(document, ROOT_SELECTOR);
  if (!root) return;
  if (retired.has(document)) throw new Error("Blog discussion requires a fresh document");
  if (root.hasAttribute("data-blog-comment-client-mounted") || starting.has(document)) return;
  starting.add(document);
  let client;
  const retire = () => {
    if (retired.has(document)) return;
    retired.add(document);
    win.removeEventListener("pagehide", retire);
    win.removeEventListener("rustok:storefront:navigation", retire);
    win.removeEventListener("popstate", retire);
    client?.stop_blog_comment_client();
  };
  const restore = (event) => {
    if (!event.persisted) return;
    win.removeEventListener("pageshow", restore);
    retire();
    // Cart/Product's existing navigation guard already reloads on BFCache.
    if (!win.__rustokStorefrontNavigation) win.location.reload();
  };
  try {
    win.addEventListener("pagehide", retire);
    win.addEventListener("pageshow", restore);
    win.addEventListener("rustok:storefront:navigation", retire);
    win.addEventListener("popstate", retire);
    const host = unique(document, HOST_SELECTOR);
    const tenant = host?.getAttribute("data-rustok-storefront-tenant");
    if (!host || !host.contains(root) || !tenant || tenant.trim() !== tenant) {
      throw new Error("Blog discussion tenant is unavailable");
    }
    const href = win.location.href;
    // AuthProvider restores the HttpOnly session. Browser storage never
    // establishes whether a visitor may mount the discussion.
    await load(ADAPTER_PATH);
    const module = await load(MODULE_PATH);
    await module.default(WASM_PATH);
    client = module;
    if (retired.has(document)) {
      module.stop_blog_comment_client();
      throw new Error("Blog discussion was retired while the client was loading");
    }
    if (!root.isConnected || unique(document, ROOT_SELECTOR) !== root
        || unique(document, HOST_SELECTOR) !== host || !host.contains(root)
        || host.getAttribute("data-rustok-storefront-tenant") !== tenant
        || win.location.href !== href) {
      throw new Error("Blog discussion changed while the client was loading");
    }
    if (!root.hasAttribute("data-blog-comment-client-mounted")) {
      module.start_blog_comment_client();
    }
  } catch (error) {
    if (!retired.has(document)) {
      win.removeEventListener("pagehide", retire);
      win.removeEventListener("pageshow", restore);
      win.removeEventListener("rustok:storefront:navigation", retire);
      win.removeEventListener("popstate", retire);
      if (root.isConnected) root.setAttribute("data-blog-comment-client-error", "true");
    }
    throw error;
  } finally {
    starting.delete(document);
  }
}

if (typeof window !== "undefined") {
  startBlogCommentClient(window).catch(() => {
    console.error("Blog discussion client could not start; server-rendered comments remain available.");
  });
}
