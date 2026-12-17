// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice or license header.

import 'package:flutter/material.dart';

import 'renderer.dart';

/// The published shop-catalog marker contract (`shop-catalog-slots.ts` +
/// `shop-catalog-marker-plan.ts`): a SHOP landing publishes empty marker
/// divs and the storefront sinks live channel content into them. The
/// static-publish policy keeps those markers comment/whitespace-only, so
/// an empty marker is exactly a `div` with no element children and no
/// non-whitespace text.
const String SHOP_CATALOG_ATTRIBUTE = 'data-rustok-shop-catalog';
const String SHOP_CATALOG_CATEGORY_ATTRIBUTE = 'data-rustok-shop-category';

/// Marker values the owner's page builder emits for each slot kind.
const String shopCatalogCombinedMarker = 'v1';
const String shopCatalogCategoriesMarker = 'categories-v1';

/// Arrival marker → card count (`SHOP_NEW_PRODUCT_SLOTS`), insertion
/// ordered exactly like web's slot table.
const Map<String, int> shopNewProductSlots = <String, int>{
  'new-products-4-v1': 4,
  'new-products-v1': 8,
  'new-products-12-v1': 12,
};

/// One authored new-products arrival: the slot count plus the optional
/// authored category the arrival is scoped to.
class ShopArrival {
  const ShopArrival({required this.count, required this.categoryId});

  final int count;
  final String? categoryId;

  @override
  bool operator ==(Object other) =>
      other is ShopArrival && other.count == count && other.categoryId == categoryId;

  @override
  int get hashCode => Object.hash(count, categoryId);
}

/// `readShopArrival`: a known arrival marker plus an optional canonical
/// non-nil lowercase UUID category; anything else is not an arrival.
ShopArrival? readShopArrival(String? marker, String? category) {
  if (marker == null) return null;
  final count = shopNewProductSlots[marker];
  if (count == null) return null;
  if (category == null || category.isEmpty) {
    return ShopArrival(count: count, categoryId: null);
  }
  if (category.length != 36 ||
      category == '00000000-0000-0000-0000-000000000000' ||
      !RegExp(r'^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$').hasMatch(category)) {
    return null;
  }
  return ShopArrival(count: count, categoryId: category);
}

/// Which marker kinds the published landing actually declares. The walk
/// mirrors web's plan reader: document order, first marker of each kind
/// wins, page-builder roots (`data-fly-page-body`,
/// `data-rustok-page-builder-storefront`) never leak their own markers,
/// and the scan stops as soon as a categories marker and an arrival have
/// both been found.
class ShopCatalogPlan {
  bool categories = false;
  bool combined = false;
  ShopArrival? arrivals;
}

bool _ignorableMarkerChild(LandingNode node) =>
    node is LandingText && node.text.trim().isEmpty;

/// A published marker div: comment/whitespace-only children only (the
/// parser drops comments, so whitespace text is the whole check).
bool isEmptyMarker(LandingElement element) =>
    element.children.every(_ignorableMarkerChild);

ShopCatalogPlan readShopCatalogPlan(List<LandingNode> nodes) {
  final plan = ShopCatalogPlan();
  final stack = <LandingNode>[...nodes.reversed];
  while (stack.isNotEmpty && !(plan.categories && plan.arrivals != null)) {
    final node = stack.removeLast();
    if (node is! LandingElement) continue;
    if (node.attributes.containsKey('data-fly-page-body') ||
        node.attributes.containsKey('data-rustok-page-builder-storefront')) {
      continue;
    }
    if (node.tag == 'div' && isEmptyMarker(node)) {
      final marker = node.attributes[SHOP_CATALOG_ATTRIBUTE];
      if (marker == shopCatalogCategoriesMarker) {
        plan.categories = true;
      } else if (marker == shopCatalogCombinedMarker) {
        plan.combined = true;
      } else {
        plan.arrivals ??= readShopArrival(
          marker,
          node.attributes[SHOP_CATALOG_CATEGORY_ATTRIBUTE],
        );
      }
    }
    for (var i = node.children.length - 1; i >= 0; i--) {
      stack.add(node.children[i]);
    }
  }
  return plan;
}

/// Live content the host sinks into a published SHOP landing (web's
/// `ShopCatalogBlocks`): the category entrances plus an arrivals block
/// factory that receives the authored arrival.
class ShopCatalogBlocks {
  const ShopCatalogBlocks({this.categories, this.newProducts});

  final Widget? categories;
  final Widget Function(ShopArrival arrival)? newProducts;
}

/// The plan-resolved slot set handed to the landing renderer (web's
/// `PublishedShopCatalogSlots`, minus the locale the mobile renderer
/// does not need).
class PublishedShopCatalogSlots {
  const PublishedShopCatalogSlots({
    required this.categories,
    required this.newProducts,
    required this.arrival,
    required this.allowCombined,
  });

  final Widget? categories;
  final Widget? newProducts;
  final ShopArrival? arrival;
  final bool allowCombined;
}

/// `catalogSlots`: a combined landing is only live when nothing more
/// specific is declared; a landing without any usable slot renders as
/// published (no substitution at all).
PublishedShopCatalogSlots? resolveShopCatalogSlots(
  ShopCatalogPlan plan,
  ShopCatalogBlocks content,
) {
  final allowCombined =
      !plan.categories && plan.arrivals == null && plan.combined;
  final categories =
      (plan.categories || allowCombined) ? content.categories : null;
  final arrival = plan.arrivals;
  final productPlan = arrival ??
      (allowCombined
          ? const ShopArrival(count: 8, categoryId: null)
          : null);
  final newProducts =
      productPlan == null ? null : content.newProducts?.call(productPlan);
  if (categories == null && newProducts == null) return null;
  return PublishedShopCatalogSlots(
    categories: categories,
    newProducts: newProducts,
    arrival: arrival,
    allowCombined: allowCombined,
  );
}
