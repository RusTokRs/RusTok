---
id: doc://docs/guides/starter-blueprints.md
kind: guide
language: markdown
status: verified
owner: platform-devops
---
# Starter Blueprints and Demo Data Guide

This document is the canonical reference for developers and AI agents working with RusToK **Starter Blueprints** (demo data and initial tenant content packs).

It explains how the blueprint engine works, how data is structured and imported, the 4 execution entry points, domain invariants, idempotency guarantees, and operational recipes for AI agents.

---

## 1. Overview and Core Philosophy

In RusToK, demo and starter content is **declarative, typed, and domain-governed**:
- Demo data is defined as structured JSON blueprints (`StarterBlueprint`).
- Content is imported strictly through **public domain module services** (`PageService`, `PostService`, `CategoryService`, `TopicService`, `TaxonomyService`, `NavigationService`).
- **No direct raw SQL inserts**: all business rules, slug allocations, timestamps, revisions, outbox events, and database constraints are respected.
- **Idempotency**: Running an import multiple times on the same tenant will not corrupt data or produce duplicate entities.
- **Multilingual Support**: Supports multi-language demo data, localized pages, menus, and blog posts. See the [Multilingual Demo Guide](./multilingual-demo.md).

---

## 2. Canonical Ownership

| Component | Repository Path | Responsibility |
|---|---|---|
| **Engine & Schema** | [`crates/utils/rustok-starter`](../../crates/utils/rustok-starter) | Defines `StarterBlueprint`, embedded default JSON, and the topological `StarterEngine`. |
| **CLI Commands** | [`crates/utils/rustok-installer-cli`](../../crates/utils/rustok-installer-cli) | Exposes `rustok-cli starter import` and `--starter` flag on `seed apply`. |
| **Server GraphQL API** | [`apps/server/src/graphql/starter.rs`](../../apps/server/src/graphql/starter.rs) | Provides the `importStarter` mutation for web installer and admin console. |
| **Default Content** | [`crates/utils/rustok-starter/src/embedded/default_starter.json`](../../crates/utils/rustok-starter/src/embedded/default_starter.json) | The official demo blueprint containing landing page, blog, forum, and navigation. |
| **Integration Test** | [`crates/utils/rustok-starter/tests/starter_import_integration.rs`](../../crates/utils/rustok-starter/tests/starter_import_integration.rs) | Complete end-to-end import verification against real database migrations. |
| **Mounted native storefront smoke** | [`apps/server/tests/content_demo_storefront_mount_sqlite.rs`](../../apps/server/tests/content_demo_storefront_mount_sqlite.rs) | Checks actual Leptos document routes using the real starter owners in separate demo-on/off SQLite fixtures. Uses explicit admitted module policy and trusted request context; does not replace the signed PostgreSQL installer pilot. |

---

## 3. Four Execution Entry Points

Developers and agents can trigger starter data imports through 4 distinct entry points:

### 3.1 CLI Standalone Import (`rustok-cli starter import`)

Import a blueprint into an existing tenant:

```bash
# Import the embedded default demo blueprint:
rustok-cli starter import --tenant-slug demo --starter default --email admin@demo.local

# Import a custom JSON blueprint file:
rustok-cli starter import --tenant-slug demo --file ./my-blueprint.json

# Preflight dry-run (validates schema and prerequisites without database writes):
rustok-cli starter import --tenant-slug demo --starter default --email admin@demo.local --dry-run
```

### 3.2 CLI Tenant Provisioning (`rustok-cli seed apply`)

The `demo` environment with `dev` profile selects the default blueprint automatically. Use `--starter none` to opt out. Local and test environments remain opt-in; the standalone production Dev seed is prohibited. A first-install plan can explicitly request owner content using `install apply --import-demo-data true` under Minimal, without development principals:

```bash
rustok-cli seed apply --environment demo --tenant-slug demo --profile dev --enable-modules pages,page_builder,blog,forum,taxonomy,navigation
```

### 3.3 Web Installer & Admin GraphQL Mutation (`importStarter`)

In web installer wizards or the admin backoffice, execute the `importStarter` GraphQL mutation:

```graphql
mutation ImportStarterDemo {
  importStarter(name: "default") {
    tenantId
    blueprintId
    pagesCreated
    blogPostsCreated
    forumTopicsCreated
    durationMs
  }
}
```

*Authorization requirement:* The request must carry an authenticated user with `system:manage`, `tenants:manage`, or `modules:manage` permission. The authenticated tenant-bound user ID is the content author.

### 3.4 Programmatic Rust Engine (Tests, Background Workers)

To import directly from Rust code:

```rust
use rustok_starter::{StarterEngine, embedded};

let engine = StarterEngine::new(db_pool.clone(), event_bus.clone())
    .with_blog_taxonomy_port(blog_taxonomy)
    .with_forum_taxonomy_port(forum_taxonomy);
let blueprint = embedded::default_starter();
let tenant_id = existing_tenant_id;
let mut security = rustok_core::SecurityContext::system();
security.user_id = Some(existing_author_id);
let report = engine.import_blueprint(tenant_id, &security, &blueprint).await?;
tracing::info!(
    "Imported {} pages and {} blog posts in {}ms",
    report.pages_created,
    report.blog_posts_created,
    report.duration_ms
);
```

---

## 4. Topological Import Sequence & Domain Invariants

The `StarterEngine` executes domain drivers in strict topological order to guarantee referential integrity and immediate visibility:

```
[1. Taxonomy Driver]
       │
       ▼
  [2. Pages Driver]  ── (PageBuilderReviewedPublishRuntime -> published)
       │
       ▼
   [3. Blog Driver]  ── (Actual author and selected Taxonomy provider)
       │
       ▼
  [4. Forum Driver]  ── (Categories, topics, initial discussion threads)
       │
       ▼
[5. Navigation Driver] ── (MenuBindingService::bind -> default channel slot)
```

### 4.1 Taxonomy Driver
- Creates vocabularies and root terms.
- Ensures required categories exist before blog posts or products are attached.

### 4.2 Pages Driver & Storefront Routing
- Imports landing pages and informational pages with canonical Fly documents (component tree and authored CSS rules).
- **Domain Invariant:** In RusToK, pages created via `PageService::create_page` start in `ContentStatus::Draft`. For demo landing pages to render on the storefront (e.g. `/` route), the driver immediately transitions the page through `service.publish_reviewed` using the canonical `PageBuilderReviewedPublishRuntime` contract (`starter-blueprint-landing` scenario).
- For freshly created pages declaring `assign_as_homepage: true`, exact RU/EN reviewed publications may be assigned to empty active default Channel Site slots through Channel's CAS command. Re-import preserves existing or deliberately cleared slots; a slug by itself does not make a homepage.
- Localized demo landing documents use explicit-language section destinations (`/ru/modules/blog`, `/en/modules/blog`, and the corresponding Forum paths), so a visitor keeps the document language even when the browser or tenant defaults differ. The host resolves the configured section route. Navigation menu entries remain language-neutral, and the built-in composition projection removes both link forms for unavailable owners.

### 4.3 Blog Driver & Author Identity
- Imports categories, tags, and articles.
- The legacy `content_markdown` key carries plain text, converted to the Blog-owned canonical article document; no arbitrary HTML / Markdown is interpreted.
- **Domain Invariant:** `rustok-blog` enforces `BlogError::AuthorRequired` when creating articles. The CLI uses the actual provisioned administrator or verifies the supplied existing SuperAdmin email. An import with authored content and a missing/nil author ID fails before writes.

### 4.4 Forum Driver
- Imports discussion categories, initial topics, and initial replies.
- Creates active community threads so the forum UI is populated out-of-the-box.

### 4.5 Navigation Driver & Channel Slot Auto-Binding
- Imports header and footer menus and their hierarchical navigation items.
- **Domain Invariant:** Navigation menus are tenant-scoped, but storefront layouts resolve menus via **Channel Slots** (e.g. slot `header` on channel `default`).
- The driver creates the menu and calls `MenuBindingService::bind(tenant_id, channel_id, location, menu_id)` so the storefront header displays the menu items instantly.

---

## 5. Blueprint JSON specification

The authoritative schema is [model.rs](../../crates/utils/rustok-starter/src/model.rs),
and the full [embedded JSON](../../crates/utils/rustok-starter/src/embedded/default_starter.json)
is an executable example. The root contains `schema_version`, `id`, `name`, optional
`description`, `locale`, and grouped `content`. A page declares `slug`, `title`, optional
`template`, `publish`, optional `channels`, and `body.document` (a canonical Fly project).
The optional `translations` map gives additional exact-locale title and body pairs
for the same page. `assign_as_homepage` is false by default; at most one page in a
blueprint may set it, and that page must be published.

The default demo contains one editable homepage in Russian and English,
five localized Blog articles, four Forum topics and navigation. The plain text seed
keys are historical names; dedicated Blog and Forum owner APIs produce the
canonical rich-text documents.

## 6. Idempotency Guarantees

Every driver in `rustok-starter` follows an **upsert / skip-if-exists** pattern:
- **Pages**: Checks exact `(tenant_id, locale, slug)` and skips existing page content. Only fresh creation may assign an empty homepage slot after receipt and exact-locale artifact verification; replay never repairs an absent slot automatically.
- **Blog Posts**: Checks for post by `(tenant_id, slug)`. If present, skips re-insertion.
- **Forum Topics**: Checks for existing topic by `(category_id, title)`.
- **Navigation**: Finds menu by tenant and location. If existing, preserves the operator menu.

Re-importing skips existing authored entities; it does not rewrite operator edits or replace existing homepage assignments. A previously incomplete publish or old seed without an exact localized artifact can require operator review; import reports a failure instead of silently reporting an assigned home.

---

## 7. Instructions for AI Agents: Working with Demo Data

When implementing features, fixing bugs, or writing tests that touch demo data or starter blueprints, agents **MUST** follow these rules:

### 7.1 When Modifying or Adding Demo Content
1. **Edit the embedded blueprint**:
   - Location: [`crates/utils/rustok-starter/src/embedded/default_starter.json`](../../crates/utils/rustok-starter/src/embedded/default_starter.json).
   - Ensure the JSON is valid and matches the `StarterBlueprint` struct in [`crates/utils/rustok-starter/src/model.rs`](../../crates/utils/rustok-starter/src/model.rs).
2. **Never bypass domain modules**:
   - If a new content type (e.g. products, reviews, FAQ) is added to the blueprint, create a dedicated driver under `crates/utils/rustok-starter/src/drivers/<entity>.rs`.
   - Call the module's public application service, never execute raw SQL against private tables.
3. **Always preserve reviewed publication invariants**:
   - When importing content that storefronts need to show, ensure the driver advances it to `Published` state via the official publication runtime.
4. **Channel auto-binding**:
   - Any navigation menu intended for storefront header/footer must be explicitly bound to the default channel slot via `MenuBindingService`.

### 7.2 Verification Protocol for Agents
Before concluding any task involving starter blueprints or demo data:
1. Run static checks on `rustok-starter`:
   ```bash
   cargo check -p rustok-starter --tests
   cargo clippy -p rustok-starter -- -D warnings
   ```
2. Verify architecture boundary compliance:
   ```bash
   python scripts/architecture_dependency_guard.py
   ```
3. Run the dedicated integration test:
   ```bash
   cargo test -p rustok-starter --test starter_import_integration
   ```
   *(Note: Remember rule 2.1 in `AGENTS.md` — maintainer runs full platform suites, but targeted integration tests for crate verification can be run when debugging or validating new drivers).*

### 7.3 Selected-build verification and deployment acceptance

For first-run showcase work, keep the selected composition separate from the
installer's demo import intent. Core is mandatory; Content and Digital Case
are independently selectable. A clean production installation defaults to no
demo import. A production operator can explicitly enable owner demo content
without selecting the Dev seed profile. A demo-friendly first-run wizard
preselects Content and demo import. See the [preset plan](../modules/module-presets-plan.md)
for the complete MP-10 acceptance requirements.

Use the smallest relevant Actions workflow rather than compiling every module:

| Change surface | Workflow and manual input | What a green run establishes |
|---|---|---|
| Native composition | [Selected Composition CI](../../.github/workflows/selected-composition-ci.yml), `composition=content` (or `core`, `digital-case` when affected) | Manifest-derived separate server and CLI feature graphs and focused compilation/tests; not linked release binaries or installation. |
| Fly editor/host | [Fly Page Builder](../../.github/workflows/fly-page-builder.yml), `suite=core`, `native-hosts`, or `wasm-hosts` | The chosen owner/host scope. `all` also runs the source, browser, layout and navigation contracts. |
| Starter owner/installer intent | [Starter Demo](../../.github/workflows/starter-demo.yml) | Focused owner and installer contracts. |
| Leptos public pages | [Content Demo Mounted Storefront](../../.github/workflows/content-demo-mounted-storefront.yml) | Real mounted SQLite fixtures with and without demo content, including localized home/article routes and Forum solution readback. |
| Next.js public pages | [Browser E2E](../../.github/workflows/browser-e2e.yml), `demo_only=true` | Production Next build and browser routes using a fixture API; not a live installed backend. |
| Signed native fixture source and process contract | [Content Native Fixture Check](../../.github/workflows/content-native-fixture-check.yml) | PostgreSQL fixture typecheck and a focused owned-process exit regression; no installation. |
| Actual signed native installs | [Content Demo Native Pilot](../../.github/workflows/content-demo-native.yml), `signed_install=true` | Independently signed Content fixtures, disposable PostgreSQL, real installer and anonymous public readback for demo off and on. The default `false` runs preflights only. |

The last row is intentionally manual and expensive; do not launch it for
every source change. The native build job links the exact Content pair and
operations/fixture binaries once and hands them to the signed installation
job as a checksum-bound unsigned artifact for the same workflow run. If the
installation job fails after a successful build, use **Re-run failed jobs**
within the artifact's seven-day retention window, rather than rebuilding
all binaries. A new source commit requires a new build; the artifact carries
no release authority, runtime data or TLS identities. The lightweight
[Content Native Handoff Check](../../.github/workflows/content-native-handoff-check.yml)
exercises the same stage/verify command and exact artifact ID transfer with
synthetic bytes; it rejects altered, missing, unexpected, symlinked and
wrong-source payloads without compiling or executing native code.
For a release decision, require both successful installation receipts and
the three explicit PASS lines in the bounded
`content-demo-native-<commit>-<attempt>` artifact. A failed managed startup
must remain a failed admission: a classified last-entered stage helps
diagnosis but does not prove the root cause or a serving deployment. The
fixture evidence itself is not release admission. A separate live Next
storefront connected to the installed backend remains necessary to claim
end-to-end Next deployment verification; a fixture-API Playwright run is
not that proof. The [installed Next browser harness](../../apps/next-frontend/README.md)
can verify both already-running storefronts without rebuilding the backend;
use the exact signed installation receipts independently. The harness's CI
typecheck and scenario list do not constitute live execution. Do not close
MP-10 based on these narrower checks alone.

---

## 8. Troubleshooting & Common Pitfalls

| Issue / Symptom | Root Cause | Canonical Resolution |
|---|---|---|
| **Landing page 404 on Storefront `/`** | Page was created in `Draft` status without publication. | Use `service.publish_reviewed` with `PageBuilderReviewedPublishRuntime` scenario `starter-blueprint-landing`. |
| **Header navigation empty on Storefront** | Menu was created in database but not bound to channel location slot. | Call `MenuBindingService::bind(tenant_id, channel_id, location, menu_id)`. |
| **`BlogError::AuthorRequired` during CLI import** | CLI run has `security.user_id = None`. | Supply the actual active tenant administrator to the importer. |
| **Foreign key error on category** | Topic or post created before category. | Respect topological order: categories and taxonomy terms are always created first. |


### Reviewed homepage publication and repeat import

Published Starter landings are prevalidated by the Pages owner's canonical
static sanitizer before other Starter owners write. Actual publication still
requires the full reviewed-runtime gate and the durable Page publish receipt.
A freshly created and verified Starter page may assign its homepage. A repeat
import never recreates an absent Channel slot: a non-legacy clear and an
interrupted assignment are indistinguishable. A current matching publication
receipt identifies a safe replay; missing assignments require explicit operator
reconciliation. An explicitly assigned or cleared Channel slot is never
overwritten. A same-slug draft or separately changed publication without
current receipt is preserved and reported for reconciliation; Starter will not
take ownership of it, overwrite the source, or silently publish it. This is not general cross-owner rollback
or cleanup of deleted examples.
