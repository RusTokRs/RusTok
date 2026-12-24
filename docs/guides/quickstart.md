---
id: doc://docs/guides/quickstart.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# RusToK Quickstart Guide

Start RusToK locally with the Leptos admin and storefront embedded in the server.

## Launch Profile Matrix (canonical truth table)

| Profile | Hosts | Ports | Profile Owner | Canonical source |
|---|---|---|---|---|
| `dev-start:server` (default) | `apps/server` with embedded Leptos admin and storefront, PostgreSQL | `5150`, `5432` | Platform + DevEx | `scripts/dev-start.sh` |
| `dev-start:full-dev` | Server profile plus `apps/next-admin`, standalone `apps/admin`, and `apps/next-frontend` | `5150`, `3000`, `3001`, `3100`, `5432` | Platform + DevEx | `scripts/dev-start.sh start full-dev` |
| `dev-start:admin` | Server profile plus `apps/next-admin` and standalone `apps/admin` | `5150`, `3000`, `3001`, `5432` | Platform + DevEx | `scripts/dev-start.sh start admin` |
| `dev-start:storefront` | Server profile plus `apps/next-frontend` | `5150`, `3100`, `5432` | Platform + DevEx | `scripts/dev-start.sh start storefront` |
| `local:ssr-install` | `apps/server` (installer/apply pipeline), PostgreSQL | `5150`, `5432` | Platform foundation | `cargo xtask install-dev`, `apps/server/config/development.yaml` |
| `standalone:next-admin` | `apps/server` + `apps/next-admin` | `5150`, `3000` | Frontend admin owner | `apps/next-admin`, `docs/UI/admin-server-connection-quickstart.md` |
| `standalone:leptos-admin` | `apps/server` + `apps/admin` | `5150`, `3001` | Frontend admin owner | `apps/admin/Trunk.toml`, `docs/UI/admin-server-connection-quickstart.md` |
| `headless:next-frontend` | `apps/server` + `apps/next-frontend` | `5150`, `3100` | Frontend storefront owner | `apps/next-frontend`, `docs/UI/storefront.md` |
| `ssr:leptos-storefront` | `apps/server` with `RUSTOK_RUNTIME_HOST_MODE=storefront_ssr` | Server HTTP port | Platform + storefront owner | [Server host modes](../../apps/server/docs/README.md) |
| `standalone:leptos-storefront` | `apps/server` API + `apps/storefront` CSR via Trunk | `5150`, `3101` with `trunk serve --port 3101` | Frontend storefront owner | [Trunk configuration](../../apps/storefront/Trunk.toml) |

Notes:
- The source of truth for module composition remains `modules.toml`; launch profiles
  do not change the module contract, they only define the runtime topology and host composition.
- In case of documentation conflict, `scripts/dev-start.sh` (for dev-start profiles)
  and the install/host entrypoints listed in the `Canonical source` column take precedence.

## Launch with Docker Compose

Install Docker Compose, Python 3.9+, OpenSSL, and `curl`. For a new development database,
provision the private JWT keyring once using the [local setup instructions](../../README.md#local-stack-launch).
Reuse the authorized keyring when starting an existing database.

```bash
./scripts/dev-start.sh
```

The launcher creates `.env.dev` if needed, starts PostgreSQL, applies migrations,
and starts the server. A first build may take several minutes. The default
profile serves the [admin](http://localhost:5150/admin),
[storefront](http://localhost:5150/) and [GraphQL API](http://localhost:5150/api/graphql)
at the same origin. Use the `server.environment` settings in
[Docker Compose](../../docker-compose.full-dev.yml) for the first local admin
login. An existing database keeps its existing account credentials.

A health check confirms the server is listening, not that the tenant's optional
modules have been activated. On a fresh database, activate the Commerce, Product,
and Cart modules and their dependencies in the tenant's module settings before
trying the catalog or cart. The module navigation can show compiled defaults before
the tenant has recorded enablement. Catalog and cart requests require that explicit
intent; do not bypass it by writing directly to the database. With the modules
enabled, the catalog returns an empty list until you publish a product.

To load the [default starter blueprint](#starter-blueprints--demo-data) into the
Compose development tenant, run the existing starter command inside the server
container:

```bash
docker compose --env-file .env.dev -f docker-compose.yml -f docker-compose.full-dev.yml --profile server \
  exec -T server cargo run --locked -p rustok-cli --bin rustok-cli -- \
  starter import --tenant-slug default --starter default --email admin@localhost.invalid
```

## 🛠 Useful Commands

```bash
# Stop all services
./scripts/dev-start.sh stop

# Restart
./scripts/dev-start.sh restart

# Logs
./scripts/dev-start.sh logs
./scripts/dev-start.sh logs server

# Status
./scripts/dev-start.sh status

# Start the additional admin clients
./scripts/dev-start.sh start admin

# Start all additional development clients
./scripts/dev-start.sh start full-dev

# Help
./scripts/dev-start.sh --help
```

## First Module

Create a headless module with localized records, then run its scoped checks:

```bash
cargo xtask module new release_notes --with-db --entity note --local-records
cargo xtask module test release_notes --test record
```

The second command validates the module, checks compilation, and runs its Rust
library tests and the generated SQLite integration fixture. Use `--dry-run`
to inspect the commands.

## 🔧 Manual Launch Without Docker

### Installer HTTP Adapter

The product installer is a hybrid layer on top of `rustok-installer`.
The production server binary does not parse `install` commands. The typed
platform CLI provides `install plan`, `install preflight`, `install apply`,
`install status`, and `seed apply`. `install apply` uses the shared executor-port
extraction; use the HTTP adapter when an interactive wizard is required.
The three install commands require an explicit portable `--root <path>`; the
server-side wizard binds the requested root to its host policy and production
requires `RUSTOK_INSTANCE_ROOT`.

The Leptos wizard should use a thin HTTP adapter rather than duplicating
bootstrap logic in the UI:

- `GET /api/install/status`
- `POST /api/install/plan`
- `POST /api/install/preflight`
- `POST /api/install/apply` returns `202 Accepted` and `job_id`
- `GET /api/install/jobs/{job_id}` polls the background job
- `GET /api/install/sessions/{session_id}/receipts` reads persisted receipts

`POST /api/install/plan` and `POST /api/install/preflight` accept an
`InstallPlan` JSON body. `POST /api/install/apply` accepts
`{ "plan": <InstallPlan>, "lock_owner": "operator", "lock_ttl_secs": 900 }`.
An HTTP `InstallPlan` includes the canonical `topology` shape. The wizard may
submit it with `composition: null`; the server replaces that field with the
selected distribution revision and deterministic hash before preflight or
apply. The trusted host also replaces any client-supplied bundle identity with
an exact owner-admitted release or a verified signed fresh-bootstrap receipt.
Monolith and distributed apply both require the same owner-controlled
desired/observed deployment adapter; current HTTP and CLI apply fail closed
until it is composed. Build and publication are separate operations and are
never triggered by install apply. A successful future apply records one
redacted deployment receipt for the complete role bundle, plus preflight,
config, database, migration, seed, admin, verify, and finalize receipts.

For mutating HTTP install requests, configure a setup token:

```powershell
$env:RUSTOK_INSTALL_SETUP_TOKEN="local-setup-token"
```

The client sends it with `x-rustok-setup-token` or
`Authorization: Bearer <token>`. Production HTTP apply without the token is
rejected.

### Bootstrap Without Docker Compose

The canonical path for local setup without Docker Compose:

```bash
cargo xtask install-dev --create-db
```

If the PostgreSQL admin user is different from `postgres:postgres`, pass it explicitly:

```bash
cargo xtask install-dev --create-db --pg-admin-url postgres://postgres:<password>@localhost:5432/postgres
```

The command checks local tools, prepares `.env.dev`, `apps/next-admin/.env.local`,
creates `modules.local.toml` for standalone UI, then delegates schema migration
and the development seed profile to `target/debug/rustok-cli`. It is a local
convenience wrapper, not a replacement for the durable installer HTTP pipeline.
After bootstrap, the server and admin panels are started separately so that logs and debug sessions do not mix.
The local `development.yaml` retains the full backend surface but disables maintenance workers
`workflow_cron_enabled`, `seo_bulk_enabled`, `seo_sitemap_enabled`, and `seo_index_repair_enabled`, so that interactive admin debugging does not compete with maintenance loops for the DB pool.

If `target/debug/rustok-cli` is not yet built, first run:

```bash
cargo build -p rustok-cli --bin rustok-cli
cargo xtask install-dev
```

### Starter Blueprints & Demo Data

The default starter blueprint produces the Fly-authored RU/EN homepage and assigns it to the active default Channel, with Blog and Forum content and header navigation. A demo environment using the dev seed profile automatically selects this pack. The installer can explicitly request the same owner content with `--import-demo-data true`, independently of environment and module selection; production still rejects the legacy Dev seed profile and defaults to no demo content. The first-run browser wizard suggests Demo + Content with the import checkbox selected; clear it to install without demo data. Selecting Production clears the checkbox, and any changed demo intent requires a fresh preflight.

Use `--tenant-slug default` for the default Compose tenant. The commands below
show the `demo` tenant used by the non-Docker bootstrap.

1. **Via CLI during tenant provisioning:**
   ```bash
   rustok-cli seed apply --environment demo --tenant-slug demo --profile dev --enable-modules pages,page_builder,blog,forum,taxonomy,navigation
   ```
2. **Via CLI on an existing workspace:**
   ```bash
   rustok-cli starter import --tenant-slug demo --starter default --email admin@demo.local
   ```
   Or validate the blueprint without database mutations:
   ```bash
   rustok-cli starter import --tenant-slug demo --starter default --email admin@demo.local --dry-run
   ```
3. **Via GraphQL in the Admin UI:**
   Execute the `importStarter` mutation under `modules:manage` or `tenants:manage` authority:
   ```graphql
   mutation {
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


### Requirements
- Rust toolchain (see `rust-toolchain.toml`)
- Node.js/Bun for Next.js applications
- PostgreSQL
- Trunk for Leptos applications (`cargo install trunk`)

### Launch

```bash
# backend
cd apps/server
cargo run

# next admin
cd apps/next-admin
bun install
bun run dev

# leptos admin
cd apps/admin
trunk serve --port 3001
```

`apps/admin/Trunk.toml` proxies `/api/*` to `http://localhost:5150/api/*`, so standalone
CSR-debug should not depend on Leptos `#[server]` endpoints. SSR/monolith profiles continue
to use `/api/fn/*` as the native transport.

## 📚 Related Documents

- [Docs index](../index.md)
- [UI documentation hub](../UI/README.md)
- [Admin ↔ Server connection](../UI/admin-server-connection-quickstart.md)
- [apps/next-admin README](../../apps/next-admin/README.md)
- [apps/admin docs](../../apps/admin/docs/README.md)
