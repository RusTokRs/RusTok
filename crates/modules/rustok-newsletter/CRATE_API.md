# rustok-newsletter / CRATE_API

## Public surface

- Modules: `domain`, `dto`, `entities`, `error`, `graphql`, `migrations`, `model`, `module`, `ports`, `services`.
- Types: `NewsletterModule`, `SubscriberService`, `CampaignService`, `NewsletterError`, `NewsletterResult<T>`.
- Core DTOs & Models: `SubscriberStatus`, `CampaignStatus`, `SubscribeInput`, `CreateCampaignInput`, `ScheduleCampaignInput`, `NewsletterContentItem`, `ContentFetchRequest`.

## Platform Capability Bindings
- **Core Module Registration**: Exposes `NewsletterModule` implementing `RusToKModule` (slug `"newsletter"`, kind `ModuleKind::Optional`, dependencies `["email"]`) and `MigrationSource`. The owner declares the canonical Newsletter grant keys so the host can associate them with effective module availability.
- **Subscriber & List Management**:
  - `SubscriberService`: Owner-local subscription lists and status transitions (`Pending`, `Active`, `Unsubscribed`, `Suppressed`).
  - No native subscriber port is published. The GraphQL subscriber operations
    require an active tenant resolved by the host for public mutations, or an
    authenticated tenant-bound actor with the relevant grant for admin operations.
    The tenant argument is a consistency check, not a tenant selector. The
    Confirmation requires both the subscriber ID and its one-time token. The
    owner issues the secret only to trusted delivery code, stores a digest,
    and consumes it atomically while pending and less than 24 hours old.
    Public signup does not return it, and email delivery is not wired yet.
    The public unsubscribe handler remains ID-based.
- **Campaign Lifecycle & Delivery**:
  - `CampaignService`: Campaign creation, content assembly, scheduling, dispatch, cancellation, and metrics.
  - `NewsletterCampaignPort`: Embedded campaign scheduling and management.
    All operations take the tenant from trusted `PortContext`, not a separate
    parameter. The adapter requires a valid user and an effective Newsletter
    grant: CREATE for draft creation, UPDATE for schedule/cancel, READ for
    content. The host still needs to verify the tenant-bound principal and
    supply current grants before dispatch. Resolve through `rustok_newsletter_embedded::campaign_port_from_host`:
    it requires the Newsletter runtime extension and the host's effective
    module-policy reader. A disabled tenant is denied before service access.
    For content reads, the campaign and every registered source are checked
    in the campaign tenant. Missing or uninitialized sources return
    `newsletter.content_source_unavailable`; a source without an enabled
    owner returns `newsletter.content_source_disabled`. Newsletter does not
    return a partial digest. A campaign with no sources returns an empty list.
    Preview reads validate and canonicalize the caller's request locale before
    invoking providers. Sources select translations and report their effective
    locale; this does not set a campaign or subscriber delivery language.
    Sources may supply a validated `storefront_route` independent of deployment.
    It is the owner's route key, not an email URL. The storefront host must
    apply its route mapping and trusted public base; Newsletter does not infer
    a tenant or storefront from an admin request. The native caller may pass a
    `NewsletterStorefrontBase` selected from trusted deployment configuration
    to `fetch_campaign_content`. When present, Newsletter resolves each
    `storefront_route` against it and sets the item's `url`. Without it,
    existing source-provided URLs are preserved and no storefront is selected.
    Items without a route keep their source-provided URLs in either mode.
    This is preview-only; it does not persist a storefront or send email.
    All three port writes require a non-empty `PortContext.idempotency_key`.
    For the same tenant, actor and operation, an exact retry replays the
    original draft ID or transition acknowledgement while the platform receipt
    is retained. A different subject or input under the same key conflicts.
    The campaign mutation and its success receipt commit together.
    All operations require a positive `deadline_ms` remaining budget,
    capped at 30 seconds. The budget includes policy, storage and provider
    work. A write timeout during commit does not prove rollback: retry the
    exact command with the same key and a fresh budget.
- **Content Aggregation**:
  - Native source modules use `rustok_newsletter_embedded::NewsletterContentSources::register` in their
    standard module runtime-extension hook. The host records the module's
    identity and rejects duplicate source slugs during startup. Neither
    Newsletter nor the server needs a dependency on individual sources.
    This path serves campaign content reads; it does not start email delivery.

## Domain Collaborations
- **Core Platform**: Integrates with `rustok-core` module system and `rustok-api` port context and errors.
- **Email**: Retained as an installation dependency. Newsletter does not link the Email implementation crate. Future delivery uses the owner’s `rustok-email-ports` contract.

## Minimum Contract Set

### Input DTOs/Commands
- `SubscribeInput` (`email`, `name`, `locale`)
- `newsletterConfirmSubscription` (`id`, `token`, optional `tenantId`)
- `UnsubscribeInput` (`token`, `reason`)
- `CreateCampaignInput` (`title`, `subject`, `content_html`, `content_text`, `segment_id`)
- `ScheduleCampaignInput` (`scheduled_at`)

### Domain Invariants
- Campaign lifecycle transitions: Only `Draft` is editable; `Draft` -> `Scheduled` -> `Sending` -> `Sent`; `Draft`/`Scheduled` -> `Cancelled`. `Sent` and `Cancelled` are terminal.
- Campaign create/edit accepts an ordered list of up to 50 unique, valid
  `ContentSourceSlug` values. The empty list is valid; source availability
  is checked at preview time. Invalid saved lists fail preview before invoking
  providers and fail scheduling before changing campaign state. The draft
  remains editable. The scheduling write rejects a source list that changed
  after validation, even if the campaign is still a draft. After repair, use a
  new idempotency key to schedule; retrying a recorded rejection replays it.
- Campaign updates, schedule/cancel transitions and deletions check the observed
  status and tenant at write time. A stale transition returns a conflict instead
  of writing over the newer state. Only draft and cancelled campaigns can be deleted.
- Subscriber lifecycle transitions: `Pending` -> `Active` -> `Unsubscribed` / `Suppressed`. Same state is not a valid transition.
- Tenant isolation: All subscriber, list, campaign, and dispatch records are strictly partitioned by `tenant_id`.
- Email format & uniqueness: Emails must be valid format and unique per tenant. Duplicate active subscriptions return conflict / idempotent existing ID.

### Events / Outbox Side Effects
- Planned subscriber confirmation fact: `SubscriberConfirmed`.
- Planned unsubscription fact: `SubscriberUnsubscribed`.
- Campaign progression currently uses owner state and Email integration.

### Errors / Failure Codes
- `NewsletterError::SubscriberNotFound` — subscriber ID does not exist.
- `NewsletterError::DuplicateSubscriber` — email is already subscribed in this tenant.
- `NewsletterError::InvalidConfirmation` — generic rejection for an unusable, expired, or consumed confirmation token.
- `NewsletterError::InvalidSubscriberState` — illegal subscriber state machine transition.
- `NewsletterError::CampaignNotFound` — campaign ID does not exist.
- `NewsletterError::InvalidCampaignState` — illegal campaign state machine transition.
- `NewsletterError::Database` — underlying SeaORM persistence error.
