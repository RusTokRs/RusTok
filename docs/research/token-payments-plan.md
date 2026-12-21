---
id: doc://docs/research/token-payments-plan.md
kind: architecture_research
language: markdown
status: proposed
source_language: markdown
---

# RusToK token payments research plan

Can a buyer pay from an external wallet and receive exactly one digital
product key, even if the shop restarts during delivery? Test that question
on an existing Ethereum-compatible test network with disposable inventory
and test tokens. The buyer keeps control of the wallet and signs the payment.

This proposal leaves the network, asset and release date open. **RTK** is a
working symbol derived from RusToK for a possible platform token. Accepting
an existing asset requires neither issuing RTK nor operating a blockchain.

## What exists today

- [Payment](../../crates/modules/rustok-payment/docs/README.md) owns payment
  attempts, provider registration and operation journals. The first design
  task is to check how a provider can report delayed settlement after checkout.
- [Digital Keys](../../DECISIONS/2026-12-09-digital-key-custody.md) stores
  product codes and issues them against approved invoices. The
  [native Commerce fulfillment work](../../crates/modules/rustok-digital-key/docs/implementation-plan.md#remaining-delivery-work)
  still includes catalog binding, stock coordination and buyer delivery.
  Keep the existing product admission guard until those prerequisites pass.

## Test network pilot

1. **Define one purchase.** Pick one test network, an existing test
   [ERC-20 token](https://eips.ethereum.org/EIPS/eip-20), one merchant and
   one test product. Specify the finality rule, quote expiry and how a transfer
   uniquely identifies a payment attempt. Test two simultaneous orders for
   the same price before choosing the matching method.
2. **Connect the buyer's wallet.** Show the network, asset, balance, amount,
   recipient and network fee before signing. Exercise approval, rejection
   and network changes in both Leptos and Next.js storefronts. Keep wallet
   private keys and recovery phrases outside RusToK.
3. **Verify settlement through Payment.** First use recorded test transfers.
   Verify the successful transaction and finalized transfer against the
   expected chain, contract, recipient, amount and attempt. Record token
   amounts in exact base units alongside the order's
   [currency and amount](../../DECISIONS/2026-10-07-canonical-money-owner.md).
   Atomically associate each transfer event with at most one payment
   across tenants. A wallet callback alone leaves the payment pending.
4. **Exercise delivery.** Once native fulfillment is available, use the
   committed paid order and stable line identity to allocate one test key.
   Retry interrupted delivery against the same allocation. Keep product
   codes out of blockchain data, logs and payment events.
5. **Reconcile exceptions.** Demonstrate recovery after a restart, duplicate
   notifications, a transfer disappearing before finality, late payment,
   cancellation and depleted stock. Route ambiguous or unmatched transfers
   to review. Follow the [Commerce cancellation flow](../../DECISIONS/2026-10-21-order-cancellation-orchestration.md)
   and track any refund separately from the original transfer.

The pilot passes when a valid transfer pays one order and delivers one
test key, replaying it creates no second allocation, and a wrong network,
contract, recipient or amount cannot trigger delivery. Record the payment,
order and allocation references so an operator can reproduce the result.

## Decisions after the pilot

- **Platform token.** Evaluate whether subscriptions, module purchases,
  marketplace settlements, loyalty rewards or developer payouts justify a
  dedicated asset. If so, define supply, issuance authority and distribution
  before testing RTK with a Solidity contract using OpenZeppelin. Evaluate
  the Alloy Ethereum client for the Rust provider separately.
- **Production.** Review independent security findings, refund and recovery
  drills, merchant key management, accounting treatment and applicable legal
  requirements before deciding whether to accept real funds or issue a token.
- **Independent network.** Revisit a Rust-based chain only if measured
  requirements justify operating consensus, validators and network upgrades.
