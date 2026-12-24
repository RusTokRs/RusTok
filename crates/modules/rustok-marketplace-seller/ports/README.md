# Marketplace Seller ports

Storage-neutral Seller identity, lifecycle, membership, localized administrative
copy and event timeline DTOs and the read/command traits. A selected
`MarketplaceSellerRuntime` carries read and command adapters, optionally an
operational read. No ORM, event transport, persistence or owner implementation
is required.

`MarketplaceSellerOperationalReadPort` observes a selected tenant Seller's
operational state without administrative copy for admitted service consumers.
`MarketplaceSellerBuyerRevisionPort<Tx>` is the distinct co-located native
transaction proof used by Listing/Index: exact tenant/Seller, positive bounded
revision and operational status, with an owner fence held in the caller's
transaction. No independent database, remote lock, quote or buyer admission
is implied.

The native Seller owner retains SQL, lifecycle validation and durable receipts.
