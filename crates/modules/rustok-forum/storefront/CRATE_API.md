# Crate API: rustok-forum-storefront

## Public surface

### UI Components
- `ForumView`: Root storefront component for forum discussion feeds, topic lists, and thread views.

### Models
- `ForumTopicSelection`, `ForumTopicFeedOrder`: Public typed owner-feed selection accepted by `fetch_storefront_forum`; search, ranking, solved and unread predicates are evaluated by the owner, not on loaded cards.
- `StorefrontForumQuoteTargetKind`, `StorefrontForumQuoteContent`: Typed target and exact immutable quote-content response; response content is returned only after current access and publication checks.
- `StorefrontForumCategoryRouteDescriptor`, `StorefrontForumCategoryRouteDisposition`, `StorefrontForumCategoryRouteResolution`: Category route resolution models.
- `StorefrontForumTopicRouteDescriptor`, `StorefrontForumTopicRouteDisposition`, `StorefrontForumTopicRouteResolution`: Topic route resolution models.

### Transport & Resolvers
- `StorefrontForumBulkReadResult`, `TransportError`: Result and error representations for forum transport.
- `fetch_storefront_forum`, `fetch_storefront_reply_current_revision`, `fetch_storefront_topic_current_revision`: Forum data query functions.
- `forum_reactions_enabled_for_tenant` (SSR only): host composition hint from `ForumEngagementMode`, using the canonical settings reader. An unavailable policy is an error; Reactions still authorizes its own requests.
- `fetch_storefront_quote_content`, `fetch_storefront_quote_content_owner`: Exact-locale historical quote reads through the selected Native Server or GraphQL transport; failures never switch transports.
- `mark_all_storefront_topics_read`, `mark_storefront_category_read`, `mark_storefront_topic_read`: Read state tracking functions.
- `resolve_storefront_category_route`, `resolve_storefront_topic_route`: Canonical route resolution functions.

## Platform Capability Bindings
- Fluid Frontend Architecture (FFA) storefront package for `rustok-forum`.
- Dual-transport architecture: native Leptos server functions in SSR/hydrate, GraphQL queries in CSR/headless.
- Internationalization via `rustok-ui-i18n` supporting English, Russian, and Arabic catalogs.

## Domain Collaborations
- Collaborates with `rustok-forum` domain services for topic feed queries, reply authoring and `ForumQuoteContentReadService` historical quote resolution.
- Coordinates with `rustok-channel` and `rustok-outbox` for visibility checking and events.

## Minimum Contract Set

### Input DTOs/Commands
- `ForumView`: Entrypoint storefront view mounting forum discussions.
- Topic and reply creation commands with inline quote support.
- Historical quote content reads pin target kind, target ID, relation revision ID and the rendered effective locale; no current-body or locale fallback is permitted. The Native reply quote-revision lookup uses tenant/channel module enablement, the host taxonomy provider and grant-aware security before returning a revision fact.
- Mark-read commands for topics and categories.

### Domain Invariants
- Mounted Forum results and draft actions belong to a verified Auth scope; scoped native reads check the server audience and private GraphQL operations carry verified credentials.
- Only channel-visible categories and topics are accessible to users.
- Public quote reads enforce storefront channel/audience visibility; owner quote reads use the current author/moderator audience policy, including policy-admitted archived topics.
- The Next.js storefront verifies selected quote text against the exact public snapshot before attaching the relation; the Leptos package exposes equivalent APIs but does not yet render a quote-selection action.
- Anonymous users do not mutate read-state tracking rows.
- Zero business logic inside UI view templates; route resolution and mapping live in `core`.

### Events / Outbox Side Effects
- Emits topic and reply creation events, plus user read-state progression markers.

### Errors / Failure Codes
- Missing or deleted routes resolve cleanly to canonical 404/not-found dispositions.
- Transport failures display accessible error alert feedback.

