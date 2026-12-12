# Athanor ownership

[Build and operate the standalone tool](../README.md) from this directory's
parent. The viewer delegates graph projection to the pinned Athanor
application. Athanor owns project configuration, snapshots, storage,
relationships and search. The output is a local derivative of a single
snapshot. There is no registration in the RusToK module registry.

The optional library supports structural expansion, canonical chunk
publication and lexical retrieval through the public Athanor application
API. Both the report and the adapter read the same project configuration.
Before switching an existing integration, check the selected storage path
in `athanor.toml` against the existing canonical store. The adapter formerly
looked at `.athanor/config.toml`. Reconcile any project-specific settings
before publishing new data. The cutover never copies or deletes snapshots.

See the [implementation plan](implementation-plan.md) for verification.
