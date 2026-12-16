import 'package:app_module_contracts/app_module_contracts.dart';

import 'storefront_mobile_manifest.g.dart' as generated;

const storefrontSurfaceRegistry = StorefrontSurfaceRegistry(generated.generatedMobileManifest);

enum StorefrontMountedSurfaceKind { catalog, cart, blog, notifications, profiles, pricing, forum, search, order, generic }

class StorefrontSurfaceRegistry {
  const StorefrontSurfaceRegistry(this.entries);
  final List<MobileModuleEntry> entries;

  StorefrontSurfaceMatch resolve(String routeSegment) {
    final normalized = normalizeStorefrontRouteSegment(routeSegment);
    for (final entry in entries) {
      if (normalizeStorefrontRouteSegment(entry.routeSegment) == normalized) {
        return StorefrontSurfaceMatch(kind: _surfaceKindFor(entry), entry: entry);
      }
    }
    return StorefrontSurfaceMatch(kind: StorefrontMountedSurfaceKind.generic,
      routeSegment: normalized.isEmpty ? null : normalized);
  }
}

class StorefrontSurfaceMatch {
  const StorefrontSurfaceMatch({required this.kind, this.entry, this.routeSegment});
  final StorefrontMountedSurfaceKind kind;
  final MobileModuleEntry? entry;
  final String? routeSegment;
  String? get title => entry?.nav.title;
  bool get mounted => kind != StorefrontMountedSurfaceKind.generic;
}

StorefrontMountedSurfaceKind _surfaceKindFor(MobileModuleEntry entry) => switch (entry.moduleKey) {
  'rustok_product' => StorefrontMountedSurfaceKind.catalog,
  'rustok_cart' => StorefrontMountedSurfaceKind.cart,
  'rustok_blog' => StorefrontMountedSurfaceKind.blog,
  'rustok_notifications' => StorefrontMountedSurfaceKind.notifications,
  'rustok_profiles' => StorefrontMountedSurfaceKind.profiles,
  'rustok_pricing' => StorefrontMountedSurfaceKind.pricing,
  'rustok_forum' => StorefrontMountedSurfaceKind.forum,
  'rustok_search' => StorefrontMountedSurfaceKind.search,
  'rustok_order' => StorefrontMountedSurfaceKind.order,
  _ => StorefrontMountedSurfaceKind.generic,
};

String normalizeStorefrontRouteSegment(String value) => value.trim().toLowerCase().replaceAll('_', '-');
