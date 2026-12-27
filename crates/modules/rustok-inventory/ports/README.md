# rustok-inventory-ports

The Rust contracts for `inventory.reservation`: availability and quantity commands,
plus durable reserve, adopt and release by reservation identity. Import the traits
and request/response types from `rustok_inventory_ports`; no Inventory runtime,
database, or event transport is required to compile a consumer.

`InventoryReturnRestockPort` handles operator-approved returns against saved Order
allocations, with exact replay per return item. Host composition selects the
embedded binding to the same stock ledger as shipment; Commerce receives only
the optional public port, not the Product reference or an owner factory.
`supports_tracked_restock` describes the selected owner's fresh-admission
capability, not a stock promise or tenant proof. A fresh tracked return requires
that capability before resolution effects; a SKU-less restock still requires
the selected owner to report exact untracked identities. An explicit no-goods
decision requires no restock port. Recovery of an already completed return
calls the selected owner irrespective of fresh-admission capability; only the
owner can resolve its original ledger identity. An absent owner is a typed
refusal, not an empty stock outcome. The port does not enable external wiring
or a separate stock authority from native shipment.

`InventoryShipmentPreparationPort` checks a saved Order/Fulfillment batch before a
carrier operation. The embedded adapter rolls back its proof probe and persists
no stock, receipt, or events. The port neither reserves stock nor replaces the
subsequent embedded movement in Fulfillment's transaction.
`InventoryShipmentTransactionPort` extends that preparation interface with
a host-supplied associated transaction type; `InventoryShipmentNativePort<T>`
is one selected shared binding. The native owner rechecks the exact prepared
batch and applies stock, provenance and Events in the borrowed Fulfillment
transaction, never opening or committing a separate transaction. A standalone
preparation capability does not authorize movement; explicit withdrawal must
fail closed. The host, not Commerce, constructs the native adapter over one
database and selected Product/Events collaborators. No wire transport or
cross-database atomicity is implied.

## Native checkout cancellation and compensation

`InventoryCheckoutCancellationTransactionPort` defines one native owner
binding (`InventoryCheckoutCancellationNativePort<T>`), using the host's
borrowed Order transaction type. The owner checks fresh tracked release
capability, verifies exact saved adoption identities and original Cart
versus Order association, releases adopted or compensating batches and
proves no remaining active allocations. Even a completed SKU-less checkout
requires that last proof from the selected owner; an absent binding cannot
manufacture an empty result. A completed Order cancellation replay remains
Order's authority. Commerce's journal checkpoints and cancellation fence,
Inventory's locked allocation/counters and Events, and Order status commit
or roll back together. No separate transaction or wire transport is implied.

New reservation integrations must use `InventoryReservationIdentityPort`.
The quantity-only commands are not idempotent and cannot operate on keyed checkout
allocations. The package does not register an external provider or authorize moving
an order between stock authorities. Hosted checkout and post-order stock writes
still use the embedded Inventory owner.

`StorefrontStockReadPort` is a read-only batch for up to 256 distinct SKUs
of one Product. The caller supplies an admitted tenant and canonical public
channel in its trusted context; only the selected Product identity provider
can prove SKU membership. Success returns one physical stock line per
requested SKU in order. A genuine zero requires a known Inventory item and
no available units in visible locations. An incomplete identity or stock
projection is unavailable, not zero. This capability does not reserve
stock or determine backorders and does not by itself install a transport.


## Selected checkout pair and public channel policy

`InventoryCheckoutPorts` carries the selected availability and durable
reservation identity capabilities as one trusted composition binding. Creating
a pair does not create a durable reservation, prove remote placement or grant
write authority; the host binds both to the same owner. The native owner factory
`in_process_inventory_checkout_ports` builds both over one stock authority,
selected Product reference and event publisher. An explicit withdrawal cannot
be reconstructed from an availability-only reader.

The pure stock-location visibility helpers are defined here. A malformed,
duplicate or noncanonical allowlist denies visibility; a valid omitted/empty
allowlist remains unrestricted. Querying actual location metadata and stock
quantities remains the Inventory owner's responsibility.
