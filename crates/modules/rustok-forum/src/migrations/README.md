# Forum schema contribution

This package owns the executable Forum migration history independently of the
Forum runtime and Leptos clients. The global installer inventory and the
runtime's migration-source interface use the same schema package. Keep names,
declarations, and historical row projections stable. Removing Forum from a
serving composition never removes previously applied migrations or drops data.

The historical topic-field cache-generation trigger imports `flex-migrations`
without selecting the full Flex runtime. Its explicit dependency on the shared
generation-table migration remains in the composed inventory. Removing this
trigger on rollback preserves the shared table and other owners' triggers.
Forum's attached-field runtime integration is unchanged.
