# Forum schema contribution

This package owns the executable Forum migration history independently of the
Forum runtime and Leptos clients. The global installer inventory and the
runtime's migration-source interface use the same schema package. Keep names,
declarations, and historical row projections stable. Removing Forum from a
serving composition never removes previously applied migrations or drops data.
