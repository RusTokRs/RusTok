---
id: doc://docs/security/csp-report-only-inventory.md
kind: security_control_inventory
language: markdown
source_language: markdown
status: active
---
# CSP Report-Only Migration Inventory

## Purpose

This inventory defines the current browser policy, the report collection boundary and the evidence required to preserve the strict default UI CSP while monitoring remaining browser-policy dependencies. Inline scripts and trusted style elements already require a per-response nonce, inline event handlers are blocked, `unsafe-eval` is prohibited and production connections are HTTPS/WSS-only.

No violation in this document is an automatic allowlist request. The preferred resolution is to remove the dependency, move code into a same-origin static asset, attach a per-response nonce/hash to a trusted element, or replace a style attribute with a reviewed CSS class, native element attribute, SVG geometry contract or bounded DOM adapter.

## Collection Contract

- Endpoint: `POST /api/security/csp-report` on the main RusToK server host.
- Accepted formats: legacy `application/csp-report`, Reporting API `application/reports+json`, and JSON-compatible test traffic. A missing Content-Type remains accepted for JSON-compatible traffic; multiple Content-Type header fields, even identical ones, are rejected with HTTP 415.
- Legacy reports may include both `effective-directive` and `violated-directive`; the collector prefers the nonblank effective directive and uses the violated directive only as a fallback. Both fields are decoded independently.
- Duplicate known fields in a legacy envelope, inspected Reporting API envelope or CSP violation body are rejected with HTTP 422, even when equal or spelled using different aliases. Unknown fields remain ignored, as do unrelated report types with unambiguous envelopes. No reports are recorded if a processed entry is invalid. Malformed JSON returns HTTP 400.
- Maximum request body: 64 KiB.
- Maximum processed Reporting API entries: 20 per request.
- The outer security middleware handles the endpoint before tenant and authentication routing.
- The configured public `/api/` rate limiter runs before the unauthenticated collector, so report traffic cannot bypass the normal API abuse budget.
- Responses contain no report body and return `204` for accepted reports.
- Invalid content types, JSON and report shapes are rejected with bounded status codes. A violation body must be an object with a nonblank effective or legacy violated directive; missing and blank directives and positional arrays are rejected. Unknown nonblank directives remain accepted as `other`; only exact script/style directive names and their `-elem`/`-attr` variants enter the corresponding buckets. Legacy directive source lists are ignored for classification.
- The standalone admin process does not advertise a report endpoint it cannot receive; it emits enforced CSP only.

The collector never records `script-sample`, full document paths, URL queries or URL fragments. Structured logs retain only normalized origins, known opaque-URL scheme labels or fixed values such as `inline`, `eval`, `data` and `blob`. Unknown opaque schemes become `opaque`; their attacker-controlled text is never logged. The 512-byte location limit also applies to opaque URL schemes.

## Telemetry Contract

Accepted reports emit structured events with target `rustok.security.csp` and bounded fields:

| Field | Values |
|---|---|
| `report_format` | `legacy`, `reporting_api` |
| `directive` | `script-src`, `style-src`, `connect-src`, `img-src`, `font-src`, `worker-src`, `frame-src`, `frame-ancestors`, `object-src`, `base-uri`, `form-action`, `default-src`, `other` |
| `disposition` | Normalized `report`, `enforce` or `other` value |
| locations | Origin only, fixed keyword, known scheme label, `oversized` marker or `opaque` |
| source position | Optional line and column |
| status | Optional document response status |

The Prometheus family `rustok_module_errors_total` records the same bounded directive or rejection reason with `module="security"` and `severity="warning"`.

## Target Policy Inventory

| Directive | Target sources | Decision |
|---|---|---|
| `default-src` | `'self'` | Baseline deny for unspecified resource classes |
| `script-src` | `'self' 'nonce-<per-response>'` | Only same-origin external scripts and explicitly trusted nonce-bearing inline scripts; inline event handlers and eval are forbidden |
| `script-src-attr` | `'none'` | Inline event-handler attributes are forbidden |
| `style-src` | `'self' 'nonce-<per-response>'` | Only same-origin stylesheets and explicitly trusted nonce-bearing style elements |
| `style-src-attr` | `'none'` | Inline style attributes are forbidden |
| `img-src` | `'self' data: blob: https:` | Remote images remain HTTPS-only |
| `font-src` | `'self' data:` | No remote font origin is currently approved |
| `connect-src` | `'self' https: wss:` | Production permits only secure HTTP and WebSocket connections |
| `worker-src` | `'self' blob:` | Blob workers are retained for current browser runtime support |
| `object-src` | `'none'` | Plugins and embedded object content forbidden |
| `frame-ancestors` | `'none'` | Embedding forbidden |
| `base-uri` | `'self'` | Base URL rewriting restricted |
| `form-action` | `'self'` | Form submission restricted to same origin |

## Trusted Script and Style Element Nonce Boundary

- `rustok-web::CspNonce` creates one UUIDv4-derived nonce per UI response.
- The outer main-server security middleware inserts the nonce into request extensions and uses the same value in enforced and report-only headers wherever a report-only policy applies.
- Reserved API and operator route families are matched on path-segment boundaries, including registry mutations under `/v2/catalog`, protocol discovery under `/.well-known` and the build WebSocket at `/ws/builds`. These use the strict API CSP without UI nonce or report-only headers.
- The OAuth browser documents are explicit method-scoped exceptions: `GET /api/oauth/authorize` and `POST /api/oauth/consent` receive `default-src 'none'; script-src 'none'; style-src 'nonce-<per-response>'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'`. The per-response nonce is copied into the trusted inline style element. The JSON `POST /api/oauth/authorize` and all token, revoke, userinfo and browser-session endpoints remain strict API surfaces.
- In non-production security mode, `GET /api/graphql` serves the GraphQL Playground and receives a separate nonce-backed policy: its inline bootstrap script must carry the response nonce; scripts are limited to jsDelivr, styles to the upstream inline styles plus jsDelivr/Google Fonts, fonts/images to their fixed origins, and connections to same-origin HTTP plus WebSockets. The HTML is `no-store`. Release/production mode returns 404 and `POST /api/graphql` remains strict API CSP.
- Embedded admin processing applies the nonce only to script and style elements in the immutable bundled `index.html`; it is never applied to tenant or user-authored HTML.
- Storefront processing applies the nonce only to the exact JSON-LD opening tag emitted by the typed SEO renderer.
- The standalone admin middleware inserts the same nonce type into Axum request extensions and copies it into the Leptos render context through the UI nonce contract. Its SSR shell intentionally contains no transitional auth bootstrap or hydration script; module-owned server-preview and inline elements consume the context nonce, and browser hydrate/CSR reads the nonce from the trusted script that booted it.
- The classic standalone admin shell intentionally contains no `HydrationScripts`, `AutoReload` or inline style element producer.
- Missing nonce state fails closed to the API deny policy rather than restoring a blanket `unsafe-inline` source.
- The Next storefront proxy issues one request-local nonce per HTML response from 16 Web Crypto random bytes (128 bits); framework scripts and JSON-LD use the same value; published landing CSS uses the same-origin external stylesheet resource. The root layout preserves that HTML document nonce across client-side RSC navigation through `DocumentNonceProvider`. Later requests still receive fresh nonces, but host JSON-LD uses the existing document nonce until a full navigation establishes a new policy. External authored stylesheet links do not depend on the nonce. `apps/next-frontend` locks nonce generation, validation and strict-policy construction with `npm run test:csp`; after a production build, `npm run test:csp-runtime` checks SSR/policy nonce agreement, per-response uniqueness, spoof resistance, no-store caching, plain and dotted HTML 404s, and cacheable Next static assets over HTTP. Browser visual/interaction smoke remains required separately. No Next runtime `<style>` elements are registered; the runtime-style-element ratchet is zero.

## Connection Profile Boundary

- Production environments (`RUSTOK_ENV`, `RUST_ENV` or `APP_ENV` set to `prod`/`production`) use `'self' https: wss:` on both server-hosted and standalone admin surfaces.
- Non-production profiles may additionally use `ws:` for local development.
- Plaintext `http:` is absent from every UI policy.
- Both production hosts reject startup without an explicit `RUSTOK_HTTPS` declaration and emit HSTS when it is present.
- The static CSP gate verifies that the secure source sets cannot regain `ws:`.

## Current Migration State

The default enforced UI policies now use:

- `style-src-attr 'none'`.

The strict parent-document policy is therefore the current executable behavior, not a future rollout variant. The isolated richtext editor frame remains an intentional exception because its dedicated document CSP permits `style-src-attr 'unsafe-inline'` inside the sandboxed editor document only.

### Rust-hosted boundary

`docs/security/csp-inline-style-attribute-exceptions.json` is empty. Its gate observes exactly **0 Rust-hosted style attributes across 0 files** with a non-increasing `0/0` ratchet.

The source gate distinguishes the existing development-only GraphQL Playground
policy from the host policy. It recognizes that constant only while its sole
policy selection still requires the exact GET route, non-production mode and a
response nonce, and the GraphQL handler independently rejects production.
This does not register any Rust-hosted markup exception.

### Next/React boundary

The Next exception register contains no entries and the source gate observes **0 JSX style props / 0 runtime style elements / 0 direct DOM style writes**. Package-owned static host CSS contains containment, capability and Forum fallback rules. Nonempty authored CSS is served through a same-document-path resource: the trusted host proxy accepts an explicit stylesheet request, strips caller-supplied routing capabilities, and rewrites to the internal stylesheet handler. The existing public Pages projection re-admits the tenant, selected Channel and locale, and requires the current artifact hash and effective artifact locale before returning scoped CSS with private/no-store, nosniff and same-origin resource policy. The document path stays the stylesheet URL base, including query-only and relative media references; the stylesheet scope contains that path and exact artifact identity. No inline style or secondary cache is introduced.

The shared `@rustok/next-security` package owns policy building, nonce
issuance and ingress-header stripping for both Next hosts. The storefront
remains enforced in production (or with `RUSTOK_STRICT_CSP=1`). Next Admin
now forwards its renderer nonce/policy and emits the strict target as
`Content-Security-Policy-Report-Only` by default in production. The explicit
`RUSTOK_STRICT_CSP=1` profile emits the identical policy enforced for controlled
validation; production default enforcement is still an open HARD-101 task.
The admin permits secure HTTPS/WSS connections and forbids framing the admin
document, while admitting the separately secured same-origin RichText child
frame. Ingress nonce and both CSP headers are discarded, including normal
API/subresource requests; ambiguous document, dotted path and RSC signals
retain policy handling. Nonce-bearing responses are private/no-store. The
Next Admin process does not advertise a report collector it does not own;
browser violation evidence is collected in the scoped fixture. The reserved
Auth.js API, framework assets and isolated richtext frame retain their own
boundaries. The zero source ratchet does not prove all real-service or
authenticated browser interactions.

### Next admin shell preparation

Next Admin now keeps color scheme and transition suppression in bundled CSS,
synchronizes the browser theme-color meta from the effective class, and uses a
native indeterminate route-loading progress control. The custom root inline
bootstrap and NProgress runtime have been removed. The focused production-host
browser suite checks persisted/system theme and slow-route loading with a
fixture public login-options endpoint; the earlier preparation run was not
an enforced CSP or authenticated dashboard acceptance run. The next-themes framework bootstrap
now receives the root document nonce; client navigation retains that nonce. The former Sonner runtime stylesheet
and dynamic toast positioning are removed: the host owns one ephemeral
notification store and a static-class flow layout with localized dismissal,
live status/alert messages and paused timers for focus, hover and hidden
documents. Pending upload notifications settle their own identity. All
internal callers moved to the host contract, the dependency and old adapter
are removed, and the gate forbids reintroducing them. The production-shell
fixture exercises public reset request success/failure and notification
dismissal/expiry, asserts no inline styles in the notification subtree and
no added runtime styles. [CI 53212127508](https://github.com/RusTokRs/RusTok/actions/runs/53212127508)
passed 5/5 state and 4/4 production browser cases before PR #4967 merged.
The first enforced CI run found two style-attribute violations on the
public sign-in document from its Radix-based language selector. The host
now uses the shared native select, preserving locale cookie, localized
accessible name, and query removal without hidden inline-styled controls.
The scoped browser test verifies the actual locale switch and persistence.
The next focused fixture runs the actual enforced target on public auth
documents, including nonce rotation, real browser refusal, redirects and
isolated frame; a separate production HTTP run checks default report-only
delivery. [Scoped CI 53221530993](https://github.com/RusTokRs/RusTok/actions/runs/53221530993)
passed 19/19 Next Admin cases; [Storefront CI 53221530869](https://github.com/RusTokRs/RusTok/actions/runs/53221530869)
passed 98/98 before PR #4969 merged. The authenticated module-navigation
fixture now runs the enforced policy for real browser login, module admission
and sidebar disclosure interactions. The shell disclosure no longer measures
dimensions or writes style attributes through Radix Collapsible. The first authenticated run
found blocked script and style-element dependencies, while all 19 public
and policy cases passed. Radix ScrollArea injects an unnonced scrollbar
stylesheet on page mount; the shared viewport now uses native overflow,
with a keyboard-scroll regression. The production client bundle contains Zod’s default Function() capability
probe on construction of object schemas (including shared table parsers).
The host facade configures jitless mode before schema construction; all
admin-owned schema imports are migrated, preserving validation rules. A
unit regression rejects even attempted dynamic JavaScript compilation.
[Admin CI 53271355963](https://github.com/RusTokRs/RusTok/actions/runs/53271355963)
passed all 46 focused cases including the three authenticated Chromium
scenarios; [Storefront CI 53271356006](https://github.com/RusTokRs/RusTok/actions/runs/53271356006)
passed 98/98. Header and sidebar now share a static-positioned account
menu: native buttons, hidden state and ARIA association, keyboard navigation,
outside dismissal, and the original confirmed logout action. New Chromium
evidence checks both menus, profile navigation, an unconfirmed owner
logout and confirmed retry. [Admin CI 53283393526](https://github.com/RusTokRs/RusTok/actions/runs/53283393526) passed 47/47 and [Storefront CI 53283393472](https://github.com/RusTokRs/RusTok/actions/runs/53283393472) passed 98/98 before #4971 merged.
KBar 1.0.0 owns body style locking and runtime positioner, animator and virtual row style props. The native command dialog removes these sources, preserving filtered navigation, localized fuzzy matching, keyboard shortcuts, theme actions and session-scoped owner search/click tracking. Source-gate and targeted authenticated interaction evidence are extended. [First Admin CI 53287240093](https://github.com/RusTokRs/RusTok/actions/runs/53287240093) passed 50/51 tests; the new modal case found a fixture assumption that the document must scroll after closing. The root shell already owns static overflow-hidden; the fixture now verifies the original overflow, no style mutation and native inert focus rather than changing the host layout. Redundant CSS lock removed. [Second Admin CI 53289449490](https://github.com/RusTokRs/RusTok/actions/runs/53289449490) passed the corrected focus/inertness/scroll assertions, then found that the theme locator matched both the exact theme command and the intentionally available full-search fallback. Use exact accessible command names, restrict synthetic search results to the two explicit race queries, and split modal/theme, owner search and admitted navigation into three independent strict-CSP cases so each boundary reports its outcome. [Admin CI 53291650376](https://github.com/RusTokRs/RusTok/actions/runs/53291650376) passed all 53 focused cases including the three independent strict-CSP scenarios; [Storefront CI 53291650411](https://github.com/RusTokRs/RusTok/actions/runs/53291650411) passed 98/98 before #4977 merged. Radix Dialog 1.3.1 overlay uses react-remove-scroll 2.7.2, whose scroll-bar owner injects a singleton style element. Mobile sidebar and infobar now share a native controlled dialog sheet, using static width/placement and inert background with the existing shell scroll boundary. Hidden sidebar tooltips are not instantiated on mobile or expanded desktop. Two targeted authenticated Chromium cases verify left/right panels, focus, dismissal, route and breakpoint changes. [Admin CI 53293378226](https://github.com/RusTokRs/RusTok/actions/runs/53293378226) passed 55/55 and [Storefront CI 53293378238](https://github.com/RusTokRs/RusTok/actions/runs/53293378238) passed 98/98 before #4979 merged. The remaining collapsed-sidebar Radix Tooltip 1.4.1 owns Popper 1.4.0 runtime-positioned wrappers. Replace its only host consumer with native top-layer labels scoped to each row's static CSS anchor; hover, focus, Escape, dismissal, and the existing accessible control names remain, with native title fallback when CSS anchors are unavailable. Remove the unused direct Radix Tooltip dependency; other Popper-based module owners remain. Authenticated Chromium verifies the label actually paints outside the clipped sidebar and no inline style is written. [Admin CI 53296627193](https://github.com/RusTokRs/RusTok/actions/runs/53296627193) passed 56/56 and [Storefront CI 53296627167](https://github.com/RusTokRs/RusTok/actions/runs/53296627167) passed 98/98 before #4980 merged. Radix AlertDialog 1.2.1 delegates to Radix Dialog 1.3.1 and its RemoveScroll
runtime style owner. The only two shared confirmation consumers (Blog category
deletion and Auth invitation revocation) now use one controlled native alert
dialog with static viewport bounds, safe Cancel focus, Escape subject to
owner pending state, no backdrop dismissal, and native inertness. Blog
deletion serializes submissions and refreshes the owner read even after an
unconfirmed receipt; neither consumer allows a pending write to disappear
through dismissal. The direct Radix AlertDialog dependency is removed;
ordinary Radix Dialog stays until its nested overlay owners can be reconciled.
Two actual authenticated fixture interactions target confirmation, refusal,
owner receipt, cancellation, and strict CSP; CI pending. Other
authenticated overlays, default enforcement and real-service/deployed
acceptance remain open; the fixture is not deployed evidence.

### Classic admin boundary

The bundled classic admin bootstrap no longer writes `document.documentElement.style`. It toggles only the `dark` class, while `apps/admin/input.css` owns `color-scheme: light` and `color-scheme: dark`; the document declares `<meta name="color-scheme" content="light dark">`.

## Strict CSP Smoke Profile

Browser smoke runs use the current default enforced policy directly; there is no executable `RUSTOK_CSP_STRICT_STYLE_ATTRIBUTES` switch in the current hosts.

The main server and standalone admin enforce `style-src-attr 'none'` by
default, preserve per-response nonces for trusted script/style elements, keep
production connections on HTTPS/WSS, and retain the dedicated isolated richtext
frame exception. Next Storefront enforces its request-local policy in production
(or when `RUSTOK_STRICT_CSP=1`). Next Admin's default production report-only
delivery is a bounded rollout stage; its explicit strict fixture uses the
identical enforcing header, not a style-permissive simulation. Before making
strict enforcement the default, run the authenticated dashboard journeys under
that policy and resolve all unexplained violations. Real deployment smoke
must then use each host's actual production default.

The report-only policy remains independently bounded and continues to surface unexplained `style-src` or `style-src-attr` dependencies without weakening enforced policy. Cross-stack browser evidence remains required across embedded admin, standalone admin, Next admin and storefront journeys; local source gates and the production HTTP nonce test do not satisfy this requirement.

### Required smoke evidence

For every reviewed surface, retain the response CSP header, the browser console output and the bounded collector output. A successful run has no unexplained `style-src`, `style-src-elem` or `style-src-attr` violation and no visual or interaction regression.

| Surface | Minimum journeys |
|---|---|
| Embedded admin | authentication bootstrap, dashboard shell, sidebar/infobar, tables, charts, forms, module build progress |
| Standalone admin | authentication bootstrap, dashboard shell, dark/light theme, tables, charts, forms |
| Next admin | dashboard, overview charts, data tables, progress/toasts, forms, responsive sidebar |
| Storefront | home/module route, JSON-LD page, search suggestions, presets, filters and results |
| OAuth browser flow | authorization HTML, nonce-bearing consent style, approve/deny POST, same-origin form action |
| GraphQL Playground (non-production only) | nonce-bearing inline bootstrap, fixed CDN/font origins, same-origin GraphQL and WebSocket connections, no-store |
| Page Builder | canvas, viewport size/zoom, overlays, selection, resize handles and nested layers |

Rollback for a smoke environment should use the last known reviewed release/policy. Do not restore blanket `style-src-attr 'unsafe-inline'`, `unsafe-eval`, or plaintext connection sources.

## Completed Attribute and Runtime-Style Migrations

- the unreferenced legacy Page Builder `editor/admin_canvas.rs` duplicate was removed;
- modular Page Builder layer indentation uses a bounded class scale;
- Page Builder overlays and resize controls use SVG geometry attributes;
- Page Builder custom viewport dimensions and continuous zoom use SVG `viewBox`/`foreignObject` geometry with native iframe dimensions;
- storefront and forum-admin category accents map validated colors to a finite utility-class palette;
- the admin module build indicator uses native `<progress max="100">` with a clamped numeric value;
- the classic admin theme bootstrap uses classes and stylesheet-owned color-scheme declarations;
- Next textarea resize modes map a closed union to finite classes;
- Next overview skeleton heights are deterministic classes;
- Next Admin notification viewport replaces Sonner with static layout, accessible announcements and a bounded host store;
- shared Next progress uses SVG width geometry;
- the data-table skeleton removed its unused free-form width API;
- Next infobar and sidebar fixed widths, transition state and skeleton widths use classes and data attributes;
- the Next chart adapter uses a finite indicator palette, contains no runtime `<style>` element and no JSX style props;
- the unused data-table pinning style adapter and helper were removed after confirming there was no pinning consumer;
- the Next storefront search surface moved 43 presentation declarations to utility classes with explicit active/error variants.

## Triage Rules

1. Group reports by normalized directive and origin.
2. Reproduce each unique violation in embedded admin, standalone admin, Next admin and storefront browser smoke tests.
3. Classify it as application code, framework bootstrap, third-party dependency or malicious/noise traffic.
4. Remove or replace a source before considering an allowlist.
5. Any new external origin requires a security review, named owner, exact resource purpose and expiry/review date.
6. Never allowlist `unsafe-eval`; replace the dependency or execution path.
7. Never copy a full reported URL, query, fragment or script sample into issues or logs.
8. Never add a nonce through blanket post-processing of tenant or user-authored HTML.
9. Do not advertise a report endpoint from a deployment process that does not own the bounded collector.
10. Do not add a new Rust-hosted `style=` source site; its ratchet is zero.
11. Do not add Next JSX style props or direct DOM style writes; keep both ratchets at zero. The registered runtime style-element ratchet is also zero; do not add a new exception.

## Cross-Stack CSP Acceptance Criteria

The enforced policy is already active on the Rust-hosted surfaces and
Next storefront production. Next Admin emits the strict policy report-only
by default and exercises its opt-in enforced target in production-like
verification. Complete the authenticated boundary evidence and activate
default admin enforcement before calling HARD-101 complete:

- browser smoke for embedded admin, standalone admin, Next admin and storefront produces no unexplained `style-src`, `style-src-elem` or `style-src-attr` violations and no visual or interaction regression;
- the Rust style-attribute register remains empty and its source gate remains at zero;
- the Next gate observes zero JSX style props and direct DOM style writes, and zero registered runtime style elements;
- no production code path requires `eval` or equivalent string compilation;
- the observed external-origin set matches this inventory;
- the CSP reporting endpoint remains bounded and unauthenticated without inheriting tenant context;
- rollback instructions retain the last known safe policy without restoring inline scripts, blanket inline style elements or plaintext connection sources.

## Verification

```bash
node scripts/verify/verify-csp-reporting-contract.mjs
node scripts/verify/verify-csp-inline-style-exceptions.mjs
node scripts/verify/verify-csp-next-style-boundary.mjs

export RUSTOK_CSP_STRICT_STYLE_ATTRIBUTES=true
# Start the normal main-server and standalone-admin smoke environments,
# then exercise embedded admin, standalone admin, Next admin and storefront journeys.

cargo test -p rustok-ui-core
cargo test -p rustok-forum-admin
cargo test -p rustok-forum-storefront
cargo test -p rustok-page-builder-admin
cargo test -p rustok-admin --features ssr app::security
cargo test -p rustok-admin --features ssr app::auth_ssr
cargo test -p rustok-storefront --features ssr
cargo test -p rustok-server services::app_router
cargo test -p rustok-server middleware::csp_reports
cargo test -p rustok-server middleware::security_headers
```
