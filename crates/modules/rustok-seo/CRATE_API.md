# SEO Crate API Specification

## Public surface

Deliberate public modules and exports:

- `dto`: SEO DTOs and view models (`SeoDocument`, `SeoMetaRecord`, `SeoRedirectRecord`, `SeoBulkItem`, etc.)
- `error`: `SeoError`, `SeoFailure`, `SeoResult`
- `graphql`: Schema resolvers (`SeoMutation`, `SeoQuery`)
- `module`: `SeoModule` implementing `RusToKModule` and `MigrationSource`
- `services`: Application services (`SeoApplicationServices`, `SeoMetadataService`, `SeoRedirectService`, `SeoSitemapService`, `SeoRoutingService`, `SeoBulkService`, `SeoTranslationTargetProvider`, etc.)
- `controllers`: REST routes and handlers (`routes`)

## Platform Capability Bindings
- **RusToKModule Implementation**: `SeoModule` in `src/module.rs`
- **Module Slug**: `seo`
- **Module Name**: `SEO`
- **Module Kind**: `ModuleKind::Optional`
- **Dependencies**: `["content"]`
- **Selected core Tenant read**: native host composition supplies
  `TenantReadFactory<DatabaseConnection>` from `rustok-tenant-ports`. Bulk
  and sitemap workers share the same exact, bounded Tenant read projection;
  no direct Tenant runtime construction.
- **Selected native cache**: redirect caches use Cache-owned
  `rustok-cache-embedded/value-cache` local storage and tenant-version fences;
  the SEO owner retains invalidation and source freshness authority.
- **Permissions**:
  - `SEO_READ`
  - `SEO_UPDATE`
  - `SEO_PUBLISH`
  - `SEO_GENERATE`
  - `SEO_MANAGE`
- **Event Listeners**:
  - `SeoCanonicalUrlRedirectHandler`: Automatically handles URL redirects upon content slug changes. The exact tenant/source event UUID is reserved in `seo_canonical_redirect_receipts` in the same transaction as redirect changes and outgoing events. Committed replays (including no-op policy decisions) do not repeat mutations; failed transactions do not retain receipts.
- **Database Migrations**: Sea-ORM migrations defined in `src/migrations/mod.rs` (10 migrations covering redirects, metadata, structured data, and sitemaps).

## Domain Collaborations
- **Content**: Subscribes to content lifecycle events to create canonical redirects and update sitemap entries.
- **Media**: SEO consumes the optional `MediaAssetReadPort` from
  `rustok-media-ports` for OpenGraph image descriptors. The host injects the
  provider when it is available; otherwise SEO preserves the target owner's
  URL and image fields. The SEO server does not link Media storage or runtime.
- **Tenant**: Multi-tenant host domain resolution for sitemaps, robots.txt, and canonical origins.
- **Owner capabilities**: `SeoApplicationServices::from_runtime_extensions` preserves a cloned `ModuleRuntimeExtensions` snapshot in the internal SEO service and forwards it as `SeoTargetRuntimeContext.runtime_extensions`. Providers compose their own typed owner ports; SEO does not import Forum/Taxonomy to assemble a target. Standalone `SeoService::new` starts with an explicit empty snapshot. The `target_context_keeps_the_same_injected_provider_capability` unit regression is authored but requires Cargo execution.
- **Translation Targets**: Integrates with translation target providers for localized meta title and description variations.
- **Events** supplies the transactional writer to the hosted SEO runtime. A standalone caller supplies a `TransactionalEventBus` compatible with its deployment.
- **GraphQL & HTTP**: Exposes `SeoQuery`, `SeoMutation`, and axum HTTP controllers for `robots.txt` and `sitemap.xml`.

## Minimum Contract Set
- `SeoMetadataService`: Page and entity metadata resolution, fallback rules, structured data validation.
- `SeoRedirectService`: Redirect pattern evaluation, loop prevention, and generation management.
- `SeoSitemapService`: Sitemap generation, chunking, submission to external search engines, and robots.txt rendering.
- `SeoRoutingService`: Canonical URL resolution, trailing slash enforcement, and hreflang clustering.
  `from_runtime_extensions` composes that read surface without an Events
  publisher; write services continue to require the host-selected writer.
- `SeoBulkService`: Bulk SEO metadata import/export, patch operations, and repair jobs.

### Input DTOs/Commands
- `SeoMetaInput`: Title, description, keywords, canonical URL, OpenGraph, Twitter card, robots directives, structured data blocks.
- `SeoRedirectInput`: Source path, destination URL, match type (Exact, Prefix, Regex), HTTP status code (301, 302, 307, 308), active flag.
- `SeoBulkMetaPatchInput`: Bulk field patch operations for multi-document SEO updates.
- `SeoPageContext`: Request context for resolving effective SEO document for a path or entity.

### Domain Invariants
- **Redirect Loop & Self-Redirect Prohibition**: Redirect target cannot resolve to the source pattern.
- **Valid Destination URLs**: Destination URLs must be valid HTTP/HTTPS URLs or valid relative paths without user credentials.
- **JSON-LD Schema Validity**: Structured data blocks must be valid JSON-LD objects with declared `@type`.
- **Public Origin Isolation**: Sitemap and robots origins must resolve to trusted tenant domains and reject private IP ranges.
- **Deterministic Sitemap Keys**: Sitemap event and artifact keys are deterministic and outcome-sensitive.

### Events / Outbox Side Effects
- `DomainEvent::SeoMetaUpdated`: Emitted when SEO metadata for a target entity changes.
- `DomainEvent::SeoRedirectCreated` / `SeoRedirectUpdated`: Emitted upon redirect rule modifications.
- `DomainEvent::SeoSitemapGenerated`: Emitted upon background completion of sitemap index files.

### Errors / Failure Codes
- `SeoError::Validation`: Input validation or schema format error.
- `SeoError::RedirectLoop`: Circular redirect detected.
- `SeoError::EntityNotFound`: Target metadata or redirect record not found.
- `SeoError::Database`: Database storage layer failure.
- `SeoError::Core`: Core platform integration failure.
