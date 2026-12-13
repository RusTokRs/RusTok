const ADAPTER_PATH = "/richtext/frame/leptos-adapter.mjs";
const MODULE_PATH = "/assets/blog-comment/rustok_storefront.js";
const WASM_PATH = "/assets/blog-comment/rustok_storefront_bg.wasm";
const ROOT_SELECTOR = "[data-blog-comment-island='true']";
const HOST_SELECTOR = "[data-rustok-storefront-tenant]";

function unique(document, selector) {
  const nodes = document.querySelectorAll(selector);
  if (nodes.length > 1) throw new Error("Ambiguous Blog discussion host");
  return nodes[0] ?? null;
}

export async function startBlogCommentClient(win, load = (path) => import(path)) {
  const document = win.document;
  const root = unique(document, ROOT_SELECTOR);
  if (!root || root.hasAttribute("data-blog-comment-client-mounted")) return;
  try {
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
    if (!root.isConnected || unique(document, ROOT_SELECTOR) !== root
        || unique(document, HOST_SELECTOR) !== host || !host.contains(root)
        || host.getAttribute("data-rustok-storefront-tenant") !== tenant
        || win.location.href !== href) {
      throw new Error("Blog discussion changed while the client was loading");
    }
    module.start_blog_comment_client();
  } catch (error) {
    if (root.isConnected) root.setAttribute("data-blog-comment-client-error", "true");
    throw error;
  }
}

if (typeof window !== "undefined") {
  startBlogCommentClient(window).catch(() => {
    console.error("Blog discussion client could not start; server-rendered comments remain available.");
  });
}
