# RusToK Next Admin

When sign-in interrupts dashboard navigation, the admin host resumes the
original local dashboard URL, including its query parameters. Unrelated or
external callback destinations fall back to `/dashboard`.

## Purpose

`apps/next-admin` owns the Next.js-based admin application for RusToK.

## Responsibilities

- Provide the React/Next admin host for teams working in the Next ecosystem.
- Mount module-owned Next admin packages from `packages/*`.
- The Auth package owns identity workspaces and account navigation. Route
  admission and session infrastructure remain host responsibilities.
- Keep module UX out of core navigation: each module registers its own Next admin entrypoint from `packages/*`/`@rustok/*-admin`, and the shell filters those entries by enabled module slug.
- Stay aligned with the Leptos admin contract without becoming the primary auto-deploy admin stack.
- Keep URL-owned typed route-selection parity with `apps/admin`.

## Entry points

- `src/app/*`
- `src/shared/*`
- `packages/*`
- Next.js App Router entrypoints and layouts

## Local Debug

Run the local debug server against `apps/server` on `http://localhost:5150`:

```powershell
npm.cmd run dev -- --hostname 127.0.0.1 --port 3000 --turbopack
```

Turbopack serves the local admin on IPv4 loopback. The public backend contract remains unchanged: `NEXT_PUBLIC_API_URL=http://localhost:5150`, GraphQL uses `/api/graphql`, and auth uses `/api/auth`.

## Interactions

- Uses `apps/server` as the backend/API provider.
- Works in parallel with `apps/admin` for UI parity and contract validation.
- Mounts package-owned module UI such as `@rustok/*-admin` instead of owning module business UI inline.
- Core shell routes are limited to platform host surfaces. Product, blog, workflow, search, AI and similar module/capability UI must be registered by their module package, so a tenant that only enables `blog` does not see ecommerce-only navigation.
- Package-owned module UI lives under `packages/*`; app routes and navigation registration import package entrypoints, not host-local module feature folders.
- Starter-only dashboard routes that are not part of the RusTok admin contract should return `notFound()` instead of exposing placeholder UI. Current blocked starter routes include `billing`, `exclusive`, `workspaces`, and nested `workspaces/team`.
- Implements the same typed snake_case route-selection contract as the Leptos admin host, but through local Next helpers instead of shared Rust code.
- Shares SEO control-plane API adapters in `src/shared/api/seo.ts` with REST primary (rollout-gated) + GraphQL secondary path reads for targets, diagnostics, sitemap jobs, and bulk jobs.

## CSP shell preparation

The root shell uses class-only light/dark theming and a static stylesheet for
native color scheme and transition suppression. The browser theme-color meta
follows the effective class after hydration; no host inline bootstrap script
or dynamically injected theme stylesheet remains. Next App Router loading
streams a native localized indeterminate progress control instead of
intercepting links with NProgress. Run the focused production-host browser
contract via `npx playwright test --config=playwright.csp-shell.config.ts`.
The same shell owns a single bounded ephemeral notification store at
`src/shared/ui/toast/store.ts`; module packages emit success, error or warning
messages through it, and upload operations use the promise API. The root
Toaster uses normal CSS flow, localized dismissal and accessible messages;
timer lifetime pauses on hover, focus and document visibility.
No runtime toast stylesheet or dynamic positioning is used.
The Next proxy now issues one request-local nonce and forwards the strict
target CSP to the renderer, including next-themes. In production the
response policy is **report-only** by default while authenticated dashboard
and third-party interaction evidence is incomplete. Set
`RUSTOK_STRICT_CSP=1` to enforce the same policy in controlled production-like
validation; no unsafe-inline, eval or plaintext connection source in that
production policy. Development remains unprotected unless opted in, with
dev-only eval/WebSockets. Nonce-bearing documents are private/no-store.
The richtext frame retains its separate isolated policy.
Full authenticated interaction, default enforcement and deployed evidence
remain open.

## Docs

- [App docs](./docs/README.md)
- [Platform docs index](../../docs/index.md)

## Dependency verification — 2026-10-17

Use the checked-in npm lockfile: `npm ci`, `npm run typecheck`, `npm run lint`.
Build/verify `packages/richtext` with its own npm lock before using its shared
frame assets. Next is pinned to 16.4.0 after the latest-main reconciliation; React/React DOM and their types share
19.3.0, ESLint is 9.39.4 and TypeScript is 6.0.3. Tiptap's shared package uses
one 3.30.5 cohort. No `--force` or legacy peer install flags are required, and
Next build-time type errors are no longer ignored. Full host typecheck/lint and
scoped Forum tests pass on the installed graph; browser/runtime acceptance is
separate. See the central richtext plan for dependency evidence and limits.

Docker uses the repository root as its build context:
`docker build -f apps/next-admin/Dockerfile --target production .`.
The npm-only stages retain local file dependency paths, build richtext assets,
and copy the standalone app plus those assets into the image. The old Bun
lockfile is removed. Docker image build/runtime still require external verification.

## Known Limitations / Pending Implementation

Proof-bound BFF refresh relays the Auth-owned HttpOnly token/seed envelope
with bounded same-operation retry. Revoke old sessions before the coordinated
backend/BFF cutover and require a new sign-in. The exact mounted
two-tab response-loss and confirmed logout case passed against a
disposable single Core backend in
[CI 51851591118](https://github.com/RusTokRs/RusTok/actions/runs/51851591118).
Broader browser/BFF/backend and cross-replica race verification, including
late cookie delivery and post-revocation cleanup recovery, remain pending.
See [session lifecycle](docs/README.md#authentication-and-session-lifecycle).

Auth.js identities are bound to the Auth-issued direct session ID and tenant
UUID. Old Auth.js identities require fresh sign-in. Expected-lineage conflicts
refuse refresh/logout and GraphQL dispatch without clearing cookies. Auth.js
generic signout is replaced by the host-confirmed POST flow: owner revocation
precedes both cookie cleanups, and shared UI navigates only on explicit
confirmation. The exact two-tab mounted case is verified; partial cleanup
recovery and wider release acceptance remain pending.
