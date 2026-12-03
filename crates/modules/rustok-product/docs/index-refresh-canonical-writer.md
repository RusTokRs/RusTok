# Product Index refresh canonical writer

The Product locale and ProductVariant refresh ledgers reserve `refresh_id` for the
sealed event and downstream inbox identity. Each row retains the exact
`root_event_id`, tenant, target and owner revision.

## Causation and publication

Migration `m20261203_000051_create_product_index_refresh_causes` installs
`product_index_refresh_causes`. Product records the root event ID, tenant,
Product and optional actor when it publishes the root event and captures refresh
targets in the same transaction. A base-price mutation uses the same transaction
to record the Pricing root event and its exact ProductVariant. A missing actor
in a present cause identifies a system event.

`ProductIndexRefreshContract` extends the sealed platform event contract. The
writer compares the typed target with the immutable ledger row before it
validates the cause. A cause must match the tenant and Product. A variant-scoped
cause also requires the same variant. A wrong target returns `ContractMismatch`.
A missing or mismatched cause returns `CausationMismatch`.

The writer commits a sealed envelope through the selected
`TransactionalEventBus` inside the caller's transaction.

```text
id = correlation_id = refresh_id
causation_id = root_event_id
tenant_id = ledger tenant
actor_id = actor recorded with the root event
```

The selected writer returns the original ID on exact replay and signals
`Conflict` for different facts under the same ID. The relay commits the write
and Product cursor together. The delivery runtime handles retry and consumer
acknowledgement. Product stores causal metadata and writes no Index tables.

## Existing rows

The standalone Product daemon currently uses the Outbox profile.
Its relay may resolve a missing cause from the exact old `sys_events` envelope
while draining rows created before the migration. The normal writer with an
injected Events publisher requires Product-owned evidence. Before switching to
Iggy, finish outstanding legacy refreshes while their pinned route is active.
