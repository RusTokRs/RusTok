# Iggy Connector public contracts

Storage- and SDK-free operator control DTOs and the selected native singleton
settings contract. The platform read context admits the global settings row;
writes bind the actor and secret-owner tenant to the exact normalized update
and verify the persisted projection. The resolved password stays inside the
opaque native config; neither storage nor operator DTOs carry it. The selected
provider validates and probes the same configuration and owns bounded probe
cleanup. Singleton writes are not durable replay receipts.

## Neutral poison receipt runtime

`ConsumerPoisonReceiptPort` uses the exact group, delivery UUID, stream, topic,
partition, offset and bytes (including empty payloads). Absence is bound to
the same lookup identity; a claim includes the actual SQL-locked first
diagnostic and publisher proof, not the earlier read or current classification.
Only a fresh `Claimed` projection with the deterministic group publication ID
authorizes a broker send; a terminal recovered receipt may retain its actual
historical publication ID. Expiry never grants a second send.
The port is storage- and SDK-independent; SQL, physical-source exclusion,
owner guard and settlement CAS remain in Iggy Connector. The consumer owns
the broker send and source ACK, not the durable receipt store.

## Selected inspection and owner claim guard

`ConsumerPoisonInspectionPort` is read-only and returns a count-only
`ConsumerPoisonReceiptSummary`. Its immutable aggregate binds the requested
group even when all counts are zero. It checks state sum/overflow and expired
publishing subset; no physical receipt metadata becomes observation data.
The host selects the inspector only for the validated connector installation.

`ConsumerPoisonClaimGuard<Transaction>` borrows the existing reservation
transaction. It reads the owner-specific physical decision after the common
source fence and before neutral row locks, and returns the exact admitted
identity. No new database connection, alternate claim implementation, or
fallback can authorize a substituted admission.

## Selected global reconciliation and reverse source fence

`NeutralReceiptReconciliationPort<Transaction>` accepts the exact complete
historical tails, target/current group inventory and, for released routes,
current tails. Pristine current groups remain in the inventory; a reused
group never falls back to historical tails. The proof binds the whole
request and phase, not just a boolean. The native connector takes write
exclusion and checks complete terminal state on the caller's transaction;
this is not external broker quiescence evidence.

`ConsumerPoisonSourceFencePort<Transaction>` binds the physical group,
stream, topic, partition and offset on the existing owner transaction.
The checked returned coordinate authorizes neither a different source
nor a second transaction. The connector retains the common advisory
lock and neutral-decision lookup.

## Selected per-group receipt reconciliation

`NeutralGroupReceiptPort<Transaction>` and `NeutralGroupReceiptBinding`
define the group's inventory lock, history/pending checks and exact
physical boundary check on the borrowed transaction. The proof binds
the complete request (including a false history/pending result, and
pristine partition tails). The binding independently verifies request
identity and expected result kind. Native Iggy Connector owns every
SQL query, non-waiting write-exclusion lock and complete visibility check;
no broker or owner writes are performed by this port.
