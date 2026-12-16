import 'package:app_graphql/app_graphql.dart';
import 'package:app_module_contracts/app_module_contracts.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:go_router/go_router.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_forum_mobile/rustok_forum_mobile.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';
import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';
import 'package:rustok_pricing_mobile/rustok_pricing_mobile.dart';
import 'package:rustok_profiles_mobile/rustok_profiles_mobile.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';

import '../app_shell/storefront_context.dart';
import '../app_shell/storefront_shell_page.dart';
import '../wiring/storefront_catalog_wiring.dart';
import '../registry/storefront_surface_registry.dart';

const homePath = '/';
const catalogPath = '/catalog';
const productsPath = '/products';
const shopPath = '/shop';
const cartPath = '/cart';
const profilePath = '/profile';
const accountPath = '/account';
const checkoutPath = '/checkout';
const blogPath = '/blog';
const notificationsPath = '/notifications';
const profilesPath = '/profiles';
const pricingPath = '/pricing';
const forumPath = '/forum';
const forumCategoryPath = '$forumPath/c';
const forumTopicPath = '$forumPath/t';
const pagesPath = '/pages';
const brandsPath = '/brands';
const searchPath = '/search';
const ordersPath = '/orders';
const storefrontModulesRootPath = '/modules';

final storefrontRouterProvider = Provider<GoRouter>((ref) => buildStorefrontRouter());

GoRouter buildStorefrontRouter({StorefrontCatalogRepository? catalogRepository,
  BlogRepository? blogRepository, SearchRepository? searchRepository,
  OrderRepository? orderRepository, AuthRepository? authRepository, StorefrontCheckoutRepository? checkoutRepository,
  NotificationRepository? notificationRepository, ProfilesRepository? profilesRepository,
  PricingRepository? pricingRepository, ForumRepository? forumRepository,
  PagesRepository? pagesRepository}) {
  return GoRouter(initialLocation: homePath, routes: [
    ShellRoute(
      builder: (context, state, child) => Consumer(builder: (context, ref, _) {
        // Member cards require the storefront session (the forum owner
        // demands `forum_topics:read`), mirroring Next's `if (!token) return`.
        final authenticated = ref.watch(storefrontSessionProvider).asData?.value != null;
        return ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(catalogRepository ?? ref.watch(hostStorefrontCatalogRepositoryProvider)),
          blogRepositoryProvider.overrideWithValue(blogRepository ?? ref.watch(storefrontBlogRepositoryProvider)),
          searchRepositoryProvider.overrideWithValue(searchRepository ?? ref.watch(storefrontSearchRepositoryProvider)),
          orderRepositoryProvider.overrideWithValue(orderRepository ?? ref.watch(storefrontOrderRepositoryProvider)),
          authRepositoryProvider.overrideWithValue(authRepository ?? ref.watch(storefrontAuthRepositoryProvider)),
          storefrontCheckoutRepositoryProvider.overrideWithValue(checkoutRepository ?? ref.watch(hostStorefrontCheckoutRepositoryProvider)),
          notificationRepositoryProvider.overrideWithValue(notificationRepository ?? ref.watch(storefrontNotificationRepositoryProvider)),
          profilesRepositoryProvider.overrideWithValue(profilesRepository ?? ref.watch(storefrontProfilesRepositoryProvider)),
          pricingRepositoryProvider.overrideWithValue(pricingRepository ?? ref.watch(storefrontPricingRepositoryProvider)),
          forumRepositoryProvider.overrideWithValue(forumRepository ?? ref.watch(storefrontForumRepositoryProvider)),
          pagesRepositoryProvider.overrideWithValue(pagesRepository ?? ref.watch(storefrontPagesRepositoryProvider)),
          forumAuthenticatedProvider.overrideWithValue(authenticated),
          blogAuthenticatedProvider.overrideWithValue(authenticated),
        ], child: StorefrontShellPage(child: child),
      );
      }),
      routes: [
        GoRoute(path: homePath, builder: (context, state) => const StorefrontHomePage()),
        GoRoute(path: catalogPath, redirect: (_, __) => productsPath),
        GoRoute(path: productsPath, builder: (context, state) {
          // Web's `/products` rejects a malformed brand selector with notFound().
          final rawBrandId = state.uri.queryParameters['brand_id'];
          final brandId = rawBrandId == null ? null : parseStorefrontBrandId(rawBrandId);
          final rawCategoryId = state.uri.queryParameters['category_id'];
          final categoryId = rawCategoryId?.trim();
          if (rawBrandId != null && brandId == null) {
            return Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
              Text('Page not found', style: Theme.of(context).textTheme.headlineSmall),
              const SizedBox(height: 8),
              const Padding(padding: EdgeInsets.symmetric(horizontal: 24),
                child: Text("Sorry, the page you are looking for doesn't exist, was removed, or is temporarily unavailable.",
                  textAlign: TextAlign.center)),
              const SizedBox(height: 8),
              TextButton(onPressed: () => context.go(homePath), child: const Text('Storefront Home')),
            ]));
          }
          return StorefrontCatalogScreen(onOpenCart: () => context.go(cartPath),
            onOpenProduct: (product) => context.go(storefrontProductPath(product)),
            initialBrandId: brandId,
            initialBrandSearch: parseStorefrontBrandSearch(state.uri.queryParameters['brand_search']),
            initialCategoryId: categoryId == null || categoryId.isEmpty ? null : categoryId,
            onFilterBrand: (nextBrandId) {
              final params = Map<String, String>.from(state.uri.queryParameters);
              params.remove('page');
              if (nextBrandId == null) {
                params.remove('brand_id');
              } else {
                params['brand_id'] = nextBrandId;
              }
              context.go(params.isEmpty ? productsPath : '$productsPath?${Uri(queryParameters: params)}');
            },
            onBrandSearch: (search) {
              final params = Map<String, String>.from(state.uri.queryParameters);
              params.remove('page');
              if (search.isEmpty) {
                params.remove('brand_search');
              } else {
                params['brand_search'] = search;
              }
              context.go(params.isEmpty ? productsPath : '$productsPath?${Uri(queryParameters: params)}');
            },
            onFilterCategory: (nextCategoryId) {
              final params = Map<String, String>.from(state.uri.queryParameters);
              params.remove('page');
              if (nextCategoryId == null) {
                params.remove('category_id');
              } else {
                params['category_id'] = nextCategoryId;
              }
              context.go(params.isEmpty ? productsPath : '$productsPath?${Uri(queryParameters: params)}');
            });
        }, routes: [GoRoute(path: ':slug', builder: _productPage)]),
        GoRoute(path: '/store/products/:slug', builder: _productPage),
        GoRoute(path: '/:locale/store/products/:slug', builder: _productPage),
        GoRoute(path: shopPath, builder: (context, state) {
          final openCategory = (String categoryId) =>
              context.go('$productsPath?category_id=${Uri.encodeComponent(categoryId)}');
          final openCatalog = () => context.go(productsPath);
          final openProduct = (StorefrontProductSummary product) =>
              context.go(storefrontProductPath(product));
          return ShopScreen(
            onSearch: (query) => context.go('$searchPath?q=${Uri.encodeComponent(query)}'),
            onOpenPath: (path) => _openPagePath(context, path),
            decoration: SectionHomeDecoration(
              section: 'SHOP',
              onOpenPath: (path) => _openPagePath(context, path),
              fallback: ShopCatalogFallback(
                categories: ShopCategoriesBlock(onOpenCategory: openCategory),
                newProducts: ShopNewProductsBlock(
                  count: 8,
                  categoryId: null,
                  onOpenProduct: openProduct,
                  onViewAll: openCatalog,
                  onOpenPath: (path) => _openPagePath(context, path),
                ),
              ),
              unavailable: (onRetry) => ShopOverviewUnavailable(onRetry: onRetry),
              shopCatalog: ShopCatalogBlocks(
                categories: ShopCategoriesBlock(onOpenCategory: openCategory),
                newProducts: (arrival) => ShopNewProductsBlock(
                  count: arrival.count,
                  categoryId: arrival.categoryId,
                  onOpenProduct: openProduct,
                  onViewAll: openCatalog,
                  onOpenPath: (path) => _openPagePath(context, path),
                ),
              ),
            ),
          );
        }),
        GoRoute(path: cartPath, builder: (context, state) => StorefrontCartScreen(
          onContinueShopping: () => context.go(productsPath), onStartCheckout: () async {
          final store = ProviderScope.containerOf(context, listen: false).read(storefrontCartIdStoreProvider);
          try {
            await store.ready();
            if (!context.mounted) return;
            final cartId = store.read();
            context.go(cartId == null ? checkoutPath : '$checkoutPath?${Uri(queryParameters: {'cart_id': cartId}).query}');
          } catch (_) {
            if (context.mounted) ScaffoldMessenger.of(context).showSnackBar(const SnackBar(content: Text('Cart storage is unavailable. Retry.')));
          }
        })),
        GoRoute(path: checkoutPath, builder: (context, state) => StorefrontCheckoutIntentPage(expectedCartId: storefrontCheckoutCartReference(state.uri))),
        GoRoute(path: profilePath, redirect: (_, state) => state.uri.replace(path: accountPath).toString()),
        GoRoute(path: accountPath, builder: (context, state) => _StorefrontAccountPage(returnTo: storefrontAccountReturnPath(state.uri))),
        GoRoute(path: '$accountPath/orders', redirect: (_, __) => ordersPath),
        GoRoute(path: '$accountPath/orders/:id', redirect: (_, state) => storefrontOrderPath(state.pathParameters['id'] ?? '')),
        GoRoute(path: blogPath, builder: (context, state) => BlogScreen(onOpenPost: (slug) => _openBlog(context, slug)),
          routes: [GoRoute(path: ':slug', builder: (context, state) {
            final slug = state.pathParameters['slug'] ?? '';
            return BlogPostScreen(slug: slug, onBack: () => context.go(blogPath),
              onCanonicalSlug: (canonical) => _openBlog(context, canonical));
          })]),
        GoRoute(path: searchPath, builder: (context, state) => SearchScreen(initialQuery: storefrontSearchQuery(state.uri),
          onOpenResult: (item) => _openSearchResult(context, item),
          onOpenSuggestion: (suggestion) => _openSearchSuggestion(context, suggestion))),
        GoRoute(path: ordersPath, builder: (context, state) => OrdersScreen(surface: OrderSurface.storefront,
          onOpenOrder: (id) => context.go(storefrontOrderPath(id)),
          onSignIn: () => context.go(storefrontAccountSignInPath())), routes: [
          GoRoute(path: ':id', builder: (context, state) => OrderScreen(surface: OrderSurface.storefront,
            id: state.pathParameters['id'] ?? '', onBack: () => context.go(ordersPath),
            onSignIn: () => context.go(storefrontAccountSignInPath(orderId: state.pathParameters['id'])))),
        ]),
        GoRoute(path: notificationsPath, builder: (context, state) => NotificationsScreen(
          onOpenGroup: (groupKey) => context.go('$notificationsPath/${Uri.encodeComponent(groupKey)}'),
          onSignIn: () => context.go(storefrontAccountSignInPath())), routes: [
          GoRoute(path: ':groupKey', builder: (context, state) {
            final groupKey = state.pathParameters['groupKey'] ?? '';
            if (groupKey.isEmpty) return const Center(child: Text('Invalid notification group'));
            return NotificationGroupScreen(groupKey: groupKey,
              onBack: () => context.go(notificationsPath),
              onOpenRoute: (route) => _openNotificationRoute(context, route),
              onSignIn: () => context.go(storefrontAccountSignInPath()));
          }),
        ]),
        GoRoute(path: profilesPath, builder: (context, state) => ProfilesScreen(
          onOpenProfile: (handle) => context.go(storefrontProfilesDetailPath(handle)),
          onBack: () => context.go(homePath))),
        GoRoute(path: '$profilesPath/:handle', builder: (context, state) {
          final handle = state.pathParameters['handle'] ?? '';
          if (handle.isEmpty) return const Center(child: Text('Invalid profile handle'));
          return ProfileScreen(handle: handle, onBack: () => context.go(profilesPath),
            onSignIn: () => context.go(storefrontAccountSignInPath()));
        }),
        GoRoute(path: pricingPath, builder: (context, state) => PricingScreen(
          onBack: () => context.go(homePath))),
        GoRoute(path: forumPath, builder: (context, state) => ForumScreen(
          onBack: () => context.go(homePath),
          onOpenCategory: (categoryId) => context.go('$forumCategoryPath/$categoryId'))),
        GoRoute(path: '$forumCategoryPath/:categoryId', builder: (context, state) {
          final categoryId = state.pathParameters['categoryId'] ?? '';
          if (categoryId.isEmpty) return const Center(child: Text('Invalid category identifier'));
          return ForumCategoryScreen(
            categoryId: categoryId,
            onBack: () => context.go(forumPath),
            onOpenTopic: (topicId) => context.go('$forumTopicPath/$topicId'),
            onCreateTopic: () => context.go('$forumCategoryPath/$categoryId/new'));
        }),
        GoRoute(path: '$forumCategoryPath/:categoryId/new', builder: (context, state) {
          final categoryId = state.pathParameters['categoryId'] ?? '';
          if (categoryId.isEmpty) return const Center(child: Text('Invalid category identifier'));
          return ForumNewTopicScreen(
            categoryId: categoryId,
            onBack: () => context.go('$forumCategoryPath/$categoryId'),
            onSignIn: () => context.go(storefrontAccountSignInPath()),
            onCreated: (topicId) => context.go('$forumTopicPath/$topicId'));
        }),
        GoRoute(path: '$forumTopicPath/:topicId', builder: (context, state) {
          final topicId = state.pathParameters['topicId'] ?? '';
          if (topicId.isEmpty) return const Center(child: Text('Invalid topic identifier'));
          return ForumTopicScreen(
            topicId: topicId,
            onBack: () => context.go(forumPath),
            onReply: (title) {
              final query = Uri(queryParameters: <String, String>{'title': title}).query;
              context.go('$forumTopicPath/$topicId/reply?$query');
            });
        }),
        GoRoute(path: '$forumTopicPath/:topicId/reply', builder: (context, state) {
          final topicId = state.pathParameters['topicId'] ?? '';
          if (topicId.isEmpty) return const Center(child: Text('Invalid topic identifier'));
          return ForumReplyScreen(
            topicId: topicId,
            topicTitle: state.uri.queryParameters['title'],
            onBack: () => context.go('$forumTopicPath/$topicId'),
            onSignIn: () => context.go(storefrontAccountSignInPath()),
            onCreated: (createdId) => context.go('$forumTopicPath/$createdId'));
        }),
        GoRoute(path: '$pagesPath/:slug', builder: (context, state) {
          final slug = state.pathParameters['slug'] ?? '';
          if (slug.isEmpty) return const Center(child: Text('Invalid page identifier'));
          return PageScreen(
            slug: slug,
            onBack: () => context.go(homePath),
            onOpenPath: (path) => _openPagePath(context, path));
        }),
        GoRoute(path: brandsPath, builder: (context, state) => BrandsScreen(
          onHome: () => context.go(homePath),
          onOpenBrand: (slug) => context.go('$brandsPath/$slug'))),
        GoRoute(path: '$brandsPath/:slug', builder: (context, state) {
          final slug = state.pathParameters['slug'] ?? '';
          if (slug.isEmpty) return const Center(child: Text('Invalid brand identifier'));
          return BrandScreen(
            slug: slug,
            onHome: () => context.go(homePath),
            onOpenDirectory: () => context.go(brandsPath),
            onOpenProduct: (product) => context.go(storefrontProductPath(product)));
        }),
        GoRoute(path: '/:locale/modules/blog', builder: (context, state) => _canonicalBlogPage(state.uri) ??
          StorefrontModuleSurfacePage(surface: storefrontSurfaceRegistry.resolve('blog'))),
        GoRoute(path: '$storefrontModulesRootPath/:routeSegment', builder: (context, state) {
          final routeSegment = state.pathParameters['routeSegment'] ?? '';
          if (routeSegment == 'blog') {
            final canonical = _canonicalBlogPage(state.uri);
            if (canonical != null) return canonical;
          }
          if (routeSegment == 'forum') {
            // Owner forum producers carry `?category=…&topic=…&reply=…`;
            // resolve them onto the mounted forum routes.
            final canonical = storefrontNotificationRoutePath(state.uri.toString());
            if (canonical != null) return _ModuleRedirect(path: canonical);
          }
          final match = storefrontSurfaceRegistry.resolve(routeSegment);
          return StorefrontModuleSurfacePage(surface: match);
        }),
      ],
    ),
  ]);
}

Widget _productPage(BuildContext context, GoRouterState state) {
  final slug = state.pathParameters['slug'] ?? '';
  final selectors = state.uri.queryParametersAll['product_id'];
  final pathId = _isUuid(slug) ? slug : null;
  if (selectors != null && (selectors.length != 1 || !_isUuid(selectors.single) ||
      (pathId != null && selectors.single.toLowerCase() != pathId.toLowerCase()))) {
    return const Center(child: Text('Invalid product identifier'));
  }
  return StorefrontProductScreen(handle: slug, id: selectors?.single ?? pathId, onBack: () => context.go(productsPath),
    onOpenBrand: (brandId) => context.go('$productsPath?brand_id=$brandId'),
    onOpenProduct: (product) => context.go(storefrontProductPath(product)));
}

Widget? _canonicalBlogPage(Uri uri) {
  final List<String>? slugs;
  try { slugs = uri.queryParametersAll['slug']; }
  on FormatException { return const Center(child: Text('Invalid article identifier')); }
  if (slugs == null) return null;
  if (slugs.length != 1) return const Center(child: Text('Invalid article identifier'));
  final path = storefrontBlogPath(slugs.single);
  return path == null ? const Center(child: Text('Invalid article identifier')) : _ModuleRedirect(path: path);
}

String? storefrontCheckoutCartReference(Uri uri) {
  final values = uri.queryParametersAll['cart_id'];
  if (values == null) return null;
  return values.length == 1 && _isUuid(values.single) ? values.single : '';
}

String storefrontOrderPath(String id) => '$ordersPath/${Uri.encodeComponent(id.trim())}';

/// Profile detail: the handle is encoded as one path segment.
String storefrontProfilesDetailPath(String handle) => '$profilesPath/${Uri.encodeComponent(handle.trim())}';

String storefrontAccountSignInPath({String? orderId}) => Uri(path: accountPath, queryParameters: {
  'return_to': orderId == null || orderId.trim().isEmpty ? ordersPath : storefrontOrderPath(orderId),
}).toString();

/// Only canonical, same-host customer Orders paths can be return targets.
String? storefrontAccountReturnPath(Uri uri) {
  if (uri.path != accountPath) return null;
  final List<String>? values;
  try { values = uri.queryParametersAll['return_to']; }
  on FormatException { return null; }
  if (values == null || values.length != 1) return null;
  final target = values.single;
  final match = RegExp(r'^/orders(?:/[A-Za-z0-9_-]+)?$').matchAsPrefix(target);
  return match != null && match.end == target.length ? target : null;
}

String? storefrontSearchQuery(Uri uri) {
  final List<String>? values;
  try { values = uri.queryParametersAll['q']; }
  on FormatException { return null; }
  if (values == null || values.length != 1) return null;
  final query = values.single.trim();
  return query.isEmpty ? null : query;
}

bool _safeRouteSegment(String value) {
  final trimmed = value.trim();
  return trimmed.isNotEmpty && trimmed != '.' && trimmed != '..' && !RegExp(r'[/\\?#\x00-\x1F\x7F-\x9F]').hasMatch(trimmed);
}

String? storefrontBlogPath(String slug) {
  final value = slug.trim();
  return _safeRouteSegment(value) ? '$blogPath/${Uri.encodeComponent(value)}' : null;
}

/// Forum producers emit `/modules/forum?category=<uuid>&topic=<uuid>&reply=<uuid>`
/// (rustok-forum `notification_source`). A topic opens its thread, a category
/// opens its feed, a bare `/modules/forum` opens the overview; a reply
/// without its topic has no mobile anchor yet and fails closed. Query
/// values are untrusted: only canonical UUIDs resolve, and an unknown
/// selector fails closed instead of guessing.
String? _forumNotificationPath(Uri uri, List<String> segments) {
  if (segments.length != 1) return null;
  String? readUuid(String key) {
    final values = uri.queryParametersAll[key];
    if (values == null) return null;
    if (values.length != 1 || !_isUuid(values.single)) return null;
    return values.single;
  }

  final topic = readUuid('topic');
  if (topic != null) return '$forumTopicPath/$topic';
  final category = readUuid('category');
  if (category != null) return '$forumCategoryPath/$category';
  if (uri.queryParameters.containsKey('reply')) return null;
  if (uri.queryParameters.isEmpty) return forumPath;
  return null;
}

/// Pages producers and in-landing links emit `/pages/<slug>`; exactly one
/// validated slug segment resolves onto the mounted page route and anything
/// else fails closed.
String? _pagesNotificationPath(Uri uri, List<String> segments) {
  if (segments.length != 2) return null;
  if (uri.queryParameters.isNotEmpty) return null;
  final slug = segments[1];
  if (!_safeRouteSegment(slug)) return null;
  return '$pagesPath/$slug';
}

/// Routes landing-link targets: the not-found actions use the storefront
/// roots, in-landing `/…` links go through the shared untrusted-path
/// resolver, and anything without a mounted route fails closed with a
/// snackbar instead of navigating blindly.
void _openPagePath(BuildContext context, String path) {
  if (path == '/') { context.go(homePath); return; }
  if (path == '/search') { context.go(searchPath); return; }
  if (path == '/products' || path.startsWith('/products?')) { context.go(path); return; }
  if (path == shopPath || path.startsWith('$shopPath?')) { context.go(path); return; }
  final target = storefrontNotificationRoutePath(path);
  if (target != null) { context.go(target); return; }
  ScaffoldMessenger.of(context).showSnackBar(const SnackBar(
    content: Text('This link has no mobile route.')));
}

void _openBlog(BuildContext context, String slug) {
  final path = storefrontBlogPath(slug);
  if (path != null) { context.go(path); return; }
  ScaffoldMessenger.of(context).showSnackBar(const SnackBar(content: Text('Invalid article identifier')));
}

void _openSearchResult(BuildContext context, SearchItem item) {
  final target = storefrontSearchResultPath(item);
  if (target != null) { context.go(target); return; }
  ScaffoldMessenger.of(context).showSnackBar(const SnackBar(content: Text('This result has no mobile route.')));
}

void _openNotificationRoute(BuildContext context, String route) {
  final target = storefrontNotificationRoutePath(route);
  if (target != null) { context.go(target); return; }
  ScaffoldMessenger.of(context).showSnackBar(const SnackBar(
    content: Text('This notification target is not available on mobile.')));
}

/// Maps an owner-provided notification route onto a mounted mobile route.
/// The route is untrusted input: only root-relative targets whose module
/// surface is mounted on mobile resolve; everything else fails closed.
String? storefrontNotificationRoutePath(String raw) {
  final value = raw.trim();
  if (value.isEmpty || !value.startsWith('/') || value.startsWith('//') || value.contains('#')) return null;
  final uri = Uri.tryParse(value);
  if (uri == null || uri.hasScheme || uri.hasAuthority || uri.hasFragment) return null;
  final segments = uri.pathSegments.toList();
  if (segments.isNotEmpty && segments.last.isEmpty) segments.removeLast();
  if (segments.isEmpty || segments.any((segment) => segment.isEmpty || segment == '.' || segment == '..')) return null;
  if (RegExp(r'^[a-z]{2,3}(?:-[A-Za-z0-9]{2,8})*$').hasMatch(segments.first)) segments.removeAt(0);
  if (segments.isNotEmpty && (segments.first == 'modules' || segments.first == 'store')) segments.removeAt(0);
  if (segments.isEmpty) return null;
  if (segments.first == 'pages') return _pagesNotificationPath(uri, segments);
  if (segments.first == 'forum') return _forumNotificationPath(uri, segments);
  final entityType = switch (segments.first) {
    'blog' => 'blog_post',
    'orders' => 'order',
    'products' => 'product',
    _ => null,
  };
  if (entityType == null) return null;
  final mapped = storefrontSearchResultPath(SearchItem(id: '', title: '', entityType: entityType, url: value));
  if (mapped != null) return mapped;
  if (segments.length == 1 && uri.queryParameters.isEmpty) {
    return switch (segments.first) {
      'blog' => blogPath,
      'orders' => ordersPath,
      'products' => productsPath,
      _ => null,
    };
  }
  return null;
}

bool _openSearchSuggestion(BuildContext context, SearchSuggestion suggestion) {
  final target = storefrontSearchSuggestionPath(suggestion);
  if (target == null) return false;
  context.go(target);
  return true;
}

bool _isUuid(String value) => RegExp(r'^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$').hasMatch(value);

String _productRoute(String slug, String? id) => '$productsPath/${Uri.encodeComponent(slug)}'
  '${id == null || !_isUuid(id) ? '' : '?${Uri(queryParameters: {'product_id': id}).query}'}';

String storefrontProductPath(StorefrontProductSummary product) {
  final handle = product.handle?.trim();
  final slug = handle == null || handle.isEmpty ? product.id : handle;
  return _productRoute(slug, product.id);
}

String? storefrontSearchSuggestionPath(SearchSuggestion suggestion) {
  if (suggestion.kind != 'document' || suggestion.entityType == null) return null;
  return storefrontSearchResultPath(SearchItem(id: suggestion.documentId ?? '', title: suggestion.text,
    entityType: suggestion.entityType!, sourceModule: suggestion.sourceModule, url: suggestion.url));
}

String? storefrontSearchResultPath(SearchItem item) {
  final raw = item.url?.trim();
  if (raw == null || raw.isEmpty) {
    return item.entityType == 'product' && (item.sourceModule == null || item.sourceModule == 'commerce') &&
      _isUuid(item.id) ? _productRoute(item.id, item.id) : null;
  }
  final uri = Uri.tryParse(raw);
  if (uri == null || !raw.startsWith('/') || raw.startsWith('//') || uri.hasScheme || uri.hasAuthority) return null;
  try {
    final segments = uri.pathSegments.toList();
    if (segments.isNotEmpty && segments.last.isEmpty) segments.removeLast();
    if (segments.any((segment) => segment.isEmpty)) return null;
    if (segments.isNotEmpty && RegExp(r'^[a-z]{2,3}(?:-[A-Za-z0-9]{2,8})*$').hasMatch(segments.first)) segments.removeAt(0);
    if (segments.isNotEmpty && (segments.first == 'store' || segments.first == 'modules')) segments.removeAt(0);
    if (segments.isEmpty) return null;
    final root = segments.first;
    if (root == 'blog' && item.entityType == 'blog_post' && (item.sourceModule == null || item.sourceModule == 'blog')) {
      if (segments.length > 2) return null;
      final selectors = uri.queryParametersAll['slug'];
      if (selectors != null && (selectors.length != 1 || selectors.single.trim().isEmpty)) return null;
      final pathSlug = segments.length == 2 ? segments[1] : null;
      if (pathSlug != null && selectors != null && pathSlug.trim() != selectors.single.trim()) return null;
      return storefrontBlogPath(pathSlug ?? selectors?.single ?? '');
    }
    if (root == 'orders' && item.entityType == 'order' && segments.length == 2) {
      return _safeRouteSegment(segments[1]) ? storefrontOrderPath(segments[1]) : null;
    }
    if (root == 'products' && item.entityType == 'product' && (item.sourceModule == null || item.sourceModule == 'commerce')) {
      if (segments.length > 2 || (segments.length == 2 && !_safeRouteSegment(segments[1]))) return null;
      final id = uri.queryParametersAll['product_id'];
      if (id != null && (id.length != 1 || !_isUuid(id.single))) return null;
      final knownId = _isUuid(item.id) ? item.id : null;
      final pathId = segments.length == 2 && _isUuid(segments[1]) ? segments[1] : null;
      if (id != null && knownId != null && id.single.toLowerCase() != knownId.toLowerCase()) return null;
      if (pathId != null && knownId != null && pathId.toLowerCase() != knownId.toLowerCase()) return null;
      if (id != null && pathId != null && id.single.toLowerCase() != pathId.toLowerCase()) return null;
      final selected = id?.single ?? pathId ?? knownId;
      if (segments.length < 2) return selected == null ? null : _productRoute(selected, selected);
      return _productRoute(segments[1], selected);
    }
  } on FormatException { return null; }
  return null;
}

class StorefrontHomePage extends ConsumerStatefulWidget {
  const StorefrontHomePage({super.key});
  @override
  ConsumerState<StorefrontHomePage> createState() => _StorefrontHomePageState();
}

class _StorefrontHomePageState extends ConsumerState<StorefrontHomePage> {
  PublishedHomePage? _home;
  bool _loading = true;

  @override
  void initState() {
    super.initState();
    // Deferred so a synchronous provider failure never calls setState during
    // mount; the read itself is optional and never fails the home.
    Future<void>.microtask(_loadHome);
  }

  /// Mirrors Next's `loadAssignedHome`: gated on the pages module, and a
  /// missing or unavailable optional landing preserves the built-in
  /// storefront home instead of an error state.
  Future<void> _loadHome() async {
    final pagesEnabled = storefrontSurfaceRegistry.entries
        .any((entry) => entry.moduleKey == 'rustok_pages');
    if (!pagesEnabled) {
      if (mounted) setState(() => _loading = false);
      return;
    }
    try {
      final home = await ref.read(pagesRepositoryProvider).home();
      if (!mounted) return;
      setState(() {
        _home = home;
        _loading = false;
      });
    } catch (_) {
      // A missing or unavailable optional landing preserves the built-in storefront home.
      if (mounted) setState(() => _loading = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_loading) {
      return const Center(
        child: Padding(padding: EdgeInsets.all(24), child: CircularProgressIndicator()),
      );
    }
    final home = _home;
    if (home != null) {
      // An assigned home renders only the landing, like Next's
      // `if (assigned) { const { landing } = assigned; ... }`.
      return ListView(key: const Key('home-landing'), padding: const EdgeInsets.all(16), children: [
        buildLandingView(
          parseLandingHtml(home.landing.html),
          onOpenPath: (path) => _openPagePath(context, path),
        ),
      ]);
    }
    final runtime = ref.watch(storefrontRuntimeContextProvider);
    final config = ref.watch(storefrontGraphQlConfigProvider);
    return ListView(children: [
      const ListTile(title: Text('Mobile storefront host'), subtitle: Text('Customer-facing Flutter shell aligned with the existing storefront contract.')),
      _RuntimeContextCard(runtime: runtime, graphqlEndpoint: config.httpUri),
      const _SurfaceLinkCard(title: 'Shop', subtitle: 'Explore the published shop landing and its category entrances.', icon: Icons.shop_outlined, path: shopPath),
      const _SurfaceLinkCard(title: 'Catalog', subtitle: 'Browse products through the storefront route contract.', icon: Icons.category_outlined, path: productsPath),
      const _SurfaceLinkCard(title: 'Cart', subtitle: 'Prepare checkout without admin/operator affordances.', icon: Icons.shopping_cart_outlined, path: cartPath),
      const _SurfaceLinkCard(title: 'Checkout', subtitle: 'Continue checkout with your current cart.', icon: Icons.lock_outline, path: checkoutPath),
      const _SurfaceLinkCard(title: 'Brands', subtitle: 'Browse the official brand directory.', icon: Icons.storefront_outlined, path: brandsPath),
      const _StorefrontModuleLinksCard(registry: storefrontSurfaceRegistry),
    ]);
  }
}

class _RuntimeContextCard extends StatelessWidget {
  const _RuntimeContextCard({required this.runtime, required this.graphqlEndpoint});
  final StorefrontRuntimeContext runtime;
  final Uri graphqlEndpoint;
  @override
  Widget build(BuildContext context) => Card(margin: const EdgeInsets.all(12), child: ListTile(
    leading: const Icon(Icons.public), title: Text('tenant: ${runtime.tenantSlug} · locale: ${runtime.locale}'),
    subtitle: Text('GraphQL: $graphqlEndpoint')));
}

class _StorefrontModuleLinksCard extends StatelessWidget {
  const _StorefrontModuleLinksCard({required this.registry});
  final StorefrontSurfaceRegistry registry;
  @override
  Widget build(BuildContext context) {
    final entries = registry.entries;
    if (entries.isEmpty) return const _SurfaceLinkCard(title: 'Storefront modules',
      subtitle: 'No generated storefront module routes are available.', icon: Icons.extension_outlined, path: storefrontModulesRootPath);
    return Card(margin: const EdgeInsets.symmetric(horizontal: 12, vertical: 6), child: Column(
      crossAxisAlignment: CrossAxisAlignment.start, children: [
        const ListTile(leading: Icon(Icons.extension_outlined), title: Text('Storefront modules'),
          subtitle: Text('Generated module routes; package entries are mounted on mobile.')),
        const Divider(height: 1),
        for (final entry in entries) _StorefrontModuleLinkTile(entry: entry,
          surfaceKind: registry.resolve(entry.routeSegment).kind),
      ]));
  }
}

class _StorefrontModuleLinkTile extends StatelessWidget {
  const _StorefrontModuleLinkTile({required this.entry, required this.surfaceKind});
  final MobileModuleEntry entry;
  final StorefrontMountedSurfaceKind surfaceKind;
  @override
  Widget build(BuildContext context) {
    final path = switch (surfaceKind) {
      StorefrontMountedSurfaceKind.catalog => productsPath,
      StorefrontMountedSurfaceKind.cart => cartPath,
      StorefrontMountedSurfaceKind.blog => blogPath,
      StorefrontMountedSurfaceKind.notifications => notificationsPath,
      StorefrontMountedSurfaceKind.profiles => profilesPath,
      StorefrontMountedSurfaceKind.pricing => pricingPath,
      StorefrontMountedSurfaceKind.forum => forumPath,
      StorefrontMountedSurfaceKind.search => searchPath,
      StorefrontMountedSurfaceKind.order => ordersPath,
      StorefrontMountedSurfaceKind.generic => '$storefrontModulesRootPath/${entry.routeSegment}',
    };
    return ListTile(leading: Icon(_iconFor(surfaceKind)), title: Text(entry.nav.title), subtitle: Text(path),
      trailing: Text(_labelFor(surfaceKind)), onTap: () => context.go(path));
  }
}

IconData _iconFor(StorefrontMountedSurfaceKind kind) => switch (kind) {
  StorefrontMountedSurfaceKind.catalog => Icons.category_outlined,
  StorefrontMountedSurfaceKind.cart => Icons.shopping_cart_outlined,
  StorefrontMountedSurfaceKind.blog => Icons.article_outlined,
  StorefrontMountedSurfaceKind.notifications => Icons.notifications_outlined,
  StorefrontMountedSurfaceKind.profiles => Icons.people_outlined,
  StorefrontMountedSurfaceKind.pricing => Icons.price_change_outlined,
  StorefrontMountedSurfaceKind.forum => Icons.forum_outlined,
  StorefrontMountedSurfaceKind.search => Icons.search,
  StorefrontMountedSurfaceKind.order => Icons.receipt_long_outlined,
  StorefrontMountedSurfaceKind.generic => Icons.extension_outlined,
};

String _labelFor(StorefrontMountedSurfaceKind kind) => switch (kind) {
  StorefrontMountedSurfaceKind.catalog => 'package',
  StorefrontMountedSurfaceKind.cart => 'package',
  StorefrontMountedSurfaceKind.blog => 'package',
  StorefrontMountedSurfaceKind.notifications => 'package',
  StorefrontMountedSurfaceKind.profiles => 'package',
  StorefrontMountedSurfaceKind.pricing => 'package',
  StorefrontMountedSurfaceKind.forum => 'package',
  StorefrontMountedSurfaceKind.search => 'package',
  StorefrontMountedSurfaceKind.order => 'package',
  StorefrontMountedSurfaceKind.generic => 'manifest',
};

class _SurfaceLinkCard extends StatelessWidget {
  const _SurfaceLinkCard({required this.title, required this.subtitle, required this.icon, required this.path});
  final String title;
  final String subtitle;
  final IconData icon;
  final String path;
  @override
  Widget build(BuildContext context) => Card(margin: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
    child: ListTile(leading: Icon(icon), title: Text(title), subtitle: Text(subtitle),
      trailing: const Icon(Icons.chevron_right), onTap: () => context.go(path)));
}

class _StorefrontAccountPage extends ConsumerWidget {
  const _StorefrontAccountPage({this.returnTo});
  final String? returnTo;
  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final session = ref.watch(storefrontSessionProvider);
    return session.when(
      data: (value) {
        if (value == null) return _signIn(context);
        final email = ref.watch(storefrontAccountEmailProvider);
        if (email.error is RefreshUnconfirmed) return _recovery(context, email.error as RefreshUnconfirmed);
        if (email.asData != null && email.asData!.value == null) return _signIn(context);
        final account = AccountScreen(email: email.asData?.value ?? 'Signed in',
          onOrders: () => context.go(ordersPath),
          onNotifications: () => context.go(notificationsPath), onSignOut: () async {
            final container = ProviderScope.containerOf(context, listen: false);
            final result = await container.read(signOutCoordinatorProvider).signOut(
              repository: container.read(authRepositoryProvider), store: container.read(storefrontAuthSessionStoreProvider), session: value);
            if (result == SignOutResult.completed) {
              try { await container.read(storefrontCartIdStoreProvider).clear(); }
              catch (_) { debugPrint('Cart storage cleanup failed'); }
            }
            container.invalidate(storefrontSessionProvider);
            container.invalidate(storefrontAccountEmailProvider);
            if (result == SignOutResult.completed) {
              container.invalidate(cartLinesProvider);
              container.invalidate(cartSummaryProvider);
            }
          });
        if (returnTo == null && !email.hasError) return account;
        return Column(children: [
          if (returnTo != null) TextButton(onPressed: () => context.go(returnTo!),
            child: Text(returnTo == ordersPath ? 'Back to orders' : 'Back to order')),
          if (email.hasError) ListTile(title: const Text('Account details are unavailable.'),
            trailing: TextButton(onPressed: () => ref.invalidate(storefrontAccountEmailProvider), child: const Text('Retry'))),
          Expanded(child: account),
        ]);
      },
      loading: () => const Center(child: CircularProgressIndicator()),
      error: (error, __) {
        if (error is RefreshUnconfirmed) return _recovery(context, error);
        return Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
          const Text('Account is unavailable'), TextButton(onPressed: () => ref.invalidate(storefrontSessionProvider), child: const Text('Retry')),
        ]));
      },
    );
  }

  Widget _recovery(BuildContext context, RefreshUnconfirmed error) {
    final target = error.session;
    return AuthSessionRecoveryView(onSignInAgain: () async {
      final container = ProviderScope.containerOf(context, listen: false);
      await discardStoredAuthSession(container.read(storefrontAuthSessionStoreProvider), expected: target);
      container.invalidate(storefrontSessionProvider);
      container.invalidate(storefrontAccountEmailProvider);
    });
  }

  Widget _signIn(BuildContext context) => SignInScreen(onSignedIn: (session) async {
    final container = ProviderScope.containerOf(context, listen: false);
    final router = GoRouter.of(context);
    await container.read(storefrontAuthSessionStoreProvider).write(session);
    container.invalidate(storefrontSessionProvider);
    container.invalidate(storefrontAccountEmailProvider);
    if (returnTo != null && context.mounted) {
      final current = router.routeInformationProvider.value.uri;
      if (current.path == accountPath && storefrontAccountReturnPath(current) == returnTo) router.go(returnTo!);
    }
  });
}

class StorefrontCheckoutIntentPage extends ConsumerWidget {
  const StorefrontCheckoutIntentPage({super.key, this.expectedCartId});
  final String? expectedCartId;
  @override
  Widget build(BuildContext context, WidgetRef ref) => ref.watch(storefrontCartIdReadyProvider).when(
    data: (_) {
      final stored = ref.read(storefrontCartIdStoreProvider).read();
      final expected = expectedCartId;
      if (stored == null && expected != null && expected.isNotEmpty) {
        return ref.watch(storefrontCheckoutRecoveryProvider(expected.toLowerCase())).when(
          data: (saved) => _screen(context, ref, saved ? expected : null),
          loading: () => const Center(child: CircularProgressIndicator()),
          error: (_, __) => _screen(context, ref, null),
        );
      }
      return _screen(context, ref, stored);
    },
    loading: () => const Center(child: CircularProgressIndicator()),
    error: (_, __) => Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
      const Text('Cart storage is unavailable'),
      TextButton(onPressed: () => ref.invalidate(storefrontCartIdReadyProvider), child: const Text('Retry')),
      TextButton(onPressed: () => context.go(cartPath), child: const Text('Back to cart')),
    ])),
  );

  Widget _screen(BuildContext context, WidgetRef ref, String? cartId) => StorefrontCheckoutScreen(
    cartId: cartId, expectedCartId: expectedCartId,
    defaultCountryCode: ref.watch(storefrontRuntimeContextProvider).locale.toLowerCase().startsWith('ru') ? 'RU' : 'US',
    locale: ref.watch(storefrontRuntimeContextProvider).locale, attemptStore: ref.watch(storefrontCheckoutAttemptStoreProvider),
    onBackToCart: () => context.go(cartPath), onContinueShopping: () => context.go(productsPath),
    onOpenOrders: () => context.go(ordersPath), onOpenOrder: (id) => context.go(storefrontOrderPath(id)),
    onConfirmed: (id) async {
      final container = ProviderScope.containerOf(context, listen: false);
      final store = container.read(storefrontCartIdStoreProvider);
      try { await store.clearIfMatches(id); }
      finally { container.invalidate(cartLinesProvider); container.invalidate(cartSummaryProvider); }
    },
  );
}

class StorefrontModuleSurfacePage extends StatelessWidget {
  const StorefrontModuleSurfacePage({super.key, required this.surface});
  final StorefrontSurfaceMatch surface;
  @override
  Widget build(BuildContext context) {
    final path = switch (surface.kind) {
      StorefrontMountedSurfaceKind.catalog => productsPath,
      StorefrontMountedSurfaceKind.cart => cartPath,
      StorefrontMountedSurfaceKind.blog => blogPath,
      StorefrontMountedSurfaceKind.notifications => notificationsPath,
      StorefrontMountedSurfaceKind.profiles => profilesPath,
      StorefrontMountedSurfaceKind.pricing => pricingPath,
      StorefrontMountedSurfaceKind.forum => forumPath,
      StorefrontMountedSurfaceKind.search => searchPath,
      StorefrontMountedSurfaceKind.order => ordersPath,
      StorefrontMountedSurfaceKind.generic => null,
    };
    if (path != null) return _ModuleRedirect(path: path);
    // A generated module without a package-mounted destination is not an
    // error: its content renders inside another surface (Pages landings, SEO
    // metadata). Say that truthfully instead of claiming it is unavailable.
    return Center(child: Text(surface.title == null
      ? 'Module not found'
      : '${surface.title} has no standalone mobile screen.'));
  }
}

class _ModuleRedirect extends StatefulWidget {
  const _ModuleRedirect({required this.path});
  final String path;
  @override
  State<_ModuleRedirect> createState() => _ModuleRedirectState();
}

class _ModuleRedirectState extends State<_ModuleRedirect> {
  @override
  void initState() { super.initState(); _redirect(widget.path); }
  @override
  void didUpdateWidget(_ModuleRedirect oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.path != widget.path) _redirect(widget.path);
  }
  void _redirect(String path) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && widget.path == path) context.go(path);
    });
  }
  @override
  Widget build(BuildContext context) => const Center(child: CircularProgressIndicator());
}
