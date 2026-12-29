# rustok-forum

## Storefront section homepage

Set the Forum module's optional `storefront_home_page_id` to the UUID of a
published Page Builder page. The optional content mounts only on the Forum
overview, not on topic or category routes. This field requires both Forum
and Pages and does not change the website homepage.

## Purpose

`rustok-forum` owns the forum domain with forum-owned persistence.

[Storage binding](docs/README.md#storage-binding) covers votes, subscriptions,
topic read state, tag assignments, accepted solutions and their merge follow-ups. It also covers
subscription policy, unread summaries, journal access, notification recipients,
search projection revisions and topic route resolution.

## Responsibilities

- Provide `ForumModule` metadata for the runtime registry.
- Own Forum category membership/bindings, topic/reply state, and moderation workflows; canonical Category identity, localized copy, hierarchy, routes and presentation are owned by `rustok-taxonomy`.
- Own forum subscriptions through forum-owned `forum_category_subscriptions` and
  `forum_topic_subscriptions`.
- Own per-user forum statistics through forum-owned `forum_user_stats`.
- Own forum voting state through forum-owned `forum_topic_votes` and `forum_reply_votes`.
- Own accepted-solution workflow for Q&A-style topics through forum-owned `forum_solutions`.
- Own forum topic tag attachments through forum-owned `forum_topic_tags` while reusing
  `rustok-taxonomy` as the shared term dictionary.
- Own forum topic donor payload in `forum_topics.metadata`, including the live attached-mode
  Flex integration for locale-aware custom fields through parallel localized records.
- Apply module-owned reply lifecycle rules, including pending replies for moderated categories and approved-only public storefront reads.
- Own forum storage tables for categories, topics, translations, replies, and channel access through `forum_topic_channel_access`.
- Expose shared multilingual contract fields on forum read surfaces:
  `requested_locale`, `effective_locale`, and `available_locales`.
- Own stable localized topic routes and locale-aware category route identity with immutable historical slug reservations while keeping route resolution separate from visibility authorization.
- Own immutable localized quote-content snapshots, relation-revision mappings and publication evidence. All quote reads use the same current-audience-aware Forum resolver; no current-body or locale fallback is permitted.
- Expose visibility-safe category route resolution through GraphQL and native storefront transports for the public category route.
- Own forum GraphQL and REST transport adapters alongside the domain services.
- Authorize Search and suggestion candidates with the exact resource `Read`
  permission before current publication, category/topic audience and channel
  checks. Denied kinds are omitted from the authorized candidate set; no
  authenticated principal is downgraded to anonymous authority.
- Publish moderation, mention and Search invalidations in the owner transaction through the Events publisher selected by the host.
- Keep REST category/topic/reply/user/widget handlers on narrow `ForumHttpRuntime` state; the manifest-declared Axum router builds it from `HostRuntimeContext` and a typed transactional event bus.
- Publish the forum widget contract-freeze catalog/validation surfaces (`ForumWidgetContractService`, `/api/forum/widgets/catalog`, `/api/forum/widgets/validate`, `forumWidgetCatalog`).
- Maintain page-builder consumer evidence for FW-2 fallback hardening and the live Wave 1 rollout packet, including static no-compile verification of fallback profiles, smoke outcomes, read-path no-5xx guarantees, numeric SLO thresholds, forum-owned observability traces, rollback decision, owner approvals, waiver-free evidence, monthly refresh/stale-rollout-block policy, non-empty required refresh sections, and machine-readable latest-refresh provenance.
- Publish a module-owned Leptos admin UI package in `admin/` for host composition.
- Publish a module-owned Leptos storefront UI package in `storefront/` for host composition.
- Publish the typed RBAC surface for `forum_categories:*`, `forum_topics:*`,
  and `forum_replies:*`.

## Interactions

- Uses `rustok-content-richtext` and `rustok-api::locale` directly; orchestration is composed outside Forum, without a direct Content runtime dependency. The existing host profile still selects Content for cross-owner flows.
- Collaborates with the Taxonomy owner through `ForumTaxonomyPort` for canonical Category identity, localized copy, hierarchy, routes/presentation and topic tags. `rustok-taxonomy` is a test-only Cargo dependency. The joint Forum+Taxonomy server distribution registers an in-process owner-API adapter; the Noop standalone fallback is not canonical Taxonomy behavior. The canonical category dual-write, read-cutover, tree/mutation and rollback atomicity integration fixtures explicitly select that same Distribution adapter through a dev-only dependency; they do not exercise the degraded standalone profile. Adapter Rust/runtime verification remains pending.
- Category slugs are translation-local. `ForumCategoryRouteService` owns the
  transport-neutral flat `/{locale}/forum/c/{slug}` identity, shared locale
  fallback semantics and immutable old-slug redirects. Historical
  `(tenant, locale, slug)` keys are permanently reserved and cannot be reclaimed
  by the original or another category. GraphQL and native storefront transports
  recheck the canonical category through the exact audience and channel boundary,
  and both storefronts mount the category URL for categories and subcategories. Topic routes use
  `/{locale}/forum/t/{short_id}/{slug}` with immutable redirect/tombstone history
  and a Rust storefront mount; ID routes remain compatibility paths. The Next.js storefront serves the same prefix at
  `src/app/[locale]/forum/t/[...slug]`, so a link the owner authors resolves on both hosts.
  Both topic feeds generate canonical routes from the admitted topic identity,
  **effective** locale and current slug, preserving return-feed filters. The
  requested feed locale must not replace the topic's effective locale on fallback;
  UUID compatibility routes are not new public feed links.
- A selected merged-source ID resolves through the immutable
  `forum_topic_merge_operations` chain to the terminal retained topic.
  `GET /api/forum/topics/{id}` returns an authorization-safe `308 Permanent Redirect`
  for a merged source and keeps the existing `200 TopicResponse` for a direct target.
- The manager-only GraphQL mutation `mergeForumTopic` composes the idempotent
  `ForumTopicMergeService` owner, derives tenant authority from the routed
  request, requires `forum_topics:manage`, and returns the immutable merge
  receipt instead of hydrating a topic response.
- Historical merge aliases resolve through the terminal retained topic using the
  recorded target locale as a preference, then the platform fallback and first
  available locale. A later merge into a topic without that preferred translation
  does not break the original URL. The immutable alias is not rewritten; the
  existing storefront audience authorization still governs the terminal target.
- Active localized topic routes reject a foreign historical claim on the same
  tenant/locale short identity, even when the requested slug differs. An exact
  historical alias must also bind its short identity to its source UUID.
  Ambiguous or inconsistent ownership fails closed instead of silently routing
  an old URL to another topic. Existing history is not rewritten.
- Delete/restore and rename-back do not reserve a second incompatible alias
  for the same topic and route key. A prior gone or self-rename alias remains
  immutable; a restored or subsequently merged topic resolves through current
  canonical identity, including historical gone routes. Different owners or
  conflicting merge destinations remain conflicts.
- Every successful delete captures a new immutable route-disclosure generation.
  A restored topic cannot disclose its prior gone snapshot; only the latest
  generation of a currently deleted topic may authorize a gone response.
  Generation-local channel scope remains sealed. Migration 49 preserves
  existing rows as generation one, requires stopped older writers, and rejects
  a downgrade if more than one generation exists.
- `mergeForumTopicResolvingSolution` composes the same owner transaction for two
  valid competing accepted solutions. The manager selects one exact accepted
  reply ID; the winning marker metadata is preserved, the losing author receives
  one exact solution-count decrement, and an append-only
  `forum_topic_merge_solution_resolutions` row records the decision through the
  immutable merge receipt.
- Both merge commands support same-category and checked cross-category ownership.
  A cross-category merge keeps both topic identities in their original categories,
  archives the source as a canonical tombstone, releases its category's one
  active-topic contribution, and transfers the exact published-reply aggregate
  with checked arithmetic. The source topic and reply counts change together
  so the counter guard cannot consume the pre-transfer snapshot between
  updates. An emptied source category is valid.
- Same-category and cross-category merges run all five topic-scoped follow-up
  reconciliations (subscriptions, read states, votes, tags, audience membership)
  inside the same transaction through each domain owner's idempotent core.
  Relations follow the retained target atomically with the merge receipt, keyed
  by deterministic operation ids derived from the merge operation. Search receives
  one invalidation per affected topic/category after all follow-ups. Standalone
  tag/audience recovery publishes its own invalidations on new receipts only.
  Standalone recovery acquires the existing tenant merge lock before any
  domain-specific reconciliation lock or topic row. Audience recovery also
  acquires the category-tree lock before changing policy; this preserves the
  same lock order as live merges and avoids recovery/merge deadlocks.
- `m20260803_000019_allow_cross_category_topic_merge_redirect_edges` permits the
  archived source tombstone to differ from the receipt target category while
  retaining all target-category, active-target and unique-source-edge guards.
- FORUM-21N composes the two manager merge mutations in the module-owned Leptos
  route `/modules/forum/merge` and Next-admin route `/dashboard/forum/merge`.
  Both keep one UUID operation identity across an exact retry, derive any selected
  accepted-solution reply from current candidate state, and display the immutable
  owner receipt.
- FORUM-21O selects direct authenticated native server functions for the Leptos
  merge route in SSR/hydrate builds while retaining the existing GraphQL adapter
  for CSR/headless builds. Native DTOs carry no access token or owner identity,
  and a failed selected transport never falls back to the other path.
- Resolved and ordinary merges retain the exact `forum.topic.merged` schema-1
  event contract so subscription, read-state, tag, vote and audience
  reconciliation owners remain unchanged.
- Negative solution-count transitions fail closed unless one existing positive
  contribution can be decremented atomically; they no longer silently saturate
  inconsistent state at zero.
- Shares SEO target ownership with `rustok-seo`: the shared SEO runtime now resolves
  `forum_category` and `forum_topic`, while owner-side SEO authoring stays embedded
  in `rustok-forum-admin`; public SEO for channel-restricted topics is resolved only
  when the host passes the matching request channel slug into the shared SEO contract.
- Uses the host-selected `ActiveChannelSelectionPort` from `rustok-channel-ports` for public channel admission in HTTP, GraphQL and native storefront. Forum-owned topic/reply/SEO visibility still uses the host-provided request channel slug.
- Depends on `rustok-core` for module contracts, permissions, and `SecurityContext`.
- Declares the runtime module dependency set `content`, `events`, `media`, `taxonomy` in
  `rustok-module.toml`, `modules.toml`, and `RusToKModule::dependencies()`; the
  xtask manifest-parity validator keeps the three artifacts aligned (`tenant` is
  intentionally not a module dependency: the tenant module is a required core
  module and Forum reaches tenant data only through `rustok-api` host seams).
- Depends on `rustok-api` for shared auth/tenant/request GraphQL+HTTP adapter contracts.
- Used by `apps/server` through thin GraphQL/REST shims and route composition.
- `apps/admin` consumes `rustok-forum-admin` through manifest-driven `build.rs` code generation, with a NodeBB-inspired moderation workspace mounted under `/modules/forum`.
- `apps/storefront` consumes `rustok-forum-storefront` through manifest-driven `build.rs` code generation, with a public NodeBB-inspired discussion feed mounted under `/modules/forum`.
- Declares permissions via `rustok-core::Permission`.
- Transport adapters validate forum permissions against `AuthContext.permissions`, then pass
  a permission-aware `SecurityContext` into forum services.
- Forum services re-validate category/topic/reply/moderation permissions locally, so
  transport bugs cannot bypass forum mutation or moderation policy.
- Topic solution marking lives in forum-owned services and transport adapters; only
  approved replies can become solutions, and the read-path exposes `solution_reply_id`
  on topics plus `is_solution` on replies. Repeating an admitted mark for the
  current reply preserves its original marker and timestamp; clearing an absent
  solution is a no-op. Neither replay emits journal entries or Search invalidation.
  Switching the accepted answer between replies by the same author leaves their
  statistics untouched; a different author receives the actual count transfer.
  Next.js and Leptos show the solution action on approved replies to the
  authorized topic author, based on the viewer-specific `canManageSolution`
  storefront read. Storefront removal compares the expected reply inside the
  owner transaction; an older view cannot remove a replacement answer.
- Topic and reply voting lives in forum-owned services and transport adapters; the
  read-path exposes `vote_score` plus viewer-specific `current_user_vote`, while
  GraphQL/REST can set or clear votes without expanding the module permission surface.
  An identical admitted vote is an atomic no-op: it preserves the vote row's
  timestamps and does not issue a Search projection invalidation. Inserts,
  changed votes, and effective clears retain transactional invalidation.
  PostgreSQL topic vote clears take the existing advisory vote scope without
  probing the topic, serializing with merge/recovery reconciliation. Reply vote
  clears take the category-tree scope before deleting so a concurrent move,
  split or merge cannot change the invalidation's parent target.
  Both summary fields come from one grouped SQL statement: a concurrent vote
  cannot split the score and the viewer's own vote across database snapshots.
- Category and topic subscriptions live in forum-owned services and transport
  adapters; the read-path exposes viewer-specific `is_subscribed`, and GraphQL/REST
  can subscribe or unsubscribe without introducing a new permission family.
  PostgreSQL subscription policy saves take the category-tree writer scope before
  reading the implicit or persisted revision, including the first save at
  revision zero. Competing first saves with the same expected revision report a
  typed revision conflict; automatic subscription writers share this scope.
- Per-user forum stats live in forum-owned services and transport adapters; the
  module tracks `topic_count`, `reply_count`, and `solution_count` through topic/reply
  lifecycle and accepted-solution transitions, and exposes a dedicated read-path for
  user-level stats. Topic archive/reopen now recomputes all affected author
  topic/reply/solution counts in the write transaction and adjusts category
  reply counts alongside topic counts. Solution mark/clear also reject an
  archived state after acquiring the topic row lock, rather than trusting only
  a pre-transaction read. Historical drift predating this change still requires
  operator reconciliation (FORUM-33).
- Topic tag write-paths resolve existing global taxonomy tags before creating
  new forum-local terms, while forum responses still expose the same `Vec<String>`
  tag contract.
- Topic metadata participates in the same multilingual attached-value contract as
  other live Flex donors: shared keys stay in `forum_topics.metadata`, locale-aware
  keys persist in `flex_attached_localized_values`, and read surfaces resolve them
  against the effective locale/fallback chain instead of treating topic custom fields
  as a schema-only concern.

## Settings status

The manifest setting `use_reactions` is the canonical Forum engagement intent.
Forum resolves that intent through the tenant-module runtime API rather than importing
the tenant persistence entity directly. With no override, Forum uses internal voting.
When `use_reactions` is true, the Reactions module must be enabled: missing/disabled
Reactions yields `FORUM_REACTIONS_CAPABILITY_UNAVAILABLE`, never a silent switch to
internal votes. Optional Reactions absence does not block locally decidable unrelated
operations. An incomplete configured settings-reader pair is a separate dependency
failure, not evidence that no engagement override exists. Both topic and reply
cursor read models preserve the configured engagement settings. Vote summaries
suppress internal votes only for Reactions mode or its specific missing capability;
other settings capability failures remain typed errors. The topic cursor read
model also retains the selected Taxonomy provider for inherited base visibility.
The position-based reply cursor projection now requires parent-topic read authority
and the exact current topic audience before selecting rows. It uses the configured
Taxonomy and settings providers, filters non-public replies by author/moderation
before lookahead, and rechecks parent admission and bounded reply identities before
returning content or a cursor. Anonymous requests use the public storefront gate
without a channel; denied pages are empty, and missing external audience facts
never grant contextless owner access. Reply previews use the canonical RichText
plain-text projection rather than raw stored JSON.
The contextless topic cursor and unread cursor use the canonical topic moderation
condition, exact parent/category/topic audience admission and admitted lookahead
before deriving a continuation. They retain the existing default open/own-pending
non-moderator selection while explicit statuses are exact. Anonymous requests
require the tenant public settings capability and no-channel storefront visibility.
The bounded admitted sequence (including lookahead) is revalidated after hydration;
contextless reads cannot grant access using absent trust or membership facts.
The category cursor applies inherited base and richer audience constraints before
its page/lookahead and rechecks admission and localized projections after hydration.
The public exact-ID unread summary requires current topic admission for every unique
ID, including deleted/missing denial; request-bound list owners use a sibling-only
projection for their preselected IDs. The legacy storefront unread composition
also selects through the complete audience list with local facts only.
Request-bound topic lists bind hydrated list identities to exact persisted
admissions and revalidate the selected page and visible lookahead after external
facts resolve. Owner unread projections retain those request-local admissions
through summary/materialization and recheck the selected unread lookahead;
changed admission rejects the page with a generic retryable validation error,
without another external facts request or a stale continuation.
Storefront unread composition retains the same sibling-only admissions through
aggregate hydration, including its legacy contextless route. Sparse unread scans
retain the selected admissions across candidate batches and recheck both the
returned sequence and the unread lookahead, rejecting duplicate selected IDs.
Topic move, merge and reply-range move share category-before-topic counter
scope acquisition before owner row locks. Moving a selected accepted solution
removes its exact source relation before reply ownership changes, then restores
the same reply, marking actor and timestamp on the target in one transaction.
This avoids PostgreSQL's composite foreign-key cascade followed by a duplicate
solution insert; SQLite follows the same explicit transfer path.
Competing-solution merge reconciles the losing author's statistic only after
the retained solution relation exists in its final location, but before source
archival. This keeps the canonical counter guard correct when both accepted
replies share an author, and preserves exactly-once receipt replay.
Both merge and reply-range move append above the persisted destination
`next_reply_position` watermark, not merely the highest occupied reply position.
Previously vacated positions must not be reused because read-state high-water
marks and cursors refer to allocated positions. Both paths reject an inconsistent
watermark or an allocation that cannot reserve its successor before mutating replies.
New merges check redirect capacity under the tenant merge lock before
mutating owner rows: adding an edge must not extend any incoming source chain
past the canonical reader's shared hop limit. A deep destination alone is not a
reason to reject independent fan-in, and existing receipt replay is unchanged.
Both SQL dialects fence reverse traversal at the reader's limit.
Regressions are authored, not executed.

See the canonical settings contract in
[`docs/architecture/settings.md`](../../../docs/architecture/settings.md).

## Entry points

- `ForumModule`
- `TopicService`
- `ReplyService`
- `CategoryService`
- `services::ForumCategoryRouteService`
- `ForumTopicRouteService`
- `ModerationService`
- `SubscriptionService`
- `UserStatsService`
- `VoteService`
- `ForumTopicMergeService::merge_topic`
- `ForumTopicMergeService::merge_topic_resolving_solution`
- `graphql::ForumQuery`
- `graphql::ForumMutation`
- `graphql::GqlForumStorefrontCategoryRouteResolution`
- `graphql::MergeForumTopicGraphqlInput`
- `graphql::ResolveForumTopicMergeSolutionGraphqlInput`
- `graphql::GqlForumTopicMerge`
- `graphql::GqlForumTopicMergeSolutionResolution`
- `controllers::axum_router`
- `admin::ForumAdmin` (publishable Leptos package)
- `storefront::ForumView` (publishable Leptos package)

## Publication aggregates and edit guards

- Historical import finalization matches ordinary archival: an archived topic
  retains its own approved-reply count but releases its full category contribution
  and reconciles all affected member statistics, including distinct reply authors.
  Closed and Pending remain counted in stored owner aggregates; storefront counts
  apply viewer-visible selection separately. Both import entrypoints share the
  finalizer. The SQLite regression is authored, not executed.

- Explicit moderation, trusted moderation hide/reject, edit re-pending and reply removal
  share `services/reply_publication.rs`.
  The new status is persisted before derived topic/category/member counts are touched.
  Removal of an accepted reply updates reply and solution statistics in one guarded
  write, because the database guards recalculate all member counters together.
  Reply removal from an already archived topic changes the topic's own count but
  never releases category/member counters a second time.
  Re-pending invalidates both category and topic projections in the transaction.
  Trusted effects and exact UGC translation writes acquire category → topic → solution
  → subject/revision scopes for replies,
  then recheck the discovered reply parent and reviewed revision. SQLite reserves
  the writer before parent discovery; PostgreSQL retains Serializable isolation.
  Hide/reject and public/solution removal also invalidate the topic projection.
  Existing decision receipts preserve exact replay and same-target hide/reject no-ops.
  A shared 12-scenario-per-backend matrix covers accepted/ordinary replies under
  open/archived parents, receipts, projections and injected-outbox rollback; it is
  authored but unexecuted without Cargo. Eleven supplemental Node guard fixtures pass.
  See [moderation effects verification](./docs/forum-moderation-effect-postgres-contract.md).
- Direct topic/reply deletion rechecks ownership and `allow_user_content_deletion`
  with the transactional settings reader after acquiring the source write fence.
  A successful preflight cannot bypass a stricter transactional policy or reader
  error. An incomplete configured reader pair raises the shared capability error;
  only explicit no-reader services retain default-false author deletion policy.
  Snapshot reasons are derived from admitted authority. Staff/system policy exemptions
  remain unchanged. Internal moderation uses the same locked reply-removal core,
  but retains its caller-owned authorization rather than acquiring author policy.
  No schema/API payload changes. Eight source-guard fixtures pass; the shared
  SQLite/PostgreSQL policy matrix is authored but unexecuted without Cargo.
  See [delete admission decision](../../../DECISIONS/2026-11-26-forum-delete-policy-admission.md).
- Reply restoration rejects an archived parent with `FORUM_TOPIC_ARCHIVED` before
  replaying its delete snapshot. This applies equally to ordinary and accepted
  replies; explicitly reopen the topic before retrying. Failure leaves the
  tombstone, snapshot, revisions, counts and outbox unchanged. The existing active
  solution-target guard stays enabled. The shared SQLite/PostgreSQL regression
  covers rejection, reopen/retry with the original solution metadata, and a repeated
  restore without double-counting; Rust execution remains pending.
  See [parent admission decision](../../../DECISIONS/2026-11-26-forum-reply-restore-parent-admission.md).
- Whole-topic restoration is a different lifecycle inverse: a thread archived before
  deletion restores its original archived status, replies and accepted solution.
  Migration 47 allows only an INSERT of that exact historical solution target,
  bound to the tenant/topic and approved child delete snapshots still present in
  the restore transaction. Ordinary archived solution INSERTs and target UPDATEs
  remain forbidden. Snapshot consumption closes replay admission before commit.
  Archived restoration contributes no category/member counts or new publication
  events; explicit reopen restores public contributions once. Independently deleted
  replies remain deleted. Down restores the strict prior target validator without
  rewriting already restored relations.
  See [topic replay decision](../../../DECISIONS/2026-11-26-forum-topic-restore-solution-replay.md).
- Restore validates the snapshot's author and parent identity against the locked
  tombstone before replay, and checks solution ownership/status consistency.
  Merge and reply-range relocation reject selected deleted replies with
  `FORUM_REPLY_DELETED` before mutation; they never rewrite immutable tombstones
  or silently omit them. A whole merge containing deleted replies is unavailable
  until an explicit, separately designed tombstone relocation contract exists.
- Author `Update:Own` also requires the current topic audience under the same category-tree
  and topic locks as the edit, including the parent of a reply. Empty reply updates cannot return
  a revoked author's body; they use the selected-read admission and recheck. The existing
  request context supplies external facts; contextless callers can satisfy only local selectors.
  Operator `Update:All` remains a separate capability.
- Content edits recheck the configured author edit window after waiting for the write
  lock. Topic edits claim the source first, reload it, and only then check current
  ownership/lifecycle and transactional policy/time; rejection rolls back the claim.
  Slug changes use the same window and reject archived topics under the lock;
  GraphQL obtains the configured owner from `ForumGraphqlRuntimeData`. Standalone quote
  changes recheck source ownership, the window, deletion and parent lifecycle in the
  transaction, locking the parent and reply before checking policy/time rather than
  relying on the later relation-persistence source lock. Archived topics are immutable; locked topics reject reply quote edits
  just as they reject reply body edits. Moderator edit-window exemptions are unchanged.
  REST and GraphQL both pass static and transactional settings to that owner; the
  transactional read can close a window admitted by preflight or reject a failed
  settings capability without appending a relation revision. A host-supplied static
  reader without its transactional counterpart now returns
  `FORUM_TRANSACTIONAL_SETTINGS_UNAVAILABLE` on transactional policy reads, never
  unlimited/default policy. Read-only consumers remain supported; explicit no-reader
  default-only services and paired readers with no saved row retain their defaults.
  A transaction-only provider refuses ordinary and transactional policy reads with
  `FORUM_STATIC_SETTINGS_UNAVAILABLE`. REST/GraphQL/native composition preserves both
  optional readers through `ForumSettingsProviders::from_optional_readers`; neither
  incomplete pair can silently become default-only composition. GraphQL topic-order
  and topic/reply page-size defaults retain typed errors, including aliased fields:
  exact capability codes and retry hints are not reconstructed from display text.
  `graphql_settings_error_contract` covers eight settings branches plus aliased
  selected category/topic/route storage failures and member-card validation. Those
  Rust regressions are authored but unexecuted without Cargo. Selected reads,
  route disclosure and member-card composition also preserve typed Forum errors;
  category-route resolution/context/visibility no longer reclassify them as generic
  internal errors. Aliased route-validation and malformed-identity `null` cases
  are also authored, not executed. Existing privacy-safe `null` responses remain
  unchanged. The bounded source guard is
  `npm run verify:forum:graphql-error-provenance` (not runtime proof).
  GraphQL category pagination validates only the selected operation, walks root
  fragments iteratively, and rejects empty or non-page-aligned normalized windows
  with `BAD_USER_INPUT`. Both category resolvers enforce the same guard directly;
  cursor-backed topic/reply lists are unaffected. REST mention/quote targets that
  cannot be admitted return a privacy-safe HTTP 400 with their stable Forum
  error code, not an internal error. Regression tests are authored, not executed.
  **Taxonomy consumer wiring:** configured ports now reach category-route and
  category audience metadata/inherited-policy reads through GraphQL, REST, native,
  Search and SEO composition. SEO forwards a generic host capability snapshot;
  it does not depend on Forum to construct providers. The bounded check is
  `npm run verify:forum:taxonomy-wiring`; `taxonomy_read_wiring` contains authored,
  unexecuted fake-provider regressions. Whole-tenant provider hierarchies are
  validated against local membership before visibility filtering; invalid maps,
  cycles/depth violations and duplicate/foreign tree snapshots fail rather than
  weakening inheritance or panicking. Storefront selection keeps list-only
  admission through metadata loading, while ordinary selected reads still require
  read permission; no caller permissions are synthesized.
  Category subscription reads, set/update and clear use the selected Taxonomy
  hierarchy, including inherited audience restrictions. Writes evaluate that
  policy in the writer transaction; a clear with no row is an authorized no-op
  and never creates an explicit subscription. The external host facts fence
  remains outside this transaction. Consumer regressions are authored, unrun.
  **Host adapter source implemented:** `crates/modules/rustok-distribution/src/forum_taxonomy_port.rs`
  delegates to Taxonomy owner APIs and is registered before capability snapshots
  only when both modules are selected in the distribution registry. All reads
  keep the caller connection/transaction; missing connections fail explicitly.
  Noop remains the degraded standalone profile. Real-owner Rust tests are authored,
  not executed, so category-route runtime readiness is still unverified. See
  `docs/implementation-plan.md`.
  This shared admission applies to every transactional settings consumer, not just
  edits. Topic and reply creation revalidate caller content lengths and enforce
  cooldowns using the transactional settings snapshot after acquiring the write
  fence; reply content edits also revalidate the supplied body in the transaction.
  Preflight settings cannot authorize a write rejected by current transactional
  policy. See [transactional settings capability](../../../DECISIONS/2026-11-26-forum-transactional-settings-capability.md).
  Guard fixtures cover
  loss of either transport's settings injection; the Rust policy-change regression
  remains unexecuted without Cargo.
- Migration `m20261126_000046_reconcile_reply_publication_counters` brings the SQLite
  category guard into parity with PostgreSQL (archived parents contribute no category
  counts) and rebuilds existing topic/category/member counters and `last_reply_at`
  through their canonical guards. It installs the category guard even when the
  preceding Taxonomy table rebuild removed it. It skips immutable soft-deleted topic rows;
  even a no-op aggregate update there would abort the migration. Live archived
  topics still have their own reply projection repaired. Before aggregate repair,
  it removes accepted-solution relations targeting nonpublic/deleted replies while
  preserving approved solutions under live archived topics. It preserves content,
  statuses, ownership and historical revisions. Run migrations with writers quiesced,
  then rebuild Forum search projections before serving ranking-sensitive reads.
  Rollback restores the preceding SQLite guard but never recreates previously corrupted
  counters or invalid solutions. Extracted repair SQL/guard cases pass 4/4 on SQLite
  and 4/4 on PostgreSQL 17.6; full Rust migration-chain execution remains required.

Administrative Flex attached-value update/clear uses explicit Forum-owned embedded transaction commands through the topic facade. The host admits Flex and Forum against current module policy; Forum uses its existing non-deleted topic mutation fence, reads the field schema and persists shared/localized values in the same transaction. This is not a remote FBA write contract.

## Known Limitations / Pending Implementation

- Next Admin topic locale switching is source-wired with separate candidate and active locales, a clean-draft gate and fallback scrubbing. Unchanged tags are omitted from update commands. Both topic editors now submit the localized source revision captured at load; the owner rejects stale title/body and quote updates before persistence. Both topic editors expose saved reference metadata and allow selecting individual removals in the draft; the owner subtracts only attached references under the asserted source revision and persists the new relation snapshot atomically. Historical rows are not deleted. Both admin topic editors now open exact historical quote previews on demand via the existing owner resolver, with identity verification and no current-body fallback. GraphQL historical reads accept and return positive decimal revision and snapshot IDs as strings; existing storefront readers are migrated. Reply-editor revision fencing/removal, new quote composition, full quote-write and REST identifier parity, live access revocation of open previews, category/reply locale parity, Next Admin quote-control localization and mounted verification remain pending.

The items below are verified gaps. They are not hidden behind compatibility
wrappers. Each one has an owner decision or a follow-up task in
[`docs/implementation-plan.md`](./docs/implementation-plan.md).

- **Inherited policy propagation is partially repaired, not production-certified.**
  Base/richer topic and reply reads now receive the selected `ForumTaxonomyPort`,
  including GraphQL/REST/native, SEO/Search/discovery, Reactions/Notifications,
  widget preview and unread/read-state composites. Vote/subscription transaction
  gates and report audience preflights also forward it; topic-policy reads/writes
  preserve the caller transaction. Create-policy owners/admission and split/fork/
  reply-range comparisons now receive the selected provider too, including native
  storefront/admin creation. Rust regressions are authored, not executed.
  Richer/moderation category policy management and public moderation admission
  now also retain the selected hierarchy and writer transaction; GraphQL/HTTP
  moderation factories forward the provider. Six additional Rust regressions,
  including a mounted HTTP request, are authored but unexecuted. Move/merge now
  retain selected policy reads, and delete snapshots retain selected base/richer
  audience in the writer transaction. Common create/placement/restore lifecycle
  checks also use the selected parent projection; six more private Rust regressions
  cover these paths, authored but unexecuted. Structural commands serialize the
  hierarchy before topic/counter rows without moving exact replay behind policy
  validation. Production inheritance acceptance stays blocked until the Rust,
  PostgreSQL/concurrency and affected-transport checks in `docs/implementation-plan.md`
  execute. Source-wiring checks alone cannot close this security boundary.
- The deep re-review corrected 24 audience ORM relation mappings to tenant-scoped
  composite FKs and made transactional create `require_in_tx` reject denied
  authorizations itself. Six schema and two direct transaction regressions are
  authored but not run. Passing declaration guards/SQLite FK projections do not
  prove SeaORM-generated schema or domain runtime behavior; Cargo is still absent.
- The server's in-process `ForumTaxonomyPort` adapter/registration is source-ready,
  not runtime-certified. Fake-provider tests and source guards do not establish real
  Taxonomy storage integration. Real-owner adapter regressions, including alias/tag
  rollback and joint-distribution registration, remain uncompiled/unexecuted because
  Cargo is absent. PostgreSQL/full mounted transport checks remain release gates.
- The category-policy write fence is still an exclusive tenant-wide PostgreSQL lock.
  Narrowing it requires contention measurements and a proven lock-order/posting-rate
  replacement, not removal of the fence. SQLite uses its database write serialization.
  Standalone topic-placement policy saves now take the same tree scope before
  category-row and database policy locks as composite category updates, and use
  the same policy upsert. Exact visibility-override replays preserve the stored
  row (including the independent placement flag and timestamp) and do not
  publish Search invalidations or allocate projection revisions. The shared
  SQLite/PostgreSQL policy regressions and PostgreSQL lock regression are
  authored but not executed.
- Sparse audience/search feeds can scan many bounded candidate batches. There is no
  constant request-cost guarantee or cross-request snapshot. Production PostgreSQL
  EXPLAIN/contention and mounted Leptos evidence remain release checks; truncating the
  scan without an explicit continuation contract would silently lose valid results.
- Topic reads (GraphQL `forumTopic`, `forumTopics`, REST topic list and detail,
  the REST redirect, and the public SEO provider) apply the topic-level and
  category audience contract. See
  [`DECISIONS/2026-10-09-forum-topic-owner-audience-read.md`](../../../DECISIONS/2026-10-09-forum-topic-owner-audience-read.md).
- Vote and subscription writes evaluate the owner audience of the parent topic
  inside their write transaction under the Forum category-policy lock, and
  reject self-voting unless `allow_self_voting` is enabled. Reply votes also
  lock the parent topic and reject archived threads, matching topic votes. See
  [`DECISIONS/2026-10-09-forum-vote-subscription-write-audience.md`](../../../DECISIONS/2026-10-09-forum-vote-subscription-write-audience.md).
  Remaining gaps: route-channel scope is not part of the write gate, and
  externally provided trust/channel/group facts have no shared transaction
  or version fence. Domain topic clears are intentionally not gated, but category
  clears require category-owner visibility to avoid existence oracles. The
  canonical GraphQL `clearForumTopicSubscription` now acknowledges only `true`,
  while REST `DELETE /api/forum/topics/{topic_id}/subscription` returns
  `204 No Content` (both changed from full topic responses). They remove only
  the caller's own row, including when the topic is hidden or absent, without
  revealing content or a post-write 404. A topic clear resets an existing row
  to Normal; it decides absence under the category-tree and topic subscription
  writer scopes, so a concurrent auto-subscribe is not missed and a merged-away
  source row is not recreated. SQLite takes its writer lock without inserting
  a scope row for a missing topic. Migration 50 admits only the exact
  same-row Normal reset on an archived subscription; inserts, identity
  changes and other archived preference mutations remain forbidden.
  Explicit Normal survives topic restore and later automatic subscription.
  GraphQL category set/clear and topic
  set, and REST category set/clear, pre-read their owner-authorized response
  before writing and overlay the resulting `isSubscribed` / `is_subscribed` flag.
- Widget previews (`forum.topic_list`, `forum.topic_detail`, `forum.reply_stream`)
  apply the owner audience contract for the caller. See
  [`DECISIONS/2026-10-09-forum-widget-preview-owner-audience.md`](../../../DECISIONS/2026-10-09-forum-widget-preview-owner-audience.md).
  The topic-list preview scans at most 1000 candidate topics. Larger candidate sets
  fail until `category_id` narrows them. Previews do not take a route channel.
- Public SEO topic metadata and sitemap enumeration pass the static settings
  reader through both the audience wrapper and its topic mapper. Public SEO bulk
  pages use audience-visible keysets: topic cursors come from the owner list;
  category cursors come from the last visible category, never a hidden raw row.
  Selective policies can require scanning more raw candidates than the page size.
  The `Authoring` SEO scope keeps the system context and does not apply the
  audience contract.
- Topic/reply vote set/clear and topic solution mark/clear return only
  command acknowledgements: REST `204 No Content`, GraphQL `Boolean!`.
  Reply vote clearing is now a blind actor-scoped deletion without probing the
  reply row; an absent or restricted reply is indistinguishable at this
  boundary. There is no post-commit object read that could turn success into
  a 404 or disclose restricted content. Clients needing updated details must
  call a separately authorized owner read. See the write acknowledgement ADR.
- `ForumOwnerExportReader` is an operator-scope library reader. It is not
  audience-filtered and has no CLI or API transport.
- Among the `ForumModuleSettings` values, `use_reactions`, `allow_downvotes`, and
  `allow_self_voting` are enforced on internal vote writes. See
  [`DECISIONS/2026-10-09-forum-vote-policy-settings.md`](../../../DECISIONS/2026-10-09-forum-vote-policy-settings.md).
- `allow_anonymous_reading=false` now denies anonymous category/topic/reply discovery and
  routes, including SEO, Search projection and query-time eligibility of previously indexed
  category/topic/reply documents. The read-only static-module-settings port is required on
  public reads; an absent reader fails closed, whereas a missing settings *row* uses the
  backward-compatible default `true`. Authenticated reads still require their own RBAC,
  channel and audience decisions; native and Search storefronts never downgrade a
  signed-in caller with missing permissions to a guest. The control remains hidden
  in the admin form; saved `false` values are preserved. See
  [`DECISIONS/2026-10-15-forum-anonymous-discovery-and-category-counts.md`](../../../DECISIONS/2026-10-15-forum-anonymous-discovery-and-category-counts.md).
- Category `topic_count` and `reply_count` are public **global category aggregates**;
  they can include discussions outside the viewer's audience and must never be used as
  a viewer-visible list total or pagination cursor. The Next.js category UI labels
  this distinction; per-viewer listing still comes from the exact audience owner.
- `default_topic_sort` now selects `latest_reply` (default) or `top`
  for REST, GraphQL owner, storefront and unread topic lists when `order`
  is omitted. Explicit `order` wins; unsupported saved values (including
  former manifest choices `created_at`, `votes`, and `views`) fail with a
  typed configuration error. The manifest now exposes only executable modes. `allow_user_topic_closing` was
  removed (it was declared but never read; authors cannot close or lock their own topics) by
  `DECISIONS/2026-11-02-forum-remove-unwired-closing-and-digest-settings.md`, following the unread-settings
  removal in `DECISIONS/2026-10-09-forum-remove-unwired-module-settings.md`.
- `topics_per_page` and `replies_per_page` are the default page size for REST and GraphQL list requests that omit
  `per_page`. An explicit `per_page` is bounded to 1..=100 and wins over the setting. The module storefront transports
  and the Next.js forum package omit the argument, so a configured value reaches those surfaces too; the Next.js
  widget-preview helpers keep their documented `ForumWidgetLimit` because they render static pages. See
  [`DECISIONS/2026-10-09-forum-list-page-size-from-settings.md`](../../../DECISIONS/2026-10-09-forum-list-page-size-from-settings.md).
- `rustok-forum-storefront` pages both lists with the owner cursor. `ForumTopicPage` and
  `ForumReplyPage` carry `next_cursor` with `has_more` and `append_page`, so a fetched page extends
  the list the reader is looking at instead of replacing it, and ids already rendered are skipped
  because a keyset cursor can re-read a row a concurrent write moved into the next page. The next
  page continues on the variant the first page came from: unread-aware and audience-only topic
  cursors are produced by different owner services, so a principal that no longer holds
  `forum_topics:list` gets an error on the following page instead of a silently reordered feed.
  Both fetches omit `per_page`/`limit` so the owner applies the module settings, and both exist on
  both transports — the GraphQL list queries and the `forum/storefront-topic-page` /
  `forum/storefront-reply-page` `#[server]` endpoints - with no cross-transport fallback. The feed
  header count stays the selected category's **global** authored topic count (which may include
  topics this viewer cannot access) and the paging footer reports how many entries are actually loaded; the thread timeline measures the loaded window against the
  topic's `reply_count`, never a position inside posts that were not fetched. A failed page is
  named in the list that failed. Guarded by
  `scripts/verify/verify-forum-storefront-cursor-paging.mjs`.
  Reply-list cursors are bounded to 512 raw bytes (including surrounding whitespace)
  before Base64 decoding. The widget catalog and validation use the same owner bound;
  valid existing cursor tokens retain their encoding.
- Topic title and post body length limits are enforced on topic create, topic update (title or body
  supplied), topic translation upsert, reply create, and reply update (content supplied). Imports and exact
  translation apply are not limited. The check counts characters of the trimmed title and of the plain text of
  the body; `0` as a maximum means unlimited. The admin form edits only the title limits; body limits are
  set through the settings JSON. See
  [`DECISIONS/2026-10-09-forum-content-length-enforcement.md`](../../../DECISIONS/2026-10-09-forum-content-length-enforcement.md).
- `max_edit_window_minutes` is enforced on author topic and reply updates, including standalone
  quote replacements through REST and GraphQL. Both transports inject the tenant settings providers
  into `ForumQuoteCommandService`; a settings read failure propagates before relation persistence.
  After the window closes, an author update returns `FORUM_VALIDATION_FAILED` (HTTP 400).
  Moderators and administrators are not limited. See
  [`DECISIONS/2026-10-09-forum-wire-author-edit-window-and-locked-list-settings.md`](../../../DECISIONS/2026-10-09-forum-wire-author-edit-window-and-locked-list-settings.md).
- Author self-service: the built-in Customer role edits its own topics and replies (`forum_topics:update` and
  `forum_replies:update`, scope `Own`). A role without the update or delete permission gets no author access, and any
  other user is refused. Authors delete their own topics and replies only when `allow_user_content_deletion` is `true`
  (default `false`). Moderators and administrators delete through their own permissions and are not affected. The
  checks are in the owner services, after the ownership check. See
  [`DECISIONS/2026-10-09-forum-author-self-service-and-deletion.md`](../../../DECISIONS/2026-10-09-forum-author-self-service-and-deletion.md).
- `pre_moderation_enabled = true` holds every new topic and reply as `Pending` until a moderator approves it. The
  per-category `moderated` flag still holds replies only, as before. A topic in `Pending` accepts no replies
  (`FORUM_TOPIC_AWAITING_MODERATION`). A pending topic or reply is visible only to its author and to viewers with the
  moderation scope `All`, on every owner read and list. Authorized owner replies retain their localized body;
  other readers receive not-found or an omitted row, never a successful empty-body placeholder. A selected
  audience read rejects a hydrated reply whose parent, author or status changed after admission.
  All seven exact reply read/list paths also bind parent-topic admission and recheck local
  audience inputs after hydration; revoked owner reads return not-found, storefront reads
  return absent or empty pages without a cursor. External facts are not fetched again.
  Selected topic reads likewise bind the hydrated canonical resolution, category, author and status
  to the admitted identity, and reject changed local audience inputs, deleted rows or lost
  floor/channel admission before returning content. The local recheck does not fetch external
  trust/membership facts a second time and is not a distributed authorization snapshot.
  Storefront reads and storefront search return only `Open` topics
  and `Approved` replies, so held content is excluded there. Moderators approve a pending topic with the reopen
  transition (`Pending` to `Open`, requires `ForumTopics:Moderate`) and reject it with the archive transition
  (`Pending` to `Archived`). A pending topic cannot be promoted to a Blog post. The creation
  event is emitted on first publication (direct `Open` create, `Pending` to `Open`,
  or first-ever reopen of a rejected pending topic). A second archive/reopen
  never duplicates that event; the append-only Forum status journal is the
  publication-history source. Content edits that actually return an Open topic or Approved reply to Pending
  also publish the existing status-changed root event atomically with the edit and its derived effects.
  The editor is the envelope actor, not a moderator; the payload moderator ID is absent.
  No-op saves and edits to already-pending content emit no additional status-change event.
  A reply awaiting approval under a topic that has re-entered Pending cannot be approved
  until the topic is reopened. Hide/reject are still available; a denied approval writes
  no status, publication proof, counters, subscription or first-publication event.
  Dedicated approve/reject transports remain unimplemented. See
  [`DECISIONS/2026-10-09-forum-topic-pre-moderation.md`](../../../DECISIONS/2026-10-09-forum-topic-pre-moderation.md) and
  [`DECISIONS/2026-10-09-forum-reply-pre-moderation-setting.md`](../../../DECISIONS/2026-10-09-forum-reply-pre-moderation-setting.md).
- `show_locked_topics_in_lists = false` hides locked topics from the storefront topic list. The widget preview
  (`forum.topic_list`) uses the same storefront audience gate (open topic, route channel, inherited
  category floor, richer layers) and honours this flag. Owner and moderator lists are not filtered.
- Topic and reply creates enforce the per-author cooldowns `rate_limit_new_topic_seconds` and
  `rate_limit_new_reply_seconds` (`0` disables each). A create inside the cooldown returns `FORUM_RATE_LIMITED`
  (HTTP 429). Only user actors are limited. System and service actors, including the starter import and
  the starter driver, are exempt. The cooldown does not count window limits; see
  [`DECISIONS/2026-10-09-forum-posting-rate-limits.md`](../../../DECISIONS/2026-10-09-forum-posting-rate-limits.md).
  The posting policy evaluator also enforces opt-in `posting_policy_topic_create_limit` and
  `posting_policy_reply_create_limit` settings (`{ maximum_count, window_seconds }`, absent by default).
  REST and GraphQL pass the host facts composer to the shared create owners. Facts are prepared before
  the transaction; inside it, current rules must match that snapshot before the pure decision runs.
  A settings change during preparation rejects the write rather than using stale rules. Configured
  rules fail closed without required context or facts. The create owner refreshes its own persisted
  window in the write transaction after the category-tree lock and before insertion. A stale
  successful preflight count cannot authorize another create. This is not a distributed reservation.
  No admin fields are added, and edit/bump policy remains open. See
  [Create-window admission](../../../DECISIONS/2026-12-04-forum-create-window-admission.md).
  Rust compilation and configured-window runtime verification remain pending.
- User reports on topics and replies are filed with the Moderation owner through the `reportForumTopic` and
  `reportForumReply` GraphQL mutations, which return the report id. Forum checks the reporter's read audience, rejects
  self-reports, and pins the current subject revision. Soft-deleted topics and their replies are
  not reportable; archived/pending parent topics follow owner-read visibility. The Forum checks and
  revision read share the category-tree transaction, released before calling Moderation.
  The host adapter forwards the report through
  `ForumModerationReportPort`. Without that adapter the mutations fail closed. The Leptos storefront
  files the same mutations from topic and reply report actions. Not yet implemented: automatic flags
  (a `rustok-moderation` policy, not a forum setting), free-text descriptions, report rate limits, and REST transport.
  See [`DECISIONS/2026-10-09-forum-user-reports-via-moderation.md`](../../../DECISIONS/2026-10-09-forum-user-reports-via-moderation.md).
- Forum notification target admission requires current resource Read in addition to
  the category/topic audience. Reply notifications require both parent topic and
  reply Read; the shared provider gate covers fanout, mention delivery and inbox
  target authorization. A retained role or unrelated permission cannot replace
  a revoked Forum grant. The public-only profile retains its anonymous admission.
  The Notifications storefront unread badge now counts only currently authorized rows
  through both native and GraphQL. Group summaries now count only authorized members
  and use visible latest-item ordering, lookahead and cursors. Inbox and exact-group
  item pages likewise use visible lookahead and cursors. Storefront group-state commands
  also select only currently authorized eligible rows before mutation and expose only
  their counts and continuation; raw maintenance commands remain internal.
- Reply notification audience pagination advances over raw subscription rows even when
  topic-level preferences suppress every candidate in a category page. The continuation
  remains available until the raw category scan is exhausted; the SQLite regression is
  authored but has not been executed.
- Subscription fanout rechecks current source placement and the selected delivery
  preference after asynchronous recipient authorization, in one database
  statement. A category-stage reply candidate cannot bypass a newly inserted
  topic override, and a moved reply cannot use a stale parent subscription.
  Raw cursor progress remains unchanged. This is a final Forum fanout check,
  not a cross-owner delivery reservation.
- Direct mention delivery honors the current recipient's explicit topic subscription, then
  category subscription, then the Normal default. Muted or `notify_mentions = false`
  suppresses description, audience and delivery eligibility; a disabled reply digest alone
  does not suppress mentions. Historical relation provenance alone is not delivery
  eligibility: the exact source locale must still exist and the recipient must
  remain present throughout the later relation revisions. Removal settles the
  old event without delivery; re-adding the recipient creates a new eligible
  event rather than reviving the old one. Opening an existing notification
  still depends on target access.
- Reply notifications are delivered. `forum.topic.replied` is claimed by the host outbox
  intake decoder, described against the approved reply, and fanned out to topic-level
  watchers first and to the owning category's watchers second: an explicit topic-level row
  always wins (so `Normal` with replies off suppresses the category default), `Muted` rows
  and the reply author are never recipients, and each candidate is rechecked against that
  recipient's current topic and reply visibility before a notification is materialized,
  with a pending reply retried rather than dropped. Opening the notification re-authorizes
  the reply and deep-links `/modules/forum?category=…&topic=…&reply=…`. The intake handles
  event types claimed by the host decoder. See
  [`DECISIONS/2026-10-11-notifications-outbox-intake-decoder-claims.md`](../../../DECISIONS/2026-10-11-notifications-outbox-intake-decoder-claims.md).
- Reply deep links address one post. `target_route` and the search projection emit
  `?reply=<reply-uuid>`, and the Next.js forum section and topic page validate that id, page
  forward through `forumStorefrontReplies` for at most 20 pages until the post is rendered, then
  scroll to it and mark it; a reply this reader cannot see, or one past that bound, is stated as
  absent from the loaded part of the thread instead of guessed at. The owner keeps no
  "page containing this reply" read, so exact placement inside a very long thread costs extra
  round trips, and the Leptos module widget has no anchor handling because no producer links to
  it. See
  [`DECISIONS/2026-10-11-forum-reply-anchor-route-contract.md`](../../../DECISIONS/2026-10-11-forum-reply-anchor-route-contract.md).
- Notification descriptors carry identifiers only, so the Notifications storefront inbox
  renders `forum.topic.replied` / `forum.topic.created` as the body and the notification
  type as the title until the localized template registry (`NOTIFY-06`) lands. The forum
  deliberately does not copy topic titles or reply text into the stored payload: reply
  bodies and restricted topic titles would be duplicated into per-recipient rows that
  outlive the visibility rules which currently allow them.
- Topic move (`FORUM-21A`) has an owner service but no transport or UI.
  Topic revision history has services but no API or UI. History and relation snapshot services require
  resource Read plus Manage-All; ordinary current-content read is not historical access. Historical
  quote text is source-wired through the exact resolver; the accepted [quote content history ADR](../../../DECISIONS/2026-12-08-forum-quote-content-history.md)
  defines immutable body snapshots, revision mappings and publication proof. Newly added
  quote references require target Read and parent topic Read (including reply targets), plus
  non-public target/parent admission, while exact existing references remain preservable. New targets use the canonical transactional parent-topic audience,
  including inherited category and topic-local restrictions, with host facts and the actual caller context.
  Contextless owner commands cannot satisfy external-fact-only rules. Initial PostgreSQL/SQLite
  capture and publication guards are source-wired without a historical backfill. Evidence must
  identify the public status at capture or a later transition admitting the latest localized
  snapshot. The shared historical quote read owner is source-wired with exact locale,
  current target/parent Read and audience checks, storefront channel scope, and no
  current-body fallback. GraphQL, REST and Leptos Native Server adapters are source-wired.
  The Next.js QuoteTooltip now verifies selected text against the exact published snapshot;
  the existing Leptos full-reply button verifies its rendered effective locale and exact
  snapshot before pinning, and fences late completions against editor replacement.
  No separate text-selection tooltip is added. Standalone quote replacement captures the
  localized source body and relation revision together, then checks that revision again under
  the owner transaction lock before persisting. A competing relation-only write therefore
  causes a retryable conflict instead of overwriting newer references. This fences changes
  during command execution, not drafts opened earlier by administrative editors.
  Mounted runtime verification remains open.
- Attachment relations have a service but no transport or UI.
- Widget list previews (`forum.topic_list`) run under owner read semantics, which
  `DECISIONS/2026-10-09-forum-widget-preview-owner-audience.md` chose deliberately: the candidate
  query applies no storefront display settings, so a preview lists `closed` and `pending` topics
  that a viewer may read through the owner path but never in a storefront feed, and it ignores
  `show_locked_topics_in_lists` even though the storefront list honors it. The preview also checks
  the audience per candidate up to `FORUM_WIDGET_TOPIC_LIST_MAX_CANDIDATES` instead of resolving
  facts once per batch — the follow-up that ADR records — and a larger candidate set returns a
  validation error rather than a partial total. Page Builder gets a faithful owner read, not a
  pixel copy of the rendered block.
- Forum search documents carry the exact filter facts (`author`, `tags`, solved state,
  `published_at`, `channel_slugs`) and the Search module filters on them, but the
  indexed Search storefront surface does not yet render controls for author, tag, solved,
  locale, date or current-channel filtering. Forum's owner-backed feed selection below is
  separate from the Search index contract. The transports are additive and the owner
  plan tracks the missing product surface under `FORUM-23B2F1` to `FORUM-23B2F4`.
- Topic view counters are not implemented. Topic lists support owner-backed Latest
  (pinned first, then recent activity) and Top (canonical reply count descending,
  then the full Latest tie-break key). Search matches the displayed effective-locale
  title or slug, and Solved selects the canonical solution relation before output pagination.
  `last_reply_at` is a derived
  projection recomputed from the newest approved reply in both counter directions, so
  an imported or restored reply cannot move a topic by a timestamp the data does not
  carry; `updated_at` still advances with the counter write.
- `forumStorefrontUnreadTopics` defaults to the full authenticated, audience-visible
  feed with read-state badges for the native/GraphQL Leptos storefront. Its
  `unreadOnly: true` mode (used by the Next.js unread tab) selects only unread
  topics *after* audience and canonical read-state checks, scanning further
  bounded owner pages through read-only stretches. Its cursor belongs to the
  last returned unread topic, and is present only when another unread topic
  exists. Sparse unread feeds can scan many owner candidates; an indexed
  unread-and-audience composition and PostgreSQL performance evidence remain
  within the unfinished `FORUM-20` work.
- The Next.js storefront pages topic feeds and replies with the owner's `nextCursor`,
  appending deduplicated visible items; a full thread refresh invalidates any older
  in-flight reply page so it cannot roll back the cursor after posting. Reply deep links
  additionally scan a bounded number of pages (see
  `DECISIONS/2026-10-11-forum-reply-anchor-route-contract.md`). The category rail,
  overview and composer fetch all audience-visible categories in aligned 100-item
  GraphQL pages (up to the owner's 2048-node bound) using `pageInfo.totalCount`;
  the overview also includes deeper descendants. A search match on a root
  category retains its complete visible branch, including siblings whose own
  names/slugs do not match. The composer requires an explicit category when opened from the unfiltered feed: it never silently
  assigns an unscoped draft to the first category. The chosen category owns both
  the topic mutation target and the current viewer's draft key; switching to a
  category with an existing saved draft restores that draft and saves the
  outgoing edits under their previous key rather than overwriting either.
  Closing or switching editors and leaving the route flush pending text before
  cancelling autosave; failed browser writes are reported in the editor and block
  a draft switch. Reply draft persistence additionally keys and validates the exact
  `(topicId, parentReplyId)`; top-level replies and each reply branch restore separately and
  successful cleanup removes only that target. Corrupt destination reads fail before retargeting
  the editor. Historical topic-only reply keys remain untouched but are not restored with an
  invented parent. Preview keeps the canonical discussion frame mounted in read-only mode,
  preserving nested richtext without duplicate quote blocks; public reads still use server
  projections. Both thread Retry controls repeat content/category reads and failed read receipts,
  with stale-response guards and no duplicate pending/successful receipt writes.
  Inline and full-page thread timelines track the actual post at the viewport reading line
  within their own DOM root. Jump to end follows the same audience-scoped opaque reply cursors,
  reading at most 20 additional pages per explicit click. If pages remain, a localized notice
  offers continuation by another click; it never labels the loaded frontier as the actual end.
  Snapshot refreshes and viewer/topic changes cancel stale walks, pending reads cannot duplicate,
  and the jump scroll runs after commit without replaying on later appends. A terminal cursor
  supplies the exact visible post total. The automatic `?reply=` anchor budget is unchanged.
  Search/Top/Solved now delegate to the server over the full authorized selection, including
  older candidate pages. Candidate reads stay bounded; sparse localized search/Solved can scan
  many server batches, not download them into the browser. Next debounces search and rejects
  late pages/errors from another selection. Native and GraphQL Leptos requests carry the same
  typed selection through initial/continuation reads; current Leptos controls still request Latest.
  Cursors bind tenant/viewer/category/status/locale/fallback/channel/surface and search/order/solved;
  mismatches and pre-cutover opaque cursors fail validation. Migration 39 adds tenant-first global
  and category Top indexes. This packet is source-only until Rust/runtime/plan verification;
  see [the owning decision](../../../DECISIONS/2026-10-17-forum-topic-feed-selection.md).
  The loaded category list clears an unavailable category selection after an
  account or audience change. Highlighting text in a thread opens a reply to
  that thread (or inserts into an already-open composer), with an exact quote
  relation only if its revision lookup succeeds. Next.js hides reply actions
  for locked or non-`open` topics; the write owner still decides permission.
- The requested remediation recheck also guards stale feed/thread refresh callbacks before they
  change request generations, keeps appended pages on whitespace-only search edits, and requires
  successful reply-draft restoration before quoting. Pending quote reads are cancelled on tooltip
  unmount. Next composer title/quote controls freeze during a write, with a synchronous duplicate
  submission lock and retry release. The owner plan records failing-before regressions and the
  remaining Rust/browser/performance verification limits.
- Continued draft inspection keeps a scoped composer open when the closing flush fails and
  validates saved documents through the shared richtext discussion profile (empty drafts allowed).
  Failed post-success draft deletion now shows an explicit cleanup-only retry. Session-local
  pending cleanup guards both direct restore and category switching against already-posted text;
  blocked storage still requires successful cleanup before reload/session remount. No durable
  idempotency or cross-tab recovery guarantee is introduced. The owner plan records four additional
  regressions and their 124-test scoped evidence, not mounted-browser/runtime acceptance.
- The next asynchronous-composer pass adds a composer-owned editing lifetime so closing and
  reopening the same target cannot revive old quote lookups. A synchronous context submission
  lock freezes target, title/document and quote mutations before the pending render; failed writes
  release it for retry. Late quote cleanup preserves newer text selections and always releases
  its in-flight lock. The owner plan records 12 additional tests and their 136-test scoped
  evidence, still without mounted React/browser or Rust/runtime acceptance.
- Frame replacement follows the same composer-owned lifetime: its render projection keys a
  distinct richtext frame and document callbacks reject replaced sessions. Shared richtext
  controllers also ignore queued messages/handshakes after disposal; Forum does not fork the
  protocol. Six further checks bring current evidence to 139 Forum/ownership plus 13 richtext
  tests (152 combined at that pass). The owner plans retain browser/runtime limitations.
- The dependency follow-up aligns Tiptap, React/render/types and host lint/compiler peers;
  native host typecheck/lint now pass without the previous scratch/forced-install workarounds.
  That pass records 156 Forum/ownership/richtext tests. Host build error suppression
  is removed; admin Docker/npm/asset wiring is updated but not image-runtime verified here.
- Form submission now checks its captured editing lifetime before validation or locking: a
  retained callback from a closed/replaced/successfully cleared composer cannot publish its old
  document again. Composer headings and the quotes label are catalog-owned in English/Russian.
  Five further checks bring scoped evidence to 161 combined tests (120 storefront / 12 admin
  through host scripts), without claiming browser or server-idempotency acceptance.
- The Next-admin reply composer clears its document only after a successful owner write,
  retains the submitted content locale, and preserves failed or genuinely newer input.
  Topic/locale/tenant/auth changes start a new editor session; late old-session completions
  cannot clear it or show stale notices. Pending writes reject duplicate submits.
- The Leptos storefront composer writes real content: topics go through
  `createForumTopicWithQuotes` (GraphQL) or `forum/storefront-topic-create`
  (native `#[server]`) and replies through `createForumReplyWithQuotes` or
  `forum/storefront-reply-create`, both composed onto the owner create commands
  with the transport pinned in the audience context. The build-profile-selected
  transport is never swapped on failure. The composer posts plain text into the
  canonical discussion document only: tags, explicit slug, attachments, edit,
  and inline quote-of-quote UI stay unimplemented, and the on-screen failure copy is
  the redacted transport message because `ApiError`/`TransportError` display does
  not leak owner reasons (`locked`, `cooldown`, audience denial) to an
  untrusted surface. Reply and quote affordances are hidden for a locked or
  non-`Open` topic from the topic detail the read path already returns; the owner
  check stays authoritative. Composer quotes are forwarded as owner relations only
  when an exact positive revision is known; the storefront reply read model carries
  no revision and the module UI must not look one up per visible reply, so a
  Leptos reply quote posts quoted text without a pinned relation. A pinned quote
  needs a caller-provided revision, as the Next.js composer does.
Only part of the module's guard family runs automatically: 13 of the 259
  `scripts/verify/verify-forum-*.mjs` gates are wired into 8 workflows, the rest
  execute only when someone invokes them, so a red one is not by itself evidence
  about the tree and a green one is not evidence about a rule. `node
  scripts/audit/verifier_status.mjs --prefix forum-` classifies the whole family
  in one pass; measured on the 2026-10-11 tree that is 88 pass, 170 exiting with
  their own structured finding, 1 needing `cargo`, and none throwing before
  evaluating a rule. The throwing class is gone rather than re-labelled: three
  gates died on their own harness or inputs.
  `verify-forum-owner-boundary.test.mjs` built a fixture that omitted
  `services/category_owner.rs`, which the guard it exercises requires, and the
  attachment admission guard read `src/category_presentation.rs`, a file the
  canonical-category cutover deleted; the first is green across all six cases, the
  second now asserts the retired path stays removed, fails when an input is
  missing, and checks production code only - it had also banned `Uuid::new_v4`
  across the whole file, which only its `#[cfg(test)]` module uses. The audit tool
  itself had been over-reporting: a guard that signals a violation with `throw new
  Error(...)` is a verdict, not a crash. Four wired gates pinned the mid-cutover
  source shape instead of the boundary - the read-model guard demanded the retired
  `src/services/read_model.rs` delegate and that the owner query
  `forum_category_taxonomy_binding` directly, and the two taxonomy guards required
  the `ForumCategory` hierarchy columns that
  `m20260916_000032_clean_forum_category_canonical_taxonomy` dropped. They now
  assert the current contract (category copy only through
  `TaxonomyOwnerCategoryReader`, locale fallback only through the shared Content
  helper, `enforce_scope` on every read entry point, and the retired delegate,
  binding entity and columns staying retired), so a failure means a boundary moved
  rather than that history was rewritten. Two audience guards failed for the same
  reason: the topic and category audience policies had been split into a helper
  module plus a thin owner seam composed with `include!`, so a rule that isolated
  `pub async fn set(` by slicing to the next sibling name read the wrong text,
  `lock_topic_audience_in_tx` was a marker that never existed (the seam takes
  `lock_active_topic_audience_write_in_tx` and
  `lock_topic_audience_scopes_in_tx`), and an unanchored `channel::` ban matched
  Forum's own `forum_category_audience_channel::Entity`. They now isolate
  functions by matching braces, accept a rule satisfied in either file, and anchor
  foreign-module paths; the topic gate is green and the category gate is left red
  on its canonical-plan markers. One finding was real: `services/mod.rs`
  re-exported `ForumTopicRouteTombstoneVisibilityService` straight from the
  internal `mod topic_owner`, against the convention the same file uses for
  owner-backed services, so that service now comes through a named seam module and
  the public path consumers use is unchanged, which is what flipped both
  owner-layout guards green. The topic-route tombstone guard had also pinned the
  composition spelling itself (`include!(...)`) while
  `services/topic_owner_inline.rs` wires that file as `#[path = ..] pub mod
  route_tombstone_visibility;`; both spellings keep the implementation inside the
  internal owner module, so it accepts either. The audience host-runtime guards
  (`FORUM-20A-*`) now fail only on canonical-plan markers too:
  `docs/implementation-plan.md` records FORUM-20 once and has neither the `##
  FORUM-20` visibility-boundary section nor the `FORUM-20A-G` / `FORUM-20A-AU
  provide` rows or the `## FORUM-26` heading, while their code pins pass - so the
  adapter propagation is verified and writing those plan rows belongs to the
  packets that own them, not to a silent documentation edit; the same
  delivered-evidence pins account for 21 further gates whose only failures are
  markers of delivered slices the plan does not carry and that no contract claims.
  Two more guards were the same class of defect. The FORUM-33G reconciliation
  guard pinned `impl NotificationInboxReconciliationInspectPortFactory for ...`
  and a receiver chain that rustfmt had already wrapped, so it reported a missing
  implementation that the module has; it now compares markers on a
  layout-normalized copy and is green. The approved-posts guard read one file of
  an owner module that `services/mod.rs` composes from four `include!` siblings -
  the moderation decisions live in `reply_owner_inline.rs` and `topic_inline.rs` -
  and pinned `status: Set(TopicStatus::Open)`, which the accepted topic
  pre-moderation decision had superseded, plus a `query_one` call the adapter
  issues as `query_one_raw`; it now reads the composition through
  `services/mod.rs`, cites the ADR rule, and reports no code finding at all,
  leaving only the canonical-plan markers. The category slug alias guard combined
  both defects and one contradiction: it pinned `DROP TABLE
  forum_category_route_aliases` while the alias-history test drops that table as
  `DROP TABLE IF EXISTS ..`, and it required `category_route.rs` to reference
  `forum_category_taxonomy_binding` - a runtime read of the binding table that the
  same module's taxonomy guard asserts is retired, so the two guards demanded
  opposite shapes and only the port-based route could satisfy both; the marker is
  now a layout-tolerant pattern and the binding reference is a forbidden pattern.
  Both probes bite. the completed cutover deleted (`rustfmt --check
  crates/modules/rustok-forum/src/services/read_model.rs` in
  `forum-read-model-category-taxonomy-copy.yml`, and `cargo test -p rustok-forum
  --test category_taxonomy_binding`, a target that does not exist, in
  `forum-taxonomy-category-binding.yml`); neither can pass, and retiring them is a
  CI-owner change that must not be made from a feature branch.

## Roadmap

[`docs/implementation-plan.md`](./docs/implementation-plan.md) is the only
authoritative forum roadmap and task-status source. Do not copy its task ledger
into README files, issues, or additional planning documents.

## Docs

- [CRATE_API](./CRATE_API.md)
- [Module docs](./docs/README.md)
- [Canonical implementation plan](./docs/implementation-plan.md)
- [Accepted Forum slug/locale decision](../../../DECISIONS/2026-03-29-forum-slug-locale-contract.md)
- [Platform docs index](../../../docs/index.md)
- Canonical merged-topic resolution and HTTP redirect
- publish_contract_in_tx_with_causation<C, E>
- MAX_FORUM_TOPIC_FORK_REPLIES: usize = 500
- # FORUM-21H topic merge accepted-solution policy
- FORUM-21L
- ## Explicit competing-solution resolution
- ## Append-only resolution audit
- schema version 1
- No command above was run by the implementation agent
- # FORUM-21L competing accepted-solution resolution
- Resolution audit ledger
- `source_ready_maintainer_execution_pending`
- forum.topic.merged / schema version 1
- FORUM_TOPIC_MERGE_OPERATION_CONFLICT
- FORUM-21` entry remains `planned`
- [FORUM-21L competing solution resolution]
- pub const FORUM_TOPIC_ROUTE_SHORT_ID_LEN: usize = 12
- # FORUM-24F topic slug rename GraphQL transport
- renameForumTopicSlug
- TopicService::rename_slug
- owner-defined
- # FORUM-24D topic slug rename owner
- Topic slug changed


## Quote content resolution

Authenticated quote reads reject a mismatched tenant context and nil user
identity before target storage access. Anonymous quote reads require the
transactional settings capability and evaluate the tenant anonymous-reading
policy inside the same database snapshot as content and audience admission.
The PostgreSQL anonymous path permits the Modules owner's shared settings row
lock; authenticated reads retain read-only snapshot transactions.
All three quote transports validate trusted tenant, principal and paired channel
context before dispatch. Native quote reads compose both host settings ports,
including the transactional reader required for anonymous snapshot admission.
All three transports preserve authenticated principal kind; Native quote reads
also check tenant-module enablement before dispatch, like REST and GraphQL.
Both storefront composers verify the complete rendered RichText document and
exact locale before pinning a fetched published revision; a matching selected
phrase alone is insufficient. Next restricts selection to the post body and
cancels work on thread/locale replacement or source removal. Leptos cancels
work when the reply view is disposed and deduplicates pinned links by exact
revision, not just target ID. Text-only fallback does not reserve a relation.
The owner detail reads now return `quote_revision_id` as a decimal string
from the same PostgreSQL repeatable-read or SQLite snapshot as the localized
document. Reply pages load all current localized revision IDs in one scoped
query. REST and GraphQL detail responses expose this field; the standalone
storefront revision reads also use the captured owner response rather than a
second database lookup. Both storefront adapters and composers now use the captured detail ID rather
than request the latest revision at quote time. Next also checks the DOM
revision identity when the source document is unchanged; Leptos binds it to
the rendered reply card lifetime. Missing or unsafe IDs remain text-only.
Publication and current-access verification remain separate and mandatory.
Detail reads now include `saved_quotes`, scoped to the same localized source
revision as the body. The target locale comes from the immutable target
relation revision; these are authored reference descriptors only, not target
content or proof of current access. Historical text must still be obtained
through the shared resolver. The persisted author-written text in a post is
not a revocable snapshot projection. Both storefronts now expose an explicit
open/close action for each saved reference, fetch only on open, verify exact
target/revision/locale and render the owner-projected RichText. Closing or
replacing the source discards the preview; access denial or transport failure
shows an unavailable state without a current-body fallback. Mounted lifecycle
and access-revocation verification, full JavaScript i64 transport support and
the administrative editors remain pending.
The standalone revision transport endpoints remain source-wired pending
repository-wide consumer review and removal. Runtime verification is pending.

SQLite rejects conflicting inserts into immutable quote history and the event
journal even when recursive triggers are disabled. Mapping and admission
tables use only their declared composite primary keys, not hidden row IDs.
Repeated approval skips existing admissions without rewriting evidence on both
backends; PostgreSQL filters admitted snapshots only after selecting the latest
snapshot per locale. The initial capture migration refuses preexisting localized
content or relation revisions rather than leaving unmapped history or synthesizing
publication evidence. Both schema steps refuse rollback after the first snapshot
and request transactional migration execution.

PostgreSQL content capture and localized-content deletion serialize on the
target owner row against moderation status changes; SQLite serializes writers.
Status-transition admission considers only still-present localized bodies and
validates that the exact latest snapshot matches the live locale/title/body.
A removed pending locale cannot acquire publication proof on later approval.
Previously admitted immutable snapshots and their quote references are retained.
Capture guards also require the exact live localized title/body and owner status
recorded by the content event, with the expected change scope and a nondeleted
owner. Transition admission requires the latest actual status change and a
currently public owner at admission; historical reads do not reapply those
capture-time comparisons. The shared quote resolver verifies both referenced
journal events against their immutable tenant, target, type and payload facts,
including exact capture locale/scope and public status. For transition evidence
it also rejects a superseded snapshot if another capture of the same tenant,
target and locale preceded the admission event, even when the bodies match.
Captures after admission and captures in other locales do not revoke proof.
It does not substitute current text or invalidate historical proof based on
subsequent status changes. The historical-interval regression is source-only
until the scoped runtime checks run.
Localized topic translations and reply bodies cannot be rekeyed in place
to another tenant, owner or locale. A new locale must be inserted as a new
localized row so capture and mapping cannot be bypassed by an identity-only
update. No-op identity assignments remain allowed on both database backends.

Forum quote references pin the exact localized body snapshot mapped to a relation
revision. A quote is readable only when the snapshot has publication evidence and
the current target, parent topic, channel and audience checks still allow access.

- GraphQL storefront: `forumQuoteContent`.
- GraphQL author/moderator: `forumQuoteContentOwner`.
- REST storefront: `GET /api/forum/quotes/{target_kind}/{target_id}/{revision_id}?locale=...`.
- REST author/moderator: `GET /api/forum/quotes/{target_kind}/{target_id}/{revision_id}/owner?locale=...`.
- Native Leptos Server: `forum/storefront-quote-content` and
  `forum/storefront-quote-content-owner`, exposed through
  `fetch_storefront_quote_content` and `fetch_storefront_quote_content_owner`. Both call
  `ForumQuoteContentReadService`; the selected transport never falls back after failure.

Reply quote reads and new quote links share the current target gate: both
require reply Read and parent-topic Read for reply targets, and reject deleted
targets and parents even for moderators. Existing immutable quote links may be
preserved on ordinary edits but do not grant current read access. Automatic
content-trigger revisions preserve prior mention and quote links; only genuinely
new mentions generate notification events. Forks start fresh quote histories for
new reply identities, copy the current localized relation projection without
notifications, and retain original quote targets and historical source revisions.
Split and merge retain reply identities and their quote history. This is initial-schema work: no
deployed project database exists, and no historical data backfill is performed.

Final in-app candidate admission revalidates the exact Forum event and current recipient eligibility. Removed mentions and disabled effective subscriptions suppress queued candidates even if the target remains readable. Opening an existing inbox item is a separate access decision. Cross-owner atomicity after source admission is not claimed.

The Notifications source contribution uses [portable contracts](../rustok-notifications/ports/README.md) and [native registration](../rustok-notifications/embedded/README.md), without a production dependency on Notifications persistence.

Moderation subject contribution uses [portable contracts](../rustok-moderation/ports/README.md) and [native registry](../rustok-moderation/embedded/README.md), without a direct Moderation owner dependency.
