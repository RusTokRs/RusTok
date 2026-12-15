# rustok-email-ports

The native consumer boundary for `email.delivery`. This package publishes
`EmailDeliveryPort`, its request and receipt, and the shared write-policy
check without linking the Email engine, SMTP, Tera, or the database. The
host supplies the provider and trusted call context; the consumer does not
construct the sender or pick a relay.

Native template authors implement `EmailTemplateProvider` using this package
only. Use a module-prefixed template ID. Return `None` for other templates
and a typed `EmailTemplateError` for an owned template that cannot be rendered;
the sender will not fall back in the latter case. The host must explicitly
attach the provider to the sender. This API does not load or enable modules.
Keep recipient data and credentials out of diagnostics; request and rendered
message debug output omits their content.

Calls require tenant identity, a deadline, and a write idempotency key. A
disabled-provider receipt is an accepted noop, not proof of delivery. The
idempotency key binds the caller's attempt; it is not a guarantee that SMTP
deduplicates a message. The caller owns durable admission and reconciliation.
