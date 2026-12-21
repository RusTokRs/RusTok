---
id: doc://docs/research/digital-distribution-plan.md
kind: architecture_research
language: markdown
status: proposed
source_language: markdown
---

# RusToK digital distribution strategy

Start with a paid deployment for a merchant selling digital product keys.
Prove that a second merchant can buy the same service. Then connect authorized
suppliers to multiple stores through one API and test a fee per completed sale.

## From one merchant to a distribution network

```mermaid
flowchart TD
    A["First merchant · paid Digital Keys pilot"] --> B["Repeatable product · 10 paying merchants"]
    B --> C["Managed cloud or customer deployment"]
    C --> D["Shared distribution API"]
    S["Authorized suppliers · licenses, games, gift cards"] --> D
    D --> E["Stores and marketplaces · 100 to 1,000 active outlets"]
    E --> F["International B2B distribution"]
    B --> R["Setup, subscription and support revenue"]
    D --> T["Commission on eligible completed sales"]
    F -.-> P["Optional · payment partners and token pilot"]
    F -.-> M["Optional · marketplace for partner modules"]
```

The [Digital Keys module](../../crates/modules/rustok-digital-key/README.md)
already supports encrypted inventory, invoice intake and audited disclosure.
The [delivery plan](../../crates/modules/rustok-digital-key/docs/implementation-plan.md)
tracks merchant acceptance and native Commerce fulfillment. The customer counts,
network and prices below are hypotheses to test.

## When to expand

| Stage | What to prove before expanding |
| --- | --- |
| First merchant | Agree on a paid pilot and measure manual work and duplicate issues before rollout. Demonstrate import, scoped access, delivery recovery and reconciliation after restore with the merchant. Record actual deployment and support costs. |
| 10 paying merchants | Sell the same package repeatedly. Track setup hours, monthly revenue, renewals and support cost per merchant. Offer managed hosting or customer deployment where the price covers the operating cost. |
| Supplier API | Connect two authorized suppliers and two independent stores. Reconcile each sale with its supplier, payment, stock allocation and any refund. Measure the fee retained after direct costs. |
| 100 to 1,000 active outlets | Count stores with a completed sale in the past 30 days. Track repeat purchases, fulfillment failures, refunds, disputes and margin by channel. Expand where repeat sales cover acquisition and operating costs. |
| International distribution | Pilot one additional market with contracted distribution rights and payment partners. Verify settlement, support costs and local obligations before wider rollout. |

## What a billion dollars would mean

Use annual platform revenue as the working target. Track merchant sales volume,
company profit and proceeds to owners separately. These examples illustrate
scale and assume steady volumes for a full year.

| Illustrative case | Calculation | Annual platform revenue |
| --- | --- | ---: |
| Subscriptions | 100 paying customers × $1,000 monthly × 12 | $1.2 million |
| Distribution | $1 billion in eligible sales × 1% commission | $10 million |
| Distribution at target scale | $100 billion in eligible sales × 1% commission | $1 billion |

Count each eligible sale once after cancellations and refunds. Track one-time
setup fees separately from recurring subscriptions. Check actual margins after
hosting, payment processing, disputes, support and customer acquisition before
projecting profit. Founder proceeds depend on ownership and distributions or
a sale of shares.

## Optional expansion

Test a partner module marketplace when merchants ask for the same integrations.
For payment demand, start with the [token payments pilot](./token-payments-plan.md)
on an existing test network. Evaluate RTK issuance or a separate blockchain
only if a specific customer need justifies the cost.
