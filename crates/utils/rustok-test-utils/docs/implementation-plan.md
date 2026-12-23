# rustok-test-utils implementation plan

## Current state

`rustok-test-utils` is the shared test-time composition crate. It provides
SQLite setup and transactions, validated isolated PostgreSQL database helpers
and schema assertions, event-bus/transport doubles, fixtures, identity
helpers, and common assertions. It is used by the server and multiple domain
modules and must remain confined to test dependencies; it owns no production
runtime or domain behavior.
The opt-in JWT fixture module generates independent RSA pairs in memory;
Auth owns validation of the resulting document. Initial Auth and server
consumers are migrated; broader fixture migration and execution remain open.

## Boundary

- Owner: platform testing foundation.
- Consumers use it only from test or dev dependencies. Production crates must
  not gain a `rustok-test-utils` dependency.
- `rustok-core`, `rustok-events`, and `rustok-api` contracts remain canonical;
  test utilities provide fixtures and doubles rather than replacement runtime
  semantics.
- The crate depends only on shared foundation/event test contracts. Domain
  modules must not be pulled into its dependency graph.

## Next results

Start with [mounted consumer tests](#mounted-consumer-tests) for the
[platform roadmap](../../../../docs/roadmaps/platform-delivery.md). Use the
results to guide migration of the remaining callers.

1. **Finish the neutral server-test migration.** Replace remaining
   legacy framework test-context use with reusable `rustok-test-utils` server/runtime
   fixtures. Done when the server test
   suite no longer needs framework test-context imports outside an explicitly
   temporary, named migration bridge.
2. **Lock the public mock and fixture contract.** Add focused regression tests
   for database transaction isolation, fixture defaults, tenant/RBAC context,
   event publication order, tenant filtering, and clear/reset behavior. Done
   when a breaking helper change fails self-tests rather than a downstream
   module suite.
3. **Publish supported testing recipes from real consumers.** Maintain a small
   scenario-to-helper guide for database, event/outbox, tenancy/RBAC, and
   cross-module integration tests; remove duplicated local helpers only after
   equivalent shared coverage exists. Done when new module tests can select a
   documented shared pattern without importing production logic.

## Mounted consumer tests

**Planned interface.** Let a module fixture supply its existing router,
schema, database and providers. Reuse test-scoped identity and event
[helpers](../src/lib.rs). Keep route registration, permissions and expected
domain outcomes in the consumer. A module name alone must never start the
full application or give a caller administrator rights.

The following illustrates the intended test syntax for two independent
Blog fixtures. The helper names are proposals. The [current tests](../../../modules/rustok-blog/tests/post_edit_transport.rs)
supply the actual request bodies and mutation.

```rust,ignore
let created = rest.as_actor(&editor).post_json("/api/blog/posts", payload).await?;
let post_id = created.assert_created().json::<Uuid>()?;

let result = schema.as_actor(&editor).graphql(create_post, variables).await?;
let other_id = result.assert_no_errors().data_at::<Uuid>("createPost")?;
```

### Acceptance cases

| Boundary | Positive check | Failure the helper must catch |
| --- | --- | --- |
| Request context | Scope actor, tenant, locale, channel and request identity to a single request. Include public and service callers. | A grant or tenant leaks into a parallel test or a later anonymous request. |
| HTTP | Check status, relevant headers, content type and bounded body against the declared format. Support scalar JSON, typed paths, empty responses and explicit text or binary contracts. | Wrong type, missing field, unexpected null, invalid JSON, oversized body or a body on an empty response passes on status alone. |
| GraphQL | Pass documents and variables to the selected schema. Check data paths, expected errors, codes and paths independently. Exercise the HTTP envelope through a mounted host when claimed. | HTTP 200 hides errors, partial data leaks a denied field or the resolver returns an unexpected error. Distinguish omitted values from null. |
| Persistence and events | Compare owner state before and after commit. Check required and forbidden events by type, tenant, identity, payload and count with the [existing transport](../src/events.rs). | Denial or rollback leaves a write or durable event. Replay creates an extra effect. Verify delivery separately from staging in Outbox. |
| External effects | Match expected calls and counts at explicit public ports. Assert queued work and completion separately. | An unexpected outbound request reaches a real provider or a missing expected call passes silently. |

For each negative control, deliberately corrupt one expectation and prove
the helper reports the operation, failed assertion and safe field path.
Exclude bodies, tokens, redeemable keys and personal data from diagnostics.

### Adoption order

- [ ] Apply the assertions to the [Blog edit tests](../../../modules/rustok-blog/docs/implementation-plan.md#api-test-reference).
  Prove that replacing the current `raw_body` fallback catches invalid JSON.
  Keep successful, denied and conflicting requests in the fixture.
- [ ] Reuse the same helpers with the [Digital Keys service client](../../../modules/rustok-digital-key/docs/implementation-plan.md#invoice-api-tests).
  Verify the second module needs no Blog dependency or domain-specific
  branch in the shared crate.
- [ ] Reject unexpected outbound calls in isolated tests. Scope doubles,
  recorded calls and controllable clocks to each test. Prove parallel
  isolation, retry deadlines and expiry without sleeping. Add mail, payment,
  storage, notification or AI doubles only at a demonstrated consumer port.
- [ ] Publish the proven recipe for [generated checks](../../../../xtask/docs/implementation-plan.md#generated-api-tests).
  Keep separate real PostgreSQL clock, locking, restart, delivery and
  explicitly configured external adapter checks.

## Verification

Record results for the helper regressions and both consumers separately.
For the current targets use the following scoped commands.

- `cargo test -p rustok-test-utils --lib`
- `cargo test -p rustok-blog --test post_edit_transport`
- `cargo test -p rustok-digital-key --lib bridge_router_bounds_receipt_and_delivery_to_the_authenticated_oauth_client`

Retain the existing checks.

- `cargo test -p rustok-test-utils --features jwt`
- `scripts/verify/verify-code-quality.sh` (test-utils remains dev-only for
  consumers)
- Targeted server test migration checks from the server test plan.

## References

- [Crate README](../README.md)
- [Module documentation](./README.md)
- [Testing guide](../../../../docs/guides/testing.md)
- [Axum runtime and operations CLI boundary](../../../../DECISIONS/2026-07-02-axum-runtime-and-ops-cli-boundary.md)
