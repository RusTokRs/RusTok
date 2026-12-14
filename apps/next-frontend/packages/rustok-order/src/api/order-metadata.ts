/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { OrderMetadataParsed } from "./types";

function metadataObject(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function metadataText(value: unknown): string | undefined {
  return typeof value === "string" ? value.trim() || undefined : undefined;
}

export function readOrderMetadata(raw?: string | null): OrderMetadataParsed | null {
  if (!raw) return null;
  try {
    const metadata = metadataObject(JSON.parse(raw));
    if (!metadata) return null;
    const customer = metadataObject(metadata.customer);
    const shipping = metadataObject(metadata.shippingAddress);
    const contact = (key: string) => metadataText(customer?.[key]) ?? metadataText(metadata[key]);
    const destination = (key: string) => metadataText(shipping?.[key]) ?? metadataText(metadata[key]);
    return {
      customer: { fullName: contact("fullName"), email: contact("email"), phone: contact("phone") },
      shippingAddress: {
        streetAddress: destination("streetAddress"),
        city: destination("city"),
        postalCode: destination("postalCode"),
        countryCode: destination("countryCode"),
      },
      notes: metadataText(metadata.notes) ?? metadataText(shipping?.notes),
      paymentMethod: metadataText(metadata.paymentMethod),
    };
  } catch {
    return null;
  }
}
