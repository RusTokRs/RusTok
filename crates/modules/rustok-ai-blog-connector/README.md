# rustok-ai-blog-connector

Connects AI draft generation to the Blog owner. Neither owner imports the other.

## Runtime
- The installer derives native build membership from the presence of both `ai`
  and `blog`; either owner can be used without this connector. Removing either
  owner removes the connector from the target build without deleting Blog data.
- The tenant's effective policy must enable AI, Blog and the connector. The
  adapter checks tenant and authenticated actor, then resolves the persisted
  role. Creation needs Blog Read + Create; editing needs Read + Update for the
  target post. Checks run before inference and again before a save.
- Blog owns validation, rich text, taxonomy, version checks, transactions and
  events. The connector creates drafts with no publication schedule and edits
  only unscheduled drafts. Both creation and editing preserve the AI command
  ID through the Blog owner receipt. A replayed edit cannot mutate the post or
  return a newer editorial revision as its result. Site publication remains a
  separate Blog operation.

## Known Limitations / Pending Implementation
- Embedded Blog transport only. No FBA remote Blog writer is declared.
- No separate UI, database tables, migrations, public HTTP/GraphQL endpoint
  or event producer. Existing AI tools call the same direct task.
- Build membership is not a live tenant toggle or a server rollout.

## Verification
- `cargo xtask module lint ai_blog_connector`
- `cargo xtask module validate ai_blog_connector`
- `cargo test -p rustok-ai-blog-connector --lib`
- `cargo test -p rustok-ai --features server --lib direct::tests::direct_blog_draft`
- `npm run verify:blog:ai-richtext-boundary`

## Documentation
- [Owner contract](./CRATE_API.md)
- [Architecture](./docs/README.md)
- [Implementation plan](./docs/implementation-plan.md)
- `bash scripts/verify/verify-leptos-blog-package-selection.sh` checks the
  locked release graphs for removal and restoration, including the connector,
  the retained AI runtime and Blog migration history, and unchanged tenant
  defaults between the two candidate snapshots. It does not activate a release.
