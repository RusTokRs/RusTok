# RusToK Admin (Leptos)

## Purpose

`apps/admin` owns the primary Leptos-based admin application for RusToK.

## Responsibilities

- Provide the primary operator/admin UI for platform and module management.
- Host manifest-driven Leptos admin surfaces from platform modules.
- Keep the Rust-first admin stack functional in parallel with `apps/next-admin`.
- Own the Leptos host adapter for URL-owned module route-selection state.

## Entry points

- `src/main.rs`
- `src/app.rs`
- module wiring generated through `build.rs`
- generic module route `/modules/:module_slug`

## Build composition

Default builds select Blog, Forum, Forms, AI, Order, Commerce and SEO UI through
explicit `ui-*` features. Without default features, `ssr`, `csr` and `hydrate`
do not select these packages on their own. AI uses `ui-ai`; Blog's optional
draft integration uses a weak AI feature edge and cannot activate AI.
Embedded server SSR selects AI UI only with `mod-ai`; manifest-driven
standalone/hydration plans select it only with AI membership. Developer
default Trunk and cargo-leptos profiles retain AI, Order, Commerce and SEO UI.
`ui-order` and `ui-commerce` follow independent reviewed module membership
in native Admin plans. Embedded SSR forwards them from `mod-order` and
`mod-commerce` only when Admin is also selected; render-mode features do not
force either package. SEO similarly requires `ui-seo`, forwarded from `mod-seo`
for embedded Admin; Content membership alone does not activate SEO. Historical
SEO/Content schema contributions are retained separately from runtime selection.
This does not admit live membership changes or prove
physical Core-only composition.
Blog and Forum Install/Uninstall queue candidates from their target snapshots.
Build progress does not change the Installed list or the serving menu. A successful
build is not activation; the running platform keeps its previous selection.

For an isolated release build, run `scripts/build/build-embedded-admin.sh
--offline --tool-root <preinstalled-trunk-root> --target-dir <fresh-target>`
with an explicit `RUSTOK_MODULES_MANIFEST` and its lowercase
`RUSTOK_MODULES_MANIFEST_SHA256`. This uses the same manifest resolver as the
release recipe, stages a digest-checked snapshot, requires the installed
`wasm32-unknown-unknown` standard library, and runs Cargo, npm and Trunk in
offline mode. Provision Trunk 0.21.14, matching wasm-bindgen and wasm-opt,
Node/npm and the dependency caches in the build image before execution. A
cache miss is a build failure, not permission to fetch. Both dependency locks
must remain unchanged. This builds the Admin browser output; it does not
sign, publish, or activate a release.

The separately selected embedded SSR/hydrate release package uses
`scripts/build/build-embedded-admin.sh --hydrate --offline
--wasm-bindgen <locked-cli> --wasm-opt <reviewed-optimizer>
--wasm-opt-sha256 <lowercase-sha256> --target-dir <target>`.
It requires the same explicitly digest-bound Leptos embedded composition,
the locked browser library rather than the CSR binary, and preinstalled
tools. The release packer optimizes WASM and fingerprints the entire
JS/WASM/snippet package before publishing a validated directory.
The native counterpart explicitly selects
`rustok-release-composition server-hydrate <snapshot> <server Cargo.toml>`.
Do not change the snapshot between the two steps. The default `admin` and
`server` modes stay unchanged; no automatic release promotion is implied.


The platform Install/Uninstall controls request a dependency preview before
confirmation. The read-only GraphQL query uses the same operator authorization
as the write and calculates the impact from one saved composition revision.
Missing requirements and installed dependents block confirmation. Dependencies
already installed separately stay installed; nothing is cascaded or purged.
Confirmation forwards the preview revision so a stale plan cannot apply.

The module registry generator reads the build job’s `RUSTOK_MODULES_MANIFEST`
when supplied, or workspace `modules.toml` for ordinary builds. Removed modules
no longer contribute to the generated registry for that build. This does not
change which crates Cargo compiles; that still follows the Cargo feature graph.
The embedded release builder also uses that snapshot to choose hydration
features, so excluded Blog and Forum pages are not compiled into the browser bundle.
When building admin and server together, the release wrapper gives both steps
one staged copy of the snapshot.

The embedded admin build passes its document mount (normally `/admin`) to
the browser router as well as its asset pipeline. The standalone host keeps
root routes such as `/login` and `/dashboard`. Admin links use the mount, but
same-origin API and server-function paths remain separate.

## Interactions

- Uses `apps/server` through GraphQL and Leptos `#[server]` transport paths.
- Mounts module-owned Leptos admin packages from `crates/modules/rustok-*/admin`.
- Runs standalone SSR on Tokio's local runtime so Leptos can schedule local
  tasks during nested route rendering. The shell waits for the owner's module
  policy, and native sidebar disclosures provide navigation without hydration.
- The sidebar lists registered module pages and `nav_item` contributions
  only when the owner enables their module for the current tenant.
  Email, Events (including its Iggy connector), and RBAC use owner-declared
  menu entries. MCP remains a host-mounted capability route.
- Composes cross-module workflows only through public owner contracts; the search page uses product-owned catalog metadata through `SearchAdminComposition` without moving product or search logic into the host.
- Provides route query sanitization/writer policy to `leptos-ui-routing` while `rustok-api` owns the typed admin query schema.
- Stays in functional parity work with `apps/next-admin`, but remains the primary auto-deploy admin stack.

## Docs

- [App docs](./docs/README.md)
- [Platform docs index](../../docs/index.md)

The SSR Auth refresh envelope and transition ownership are documented in
[the host session contract](./docs/README.md#ssr-auth-cookie-transition-ownership).
Native cookie cutover requires old session revocation and fresh sign-in;
mounted browser and replica tests remain pending.

### Users navigation

The Auth manifest declares the Users shell audience with
`nav_permissions_any = ["users:list", "users:create"]`. The Leptos shell and
route use the verified Auth permission projection; the server still
authorizes each read and write. A create-only operator does not receive the
directory list. Other management links keep their existing admission rules.

## Known Limitations / Pending Implementation

Standalone SSR deliberately has no whole-page hydration. The header exposes
an admitted Search workspace link, not an inert autocomplete field. Interactive
search preview submission in the Search owner package still requires a browser
runtime; native document search execution and the remaining script-dependent
shell/account controls need their own verified delivery paths. The account
menu uses a native disclosure and standalone logout submits the rendered
tenant and session lineage to the Auth-owned POST handler, without hydration.
Standalone language, theme and desktop sidebar visibility use independent
host-owned preference cookies and native document forms. Mobile navigation uses
an independent native checkbox and the same permission-filtered sidebar in all
profiles. Remaining module interactions and real browser verification still
require dedicated delivery work.
Embedded hydration and CSR keep interactive header search and browser preferences. See the local implementation plan and
[host documentation](./docs/README.md).
