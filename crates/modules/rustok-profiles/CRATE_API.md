# rustok-profiles / CRATE_API

## Public surface

- Modules: `api`, `dto`, `entities`, `error`, `graphql`, `loader`, `media`, `migrations`, `mutations`, `observability`, `presentation`, `privacy`, `reader`, `services`, `module`.
- Types: `ProfilesModule`, `ProfileStore`, `ProfileService`, `ProfileMutationService`, `ProfilesReader`, `ProfilePrivacyService`, `ProfileSummaryLoader`, `ProfileError`, `ProfileResult<T>`.
- Core DTOs: `UpsertProfileInput`, `ProfileSummary`, `ProfileVisibility`, `ProfileStatus`, `ProfileAccessAudience`.

Native Rust signatures changed. `ProfileMutationContext`, `ProfileBackfillRequest`
and loader keys take `scope: StorageScope` and `default_locale`. Use
`service.bind(scope).get_profile(user_id, locale, default_locale)` for an
owner read. Seven deprecated mutations now live on the bound `ProfileStore`.
Use the event-aware facade for all production writes. The [storage contract](docs/README.md#storage-binding)
describes the unchanged GraphQL and CLI wire fields. Foreign and missing
profiles both yield `ProfileNotFound` for existing-profile edits.

## Platform Capability Bindings
- **RusToKModule Implementation**: `ProfilesModule` in `src/module.rs`
- **Module Slug**: `profiles`
- **Module Name**: `Profiles`
- **Module Kind**: `ModuleKind::Optional`
- **Dependencies**: `["media", "social_graph", "taxonomy"]`
- **Permissions**:
  - `PROFILES_CREATE`
  - `PROFILES_READ`
  - `PROFILES_UPDATE`
  - `PROFILES_DELETE`
  - `PROFILES_LIST`
  - `PROFILES_MANAGE`
- **Database Migrations**: Sea-ORM migrations defined in `src/migrations/mod.rs` with migration dependencies on `media`, `social_graph`, and `taxonomy`.

## Domain Collaborations
- **Media**: Validates and attaches user profile avatars and header banners (`MediaPublicImageProvider`). Enforces tenant isolation on assets.
- **Social Graph**: `FollowersOnly` uses the selected `SocialGraphPrivacyRuntime` from `rustok-social-graph-ports`; unknown, missing or malformed follow evidence never grants access. Profiles does not instantiate the Social Graph runtime.
- **Taxonomy**: Profile interest tags use the selected `ProfileTaxonomyRuntime`: the published storage-free `TaxonomyAttachedTagNamesReadPort` supplies bounded multi-locale name snapshots; the native outgoing `ProfileTagWritePort` participates in the existing caller transaction through the Distribution adapter. No Taxonomy runtime dependency or remote write is implied.
- **Events** publishes `ProfileUpdated` through the supplied transactional writer.
- **GraphQL**: Exposes `ProfilesQuery` and `ProfilesMutation` for public storefront profile presentation.

## Minimum Contract Set
- `ProfileService` binds native storage and normalizes input. `ProfileStore` performs owner reads and provisioning.
- `ProfileMutationService`: Profile creation, update, visibility changes, and deactivation.
  `update_profile_media_with_event` accepts a `rustok_api::Patch<Uuid>`
  for each slot: `Keep`, `Clear`, or `Set`. A patch that keeps both slots
  is rejected. GraphQL maps omission and explicit null to different commands.
- `ProfilesReader` & `ProfileSummaryReader`: Cross-boundary read port for profile summaries. `ProfileMentionReader` is the separate portable bounded mention-identity lookup; native `ProfileMentionTransactionReader` lives only in the Profiles runtime, rechecking on the caller’s transaction through Distribution.
- `ProfilePrivacyService`: Evaluates profile access rules (`evaluate_profile_access`) based on audience, owner status, blocks, and follower state.
- `ProfileSummaryLoader`: Batch dataloader for high-performance profile resolution across downstream modules.

### Input DTOs/Commands
- `UpsertProfileInput`: User ID, display name, handle, bio, avatar asset ID, banner asset ID, default locale, visibility (`Public`, `FollowersOnly`, `Private`).
- `ProfileBackfillRequest`: Batch backfill of missing profile records for existing accounts.
- `ProfileAccessAudience`: Security caller context (`Anonymous`, `Authenticated { viewer_id }`, `System`).

### Domain Invariants
- **Display Name Validity**: Must not be empty (`EmptyDisplayName`) and bounded in length (`DisplayNameTooLong`).
- **Handle Validation**: Must not be empty (`EmptyHandle`), valid ASCII alphanumeric/underscore characters (`InvalidHandle`), bounded by minimum/maximum length (`HandleTooShort`, `HandleTooLong`), not reserved (`ReservedHandle`), and globally unique (`DuplicateHandle`).
- **Locale Format**: Must be a valid BCP 47 language tag (`InvalidLocale`).
- **Privacy & Audience Gates**: Inactive, blocked, or hidden profiles fail closed before access (`ProfilePrivacyDecision`). `FollowersOnly` profiles require active follow relationships.
- **Tenant Asset Isolation**: Media assets used for avatar/banner must belong to the same tenant as the profile.

### Events / Outbox Side Effects
- `DomainEvent::ProfileUpdated`: Emitted upon profile creation, update, or deactivation via `TransactionalEventBus`.

### Errors / Failure Codes
- `ProfileError::EmptyDisplayName`: Display name is missing or empty.
- `ProfileError::DisplayNameTooLong`: Display name exceeds maximum character limit.
- `ProfileError::EmptyHandle`: Handle is empty.
- `ProfileError::InvalidHandle`: Handle contains disallowed characters.
- `ProfileError::HandleTooShort` / `HandleTooLong`: Handle length is outside permitted bounds.
- `ProfileError::ReservedHandle(String)`: Handle matches a reserved system or platform keyword.
- `ProfileError::InvalidLocale(String)`: Supplied locale tag is invalid.
- `ProfileError::ProfileNotFound(Uuid)`: Target profile does not exist by user ID.
- `ProfileError::ProfileByHandleNotFound(String)`: Target profile does not exist by handle.
- `ProfileError::DuplicateHandle(String)`: Handle collision with another user.
- `ProfileError::Validation(String)`: General invariant or input validation failure.
- `ProfileError::PresentationUnavailable`: Presentation formatting service failure.
- `ProfileError::EventPublishUnavailable`: Outbox event publishing failure.
- `ProfileError::TaxonomyUnavailable(String)`: Downstream taxonomy dependency unavailable.
- `ProfileError::Database(DbErr)`: Storage layer error.
