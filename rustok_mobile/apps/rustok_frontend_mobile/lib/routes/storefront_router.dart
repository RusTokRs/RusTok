import 'package:app_graphql/app_graphql.dart';
import 'package:app_module_contracts/app_module_contracts.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:go_router/go_router.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';

import '../app_shell/storefront_context.dart';
import '../app_shell/storefront_shell_page.dart';
import '../data/storefront_catalog_repository.dart';
import '../data/storefront_checkout_repository.dart';
import '../registry/storefront_surface_registry.dart';

const homePath = '/';
const catalogPath = '/catalog';
const productsPath = '/products';
const cartPath = '/cart';
const profilePath = '/profile';
const accountPath = '/account';
const checkoutPath = '/checkout';
const blogPath = '/blog';
const searchPath = '/search';
const ordersPath = '/orders';
const storefrontModulesRootPath = '/modules';

final storefrontRouterProvider = Provider<GoRouter>((ref) => buildStorefrontRouter());

GoRouter buildStorefrontRouter({StorefrontCatalogRepository? catalogRepository,
  BlogRepository? blogRepository, SearchRepository? searchRepository,
  OrderRepository? orderRepository, AuthRepository? authRepository, StorefrontCheckoutRepository? checkoutRepository}) {
  return GoRouter(initialLocation: homePath, routes: [
    ShellRoute(
      builder: (context, state, child) => Consumer(builder: (context, ref, _) => ProviderScope(
        overrides: [
          storefrontCatalogRepositoryProvider.overrideWithValue(catalogRepository ?? ref.watch(hostStorefrontCatalogRepositoryProvider)),
          blogRepositoryProvider.overrideWithValue(blogRepository ?? ref.watch(storefrontBlogRepositoryProvider)),
          searchRepositoryProvider.overrideWithValue(searchRepository ?? ref.watch(storefrontSearchRepositoryProvider)),
          orderRepositoryProvider.overrideWithValue(orderRepository ?? ref.watch(storefrontOrderRepositoryProvider)),
          authRepositoryProvider.overrideWithValue(authRepository ?? ref.watch(storefrontAuthRepositoryProvider)),
          storefrontCheckoutRepositoryProvider.overrideWithValue(checkoutRepository ?? ref.watch(hostStorefrontCheckoutRepositoryProvider)),
        ], child: StorefrontShellPage(child: child),
      )),
      routes: [
        GoRoute(path: homePath, builder: (context, state) => const StorefrontHomePage()),
        GoRoute(path: catalogPath, redirect: (_, __) => productsPath),
        GoRoute(path: productsPath, builder: (context, state) => StorefrontCatalogScreen(onOpenCart: () => context.go(cartPath),
          onOpenProduct: (product) => context.go(storefrontProductPath(product))),
          routes: [GoRoute(path: ':slug', builder: _productPage)]),
        GoRoute(path: '/store/products/:slug', builder: _productPage),
        GoRoute(path: '/:locale/store/products/:slug', builder: _productPage),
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
        GoRoute(path: '/:locale/modules/blog', builder: (context, state) => _canonicalBlogPage(state.uri) ??
          StorefrontModuleSurfacePage(surface: storefrontSurfaceRegistry.resolve('blog'))),
        GoRoute(path: '$storefrontModulesRootPath/:routeSegment', builder: (context, state) {
          final routeSegment = state.pathParameters['routeSegment'] ?? '';
          if (routeSegment == 'blog') {
            final canonical = _canonicalBlogPage(state.uri);
            if (canonical != null) return canonical;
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
  return StorefrontProductScreen(handle: slug, id: selectors?.single ?? pathId, onBack: () => context.go(productsPath));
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

class StorefrontHomePage extends ConsumerWidget {
  const StorefrontHomePage({super.key});
  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final runtime = ref.watch(storefrontRuntimeContextProvider);
    final config = ref.watch(storefrontGraphQlConfigProvider);
    return ListView(children: [
      const ListTile(title: Text('Mobile storefront host'), subtitle: Text('Customer-facing Flutter shell aligned with the existing storefront contract.')),
      _RuntimeContextCard(runtime: runtime, graphqlEndpoint: config.httpUri),
      const _SurfaceLinkCard(title: 'Catalog', subtitle: 'Browse products through the storefront route contract.', icon: Icons.category_outlined, path: productsPath),
      const _SurfaceLinkCard(title: 'Cart', subtitle: 'Prepare checkout without admin/operator affordances.', icon: Icons.shopping_cart_outlined, path: cartPath),
      const _SurfaceLinkCard(title: 'Checkout', subtitle: 'Continue checkout with your current cart.', icon: Icons.lock_outline, path: checkoutPath),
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
  StorefrontMountedSurfaceKind.search => Icons.search,
  StorefrontMountedSurfaceKind.order => Icons.receipt_long_outlined,
  StorefrontMountedSurfaceKind.generic => Icons.extension_outlined,
};

String _labelFor(StorefrontMountedSurfaceKind kind) => switch (kind) {
  StorefrontMountedSurfaceKind.catalog => 'package',
  StorefrontMountedSurfaceKind.cart => 'package',
  StorefrontMountedSurfaceKind.blog => 'package',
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
          onOrders: () => context.go(ordersPath), onSignOut: () async {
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
      StorefrontMountedSurfaceKind.search => searchPath,
      StorefrontMountedSurfaceKind.order => ordersPath,
      StorefrontMountedSurfaceKind.generic => null,
    };
    if (path != null) return _ModuleRedirect(path: path);
    return Center(child: Text(surface.title == null ? 'Module not found' : '${surface.title} is not available on mobile.'));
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
