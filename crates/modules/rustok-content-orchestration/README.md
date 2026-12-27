# rustok-content-orchestration

## Purpose

`rustok-content-orchestration` owns the cross-module bridge implementation for content conversion workflows that span `rustok-content`, `rustok-blog`, `rustok-forum`, `rustok-comments`, and `rustok-taxonomy`.

Forum tag assignments are read and initialized through the Forum topic owner
using the conversion transaction and its `StorageScope`. Taxonomy resolves
the shared terms. Comments locks and removes an empty source thread as part
of the same transaction. A thread with comment history blocks demotion.

## Responsibilities

- Implement the `rustok_content::ContentOrchestrationBridge` contract for blog/forum conversion flows and `rustok-docs` collaborative document orchestration (`promote_topic_to_doc`, `publish_doc_to_blog`, `transclude_wiki_to_doc`).
- Keep cross-module data movement, taxonomy mapping, and canonical URL hand-off
  outside `apps/server`.
- Reject Blog-to-Forum or Forum-to-Blog conversion when comments/replies are
  present until Forum adopts the same canonical richtext contract. The bridge
  must not copy canonical Comments JSON into a legacy selectable-format field
  or silently flatten Forum Markdown.
- Preserve lifecycle visibility during demotion: published Blog posts become
  Open Forum topics, archived posts remain Archived, and drafts (including
  scheduled drafts) are rejected because Forum has no equivalent draft/schedule
  state. Unknown Blog statuses fail closed.
- Provide host-neutral runtime construction helpers for the server host to register in its own runtime store.
- Adapt Blog's embedded taxonomy port to Taxonomy owner operations on the caller's
  database transaction. Category deletion preserves Blog cleanup errors and
  runs Blog and Flex cleanup in Taxonomy's delete transaction.
- Pass the caller's effective permissions to Blog when promoting Forum tags.
  Blog owns tag validation, creation admission, attachment and usage refresh.
  Demotion reads and detaches Blog tags through the same embedded provider.
- Register the Blog owner of module-scoped Taxonomy translations. The bridge
  delegates permissions, field limits and transactional apply effects to Blog.

## Entry points

- `build_content_orchestration_service(db, event_bus)`
- `content_orchestration_from_shared(shared)`
- `graphql::ContentOrchestrationMutation`
- `in_process_blog_taxonomy_port(db)` and `blog_category_delete_cleanup(cleanup)`
  under `mod-blog`
- `register_blog_translation_owner(registry, db)` under `mod-blog`

The real bridge is compiled only when the crate features `mod-content`, `mod-blog`, `mod-forum`, and `mod-comments` are all enabled. Reduced builds get a no-op shared service constructor.

## Interactions

- Consumes orchestration contracts from `rustok-content`.
- Reads and writes owner-owned storage through `rustok-blog`, `rustok-forum`, `rustok-comments`, and `rustok-taxonomy` entities.
- Publishes through the host-supplied `rustok_core::events::TransactionalEventBus`.
- Is initialized by `apps/server`, but `apps/server` must not own the bridge implementation.
- Uses no host-framework runtime types; host wiring passes explicit DB, event bus and GraphQL data handles.
- Passes the selected Events publisher into Blog promotion, demotion and
  Taxonomy translation so the owner transaction also records the events.

## Docs

- [Public Contract Reference (CRATE_API.md)](./CRATE_API.md)
- [Platform docs index](../../../docs/index.md)

