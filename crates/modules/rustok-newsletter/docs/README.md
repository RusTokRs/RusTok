# Newsletter Module Documentation

## Purpose

The newsletter module provides cross-domain email campaign management for the RusToK platform. It is a standalone bounded context that aggregates content from multiple source modules (blog, forum, commerce) and delivers email campaigns to subscriber lists.

## Scope

- Owns subscriber lists, preferences, opt-in confirmation, and suppression logic.
- Owns campaign lifecycle management, draft editing, and scheduling.
- Provides typed `NewsletterContentProvider` integration points for content sources.

## Architecture

### Bounded Context

Newsletter is NOT a sub-feature of any source module:

- **Subscriber management** — subscription state, confirmation and suppression; confirmation tokens are checked, but delivery is not yet wired
- **Campaign lifecycle** — draft → scheduled → sending → sent / cancelled
- **Content aggregation** — source modules implement `NewsletterContentProvider` trait
- **Delivery** — not wired; future delivery goes through `rustok-email-ports`, not the Email implementation

### Cross-Module Integration

Both the Newsletter runtime and native source modules depend on the
[`rustok-newsletter-ports` package](../ports/README.md).
Native sources and the owner also depend on the separate
[`rustok-newsletter-embedded` bridge](../embedded/README.md). A source registers
its provider factory through `NewsletterContentSources::register` in the
standard module hook.
The server does not need to know the source's implementation.

### Dependencies

- Email remains a module installation dependency, not a Rust dependency on the Email engine.
- `rustok-newsletter-ports` — portable cross-boundary contracts
- `rustok-newsletter-embedded` — native-only factory registration

### Storage binding

The host resolves and authorizes the active storage binding. The GraphQL
adapter checks effective Newsletter policy on each request. The embedded
campaign adapter checks the caller and the same effective policy before
running a command or replaying a receipt. Both use platform `StorageScope`
for owner reads, inserts, updates and deletes. The SeaORM business models
contain subscriber, campaign and segment-link fields. Existing database
partitions and indexes stay in place, with the platform supplying the
partition predicate and insert value. The content-provider request retains
its published partition field.

## Database Schema

### Tables

- `newsletter_subscribers` — subscriber records with status, confirmation tokens
- `newsletter_campaigns` — campaign definitions with lifecycle status
- `newsletter_subscriptions` — many-to-many subscriber ↔ segment mapping

### Indexes

- `idx_newsletter_subscribers_tenant_email` — unique email per tenant
- `idx_newsletter_subscribers_tenant_status` — filtered queries by status
- `idx_newsletter_subscribers_confirm_token` — tenant-scoped confirmation digest lookups
- `idx_newsletter_campaigns_tenant_status` — filtered campaign listings
- `idx_newsletter_campaigns_scheduled` — scheduler worker queries
- `idx_newsletter_subscriptions_unique` — unique subscriber+segment pair

## API Surface

### GraphQL

The optional `tenantId` must match the binding resolved by the host. Signup
and token confirmation are public when Newsletter is enabled. The ID-based
unsubscribe mutation requires the `NEWSLETTER_UPDATE` permission. Queries
and other mutations require their respective Newsletter permissions.
Updates and inserts validate the stored subscriber locale (16 characters)
and campaign preheader (255 characters) consistently on SQLite and PostgreSQL.
Existing values remain readable.

**Queries:**
- `newsletterSubscriber(id, tenantId)` — get subscriber by ID
- `newsletterSubscribers(tenantId, page, perPage, status, search)` — list subscribers
- `newsletterCampaign(id, tenantId)` — get campaign by ID
- `newsletterCampaigns(tenantId, page, perPage, status)` — list campaigns

**Mutations:**
- `newsletterSubscribe(input, tenantId)` — subscribe new email
- `newsletterConfirmSubscription(id, token, tenantId)` — consume a pending subscription’s one-time token
- `newsletterUnsubscribe(id, tenantId)` — unsubscribe a subscriber as an operator
- `newsletterUpdateSubscriber(id, input, tenantId)` — update metadata
- `newsletterDeleteSubscriber(id, tenantId)` — delete subscriber
- `newsletterCreateCampaign(input, tenantId)` — create draft campaign
- `newsletterUpdateCampaign(id, input, tenantId)` — update draft campaign
- `newsletterScheduleCampaign(id, input, tenantId)` — schedule campaign
- `newsletterCancelCampaign(id, tenantId)` — cancel campaign
- `newsletterDeleteCampaign(id, tenantId)` — delete campaign

### Ports

Campaign and content-provider types are published by `rustok-newsletter-ports`.

**`NewsletterContentProvider`** — trait for source modules:
- `source_slug()` — identifier (e.g., "blog", "forum")
- `fetch_content(request)` — fetch recent content items
- `has_content(tenant_id)` — check if content available

The GraphQL adapter calls owner-local subscriber services. The native ports
cover campaign operations and content sources.

**`NewsletterCampaignPort`** — typed port for campaign operations:
- `create_campaign()`, `schedule_campaign()`, `cancel_campaign()`, `fetch_campaign_content()`
- The tenant comes from trusted `PortContext`. Resolve the embedded adapter via `campaign_port_from_host`. It checks module enablement and Newsletter grants for a trusted user.

## State Machines

### Subscriber Lifecycle

```
Pending ──[confirm]──→ Active ──[unsubscribe]──→ Unsubscribed
  │                       │                           │
  └──[unsubscribe]──→ Unsubscribed ←──[reactivate]────┘
                          │
              Active ──[suppress]──→ Suppressed ──[reactivate]──→ Active
```

Valid transitions:
- Pending → Active (confirmed)
- Pending → Unsubscribed (explicit cancel before confirm)
- Active → Unsubscribed (user unsubscribes)
- Active → Suppressed (bounce/complaint)
- Unsubscribed → Active (re-subscribe with new confirmation)
- Suppressed → Active (manual admin re-activation)

### Campaign Lifecycle

```
Draft ──[schedule]──→ Scheduled ──[start_sending]──→ Sending ──[complete]──→ Sent
  │                       │                            │
  └──[cancel]──→ Cancelled ←──[cancel]─────────────────┘
```

Valid transitions:
- Draft → Scheduled (admin schedules for delivery)
- Draft → Cancelled (admin discards draft)
- Scheduled → Sending (scheduler picks up campaign)
- Scheduled → Cancelled (admin cancels scheduled campaign)
- Sending → Sent (delivery completes)
- Sending → Cancelled (admin aborts in-flight campaign)

## Module Layout

```
src/
  lib.rs              crate facade, re-exports
  module.rs           RusToKModule, MigrationSource, runtime registration
  error.rs            domain error contract
  domain/             state machines, value objects, invariants
  dto/                request/response data contracts
  entities/           SeaORM entity mappings
  services/           application use cases
  ports/              cross-boundary port implementations
  migrations/         schema migrations
  graphql/            GraphQL adapters
```

## FFA/FBA Readiness

### Status Block

- **Module slug:** `newsletter`
- **Ownership:** first_party
- **Runtime kind:** Optional
- **Rollback unit:** Component
- **Data boundary owner:** `newsletter_subscribers`, `newsletter_campaigns`, `newsletter_subscriptions`
- **Native migrations:** `m20261009_000040_create_newsletter_tables`
- **Supported migration policy:** AdditiveOnly
- **Predecessor standby strategy:** none
- **Rollback eligibility:** AutomaticSingleAttempt
- **Recovery invariants:** Monotonic epoch, idempotency receipts, zero-flapping

### Canonical Contracts

- **Domain errors:** `NewsletterError` with typed variants
- **Request context:** `PortContext` from `rustok-api`
- **Cross-module ports:** `NewsletterContentProvider`, `NewsletterCampaignPort`
- **Persistence:** SeaORM entities, private to module
- **Lifecycle commands:** Execute domain transition table (subscriber/campaign state machines)
- **Public transports:** GraphQL with owner-safe error mapping

## Implementation Status

✅ **Completed:**
- API crate with contracts
- Domain state machines
- DTO layer
- Entity mappings
- Migrations
- Services (subscriber, campaign)
- Ports implementation
- GraphQL layer
- Module registration
- Workspace integration

⏳ **Next Steps:**
- Remaining content provider implementations (Forum and Commerce)
- Email template system integration
- Campaign scheduler worker
- Admin UI package (`rustok-newsletter-admin`)
- Integration tests
## Integration

- Planned delivery uses `EmailDeliveryPort` and `EmailTemplateProvider` from `rustok-email-ports`. Confirmation email still requires a trusted tenant-bound link and delivery admission/recovery; public signup does not send email.
- Subscriber and campaign publication through the shared Events writer remains pending.
- Reads content from enabled, registered native sources via `NewsletterContentProvider`. Blog registers the `blog` source for tenant-wide public posts. Forum and Commerce providers are not yet implemented.

## Verification

- `cargo xtask module validate newsletter`
- `cargo test -p rustok-newsletter`

## Related Documents

- [Implementation plan](./implementation-plan.md)
- [Crate README](../README.md)
- [Central Registry](../../../../docs/modules/registry.md)

## License

Workspace license applies.
