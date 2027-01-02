# Next Admin Documentation

> **MANDATORY FOR AI AGENTS — Read these guides BEFORE any code changes:**
>
> **FSD Architecture:** This app follows **Feature-Sliced Design** (FSD) layers: `app`, `shared`, `entities`, `features`, `widgets`.
>
> **Module Ownership:** Module business UI must NOT be placed in `apps/next-admin/src/`. It belongs in `apps/next-admin/packages/*` or `@rustok/*-admin` packages.
>
> **IMPORTANT RULES:**
>
> - **DO NOT write custom components** — check existing components in `src/shared/ui` and `packages/*` first
> - **DO NOT invent custom i18n** — use host-provided `x-rustok-effective-locale` and `@rustok/next-fluent`
> - **DO NOT duplicate transport/auth** — use shared contracts in `src/shared/api` and `src/shared/lib`
> - **DO NOT create starter-only routes** — `billing`, `exclusive`, `workspaces` must return `notFound()`
>
> **Related Guides for Rust Module UI Packages:**
>
> - [FFA Architecture Guide](../../../docs/UI/module-package-architecture.md) — explains **FFA** (Fluid Frontend Architecture) for Rust module packages
> - [Implementation Guide](../../../docs/UI/module-package-implementation.md) — internal libraries, i18n, file structure for Rust packages

Local documentation for `apps/next-admin`.

## Purpose

`apps/next-admin` is the Next.js admin host for RusToK. It provides the React/Next path for the admin panel, works in parallel with `apps/admin`, and mounts module-owned/admin-owned packages instead of moving module UI inside the host.

`apps/next-admin` is a Next.js composition host, not an FFA surface or a module-owned UI package. It maintains shell, routing, context composition and contract parity with Leptos Admin without moving module-specific workflows into the host.

## Boundaries of Responsibility

- own the Next.js admin host, routing and shared integration layer;
- mount package-owned admin surfaces from `packages/*`;
- use canonical frontend contracts for auth, GraphQL, forms and shared UI;
- maintain parity with `apps/admin` at the platform contract level;
- keep admin shell navigation in parity with Leptos Admin: `Overview`, `Management`,
  `Module Plugins`, `Account`, with module-owned items remaining registry-driven
  and filtered by enabled module slug;
- do not pull module-owned business UI into host code.

## Runtime contract

- the root document theme is represented by the effective `dark` class;
  bundled CSS owns native color scheme and transition suppression, and the
  browser theme-color meta follows the class after hydration. The App Router
  owns pending route content through a native, localized progress control.
  No root NProgress runtime or custom inline meta bootstrap is shipped.
  the Next proxy now issues one request-local nonce, strips caller policy
  headers, and forwards the strict target policy to the renderer. Theme
  initialization uses the actual document nonce across RSC navigation.
  Production uses report-only delivery pending authenticated interaction
  acceptance; `RUSTOK_STRICT_CSP=1` enforces the identical production target.
  The isolated richtext frame and reserved Auth.js API retain their owner
  boundaries. The authenticated module-navigation browser fixture runs the
  same enforced target; shell disclosures use native button/hidden semantics
  with stable ARIA associations rather than runtime-measured styles. The
  shared page and upload scroll container uses native overflow/scrollbars
  and keyboard scrolling instead of Radix viewport-injected styles. Admin
  schema consumers use the host Zod facade with jitless validation configured
  before construction, preventing dynamic JavaScript compilation without
  relaxing validation. Header and sidebar share a class-positioned account
  menu instead of the Radix popup: keyboard navigation, outside dismissal,
  focus return, profile navigation and the existing confirmed logout
  boundary are preserved. The native command dialog owns keyboard focus,
  background inertness and modal dismissal; the existing root shell owns
  the static document scroll lock. Local navigation commands are derived
  from the current filtered registry, retain the locked Fuse matcher and refuse
  ambiguous shortcut sequences; remote search uses the existing session-bound
  GraphQL gateway and query/generation-fenced responses and click tracking.
  KBar and its runtime-positioned virtual rows are removed. The mobile
  navigation and information panels use one controlled native modal sheet with
  static viewport-bounded placement, accessible labels and close control,
  Escape/backdrop dismissal, original focus return, and native inert background.
  Route and breakpoint transitions clear mobile-open state without altering
  the desktop layout. Expanded and mobile navigation no longer instantiate
  Radix tooltips. Collapsed desktop navigation uses localized native top-layer
  labels anchored by scoped static CSS, with hover, keyboard focus, Escape
  dismissal and native title fallback for browsers without anchor support.
  The navigation label is already the accessible name of its control; the
  duplicate visual label is hidden from assistive technology. Module overlay
  interactions still require scoped acceptance. The two destructive-confirmation
  consumers (Blog category deletion and Auth invitation revocation) share
  the controlled native alert dialog, with safe initial Cancel focus, no
  backdrop dismissal, static bounded layout, and owner-controlled cancellation
  and receipt settlement. The Blog owner now serializes writes and refreshes
  the owner list after either confirmed or unconfirmed deletion. Ordinary
  form dialogs and nested overlays still require independent acceptance.
  Default enforcement, remaining overlay interactions and deployed evidence
  remain open;

- the host notification store (`@/shared/ui/toast/store`) owns transient
  success, error, warning and upload promise notifications for all mounted
  packages; the root Toaster renders bounded static-class flow layout, with
  accessible announcements and localized dismissal. Modules do not ship
  separate toast providers or styles;
- canonical FSD layers for host: `app`, `shared`, `entities`, `features`, `widgets`;
- backend integration goes through `apps/server` and shared transport packages;
- the shared Apollo client disables in-flight query deduplication: Apollo's
  default key excludes tenant, actor and locale headers, while the client is
  shared by endpoint. Query results also use `no-cache` and HTTP `no-store`;
- effective locale is selected by the host/runtime layer via `x-rustok-effective-locale`
  and `@rustok/next-fluent`; module-owned packages read the host-provided locale, not a cookie/query fallback chain;
- the proxy forwards the same resolved locale through next-fluent's
  `x-next-locale` request header so server components and the top-level provider
  load the same language on each request;
- user language selection in Next Admin is stored in the host-owned cookie `rustok-admin-locale`;
  middleware normalizes the effective locale in order `?locale` → cookie → `x-rustok-effective-locale`
  → `Accept-Language` → `en`, and the header and auth screens use the shared native select control, with static classes
  instead of Radix popup runtime style attributes;
- global admin search uses `rustok-search` as a host-level capability;
- shared SEO operator/headless contract must also go through the backend surface:
  registry-backed target descriptors are read from GraphQL `seoTargets`, not from host-local slug mapping;
- Transition cards delegate commands to the mounted workspace. Current checkpoint, selection and scope gate dispatch; transition reads cannot overwrite a newer selection, and explicit same-input retries retain their UUID until confirmation. Completion or uncertain failure triggers owner reconciliation. Toggle/install/uninstall/upgrade similarly retain UUIDs for identical input and revision within the mount; no cross-mount or automatic retry is introduced. The native upgrade acknowledgement and candidate build progress distinguish candidate preparation from serving activation.
- Static platform composition, tenant toggle, settings, transition and Recovery commands share one synchronous, exact mounted-scope lease through owner reconciliation. Older poll responses and previous-scope completions cannot publish into or release a newer command. Settings retain the exact normalized payload/revision UUID across dialog replacement; Recovery retains its exact operation/action revision and UUID across tab remount. An uncertain or mismatched reply always triggers owner reads before another lifecycle write; a successful command receipt may acknowledge a revision even if its child dialog has unmounted. Registry governance uses the same workspace lease without requiring tenant lifecycle admission. It accepts governance policy only from a confirmed exact module-detail read (not the paged catalog), and request actions also require the scoped publish-status revision. Before dispatch, re-read the named request or release/owner binding and invalidate any reviewed confirmation if its evidence changed. Exact REST command keys stay in the parent session scope through panel remount; validate receipt action, dry-run, slug, request/version and result shape before settling a key. After a live or uncertain outcome reread the exact detail and request status. Reject, request-changes, hold and resume forward the reviewed `expectedRequestRevision` and key together; a newly reviewed revision is a distinct command, and stale decisions fail the owner CAS. Validate also forwards the exact reviewed revision, UUID and explicit retry intent, and uses the owner-advertised action for worker-failed requests. Approve likewise forwards the reviewed revision, displayed effective publisher ID and UUID, submits override reason/code only when the reviewed owner policy requires them, and is advertised only for an independent platform reviewer. Release yank/unyank and owner transfer use owner-issued monotonic lifecycle revisions in both confirmation and command identity, and verify the exact live receipt state. Browser preflight never substitutes for owner CAS. Catalog metadata/signature presence is not proof of cryptographic verification. Unconfirmed composition responses trigger owner reconciliation, not automatic replay; a failed active-build read does not establish absence. Tenant lifecycle commands use the confirmed tenant registry/installed projection independently of host-global build authority; platform composition still requires confirmed idle build state. Failed build and history observations discard their prior entries and display unavailable, not an empty build list. Acknowledged lifecycle revision floors survive subsequent polls for the mounted scope; a missing registry row is not reconciled while installed composition still contains the module.
- Module polling and explicit refresh share one reconciliation path. It reads the owner build state every five seconds while active and every thirty seconds while idle, including builds started by another operator. After observing the build it rereads the registry and installed composition together, so completion does not leave the old installation list on screen. Failed composition reads preserve the last confirmed rows and block platform composition controls; build history failure does not block them. Leptos uses the same polling cadence, with optional WebSocket hints.
- Static operator inventory (registry, installed composition and tenant overrides)
  uses owner-provided pages of at most 100 rows. Both clients require the same
  snapshot and total on each page, discard incomplete reads and reject a
  saturated owner scan instead of treating absent rows as missing. This is
  separate from the enabled-slug navigation feed.
- The module workspace uses one catalog publisher for filters, reconciliation and polling. Only the latest request in the same mounted API scope can publish; periodic polling does not overlap an active orchestration refresh or catalog read, and explicit reconciliation supersedes older reads.
- The Marketplace tab has a separate tenant artifact admission workspace,
  consuming the browser-safe preview/confirm REST contract through the fixed
  `/api/rustok/artifact-admission` gateway. Both operations require
  same-origin bounded JSON, the current expected session lineage and
  gateway-derived direct tenant credential; backend redirects and cookies
  are not forwarded. The operator selects an exact non-yanked Optional
  registry release, reviews root/dependency digests, grant names and policy
  revisions, and explicitly confirms with one immutable digest/UUID. Unknown
  outcomes and pending permission registration retain the exact command for
  manual retry within the mounted session/tenant scope. The write shares the
  workspace lease through reconciliation; previous-scope replies cannot
  publish. This is admission, never a platform candidate or activation.
- The Marketplace installation inventory consumes the same owner projection
  and protected commands as Leptos. Tenant-owned installations support
  reviewed governed activation, tenant enable/disable, deactivation, inactive
  uninstall and exact direct-predecessor rollback. Inherited active Optional
  platform rows permit tenant intent only; the exact intent CAS and installation
  revisions are distinct. The shared write lease covers reconciliation;
  stale read generations and prior session/tenant responses cannot publish or
  confirm an altered review. Uncertain operations retain their original UUID
  and reviewed request; owner receipts are not actual runtime availability.
- the host module operator page reads `marketplaceRegistryFreshness` through
  `src/shared/api/modules.ts` and renders the same minimized operator evidence
  as Leptos; it does not read aggregate readiness or registry endpoints;
- the shared module-toggle helper sends the owner-issued lifecycle revision with
  a UUID idempotency key and validates the returned slug, requested enabled
  state and lifecycle revision before confirming success; tenant, actor, permission, correlation, replay, and lifecycle error
  semantics remain authenticated server and owner responsibilities rather than
  Next-local state. After a committed toggle the list rereads the registry in
  the same tenant scope because an owner toggle can affect other entries.
  A stale or failed read does not erase the last confirmed rows or authorize
  another toggle; a receipt confirms intent, not effective availability;
- opening module settings reads the current tenant module snapshot and its
  revision together; a failed or missing read blocks editing instead of
  substituting empty settings, and responses from a previous session are ignored.
  Settings declaring required modules appear only while every required module
  is effective in the current owner policy. Disabled values are omitted from
  editor controls and JSON, but preserved losslessly from the last owner snapshot
  when saving; manually supplied disabled values are discarded. Visibility changes
  close the editor and invalidate pending UI receipts, so reopening obtains a
  fresh snapshot.
  Commerce Shop address inputs read the exact enabled site-language selection
  from the tenant owner. Each field edits only its locale's one-segment route;
  clearing it removes the override and restores /shop. The server still owns
  validation and route collision policy.
  Formatting, submission and the Forum/Blog field merges preserve the number
  lexemes received by the editor instead of rounding unrelated large integers.
  Forum numeric controls display and write decimal integers losslessly; an
  incomplete or invalid numeric draft blocks saving and JSON editing until it
  is corrected. Empty, invalid, and non-object snapshots are not silently
  replaced or submitted as empty settings. Forum and Blog structured controls
  are disabled while the JSON is invalid or not an object. This is not an
  end-to-end arbitrary-precision guarantee: the owner reads JSON through
  `serde_json::Value`, and domain validation still determines which numbers are
  allowed. A synchronous per-dialog guard prevents duplicate concurrent saves,
  dismissal is blocked while a save is pending, and late responses from an
  unmounted/replaced dialog do not notify the current session. An error is
  presented as an unconfirmed outcome, not proof of rejection. While the dialog
  remains open, editing is frozen and retry resends the exact payload, revision,
  scope and idempotency key. This is not durable retry: closing or reloading
  loses the operation, so the operator must review the current owner snapshot
  before a new attempt. A read alone does not prove an in-flight outcome has
  settled. Settings may contain sensitive values, so a persistent replay
  journal requires a separate secure design and owner outcome contract;
- shell availability is derived only from the owner-issued enabled-module
  projection; lifecycle results do not locally edit the projection. A failed
  policy read offers a localized retry for the current session rather than
  being interpreted as a disabled module. When the dashboard no longer has a
  usable browser session scope, or the GraphQL gateway explicitly rejects
  session admission with HTTP 401 and its sign-in-required marker, it hides the
  shell and offers explicit sign-in. Permission failures, conflicts and outages
  are not sign-in signals. Sign-in returns to the same local dashboard path,
  query and fragment. The screen does not clear Rustok cookies, recover identity
  from those cookies alone, or replay any pending action. The GraphQL `enabledModules` list is capped at 100
  entries without a completeness marker. At the cap, shell and dashboard use a
  separate complete `moduleEffectivePolicy` read, which the server permits only
  with `modules:read`, `modules:list` or `modules:manage`. They validate the
  decision shape and its common revision and use that snapshot alone, not a
  union with the earlier capped result. Users without those permissions, and
  users whose complete read fails, still see an availability error at the cap;
  a public complete projection remains open. The storefront GraphQL adapters
  separately reject capped lists. Leptos storefront shell and generic module-page
  error handling require runtime verification;
- module transition finalization forwards the owner-issued checkpoint revision
  with a fresh UUID idempotency key; dynamic rollback is invoked only from the
  selected active installation contract, never by changing a transition label;
- code must go through canonical FSD paths and shared package boundaries.

Governance actions use the owner-issued publish-request ID and available actions;
the operator workspace shows lifecycle recovery plans but disables retry and
compensation when the owner reports them unavailable; new actions are currently
fail-closed pending execution identity and quiescence evidence. Transition
rollback uses the owner operation identity. Both admin hosts display all active
transition checkpoints, plus a distinct checkpoint selected by URL when present,
and surface read errors. Runtime and browser verification remain required.

## Authentication and session lifecycle

The [Tenant workspace](../../../docs/operations/tenant-runtime-profiles.md#root-tenant-administration)
is registered by the Tenant Admin package at `/dashboard/tenant`. Its
navigation requires an authenticated Root authority observation. The gateway
binds every request to the dashboard document session and uses the current
tenant credential for the admission check and for tenant lifecycle and native
module grant commands.

- First-party login and registration use the Rustok cookie-session REST endpoints.
  The backend issues an HttpOnly envelope containing the rotating token and
  independent 256-bit seed. The BFF relays the exact owner-issued envelope
  in an HttpOnly, SameSite=Lax cookie scoped to `/api`, and stores the
  short-lived access token in an HttpOnly cookie scoped to `/api/rustok`.
  Both are Secure in production. The seed never enters JavaScript, Auth.js
  session claims or logs.
- The credential forms block duplicate submissions from the same mounted form.
  An Auth.js callback acknowledgement is not sufficient: the browser must read
  a session with the exact non-secret form attempt ID and workspace it just
  submitted. An earlier session, even for the same account, cannot confirm the
  new attempt. The attempt ID never authorizes a request and is not sent to
  Rustok. The forms distinguish an explicit credential refusal, a rate limit
  and an unconfirmed outcome. An Auth.js framework error, interrupted reply
  or failed session publication is not a credential refusal. Unknown outcomes
  are not automatically replayed.
- Auth.js contains an identity projection, tenant scope and the last credential
  attempt ID. Rustok access/refresh tokens
  are not exposed by the Auth.js session endpoint or client components.
- Browser GraphQL requests use the same-origin BFF. It ignores browser bearer
  headers, binds tenant scope to the authenticated identity, refreshes expiring
  access credentials server-side, and forwards only the server-held access
  token. Cross-origin requests are rejected.
- The dashboard, Blog, Pages, Media, Search, Cache, Email, Events, Forms, Iggy,
  AI, MCP, Translation, Workflow, Commerce, Forum, OAuth applications, SEO index
  operations, and Product workspaces use the GraphQL gateway.
  Requests carry tenant scope and the expected session ID so the gateway can
  reject actions prepared before an account switch.
  The dashboard is pinned to the document's initial signed session. A
  different Auth.js observation, or a gateway pre-dispatch refusal proving
  the browser session was replaced, hides the old shell and requires a full
  reload on the same address. It must not continue with a new identity in an
  old tab, infer that the old owner session was revoked, or replay a write.
  A generic 409, owner error or ambiguous refresh is not replacement evidence.
- Account profile, password, email, and active-session operations use the same
  observed session ID and tenant scope. A scope change drops the previous
  forms, session list and pending UI results. The profile uses the verified
  owner's `me` query and update receipt, not a browser-supplied Auth.js
  profile patch. The dashboard shares this read between Profile, the header,
  sidebar, and greeting for the active session. A confirmed profile write
  updates those views without rewriting the Auth.js identity projection or
  accepting a late read from the previous observation. A replacement login starts a new
  observation; a missing name falls back to the email address, not the
  sign-in name. This is a per-tab projection, not a way to authorize requests.
  Confirming a new email does not sign out the proving session. The form clears
  the consumed token, reads `me` again through that same scoped gateway, and
  publishes the verified profile only if its email matches the Auth receipt.
  If that read cannot be confirmed, it reports the mailbox change separately
  from the stale dashboard and directs the user to reload, not replay the token.
  A confirmed password change also keeps the proving session, clears the password
  fields and replaces the session-list observation. The form and session card
  share one pending mutation lease per displayed session. Token-based password
  reset remains a separate flow that revokes all sessions.
  For password recovery, a rejected token closes the attempt and offers a new
  link. A timeout or invalid acknowledgement also closes the attempt, but tells
  the user to check whether the new password works. Neither result replays the
  confirmation or alters cookies; terminal forms clear secrets from the
  matching link when browser history replacement is available.
  Public email verification follows the same receipt rules as password recovery:
  only an exact owner acknowledgement shows success, and a lost receipt or
  unusable code closes confirmation without hiding the resend form. Public
  verification does not attach or mutate browser session cookies.
  The session card displays up to 50 entries, verifies the first row's ID
  against the expected session, and requests one lookahead row before offering
  the next page. The current session repeats on every page. Refresh and
  confirmed revocations return to the first page. An incoherent list leaves
  actions unavailable. Deploy the Auth owner before the updated UI.
  Session details show full UTC dates and times. “Last refresh” is the persisted
  credential-rotation time, not evidence that the user is online. The client
  string is shown as reported instead of guessing a browser or device from it.
  Session revocation requires a confirmed receipt; if the result is unknown,
  refresh the list for current state rather than retrying the write.
- The Modules workspace uses the GraphQL gateway for module management and a
  same-origin registry route for the existing REST governance operations.
  The registry route admits only publish-request status, review decisions and
  release governance commands. It validates the session with the same server
  adapter and forwards the original idempotency key on writes. Only a
  confirmed rejection by local session admission can prompt sign-in;
  Registry owner 401s are not interpreted as session loss.
- The AI workspace opens the owner’s `aiSessionEvents` subscription through a
  same-origin stream route. The route validates the session and uses the
  server-held access token for the upstream WebSocket. The browser receives
  newline-delimited events for its selected AI session. A confirmed local
  session refusal before stream creation prompts sign-in for the displayed
  session. Abort, upstream disconnect, and stream errors remain stream
  outcomes, not authentication signals.
- Confirmed logout revokes the expected backend refresh lineage before clearing
  Auth.js and Rustok host cookies. Generic Auth.js signout is not forwarded.
  The Auth backend derives a generation-specific HMAC-SHA256 operation proof
  from the retained seed, resolved tenant UUID and presented refresh token.
  The BFF forwards the envelope unchanged and checks returned seed continuity.
  All replicas derive the same proof without a process-local cache; an
  ambiguous upstream outcome is retried once with identical inputs. A browser retry with the unchanged
  envelope recovers the current successor during the server's 30-second
  grace. If the successor cookie was already applied, the next refresh uses
  a fresh generation-specific proof. Only refresh is retried automatically,
  never the GraphQL operation. An unrecoverable conflict preserves cookies;
  The GraphQL gateway preserves the difference between a request it did not
  forward (for example a session refresh conflict) and a request whose upstream
  response it did not receive. The gateway separately reports when the Rust
  auth middleware received the request but confirmed a terminal direct
  session before GraphQL execution. None of these states is a domain-owner
  write receipt or settles a previous attempt. A sign-in request does not
  clear cookies or a pending write journal.
  From a gateway response, the dashboard prompts for sign-in only on an explicit signal:
  a local session-admission 401 or the owner's marked direct-session 401 for
  a request sent with server-held credentials. This also applies when an
  already-open workspace receives the refusal. Only requests scoped to the
  displayed session can replace that dashboard with the sign-in prompt;
  responses from a previous login cannot affect the replacement. The
  notification stays in the current document and neither clears cookies nor
  resends any operation. Unmarked 401 responses and permission failures
  remain ordinary errors.
  The gateway generates its own markers and never relays the owner's marker
  or retries the operation. An older Rust API without the marker still
  denies access; the dashboard cannot identify the denial as terminal.
  Rejected refreshes never emit a clearing cookie; a later response could otherwise erase a new session. Refresh responses
  must match the Auth.js subject before being persisted. Backend redirects are
  refused to avoid forwarding credentials to another destination.
  Cutover requires stopping old backend and BFF writers and revoking/re-signing-in
  old sessions; the new backend does not accept legacy bare cookies or explicit
  cookie refresh proof headers. A successful logout requires the explicit ok body.
  Full browser/BFF/backend failure injection and cross-replica tests remain
  pending; post-grace recovery and stale response ordering are not guaranteed.
- Self-service email changes require the current password and a one-time token
  sent to the new mailbox. The old address remains active until confirmation;
  confirmation verifies the new address, revokes other sessions and delegated
  OAuth tokens, and notifies the previous mailbox.
- HMAC-SHA256/HKDF-SHA256 and Argon2id are not JWT signing alternatives; the
  backend selects an admitted RS256 or ES256 access signer; the BFF does not select it.

A profile form save sends an explicit empty name when the field is cleared.
Omitting the field or sending null leaves its stored value unchanged.

### Public email verification

Confirming an email only verifies the account named by the token. Next Admin
does not sign out or promote the browser's existing session. The completed screen
removes the token from the URL and offers fresh sign-in. Lifecycle requests send
no cookies and use an origin-only referrer so the same-origin admission check
can work without receiving the token-bearing page URL. The lifecycle proxy
acknowledges success only on the owner's HTTP 200 with `status: "ok"`; a
provisional HTTP 202 is not rewritten into a success response.

### Password reset acknowledgement

The public reset response confirms only that Auth changed the recovery
account's password and revoked that account's server sessions. The Next Admin
proxy never clears the browser's cookies in response; it cannot bind the reset
token's account to the session currently open in the browser. Fresh sign-in
replaces the local credentials. A lost response, timeout or invalid owner
acknowledgement is unconfirmed, not a definitive rejection. The reset screen
clears the submitted token and password, removes the token from the URL and
offers sign-in rather than replaying the old confirmation.

### Two-tab session regression

Use a disposable local Rust server and a verified test admin account; do not
point this suite at a production or shared API. With app dependencies and
Chromium installed, stop any Next dev process using the same checkout and
set `RUSTOK_AUTH_E2E_TENANT`, `RUSTOK_AUTH_E2E_EMAIL`, and
`RUSTOK_AUTH_E2E_PASSWORD` in your shell. Run from the repository root:

```sh
npm --prefix apps/next-admin run test:e2e:auth
```

The runner starts Next on loopback port 3517 and a test-only loopback proxy
on port 3516. It forwards to the live Rust API at `http://127.0.0.1:5150`
or `RUSTOK_AUTH_E2E_API_ORIGIN` (an explicit HTTP origin on IPv4 loopback).
The fixture uses two tabs in one browser context and removes only the
short-lived access cookie to trigger refresh without waiting for TTL. It
waits for the two refresh requests, drops one already-successful owner
response, then checks both authenticated reads, the unchanged session identity,
and confirmed logout through the UI. The proxy records only status codes and
counters. Traces, screenshots, and videos are disabled for this suite.

A second scenario drops the owner's first successful logout response. The
browser must show an unconfirmed outcome and keep its existing credentials
until the operator explicitly retries logout. The retry receives the owner's
idempotent confirmation, clears the local session, and returns to sign-in.

A third scenario removes only the Auth.js identity from an open dashboard
and triggers its normal session recheck. The dashboard must offer sign-in
instead of a policy retry, leave Rustok cookies in place, and return to the
original path, query and fragment after a fresh credential sign-in. The fourth
scenario keeps the Auth.js identity, expires only the Rustok cookies, and checks
the gateway's explicit refusal and the same return path through the real UI.

The verification scenario uses a synthetic owner receipt rather than sending to
a mailbox. It exercises the real Next route and browser, checking origin-only
referrers, unchanged sign-in and a token-free confirmation URL.

The credential form scenario checks that two immediate submissions result in
only one credentials callback.

For scoped delivery validation, the reviewed command
`cargo xtask module test auth --profile browser --client next-admin --case core_admin_session_recovery`
selects only the first two-tab lost-refresh case, with an explicitly opted-in
disposable Next browser origin at `http://127.0.0.1:3517` and fixed backend
at `http://127.0.0.1:5150`. Its
[browser workflow](../../../.github/workflows/xtask-browser-profile.yml)
uses the exact required-owner Core manifest, no embedded Admin or Storefront,
and selected migrations. It requires exactly one passing, unskipped case;
raw auth runner output is not uploaded. The auth runner mounts the development
Next host, not a release-built artifact.
[Run 51843452665](https://github.com/RusTokRs/RusTok/actions/runs/51843452665)
on `77ac965fbf536cf285c274aa5ae4dc6e58fadf0d` reached the logout
confirmation assertion after both recovered reads, the unchanged identity and
cookie-name checks. Logout did not return HTTP 200; the case therefore failed.
The locked Next 16.4.6 `ResponseCookies` parser drops falsy fields, including
the empty value and zero Max-Age of an Auth.js deletion. The host now
validates the raw Auth.js expiration directives instead of that lossy
projection, rejects incomplete or ambiguous chunks, and forwards the original
directives only after owner confirmation. The
[focused logout workflow](../../../.github/workflows/next-admin-logout-cookie.yml)
checks the staging boundary against the locked Next classes and repeats the
single real browser case. [Run 51847889524](https://github.com/RusTokRs/RusTok/actions/runs/51847889524)
on `720cc903f4584cc383515c38ded80a48f8b9bf3c` passed both targeted cookie
staging tests and the scoped lint. Its real Next rerun then passed the
logout HTTP 200 assertion but failed the following response JSON read/check
after the sign-out interaction. The fixture now clones and observes the
actual browser fetch response before the UI can navigate, returning the
original unmodified response to the UI. It retains only the bounded status
and receipt classification plus the Set-Cookie names/count, never cookie
values or raw bodies. It still requires explicit `status: ok`, the expected
expirations, confirmed sign-in navigation and signed-out state in both
tabs; no synthetic logout or bypass is introduced.
[Run 51851591118](https://github.com/RusTokRs/RusTok/actions/runs/51851591118)
on `16cb7af0a81117c7cce99169553d3c0d9b49d9eb` completed the exact
external Next Admin Core case (job 160306643522): 1 passed, 0 failed,
0 skipped. The checked real response, cookie expirations and both-tab
sign-out were confirmed; the disposable resources were cleaned up.
The rest of the suite remains authored but unverified here.
These scenarios use one owner instance and do not cover cross-replica timing,
a refresh response arriving after logout, or failure during local cookie cleanup.

## Ownership contract for module UI

- If a module supplies admin UI, it remains a module-owned package alongside the module or in `packages/*`.
- Host `apps/next-admin` acts only as the composition root.
- Core navigation `apps/next-admin` must not contain module-owned business routes. Each module or capability connects its Next UX through `apps/next-admin/packages/*` / `@rustok/*-admin` entrypoint, and the shell filters items by enabled module slug.
- If a tenant has only `blog` enabled, ecommerce/catalog/product UX must not appear in navigation and must not live as a host-owned starter page.
- Starter-only routes `billing`, `exclusive`, `workspaces` and `workspaces/team` are not public RusTok admin surfaces and must return `notFound()`, not a placeholder UI.
- The same rule applies for core-modules, optional-modules and capability packages.
- Capability-owned surface `rustok-ai` is mounted as a package-owned UI, not as an ad-hoc host feature.
- Route-selection contract must be in parity with `apps/admin`: selection state URL-owned,
  only typed `snake_case` query keys are used, invalid keys do not fallback to the first item,
  and local Next helpers do not invent a separate schema/policy on top of the `rustok-api` contract.

## Packages and Integrations

The Workflow package mounts inspection and execution controls at
`/dashboard/workflows`. Automation owns `/dashboard/automation`, its template
gallery, `new` and `[workflowId]` editor routes. The editor requires both
modules. Workflow remains usable when Automation is disabled.

- shared UI and frontend contracts go through `UI/next` and internal transport/auth packages;
- backend — `apps/server`;
- module-owned Next admin packages live in `apps/next-admin/packages/*`;
- shared API helper `src/shared/api/seo.ts` provides typed access to SEO control-plane: `seoTargets`, diagnostics, sitemap status/jobs, bulk jobs and job detail with REST primary (rollout-gated) + GraphQL secondary path strategy;
- semantic SEO error taxonomy (`BAD_USER_INPUT`, `PERMISSION_DENIED`, `NOT_FOUND`, transport failures) is considered canonical for Next hosts and is reused not only in `next-admin`, but also in Next storefront SEO runtime adapters;
- package naming contract for module-owned admin UI remains `@rustok/*-admin`.
- shared `DataTableShell` uses the owner query's filtered total for a
  server-paginated list. A module with server-validated page parameters passes
  the response's page and size as `serverPagination`. Moving between pages
  leaves the tenant's default size in effect until the operator selects a size.
  The shared table and pagination controls read their UI copy from the host
  Fluent catalogs. Modules provide their own column labels and filter values.
  For an already loaded collection, `clientPagination` applies Grid filtering,
  ordering and page slicing to that collection. Pass the row's stable owner ID
  through `getRowId`.
- Modules can disable column reordering per table using `enableColumnReordering={false}`.
  See the [shared table options](../../../UI/next/README.md#data-tables).

## SEO operator readiness evidence

- Next Admin participates in SEO D8/D9 as the operator host for diagnostics, sitemap/bulk read surfaces and index repair/replay controls.
- Compile-free documentation evidence is tracked from the Next storefront SEO fixture docs sync matrix; live sign-off still requires a running backend sample for semantic error mapping and repair/replay telemetry.
- The required owner sign-off evidence is: REST/GraphQL error-code parity, bounded replay input validation, before/after index delivery counters and no duplicate idempotency transition.

## Platform module dependency preview

Native Install/Uninstall uses the same read-only GraphQL preflight as Leptos.
The dialog shows missing prerequisites, removal blockers and dependencies that
remain installed. The write uses the displayed composition revision; refreshing
the revision behind the dialog would bypass its optimistic lock. The preview
does not install, remove or purge any dependencies.

## Interactions

- `apps/server` provides the API/runtime contract;
- `apps/admin` remains the primary Leptos admin stack and the reference for parity;
- module-owned UI packages are connected as external surfaces, not as host-owned business code.

## Verification

- typecheck/lint runs on `apps/next-admin`
- targeted checks on package-owned admin surfaces
- cross-reference shared contract with `docs/UI/*` and `docs/modules/manifest.md`

## Related Documents

- [Implementation Plan](./implementation-plan.md)
- [Navigation RBAC](./nav-rbac.md)
- [Deprecated Clerk starter reference](./clerk_setup.md) — not an active RusTok auth contract.
- [Themes](./themes.md)
- [Documentation Map](../../../docs/index.md)

### Product editorial transaction

The Product editor transport includes typed locale/value batches in the existing create/update
input.
The editor loads attribute values for each selected locale, retains dirty localized drafts
independently, and coalesces nonlocalized edits into one shared batch.
Publication, document/category changes, values and the success receipt belong to one Product owner
transaction. Source cutover is covered by `verify:product:atomic-save`; browser/backend execution
remains pending in the Product owner plan. Save/status/delete and variant update/delete retain durable browser-local
immutable requests and caller keys through unknown outcomes. Product document retries retain the
original brand bindings as write fields without the brand directory's display data.
Image/Relation/Bundle callbacks do not yet have that retry lifecycle.
The Next app CI job runs the Product package tests through `npm run test:product`.

### Product write acknowledgement and Apollo

The shared GraphQL executor uses Apollo 4 `CombinedGraphQLErrors.errors` with `errorPolicy: all`
and preserves bounded `code`, `retryable` and `outcome` extensions; partial data with an error is
not success. The Product editor transport uses confirmed/rejected/unknown owner outcomes.
Only receipt-finalized domain refusals
marked `outcome: rejected` can release a retained attempt. A generic nonretryable admission or
context error is not a decision about an earlier uncertain commit.

Editorial attempts bind the authenticated tenant/actor snapshot and a caller UUID. Server-side
scope checks bind a retry to its original identity. Successful owner acknowledgement
survives a failed reload of the workspace. The editor keeps its document predecessor until its own
confirmed write, preserving dirty fields after a workspace reload. Child/portal callbacks
are guarded while an editorial attempt is unresolved. Initial money/GraphQL Int admission happens
before retaining the command, leaving invalid scalar drafts editable.

Recovery uses module-owned `editor_intent`, `attribute_recovery` and `variant_intent` URL UUIDs,
separate localStorage journals and exclusive Web Locks in a secure context. Requests persist before IO; explicit retry dispatches the original
operation without validating current fields. Duplicated URLs share an intent and reread its record
under the lock. Pending requests have no automatic expiry; terminal outcomes retain body-free
tombstones and cannot silently become new creates. Storage/lock/identity errors fail closed.

The host passes the route resource explicitly, keys mounts by scope/resource/intent and mounts
recovery-only UI for missing Product reads with a valid intent (including a lost delete response).
No replacement draft is enabled there. Confirmed continuation opens a fresh document under a new
intent; a refused draft can explicitly rotate intent without sending or rebasing fields.

This is an origin-local plaintext Product draft projection, never token storage or owner authority.
Browser clearing/eviction, cross-device recovery and owner receipt retention are not guaranteed;
never clear storage to resolve an uncertain operation. Actual browser/real-backend execution and
durable identities for Image/Relation/Bundle child mutations remain open. See the Product write boundary and owner plan.

### Shared HTTP retry advice

`src/shared/api/http.ts` projects the canonical flat `rustok-web::ErrorBody` for the existing
registry-governance REST helper in `src/shared/api/modules.ts`. `HttpError` retains HTTP status,
public code/message and optional exact `retryable`; `retryableState` is `owner`, `absent` or
`invalid`. Explicit false remains false even on 503, and true remains true on 409. Unknown,
malformed, unreadable, oversized or unfinished metadata never becomes status-derived advice.
The reader accepts at most 16 KiB of UTF-8 JSON within a two-second metadata budget, cancels
oversized/unfinished reads and releases its timer/reader; failed or stalled cancellation is not
an additional wait prerequisite. This is source policy, not measured mounted/browser timing.
HTML/raw/nested diagnostic responses use the caller's static fallback, not response text.

The decoder performs no fetch, transport fallback or write replay, and ignores outcome/key
claims. Existing request bodies, auth/tenant headers, write identities and owner recovery stay
unchanged. This does not change GraphQL extensions, Product write-outcome classification or
native server-function envelopes. Eleven reader regression functions are **unrun**; see the
[canonical HTTP contract](../../../docs/architecture/api.md#http-error-retry-advice).

### Auth.js lineage binding

Auth.js identity carries the non-secret direct Rustok session ID and tenant UUID
from the Auth-issued response. Existing Auth.js identities without this ID
are rejected; sign in again. Refresh/logout forward the expected ID, and both
existing and refreshed access projections must match tenant, subject and session
before GraphQL dispatch. Backend JWT validation remains authoritative. A refresh
409 is non-retryable without re-observation; failed refresh and missing Auth.js
identity never clear Rustok cookies on the GraphQL path.
The host accepts the owner's session receipt only on HTTP 200, then validates
the identity and refresh envelope before persisting cookies. HTTP 408 is
unconfirmed, not a definitive rejection. Only refresh can retry an unconfirmed
request, once with the same original proof and lineage.

Both Rustok cookies use absolute expiries calculated when the owner response
headers arrive, before decoding the body. The access deadline is capped by
the JWT expiry and retains the normal refresh-early margin. The refresh
deadline uses its own owner-issued Max-Age. The host checks both deadlines
before publishing either cookie, so slow decoding, tenant lookup or response
delivery does not restart either TTL. The parsed access expiry only bounds the
host projection; it does not authenticate a JWT.

### Confirmed logout

`POST /api/auth/signout` is the only explicit host logout path. The credentials-only
catch-all forwards only its allowed Auth.js actions, rejects GET signout,
and handles POST signout itself. Exact same-origin Origin and the frozen
expected session ID are required. The authenticated identity, tenant UUID
and refresh envelope must be present and match the owner precondition.
An ambiguous or rejected revocation leaves both cookie sets untouched.
The host requires HTTP 200 and the owner's `status: ok` receipt before
staging cookie expirations. An HTTP 202 does not confirm revocation.
After owner confirmation, the host stages the Auth.js session expirations
through its CSRF-validated handler and stages Rustok cookie expirations without
writing either set to the ambient cookie store. Validate the raw, separate
Auth.js `Set-Cookie` deletion directives: an empty value, a single explicit
`Max-Age=0`, and existing cookie names, including all observed chunks of
the deleted session family. Do not round-trip the deletion through the
locked Next `ResponseCookies` parser because it removes the falsy fields.
Forward the exact owner directives, not new or unrelated cookies. It emits both sets only on the
confirmed response. If either set cannot be prepared, the failure response
emits neither set and the same admitted session can retry. The browser requires HTTP 200
with `status: ok`, rejects redirects, and navigates to sign-in only on
confirmation. Header/sidebar and credential-change flows use the shared
hook; localized failures do not imply a committed password/email change
failed. Rejected sign-in does not clear another existing session.

Staging prevents partial responses assembled by the host, but does not make
browser cookie delivery transactional. Auth.js session reads (GET/POST) and
the final authenticated proxy response are read-only identity observations:
discard Auth.js session-cookie writes, including renewal and deletion of
chunks, while preserving unrelated cookie directives and other headers.
Late observations cannot reissue a logged-out identity or erase a replacement
login. The session projection reports the decoded JWT's actual expiry rather
than a rolling read expiry. Only credential establishment publishes identity;
confirmed logout stages its exact deletion. Concurrent credential establishment
and explicit logout delivery remain separate recovery gates.

### Typed translation namespaces

The Admin catalog is large enough to hit TypeScript's instantiation limit when
next-fluent remaps every message for a namespaced call. The host declaration in
`src/types/next-fluent-namespace.d.ts` prefilters the generated keys by prefix
before stripping the namespace. Runtime translation, generated Fluent keys,
and the library's translator methods and argument rules are unchanged. The
compile-only contract checks both translation entry points and is included in
`npm run typecheck`. Recheck the declaration when updating next-fluent; remove
it once the pinned package scopes the mapped type itself.

### Accept-Language field bounds

The Next admin host parser applies the Rust owner's 4096-byte UTF-8 field
bound, 64 raw-range bound and 64-byte individual locale bound. Individual
ranges containing non-ASCII or forbidden control bytes are ignored before
trimming, including malformed ignored parameters. This does not change host
precedence or the supported-locale allowlist. Run `npm run test:i18n` in this
application to exercise the focused parser regression.

The proxy and request configuration now share `resolveEffectiveLocale` from
`src/i18n/config.ts`. Invalid or unsupported query/cookie/header values cannot
mask a valid lower-priority preference. HTTP ranges are canonicalized by the
pinned next-fluent Unicode locale utility and ranked by exact quality before
matching the host allowlist. Wildcards and q=0 ranges are not positive candidates;
the configured default still applies when no positive supported preference
matches. This is not a full RFC exclusion-based negotiation engine.
