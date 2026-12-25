# Forum schema contribution

The `rustok-forum` owner package owns the executable Forum migration history.
The global installer selects its `migrations` feature without default features;
the runtime's `server` feature includes the same schema contribution. Keep names,
declarations, and historical row projections stable. Removing Forum from a
serving composition never removes previously applied migrations or drops data.

The historical topic-field cache-generation trigger uses the public
`flex::cache_generation` helpers. Its explicit dependency on the shared
generation-table migration remains in the composed inventory. Removing this
trigger on rollback preserves the shared table and other owners' triggers.
Forum's attached-field runtime integration is unchanged.

The PostgreSQL relation-revision copy trigger originally used SQL alias
`old`, which collides with the implicit PL/pgSQL trigger record. The
forward `m20261225_000052_repair_forum_relation_revision_copy_aliases` step
replaces only the function definition, preserving every copy predicate and
retained evidence. It does not change SQLite or rewrite historical DDL.
The correction runs transactionally during maintenance; downgrade restores
the historical definition without deleting relation evidence.
