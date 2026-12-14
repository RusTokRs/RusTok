/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { storefrontGraphql } from "@/shared/lib/graphql";
import type {
  Cart,
  CartPricingExpectation,
  CompleteCheckoutResult,
  CompleteStorefrontCheckoutInput,
  StorefrontShippingSelectionInput,
} from "./types";

import { normalizeDeliveryCountry } from "../core";

export type CartGraphqlExecutor = typeof storefrontGraphql;

const CART_FIELDS = `
  id
  channelId
  channelSlug
  currencyCode
  subtotalAmount
  adjustmentTotal
  shippingTotal
  totalAmount
  taxTotal
  status
  email
  regionId
  countryCode
  localeCode
  selectedShippingOptionId
  lineItems {
    id
    cartId
    productId
    variantId
    sku
    title
    quantity
    unitPrice
    totalPrice
    currencyCode
    shippingProfileSlug
    sellerId
  }
  adjustments {
    id
    cartId
    lineItemId
    sourceType
    sourceId
    amount
  }
  deliveryGroups {
    shippingProfileSlug
    sellerId
    selectedShippingOptionId
    availableShippingOptions {
      id
      name
      currencyCode
      amount
      providerId
      active
    }
  }
`;

const STOREFRONT_CART_QUERY = `
  query StorefrontCart($id: UUID!) {
    storefrontCart(id: $id) {
      ${CART_FIELDS}
    }
  }
`;

const CREATE_STOREFRONT_CART_MUTATION = `
  mutation CreateStorefrontCart($input: CreateStorefrontCartInput!) {
    createStorefrontCart(input: $input) {
      cart {
        ${CART_FIELDS}
      }
    }
  }
`;

const ADD_CART_LINE_ITEM_MUTATION = `
  mutation AddStorefrontCartLineItem($cartId: UUID!, $input: AddStorefrontCartLineItemInput!) {
    addStorefrontCartLineItem(cartId: $cartId, input: $input) {
      ${CART_FIELDS}
    }
  }
`;

const UPDATE_CART_LINE_ITEM_MUTATION = `
  mutation UpdateStorefrontCartLineItem($cartId: UUID!, $lineId: UUID!, $input: UpdateStorefrontCartLineItemInput!) {
    updateStorefrontCartLineItem(cartId: $cartId, lineId: $lineId, input: $input) {
      ${CART_FIELDS}
    }
  }
`;

const REMOVE_CART_LINE_ITEM_MUTATION = `
  mutation RemoveStorefrontCartLineItem($cartId: UUID!, $lineId: UUID!) {
    removeStorefrontCartLineItem(cartId: $cartId, lineId: $lineId) {
      ${CART_FIELDS}
    }
  }
`;

function assertCartResponse(response: { errors?: readonly unknown[] }): void {
  if (response.errors?.length)
    throw new Error("Cart operation could not be confirmed");
}

export async function fetchStorefrontCart(
  graphql: CartGraphqlExecutor,
  cartId: string,
  tenantSlug?: string | null,
  token?: string | null,
): Promise<Cart | null> {
  const cleanId = cartId.trim();
  if (!cleanId) return null;

  const response = await graphql<
    {
      storefrontCart: Cart | null;
    },
    { id: string }
  >({
    query: STOREFRONT_CART_QUERY,
    variables: { id: cleanId },
    tenant: tenantSlug ?? undefined,
    token: token ?? undefined,
  });

  assertCartResponse(response);
  if (!response.data || !("storefrontCart" in response.data))
    throw new Error("Cart read is incomplete");
  return response.data.storefrontCart;
}

export async function createStorefrontCart(
  graphql: CartGraphqlExecutor,
  input: {
    currencyCode?: string;
    regionId?: string | null;
    locale?: string;
  } = {},
  tenantSlug?: string | null,
  token?: string | null,
): Promise<Cart | null> {
  try {
    const response = await graphql<
      {
        createStorefrontCart: { cart: Cart };
      },
      {
        input: {
          currencyCode?: string;
          regionId?: string | null;
          locale?: string;
        };
      }
    >({
      query: CREATE_STOREFRONT_CART_MUTATION,
      variables: {
        input: {
          currencyCode: input.currencyCode,
          regionId: input.regionId,
          locale: input.locale,
        },
      },
      tenant: tenantSlug ?? undefined,
      token: token ?? undefined,
    });

    assertCartResponse(response);
    return response.data?.createStorefrontCart.cart ?? null;
  } catch {
    return null;
  }
}

export async function addStorefrontCartLineItem(
  graphql: CartGraphqlExecutor,
  cartId: string,
  variantId: string,
  quantity: number,
  tenantSlug: string | null | undefined,
  expectedContext: CartPricingExpectation,
  token?: string | null,
  expectedProductId?: string,
): Promise<Cart | null> {
  const { locale: expectedLocale, ...pricingContext } = expectedContext;
  const response = await graphql<
    { addStorefrontCartLineItem: Cart },
    {
      cartId: string;
      input: {
        variantId: string;
        quantity: number;
        expectedProductId?: string;
        expectedContext: Omit<CartPricingExpectation, "locale">;
        expectedLocale: string;
      };
    }
  >({
    query: ADD_CART_LINE_ITEM_MUTATION,
    variables: {
      cartId,
      input: {
        variantId,
        quantity,
        expectedContext: pricingContext,
        expectedLocale,
        expectedProductId,
      },
    },
    tenant: tenantSlug ?? undefined,
    token: token ?? undefined,
  });
  assertCartResponse(response);
  return response.data?.addStorefrontCartLineItem ?? null;
}

export async function updateStorefrontCartLineItemQuantity(
  graphql: CartGraphqlExecutor,
  cartId: string,
  lineItemId: string,
  quantity: number,
  tenantSlug?: string | null,
  token?: string | null,
): Promise<Cart | null> {
  try {
    const response = await graphql<
      {
        updateStorefrontCartLineItem: Cart;
      },
      {
        cartId: string;
        lineId: string;
        input: { quantity: number };
      }
    >({
      query: UPDATE_CART_LINE_ITEM_MUTATION,
      variables: {
        cartId,
        lineId: lineItemId,
        input: { quantity },
      },
      tenant: tenantSlug ?? undefined,
      token: token ?? undefined,
    });

    assertCartResponse(response);
    return response.data?.updateStorefrontCartLineItem ?? null;
  } catch (error) {
    console.error("Failed to update cart line item quantity:", error);
    return null;
  }
}

export async function removeStorefrontCartLineItem(
  graphql: CartGraphqlExecutor,
  cartId: string,
  lineItemId: string,
  tenantSlug?: string | null,
  token?: string | null,
): Promise<Cart | null> {
  try {
    const response = await graphql<
      {
        removeStorefrontCartLineItem: Cart;
      },
      {
        cartId: string;
        lineId: string;
      }
    >({
      query: REMOVE_CART_LINE_ITEM_MUTATION,
      variables: {
        cartId,
        lineId: lineItemId,
      },
      tenant: tenantSlug ?? undefined,
      token: token ?? undefined,
    });

    assertCartResponse(response);
    return response.data?.removeStorefrontCartLineItem ?? null;
  } catch (error) {
    console.error("Failed to remove cart line item:", error);
    return null;
  }
}

const UPDATE_STOREFRONT_CART_SHIPPING_MUTATION = `
  mutation UpdateStorefrontCartShipping(
    $cartId: UUID!
    $input: UpdateStorefrontCartContextInput!
  ) {
    updateStorefrontCartContext(cartId: $cartId, input: $input) {
      cart {
        ${CART_FIELDS}
      }
    }
  }
`;

type CartContextUpdate = {
  countryCode?: string;
  regionId?: string | null;
  selectedShippingOptionId?: string | null;
  shippingSelections?: StorefrontShippingSelectionInput[];
};

async function updateStorefrontCartContext(
  graphql: CartGraphqlExecutor,
  cartId: string,
  input: CartContextUpdate,
  tenantSlug?: string | null,
  token?: string | null,
): Promise<Cart | null> {
  try {
    const response = await graphql<
      { updateStorefrontCartContext: { cart: Cart } },
      { cartId: string; input: CartContextUpdate }
    >({
      query: UPDATE_STOREFRONT_CART_SHIPPING_MUTATION,
      variables: { cartId, input },
      tenant: tenantSlug ?? undefined,
      token: token ?? undefined,
    });

    assertCartResponse(response);
    return response.data?.updateStorefrontCartContext.cart ?? null;
  } catch (error) {
    console.error("Failed to update storefront cart delivery context:", error);
    return null;
  }
}

export function updateStorefrontCartShipping(
  graphql: CartGraphqlExecutor,
  cartId: string,
  shippingOptionId: string | undefined,
  shippingSelections?: StorefrontShippingSelectionInput[],
  tenantSlug?: string | null,
  token?: string | null,
): Promise<Cart | null> {
  return updateStorefrontCartContext(graphql, cartId, {
    ...(shippingOptionId ? { selectedShippingOptionId: shippingOptionId } : {}),
    ...(shippingSelections !== undefined ? { shippingSelections } : {}),
  }, tenantSlug, token);
}

export async function updateStorefrontCartCountry(
  graphql: CartGraphqlExecutor,
  cartId: string,
  rawCountry: string,
  tenantSlug?: string | null,
  token?: string | null,
): Promise<Cart | null> {
  const countryCode = normalizeDeliveryCountry(rawCountry);
  if (!countryCode) return null;
  // Resolve region by this country and retire both the legacy and grouped rates in one write.
  const cart = await updateStorefrontCartContext(graphql, cartId, {
    countryCode, regionId: null, selectedShippingOptionId: null, shippingSelections: [],
  }, tenantSlug, token);
  return cart?.countryCode === countryCode ? cart : null;
}

const COMPLETE_STOREFRONT_CHECKOUT_MUTATION = `
  mutation CompleteStorefrontCheckout(
    $idempotencyKey: String!
    $input: CompleteStorefrontCheckoutInput!
  ) {
    completeStorefrontCheckout(
      idempotencyKey: $idempotencyKey
      input: $input
    ) {
      cart {
        ${CART_FIELDS}
      }
      order {
        id
        tenantId
        channelId
        channelSlug
        customerId
        status
        currencyCode
        subtotalAmount
        adjustmentTotal
        shippingTotal
        totalAmount
        taxTotal
        taxIncluded
        metadata
      }
      paymentCollection {
        id
        status
        currencyCode
        amount
      }
    }
  }
`;

export async function completeStorefrontCheckout(
  graphql: CartGraphqlExecutor,
  input: CompleteStorefrontCheckoutInput,
  idempotencyKey: string,
  tenantSlug?: string | null,
  token?: string | null,
): Promise<CompleteCheckoutResult | null> {
  const response = await graphql<
    { completeStorefrontCheckout: CompleteCheckoutResult },
    { idempotencyKey: string; input: CompleteStorefrontCheckoutInput }
  >({
    query: COMPLETE_STOREFRONT_CHECKOUT_MUTATION,
    variables: { idempotencyKey, input },
    tenant: tenantSlug ?? undefined,
    token: token ?? undefined,
  });

  assertCartResponse(response);
  return response.data?.completeStorefrontCheckout ?? null;
}
