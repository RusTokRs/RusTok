## Current state

The `rustok-newsletter` module provides subscriber lists, preference management, and email campaign orchestration. API contracts, domain entities, migrations, and GraphQL resolvers are implemented.

## Scope

- Manage subscribers, opt-in/opt-out status, and confirmation tokens.
- Orchestrate campaign drafts, scheduling, and email delivery via `rustok-email-ports`.
- Aggregate content from multiple sources via `NewsletterContentProvider`.

## Module Identity

- **Slug:** `newsletter`
- **Crate:** `rustok-newsletter`
- **Public campaign and content types:** [`rustok-newsletter-ports`](../ports/README.md)
- **Kind:** Optional
- **Category:** Communication / Marketing

## FFA/FBA Status

| Dimension | Status |
|---|---|
| FBA readiness | `in_progress` — embedded host binding tested; no production or remote evidence |
| Canonical domain contract | ✅ Defined |
| Request context | ✅ `PortContext` from `rustok-api` |
| Data ownership | ✅ 3 tables owned |
| Cross-module ports | ✅ ContentProvider, CampaignPort |
| Central board row | ⏳ Pending |
| Transport adapters | ✅ GraphQL complete |
| Module-owned UI | ⏳ Pending (admin package) |

The [campaign registry](../contracts/newsletter-fba-registry.json) records
`newsletter.campaign` and the current Rust operations. The adapter takes the
tenant only from trusted `PortContext` and rejects malformed or nil tenant
IDs before invoking a service. It expects an authenticated user with an
effective Newsletter grant from the host: CREATE for draft creation, UPDATE for
schedule/cancel, READ for content. The platform MANAGE grant covers those
operations. Service and system actors are not admitted by this adapter.
The module publishes a factory through `ModuleRuntimeExtensions`; no host
special case or new transport is needed. `campaign_port_from_host` fails to
resolve without the owner or the policy reader. Every admitted operation checks
the tenant's current module-policy decision before calling the owner service.
Content reads fail explicitly if the host has no content registry.

Tests through the registered port use SQLite, a policy fixture and a content
provider fixture. A disposable ordinary HTTP server on PostgreSQL also
verified a native external module with real test-account grants: creation
replayed the same draft, and anonymous and customer calls were denied.
No production installation, live mailing or remote profile was verified.
Consumers must supply trusted tenant-bound grants.
Draft creation, scheduling and cancellation require the caller to retain
one key per command across retries. They commit success receipts with
their campaign changes through the platform's owner-operation storage.
Authorization and module policy are checked before every replay. An exact
retry does not reapply a past transition, even if the campaign has since
changed. A receipt completion failure rolls back the campaign change.
The embedded port requires a positive remaining deadline, capped at 30
seconds, from entry to completion. It checks the budget again before
committing. A timeout during commit leaves the caller without a confirmed
outcome; retry with the same key. An interrupted receipt may remain in
processing until the platform can reclaim the lease. These guarantees
do not apply to the GraphQL surface. No fallback provider exists.

The ordinary server's `mod-newsletter` feature selects the existing owner
migration for both startup migration and installer schema application.
The migration uses the same name and SQL as the module registry. The server build job in CI verifies feature forwarding from the minimal `mod-newsletter`
server build through installer persistence to the migrator and its
migration-only Newsletter owner.

## Storage isolation

Owner services and entities use the platform binding for subscriber, segment
membership and campaign data. GraphQL checks effective module policy as the
embedded campaign port already does. The change reuses the existing database
schema and campaign receipt format. Fixtures cover two bindings, single-binding
operation, grant withdrawal, confirmation, command replay and scoped updates.
Runtime verification of the updated fixtures is pending.

## Public contract response validation (pass 1)

On base `9a73848649`, CodeGraph traced `NewsletterContentProvider`,
`NewsletterCampaignFactory`, `campaign_port_from_host`, and `ContentSourceSlug`
from the external Blog registration and portable contract into the owner
preview and independent native-source test. The slug's derived deserializer
previously bypassed its constructor; it now uses the same validator without
changing valid string wire representations. The selected preview validates
provider length, exact source, unique non-nil item identities and canonical
effective locale through the portable request validator before returning
content. Invalid results are rejected as a typed invariant violation; a valid
empty result and canonical fallback remain supported. The embedded feature's
runtime/API dependency remains a distinct layout finding, not resolved by
this change. Verification: locked offline portable tests 8/8, selected owner SQLite
`host_campaign_port_preserves_tenant_and_fails_closed` 1/1, independent
`native_source` 1/1, and scoped strict remediation gate passed. Refreshed
CodeGraph (11,578 files; index current): `callers ContentSourceSlug`,
`callers validate_response`, `callees fetch_for_sources`, and
`impact NewsletterContentProvider` confirm the owner preview calls the
portable validator; Blog and the independent fixture remain real providers.
The broad `affected` query is conservative; full owner inventory,
PostgreSQL and delivery verification remain open.

### Separate portable and native registration (pass 2)

On base `40f0b56582`, CodeGraph traced the four direct source-registry import
sites, the campaign registration and 24 impacted symbols. The existing
Reactions native bridge pattern is reused: `rustok-newsletter-ports` is now
portable in every feature profile; the same typed host registration and
factory registry live in `rustok-newsletter-embedded`. Newsletter and Blog
select that package only in their server profile. It neither creates a module
nor links the Newsletter owner. The registration-hook owner binding, slug
uniqueness, selected provider and response checks remain unchanged.

Locked offline normal/build Cargo trees confirm no Core/SeaORM/native bridge
in the portable package, and no Newsletter runtime in the bridge or Blog
consumer. The 8 portable tests, the independent native source (1/1), the
native duplicate/outside-hook regression (1/1), both host-policy regressions
(2/2), strict Newsletter and Blog layout checks and the 20 Newsletter source
checks passed. The staged remediation gate for `rustok-newsletter-embedded`
(including all-targets Clippy and architecture/diff guards) also passed. The
actual Blog SQLite consumer regression passed (1/1):
`cargo test --locked --offline -p rustok-blog --test database_profiles
sqlite_newsletter_content_uses_registered_blog_provider`.
Re-traced after the full graph resolved: 4 direct registry imports, 24 impacted
symbols including Blog SQLite/PostgreSQL fixture methods, 1 campaign factory
registration and 18 preview callees; source confirms the actual typed factory
where the graph's generic `build` name matches an unrelated Distribution
method. No deployment or email delivery claim.

## Release and Data Rollback Readiness

| Field | Value |
|---|---|
| Runtime kind | Optional |
| Rollback unit | Component |
| Data boundary owner | `newsletter_subscribers`, `newsletter_campaigns`, `newsletter_subscriptions` |
| Native migrations | `m20261009_000040_create_newsletter_tables` (AdditiveOnly) |
| Supported migration policy | AdditiveOnly |
| Predecessor standby strategy | none |
| Rollback eligibility | AutomaticSingleAttempt |
| Recovery invariants | Monotonic epoch, idempotency receipts, zero-flapping |

## Milestones

### Phase 1: Core Infrastructure ✅

- [x] Owner crate exposes source-level contracts
- [x] Domain state machines (subscriber, campaign)
- [x] DTO layer
- [x] Entity mappings
- [x] Migrations
- [x] Services (subscriber, campaign)
- [x] Ports implementation
- [x] GraphQL layer
- [x] Module registration
- [x] Workspace integration

### Phase 2: Content Providers ⏳

- [ ] Blog content provider implementation
- [ ] Forum content provider implementation
- [ ] Commerce content provider implementation
- [ ] Content provider registry wiring
- [ ] Content aggregation service

### Phase 3: Delivery System ⏳

- [ ] Email template system integration
- [ ] Campaign renderer (content → HTML email)
- [ ] Email delivery via `EmailDeliveryPort`
- [ ] Delivery tracking and receipts
- [ ] Bounce/suppression handling

### Phase 4: Scheduler ⏳

- [ ] Campaign scheduler worker
- [ ] Scheduled campaign pickup
- [ ] Batch sending with rate limiting
- [ ] Progress tracking
- [ ] Failure recovery

### Phase 5: Admin UI ⏳

- [ ] `rustok-newsletter-admin` package
- [ ] Subscriber management UI
- [ ] Campaign builder UI
- [ ] Campaign preview
- [ ] Analytics dashboard

### Phase 6: Public API ⏳

- [ ] Public subscription endpoint (storefront)
- [ ] Double opt-in confirmation flow
- [ ] Unsubscribe page
- [ ] Preference center

## Cross-Module Integration Points

### Blog → Newsletter

```rust
// rustok-blog implements NewsletterContentProvider
impl NewsletterContentProvider for BlogContentProvider {
    fn source_slug(&self) -> ContentSourceSlug {
        ContentSourceSlug::new("blog").unwrap()
    }
    
    async fn fetch_content(&self, request: ContentFetchRequest) -> Result<Vec<NewsletterContentItem>, NewsletterApiError> {
        // Fetch recent published posts
    }
}
```

### Forum → Newsletter

```rust
// rustok-forum implements NewsletterContentProvider
impl NewsletterContentProvider for ForumContentProvider {
    fn source_slug(&self) -> ContentSourceSlug {
        ContentSourceSlug::new("forum").unwrap()
    }
    
    async fn fetch_content(&self, request: ContentFetchRequest) -> Result<Vec<NewsletterContentItem>, NewsletterApiError> {
        // Fetch hot topics
    }
}
```

### Commerce → Newsletter

```rust
// rustok-commerce implements NewsletterContentProvider
impl NewsletterContentProvider for CommerceContentProvider {
    fn source_slug(&self) -> ContentSourceSlug {
        ContentSourceSlug::new("commerce").unwrap()
    }
    
    async fn fetch_content(&self, request: ContentFetchRequest) -> Result<Vec<NewsletterContentItem>, NewsletterApiError> {
        // Fetch new products, promotions
    }
}
```

## Testing Strategy

### Unit Tests

- Domain state machines (subscriber/campaign transitions)
- Validation logic
- Error mapping

### Integration Tests

- Subscriber CRUD operations
- Campaign lifecycle
- Port implementations
- GraphQL resolvers

### Contract Tests

- Content provider contract compliance
- Port contract compliance
- Migration safety

## Security Considerations

- Email addresses stored in lowercase, trimmed
- Confirmation tokens are cryptographically random
- Subscriber data is tenant-isolated
- Campaign operations require appropriate permissions
- PII handling follows platform privacy policy

## Performance Considerations

- Indexed queries for common access patterns
- Paginated list operations
- Batch sending with rate limiting (future)
- Content caching (future)

## Monitoring and Observability

- Structured logging with tracing
- Campaign delivery metrics (future)
- Subscriber growth metrics (future)
- Error rate tracking

## Dependencies

### Required

- `rustok-email-ports` — target delivery boundary (not wired); Email is a module installation dependency
- Campaign and subscriber state are authoritative in Newsletter. Email delivery uses the Email port.

### Optional

- Blog registers `blog` via the published Newsletter ports; Newsletter has no dependency on the Blog implementation.
- `rustok-forum` — forum content provider
- `rustok-commerce` — commerce content provider

## Verification

- `cargo xtask module validate newsletter`
- `cargo test -p rustok-newsletter`

## Update Rules

- Keep this implementation plan synchronized with architectural decisions and owner contracts.
- Document additions to subscriber states, campaign workflows, or delivery providers before changing contracts.
