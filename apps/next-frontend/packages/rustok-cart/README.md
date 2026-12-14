# @rustok/cart-frontend

Frontend module package for the Storefront Shopping Cart in RusToK Next.js.

## Overview

`@rustok/cart-frontend` provides client-side cart management and presentation components:
- **`CartProvider` & `useCart()`**: Reactive Cart observation, tenant/actor-scoped local references and GraphQL mutations. The host's Cart capability and auth readiness/refusal participate in the committed asynchronous scope fence, including when the same actor returns after an interruption. Unmount invalidates captured actions; it does not cancel a transmitted request.
- **`CartDrawer`**: Shows confirmed line items, a pending state during reads/writes, or an explicit disabled/restore/unconfirmed/auth error with inspection and local reset where available; it never presents an unknown Cart as empty or stale totals as current while a mutation is pending.
  The browser modal keeps the cart items and the pinned order summary separate.
  It displays the owner's decimal strings without re-rounding, and removing the
  last unit is an explicit Remove action rather than a decrement.
- **`CartTrigger`**: Floating or inline control with a confirmed, pending or unknown count; it is disabled when the capability is off.
- **`CheckoutView`**: Does not present or start checkout while Cart is disabled, restoring, updating or unconfirmed. It does not fence or cancel a checkout already transmitted; see its remaining limitations below.
  Checkout does not collect payment details or send a fabricated method in metadata.
  If Payment is enabled, the receipt reports the owner's payment state without
  claiming an external card charge or a store return policy.
- Changing the delivery country is explicit. Cart resolves the country and region in
  its existing currency, clears the old delivery rates, and returns the updated owner
  snapshot before checkout can use the new country. It does not switch currency for the cart.
- Delivery choices use the exact shipping profile and seller. A platform group and seller group
  can share the same profile. Changing a rate preserves other confirmed active rates, not an
  expired selection or an ambiguous duplicate group.
- Checkout requires contact details, but only asks for a street address when the confirmed Cart
  has delivery groups. Digital-only orders do not send an empty shipping address.
- The drawer hands off the confirmed Cart ID to checkout. Next.js verifies the reference against the
  active Cart before exposing delivery or order actions. A different Cart is not silently substituted;
  the customer can reopen their current Cart and proceed again.
  Each Fulfillment delivery group uses its own owner-confirmed selection.
  Totals are the Cart snapshot, not a client estimate; completion stays
  unavailable while shipping selection or the delivery country is unresolved.

## GraphQL Contract

The package talks to backend GraphQL endpoints provided by `rustok-commerce`:
- **`storefrontCart(id: UUID!)`**: Fetch existing cart by ID.
- **`createStorefrontCart(input: CreateStorefrontCartInput!)`**: Create a new session cart.
- **`addStorefrontCartLineItem(cartId: UUID!, input: AddStorefrontCartLineItemInput!)`**: Add variant to cart.
- **`updateStorefrontCartLineItemQuantity(cartId: UUID!, lineItemId: UUID!, quantity: Int!)`**: Update item count.
- **`removeStorefrontCartLineItem(cartId: UUID!, lineItemId: UUID!)`**: Remove item from cart.

## Usage

```tsx
import { CartProvider, CartDrawer, CartTrigger } from "@rustok/cart-frontend";

export default function Layout({ children, locale, tenantSlug, auth, cartEnabled }) {
  return (
    <CartProvider locale={locale} tenantSlug={tenantSlug} enabled={cartEnabled}
      authToken={auth.token} authReady={auth.ready} authRefused={auth.refused}
      authScopeIsCurrent={auth.isCurrent}>
      {children}
      {cartEnabled && <><CartTrigger locale={locale} /><CartDrawer locale={locale} /></>}
    </CartProvider>
  );
}
```

The real host supplies these values from its shared auth and enabled-module contexts
(`src/widgets/providers/storefront-providers.tsx`); a landing must not invent them.

## Known Limitations / Pending Implementation

- A restore or inspection waits for known same-actor mutations in this JavaScript realm, including
  across provider remounts; an overlapping same-realm write also invalidates an older in-flight
  read. An unresolved persisted marker is not automatically cleared by a restore. A confirmed
  create that stopped before sending an add keeps its owner reference and clears its settled marker.
  Product supplies a synchronous selection check, so a pending create cannot continue to a line add
  after its confirmed route has changed.
- Local mutation markers are uncertainty hints, not durable server receipts, cross-tab locks or an
  exactly-once protocol. They do not synchronize already rendered providers or other tabs: an
  uncoordinated write can start and finish while a read is in flight, leaving a stale observation.
  Inspection is only a snapshot and cannot prove that a lost request has finished; an explicit local
  reset does not undo or cancel it. A failed create without a confirmed reference cannot be
  inspected. The owner reference is preserved on failed reads.
- Checkout submits with the current Cart scope and bearer. For the same tab and
  Cart reference it stores only an attempt key and request digest, not the form
  contents. After an unconfirmed reply, an unchanged explicit retry uses that
  key; a changed request is refused. This is not a cross-tab lock, a cancellation,
  or a durable client recovery flow if the tab or Cart reference is gone. Order
  status and live authorization still require owner verification.
