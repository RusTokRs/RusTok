# rustok-email-ports

The native consumer boundary for `email.delivery.v1`. This package publishes
`EmailDeliveryPort`, its request and receipt, and the shared write-policy
check without linking the Email engine, SMTP, Tera, or the database. The
host supplies the provider and trusted call context; the consumer does not
construct the sender or pick a relay.

Calls require tenant identity, a deadline, and a write idempotency key. A
disabled-provider receipt is an accepted noop, not proof of delivery. The
idempotency key binds the caller's attempt; it is not a guarantee that SMTP
deduplicates a message. The caller owns durable admission and reconciliation.
