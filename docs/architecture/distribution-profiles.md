---
id: doc://docs/architecture/distribution-profiles.md
doc_type: current_contract
status: current
owner: platform-architecture
canonical_for:
  - distribution-profiles
language: markdown
---

# RusToK Distribution Profiles Architecture

## 1. Context and Problem Statement

RusToK is an enterprise-grade modular monolith comprising 80+ workspace packages and modules covering diverse business domains: core identity/tenancy, high-integrity e-commerce, content management, social community, marketplace economics, AI automation, and highload enterprise collaboration (SuperApp).

### The Monolithic Build Bottleneck
Compiling all 80+ modules on every developer machine, agent run, or CI gate causes severe operational friction:
- **Build Times:** Full workspace compilation can consume 80%+ of developer and agent turnaround time (often 10–15+ minutes on Windows workstations).
- **Resource Contention:** Multiple concurrent Cargo processes lock the `target/` directory and saturate CPU/disk I/O.
- **Binary Footprint:** Deploying a full monolith for a specialized workload (e.g. headless auth gateway or a focused e-commerce shop) unnecessarily bloats binary size and memory consumption.
- **Blast Radius:** Minor refactorings in decoupled modules (e.g. `rustok-blog`) trigger recompilations of unrelated subsystems if everything is bundled into a single monolithic target.

RusToK addresses this through **First-Class Distribution Profiles (Сборки платформы)**.

---

## 2. Canonical Distribution Profiles

RusToK defines 6 standard platform distribution profiles:

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                           PROFILE MATRIX                                    │
├──────────────┬─────────────────────────────┬────────────────────────────────┤
│ Profile      │ Primary Target Workload     │ Domain Scope                   │
├──────────────┼─────────────────────────────┼────────────────────────────────┤
│ core         │ Minimal Headless Kernel     │ Auth, Tenant, RBAC, Events     │
│ ecommerce    │ Retail, B2B Shop, D2C       │ Core + Products, Orders, Pay   │
│ content      │ Editorial CMS, Media, Blogs │ Core + Pages, Blog, SEO, Media │
│ social       │ Forums & Community          │ Core + Profiles, Groups, Forum │
│ superapp     │ Enterprise Workplace        │ Core + Messenger, Docs, Calls  │
│ global       │ Enterprise Monolith         │ Complete Catalog (All Modules) │
└──────────────┴─────────────────────────────┴────────────────────────────────┘
```

### 2.1 Profile: `core` (Чистое ядро / Headless Kernel)
- **Target:** Microservice auth provider, headless API gateway, tenant management node.
- **Included Modules:**
  - `rustok-auth`
  - `rustok-tenant`
  - `rustok-rbac`
  - `rustok-channel`
  - `rustok-cache`
  - `rustok-outbox`
  - `rustok-events-module`
  - `rustok-email`
  - `rustok-index`
  - `rustok-search`
  - `rustok-modules`
- **Excluded:** All domain commerce, content, social, and collaboration modules.
- **Characteristics:** Ultra-fast build (< 30s), minimal memory usage, zero external domain dependencies.

### 2.2 Profile: `ecommerce` (E-Commerce & Digital Retail)
- **Target:** Modern online stores, multi-region storefronts, B2B procurement portals.
- **Included Modules:**
  - *All `core` modules*
  - **Catalog & Merchandising:** `rustok-product`, `rustok-brand`, `rustok-product-relations`, `rustok-product-bundles`, `rustok-taxonomy`
  - **Pricing & Availability:** `rustok-pricing`, `rustok-inventory`, `rustok-region`
  - **Checkout & Transactions:** `rustok-cart`, `rustok-customer`, `rustok-order`, `rustok-payment`, `rustok-fulfillment`, `rustok-commerce`
  - **Assets & Comms:** `rustok-media`, `rustok-storage`, `rustok-notifications`
- **Excluded:** Messenger, collaborative docs, video calls, blog, forum, marketplace allocation/commission.

### 2.3 Profile: `content` (CMS & Editorial Platform)
- **Target:** Corporate portals, content publishing, knowledge bases, marketing websites.
- **Included Modules:**
  - *All `core` modules*
  - **Publishing:** `rustok-content`, `rustok-pages`, `rustok-page-builder`, `rustok-blog`
  - **Rich Media & Taxonomy:** `rustok-media`, `rustok-taxonomy`
  - **Discussion:** `rustok-forum`, `rustok-comments`, `rustok-reactions`, `rustok-moderation`, `rustok-notifications`
  - **Public author profiles:** `rustok-profiles` and its `rustok-social-graph` dependency
  - **Site tools:** `rustok-navigation`, `rustok-forms`, `rustok-seo`, `flex`
- **Excluded runtimes:** Cart, checkout, payments, inventory, Groups, Messenger, and Calls.

### 2.4 Profile: `social` (Community & Social Hub)
- **Target:** Public or private community forums, member portals, discussion clubs.
- **Included Modules:**
  - *All `core` modules*
  - **Social Graph & Identity:** `rustok-profiles`, `rustok-social-graph`, `rustok-groups`, `rustok-reactions`
  - **Discussions:** `rustok-forum`, `rustok-comments`, `rustok-moderation`
  - **Notifications:** `rustok-notifications`, `rustok-media`
- **Excluded:** E-commerce carts/orders, Notion-grade docs, video calls.

### 2.5 Profile: `superapp` (Workplace & Collaboration SuperApp)
- **Target:** Enterprise communication, internal operations, team collaboration (governed by [Workplace Collaboration SuperApp Plan](./workplace-collaboration-superapp-plan.md)).
- **Included Modules:**
  - *All `core` modules*
  - **Messaging:** `rustok-messenger` (durable history and reconnect, with separate realtime deployment gates in the [owner plan](../../crates/modules/rustok-messenger/docs/implementation-plan.md))
  - **Collaborative Docs:** `rustok-docs` (Loro CRDT, live blocks)
  - **Conferencing & Audio:** `rustok-calls` (LiveKit SFU integration)
  - **Scheduling:** `rustok-calendar` (CalDAV, booking slots)
  - **Issue Tracking:** `rustok-tasks` (Linear-like issue workflows)
  - **Identity & AI:** `rustok-profiles`, `rustok-social-graph`, `rustok-reactions`, `rustok-notifications`, `rustok-ai`, `rustok-mcp`, `rustok-media`
- **Excluded:** Full retail shopping carts, external public checkout.

### 2.6 Profile: `global` (Full Enterprise Monolith)
- **Target:** Comprehensive enterprise deployments, unified local development sandbox, full-suite CI verification.
- **Included Modules:** Union of all supported platform modules:
  - `core` + `ecommerce` + `content` + `social` + `superapp` + `marketplace` (multi-vendor seller, listing, commissions, payouts) + `workflow` + `accounting` + `alloy`.

---

## 3. Module Composition Matrix

| Module | `core` | `ecommerce` | `content` | `social` | `superapp` | `global` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `auth` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `tenant` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `rbac` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `channel` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `cache` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `outbox` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `events` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `search` / `index` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `email` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| `product` / `pricing` / `inventory` | ❌ | ✅ | ❌ | ❌ | ❌ | ✅ |
| `cart` / `order` / `payment` / `fulfillment` | ❌ | ✅ | ❌ | ❌ | ❌ | ✅ |
| `content` / `pages` / `blog` | ❌ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `page-builder` / `seo` / `forms` | ❌ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `profiles` / `social_graph` | ❌ | ❌ | ✅ | ✅ | ✅ | ✅ |
| `groups` | ❌ | ❌ | ❌ | ✅ | ✅ | ✅ |
| `forum` / `moderation` | ❌ | ❌ | ✅ | ✅ | ❌ | ✅ |
| `navigation` | ❌ | ❌ | ✅ | ❌ | ❌ | ✅ |
| `messenger` | ❌ | ❌ | ❌ | ❌ | ✅ | ✅ |
| `docs` / `calls` / `calendar` / `tasks` | ❌ | ❌ | ❌ | ❌ | ✅ | ✅ |
| `ai` / `mcp` | ❌ | ❌ | ❌ | ❌ | ✅ | ✅ |
| `marketplace-*` | ❌ | ❌ | ❌ | ❌ | ❌ | ✅ |
| `workflow` / `accounting` | ❌ | ❌ | ❌ | ❌ | ❌ | ✅ |

---

## 4. Native builds and the installer hand-off

The workload profiles in sections 2–3 describe intended distributions. They
are not a list of installable artifacts or Cargo feature names. For a native
build, select a reviewed manifest snapshot. The
[release composition resolver](../../crates/libs/rustok-manifest/src/bin/rustok-release-composition.rs)
derives the server Cargo features from that snapshot and rejects an effective
module graph that includes modules absent from it. Native release builders
and manual builds use `RUSTOK_MODULES_MANIFEST` to select the snapshot; they
do not rewrite the checked-in `modules.toml` to switch builds.

The [Core and Digital Case pilot](../../scripts/verify/verify-digital-keys-pilot.py)
provides two separate native server builds, with the matching CLI builds
documented in the [installer CLI guide](../../crates/utils/rustok-installer-cli/README.md#core-build).
Core and Digital Case have recorded pre-provisioned Linux first-install
results with a separate controller, executor, and loopback ingress. Those
results do not establish public ingress, Windows installation, multi-node
installation, or replacement and recovery. The
[Windows workflow](../../.github/workflows/native-deployment-windows.yml)
links both server binaries and probes their composition offline; it does not
run the installer against PostgreSQL.

Installation is a separate operation. Before preflight, the trusted host
binds one exact admitted role bundle or verifies a signed base-distribution
receipt for a fresh installation. Apply consumes that bundle; it does not
invoke Cargo, publish artifacts, or select a release by a profile name.
Selecting a build also does not activate its modules for a tenant.
The [installer plan](../../crates/utils/rustok-installer/docs/implementation-plan.md#target-topology-contract)
owns the install and rollout steps.

### Content build input

[The Content release manifest](../../modules.content.toml) adds the editorial
and discussion owners to the current Core composition: Content, Pages,
Page Builder, Blog, Comments, Forms, SEO, Media, Taxonomy, Forum, Reactions,
Moderation, Notifications, Flex, Profiles, Social Graph, and Navigation.
Forum's declared dependencies
(Content, Events, Media, Taxonomy) are already selected. Reactions,
Moderation and Notifications extend Forum via its published providers;
they are not unconditional Forum lifecycle dependencies. Forum topic/reply
reactions remain subject to its `use_reactions` setting. Selecting Reactions
does not by itself register a generic Comments subject provider.

Profiles provides the public user profile; its declared dependencies are
Media, Social Graph, and Taxonomy. Social Graph in turn requires Index and
Events. Navigation uses Channel and owns localized nested menus with bindings
for header, footer, sidebar and mobile. Menu links currently store literal
URLs, not Pages identities, so renaming a Page slug does not update a link.
The existing Moderation schema feature brings Checkout/Commerce migrations
into the inventory without selecting their runtime modules.

The selected Content, Blog, Forum and Comments features compile
`rustok-content-orchestration` with its live bridge. Orchestration and Storage
are libraries, not separately installable entries. Forum's UI packages
remain owner-owned; this input selects the native server without an embedded
UI. It does not change tenant enablement, select a setup-wizard preset, or
prove an installable release.

Resolve its reviewed Cargo features without rewriting the default manifest:

```sh
cargo run --locked --quiet -p rustok-manifest --bin rustok-release-composition -- \
  server modules.content.toml apps/server/Cargo.toml
```

The 30-module input passed the release-selector tests, the Profiles/Media
provider composition guard, and server `cargo check` locally on base
`a02072b47e`. The Cargo graph includes the full orchestration bridge, with
Checkout and Digital Keys present only as migration dependencies.
Build the matching CLI and server separately so Cargo feature unification
cannot mask a mismatch between their migration inventories:

```sh
export RUSTOK_MODULES_MANIFEST="$PWD/modules.content.toml"
features="$(cargo run --locked --quiet -p rustok-manifest --bin rustok-release-composition -- server "$RUSTOK_MODULES_MANIFEST" apps/server/Cargo.toml)"
cargo build --locked -p rustok-cli --no-default-features --features content --bin rustok-cli
cargo build --locked -p rustok-server --no-default-features --features "$features" --bin rustok-server
```

The installer applies the scoped Standard plan; the server must verify that
exact journal read-only before reporting readiness. Run the existing stock
installer fixture with `--content-install-binary SERVER` and the Content CLI
as `RUSTOK_STOCK_INSTALL_CLI_BINARY`. It prints the verified PostgreSQL journal
as JSON, checks the live module catalog and administrator login, and rejects
a second first-install apply. Use `--other-profile-server CORE_SERVER` to
also prove that Content rejects a foreign signed receipt before writing.

On Linux at `3c1ecd27da`, the Content stock installer accepted an exact signed
fixture bundle on disposable PostgreSQL 16.13. The live catalog contained all
30 modules; the server reached `Active` and authenticated the administrator
after verifying all 817 entries in the scoped Standard migration journal with
auto-migration disabled. The deployment receipt matched the signed fixture,
native artifact and Active role. A foreign Core receipt was rejected before
the first write, and a repeated apply preserved the serving installation.
The CLI SHA-256 was
`9b8808b790791de72fcc9868c86de56f2138742b29f90ebea07de01044ec86ca`;
the server SHA-256 was
`02c82f91529db50f1f27694b1349e0ccfacb871b68fb17b84aeb1a649066af5e`.
This is local acceptance evidence, not a published release or a verification
of production update and rollback.

A later local repeat at `9a4a1c35ad` built the server and CLI from the same
revision and verified the signed stock install on disposable PostgreSQL. It
retained all 817 earlier entries in order under the same Standard scope and
added nine: two Media and seven Taxonomy migrations. The 826-entry result
again reached `Active` with the exact 30-module catalog and administrator
login. The old 817-entry binary failed read-only candidate preflight against
the expanded journal; the rebuilt 826-entry binary passed. The two probes
left the journal unchanged. Do not use the older binary with the expanded
target merely because it supports the Recovery protocol.

#### Compatible Content update

On Linux at `3c1ecd27da`, the stock CLI and node-agent fixtures exercised a
compatible Content update on disposable PostgreSQL 16.13. Both separately
linked binaries used the same source and migration inventory; the successor
had a distinct link-time build ID and SHA-256
`7bc21dbc8eadbfcd57c0c13ea376f4333c04b0ef2e7464459f55e690102b0dd0`.
The signed maintenance decision stopped the exact predecessor PID before
successor launch. The stock CLI admitted the successor through workers,
traffic, ingress, serving renewal and explicit activation. The fixture used
test release/admission state, not a production release.

A fresh post-update backup was restored to a separate rehearsal database. The
Recovery CLI rejected a rehearsal for the wrong artifact and accepted and
replayed the exact signed grant without dispatching a stop. After fixture
shutdown of the successor, a test-only restart of the retained binary read
accounts created before and after the update, made a new write, and did not
change the journal or owner release pointers. Readiness stayed at the
fixture's pre-update `degraded` level; this was not a healthy production
rollout or an owner-controlled rollback. The PostgreSQL fixture and the
SQLite guard for predecessor serving continuity passed.

To repeat, follow the [stock CLI update fixture](../../crates/utils/rustok-installer-cli/README.md#stage-a-signed-native-update):
use two different-digest Content binaries with the same inventory, the
matching Content CLI, and set `RUSTOK_NATIVE_SUCCESSOR_TEST_MODULES_MANIFEST`
to the absolute path of `modules.content.toml`. Enable the stock agent,
cutover, real predecessor, and Recovery CLI modes. Do not set
`RUSTOK_NATIVE_STOCK_VERSION_MIGRATION` for this compatible rehearsal.

### Marketplace build

The checked-in `modules.toml` and plain server Cargo defaults exclude the
Marketplace family. Use the checked-in
[extended composition](../../modules.marketplace.toml) for a manual native
server build. Keep the same manifest for compilation and startup:

```bash
export RUSTOK_MODULES_MANIFEST="$PWD/modules.marketplace.toml"
features="$(cargo run --locked --quiet -p rustok-manifest --bin rustok-release-composition -- server "$RUSTOK_MODULES_MANIFEST" apps/server/Cargo.toml)"
cargo run --locked -p rustok-server --no-default-features --features "$features"
```

This selects server modules, not tenant activation or the optional
`commerce-marketplace-financial` runtime. Use the existing release builder for
packaged admin and storefront assets. A manual build is not a signed installer
bundle.

## 5. Local verification and next acceptance step

When working on one module, use checks at its crate boundary rather than
compiling a full distribution. When verifying composition, build the two native
server variants into a new output directory:

```sh
python3 scripts/verify/verify-digital-keys-pilot.py --build-only /path/to/new/build-output
```

This checks build composition and produces linked binaries, but does not prove
installation. Once the two builds are available, verify each with its matching
CLI and independently staged signed bundle on a separate disposable
PostgreSQL target. Record the source commit, target, exact bundle and role-set
digests, and the deployment receipt; confirm that the corresponding server
remains healthy after the CLI exits.

To exercise both directions in one invocation, supply the directory containing
`core` and `digital_case`, and the two matching CLI binaries in that order.
Configure the local controller and agent as described in the
[native agent fixture guide](../../crates/workers/rustok-artifact-node-agent/docs/README.md).
Each run gets its own disposable PostgreSQL cluster and instance state:

```sh
python3 scripts/verify/verify-digital-keys-pilot.py \
  --stock-install-pair /path/to/servers /path/to/core-cli /path/to/digital-case-cli \
  --pg-bin /path/to/postgresql/bin --managed-lease-test /path/to/fixture \
  --native-tls-fixture /path/to/tls
```

For a single direction, add `--other-profile-server` to a stock run:
with `--core-install-binary`, pass the Digital Case server; with
`--digital-case-install-binary`, pass the Core server. In both runs provide
`--managed-lease-test` and `--native-tls-fixture`. Set
`RUSTOK_STOCK_INSTALL_CLI_BINARY` to the CLI matching the primary server, and
provide the built controller and agent as described in the
[native agent fixture guide](../../crates/workers/rustok-artifact-node-agent/docs/README.md).
The runner fails unless the fixture reports that it exercised the rejection.
It probes the other server offline, signs a test receipt for the distinct
composition, and checks that `install apply` rejects it without creating the
instance root, migration journal, installer session table, or users table.
For a demo comparison, add `--content-demo` to the matching
`--content-install-binary` stock pilot with the Content CLI, controller, agent,
compiled test binary and disposable TLS fixture. It provisions two independent
PostgreSQL clusters, enables the same explicit Content owners and dependencies,
and signs each exact plan, first without and then with demo import. Via the
Active process's anonymous GraphQL ingress it checks the absence/presence of
the published locale-specific homepage, five Blog articles and four Forum
topics, plus the presence/absence of the durable demo receipt. It reads the
welcome article body in both RU and EN, verifies the detail is absent without
demo data, and follows the actual public Forum FAQ and its accepted reply by
their imported identities; anonymous readers must not obtain a solution-management
affordance. This is native fixture evidence, not a production signing service
or mounted browser check.
The opt-in [Content Demo Native Pilot](../../.github/workflows/content-demo-native.yml)
runs this comparison on a fresh Linux runner, building the exact Content pair
and independent tools, creating short-lived test TLS identities and retaining
only the public pass markers, source commit and unsigned build identity.
It runs only on manual dispatch with `signed_install` selected, never on code
or workflow pushes and never with deployed credentials. A default manual
dispatch runs the settings and native-process preflights without linking the
release pair. The [Content Native Fixture Check](../../.github/workflows/content-native-fixture-check.yml)
type-checks the signed fixture and executes the exact managed Core exit
classification regression on relevant changes. It verifies owned child
settlement and retained failure fencing without provisioning PostgreSQL,
building the release binaries or executing installation.
Use [Selected Composition CI](../../.github/workflows/selected-composition-ci.yml)
for iterative compile and installer contract feedback on Core, Content, or
Digital Case; it does not admit a signed native installation.

The same run then exercises the matching receipt. It checks that the returned
deployment receipt matches the signed fixture bundle, the selected binary's
digest and the Active role's health evidence, and that the deployment receipt
ID and checksum match what the installer persisted. The stock fixture starts
without cached bytes; the actual installer stages the artifact, and the
agent's materialization and the cache must both match the Active role digest.
The independent pilot runner rejects a result without this evidence. It
administers the disposable PostgreSQL cluster through its authenticated
loopback TCP connection, with Unix sockets disabled and ambient libpq
settings removed. The mandatory Backup owner has its own independently
initialized and physically pinned PostgreSQL control cluster in the pilot.
Its complete control binding is passed explicitly to the managed serving
roles (first install and successor/recovery), not to diagnostic candidates.
Keep the
[content distribution production scenario](../../crates/utils/rustok-installer/docs/implementation-plan.md#first-production-distribution-scenario)
open until it has its own evidence; neither pilot substitutes for it.

When `native-managed` fails before Active, the executable reports the last
entered host phase as a bounded exit code (19–33); the first-install agent
decodes that code only after observing the owned child's exit. The runtime
contract owns the mapping. This identifies a failing phase without retaining
raw Core stdout/stderr or configuration secrets. It is never a clean drain,
readiness, or release admission receipt and never releases an uncertain fence.

### Core managed readiness fixture

The stock-only modes do not run the separate Core readiness and simulated
owner hand-off scenarios. For the latter, build its test executable with the
minimal Core migration inventory before passing it as `--managed-lease-test`:

```sh
cargo test --locked -p rustok-installer-persistence --no-default-features \
  --test postgres_base_distribution_import --no-run
```

The fixture compares its compiled migration inventory with the journal
observed from the real Core server before preparing the managed target.

### Local Linux acceptance evidence

On base `30a6a87ed9` plus the local pilot changes, both native builds linked
and both stock-only installs passed on separate disposable PostgreSQL 16.13
targets. Each refused the other build's validly signed fixture receipt before
creating the instance root or the checked database tables, then accepted its
matching receipt, reached `Active`, and authenticated the administrator.
The native server SHA-256 digests were
`75be3552839c735552e44a0232f5a85b5755a94a712355df2345f248bf90016c` (Core)
and `da0cb49ce15195208069ae4d6e468e2bdcc3fdfdb404531e0406506abb91c056`
(Digital Case). The separate Core readiness run also passed with the minimal
migration fixture: the supervised process reached `Active`, renewed its
lease, shut down cleanly, and the pilot verified restart and PostgreSQL-loss
recovery. The default-feature fixture was separately refused before the
managed target was prepared, with an explicit migration-inventory diagnostic.

---

## 6. Evolution and Maintenance

1. **Adding a New Module:**
   When introducing a new module via `docs/modules/module-authoring.md`, the author MUST update this document's **Module Composition Matrix** (§3) and assign the module to its owning profile.
2. **Profile Invariants:**
   Modules inside a specialized profile (e.g. `ecommerce`) MUST NOT introduce hidden dependencies on modules in disjoint profiles (e.g. `messenger` or `forum`). Cross-domain communication must strictly use events or typed extension seams.
