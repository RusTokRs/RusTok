# Blog architecture

A request enters a [REST controller](../src/controllers) or [GraphQL resolver](../src/graphql).
The adapter obtains the host's request identity, checks operation admission and
calls a [Blog service](../src/services). Services apply the domain rule, change
owner records and publish durable events in the same transaction. Other modules
use [ports](../ports/README.md) or events. The [module registration](../src/module.rs)
connects Blog to the host. The [native module reference decision](../../../../DECISIONS/2026-09-18-canonical-native-module-reference-contract.md)
describes the parts of this layout that apply to other modules.

## Storage binding

The host resolves project, actor and [request storage](../../../libs/rustok-api/docs/README.md#storage-scope).
Services receive an admitted `StorageScope`. Reads, writes, unique-key
conflicts and removal of previously read records must use the same binding.
A GraphQL tenant hint can confirm the binding. A worker discovering a
candidate scope still needs current host admission in the mutation transaction.

## Ownership

| Data or policy | Owner and integration |
| --- | --- |
| Posts, localized article copy, retired routes, scheduled drafts and preview digests | Blog. Start at the [post service](../src/services/post) or [controllers](../src/controllers) for a new operation. |
| Content body | Blog applies its article policy to the shared rich-text document. Search and storefronts consume projections. |
| Categories | Taxonomy owns localized identity, route history and hierarchy. Blog owns membership, settings, revision and command authorization. [Structural commands](category-hierarchy-contract.md) |
| Tags | Taxonomy owns terms. Blog owns attachment and usage records. Term changes request reindexing for each attached post in the owner transaction. |
| Availability | Modules admits the module for this tenant. Channel supplies active identities and validates assigned references. Blog applies the post allowlist. |
| Comments and reactions | Comments owns the thread, visibility and moderation. Reactions owns reaction state. Blog supplies the target and renders the admitted results. [Discussion contract](comments.md) |
| Search, SEO and Newsletter | Blog supplies owner projections. The Newsletter source selects tenant-wide published articles, newest publication first, without copying article bodies or leaking channel-restricted posts. |
| Content conversion | Typed Blog commands participate in the caller's transaction. Draft or scheduled posts cannot be demoted to public Forum topics. Conversion with existing comments/replies awaits lossless rich-text transfer. |

## Locale and URLs

`blog_posts.slug` is an explicitly locale-neutral canonical route identifier.
Article translations live in `blog_post_translations`; tenant default/effective locale controls resolution only.
A read reports the requested and effective locale. An edit to localized fields
names its target locale. Adding a translation requires its own title and body.
An editor can show fallback copy as a reference without saving it under another locale.

## Choosing a change boundary

Change lifecycle rules in the [state machine](../src/domain/state_machine.rs),
commands in the [post service](../src/services/post), schema admission in
[GraphQL](../src/graphql) or [HTTP](../src/controllers), and database constraints
in [migrations](../src/migrations/README.md). Register integrations in the
[module](../src/module.rs) and declare contributions in the
[manifest](../rustok-module.toml). Exercise the normal transport after a rule
change. [Verification recipes](testing.md)
