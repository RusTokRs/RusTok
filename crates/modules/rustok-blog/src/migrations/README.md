# Blog schema contribution

The installer and Blog runtime use the same schema in the `rustok-blog`
owner package. The installer selects `migrations` without default features;
`server` includes the same contribution. It preserves
Blog's migration identities and ordering without selecting its runtime or UI.
Uninstalling Blog does not roll back migrations or drop stored Blog data.

The forward scheduled-publish cursor migration adds a rebuildable worker-only
fairness table (global rotation and per-tenant continuations). Its downgrade
only discards scheduling hints; it does not change posts or published events.
