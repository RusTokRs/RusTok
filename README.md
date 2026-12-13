<div align="center">

# <img src="assets/rustok-logo-512x512.png" width="72" align="center" /> RusTok

**Contract-First Fluid Architecture · Rust & Tokio**

RusToK is under active development. Start with the [architecture overview](docs/architecture/overview.md),
[delivery plan](docs/research/fluid-backend-architecture-unified-plan.md#contract-first-delivery)
and [module author guide](docs/modules/module-authoring.md#select-an-extension-profile).

[![CI](https://github.com/RustokCMS/RusToK/actions/workflows/ci.yml/badge.svg)](https://github.com/RustokCMS/RusToK/actions/workflows/ci.yml)
[![License: BUSL-1.1](https://img.shields.io/badge/License-BUSL--1.1-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg)](https://www.rust-lang.org)
[![Architecture: FBA/FFA](https://img.shields.io/badge/architecture-FBA%20%7C%20FFA-purple.svg)](docs/architecture/overview.md)
[![Database: PostgreSQL / Turso](https://img.shields.io/badge/database-PostgreSQL%20%7C%20Turso-4169E1.svg)](docs/index.md)
[![AI-Native: MCP](https://img.shields.io/badge/AI--Native-MCP%20Server-00A86B.svg)](crates/modules/rustok-mcp/README.md)
[![Scripting: Alloy](https://img.shields.io/badge/scripting-Alloy%20Sandbox-E02424.svg)](crates/modules/alloy/README.md)

[![Commit Activity](https://img.shields.io/github/commit-activity/m/RustokCMS/RusToK)](https://github.com/RustokCMS/RusToK/commits/main)
[![Last Commit](https://img.shields.io/github/last-commit/RustokCMS/RusToK)](https://github.com/RustokCMS/RusToK/commits/main)
[![Repo Size](https://img.shields.io/github/repo-size/RustokCMS/RusToK)](https://github.com/RustokCMS/RusToK)
[![PRs Welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

**[Русская версия](README.ru.md)** | **[Documentation Map](docs/index.md)**

</div>

---

### At a Glance

| Metric | Value |
|---|---|
| **Platform Crates** | 120+ production Rust crates |
| **Architecture Decisions** | 85+ documented ADRs |
| **Deployment Profiles** | 4 topology modes (Monolith → Hybrid FBA) |
| **UI Frameworks** | Leptos SSR + Next.js + Flutter Mobile |
| **AI Adapters** | 6 domain-specific AI modules + MCP server |
| **Database Engines** | PostgreSQL + Turso / libSQL |
| **Languages** | Rust · TypeScript · Dart |

---

## Executive Overview

RusToK runs as a **modular monolith by default**. Modules own their data and
publish the operations other modules may use. A deployment can select an
independent provider for a supported operation. The contract preserves
the business rules and defines how callers handle failure.

![RusTok Platform Overview](assets/rustok-platform-overview.png)

---

## Why RusTok? Architectural Advantages

### 1. Batteries-Included Foundation: Stop Reinventing Infrastructure
In traditional backend projects, engineering teams spend up to 70% of their initial time writing infrastructure plumbing: authentication, OAuth2, session management, RBAC permissions, multi-tenant isolation, caching layers, event outboxes, search indexers, media processing, and localization.

**RusTok comes with all essential platform infrastructure built-in on pure Rust:**
- **Required Core Platform Modules**: Control plane (`rustok-modules`), Authentication (`rustok-auth`), Multi-Tenancy (`rustok-tenant`), RBAC (`rustok-rbac`), Relational Indexing (`rustok-index`), Search (`rustok-search`), Events (`rustok-events-module`), database delivery for the current profiles (`rustok-outbox`), Caching (`rustok-cache`), Email (`rustok-email`), and Channel resolution (`rustok-channel`).
- **100% Focus on Unique Product Logic**: Developers don't spend months building low-level infrastructure from scratch. You simply declare the modules you need in `modules.toml` and write your unique domain features.

### 2. Safety by Design, Not by Discipline
In traditional Node.js, Python, or PHP platforms, security and data isolation depend on whether developers remember to check permissions or `tenant_id` filters on every query. One missed check leads to catastrophic cross-tenant data leaks.

In RusTok, multi-tenant isolation and data integrity are enforced through **composite database primary keys (`tenant_id`, `id`) and strongly-typed request context (`PortContext`)**. HTTP `RequestContext` is a projection of trusted tenant/auth/channel/locale extensions rather than a source of authority; transport boundaries strictly reject unvalidated caller headers (`X-User-ID`), reconstructing identities strictly post-token validation. Every cross-module call passes typed trace context and timeout deadlines (`deadline_ms`).

### 3. Alloy — Self-Evolving Dynamic Runtime & Instant Integrations
Compiled applications traditionally require code modifications, Pull Requests, CI/CD pipelines, and server restarts to change business rules. **Alloy** ([crates/modules/alloy](crates/modules/alloy/README.md)) bridges the gap between compiled performance and dynamic flexibility:

- ⚡ **New Features On-the-Fly**: Add new business capabilities, domain rules, and dynamic hooks instantly without redeploying platform binaries or restarting the server.
- 🧹 **Dirty Data Cleansing & Legacy Migrations**: Works as an in-memory ETL sanitization engine. Alloy scripts handle dirty data, unescaped encodings, corrupt dates, and broken tables from legacy platforms on the fly without crashing the core server.
- 🔌 **Instant API & Webhook Integrations**: Connect 1C, SAP, CRM, Telegram, logistics, or custom legacy backends in minutes via sandboxed HTTP adapters.
- 🛡 **100% Core Protection (`rustok-sandbox`)**: Scripts run in a sandboxed Rhai/WASM environment with strict execution timeouts, operation limits, and memory quotas.
- 🚀 **Evolution to Native Rust**: Full lifecycle from AI prompt or sandbox script to immutable release, up to automatic compilation into a high-performance native Rust module.

### 4. Native AI & Agentic Ecosystem (`rustok-ai`, `rustok-mcp`)
RusTok is designed from day one for AI orchestration and automated operations:
- **Model Context Protocol (`rustok-mcp`)**: Native MCP server allows AI agents (Claude, Cursor, custom agents) to inspect platform state, manage modules, and run operations via standard MCP tools.
- **Zero-Privilege Escalation (`Subject ∩ Agent`)**: AI agent runs operate under an `AgentPrincipal` whose effective permissions are calculated as the intersection of initiating user permissions and agent descriptor permissions ($\text{User} \cap \text{Agent}$). An AI agent can **never** elevate privileges beyond the initiating user.
- **Provider-Neutral AI Framework (`rustok-ai`)** supports LLM orchestration and optional retrieval through a provider contract.
- **Domain AI Adapters**: Pre-built AI adapters for products (`ai-product`), content (`ai-content`), media (`ai-media`), orders (`ai-order`), translations (`ai-translation`), and Alloy scripting (`ai-alloy`).

### 5. Single-Binary Efficiency & Resource Economy
Modern microservice setups often require complex Kubernetes clusters and gigabytes of RAM just to idle.
- **Minimal Memory Footprint & Fast Boot** (*Benchmark profile: Linux x86_64 release, single-binary modular monolith*): Sub-50ms cold boot and ~20–50 MB idle RAM footprint in minimal configurations.
- **High Request Throughput**: Tokio-driven asynchronous I/O and zero-allocation routing handle high request volumes on commodity hardware without JVM garbage collection pauses.

### 6. Database Strategy: PostgreSQL Foundation & Edge Roadmap Track
- **PostgreSQL (Implemented / Production Foundation)**: The canonical relational store for production deployments. Backs core transactional writes, JSONB keyset indexing (`rustok-index`), and the transactional outbox (`sys_events`).
- **Turso / libSQL (Accepted Target / Edge Track)**: Architecture target for serverless and edge topologies, introducing physical database-per-tenant isolation, embedded in-process replicas, and instant 5ms database branching.

---

## Target Applications & Use Cases

### 1. Universal Data Platform Engine (Startups, SaaS, ERP, CRM & Fintech)
At its core, the **RusTok Platform Core** — composed of `apps/server` (composition root) and required Core Modules (`rustok-modules`, `auth`, `tenant`, `rbac`, `index`, `search`, `outbox`, `events`, `cache`, `email`, `channel`) — provides a universal, production-grade foundation for **any data-intensive application**.

Rather than spending months rebuilding low-level infrastructure from scratch, RusTok Core provides pre-built Rust primitives for:
- 🚀 **Startups & MVPs**: Launch production-ready digital products in days rather than months.
- 🏢 **Enterprise ERP, CRM & B2B Portals**: Manage complex organizational hierarchies, RBAC policies, custom pricing, and legacy data cleansing via Alloy scripts.
- 💳 **Fintech, Banking & Data-Sensitive Workloads**: Strict compile-time type safety, double-entry financial ledger accounting (`rustok-marketplace-ledger`), event audit trails, and non-bypassable tenant isolation.
- ☁️ **SaaS Platforms**: Multi-tenant database isolation, sub-50ms cold boots, and effortless scale-to-zero.

### 2. Specialized Industry Frameworks
For domain-specific verticals, RusTok provides pre-packaged module ecosystems:
- 🛒 **E-Commerce & Multi-Vendor Marketplaces**: Catalog, Cart, Order State Machine, Multi-vendor Seller Payouts, Commission Rules, and Multi-region Taxes.
- 🤖 **AI-Native & Agentic Platforms** include a built-in MCP server (`rustok-mcp`) and LLM orchestration.
- 📰 **High-Traffic Media & Headless Content Systems**: Dual Leptos SSR + Headless GraphQL/REST, SEO Engine, Media Management (`rustok-media`), Editorial Blogs, Forums, and Comment Threads.

*...and much, much more — virtually any application that requires fast, reliable, and secure data processing!*

---

## Feature & Engineering Comparison Matrix

| Engineering Capability | WordPress / Woo | Magento 2 | Strapi (JS) | Medusa v2 (TS) | **RusTok** |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Type Safety Guarantees** | None (PHP) | None (PHP) | Build-step (TS) | Build-step (TS) | **Compile-time enforced (Rust)** |
| **Native Multi-Tenancy** | Multisite add-on | Store views | None | Limited | **Composite DB primary keys & typed `PortContext`** |
| **Fluid Backend Topology (FBA)** | Monolith only | Monolith only | Headless only | Complex setup | **In-process modular monolith default; scoped remote profiles** |
| **Read Indexing Engine** | Direct DB queries | Heavy EAV / ES | Direct DB queries | Remote Query | **`rustok-index` (JSONB + Keyset)** |
| **Event Streaming & Replay** | Cron / MySQL | Triggers / Mview | None | Pub/Sub | **Iggy (Event Replay in Rust)** |
| **On-the-Fly Dynamic Logic** | Unsafe PHP plugins | Heavy DDL / Cron | JS Hooks | JS Workflows | **Alloy (`rustok-sandbox` Rhai/WASM)** |
| **Native AI & MCP Integration** | Plugins | None | None | Limited | **Built-in `rustok-mcp` Server & RAG** |
| **Idle RAM Footprint** | ~150–300 MB | ~500+ MB | ~200–400 MB | ~200–300 MB | **Extremely Low (~20–50 MB in release profile)** |

---

## Technical Pillars & Core Architecture

### 1. Fluid Backend Architecture (FBA)

Use direct Rust calls for embedded operations. Select a remote adapter
only for a [verified capability](docs/backend/module-backend-architecture.md#scope-of-a-deployment-claim).
A failed remote call cannot silently switch to a local authority.
[Digital Keys and Accounting](docs/research/fluid-backend-architecture-unified-plan.md#first-command-through-the-selected-provider)
show how one module requests an operation and another owns the transaction.

### 2. Fluid Frontend Architecture (FFA)

Rust UI packages share state, models and transport facades across supported
Leptos profiles. Next.js implements the same user scenarios independently
through GraphQL or REST. [Parity](docs/UI/module-package-architecture.md)
covers routes, behavior and permissions. Backend placement is a separate choice.

### 3. Index and Search

[Query Graph inside Index](crates/modules/rustok-index/README.md) serves the
filtered catalog through Product Direct. PostgreSQL stores selected copies
for operations that justify maintenance. [Search](crates/modules/rustok-search/docs/README.md)
owns ranked results, audience checks, suggestions and its own event-driven refresh.

### 4. Events delivery profiles

The deployment selects [Events delivery](docs/architecture/event-flow-contract.md).
`outbox` writes `sys_events` and delivers to local handlers. `iggy` uses
the transactional PostgreSQL journal and acknowledged broker delivery.
`outbox_iggy` remains readable to drain previously accepted work.

### 5. Compile-Time Manifest Composition (`modules.toml`)

A preset expresses intent. Check the selected build, active bindings,
tenant enablement, effective settings and current permission to use
the operation. [Trusted packages, sandbox guests and remote providers](docs/modules/module-authoring.md#select-an-extension-profile)
have different integration paths.

### 6. Signed Module Build Pipeline & Content-Addressable Storage (`rustok-build`)
- **CAS Artifact Materialization**: Module builds (`rustok-build-source`) use Content-Addressable Storage (CAS) for reproducible, immutable archive materialization.
- **Signed Artifact Verification**: `rustok-build-publication` handles artifact signing and cryptographic verification before deployment.
- **Isolated Build Dispatching**: Compiles modules in sandboxed background workers (`rustok-module-build-worker`) over authenticated gRPC channels.

### 7. Double-Entry Marketplace Ledger & Financial Auditability
- **Double-Entry Ledger (`rustok-marketplace-ledger`)**: Multi-vendor transactions, commissions, seller allocations, and payouts use strict double-entry financial accounting.
- **Durable Event Audit Trail**: Immutable transaction logs prevent balance drift and provide complete financial auditability out of the box.

### 8. Durable Workflow Pipeline & Execution Idempotency (`rustok-workflow`)
- **Event-Triggered Workflows**: Workflow steps execute automatically upon domain events using durable `(workflow_id, trigger_event_id)` composite keys.
- **Side-Effect Protection**: Network retries and redeliveries recognize existing execution receipts, returning cached results without re-triggering external HTTP calls, payments, or notifications.

### 9. Self-Healing SEO Engine & Automated 301 Redirect Tree (`rustok-seo`)
- **Automated 301 Redirect Trees**: Updating entity slugs (products, articles, categories) automatically generates and maintains canonical 301 redirect paths without manual operator rules.
- **Idempotent Historical Replay**: Index repair and replay pipelines deduplicate operator runs, ensuring zero duplicate rows or broken links.

### 10. Sealed Translation Control Plane & Translation Memory (`rustok-translation`)
- **Sealed Event Lifecycles**: Translation jobs, proposals, approvals, and applies use sealed `TranslationWorkflowEvent` streams for atomic outbox delivery.
- **Translation Memory (TM)**: Shared glossaries and translation memory prevent redundant machine/human translation costs across entities.

---

## Deployment Topologies

These examples combine independent placement choices. Verify each
operation and client for the selected build before deployment.

| Topology Profile | Admin UI | Storefront UI | Transport Layer | Best For |
|---|---|---|---|---|
| **Monolith (Default)** | Leptos SSR (integrated) | Leptos SSR (integrated) | In-process `#[server]` calls | Single-node deployment, maximum simplicity & speed |
| **Embedded Admin + External Storefront** | Leptos SSR (integrated) | Next.js / Mobile / Headless | In-process for Admin; GraphQL/REST for Storefront | Fast backoffice, independent storefront scaling |
| **All Separate / Headless** | Next.js / Custom | Next.js / Flutter Mobile | GraphQL / REST | Large teams, decoupled release cycles |
| **Hybrid FBA** | Leptos / Next.js | Leptos / Next.js | gRPC for heavy modules, Iggy for background streams | Enterprise scale, selective microservice extraction |

![RusTok Deployment Profiles](assets/deployment-profiles-overview.svg)

---

## Platform Modules & Applications

### Core Applications

| Application | Role |
|---|---|
| `apps/server` | Composition root — Axum HTTP, GraphQL, auth, RBAC, event outbox, module manifest validation |
| `apps/admin` | Primary integrated Leptos admin host |
| `apps/storefront` | Primary integrated Leptos storefront host |
| `apps/next-admin` | Headless Next.js admin companion |
| `apps/next-frontend` | Headless Next.js storefront companion |
| `rustok_mobile/apps/*` | Flutter mobile hosts for Admin and Frontend |

### Complete Module Taxonomy

Platform capabilities are structured into modular crates defined in [`modules.toml`](modules.toml). Detailed ownership and status maps are maintained in [docs/modules/registry.md](docs/modules/registry.md).

#### Core Foundation Modules
- `rustok-auth` — Authentication lifecycle, credentials, OAuth2, session contracts.
- `rustok-tenant` — Multi-tenant resolution and per-tenant module enablement.
- `rustok-rbac` — relation-based permission engine (persisted roles/permissions graph), roles, and authorization policies.
- `rustok-index` — Cross-module relational Index Engine with PostgreSQL JSONB storage.
- `rustok-search` — Full-text relevance, autocomplete, facets, and search UI contracts.
- `rustok-outbox` — Transactional event outbox, relay, retry, and DLQ controls.
- `rustok-channel` — Channel context, host bindings, and locale resolution.
- `rustok-cache` — Zero-latency Moka TinyLFU L1 in-memory cache, Redis L2, $O(1)$ generation invalidation, and thundering-herd lease protection.
- `rustok-email` — Email template rendering and provider delivery lifecycle.
- `rustok-secrets` — Platform secrets, credential storage, and encryption boundaries.

#### E-Commerce & Multi-Vendor Marketplace Modules
- `rustok-commerce` — Umbrella e-commerce orchestration across cart, order, pricing, inventory, payment, and fulfillment.
- `rustok-product` — Catalog, product variants, category attributes, gRPC read transport.
- `rustok-cart` — Cart lifecycle, adjustments, and storefront checkout boundaries.
- `rustok-order` — Order state machine, snapshots, refunds, and fulfillment workflows.
- `rustok-pricing` — Price lists, volume discounts, customer-tier pricing.
- `rustok-inventory` — Stock reservation, multi-warehouse availability.
- `rustok-payment` — Payment collections, gateway integrations.
- `rustok-fulfillment` — Shipping methods, tracking, fulfillment processing.
- `rustok-customer` — Customer profile boundary and customer-owned operations.
- `rustok-region` — Regions, countries, currencies, tax baseline.
- `rustok-tax` — Tax calculation provider track and FBA tax boundary.
- `rustok-marketplace` — Multi-vendor marketplace orchestration core.
- `rustok-marketplace-seller` — Vendor onboarding, seller profiles, and merchant management.
- `rustok-marketplace-listing` — Vendor product listing management and approval workflows.
- `rustok-marketplace-commission` — Tiered commission calculation rules per vendor/category.
- `rustok-marketplace-payout` — Vendor payout processing and distribution scheduling.
- `rustok-marketplace-ledger` — Double-entry marketplace financial accounting ledger.
- `rustok-marketplace-allocation` — Order line allocation to multi-vendor fulfillment nodes.

#### Content, Community & Social Modules
- `rustok-content` — Shared rich-text orchestration and localized content helpers.
- `rustok-blog` — Editorial posts, categories, tags, and comment threads.
- `rustok-forum` — Forum categories, topics, moderation, and page builder widgets.
- `rustok-comments` — Reusable comment threads for custom entities.
- `rustok-pages` — Static & dynamic page hierarchy, navigation menus.
- `rustok-page-builder` — Visual page builder contract, tree state, property controls.
- `rustok-navigation` — Hierarchical navigation trees, menus, breadcrumbs.
- `rustok-taxonomy` — Shared vocabulary, tags, and dictionary layer.
- `rustok-media` — Media upload, storage adapters, WebP/AVIF processing.
- `rustok-seo` — Meta tags, XML sitemaps, automated redirects, robots.txt management.
- `rustok-moderation` — Content moderation, flag queues, and reporting boundaries.
- `rustok-groups` — User groups, organizations, and team workspaces.
- `rustok-social-graph` — Social relationships, follow/subscribers, activity feeds.
- `rustok-profiles` — Public profiles over users, authors, and member summaries.
- `rustok-notifications` — Multi-channel notification dispatch (Push, Email, SMS, In-app).

#### Translation & Localization Engine
- `rustok-translation` — Translation Memory (TM), glossaries, multi-target localization lifecycle.
- `rustok-translation-targets` — Typed translation target contracts for domain modules.
- `rustok-ai-translation` — AI-powered machine translation bridge and automated localization.
- `rustok-ui-i18n` — Framework-agnostic UI message catalog and locale resolution.

#### AI & Automation Ecosystem
- `rustok-mcp` — Model Context Protocol server for AI agent operations.
- `rustok-ai` — AI orchestration, RAG data ingestion, content/product enrichment.
- `rustok-ai-product` — AI support adapter for catalog generation and attribute extraction.
- `rustok-ai-content` — AI support adapter for article generation, summary, and translation.
- `rustok-ai-media` — AI support adapter for image tagging, visual search, and alt-text.
- `rustok-ai-order` — AI support adapter for order analytics and fraud detection.
- `rustok-ai-alloy` — AI support adapter for Alloy scripting execution policies.
- `alloy` — Rhai sandboxed scripting, hook triggers, dynamic business rules.
- `rustok-sandbox` — Neutral execution engine for sandboxed Rhai/WASM components.
- `rustok-workflow` — Webhook triggers, workflow execution, scheduled jobs.
- `flex` — Custom fields and runtime entity extension contracts.

#### Platform Build, Distribution & Worker Infrastructure
- `rustok-modules` — Control plane, manifest resolution, per-tenant module lifecycle.
- `rustok-installer` — Installer core support for browser/CLI setup wizards.
- `rustok-iggy` — Native Rust event streaming transport runtime.
- `rustok-iggy-connector` — Connector layer for Iggy message broker.
- `rustok-fba` — Shared FBA provider/consumer registry metadata.
- `rustok-build` — Module build infrastructure and manifest compilation.
- `rustok-build-source` — Immutable Content-Addressable Storage (CAS) archive materialization.
- `rustok-build-publication` — Build artifact credential signing and publication foundation.
- `rustok-module-build-worker` — Standalone worker for module compilation and assembly.
- `rustok-module-build-dispatcher` — Build dispatching and dispatch orchestration.
- `rustok-module-build-transport` — gRPC framing for build worker dispatching.
- `rustok-verification-worker` — Isolated verification worker for artifact validation.
- `rustok-verification-transport` — gRPC framing for verification workers.
- `rustok-static-distribution-worker` — Static asset distribution worker.
- `rustok-registry-validation-worker` — Registry validation worker.

---

## Quick Start

### Prerequisites

The Compose quick start uses Docker Compose, Python 3.9+, OpenSSL, and `curl`.
For a native setup, see the [local bootstrap guide](docs/guides/quickstart.md#bootstrap-without-docker-compose).

### Local Stack Launch

For a **fresh, isolated development security store**, provision the JWT
keyring once (POSIX, Python 3.9+ and OpenSSL):

```bash
install -d -m 0700 "$HOME/.local/share/rustok-dev"
python3 scripts/dev/provision-jwt-keyring.py --output "$HOME/.local/share/rustok-dev/jwt.json"
./scripts/dev-start.sh
```

RS256 is the default. For fresh isolated development with ES256 access tokens,
add `--access-algorithm ES256` to the provisioning command.
Reuse the same keyring for subsequent launches. The development stack mounts
the dedicated directory read-only; export `RUSTOK_DEV_JWT_KEYRING_DIR` in
your shell to select a different private directory outside the checkout.
The file must be named `jwt.json`. Both the migration container and server
validate the complete document with the Auth-owned Rust implementation; the
migration validation runs before application schema changes. Direct server
launches also require `RUSTOK_JWT_KEYRING_FILE` and have no static fallback.
Never generate a new generation-1 keyring for an already enrolled store or
delete security state to make it start. Retained HS256 state requires the
authenticated conversion described in the
[RS256-only decision](DECISIONS/2026-11-25-rs256-only-jwt.md).

The default Compose profile runs PostgreSQL and the server with the embedded
Leptos admin and storefront. Use `./scripts/dev-start.sh start full-dev` to
start the additional development clients.

| Surface | URL |
|---|---|
| **Backend API (Axum / GraphQL / REST)** | `http://localhost:5150` |
| **Leptos Admin** | `http://localhost:5150/admin` |
| **Leptos Storefront** | `http://localhost:5150` |

### Verification & Testing Commands

```bash
# Run workspace Rust tests
cargo nextest run --workspace --all-targets --all-features

# Run documentation tests
cargo test --workspace --doc --all-features

# Format and lint check
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings

# Check dependencies and policies
cargo deny check
cargo machete
```

---

## Documentation Links

| Resource | Path |
|---|---|
| **Documentation Map** | [docs/index.md](docs/index.md) |
| **Architecture Overview** | [docs/architecture/overview.md](docs/architecture/overview.md) |
| **Module Registry** | [docs/modules/registry.md](docs/modules/registry.md) |
| **Fluid Backend Architecture** | [docs/backend/module-backend-architecture.md](docs/backend/module-backend-architecture.md) |
| **Fluid Frontend Architecture** | [docs/UI/module-package-architecture.md](docs/UI/module-package-architecture.md) |
| **Index Engine** | [crates/modules/rustok-index/docs/README.md](crates/modules/rustok-index/docs/README.md) |
| **Verification Plan** | [docs/verification/PLATFORM_VERIFICATION_PLAN.md](docs/verification/PLATFORM_VERIFICATION_PLAN.md) |
| **Quick Start Guide** | [docs/guides/quickstart.md](docs/guides/quickstart.md) |
| **Contributing Guide** | [CONTRIBUTING.md](CONTRIBUTING.md) |
| **AI Agent Rules** | [AGENTS.md](AGENTS.md) |

---

## Contributing

We welcome contributions! Please read our [Contributing Guide](CONTRIBUTING.md) for guidelines on development setup, branch naming, testing, and the pull request process.

---

## License

RusTok is licensed under the **Business Source License 1.1** with the **RusTok Additional Use Grant**.

- **Free / Open Access**: Free for community use, individual developers, open-source projects, and organizations with Total Finances up to **USD $3,000,000** over the preceding 12-month period.
- **Commercial Exemption**: Production, SaaS, hosted, white-label, or resale use by organizations above the threshold requires a separate RusTok Commercial License.
- **Automatic AGPL Conversion**: Each version of RusTok automatically converts to GNU Affero General Public License v3.0 (AGPLv3) two years after its release date.

See [LICENSE](LICENSE), [NOTICE](NOTICE), and [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md) for complete details.
