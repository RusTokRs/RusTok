# rustok-marketplace-payout

## Purpose

`rustok-marketplace-payout` owns seller payout scheduling and the exclusive
assignment of seller-payable ledger entries to payout batches.

## Build features

The default `server` feature supplies the runtime and includes the historical
schema. The installer selects only `migrations` to retain the journal without
linking this owner's services. This is not live removal or data deletion.

## Boundary

- Ledger state is consumed only through the selected `MarketplaceLedgerReadPort::read_seller_entries_by_ids`: one bounded lookup of the requested tenant/seller/currency IDs, without history pagination.
- Portable DTOs and selected read/command pair are published by `rustok-marketplace-payout-ports`; the owner re-exports them for compatibility.
- The module imports no ledger entities and declares no cross-module foreign keys.
- Completed receipt replay occurs before ledger provider reads.
- A ledger entry can belong to at most one payout.
- This slice schedules payouts only. It does not call a bank, payment processor,
  or transfer provider and does not mark funds as paid.

## Scheduling

The command receives an explicit set of seller-payable ledger entry IDs. Every
selected entry must:

- belong to the request tenant and seller;
- use the `seller_payable` account;
- be a credit;
- use the payout currency;
- have a positive minor-unit amount.

The payout header, item assignments, total amount, and completed command receipt
are committed atomically. A second idempotency key cannot claim entries already
assigned to another payout. Unexpected, duplicate, missing or substituted entries refuse the entire batch before receipt admission; stored receipt replay verifies the same normalized entry set without reading Ledger.

## Read projections

- read one payout with its ledger entry items;
- list bounded payouts by seller, optional currency, and optional status.

## Follow-on lifecycle

Scheduling is an exclusive assignment of ledger entry IDs, not a reservation or durable proof of available funds. An authoritative available-bucket hold must be admitted by Balance before future dispatch, not inferred from a stale projection. Provider submission, processing, paid, failed, cancellation, retries, transfer
references, and ledger settlement entries remain separate follow-on slices.

See [CRATE_API.md](CRATE_API.md) for public contracts, invariants, and capability bindings.
