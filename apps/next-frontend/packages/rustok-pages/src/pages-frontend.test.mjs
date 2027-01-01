/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import {
  STOREFRONT_CATEGORY_LAYOUT_QUERY,
  readStorefrontCategoryLayout,
  STOREFRONT_HOME_PAGE_QUERY,
  STOREFRONT_PAGE_QUERY,
  readStorefrontHomePage,
  readStorefrontPage,
} from "./api/page-query.ts";
import { hasForumWorkspaceSlot, readForumWorkspacePlan } from "./components/forum-workspace-marker.ts";
import { readBlogEditorialPlan } from "./components/blog-editorial-marker-plan.ts";
import { scopeLandingCss } from "./components/css-scope.ts";
import {
  landingDocumentPath,
  landingStylesheetDescriptor,
  landingStylesheetHref,
  landingStylesheetScope,
  parseLandingStylesheetRequest,
} from "./components/landing-stylesheet-reference.ts";
import { cleanStorefrontHref } from "../../../src/shared/locale/public-path.ts";
import { buyerHandoffHref, safeNavigationHref } from "./components/landing-bridge.ts";

/**
 * Asserts that `css` is exactly one top-level `{}` block, as a CSS parser sees it: nothing may
 * follow the block that the leading `@scope` prelude opens. Deliberately written separately
 * from the scanner in `css-scope.ts` (token-by-token, per the CSS Syntax tokenizer rules).
 */
function assertSingleScopeBlock(css, label = css) {
  assert.ok(css.startsWith("@scope ("), `not an @scope block: ${label}`);
  const stack = [];
  const closerOf = { "{": "}", "(": ")", "[": "]" };
  let closedAt = -1;
  let i = 0;
  while (i < css.length) {
    const ch = css[i];
    if (css.startsWith("/*", i)) {
      const end = css.indexOf("*/", i + 2);
      assert.ok(end >= 0, `unterminated comment: ${label}`);
      i = end + 2;
    } else if (ch === '"' || ch === "'") {
      let j = i + 1;
      while (j < css.length && css[j] !== ch && css[j] !== "\n") j += css[j] === "\\" ? 2 : 1;
      i = css[j] === ch ? j + 1 : j;
    } else if (ch === "\\") {
      i += 2;
    } else if (/^url\(\s*[^"'\s]/i.test(css.slice(i, i + 64)) && !/[\w-]/.test(css[i - 1] ?? "")) {
      let j = i + 4;
      while (j < css.length && css[j] !== ")") j += css[j] === "\\" ? 2 : 1;
      assert.ok(j < css.length, `unterminated url(): ${label}`);
      i = j + 1;
    } else {
      if (ch in closerOf) {
        stack.push(closerOf[ch]);
      } else if (ch === "}" || ch === ")" || ch === "]") {
        if (stack.length > 0 && stack[stack.length - 1] === ch) {
          stack.pop();
          if (stack.length === 0 && ch === "}" && closedAt < 0) closedAt = i;
        } else {
          assert.ok(stack.length > 0, `stray "${ch}" at top level: ${label}`);
        }
      }
      i += 1;
    }
  }
  assert.equal(stack.length, 0, `unclosed blocks: ${label}`);
  assert.equal(closedAt, css.length - 1, `content after the @scope block: ${label}`);
}

const PAGE_ID = "0b0e4f5c-6a1d-4c58-9f0e-3d2a1b4c5d6e";

/** Field names selected inside the first `name { ... }` block of a GraphQL document. */
function selectedFields(query, name) {
  const match = new RegExp(`\\b${name}(?:\\([^)]*\\))?\\s*\\{`).exec(query);
  assert.ok(match, `the query does not select ${name}`);
  let depth = 1;
  let i = match.index + match[0].length;
  let own = "";
  while (i < query.length && depth > 0) {
    const ch = query[i];
    if (ch === "{") depth += 1;
    else if (ch === "}") depth -= 1;
    else if (depth === 1) own += ch;
    i += 1;
  }
  assert.equal(depth, 0, `unbalanced selection of ${name}`);
  return own.split(/\s+/).filter(Boolean);
}

/** `some_field` as async-graphql exposes it: `someField`. */
function graphqlFieldName(rustField) {
  return rustField.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
}

test("the storefront page query selects the published landing and never the authoring document", () => {
  assert.deepEqual(selectedFields(STOREFRONT_PAGE_QUERY, "landing"), [
    "locale",
    "html",
    "css",
    "artifactHash",
  ]);
  // `body` is the Page Builder authoring document: not sanitized for rendering,
  // and returned by the server only to callers that may save or publish it.
  const pageFields = selectedFields(STOREFRONT_PAGE_QUERY, "pageBySlug");
  assert.ok(pageFields.includes("landing"));
  assert.ok(!pageFields.includes("body"), "the storefront query must not request the body");
  assert.ok(!/\bbody\b|\bcontent\b/.test(STOREFRONT_PAGE_QUERY));
});

test("the landing selection is the server's published landing type", async () => {
  const types = await readFile(
    new URL("../../../../../crates/modules/rustok-pages/src/graphql/types.rs", import.meta.url),
    "utf8"
  );
  const declaration = /pub struct GqlPublishedLanding \{([^}]*)\}/.exec(types);
  assert.ok(declaration, "rustok-pages no longer declares GqlPublishedLanding");
  const serverFields = [...declaration[1].matchAll(/^\s*pub (\w+): String,$/gm)].map((field) =>
    graphqlFieldName(field[1])
  );

  // Every field is a non-null string on the server, and the storefront selects all of them.
  assert.deepEqual(selectedFields(STOREFRONT_PAGE_QUERY, "landing").sort(), serverFields.sort());
  assert.match(types, /async fn landing\(&self, ctx: &Context<'_>\) -> Result<Option<GqlPublishedLanding>>/);
});

test("readStorefrontPage returns the page with its landing, or null without a page", () => {
  const landing = {
    locale: "en",
    html: "<h1>Published</h1>",
    css: "h1 { color: red; }",
    artifactHash: "a".repeat(64),
  };
  const page = {
    id: PAGE_ID,
    version: 3,
    status: "published",
    effectiveLocale: "en",
    translation: null,
    landing,
  };

  assert.deepEqual(readStorefrontPage({ data: { selectedPage: page } }), page);
  assert.equal(readStorefrontPage({ data: { selectedPage: page } }).landing, landing);
  assert.equal(
    readStorefrontPage({ data: { selectedPage: { ...page, landing: null } } }).landing,
    null
  );
  assert.equal(readStorefrontPage({ data: { selectedPage: null } }), null);
});

test("readStorefrontPage rejects incomplete results instead of reporting a missing page", () => {
  for (const response of [
    {},
    { data: {} },
    { data: { selectedPage: { landing: null } } },
    { data: { selectedPage: { status: "unknown", landing: null } } },
  ]) {
    assert.throws(() => readStorefrontPage(response), /Invalid page query response/);
  }
  for (const selectedPage of [
    { status: "published" },
    { status: "published", landing: {} },
    { status: "published", landing: { locale: "en", html: null, css: "", artifactHash: "hash" } },
  ]) {
    assert.throws(
      () => readStorefrontPage({ data: { selectedPage } }),
      /Invalid published landing/
    );
  }
});

test("readStorefrontPage fails on a GraphQL error even when partial data came with it", () => {
  const partial = {
    id: PAGE_ID,
    version: 3,
    status: "published",
    effectiveLocale: "en",
    translation: null,
    landing: null,
  };

  // A landing lost to a resolver error must not read as "this page has no landing".
  assert.throws(
    () =>
      readStorefrontPage({
        data: { selectedPage: partial },
        errors: [{ message: "landing artifact integrity check failed" }],
      }),
    /landing artifact integrity check failed/
  );
  assert.throws(() => readStorefrontPage({ errors: [{ message: "" }] }), /Page query failed/);
});

test("the assigned storefront home accepts only a complete published projection", () => {
  assert.deepEqual(selectedFields(STOREFRONT_HOME_PAGE_QUERY, "landing"), [
    "locale", "html", "css", "artifactHash",
  ]);
  assert.doesNotMatch(STOREFRONT_HOME_PAGE_QUERY, /\b(body|draft|pageBySlug)\b/);
  const home = {
    title: "Spring collection",
    description: null,
    landing: { locale: "en", html: "<h1>Spring</h1>", css: "", artifactHash: "a".repeat(64) },
  };
  assert.equal(readStorefrontHomePage({ data: { storefrontHomePage: home } }), home);
  assert.equal(readStorefrontHomePage({ data: { storefrontHomePage: null } }), null);
  assert.throws(() => readStorefrontHomePage({ data: {} }), /Invalid published home/);
  assert.throws(() => readStorefrontHomePage({
    data: { storefrontHomePage: home },
    errors: [{ message: "partial" }],
  }), /Published home query failed/);
  for (const landing of [null, { ...home.landing, artifactHash: "" }, { ...home.landing, html: null }]) {
    assert.throws(() => readStorefrontHomePage({ data: { storefrontHomePage: { ...home, landing } } }),
      /Invalid published landing/);
  }
});

test("category decoration reads one complete public artifact without category selection", () => {
  assert.deepEqual(selectedFields(STOREFRONT_CATEGORY_LAYOUT_QUERY, "storefrontCategoryLayout"), [
    "locale", "html", "css", "artifactHash",
  ]);
  assert.doesNotMatch(STOREFRONT_CATEGORY_LAYOUT_QUERY, /\b(categoryId|pageBySlug|body|draft)\b/);
  const landing = { locale: "en", html: "<p>Banner</p>", css: "", artifactHash: "a".repeat(64) };
  assert.equal(readStorefrontCategoryLayout({ data: { storefrontCategoryLayout: landing } }), landing);
  assert.equal(readStorefrontCategoryLayout({ data: { storefrontCategoryLayout: null } }), null);
  assert.throws(() => readStorefrontCategoryLayout({ data: {} }), /Invalid published landing/);
  assert.throws(() => readStorefrontCategoryLayout({
    data: { storefrontCategoryLayout: landing },
    errors: [{ message: "partial" }],
  }), /Published category layout query failed/);
});

test("the storefront route renders the landing of the page read and nothing else", async () => {
  const api = await readFile(new URL("./api/pages.ts", import.meta.url), "utf8");
  const route = await readFile(
    new URL("../../../src/app/[locale]/pages/[slug]/page.tsx", import.meta.url),
    "utf8"
  );

  const errorUi = await readFile(
    new URL("../../../src/app/[locale]/error.tsx", import.meta.url),
    "utf8"
  );
  assert.doesNotMatch(route, /\bcatch\s*[(\{]/);
  assert.match(route, /const page = await loadPublishedPage\(/);
  assert.match(route, /if \(!landing\) \{\s*notFound\(\);\s*\}/);
  assert.match(errorUi, /onClick=\{\(\) => retry\(\)\}/);
  assert.doesNotMatch(errorUi, /\{\s*error\.message\b/);

  assert.ok(api.includes("query: STOREFRONT_PAGE_QUERY"));
  assert.ok(api.includes("return readStorefrontPage(response);"));
  assert.ok(!route.includes("getRequestCspNonce"));
  assert.match(
    route,
    /<PageBuilderContent\s+html=\{landing\.html\}\s+stylesheet=\{landingStylesheetDescriptor\(\{ kind: "page", slug \}, locale, landing\)\}\s+contentLocale=\{landing\.locale\}\s*\/>/
  );
  const component = await readFile(
    new URL("./components/page-builder-content.tsx", import.meta.url),
    "utf8"
  );
  assert.match(component, /data-fly-page-body="true"\s+lang=\{contentLocale\}/);
  assert.ok(!/\bbody\b/.test(route), "the route must not read the page body");
  // The page markup still comes from the same owner read. The browser performs
  // its separately revision-fenced CSS-only read; the page route never parses an artifact document.
  for (const source of [api, route]) {
    const code = source.replace(/^[ \t]*\/\/[^\r\n]*/gm, "").replace(/artifactHash/g, "");
    assert.doesNotMatch(code, /\/api\/pages\/|artifact\b|\bfetch\(/i);
  }
});

test("host rules are static and an empty authored stylesheet needs no inline style", async () => {
  const component = await readFile(new URL("./components/page-builder-content.tsx", import.meta.url), "utf8");
  const stylesheet = await readFile(new URL("./components/landing-host.css", import.meta.url), "utf8");
  const globals = await readFile(new URL("../../../src/styles/globals.css", import.meta.url), "utf8");
  assert.equal(scopeLandingCss("  \n\t "), "");
  assert.match(component, /PublishedLandingFrame stylesheet=\{stylesheet\}/);
  const frame = await readFile(new URL("./components/published-landing-frame.tsx", import.meta.url), "utf8");
  assert.match(frame, /href \? <link /);
  assert.doesNotMatch(frame, /<style(?:\s|>)/);
  assert.doesNotMatch(component, /LANDING_CONTAINMENT_CSS|LANDING_CAPABILITY_CSS|FORUM_HEADING_CSS/);
  assert.ok(globals.includes('@import "../../packages/rustok-pages/src/components/landing-host.css";'));
  assert.ok(stylesheet.includes("contain: style layout !important"));
  assert.ok(stylesheet.includes("isolation: isolate !important"));
  assert.ok(stylesheet.includes("@layer rustok-landing-host"));
});

test("external stylesheet keeps the exact public document resource base and current publication identity", () => {
  const landing = { locale: "fr", html: "<p>Page</p>", css: ".test { color: red; }", artifactHash: "a".repeat(64) };
  const sources = [{ kind: "page", slug: "page" }, { kind: "home" }, { kind: "section", section: "FORUM_TOPIC" }, { kind: "category" }];
  for (const source of sources) {
    const descriptor = landingStylesheetDescriptor(source, "en", landing);
    assert.ok(descriptor);
    for (const path of ["/en/pages/page", "/en/forum/t/id/slug", "/", cleanStorefrontHref("/en/about", "en")]) {
      const href = landingStylesheetHref(path, descriptor);
      const stylesheet = new URL(href, "https://store.test");
      const document = new URL(path + "?view=archive", "https://store.test");
      assert.equal(stylesheet.pathname, document.pathname);
      for (const relative of ["./image.png", "../asset.svg", "/root.svg", "?resource=1", "https://cdn.test/logo.png"]) {
        assert.equal(new URL(relative, stylesheet).href, new URL(relative, document).href);
      }
      assert.deepEqual(parseLandingStylesheetRequest(stylesheet.searchParams), descriptor);
      assert.notEqual(landingStylesheetScope(path, descriptor), landingStylesheetScope("/unrelated", descriptor));
    }
    const unchangedLocale = landingStylesheetScope("/en", descriptor);
    assert.notEqual(unchangedLocale, landingStylesheetScope("/en", { ...descriptor, artifactLocale: "ru" }));
    assert.notEqual(unchangedLocale, landingStylesheetScope("/en", { ...descriptor, artifactHash: "b".repeat(64) }));
    const query = new URL(landingStylesheetHref("/en", descriptor), "https://store.test").searchParams;
    query.append("locale", "ru");
    assert.equal(parseLandingStylesheetRequest(query), null);
  }
  assert.equal(landingStylesheetDescriptor({ kind: "home" }, "en", { ...landing, css: " " }), null);
  for (const path of ["//evil.test", "https://evil.test", "/\\evil.test", "/foo?bar=1", "/foo#hash"]) {
    assert.throws(() => landingDocumentPath(path), /Invalid landing document path/);
  }
  assert.throws(() => landingStylesheetDescriptor({ kind: "home" }, "en", { ...landing, artifactHash: 'bad"hash' }), /Invalid published landing/);
});

test("scopeLandingCss wraps and remaps root body/html selectors to :scope", () => {
  const raw = `body { margin: 0; background: #fff; }
html, body { height: 100%; }
.hero { color: red; }
tbody { display: table-row-group; }
.some-body { color: blue; }`;

  const scoped = scopeLandingCss(raw, ".fly-page-container");

  assert.ok(scoped.startsWith("@scope (.fly-page-container) {"));
  assert.ok(scoped.includes(":scope {\n    isolation: isolate;"));
  assert.ok(scoped.includes(":scope { margin: 0; background: #fff; }"));
  assert.ok(scoped.includes(":scope, :scope { height: 100%; }"));
  assert.ok(scoped.includes(".hero { color: red; }"));
  // Ensure tbody and .some-body are NOT accidentally remapped
  assert.ok(scoped.includes("tbody { display: table-row-group; }"));
  assert.ok(scoped.includes(".some-body { color: blue; }"));
});

test("scopeLandingCss handles empty inputs and already scoped CSS gracefully", () => {
  assert.equal(scopeLandingCss(""), "");
  assert.equal(scopeLandingCss("   "), "");

  // Its own output passes through unchanged, so scoping twice is harmless.
  const alreadyScoped = "@scope (.test) { :scope { color: green; } }";
  assert.equal(scopeLandingCss(alreadyScoped, ".test"), alreadyScoped);
  const once = scopeLandingCss("body { margin: 0; } .hero { color: red; }");
  assert.equal(scopeLandingCss(once), once);
});

test("scopeLandingCss never passes through CSS that only starts with @scope", () => {
  // A block scoped to something else is confined to the landing like any other rule.
  const foreign = "@scope (.test) { :scope { color: green; } }";
  const wrappedForeign = scopeLandingCss(foreign, ".other");
  assert.ok(wrappedForeign.startsWith("@scope (.other) {"));
  assert.ok(wrappedForeign.includes(foreign));

  // Rules after a leading @scope block used to reach the host page unscoped.
  const trailing = "@scope (.fly-page-container) { a { color: red; } } header { display: none; }";
  const wrappedTrailing = scopeLandingCss(trailing, ".fly-page-container");
  assert.notEqual(wrappedTrailing, trailing);
  assertSingleScopeBlock(wrappedTrailing);
  assert.ok(wrappedTrailing.includes("header { display: none; }"));
});

test("scopeLandingCss output is one complete @scope block for unbalanced input", () => {
  const cases = [
    // A stray `}` would close the wrapper and release the rest onto the host page.
    "} header { display: none; }",
    ".a { color: red; } } header { display: none; }",
    // Unclosed blocks, strings, comments and url() tokens.
    ".a { color: red;",
    "@media (min-width: 1px) { .a { color: red;",
    '.a { content: "unterminated',
    ".a { color: red; } /* unterminated",
    ".a { background: url(unterminated",
    ".a { width: calc((1px + 2px) ",
    ".a { color: red; } \\",
    // Braces that are not structure.
    '.a::before { content: "}"; } header { display: none; }',
    ".a::before { content: '\\'}'; } .b { color: blue; }",
    ".a { background: url(x}y.png); } .b { color: blue; }",
    ".a { background: url(x{y.png); } } header { display: none; }",
    ".a\\} { color: red; } .b { color: blue; }",
    "/* } */ .a { color: red; }",
    // A newline ends an unterminated string; the `}` after it is structure again.
    '.a { content: "open\n} } header { display: none; }',
    // A `}` inside an open parenthesis is an ordinary token to the parser.
    ".a { width: calc(1px } .b { color: blue; }",
  ];
  for (const css of cases) {
    assertSingleScopeBlock(scopeLandingCss(css), css);
  }
  assert.ok(!scopeLandingCss("} header { display: none; }").includes("}\n} header"));
});

test("scopeLandingCss closes strings by CSS escape rules, not by the previous character", () => {
  // `"\\"` is a complete string holding one backslash: the quote after it closes the string.
  const scoped = scopeLandingCss('.a::before { content: "\\\\"; } body { margin: 0; }');
  assert.ok(scoped.includes('.a::before { content: "\\\\"; }'));
  assert.ok(scoped.includes(":scope { margin: 0; }"));

  // `"\""` holds an escaped quote: the string continues past it.
  const escapedQuote = scopeLandingCss('.a::before { content: "\\" body {"; } body { margin: 0; }');
  assert.ok(escapedQuote.includes('content: "\\" body {";'));
  assert.ok(escapedQuote.includes(":scope { margin: 0; }"));
});

test("scopeLandingCss matches the vectors shared with the Leptos storefront", async () => {
  // The Rust twin (`scope_landing_css`) asserts the same file, so the two storefronts confine a
  // stylesheet identically. The cases cover the inputs that once showed the scanner one block
  // structure and the browser another, releasing rules onto the host page.
  const vectors = JSON.parse(
    await readFile(
      new URL(
        "../../../../../crates/modules/rustok-page-builder/contracts/landing-css-scope-parity.json",
        import.meta.url
      ),
      "utf8"
    )
  );
  assert.ok(vectors.cases.length > 0);
  for (const selector of [".fly-page-container", "[data-fly-page-body]"]) {
    for (const { name, css, inner } of vectors.cases) {
      assert.equal(
        scopeLandingCss(css, selector),
        `@scope (${selector}) {\n  :scope {\n    isolation: isolate;\n  }\n${inner}\n}`,
        name
      );
    }
  }
});

test("scopeLandingCss output cannot end the <style> element it is rendered into", () => {
  const scoped = scopeLandingCss(
    '.a::after { content: "</style><script>alert(1)</script>"; } /* </STYLE> */ .b { color: red; }'
  );
  assert.ok(!/<\/style/i.test(scoped));
  assert.ok(scoped.includes('content: "<\\/style><script>alert(1)</script>";'));
  assert.ok(scoped.includes("/* <\\/STYLE> */ .b { color: red; }"));
  // Its own output still passes through unchanged.
  assert.equal(scopeLandingCss(scoped), scoped);
});

test("scopeLandingCss remaps root selectors only in selector position", () => {
  const scoped = scopeLandingCss(
    [
      "@keyframes body { from { opacity: 0; } to { opacity: 1; } }",
      ".a { animation: body 1s; }",
      "a[rel=html] { color: red; }",
      'a[data-kind="body"] { color: red; }',
      ".b { background: url(body.png); }",
      "div:not(body) > html { color: blue; }",
      "@media (min-width: 1px) { .c { color: red; .d { color: blue; } } body { margin: 0; } }",
    ].join("\n")
  );
  assert.ok(scoped.includes("@keyframes body { from { opacity: 0; } to { opacity: 1; } }"));
  assert.ok(scoped.includes(".a { animation: body 1s; }"));
  assert.ok(scoped.includes("a[rel=html] { color: red; }"));
  assert.ok(scoped.includes('a[data-kind="body"] { color: red; }'));
  assert.ok(scoped.includes(".b { background: url(body.png); }"));
  assert.ok(scoped.includes("div:not(:scope) > :scope { color: blue; }"));
  assert.ok(scoped.includes(".d { color: blue; } } :scope { margin: 0; } }"));
});

test("scopeLandingCss preserves comments with braces and does not remap #body", () => {
  const rawWithComments = `/* { comment with braces } */
#body { font-size: 14px; }
/* body in comment */
body { padding: 8px; }`;

  const scoped = scopeLandingCss(rawWithComments, ".fly-page-container");

  assert.ok(scoped.includes("/* { comment with braces } */"));
  assert.ok(scoped.includes("#body { font-size: 14px; }"));
  assert.ok(scoped.includes("/* body in comment */"));
  assert.ok(scoped.includes(":scope { padding: 8px; }"));
});

test("scopeLandingCss handles Cyrillic comments, nested media queries, and :root normalization", () => {
  const raw = `
/* Привет, мир! Комментарий на кириллице */
:root {
  --primary-color: #007bff;
}
body {
  font-family: 'Roboto', sans-serif;
  --custom-ident: body;
}
@media (max-width: 768px) {
  body {
    padding: 10px;
  }
}
@supports (display: flex) {
  @media (min-width: 1200px) {
    html, body {
      display: flex;
    }
  }
}
`;

  const scoped = scopeLandingCss(raw, ".fly-page-container");

  assert.ok(scoped.includes("/* Привет, мир! Комментарий на кириллице */"));
  assert.ok(scoped.includes(":scope {\n  --primary-color: #007bff;\n}"));
  assert.ok(scoped.includes(":scope {\n  font-family: 'Roboto', sans-serif;\n  --custom-ident: body;\n}"));
  assert.ok(scoped.includes("@media (max-width: 768px) {\n  :scope {\n    padding: 10px;\n  }\n}"));
  assert.ok(scoped.includes("@media (min-width: 1200px) {\n    :scope, :scope {\n      display: flex;\n    }\n  }"));
});

test("fly-actions runtime is the canonical asset and handles every non-native action kind", async () => {
  const vendored = await readFile(new URL("./components/fly-actions.js", import.meta.url));
  const canonical = await readFile(
    new URL("../../../../../crates/ui/fly/browser/assets/fly-actions.js", import.meta.url)
  );

  // The Next package consumes the canonical runtime byte-for-byte instead of a
  // parallel TypeScript implementation. The Rust-side contract lives in
  // crates/ui/fly/browser/tests/action_runtime_contract.rs; the npm-level
  // structural checks live in scripts/verify-fly-actions-parity.mjs.
  assert.ok(
    vendored.equals(canonical),
    "components/fly-actions.js must stay a byte-exact copy of crates/ui/fly/browser/assets/fly-actions.js"
  );

  // Every non-native ComponentAction kind (navigate_page, navigate_url and
  // submit_form are materialized as href/form attributes and never reach the
  // runtime) must have a case in the runtime's handleAction switch.
  const kinds = new Set();
  for (const match of canonical.toString("utf8").matchAll(/case\s+"([a-z_]+)"\s*:/g)) {
    kinds.add(match[1]);
  }
  assert.deepEqual([...kinds].sort(), [
    "animate",
    "emit_event",
    "provider_action",
    "scroll_to",
    "switch_slide",
    "switch_tab",
    "toggle_accordion",
    "toggle_visibility",
  ]);
});




test("buyer handoff preserves explicit selectors and never guesses a product SKU or price", () => {
  const sku = "11111111-1111-4111-8111-111111111111";
  const origin = "https://store.example";
  assert.equal(
    buyerHandoffHref({ buyerHref: "/ru/products/cup?currency=AED#buy", variantId: sku.toUpperCase(), quantity: "2" }, origin),
    `/ru/products/cup?currency=AED&variant_id=${sku}&quantity=2#buy`,
  );
  assert.equal(buyerHandoffHref({ buyerHref: "/ru/products/cup", variantId: sku }, origin),
    `/ru/products/cup?variant_id=${sku}&quantity=1`);
  assert.equal(buyerHandoffHref({ buyerHref: "/zh-Hant/products/cup", variantId: sku }, origin),
    `/zh-Hant/products/cup?variant_id=${sku}&quantity=1`);
  assert.equal(buyerHandoffHref({ buyerHref: "/fil/products/cup", variantId: sku }, origin),
    `/fil/products/cup?variant_id=${sku}&quantity=1`);
  for (const bad of [
    { buyerHref: "/ru/products/cup", productId: sku },
    { buyerHref: "/ru/products/cup", id: sku },
    { buyerHref: "https://evil.example", variantId: sku },
    { buyerHref: "//evil.example", variantId: sku },
    { buyerHref: "/ru/pages/not-a-product", variantId: sku },
    { buyerHref: "/ru/modules/products?handle=cup", variantId: sku },
    { buyerHref: "/ru/products", variantId: sku },
    { buyerHref: "/ru/products/cup/other", variantId: sku },
    { buyerHref: "/ru/PRODUCTS/cup", variantId: sku },
    { buyerHref: "/ru/products/%ZZ", variantId: sku },
    { buyerHref: "/ru/products/cup%2Fother", variantId: sku },
    { buyerHref: "/en%2Ffr/products/cup", variantId: sku },
    { buyerHref: "/ru/products/cup?handle=other", variantId: sku },
    { buyerHref: "/ru/products/cup?variant_id=other", variantId: sku },
    { buyerHref: "/ru/products/cup?cart_id=other", variantId: sku },
    { buyerHref: "/ru/products/cup?axis.x=y", variantId: sku },
    { buyerHref: "/ru/products/cup?currency=AED&currency=USD", variantId: sku },
    ...[0, -1, 0.5, NaN, Infinity, 2147483648, null, true, "-1", "1e2", " 1"].map(quantity => ({
      buyerHref: "/ru/products/cup", variantId: sku, quantity,
    })),
  ]) assert.equal(buyerHandoffHref(bad, origin), null, JSON.stringify(bad));
  assert.equal(buyerHandoffHref({ buyerHref: "/ru/products/cup", variantId: sku, quantity: 2147483647 }, origin),
    `/ru/products/cup?variant_id=${sku}&quantity=2147483647`);
  assert.equal(safeNavigationHref("javascript:alert(1)"), null);
  assert.equal(safeNavigationHref("/\\evil.example"), null);
});


test("editorial Blog plans admit only unique empty slots in this landing", () => {
  assert.deepEqual(readBlogEditorialPlan(`
    <!-- <div data-rustok-blog-editorial="latest-v1"></div> -->
    <template><div data-rustok-blog-editorial="latest-v1"></div></template>
    <section data-fly-page-body><div data-rustok-blog-editorial="latest-v1"></div></section>
    <div data-rustok-blog-editorial="featured-v1">ordinary text</div>
    <div data-rustok-blog-editorial="categories-v1"></div>
    <div data-rustok-blog-editorial="featured-v1"></div>
    <div data-rustok-blog-editorial="categories-v1"></div>
  `), { slots: ["categories-v1", "featured-v1"], latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: false, featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
});


test("only the first live latest articles slot selects the count, category and layout", () => {
  assert.deepEqual(readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="1">not a live slot</div>
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="3" data-rustok-blog-latest-layout="list" data-rustok-blog-latest-category=" 00000000-0000-4000-8000-000000000003 "></div>
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="5"></div>
  `), { slots: ["latest-v1"], latestLimit: 3, latestList: true, latestCategoryId: "00000000-0000-4000-8000-000000000003", storyBylines: {}, rootCategoriesOnly: false, featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
  for (const value of ["", "auto", "0", "50", "2x", " 5", "5\n"]) {
    assert.deepEqual(readBlogEditorialPlan(
      `<div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-limit="${value}"></div>`,
    ), { slots: ["latest-v1"], latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: false, featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
  }
});

test("only the first live category slot sets depth, limit and published mode", () => {
  assert.deepEqual(readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="all">not a live slot</div>
    <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="roots" data-rustok-blog-category-limit="6" data-rustok-blog-category-content="published"></div>
    <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="all"></div>
  `), { slots: ["categories-v1"], latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: true, categoryLimit: 6, publishedCategoriesOnly: true, featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
  assert.deepEqual(readBlogEditorialPlan(
    '<div data-rustok-blog-editorial="categories-v1" data-rustok-blog-category-depth="invalid"></div>',
  ), { slots: ["categories-v1"], latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: false, featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
});

test("only the first live featured slot selects its source and cover layout", () => {
  assert.deepEqual(readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-source="auto">not a live slot</div>
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-source="pinned" data-rustok-blog-featured-layout="wide" data-rustok-blog-featured-slug=" chosen-article "></div>
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-featured-source="auto" data-rustok-blog-featured-slug="ignored"></div>
  `), { slots: ["featured-v1"], latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: false, featuredPinnedOnly: true, featuredWide: true, featuredSlug: "chosen-article" });
});

test("only the admitted story markers can configure independent card bylines", () => {
  const plan = readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-byline="hidden">static content</div>
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-byline="author"></div>
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-byline="hidden"></div>
    <div data-rustok-blog-editorial="categories-v1" data-rustok-blog-story-byline="hidden"></div>
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-byline="date"></div>
  `);
  assert.deepEqual(plan.storyBylines, { "featured-v1": "author", "latest-v1": "date" });
  assert.deepEqual(readBlogEditorialPlan(
    '<div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-byline="unknown"></div>',
  ).storyBylines, {});
});

test("only the first live story of each kind can hide its excerpt", () => {
  const plan = readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-excerpt="hide">static text</div>
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-excerpt="hide"></div>
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-story-excerpt="show"></div>
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-story-excerpt="unknown"></div>
  `);
  assert.deepEqual(plan.hiddenExcerpts, ["featured-v1"]);
});

test("the editorial search block is admitted on its own and only once", () => {
  assert.deepEqual(readBlogEditorialPlan(`
    <template><div data-rustok-blog-editorial="search-v1"></div></template>
    <div data-rustok-page-builder-storefront>
      <div data-rustok-blog-editorial="search-v1"></div>
    </div>
    <div data-rustok-blog-editorial="search-v1">static content</div>
    <div data-rustok-blog-editorial="search-v1"></div>
    <div data-rustok-blog-editorial="search-v1"></div>
  `), { slots: ["search-v1"], latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: false,
    featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
});

test("only the first admitted search marker configures its category scope", () => {
  const id = "00000000-0000-4000-8000-000000000003";
  const plan = readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-search-category="wrong-slot"></div>
    <section data-fly-page-body><div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category="nested"></div></section>
    <div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category="static">Text</div>
    <div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category=" ${id} "></div>
    <div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category="duplicate"></div>
  `);
  assert.equal(plan.searchCategoryId, id);
  assert.equal(plan.latestCategoryId, null);
  assert.equal(readBlogEditorialPlan('<div data-rustok-blog-editorial="search-v1" data-rustok-blog-search-category=""></div>').searchCategoryId, "");
});

test("only the first admitted latest slot supplies its tag filter", () => {
  const plan = readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="featured-v1" data-rustok-blog-latest-tag="Wrong slot"></div>
    <template><div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-tag="Nested"></div></template>
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-tag=" Rust Core "></div>
    <div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-tag="Duplicate"></div>
  `);
  assert.equal(plan.latestTag, "Rust Core");
  assert.equal(readBlogEditorialPlan('<div data-rustok-blog-editorial="latest-v1" data-rustok-blog-latest-tag=" "></div>').latestTag, undefined);
});

test("the archive link is an independent editorial slot", () => {
  const plan = readBlogEditorialPlan(`
    <template><div data-rustok-blog-editorial="archive-v1"></div></template>
    <section data-fly-page-body><div data-rustok-blog-editorial="archive-v1"></div></section>
    <div data-rustok-blog-editorial="archive-v1">Authored content</div>
    <div data-rustok-blog-editorial="archive-v1"></div>
    <div data-rustok-blog-editorial="archive-v1"></div>
  `);
  assert.deepEqual(plan.slots, ["archive-v1"]);
});

test("custom archive copy comes from the first admitted marker and stays bounded", () => {
  const plan = readBlogEditorialPlan(`
    <div data-rustok-blog-editorial="rss-v1" data-rustok-blog-archive-label="Wrong slot"></div>
    <div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label="Text">Not empty</div>
    <div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label=" Читать &amp; выбрать "></div>
    <div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label="Duplicate"></div>
  `);
  assert.equal(plan.archiveLabel, "Читать & выбрать");
  for (const invalid of [" ", "Line&#10;two", "X".repeat(81), "🚀".repeat(41)]) {
    const plan = readBlogEditorialPlan(`<div data-rustok-blog-editorial="archive-v1" data-rustok-blog-archive-label="${invalid}"></div>`);
    assert.deepEqual(plan.slots, ["archive-v1"]);
    assert.equal(plan.archiveLabel, undefined);
  }
});

test("editorial RSS does not depend on a feed or directory slot", () => {
  assert.deepEqual(readBlogEditorialPlan(`
    <template><div data-rustok-blog-editorial="rss-v1"></div></template>
    <div data-rustok-blog-editorial="rss-v1">not an empty slot</div>
    <div data-rustok-blog-editorial="rss-v1"></div>
    <div data-rustok-blog-editorial="rss-v1"></div>
  `), { slots: ["rss-v1"], latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: false,
    featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
});

test("the first empty editorial tags slot owns its display limit", () => {
  assert.deepEqual(readBlogEditorialPlan(`
    <template><div data-rustok-blog-editorial="tags-v1"></div></template>
    <div data-rustok-blog-editorial="tags-v1" data-rustok-blog-tag-limit="4">authored text</div>
    <div data-rustok-blog-editorial="tags-v1" data-rustok-blog-tag-limit="8"></div>
    <div data-rustok-blog-editorial="tags-v1" data-rustok-blog-tag-limit="4"></div>
  `), { slots: ["tags-v1"], tagLimit: 8, latestLimit: null, latestList: false, latestCategoryId: null, storyBylines: {}, rootCategoriesOnly: false,
    featuredPinnedOnly: false, featuredWide: false, featuredSlug: null });
});

test("route-bound Forum slot excludes occupied, nested and inert marker lookalikes", () => {
  const invalid = `
    <!-- <div data-rustok-forum-workspace="v1"></div> -->
    <template><div data-rustok-forum-workspace="v1"></div></template>
    <section data-fly-page-body><div data-rustok-forum-workspace="v1"></div></section>
    <div data-rustok-forum-workspace="v1">content</div>
    <div data-rustok-forum-workspace="v2"></div>
  `;
  assert.equal(hasForumWorkspaceSlot(invalid), false);
  assert.equal(hasForumWorkspaceSlot(invalid + '<div data-rustok-forum-workspace="v1"> </div>'), true);
});

test("category and topic markers are independent of the workspace marker", () => {
  assert.deepEqual(readForumWorkspacePlan(
    '<div data-rustok-forum-workspace="categories-v1"></div>' +
    '<div data-rustok-forum-workspace="topics-v1"></div>'
  ), { workspace: false, categories: true, topics: true, opening: false, replies: false, outline: false, tags: false, composer: false, breadcrumbs: false, actions: false, newTopic: false, listingHeader: false, feedFilters: false, relatedTopics: false });
});

test("topic opening, replies and outline markers work without a workspace marker", () => {
  assert.deepEqual(readForumWorkspacePlan(
    '<div data-rustok-forum-workspace="opening-v1"></div>' +
    '<div data-rustok-forum-workspace="replies-v1"></div>' +
    '<div data-rustok-forum-workspace="outline-v1"></div>' +
    '<div data-rustok-forum-workspace="tags-v1"></div>'
  ), { workspace: false, categories: false, topics: false, opening: true, replies: true, outline: true, tags: true, composer: false, breadcrumbs: false, actions: false, newTopic: false, listingHeader: false, feedFilters: false, relatedTopics: false });
});

test("a tag-only assignment retains the route-owned workspace", () => {
  const plan = readForumWorkspacePlan('<div data-rustok-forum-workspace="tags-v1"></div>');
  assert.equal(plan.tags, true);
  assert.equal(plan.workspace, false);
});

test("composer-only assignment admits just the route-owned reply form", () => {
  const plan = readForumWorkspacePlan('<div data-rustok-forum-workspace="composer-v1"></div>');
  assert.equal(plan.composer, true);
  assert.equal(plan.workspace, false);
  assert.equal(readForumWorkspacePlan('<div data-rustok-forum-workspace="composer-v1">occupied</div>').composer, false);
});

test("breadcrumbs-only layout is admitted without a workspace marker", () => {
  const plan = readForumWorkspacePlan('<div data-rustok-forum-workspace="breadcrumbs-v1"></div>');
  assert.equal(plan.breadcrumbs, true);
  assert.equal(plan.workspace, false);
  assert.equal(readForumWorkspacePlan('<div data-rustok-forum-workspace="breadcrumbs-v1">occupied</div>').breadcrumbs, false);
});

test("a topic actions-only layout can mount the existing owner workspace", () => {
  const plan = readForumWorkspacePlan('<div data-rustok-forum-workspace="actions-v1"></div>');
  assert.equal(plan.actions, true);
  assert.equal(plan.workspace, false);
  assert.equal(readForumWorkspacePlan('<div data-rustok-forum-workspace="actions-v1">occupied</div>').actions, false);
});

test("all eleven independently placed Forum markers survive the public HTML parser", () => {
  const markers = {
    workspace: "v1", categories: "categories-v1", topics: "topics-v1",
    opening: "opening-v1", replies: "replies-v1", outline: "outline-v1",
    tags: "tags-v1", composer: "composer-v1", breadcrumbs: "breadcrumbs-v1", actions: "actions-v1", newTopic: "new-topic-v1", listingHeader: "listing-header-v1", feedFilters: "feed-filters-v1", relatedTopics: "related-topics-v1",
  };
  for (const [key, marker] of Object.entries(markers)) {
    const markup = `<div data-rustok-forum-workspace="${marker}"> <!-- empty --> </div>`;
    const plan = readForumWorkspacePlan(markup);
    assert.deepEqual(Object.keys(plan).filter(k => plan[k]), [key]);
    assert.equal(readForumWorkspacePlan(`<template>${markup}</template>`)[key], false);
    assert.equal(readForumWorkspacePlan(`<div data-rustok-forum-workspace="${marker}">occupied</div>`)[key], false);
  }
});
