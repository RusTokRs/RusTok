// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice or license header.

/// The shop preview category directory (`STOREFRONT_SHOP_CATEGORIES_QUERY`
/// with `shopPreview: true`) and the owner-order-preserving card walk from
/// web's `catalog/shop-categories.ts`:
///
/// - A category id normalizes exactly like web's `parsePricingUuid`
///   (trim, lowercase, `urn:uuid:`/braced/32-hex forms, canonical
///   lowercase UUID, non-nil).
/// - Duplicate identities and blank labels invalidate their row; missing
///   parents and malformed rows never turn into inferred roots or child
///   links.
/// - The card walk keeps the owner directory's order under the root and
///   child limits; a broken parent chain hides ancestors, never roots.

/// Canonical UUID admission shared by the shop directory (web's
/// `parsePricingUuid`); `null` mirrors the caught throw.
String? parseShopCategoryId(String? value) {
  if (value == null) return null;
  var normalized = value.trim().toLowerCase();
  if (normalized.startsWith('urn:uuid:')) {
    normalized = normalized.substring('urn:uuid:'.length);
  } else if (normalized.startsWith('{') && normalized.endsWith('}')) {
    normalized = normalized.substring(1, normalized.length - 1);
  }
  if (RegExp(r'^[0-9a-f]{32}$').hasMatch(normalized)) {
    normalized = '${normalized.substring(0, 8)}-${normalized.substring(8, 12)}-'
        '${normalized.substring(12, 16)}-${normalized.substring(16, 20)}-'
        '${normalized.substring(20)}';
  }
  if (!RegExp(r'^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$')
          .hasMatch(normalized) ||
      normalized == '00000000-0000-0000-0000-000000000000') {
    return null;
  }
  return normalized;
}

/// One raw `categoryOptions` row, admitted per field exactly like web's
/// `categoryRows`: non-string values degrade the same way (a missing id
/// drops the row; a malformed parent breaks the chain).
class ShopCategoryOption {
  const ShopCategoryOption({
    required this.value,
    required this.name,
    required this.label,
    required this.parentId,
    required this.parentBroken,
    required this.imageUrl,
  });

  factory ShopCategoryOption.fromJson(Map<String, dynamic> json) {
    final rawValue = json['value'];
    final rawName = json['name'];
    final rawLabel = json['label'];
    final rawParent = json['parentId'];
    final rawImage = json['imageUrl'];
    String? parentId;
    var parentBroken = false;
    if (rawParent != null) {
      final parsed =
          rawParent is String ? parseShopCategoryId(rawParent) : null;
      if (parsed == null) {
        parentBroken = true;
      } else {
        parentId = parsed;
      }
    }
    return ShopCategoryOption(
      value: rawValue is String ? rawValue : null,
      name: rawName is String ? rawName.trim() : '',
      label: rawLabel is String ? rawLabel.trim() : '',
      parentId: parentId,
      parentBroken: parentBroken,
      imageUrl: rawImage is String && rawImage.trim().isNotEmpty
          ? rawImage.trim()
          : null,
    );
  }

  /// Raw option id; `null` (non-string) drops the row in the walk.
  final String? value;
  final String name;
  final String label;

  /// Resolved parent id; `null` with [parentBroken] `false` is a root.
  final String? parentId;
  final bool parentBroken;
  final String? imageUrl;
}

class ShopCategoryLink {
  const ShopCategoryLink({
    required this.id,
    required this.label,
    required this.href,
  });

  final String id;
  final String label;
  final String href;
}

class ShopCategoryCard {
  const ShopCategoryCard({
    required this.root,
    required this.imageUrl,
    required this.children,
  });

  final ShopCategoryLink root;
  final String? imageUrl;
  final List<ShopCategoryLink> children;
}

/// Web's `ROOT_LIMIT`/`CHILD_LIMIT` on the published shop entrance grid.
const int shopCategoryRootLimit = 8;
const int shopCategoryChildLimit = 3;

class _ShopCategoryRow {
  const _ShopCategoryRow({
    required this.label,
    required this.parentId,
    required this.parentBroken,
    required this.imageUrl,
  });

  final String label;
  final String? parentId;
  final bool parentBroken;
  final String? imageUrl;
}

ShopCategoryLink _categoryLink(String catalogHref, String id, String label) =>
    ShopCategoryLink(id: id, label: label, href: '$catalogHref?category_id=$id');

/// Admits the raw directory: duplicate identities and blank labels
/// invalidate their row (`null`), everything else keeps owner order.
Map<String, _ShopCategoryRow?> _categoryRows(
  List<ShopCategoryOption> options,
) {
  final rows = <String, _ShopCategoryRow?>{};
  for (final option in options) {
    final id = option.value == null ? null : parseShopCategoryId(option.value);
    if (id == null) continue;
    final name = option.name.trim();
    final label = name.isNotEmpty ? name : option.label.trim();
    if (rows.containsKey(id) || label.isEmpty) {
      rows[id] = null;
      continue;
    }
    rows[id] = _ShopCategoryRow(
      label: label,
      parentId: option.parentId,
      parentBroken: option.parentBroken,
      imageUrl: option.imageUrl,
    );
  }
  return rows;
}

/// Walks the ancestor chain to the root; `null` means a broken chain
/// (missing row, malformed parent or a cycle) — callers must not
/// navigate through it.
List<String>? _walkCategoryAncestors(Map<String, _ShopCategoryRow?> rows, String id) {
  final visited = <String>{id};
  final ancestors = <String>[];
  var row = rows[id];
  if (row == null) return null;
  var parentId = row.parentId;
  var broken = row.parentBroken;
  while (true) {
    if (broken) return null;
    if (parentId == null) break;
    if (!visited.add(parentId)) return null;
    final ancestor = rows[parentId];
    if (ancestor == null) return null;
    ancestors.add(parentId);
    parentId = ancestor.parentId;
    broken = ancestor.parentBroken;
  }
  return ancestors.reversed.toList(growable: false);
}

/// Resolve an exact canonical category from the complete admitted
/// directory (web's `findShopCategoryLink`).
ShopCategoryLink? findShopCategoryLink(
  String catalogHref,
  List<ShopCategoryOption> options,
  String requestedId,
) {
  final id = parseShopCategoryId(requestedId);
  if (id == null) return null;
  final rows = _categoryRows(options);
  final row = rows[id];
  if (row == null || _walkCategoryAncestors(rows, id) == null) return null;
  return _categoryLink(catalogHref, id, row.label);
}

/// Preserve the owner directory's order. Missing parents, malformed rows
/// and duplicate identities never turn into inferred roots or child
/// links (web's `buildShopCategoryCards`).
List<ShopCategoryCard> buildShopCategoryCards(
  String catalogHref,
  List<ShopCategoryOption> options,
) {
  final rows = _categoryRows(options);
  final roots = <String, ShopCategoryCard>{};
  for (final entry in rows.entries) {
    final row = entry.value;
    if (row == null || row.parentBroken || row.parentId != null) continue;
    roots[entry.key] = ShopCategoryCard(
      root: _categoryLink(catalogHref, entry.key, row.label),
      imageUrl: row.imageUrl,
      children: <ShopCategoryLink>[],
    );
    if (roots.length == shopCategoryRootLimit) break;
  }
  for (final entry in rows.entries) {
    final row = entry.value;
    if (row == null || row.parentId == null) continue;
    final root = roots[row.parentId];
    if (root != null && root.children.length < shopCategoryChildLimit) {
      root.children.add(_categoryLink(catalogHref, entry.key, row.label));
    }
  }
  return roots.values.toList(growable: false);
}
