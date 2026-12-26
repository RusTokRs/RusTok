# Testing Blog

Run these commands at the workspace root. Start with the consumer closest to
your change, then test the boundary where a failure would be visible.

## First test

```sh
cargo test -p rustok-blog --test post_edit_transport rest_edit_requires_identity_and_replays_exact_patch -- --exact
```

The [test](../tests/post_edit_transport.rs) creates a draft through the owner
router, reads its revision, edits it twice with the same command, and checks
that only one edit committed. It also exercises missing identity, changed input,
an unauthorized caller and a second tenant. It runs with the local fixture.
Run the whole target to exercise GraphQL data, errors and rejection extensions.
Schema execution in this target does not exercise installed host middleware.

## Choose a boundary

| Change | Command or scenario |
| --- | --- |
| Rust API or example | `cargo doc -p rustok-blog -p rustok-blog-ports --all-features --no-deps --open` and `cargo test -p rustok-blog --doc`. Inspect the crate landing page and follow a Rust item link. |
| HTTP schema | `cargo test -p rustok-blog --test openapi_document_contract` |
| Category placement and atomic cleanup | `cargo test -p rustok-blog --test category_hierarchy --test category_taxonomy_delete_lifecycle` |
| Widgets and public projection | `cargo test -p rustok-blog --test widgets` and the [storefront package](../storefront/README.md) |
| Scope and route isolation | `cargo test -p rustok-blog --test storage_identity_profiles`; select the explicit PostgreSQL profile for database-specific behavior. |
| Comments and worker replay | `cargo test -p rustok-blog --lib services::comment_projection::tests`; use the [PostgreSQL](../tests/comment_projection_postgres_test.rs) and [restart](../tests/comment_projection_restart_postgres_test.rs) harnesses for locking and process recovery. |
| Client interaction | Run the affected Leptos package with its shipped features and the corresponding Next package. For an uncertain moderation or edit result, reload as the same actor, retry and check the owner state in both clients. |
| Docs metadata and repository links | `npm run verify:docs-rs -- --crate rustok-blog` and `npm run verify:docs`. These static checks complement a rendered Cargo build. |

## Disposable database profile

Preview the exact CI case before running it:

```sh
cargo xtask module test blog --profile database --case creation_outbox_failure_rolls_back_and_allows_the_same_command --dry-run
```

For execution, supply `RUSTOK_XTASK_DISPOSABLE_POSTGRES_URL` for a disposable
loopback PostgreSQL control database named `postgres`, then omit `--dry-run`.
The supervisor supplies the owner-specific `RUSTOK_BLOG_TEST_DATABASE_URL` and
applies foundation identity/Outbox, required Auth prerequisites, Content,
Taxonomy, Channel and Blog migrations. The [creation case](../tests/post_creation_postgres.rs)
forces an outbox failure, checks rollback, then retries the original command.
The [scoped workflow](../../../../.github/workflows/xtask-blog-check-evidence.yml)
records its exact targets. Use the [plan](implementation-plan.md) to distinguish
past execution from open host, database and mounted browser checks.
