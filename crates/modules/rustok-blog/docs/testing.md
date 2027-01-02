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

## REST and GraphQL comparison

Blog is the first [operation parity pilot](implementation-plan.md#rest-and-graphql-pilot).
Use the [shared verification rules](../../../../docs/backend/module-backend-verification.md#api-parity-and-cross-transport-tests)
with the [Blog command guarantees](../CRATE_API.md#replayable-post-creation).
The following commands run the existing local targets. Their REST and GraphQL
cases have separate fixtures. PostgreSQL cases require explicit opt-in.

```sh
cargo test --locked -p rustok-blog --test post_creation
cargo test --locked -p rustok-blog --test post_edit_transport
```

### Operation mapping

Start with an authenticated author allowed to create, read and update the
same draft. Use the module's [router](../src/controllers/posts.rs),
[mutation](../src/graphql/mutation.rs) and [detail query](../src/graphql/query.rs).
The table describes a single authoring scope. Anonymous public reading and
editorial preview have different audiences.

| Intent | REST | GraphQL | Common observation |
| --- | --- | --- | --- |
| Create draft | `POST /api/blog/posts`, flat JSON with `command_id`. Expect 201 and a JSON UUID. | `createPost(input: ...)` with `commandId`. Expect a UUID and no errors. | One non-nil ID, one draft at revision 1 under the acting project and author, one committed event in this fixture. |
| Read draft | `GET /api/blog/posts/{id}` with read authority. Expect 200 and the article. | `post(id: ..., locale: ...)` with a matching authorized context and field selection. | Match the ID, title, excerpt, version, author and applicable language fields against the owner state. |
| Edit | `PUT /api/blog/posts/{id}` with command ID and flattened patch. Expect 200 with an empty body. | `updatePost(id: ..., input: ...)` with the same logical patch. Expect true and no errors. | One revision increment and one edit event. Reload the detail with separately authorized access. |

Use the intersection of the [REST command](../src/dto/post.rs) and
[GraphQL inputs](../src/graphql/types.rs). Preserve the distinction between
omission, explicit null and a value for patchable fields. GraphQL currently
sets `metadata` to `None`. A REST command containing custom metadata cannot
be replayed by silently dropping it from a GraphQL request. For a foreign
draft, check REST 404 for an otherwise authorized foreign reader and
GraphQL null for a hidden `post` after admission. A rejected module, tenant
hint or channel can fail earlier. Assert that exact boundary and verify
that no title, author or other protected value leaked.

### First shared scenario

This is the acceptance specification for the next implementation. The
existing [fixture](../tests/support/transport.rs) provides migrated storage,
an active tenant, an actor and the transactional Outbox adapter. Use an
Axum request through the owner router and execute the real Blog schema in
process. Build both from the same fixture for a shared-state scenario.
Pass the same actor, channel, grants and effective locale explicitly. The
router fixture injects French request context while the project defaults
to English. Pin English for the baseline and test fallback separately.

1. Create an English draft titled `Original` with a non-empty excerpt,
   a single paragraph, no tags and `publish = false`. Keep command C and
   its complete input. Read through the other interface and assert revision 1.
2. Simulate a lost acknowledgement by discarding the response after commit.
   In this variant recover the ID by replaying C over the other transport,
   then compare it with the persisted ID. Assert a single creation effect.
3. With a different command E and predecessor version 1, set the title to
   `Edited` and clear the excerpt. Read through the other transport. Expect
   revision 2, the new title, a cleared excerpt, one post and two total
   events on the initially empty fixture. Check subjects and actor as well
   as counts. Repeat with an omitted excerpt on a fresh fixture and assert
   the original excerpt survives.
4. Retry E unchanged through the other API. Expect the original acknowledgement
   with no new event or version. Commit another valid edit, replay E again
   and verify the latest state survives. Reuse E with another title and
   require a conflict. A fresh ID against an old revision is a different case.
5. Repeat with the starting transport reversed on fresh storage. Run the
   independent single-transport cases against the same expectations first.
   Deliberately alter one expected revision or event count in a disposable
   control and confirm the corresponding assertion catches it.

Observe committed effects before running any cleanup. Keep a durable
rejection separate from permission denial, a malformed request or a lost
response. For the [edit contract](../CRATE_API.md#replayable-post-editing),
only a confirmed rejection carries the GraphQL `outcome = rejected`
marker. Keep the original intent after uncertain completion. Never infer
write authority or write failure from the subsequent detail read.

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
