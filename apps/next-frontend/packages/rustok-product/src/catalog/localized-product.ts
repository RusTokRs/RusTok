/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import type { StorefrontProductDetail } from "../api/types";

export function storefrontProductTranslation(
  product: Pick<StorefrontProductDetail, "translations">,
  locale: string,
) {
  return product.translations.find((value) => value.locale === locale) ??
    product.translations[0];
}
