# rustok-starter

Public surface and contract invariants are documented in [CRATE_API.md](CRATE_API.md).

## Purpose

`rustok-starter` owns the canonical declarative Starter Blueprint models and data import engine for RusToK.

## Responsibilities

- Define the typed `StarterBlueprint` schema and JSON/YAML deserialization contracts.
- Orchestrate topological, multi-module starter content provisioning across:
  - `rustok-taxonomy` (vocabularies, terms, categories)
  - `rustok-pages` (Fly landing pages, exact-locale reviewed publication)
  - `rustok-channel` (default site assignment without overwriting operator choices)
  - `rustok-blog` (categories, posts, tags, rich-text bodies)
  - `rustok-forum` (categories, topics, replies, accepted solution)
  - `rustok-navigation` (header/footer menus and navigation trees)
- Guarantee re-run idempotency without raw SQL bypasses or duplicate domain records.
- Ship the embedded default starter blueprint (`default-starter`).
- Expose the importer engine to CLI, server bootstrap, and admin operations.

## Entry points

- `StarterEngine::new(db, event_bus)`: Main entrypoint for importing blueprints. Bind the actual selected Page Builder computations through `with_page_builder_host(&host)` when importing publishable Pages. Preflight and subsequent owner publication use the same selected engine; missing/withdrawn selection rejects the whole preflight before import writes.
- `StarterBlueprint`: Typed blueprint definition.
- `StarterExecutionReport`: Structured execution telemetry and counts.
- `embedded::default_starter()`: Full built-in starter blueprint for the operational CLI.
- `embedded::default_starter_for_build()`: Built-in server blueprint selects
  Blog and Forum seed sections and sample navigation by compiled driver.
- The server's `mod-blog` and `mod-forum` select the respective writers.
  Explicit sections for missing writers are rejected before writes. The
  historical `taxonomy` seed section uses the Blog category writer.

## Interactions

- Driven by `rustok-installer-cli` / `rustok-cli` during seed and installation workflows.
- Invoked by `apps/server` via GraphQL mutation `importStarter` under `modules:manage` or `tenants:manage` authorization.
- Authored content requires an existing actor identity and real selected Blog/Forum Taxonomy ports; the importer does not invent identities or substitute no-op providers.
- Interacts strictly with module-owned public application services (`PageService`, `PostService`, `CategoryService`, `TopicService`, `TaxonomyService`, `NavigationService`).

## Documentation

See the canonical platform guide: [Starter Blueprints & Demo Data Guide](../../../docs/guides/starter-blueprints.md).

