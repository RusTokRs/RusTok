import assert from "node:assert/strict";
import { test } from "node:test";
import { startBlogCommentClient } from "../public/assets/blog-comment-bootstrap.js";

function fixture() {
  const root = {
    isConnected: true,
    attrs: new Map(),
    hasAttribute(key) { return this.attrs.has(key); },
    setAttribute(key, value) { this.attrs.set(key, value); },
  };
  const host = {
    tenant: "shop",
    getAttribute() { return this.tenant; },
    contains(node) { return node === root; },
  };
  const nodes = {
    "[data-blog-comment-island='true']": [root],
    "[data-rustok-storefront-tenant]": [host],
  };
  const win = {
    document: { querySelectorAll: (selector) => nodes[selector] },
    location: { href: "https://shop.example/en/modules/blog?slug=post" },
    get localStorage() { throw new Error("Credential storage must not be read"); },
  };
  let mounts = 0;
  const load = async () => ({
    default: async () => {},
    start_blog_comment_client() { mounts++; root.setAttribute("data-blog-comment-client-mounted", "true"); },
  });
  return { win, root, host, nodes, load, mounts: () => mounts };
}

test("Blog island starts without a legacy stored credential and does not mount twice", async () => {
  const f = fixture();
  await startBlogCommentClient(f.win, f.load);
  await startBlogCommentClient(f.win, f.load);
  assert.equal(f.mounts(), 1);
});

test("missing or ambiguous host scope never starts the client", async () => {
  for (const hosts of [[], [{}, {}]]) {
    const f = fixture();
    f.nodes["[data-rustok-storefront-tenant]"] = hosts;
    await assert.rejects(startBlogCommentClient(f.win, f.load));
    assert.equal(f.mounts(), 0);
    assert.equal(f.root.attrs.get("data-blog-comment-client-error"), "true");
  }
});

test("late asset completion cannot mount a replaced discussion or a different route or tenant", async () => {
  for (const change of [
    (f) => { f.nodes["[data-blog-comment-island='true']"] = [{ isConnected: true }]; },
    (f) => { f.win.location.href = "https://shop.example/en/modules/blog?slug=other"; },
    (f) => { f.host.tenant = "other"; },
  ]) {
    const f = fixture();
    const load = async (path) => {
      const module = await f.load(path);
      return { ...module, default: async () => change(f) };
    };
    await assert.rejects(startBlogCommentClient(f.win, load));
    assert.equal(f.mounts(), 0);
  }
});
