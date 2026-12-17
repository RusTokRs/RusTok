// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'dart:convert';

/// Web's `BRAND_DIRECTORY_SEARCH_LIMIT`: the brand search travels as at
/// most 128 UTF-8 bytes of control-free text.
const BRAND_DIRECTORY_SEARCH_LIMIT = 128;

/// Mirrors web's `parseCatalogBrandId`: a canonical 36-character UUID that
/// is not the nil id, lowercased; anything else is not a routable filter.
String? parseStorefrontBrandId(String? value) {
  if (value == null ||
      value.length != 36 ||
      !RegExp(r'^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$', caseSensitive: false).hasMatch(value) ||
      value == '00000000-0000-0000-0000-000000000000') {
    return null;
  }
  return value.toLowerCase();
}

/// Mirrors web's `parseBrandDirectorySearch`: trimmed, free of C0/DEL
/// control characters and at most 128 UTF-8 bytes; anything else is ''.
String parseStorefrontBrandSearch(String? value) {
  if (value == null) return '';
  final search = value.trim();
  if (RegExp(r'[\u0000-\u001f\u007f]').hasMatch(search) ||
      utf8.encode(search).length > BRAND_DIRECTORY_SEARCH_LIMIT) {
    return '';
  }
  return search;
}

/// One directory row (`GqlStorefrontCatalogBrandOption`).
class StorefrontBrandOption {
  const StorefrontBrandOption({required this.id, required this.name});

  final String id;
  final String name;
}

/// The optional catalog brand directory; `null` hides the section — the
/// owner returns absence for a disabled brand module and web hides the
/// section on any failure (`fetch().catch(() => null)`).
class StorefrontBrandDirectory {
  const StorefrontBrandDirectory({required this.entries, required this.hasMore});

  final List<StorefrontBrandOption> entries;
  final bool hasMore;
}

/// One entry of the storefront brand directory: the public projection of
/// the owner's `brands` list (`GqlBrand`), never the authoring record.
class StorefrontBrand {
  const StorefrontBrand({
    required this.id,
    required this.slug,
    required this.name,
    this.description,
    this.websiteUrl,
    this.logoUrl,
  });

  final String id;
  final String slug;
  final String name;
  final String? description;
  final String? websiteUrl;
  final String? logoUrl;
}

/// The brand detail the storefront renders. Inactive brands read as
/// absence (`brand?.isActive ? brand : null` on web), and the products
/// read stays optional beside it.
class StorefrontBrandDetail {
  const StorefrontBrandDetail({
    required this.id,
    required this.slug,
    required this.name,
    required this.isActive,
    this.description,
    this.websiteUrl,
    this.logoUrl,
  });

  final String id;
  final String slug;
  final String name;
  final bool isActive;
  final String? description;
  final String? websiteUrl;
  final String? logoUrl;
}
