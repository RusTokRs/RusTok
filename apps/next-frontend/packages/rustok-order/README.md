# @rustok/order-frontend

Frontend module package for Storefront Order Tracking and Customer Order History in RusToK Next.js.

## Overview

`@rustok/order-frontend` provides client-side order lookup, live lifecycle tracking, and customer order history components:
- **`OrderView`**: Full-page Order details, recorded lifecycle events, tracking details, financial amounts, line items, and recipient address.
- **`OrdersHistoryView`**: Authenticated history with owner-paginated status filters (30 orders per page), search within the shown page, and order-ID lookup. Lookup does not bypass ownership checks.

## GraphQL Contract

The package talks to backend GraphQL endpoints provided by `rustok-commerce`:
- **`storefrontOrder(id: UUID!)`**: Fetch single order by UUID.
- **`storefrontOrders(page: Int, perPage: Int, status: String)`**: Fetch paginated orders for the authenticated customer.

## Session Scope

History uses the current storefront account and tenant. A refused session or
failed read does not fall back to local order IDs. Page changes follow the
owner's `hasNext` result; changing status returns to the first page.

## Usage

```tsx
import { OrderView, OrdersHistoryView, fetchStorefrontOrder } from "@rustok/order-frontend";

// Single order tracking view
export default async function OrderPage({ params }) {
  const { id, locale } = await params;
  const order = await fetchStorefrontOrder(storefrontGraphql, id);
  return <OrderView order={order} orderId={id} locale={locale} />;
}

// Order history list
export default function AccountOrdersPage({ locale }) {
  return <OrdersHistoryView locale={locale} />;
}
```

`CheckoutReceipt` displays the confirmed Order ID, status and exact total after
checkout. The composition caller supplies the observed Payment status and
available navigation links; the receipt never claims that mail was delivered
or that order creation captured payment.

Order tracking presents milestones only when Order supplies their timestamps.
Tracking numbers and carriers come from the owner; unrecorded delivery
information is not estimated or synthesized. Displayed amounts remain the
owner's exact decimal strings.

Order detail separates the buyer contact, destination and order note. Only
recorded fields are shown: a contact or note alone does not imply shipping.
Checkout metadata is preferred per field; older flat fields are still read.
