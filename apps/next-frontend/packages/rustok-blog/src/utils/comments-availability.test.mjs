import assert from "node:assert/strict";
import test from "node:test";

import {
  blogCommentsMessageKey,
  canRenderBlogComments,
  canReplyToBlogComments,
} from "./comments-availability.ts";

test("only available and read-only states render public comment items", () => {
  assert.equal(canRenderBlogComments("AVAILABLE"), true);
  assert.equal(canRenderBlogComments("READ_ONLY"), true);
  assert.equal(canRenderBlogComments("DISABLED"), false);
  assert.equal(canRenderBlogComments("UNAVAILABLE"), false);
  assert.equal(canRenderBlogComments("TIMEOUT"), false);
  assert.equal(canRenderBlogComments(undefined), false);
});

test("only the available state enables comment writes", () => {
  assert.equal(canReplyToBlogComments("AVAILABLE"), true);
  assert.equal(canReplyToBlogComments("READ_ONLY"), false);
  assert.equal(canReplyToBlogComments("UNAVAILABLE"), false);
  assert.equal(canReplyToBlogComments(undefined), false);
});

test("degraded and unknown states use the fail-closed message", () => {
  assert.equal(blogCommentsMessageKey("UNAVAILABLE"), "comments.unavailable");
  assert.equal(blogCommentsMessageKey("UNAVAILABLE", true), "comments.unavailableCached");
  assert.equal(blogCommentsMessageKey("TIMEOUT"), "comments.timeout");
  assert.equal(blogCommentsMessageKey("TIMEOUT", true), "comments.timeoutCached");
  assert.equal(blogCommentsMessageKey("READ_ONLY"), "comments.readOnly");
  assert.equal(blogCommentsMessageKey(undefined), "comments.unavailable");
  assert.equal(blogCommentsMessageKey(undefined, true), "comments.unavailableCached");
  assert.equal(blogCommentsMessageKey("AVAILABLE"), null);
  assert.equal(blogCommentsMessageKey("DISABLED"), null);
});
