import assert from "node:assert/strict";
import test from "node:test";

import {
  buildStrictCsp,
  createCspNonce,
  isValidCspNonce,
  shouldBypassCspForNonDocumentResource,
} from "../../../../../packages/rustok-next-security/src/csp.ts";

test("issues unique CSP nonces with 128 bits of random entropy", () => {
  const first = createCspNonce();
  const second = createCspNonce();

  assert.notEqual(first, second);
  assert.equal(isValidCspNonce(first), true);
  assert.equal(Buffer.from(first, "base64").byteLength, 16);
});

test("accepts only bounded nonce source values", () => {
  assert.equal(isValidCspNonce("a".repeat(8)), true);
  assert.equal(isValidCspNonce("a".repeat(129)), false);
  assert.equal(isValidCspNonce("nonce-with spaces"), false);
  assert.equal(isValidCspNonce("ab=cd123"), false);
  assert.equal(isValidCspNonce("abcdefgh==="), false);
  assert.equal(isValidCspNonce(null), false);
});

test("document and RSC signals take precedence over subresource hints", () => {
  for (const headers of [
    { accept: "text/html", "sec-fetch-dest": "image" },
    { accept: "application/xhtml+xml", "sec-fetch-dest": "image" },
    { accept: "text/x-component", "sec-fetch-dest": "script" },
    { rsc: "1", "sec-fetch-dest": "style" },
    { "next-router-state-tree": "state", "sec-fetch-dest": "script" },
    { "sec-fetch-dest": "document", accept: "*/*" },
    { "sec-fetch-dest": "iframe" },
    { "sec-fetch-dest": "frame" },
    { "sec-fetch-dest": "object", accept: "*/*" },
    { "sec-fetch-dest": "embed", accept: "*/*" },
  ]) {
    assert.equal(shouldBypassCspForNonDocumentResource(new Headers(headers)), false);
  }
});

test("ambiguous requests stay in the document proxy even without Accept", () => {
  for (const headers of [
    {},
    { accept: "*/*" },
    { accept: "text/css" },
    { "sec-fetch-dest": "empty" },
    { "sec-fetch-dest": "unknown" },
  ]) {
    assert.equal(shouldBypassCspForNonDocumentResource(new Headers(headers)), false);
  }
});

test("explicit subresource destinations skip the document proxy", () => {
  for (const headers of [
    { accept: "text/css,*/*;q=0.1", "sec-fetch-dest": "style" },
    { accept: "image/avif", "sec-fetch-dest": "image" },
    { accept: "*/*", "sec-fetch-dest": "script" },
    { "sec-fetch-dest": "font" },
  ]) {
    assert.equal(shouldBypassCspForNonDocumentResource(new Headers(headers)), true);
  }
});

test("builds strict production CSP with nonce styles and no inline attributes", () => {
  const nonce = createCspNonce();
  const policy = buildStrictCsp({ nonce });

  assert.ok(policy.includes(`script-src 'self' 'nonce-${nonce}' 'strict-dynamic'`));
  assert.ok(policy.includes(`style-src 'self' 'nonce-${nonce}'`));
  assert.match(policy, /style-src-attr 'none'/);
  assert.match(policy, /script-src-attr 'none'/);
  assert.doesNotMatch(policy, /unsafe-eval|unsafe-inline/);
});

test("permits unsafe-eval only in an explicitly opted-in development policy", () => {
  const nonce = createCspNonce();
  const policy = buildStrictCsp({ nonce, isDev: true });

  assert.match(policy, /'unsafe-eval'/);
  assert.doesNotMatch(policy, /'unsafe-inline'/);
});

test("rejects invalid nonce input instead of interpolating it into a policy", () => {
  assert.throws(
    () => buildStrictCsp({ nonce: "valid-looking'; script-src *" }),
    /invalid CSP nonce/,
  );
});
