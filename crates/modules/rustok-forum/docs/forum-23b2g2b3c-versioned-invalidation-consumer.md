# FORUM-23B2G2B3C versioned Search invalidation consumer

Status: source-ready / unvalidated; source-ready / maintainer execution pending.

This owner note records the source boundary required by the static contract. Runtime execution, compiled verification and admission remain maintainer-owned; no runtime result is claimed here.

## Source contract

The host admits PostgreSQL consumers in the `iggy` and transitional `outbox_iggy`
profiles. In both cases, the worker reads the configured Iggy group directly.
The delivery evidence for each profile is tracked separately.

- # FORUM-23B2G2B3C versioned Search invalidation consumer
- source_complete_runtime_evidence_pending
- rustok-search-forum-projection-v1
- ContractEventEnvelope.causation_id
- search_projection_inbox.event_id
- No second inbox, reconciler, projector
- forum.search_projection.contract_inbox_identity_conflict
- iggy_connector_consumer_poison_receipts
- FORUM-23B2G2B3D
