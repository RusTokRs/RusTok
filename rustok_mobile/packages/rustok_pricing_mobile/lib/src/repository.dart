// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

/// Public pricing reads backed by the storefront GraphQL contract.
///
/// The package mirrors the Next.js `@rustok/pricing-frontend` client
/// semantics: query normalization before any I/O, inspection-vs-quote
/// response assertions, and discovery (channels, price lists, currency
/// coverage) separated from the selected product read.
///
/// - Money arithmetic, scope completion and eligibility stay owner-owned:
///   amounts are displayed exactly as the server sends them.
/// - A partial GraphQL response with errors is a failed read, never a
///   not-found or an unpriced quote.
/// - `storefrontPricingProduct` returning `null` means the handle does not
///   resolve to a published product; it is not an error.
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

const mobilePricingCatalogQuery = r'''
query MobilePricingCatalog($locale: String, $channelId: UUID, $channelSlug: String) {
  storefrontPricingCatalog(locale: $locale, channelId: $channelId, channelSlug: $channelSlug, page: 1, perPage: 8) {
    total page perPage hasNext
    items { id title handle sellerId vendor productType createdAt publishedAt variantCount saleVariantCount currencies }
  }
  storefrontPricingChannels {
    id slug name isActive isDefault status
  }
  storefrontActivePriceLists(channelId: $channelId, channelSlug: $channelSlug) {
    id name listType channelId channelSlug ruleKind adjustmentPercent
  }
}''';

const mobilePricingProductQuery = r'''
query MobilePricingProduct($locale: String, $handle: String!, $currencyCode: String, $regionId: UUID, $priceListId: UUID, $channelId: UUID, $channelSlug: String, $quantity: Int) {
  storefrontPricingProduct(locale: $locale, handle: $handle, currencyCode: $currencyCode, regionId: $regionId, priceListId: $priceListId, channelId: $channelId, channelSlug: $channelSlug, quantity: $quantity) {
    resolutionContext { currencyCode regionId priceListId channelId channelSlug quantity }
    resolvedAt
    id
    status
    sellerId
    vendor
    productType
    publishedAt
    translations {
      locale
      title
      handle
      description
    }
    variants {
      id
      title
      sku
      prices {
        currencyCode
        amount
        compareAtAmount
        discountPercent
        onSale
      }
      effectivePrice {
        currencyCode
        amount
        compareAtAmount
        discountPercent
        onSale
        regionId
        priceListId
        channelId
        channelSlug
        minQuantity
        maxQuantity
      }
    }
  }
}''';

final pricingRepositoryProvider = Provider<PricingRepository>((ref) => throw StateError(
      'The host must provide the Pricing repository and locale.',
    ));

/// A channel the storefront can resolve prices through.
class PricingChannelOption {
  const PricingChannelOption({
    required this.id,
    required this.slug,
    required this.name,
    required this.isActive,
    required this.isDefault,
    required this.status,
  });

  final String id;
  final String slug;
  final String name;
  final bool isActive;
  final bool isDefault;
  final String status;
}

/// An active price list projection offered for the current channel scope.
class PricingPriceListOption {
  const PricingPriceListOption({
    required this.id,
    required this.name,
    required this.listType,
    this.channelId,
    this.channelSlug,
    this.ruleKind,
    this.adjustmentPercent,
  });

  final String id;
  final String name;
  final String listType;
  final String? channelId;
  final String? channelSlug;
  final String? ruleKind;
  final String? adjustmentPercent;
}

/// A base price observation for one currency; never a selling quote.
class PricingPrice {
  const PricingPrice({
    required this.currencyCode,
    required this.amount,
    this.compareAtAmount,
    this.discountPercent,
    required this.onSale,
  });

  final String currencyCode;
  final String amount;
  final String? compareAtAmount;
  final String? discountPercent;
  final bool onSale;
}

/// The owner-resolved effective price for the requested context, or `null`
/// while the product is in inspection mode.
class PricingEffectivePrice {
  const PricingEffectivePrice({
    required this.currencyCode,
    required this.amount,
    this.compareAtAmount,
    this.discountPercent,
    required this.onSale,
    this.regionId,
    this.priceListId,
    this.channelId,
    this.channelSlug,
    this.minQuantity,
    this.maxQuantity,
  });

  final String currencyCode;
  final String amount;
  final String? compareAtAmount;
  final String? discountPercent;
  final bool onSale;
  final String? regionId;
  final String? priceListId;
  final String? channelId;
  final String? channelSlug;
  final int? minQuantity;
  final int? maxQuantity;
}

class PricingVariant {
  const PricingVariant({
    required this.id,
    required this.title,
    this.sku,
    required this.prices,
    this.effectivePrice,
  });

  final String id;
  final String title;
  final String? sku;
  final List<PricingPrice> prices;
  final PricingEffectivePrice? effectivePrice;
}

class PricingProductTranslation {
  const PricingProductTranslation({
    required this.locale,
    required this.title,
    required this.handle,
    this.description,
  });

  final String locale;
  final String title;
  final String handle;
  final String? description;
}

/// The owner-resolved quote/inspection context echoed by the server.
class PricingResolutionContext {
  const PricingResolutionContext({
    required this.currencyCode,
    this.regionId,
    this.priceListId,
    this.channelId,
    this.channelSlug,
    required this.quantity,
  });

  final String currencyCode;
  final String? regionId;
  final String? priceListId;
  final String? channelId;
  final String? channelSlug;
  final int quantity;
}

class PricingProductDetail {
  const PricingProductDetail({
    this.resolutionContext,
    this.resolvedAt,
    required this.id,
    required this.status,
    this.sellerId,
    this.vendor,
    this.productType,
    this.publishedAt,
    required this.translations,
    required this.variants,
  });

  final PricingResolutionContext? resolutionContext;
  final String? resolvedAt;
  final String id;
  final String status;
  final String? sellerId;
  final String? vendor;
  final String? productType;
  final String? publishedAt;
  final List<PricingProductTranslation> translations;
  final List<PricingVariant> variants;
}

class PricingProductListItem {
  const PricingProductListItem({
    required this.id,
    required this.title,
    required this.handle,
    this.sellerId,
    this.vendor,
    this.productType,
    required this.createdAt,
    this.publishedAt,
    required this.variantCount,
    required this.saleVariantCount,
    required this.currencies,
  });

  final String id;
  final String title;
  final String handle;
  final String? sellerId;
  final String? vendor;
  final String? productType;
  final String createdAt;
  final String? publishedAt;
  final int variantCount;
  final int saleVariantCount;
  final List<String> currencies;
}

class PricingProductList {
  const PricingProductList({
    required this.items,
    required this.total,
    required this.page,
    required this.perPage,
    required this.hasNext,
  });

  final List<PricingProductListItem> items;
  final int total;
  final int page;
  final int perPage;
  final bool hasNext;
}

/// The requested price context. `currencyCode == null` means inspection:
/// no region, price list or quantity may be requested without a currency.
class PricingQuery {
  const PricingQuery({
    this.selectedHandle,
    this.currencyCode,
    this.regionId,
    this.priceListId,
    this.channelId,
    this.channelSlug,
    this.quantity,
  });

  final String? selectedHandle;
  final String? currencyCode;
  final String? regionId;
  final String? priceListId;
  final String? channelId;
  final String? channelSlug;
  final int? quantity;

  /// Replaces the selected product handle (`null` clears the selection).
  PricingQuery withSelectedHandle(String? handle) {
    return PricingQuery(
      selectedHandle: handle,
      currencyCode: currencyCode,
      regionId: regionId,
      priceListId: priceListId,
      channelId: channelId,
      channelSlug: channelSlug,
      quantity: quantity,
    );
  }

  /// A channel change supplies the owner's slug for the selected channel and
  /// clears the previously selected price list: a list is not implicitly
  /// eligible for another channel.
  PricingQuery withChannel(String? channelId, List<PricingChannelOption> channels) {
    final slug = channels
        .where((channel) => channel.id == channelId)
        .map((channel) => channel.slug)
        .firstOrNull;
    return PricingQuery(
      selectedHandle: selectedHandle,
      currencyCode: currencyCode,
      regionId: regionId,
      priceListId: null,
      channelId: channelId,
      channelSlug: slug,
      quantity: quantity,
    );
  }

  /// A changed currency clears the region (region currency is owner-
  /// constrained); an explicit blank currency also clears the price list and
  /// returns the context to inspection mode.
  PricingQuery withCurrencyCode(String currencyCode) {
    final changed = currencyCode != this.currencyCode;
    final blank = currencyCode.isEmpty;
    return PricingQuery(
      selectedHandle: selectedHandle,
      currencyCode: blank ? null : currencyCode,
      regionId: blank || changed ? null : regionId,
      priceListId: blank ? null : priceListId,
      channelId: channelId,
      channelSlug: channelSlug,
      quantity: quantity,
    );
  }

  PricingQuery withPriceListId(String? priceListId) {
    return PricingQuery(
      selectedHandle: selectedHandle,
      currencyCode: currencyCode,
      regionId: regionId,
      priceListId: priceListId,
      channelId: channelId,
      channelSlug: channelSlug,
      quantity: quantity,
    );
  }

  PricingQuery withQuantity(int quantity) {
    return PricingQuery(
      selectedHandle: selectedHandle,
      currencyCode: currencyCode,
      regionId: regionId,
      priceListId: priceListId,
      channelId: channelId,
      channelSlug: channelSlug,
      quantity: quantity,
    );
  }
}

/// One successful read: the catalog page, its channel/list discovery and the
/// selected product (which may be `null` for an unresolvable handle).
class PricingData {
  const PricingData({
    required this.products,
    required this.selectedHandle,
    required this.selectedProduct,
    required this.availableChannels,
    required this.activePriceLists,
  });

  final PricingProductList products;
  final String? selectedHandle;
  final PricingProductDetail? selectedProduct;
  final List<PricingChannelOption> availableChannels;
  final List<PricingPriceListOption> activePriceLists;
}

abstract interface class PricingRepository {
  /// Normalizes [query] (throwing [FormatException] on an invalid context),
  /// then reads discovery and the selected product like the storefront web
  /// client: one discovery call, one optional product call.
  Future<PricingData> load(PricingQuery query);
}

/// Canonical non-nil UUID admission, shared with the Next.js client.
String parsePricingUuid(String value) {
  var normalized = value.trim().toLowerCase();
  if (normalized.startsWith('urn:uuid:')) {
    normalized = normalized.substring(9);
  } else if (normalized.startsWith('{') && normalized.endsWith('}')) {
    normalized = normalized.substring(1, normalized.length - 1);
  }
  if (RegExp(r'^[0-9a-f]{32}$').hasMatch(normalized)) {
    normalized =
        '${normalized.substring(0, 8)}-${normalized.substring(8, 12)}-${normalized.substring(12, 16)}-${normalized.substring(16, 20)}-${normalized.substring(20)}';
  }
  if (!RegExp(r'^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$').hasMatch(normalized) ||
      normalized == '00000000-0000-0000-0000-000000000000') {
    throw const FormatException('A non-nil pricing/SKU UUID is required');
  }
  return normalized;
}

String? _optionalUuid(String? value) => value == null ? null : parsePricingUuid(value);

/// Client-side admission of the price context before any I/O. Omission is
/// not an explicit blank selector; malformed contexts fail closed.
PricingQuery normalizePricingQuery(PricingQuery query) {
  final currencyCode = query.currencyCode?.trim().toUpperCase();
  if (currencyCode != null && !RegExp(r'^[A-Z]{3}$').hasMatch(currencyCode)) {
    throw const FormatException('Pricing currency must be a three-letter code');
  }
  final channelSlug = query.channelSlug?.trim().toLowerCase();
  if (channelSlug != null && channelSlug.isEmpty) {
    throw const FormatException('Pricing channel must not be empty');
  }
  final quantity = query.quantity;
  if (quantity != null && (quantity < 1 || quantity > 2147483647)) {
    throw const FormatException('Pricing quantity must be a positive 32-bit integer');
  }
  final normalized = PricingQuery(
    selectedHandle: query.selectedHandle,
    currencyCode: currencyCode,
    regionId: _optionalUuid(query.regionId),
    priceListId: _optionalUuid(query.priceListId),
    channelId: _optionalUuid(query.channelId),
    channelSlug: channelSlug,
    quantity: quantity,
  );
  if (currencyCode == null &&
      (normalized.regionId != null ||
          normalized.priceListId != null ||
          query.quantity != null)) {
    throw const FormatException('A currency is required for the requested pricing context');
  }
  return normalized;
}

/// The exact variables for the product read: no currency means inspection,
/// so region/price-list/quantity are never invented for it.
PricingQuery pricingContextQuery(PricingQuery context) {
  return PricingQuery(
    selectedHandle: context.selectedHandle,
    currencyCode: context.currencyCode == null || context.currencyCode!.isEmpty
        ? null
        : context.currencyCode,
    regionId: context.regionId,
    priceListId: context.priceListId,
    channelId: context.channelId,
    channelSlug: context.channelSlug,
    quantity: (context.currencyCode == null || context.currencyCode!.isEmpty)
        ? null
        : context.quantity,
  );
}

/// Currency coverage from Pricing plus the explicit selection; an explicitly
/// requested currency is retained even when currently unpriced.
List<String> pricingCurrencies(Set<String> discovered, String? selected) {
  final currencies = <String>{...discovered};
  if (selected != null && selected.isNotEmpty) currencies.add(selected);
  final sorted = currencies.toList()..sort();
  return sorted;
}

/// The display view of one variant: the base price only ever comes from the
/// requested currency's own observation, and a missing contextual price never
/// displays a raw sale as an effective price.
({PricingPrice? basePrice, PricingEffectivePrice? effective, bool onSale}) pricingVariantView(
  PricingVariant variant,
  PricingResolutionContext? context,
) {
  final PricingPrice? basePrice;
  if (context != null && context.currencyCode.isNotEmpty) {
    basePrice = variant.prices
        .where((price) => price.currencyCode == context.currencyCode)
        .firstOrNull;
  } else {
    basePrice = variant.prices.firstOrNull;
  }
  final effective = variant.effectivePrice;
  return (
    basePrice: basePrice,
    effective: effective,
    onSale: effective?.onSale == true,
  );
}

/// RFC3339 wire time only: prose, rollover dates and missing zones are not
/// quote observations. Leap seconds (`:60`) remain valid observations.
bool validResolvedAt(String value) {
  final match = RegExp(
    r'^(\d{4})-(\d{2})-(\d{2})[Tt](\d{2}):(\d{2}):(\d{2})(?:\.\d{1,9})?(?:[Zz]|[+-](\d{2}):(\d{2}))$',
  ).firstMatch(value);
  if (match == null) return false;
  final year = int.parse(match.group(1)!);
  final month = int.parse(match.group(2)!);
  final day = int.parse(match.group(3)!);
  final hour = int.parse(match.group(4)!);
  final minute = int.parse(match.group(5)!);
  final second = int.parse(match.group(6)!);
  final leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
  const days = <int>[31, 29, 28, 31, 30, 31, 30, 31, 30, 31, 30, 31];
  if (month < 1 || month > 12) return false;
  if (day < 1 || day > days[month - 1] - (month == 2 && !leap ? 1 : 0)) return false;
  if (hour > 23 || minute > 59 || second > 60) return false;
  final offsetHour = match.group(7);
  final offsetMinute = match.group(8);
  if (offsetHour != null && int.parse(offsetHour) > 23) return false;
  if (offsetMinute != null && int.parse(offsetMinute) > 59) return false;
  return true;
}

/// Validates wire quote/inspection mode, currency, quantity, scope and
/// observation presence. Money arithmetic and completion stay owner-owned.
void assertPricingQuoteResponse(PricingProductDetail product, PricingQuery query) {
  final requested = normalizePricingQuery(query);
  final currency = requested.currencyCode;
  final context = product.resolutionContext;
  if (currency == null) {
    if (context != null ||
        product.resolvedAt != null ||
        product.variants.any((variant) => variant.effectivePrice != null)) {
      throw const FormatException('Pricing returned a quote for an inspection request');
    }
    return;
  }
  if (context == null ||
      context.currencyCode != currency ||
      context.quantity != (query.quantity ?? 1) ||
      product.resolvedAt == null ||
      !validResolvedAt(product.resolvedAt!) ||
      product.variants.any((variant) =>
          variant.effectivePrice != null &&
          variant.effectivePrice!.currencyCode != currency)) {
    throw const FormatException(
        'Pricing quote response does not match the requested currency and quantity');
  }
  if (context.regionId != (requested.regionId ?? null) ||
      context.priceListId != (requested.priceListId ?? null) ||
      (requested.channelId != null && context.channelId != requested.channelId) ||
      (requested.channelSlug != null &&
          (context.channelSlug?.toLowerCase() != requested.channelSlug))) {
    throw const FormatException('Pricing quote response does not match the requested scope');
  }
  for (final id in [context.regionId, context.priceListId, context.channelId]) {
    if (id != null && parsePricingUuid(id) != id) {
      throw const FormatException('Pricing returned a noncanonical UUID');
    }
  }
  final slug = context.channelSlug;
  if (slug != null && (slug.trim().toLowerCase() != slug)) {
    throw const FormatException('Pricing returned an empty channel');
  }
}

String _readNonEmpty(Object? value, String name) {
  if (value is! String || value.isEmpty) throw FormatException('$name is missing');
  return value;
}

String? _readOptionalString(Object? value, String name) {
  if (value == null) return null;
  if (value is! String) throw FormatException('$name is malformed');
  return value;
}

int _readInt(Object? value, String name) {
  if (value is! int) throw FormatException('$name is missing');
  return value;
}

bool _readBool(Object? value, String name) {
  if (value is! bool) throw FormatException('$name is missing');
  return value;
}

List<String> _readStringList(Object? value, String name) {
  if (value is! List<Object?>) throw FormatException('$name is malformed');
  final result = <String>[];
  for (final item in value) {
    if (item is! String || item.isEmpty) throw FormatException('$name is malformed');
    result.add(item);
  }
  return result;
}

PricingResolutionContext _readResolutionContext(Object? value) {
  if (value is! Map<String, dynamic>) {
    throw const FormatException('resolutionContext is missing');
  }
  return PricingResolutionContext(
    currencyCode: _readNonEmpty(value['currencyCode'], 'resolutionContext.currencyCode'),
    regionId: _readOptionalUuidField(value['regionId'], 'resolutionContext.regionId'),
    priceListId: _readOptionalUuidField(value['priceListId'], 'resolutionContext.priceListId'),
    channelId: _readOptionalUuidField(value['channelId'], 'resolutionContext.channelId'),
    channelSlug: _readOptionalString(value['channelSlug'], 'resolutionContext.channelSlug'),
    quantity: _readInt(value['quantity'], 'resolutionContext.quantity'),
  );
}

String? _readOptionalUuidField(Object? value, String name) {
  if (value == null) return null;
  if (value is! String) throw FormatException('$name is malformed');
  return value;
}

PricingPrice _readPrice(Map<String, dynamic> node) {
  return PricingPrice(
    currencyCode: _readNonEmpty(node['currencyCode'], 'price.currencyCode'),
    amount: _readNonEmpty(node['amount'], 'price.amount'),
    compareAtAmount: _readOptionalString(node['compareAtAmount'], 'price.compareAtAmount'),
    discountPercent: _readOptionalString(node['discountPercent'], 'price.discountPercent'),
    onSale: _readBool(node['onSale'], 'price.onSale'),
  );
}

PricingEffectivePrice _readEffectivePrice(Map<String, dynamic> node) {
  return PricingEffectivePrice(
    currencyCode: _readNonEmpty(node['currencyCode'], 'effectivePrice.currencyCode'),
    amount: _readNonEmpty(node['amount'], 'effectivePrice.amount'),
    compareAtAmount: _readOptionalString(node['compareAtAmount'], 'effectivePrice.compareAtAmount'),
    discountPercent: _readOptionalString(node['discountPercent'], 'effectivePrice.discountPercent'),
    onSale: _readBool(node['onSale'], 'effectivePrice.onSale'),
    regionId: _readOptionalUuidField(node['regionId'], 'effectivePrice.regionId'),
    priceListId: _readOptionalUuidField(node['priceListId'], 'effectivePrice.priceListId'),
    channelId: _readOptionalUuidField(node['channelId'], 'effectivePrice.channelId'),
    channelSlug: _readOptionalString(node['channelSlug'], 'effectivePrice.channelSlug'),
    minQuantity: node['minQuantity'] is int ? node['minQuantity'] as int : null,
    maxQuantity: node['maxQuantity'] is int ? node['maxQuantity'] as int : null,
  );
}

PricingVariant _readVariant(Map<String, dynamic> node) {
  final pricesRaw = node['prices'];
  if (pricesRaw is! List<Object?>) throw const FormatException('variant.prices is malformed');
  final prices = <PricingPrice>[];
  for (final price in pricesRaw) {
    if (price is! Map<String, dynamic>) throw const FormatException('variant.prices is malformed');
    prices.add(_readPrice(price));
  }
  final effectiveRaw = node['effectivePrice'];
  if (effectiveRaw != null && effectiveRaw is! Map<String, dynamic>) {
    throw const FormatException('variant.effectivePrice is malformed');
  }
  return PricingVariant(
    id: _readNonEmpty(node['id'], 'variant.id'),
    title: _readNonEmpty(node['title'], 'variant.title'),
    sku: _readOptionalString(node['sku'], 'variant.sku'),
    prices: prices,
    effectivePrice: effectiveRaw == null ? null : _readEffectivePrice(effectiveRaw),
  );
}

PricingProductDetail _readProductDetail(Map<String, dynamic> node) {
  final contextRaw = node['resolutionContext'];
  if (contextRaw != null && contextRaw is! Map<String, dynamic>) {
    throw const FormatException('resolutionContext is malformed');
  }
  final translationsRaw = node['translations'];
  if (translationsRaw is! List<Object?>) {
    throw const FormatException('product.translations is malformed');
  }
  final translations = <PricingProductTranslation>[];
  for (final translation in translationsRaw) {
    if (translation is! Map<String, dynamic>) {
      throw const FormatException('product.translations is malformed');
    }
    translations.add(PricingProductTranslation(
      locale: _readNonEmpty(translation['locale'], 'translation.locale'),
      title: _readNonEmpty(translation['title'], 'translation.title'),
      handle: _readNonEmpty(translation['handle'], 'translation.handle'),
      description: _readOptionalString(translation['description'], 'translation.description'),
    ));
  }
  final variantsRaw = node['variants'];
  if (variantsRaw is! List<Object?>) throw const FormatException('product.variants is malformed');
  final variants = <PricingVariant>[];
  for (final variant in variantsRaw) {
    if (variant is! Map<String, dynamic>) throw const FormatException('product.variants is malformed');
    variants.add(_readVariant(variant));
  }
  return PricingProductDetail(
    resolutionContext: contextRaw == null ? null : _readResolutionContext(contextRaw),
    resolvedAt: _readOptionalString(node['resolvedAt'], 'resolvedAt'),
    id: _readNonEmpty(node['id'], 'product.id'),
    status: _readNonEmpty(node['status'], 'product.status'),
    sellerId: _readOptionalString(node['sellerId'], 'product.sellerId'),
    vendor: _readOptionalString(node['vendor'], 'product.vendor'),
    productType: _readOptionalString(node['productType'], 'product.productType'),
    publishedAt: _readOptionalString(node['publishedAt'], 'product.publishedAt'),
    translations: translations,
    variants: variants,
  );
}

PricingProductListItem _readCatalogItem(Map<String, dynamic> node) {
  return PricingProductListItem(
    id: _readNonEmpty(node['id'], 'item.id'),
    title: _readNonEmpty(node['title'], 'item.title'),
    handle: _readNonEmpty(node['handle'], 'item.handle'),
    sellerId: _readOptionalString(node['sellerId'], 'item.sellerId'),
    vendor: _readOptionalString(node['vendor'], 'item.vendor'),
    productType: _readOptionalString(node['productType'], 'item.productType'),
    createdAt: _readNonEmpty(node['createdAt'], 'item.createdAt'),
    publishedAt: _readOptionalString(node['publishedAt'], 'item.publishedAt'),
    variantCount: _readInt(node['variantCount'], 'item.variantCount'),
    saleVariantCount: _readInt(node['saleVariantCount'], 'item.saleVariantCount'),
    currencies: _readStringList(node['currencies'], 'item.currencies'),
  );
}

PricingProductList _readProductList(Map<String, dynamic> node) {
  final itemsRaw = node['items'];
  if (itemsRaw is! List<Object?>) throw const FormatException('catalog.items is malformed');
  final items = <PricingProductListItem>[];
  for (final item in itemsRaw) {
    if (item is! Map<String, dynamic>) throw const FormatException('catalog.items is malformed');
    items.add(_readCatalogItem(item));
  }
  return PricingProductList(
    items: items,
    total: _readInt(node['total'], 'catalog.total'),
    page: _readInt(node['page'], 'catalog.page'),
    perPage: _readInt(node['perPage'], 'catalog.perPage'),
    hasNext: _readBool(node['hasNext'], 'catalog.hasNext'),
  );
}

PricingChannelOption _readChannel(Map<String, dynamic> node) {
  return PricingChannelOption(
    id: _readNonEmpty(node['id'], 'channel.id'),
    slug: _readNonEmpty(node['slug'], 'channel.slug'),
    name: _readNonEmpty(node['name'], 'channel.name'),
    isActive: _readBool(node['isActive'], 'channel.isActive'),
    isDefault: _readBool(node['isDefault'], 'channel.isDefault'),
    status: _readNonEmpty(node['status'], 'channel.status'),
  );
}

PricingPriceListOption _readPriceList(Map<String, dynamic> node) {
  return PricingPriceListOption(
    id: _readNonEmpty(node['id'], 'priceList.id'),
    name: _readNonEmpty(node['name'], 'priceList.name'),
    listType: _readNonEmpty(node['listType'], 'priceList.listType'),
    channelId: _readOptionalUuidField(node['channelId'], 'priceList.channelId'),
    channelSlug: _readOptionalString(node['channelSlug'], 'priceList.channelSlug'),
    ruleKind: _readOptionalString(node['ruleKind'], 'priceList.ruleKind'),
    adjustmentPercent: _readOptionalString(node['adjustmentPercent'], 'priceList.adjustmentPercent'),
  );
}

/// Server-backed repository for the storefront pricing contract.
class GraphQlPricingRepository implements PricingRepository {
  GraphQlPricingRepository({required this.client, required this.locale});

  final GraphQLClient client;
  final String locale;

  Object? _root(Map<String, dynamic>? data, String root) {
    if (data == null || !data.containsKey(root)) {
      throw FormatException('Malformed pricing response ($root)');
    }
    return data[root];
  }

  @override
  Future<PricingData> load(PricingQuery rawQuery) async {
    // No currency means inspection: region, price list and quantity are
    // never transported (or validated) as quote intent for it.
    final query = normalizePricingQuery(pricingContextQuery(rawQuery));
    final discoveryResult = await client.query(QueryOptions(
      document: gql(mobilePricingCatalogQuery),
      fetchPolicy: FetchPolicy.networkOnly,
      variables: {
        'locale': locale,
        'channelId': query.channelId,
        'channelSlug': query.channelSlug,
      },
    ));
    final discoveryException = discoveryResult.exception;
    if (discoveryException != null) throw discoveryException;
    final discoveryData = discoveryResult.data;
    final catalog = _root(discoveryData, 'storefrontPricingCatalog');
    final channelsRaw = _root(discoveryData, 'storefrontPricingChannels');
    final priceListsRaw = _root(discoveryData, 'storefrontActivePriceLists');
    if (catalog is! Map<String, dynamic>) {
      throw const FormatException('Malformed pricing response (catalog)');
    }
    if (channelsRaw is! List<Object?>) {
      throw const FormatException('Malformed pricing response (channels)');
    }
    if (priceListsRaw is! List<Object?>) {
      throw const FormatException('Malformed pricing response (price lists)');
    }
    final products = _readProductList(catalog);
    final channels = <PricingChannelOption>[];
    for (final channel in channelsRaw) {
      if (channel is! Map<String, dynamic>) {
        throw const FormatException('Malformed pricing response (channels)');
      }
      channels.add(_readChannel(channel));
    }
    final priceLists = <PricingPriceListOption>[];
    for (final list in priceListsRaw) {
      if (list is! Map<String, dynamic>) {
        throw const FormatException('Malformed pricing response (price lists)');
      }
      priceLists.add(_readPriceList(list));
    }

    final explicitHandle = query.selectedHandle?.trim();
    final selectedHandle = (explicitHandle == null || explicitHandle.isEmpty)
        ? (products.items.isEmpty ? null : products.items.first.handle)
        : explicitHandle;
    PricingProductDetail? selectedProduct;
    if (selectedHandle != null) {
      final productResult = await client.query(QueryOptions(
        document: gql(mobilePricingProductQuery),
        fetchPolicy: FetchPolicy.networkOnly,
        variables: {
          'locale': locale,
          'handle': selectedHandle,
          'currencyCode': query.currencyCode,
          'regionId': query.regionId,
          'priceListId': query.priceListId,
          'channelId': query.channelId,
          'channelSlug': query.channelSlug,
          'quantity': query.quantity,
        },
      ));
      final productException = productResult.exception;
      if (productException != null) throw productException;
      final productData = productResult.data;
      if (productData == null || !productData.containsKey('storefrontPricingProduct')) {
        throw const FormatException('Malformed pricing response (product)');
      }
      final node = productData['storefrontPricingProduct'];
      if (node != null) {
        if (node is! Map<String, dynamic>) {
          throw const FormatException('Malformed pricing response (product)');
        }
        selectedProduct = _readProductDetail(node);
        assertPricingQuoteResponse(selectedProduct, query);
      }
    }
    return PricingData(
      products: products,
      selectedHandle: selectedHandle,
      selectedProduct: selectedProduct,
      availableChannels: channels,
      activePriceLists: priceLists,
    );
  }
}
