# rustok-inventory-ports

The Rust contracts for `inventory.reservation`: availability and quantity commands,
plus durable reserve, adopt and release by reservation identity. Import the traits
and request/response types from `rustok_inventory_ports`; no Inventory runtime,
database, or event transport is required to compile a consumer.

`InventoryReturnRestockPort` handles operator-approved returns against saved Order
allocations, with exact replay per return item. Commerce uses an embedded binding
to the same stock ledger as shipment. The port does not enable external wiring.

`InventoryShipmentPreparationPort` checks a saved Order/Fulfillment batch before a
carrier operation. The embedded adapter rolls back its proof probe and persists
no stock, receipt, or events. The port neither reserves stock nor replaces the
subsequent embedded movement in Fulfillment's transaction.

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
