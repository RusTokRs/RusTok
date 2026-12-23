# rustok-order-ports

Native Commerce consumers can register Order projection reads, admin lifecycle
commands and post-order commands without importing the built-in Order engine:

```rust,ignore
extensions
    .get_or_insert_with(rustok_order_ports::OrderCommerceBinding::default)
    .register_read(order_reader)
    .map_err(|error| rustok_core::Error::Validation(error.message))?;
```

Use `register_admin_commands` or `register_post_order_commands` for existing
command scopes. A second registration for the same slot is a conflict; propagate
it from the module hook. Unregistered slots retain their existing composition.
Do not select adapters that disagree on the same Order authority. Keep tenant
and actor/grant checks, deadlines, exact typed errors and durable command replay.

Registration does not certify embedded provenance or authorize the host to
replace Order/Inventory transactional paths. Local checkout compensation, stock
effects and commits stay with their current owner and transaction. This is a
trusted native registration contract, not a new remote transport.

For AI enrichment, `TenantOrderStatusReadPort` exposes only the read-only status
projection. The owner requires a current tenant-wide Order read grant and an
authenticated user. Own-row grants never admit this port. The caller's
authenticated permission snapshot narrows, but never replaces, persisted
RBAC authority. Because this port does not transport authenticated original
role scope, the admitted permission ceiling must include an explicit Order
staff capability (such as `orders:manage`); a plain `orders:read` grant
cannot be widened by a subsequent promotion or by an AI agent role label.
The live RBAC scope is checked before and after the projection. This is
not a commit-time mutation fence or the checkout execution contract.
