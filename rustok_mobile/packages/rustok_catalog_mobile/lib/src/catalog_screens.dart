import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'brands.dart';
import 'catalog_repository.dart';
import 'product_summary.dart';
import 'shop_categories.dart';

class StorefrontCatalogScreen extends ConsumerStatefulWidget {
  const StorefrontCatalogScreen({
    super.key,
    this.onOpenCart,
    this.onOpenProduct,
    this.initialBrandId,
    this.initialBrandSearch,
    this.initialCategoryId,
    this.onFilterBrand,
    this.onBrandSearch,
    this.onFilterCategory,
  });

  final VoidCallback? onOpenCart;
  final ValueChanged<StorefrontProductSummary>? onOpenProduct;

  /// Parsed `brand_id`/`brand_search` route query values: the catalog
  /// filters exactly like web's `/products` searchParams.
  final String? initialBrandId;
  final String? initialBrandSearch;

  /// Authored `category_id` route query: the removable chip and the
  /// category-scoped catalog read (web's `/products?category_id=`).
  final String? initialCategoryId;

  /// Host navigation for the directory: apply/clear the brand filter and
  /// rewrite the `brand_search` query parameter.
  final ValueChanged<String?>? onFilterBrand;
  final ValueChanged<String>? onBrandSearch;

  /// Host navigation to clear the authored category (`category_id` off).
  final ValueChanged<String?>? onFilterCategory;

  @override
  ConsumerState<StorefrontCatalogScreen> createState() => _StorefrontCatalogScreenState();
}

class _StorefrontCatalogScreenState extends ConsumerState<StorefrontCatalogScreen> {
  final _items = <StorefrontProductSummary>[];
  final _seen = <String>{};
  int _page = 1;
  int _request = 0;
  bool _loading = true;
  bool _hasNext = false;
  bool _loaded = false;
  Object? _error;
  StorefrontBrandDirectory? _directory;
  int _directoryRequest = 0;
  late final TextEditingController _brandSearchController;

  @override
  void initState() {
    super.initState();
    _brandSearchController = TextEditingController(text: widget.initialBrandSearch ?? '');
    _load();
    _loadDirectory();
  }

  @override
  void didUpdateWidget(StorefrontCatalogScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.initialBrandId != widget.initialBrandId) _load(refresh: true);
    if (oldWidget.initialCategoryId != widget.initialCategoryId) _load(refresh: true);
    if (oldWidget.initialBrandSearch != widget.initialBrandSearch) {
      _brandSearchController.text = widget.initialBrandSearch ?? '';
      _loadDirectory();
    }
  }

  @override
  void dispose() {
    _request++;
    _directoryRequest++;
    _brandSearchController.dispose();
    super.dispose();
  }

  /// The optional directory: a failed read hides the section exactly like
  /// web's `.catch(() => null)`, never an inline error state.
  Future<void> _loadDirectory() async {
    final request = ++_directoryRequest;
    try {
      final directory = await ref.read(storefrontCatalogRepositoryProvider)
          .brandDirectory(search: widget.initialBrandSearch ?? '');
      if (!mounted || request != _directoryRequest) return;
      setState(() => _directory = directory);
    } catch (_) {
      if (mounted && request == _directoryRequest) setState(() => _directory = null);
    }
  }

  Future<void> _load({bool refresh = false}) async {
    if (_loading && _loaded && !refresh) return;
    final request = ++_request;
    final repository = ref.read(storefrontCatalogRepositoryProvider);
    if (refresh) { _page = 1; _hasNext = false; }
    final requested = _page;
    setState(() { _loading = true; _error = null; });
    try {
      final page = widget.initialCategoryId == null
          ? await repository.catalog(page: requested, brandId: widget.initialBrandId)
          : await repository.categoryCatalog(page: requested, brandId: widget.initialBrandId, categoryId: widget.initialCategoryId);
      if (!mounted || request != _request) return;
      if (page.page != requested || page.perPage < 1 || page.total < 0 || (page.hasNext && page.items.isEmpty)) {
        throw const FormatException('Catalog pagination is invalid');
      }
      setState(() {
        if (requested == 1) { _items.clear(); _seen.clear(); }
        for (final item in page.items) { if (_seen.add(item.id.toLowerCase())) _items.add(item); }
        _loaded = true;
        _hasNext = page.hasNext && page.items.isNotEmpty;
        if (_hasNext) _page = page.page + 1;
      });
    } catch (error) {
      if (mounted && request == _request) setState(() => _error = error);
    } finally { if (mounted && request == _request) setState(() => _loading = false); }
  }

  /// Web's applied-filters chip: the brand filter is removable even while
  /// the directory section itself is hidden.
  Widget _activeBrandFilter(BuildContext context) => Align(
    alignment: Alignment.centerLeft,
    child: Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: InkWell(
        borderRadius: BorderRadius.circular(8),
        onTap: () => widget.onFilterBrand?.call(null),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          decoration: BoxDecoration(
            border: Border.all(color: Theme.of(context).colorScheme.outline),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            Text('Brand filter', style: Theme.of(context).textTheme.bodySmall),
            const SizedBox(width: 4),
            Semantics(label: 'Remove brand filter', child:
              Icon(Icons.close, size: 14, color: Theme.of(context).colorScheme.onSurfaceVariant)),
          ]),
        ),
      ),
    ),
  );

  /// The authored category chip (web's applied-filters pattern): the
  /// removable filter clears `category_id` on the host route.
  Widget _activeCategoryFilter(BuildContext context) => Align(
    alignment: Alignment.centerLeft,
    child: Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: InkWell(
        borderRadius: BorderRadius.circular(8),
        onTap: () => widget.onFilterCategory?.call(null),
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          decoration: BoxDecoration(
            border: Border.all(color: Theme.of(context).colorScheme.outline),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            Text('Category filter', style: Theme.of(context).textTheme.bodySmall),
            const SizedBox(width: 4),
            Semantics(label: 'Remove category filter', child:
              Icon(Icons.close, size: 14, color: Theme.of(context).colorScheme.onSurfaceVariant)),
          ]),
        ),
      ),
    ),
  );

  /// The catalog brand directory: search form, entries and its
  /// empty/more states with web copy verbatim.
  Widget _brandDirectorySection(BuildContext context, StorefrontBrandDirectory directory) => Card(
    margin: const EdgeInsets.only(bottom: 12),
    child: Padding(
      padding: const EdgeInsets.all(12),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Text('Brands', style: Theme.of(context).textTheme.titleSmall),
        const SizedBox(height: 8),
        Row(children: [
          Expanded(
            child: TextField(
              controller: _brandSearchController,
              maxLength: BRAND_DIRECTORY_SEARCH_LIMIT,
              decoration: const InputDecoration(
                counterText: '',
                hintText: 'Find brands',
                isDense: true,
                border: OutlineInputBorder(),
              ),
              onSubmitted: (value) => _submitBrandSearch(value),
            ),
          ),
          const SizedBox(width: 8),
          OutlinedButton(
            onPressed: () => _submitBrandSearch(_brandSearchController.text),
            child: const Text('Find brands'),
          ),
        ]),
        const SizedBox(height: 4),
        if (directory.entries.isEmpty)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: Text('No matching brands.', style: Theme.of(context).textTheme.bodySmall),
          ),
        for (final entry in directory.entries)
          InkWell(
            borderRadius: BorderRadius.circular(8),
            onTap: () => widget.onFilterBrand?.call(entry.id),
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: Align(
                alignment: Alignment.centerLeft,
                child: Text(entry.name,
                  style: TextStyle(color: Theme.of(context).colorScheme.primary)),
              ),
            ),
          ),
        if (directory.hasMore)
          Padding(
            padding: const EdgeInsets.only(top: 4),
            child: Text('More brands are available. Narrow your search to see them.',
              style: Theme.of(context).textTheme.bodySmall),
          ),
      ]),
    ),
  );

  void _submitBrandSearch(String value) {
    final search = parseStorefrontBrandSearch(value);
    _brandSearchController.text = search;
    widget.onBrandSearch?.call(search);
  }

  @override
  Widget build(BuildContext context) => RefreshIndicator(
    onRefresh: () => _load(refresh: true),
    child: ListView(physics: const AlwaysScrollableScrollPhysics(), padding: const EdgeInsets.all(16), children: [
      _CatalogHeader(onOpenCart: widget.onOpenCart),
      const SizedBox(height: 12),
      if (widget.initialCategoryId != null && widget.onFilterCategory != null) _activeCategoryFilter(context),
      if (widget.initialBrandId != null && widget.onFilterBrand != null) _activeBrandFilter(context),
      if (_directory != null) _brandDirectorySection(context, _directory!),
      if (_loading && _items.isEmpty) const _CenteredProgress(label: 'Loading catalog…'),
      if (_error != null) _StorefrontErrorView(title: 'Catalog is unavailable',
        message: 'Retry loading the catalog.', onRetry: _load),
      if (_loaded && !_loading && _error == null && _items.isEmpty)
        const _EmptyStorefrontSurface(icon: Icons.category_outlined, title: 'Catalog is empty',
          message: 'No storefront products are available yet.'),
      for (final item in _items) Padding(padding: const EdgeInsets.only(bottom: 12),
        child: _ProductCard(key: ValueKey(item.id), product: item, onOpen: widget.onOpenProduct)),
      if (_loading && _items.isNotEmpty) const _CenteredProgress(label: 'Loading catalog…'),
      if (!_loading && _error == null && _hasNext)
        TextButton(onPressed: _load, child: const Text('Load more')),
    ]),
  );
}

class StorefrontCartScreen extends ConsumerWidget {
  const StorefrontCartScreen({
    super.key,
    this.onContinueShopping,
    this.onStartCheckout,
  });

  final VoidCallback? onContinueShopping;
  final VoidCallback? onStartCheckout;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final summary = ref.watch(cartSummaryProvider);
    return summary.when(
      loading: () => const _CenteredProgress(label: 'Loading cart…'),
      error: (error, _) => _StorefrontErrorView(
        title: 'Cart is unavailable',
        message: 'Retry loading the cart.',
        onRetry: () { ref.invalidate(cartLinesProvider); ref.invalidate(cartSummaryProvider); },
      ),
      data: (summary) {
        if (summary.isEmpty) {
          return _EmptyCartSurface(onContinueShopping: onContinueShopping);
        }

        return ListView.separated(
          padding: const EdgeInsets.all(16),
          itemCount: summary.lines.length + 2,
          separatorBuilder: (_, __) => const SizedBox(height: 12),
          itemBuilder: (context, index) {
            if (index == 0) {
              return _CartHeader(
                summary: summary,
                onContinueShopping: onContinueShopping,
                onStartCheckout: onStartCheckout,
              );
            }
            if (index == 1) {
              return _CartSummaryCard(summary: summary);
            }
            return _CartLineTile(line: summary.lines[index - 2]);
          },
        );
      },
    );
  }
}

class _CatalogHeader extends StatelessWidget {
  const _CatalogHeader({this.onOpenCart});

  final VoidCallback? onOpenCart;

  @override
  Widget build(BuildContext context) {
    return Card(
      child: ListTile(
        leading: const Icon(Icons.storefront_outlined),
        title: const Text('Catalog'),
        subtitle: const Text(
          'Module-owned mobile surface mounted by the storefront host.',
        ),
        trailing: FilledButton.icon(
          onPressed: onOpenCart,
          icon: const Icon(Icons.shopping_cart_outlined),
          label: const Text('Cart'),
        ),
      ),
    );
  }
}

class _CartHeader extends StatelessWidget {
  const _CartHeader({
    required this.summary,
    this.onContinueShopping,
    this.onStartCheckout,
  });

  final StorefrontCartSummary summary;
  final VoidCallback? onContinueShopping;
  final VoidCallback? onStartCheckout;

  @override
  Widget build(BuildContext context) {
    return Card(
      child: ListTile(
        leading: const Icon(Icons.shopping_cart_outlined),
        title: const Text('Cart'),
        subtitle: const Text(
          'Customer checkout preview without admin affordances.',
        ),
        trailing: Wrap(
          spacing: 8,
          children: [
            TextButton(
              onPressed: onContinueShopping,
              child: const Text('Continue shopping'),
            ),
            FilledButton.icon(
              onPressed: summary.canStartCheckout ? onStartCheckout : null,
              icon: const Icon(Icons.lock_outline),
              label: const Text('Checkout'),
            ),
          ],
        ),
      ),
    );
  }
}

class _ProductCard extends ConsumerStatefulWidget {
  const _ProductCard({super.key, required this.product, this.onOpen});

  final StorefrontProductSummary product;
  final ValueChanged<StorefrontProductSummary>? onOpen;

  @override
  ConsumerState<_ProductCard> createState() => _ProductCardState();
}

class _ProductCardState extends ConsumerState<_ProductCard> {
  bool _busy = false;

  @override
  Widget build(BuildContext context) {
    final product = widget.product;
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    product.title,
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                ),
                if (product.badge != null) Chip(label: Text(product.badge!)),
              ],
            ),
            const SizedBox(height: 8),
            if (widget.onOpen != null) TextButton(onPressed: () => widget.onOpen!(product), child: const Text('View product')),
            Text(product.description),
            const SizedBox(height: 12),
            Row(
              children: [
                Expanded(
                  child: Text(
                    product.priceLabel,
                    style: Theme.of(context).textTheme.titleSmall,
                  ),
                ),
                FilledButton.icon(
                  onPressed: _busy ? null : product.canAddToCart ? () => _addToCart(product)
                      : widget.onOpen == null ? null : () => widget.onOpen!(product),
                  icon: _busy
                      ? const SizedBox.square(
                          dimension: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : Icon(product.canAddToCart ? Icons.add_shopping_cart_outlined : Icons.tune),
                  label: Text(
                    product.canAddToCart ? 'Add to cart' : 'Select option',
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _addToCart(StorefrontProductSummary product) async {
    setState(() => _busy = true);
    try {
      final variantId = product.variantId?.trim();
      if (variantId == null || variantId.isEmpty) {
        throw StateError('Product option is required before adding to cart.');
      }
      await ref.read(storefrontCatalogRepositoryProvider).addCartLine(
            StorefrontAddCartLineDraft(variantId: variantId),
          );
      ref.invalidate(cartLinesProvider);
      ref.invalidate(cartSummaryProvider);
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('${product.title} added to cart')),
        );
      }
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Unable to add to cart: $error')),
        );
      }
    } finally {
      if (mounted) {
        setState(() => _busy = false);
      }
    }
  }
}


class _CartSummaryCard extends StatelessWidget {
  const _CartSummaryCard({required this.summary});

  final StorefrontCartSummary summary;

  @override
  Widget build(BuildContext context) {
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Row(
          children: [
            const Icon(Icons.receipt_long_outlined),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Order summary',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  Text('${summary.totalQuantity} item(s)'),
                ],
              ),
            ),
            Text(
              summary.totalLabel,
              style: Theme.of(context).textTheme.titleSmall,
            ),
          ],
        ),
      ),
    );
  }
}

class _CartLineTile extends ConsumerStatefulWidget {
  const _CartLineTile({required this.line});

  final StorefrontCartLine line;

  @override
  ConsumerState<_CartLineTile> createState() => _CartLineTileState();
}

class _CartLineTileState extends ConsumerState<_CartLineTile> {
  bool _busy = false;

  @override
  Widget build(BuildContext context) {
    final line = widget.line;
    return Card(
      child: ListTile(
        leading: CircleAvatar(child: Text('${line.quantity}×')),
        title: Text(line.title),
        subtitle: Text('Product: ${line.productId}'),
        trailing: Wrap(
          spacing: 4,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Text(line.priceLabel),
            IconButton(
              tooltip: 'Decrease quantity',
              onPressed: _busy
                  ? null
                  : () => _updateQuantity(line, line.quantity - 1),
              icon: const Icon(Icons.remove_circle_outline),
            ),
            IconButton(
              tooltip: 'Increase quantity',
              onPressed: _busy
                  ? null
                  : () => _updateQuantity(line, line.quantity + 1),
              icon: const Icon(Icons.add_circle_outline),
            ),
            IconButton(
              tooltip: 'Remove item',
              onPressed: _busy ? null : () => _remove(line),
              icon: const Icon(Icons.delete_outline),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _updateQuantity(StorefrontCartLine line, int quantity) async {
    if (quantity <= 0) {
      await _remove(line);
      return;
    }
    setState(() => _busy = true);
    try {
      await ref.read(storefrontCatalogRepositoryProvider).updateCartLine(
            StorefrontUpdateCartLineDraft(
              lineId: line.lineId,
              quantity: quantity,
            ),
          );
      ref.invalidate(cartLinesProvider);
      ref.invalidate(cartSummaryProvider);
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Unable to update cart: $error')),
        );
      }
    } finally {
      if (mounted) {
        setState(() => _busy = false);
      }
    }
  }

  Future<void> _remove(StorefrontCartLine line) async {
    setState(() => _busy = true);
    try {
      await ref.read(storefrontCatalogRepositoryProvider).removeCartLine(
            line.lineId,
          );
      ref.invalidate(cartLinesProvider);
      ref.invalidate(cartSummaryProvider);
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Unable to remove cart item: $error')),
        );
      }
    } finally {
      if (mounted) {
        setState(() => _busy = false);
      }
    }
  }
}

class _EmptyCartSurface extends ConsumerStatefulWidget {
  const _EmptyCartSurface({this.onContinueShopping});

  final VoidCallback? onContinueShopping;

  @override
  ConsumerState<_EmptyCartSurface> createState() => _EmptyCartSurfaceState();
}

class _EmptyCartSurfaceState extends ConsumerState<_EmptyCartSurface> {
  bool _busy = false;

  @override
  Widget build(BuildContext context) {
    return _EmptyStorefrontSurface(
      icon: Icons.shopping_cart_outlined,
      title: 'Cart is empty',
      message: 'Add products from the catalog to prepare checkout.',
      actionLabel: _busy ? 'Starting cart…' : 'Start cart',
      onAction: _busy ? null : _createCart,
      secondaryActionLabel: 'Open catalog',
      onSecondaryAction: widget.onContinueShopping,
    );
  }

  Future<void> _createCart() async {
    setState(() => _busy = true);
    try {
      await ref.read(storefrontCatalogRepositoryProvider).createCart(
            const StorefrontCreateCartDraft(),
          );
      ref.invalidate(cartLinesProvider);
      ref.invalidate(cartSummaryProvider);
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('Cart started')),
        );
      }
    } catch (error) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(content: Text('Unable to start cart: $error')),
        );
      }
    } finally {
      if (mounted) {
        setState(() => _busy = false);
      }
    }
  }
}

class _CenteredProgress extends StatelessWidget {
  const _CenteredProgress({required this.label});

  final String label;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          const CircularProgressIndicator(),
          const SizedBox(height: 12),
          Text(label),
        ],
      ),
    );
  }
}

class _EmptyStorefrontSurface extends StatelessWidget {
  const _EmptyStorefrontSurface({
    required this.icon,
    required this.title,
    required this.message,
    this.actionLabel,
    this.onAction,
    this.secondaryActionLabel,
    this.onSecondaryAction,
  });

  final IconData icon;
  final String title;
  final String message;
  final String? actionLabel;
  final VoidCallback? onAction;
  final String? secondaryActionLabel;
  final VoidCallback? onSecondaryAction;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(icon, size: 48),
            const SizedBox(height: 12),
            Text(title, style: Theme.of(context).textTheme.headlineSmall),
            const SizedBox(height: 8),
            Text(message, textAlign: TextAlign.center),
            if (actionLabel != null) ...[
              const SizedBox(height: 16),
              FilledButton(onPressed: onAction, child: Text(actionLabel!)),
            ],
            if (secondaryActionLabel != null && onSecondaryAction != null) ...[
              const SizedBox(height: 8),
              TextButton(
                onPressed: onSecondaryAction,
                child: Text(secondaryActionLabel!),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _StorefrontErrorView extends StatelessWidget {
  const _StorefrontErrorView({required this.title, required this.message, this.onRetry});

  final String title;
  final String message;
  final VoidCallback? onRetry;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              const Icon(Icons.error_outline, size: 48),
              const SizedBox(height: 12),
              Text(title, style: Theme.of(context).textTheme.headlineSmall),
              const SizedBox(height: 8),
              Text(message, textAlign: TextAlign.center),
            if (onRetry != null) TextButton(onPressed: onRetry, child: const Text('Retry')),
            ],
          ),
        ),
      ),
    );
  }
}

class StorefrontProductScreen extends ConsumerStatefulWidget {
  const StorefrontProductScreen({
    super.key,
    this.id,
    this.handle,
    required this.onBack,
    this.onOpenBrand,
    this.onOpenProduct,
  });
  final String? id;
  final String? handle;
  final VoidCallback onBack;

  /// The primary-brand line opens the filtered catalog; the same-brand rail
  /// opens sibling products.
  final ValueChanged<String>? onOpenBrand;
  final ValueChanged<StorefrontProductSummary>? onOpenProduct;
  @override
  ConsumerState<StorefrontProductScreen> createState() => _StorefrontProductScreenState();
}

class _StorefrontProductScreenState extends ConsumerState<StorefrontProductScreen> {
  Future<StorefrontProductDetail?>? _future;
  int _generation = 0;
  bool _busy = false;
  @override
  void initState() { super.initState(); _load(); }
  @override
  void didUpdateWidget(StorefrontProductScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.id != widget.id || oldWidget.handle != widget.handle) {
      _busy = false;
      _load();
    }
  }
  void _load() {
    _generation++;
    final repository = ref.read(storefrontCatalogRepositoryProvider);
    final id = widget.id;
    final handle = widget.handle;
    _future = Future<StorefrontProductDetail?>.sync(() => repository.product(id: id, handle: handle));
  }

  Future<void> _add(String variantId) async {
    if (_busy || variantId.trim().isEmpty) return;
    final generation = _generation;
    setState(() => _busy = true);
    try {
      await ref.read(storefrontCatalogRepositoryProvider).addCartLine(StorefrontAddCartLineDraft(variantId: variantId));
      if (mounted) {
        ref.invalidate(cartLinesProvider); ref.invalidate(cartSummaryProvider);
        if (generation == _generation) ScaffoldMessenger.of(context).showSnackBar(const SnackBar(content: Text('Added to cart')));
      }
    } catch (_) {
      if (mounted && generation == _generation) ScaffoldMessenger.of(context).showSnackBar(const SnackBar(content: Text('Unable to add to cart')));
    } finally { if (mounted && generation == _generation) setState(() => _busy = false); }
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<StorefrontProductDetail?>(future: _future, builder: (context, snapshot) {
    if (snapshot.connectionState != ConnectionState.done) return const _CenteredProgress(label: 'Loading product…');
    if (snapshot.hasError) return Column(mainAxisAlignment: MainAxisAlignment.center, children: [
      _StorefrontErrorView(title: 'Product is unavailable', message: 'Retry loading the product.', onRetry: () => setState(_load)),
      TextButton(onPressed: widget.onBack, child: const Text('Back to catalog'))]);
    final product = snapshot.data;
    if (product == null) return Column(mainAxisAlignment: MainAxisAlignment.center, children: [
      const _EmptyStorefrontSurface(icon: Icons.category_outlined, title: 'Product not found', message: 'This product is not available.'),
      TextButton(onPressed: widget.onBack, child: const Text('Back to catalog'))]);
    final available = product.variants.any((variant) => variant.inStock && variant.id.trim().isNotEmpty);
    return ListView(padding: const EdgeInsets.all(16), children: [
      TextButton(onPressed: widget.onBack, child: const Text('Back to catalog')),
      Text(product.title, style: Theme.of(context).textTheme.headlineMedium),
      if (product.brandId != null && product.brandName != null)
        Padding(
          padding: const EdgeInsets.only(top: 4),
          child: Wrap(crossAxisAlignment: WrapCrossAlignment.center, spacing: 4, children: [
            Text('Brand:', style: Theme.of(context).textTheme.bodySmall),
            InkWell(
              borderRadius: BorderRadius.circular(4),
              onTap: () => widget.onOpenBrand?.call(product.brandId!),
              child: Text(product.brandName!,
                style: TextStyle(color: Theme.of(context).colorScheme.primary,
                  fontWeight: FontWeight.w600, decoration: TextDecoration.underline,
                  decorationColor: Theme.of(context).colorScheme.primary)),
            ),
          ]),
        ),
      if (product.description != null) Text(product.description!),
      const SizedBox(height: 12),
      if (product.variants.isEmpty) const Text('No variants are available.'),
      if (product.variants.isNotEmpty && !available) const Text('All variants are unavailable.'),
      for (final variant in product.variants) Card(child: ListTile(
        title: Text(variant.title.trim().isEmpty ? (variant.sku?.trim().isNotEmpty == true ? variant.sku! : variant.id) : variant.title),
        subtitle: Text(variant.priceLabel), trailing: FilledButton(onPressed: _busy || !variant.inStock || variant.id.trim().isEmpty ? null : () => _add(variant.id),
          child: Text(variant.inStock ? 'Add to cart' : 'Unavailable')))),
      if (product.brandId != null) _SameBrandRail(
        brandId: product.brandId!, excludeProductId: product.id, onOpenProduct: widget.onOpenProduct),
    ]);
  });
}

/// The web `SameBrandProductsSection`: an optional brand-scoped rail that
/// hides entirely on failure or emptiness — merchandising must never block
/// the product itself.
class _SameBrandRail extends ConsumerStatefulWidget {
  const _SameBrandRail({required this.brandId, required this.excludeProductId, this.onOpenProduct});

  final String brandId;
  final String excludeProductId;
  final ValueChanged<StorefrontProductSummary>? onOpenProduct;

  @override
  ConsumerState<_SameBrandRail> createState() => _SameBrandRailState();
}

class _SameBrandRailState extends ConsumerState<_SameBrandRail> {
  List<StorefrontProductSummary> _items = const [];
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(_SameBrandRail oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.brandId != widget.brandId || oldWidget.excludeProductId != widget.excludeProductId) {
      _load();
    }
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  Future<void> _load() async {
    final request = ++_request;
    try {
      final items = await ref.read(storefrontCatalogRepositoryProvider).sameBrandProducts(
        brandId: widget.brandId, excludeProductId: widget.excludeProductId);
      if (!mounted || request != _request) return;
      setState(() => _items = items);
    } catch (_) {
      // Optional merchandising must not block the primary product or its buyer.
      if (mounted && request == _request) setState(() => _items = const []);
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_items.isEmpty) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.only(top: 16),
      child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Text('Same brand', style: Theme.of(context).textTheme.titleSmall),
        const SizedBox(height: 4),
        const Divider(height: 1),
        for (final item in _items)
          InkWell(
            borderRadius: BorderRadius.circular(8),
            onTap: () => widget.onOpenProduct?.call(item),
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: Row(children: [
                Expanded(child: Text(item.title, style: Theme.of(context).textTheme.bodyMedium)),
                Icon(Icons.chevron_right, size: 18, color: Theme.of(context).colorScheme.outline),
              ]),
            ),
          ),
      ]),
    );
  }
}


/// The storefront brand directory: the web `/brands` listing with its
/// verbatim copy, separating a failed read from a successful empty list.
class BrandsScreen extends ConsumerStatefulWidget {
  const BrandsScreen({super.key, required this.onHome, required this.onOpenBrand});

  final VoidCallback onHome;
  final ValueChanged<String> onOpenBrand;

  @override
  ConsumerState<BrandsScreen> createState() => _BrandsScreenState();
}

class _BrandsScreenState extends ConsumerState<BrandsScreen> {
  List<StorefrontBrand>? _brands;
  bool _loading = true;
  bool _failed = false;
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  Future<void> _load() async {
    final request = ++_request;
    setState(() {
      _loading = true;
      _failed = false;
    });
    try {
      final brands = await ref.read(storefrontCatalogRepositoryProvider).brands();
      if (!mounted || request != _request) return;
      setState(() {
        _brands = brands;
        _loading = false;
      });
    } catch (_) {
      // A read failure renders the unavailable directory, never an empty one.
      if (mounted && request == _request) {
        setState(() {
          _brands = null;
          _loading = false;
          _failed = true;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final brands = _brands;
    return RefreshIndicator(
      onRefresh: _load,
      child: ListView(physics: const AlwaysScrollableScrollPhysics(), padding: const EdgeInsets.all(16), children: [
        Row(children: [
          TextButton(onPressed: widget.onHome, child: const Text('Home')),
          const Text(' / '),
          const Text('Brands'),
        ]),
        Text('Brand Directory', style: Theme.of(context).textTheme.headlineSmall),
        const SizedBox(height: 8),
        const Text('All official brands, manufacturers, and collaboration partners available across our catalog.'),
        const SizedBox(height: 16),
        if (_loading && brands == null) const _CenteredProgress(label: 'Loading brands…'),
        if (_failed)
          const Padding(padding: EdgeInsets.symmetric(vertical: 24), child: Text('The brand directory is temporarily unavailable.')),
        if (!_loading && !_failed && brands != null && brands.isEmpty)
          Padding(padding: const EdgeInsets.symmetric(vertical: 32), child: Column(children: [
            Icon(Icons.local_offer_outlined, size: 48, color: Theme.of(context).colorScheme.outline),
            const SizedBox(height: 12),
            const Text('No brands found', style: TextStyle(fontWeight: FontWeight.w600)),
            const SizedBox(height: 4),
            const Text('There are no registered brands matching the selection.', textAlign: TextAlign.center),
          ])),
        for (final brand in brands ?? const <StorefrontBrand>[]) _brandCard(context, brand),
      ]),
    );
  }

  Widget _brandCard(BuildContext context, StorefrontBrand brand) => Card(
    margin: const EdgeInsets.only(bottom: 12),
    child: InkWell(
      onTap: () => widget.onOpenBrand(brand.slug),
      child: Padding(padding: const EdgeInsets.all(16), child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
        Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
          _BrandLogo(name: brand.name, url: brand.logoUrl),
          const SizedBox(width: 12),
          Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text(brand.name, style: Theme.of(context).textTheme.titleMedium),
            Text(brand.slug, style: Theme.of(context).textTheme.bodySmall),
          ])),
        ]),
        if (brand.description != null && brand.description!.trim().isNotEmpty) ...[
          const SizedBox(height: 8),
          Text(brand.description!, maxLines: 2, overflow: TextOverflow.ellipsis, style: Theme.of(context).textTheme.bodySmall),
        ],
        const SizedBox(height: 12),
        const Divider(height: 1),
        const SizedBox(height: 8),
        Row(children: [
          Text('View products', style: TextStyle(color: Theme.of(context).colorScheme.primary, fontWeight: FontWeight.w600)),
          const SizedBox(width: 4),
          Icon(Icons.arrow_forward, size: 16, color: Theme.of(context).colorScheme.primary),
        ]),
      ])),
    ),
  );
}

/// One brand by slug: hero header plus the brand-scoped product grid. The
/// products read is optional — a failed read keeps the brand visible with
/// the catalog's unavailable copy, exactly like web's brand detail page.
class BrandScreen extends ConsumerStatefulWidget {
  const BrandScreen({
    super.key,
    required this.slug,
    required this.onHome,
    required this.onOpenDirectory,
    required this.onOpenProduct,
  });

  final String slug;
  final VoidCallback onHome;
  final VoidCallback onOpenDirectory;
  final ValueChanged<StorefrontProductSummary> onOpenProduct;

  @override
  ConsumerState<BrandScreen> createState() => _BrandScreenState();
}

class _BrandScreenState extends ConsumerState<BrandScreen> {
  StorefrontBrandDetail? _brand;
  bool _brandLoading = true;
  bool _brandFailed = false;
  int _brandRequest = 0;

  final _items = <StorefrontProductSummary>[];
  final _seen = <String>{};
  int _page = 1;
  int _productsRequest = 0;
  bool _productsLoading = false;
  bool _productsLoaded = false;
  bool _productsUnavailable = false;
  bool _hasNext = false;
  int _total = 0;

  @override
  void initState() {
    super.initState();
    _loadBrand();
  }

  @override
  void dispose() {
    _brandRequest++;
    _productsRequest++;
    super.dispose();
  }

  Future<void> _loadBrand() async {
    final request = ++_brandRequest;
    setState(() {
      _brandLoading = true;
      _brandFailed = false;
    });
    try {
      final brand = await ref.read(storefrontCatalogRepositoryProvider).brand(widget.slug);
      if (!mounted || request != _brandRequest) return;
      setState(() {
        _brand = brand;
        _brandLoading = false;
      });
      if (brand != null) _loadProducts(brandId: brand.id, refresh: true);
    } catch (_) {
      // The owner read failing is the error route, not an empty brand.
      if (mounted && request == _brandRequest) {
        setState(() {
          _brand = null;
          _brandLoading = false;
          _brandFailed = true;
        });
      }
    }
  }

  Future<void> _loadProducts({required String brandId, bool refresh = false}) async {
    final request = ++_productsRequest;
    if (refresh) {
      _page = 1;
      _hasNext = false;
    }
    final requested = _page;
    setState(() {
      _productsLoading = true;
      _productsUnavailable = false;
    });
    try {
      final page = await ref.read(storefrontCatalogRepositoryProvider)
          .catalog(page: requested, perPage: 24, brandId: brandId);
      if (!mounted || request != _productsRequest) return;
      if (page.page != requested || (page.hasNext && page.items.isEmpty)) {
        throw const FormatException('Catalog pagination is invalid');
      }
      setState(() {
        if (requested == 1) {
          _items.clear();
          _seen.clear();
        }
        for (final item in page.items) {
          if (_seen.add(item.id.toLowerCase())) _items.add(item);
        }
        _total = page.total;
        _productsLoaded = true;
        _hasNext = page.hasNext && page.items.isNotEmpty;
        if (_hasNext) _page = page.page + 1;
      });
    } catch (_) {
      if (!mounted || request != _productsRequest) return;
      // Keep brand details visible; a failed read does not establish an empty catalog.
      setState(() {
        if (_items.isEmpty) _productsUnavailable = true;
      });
      if (_items.isNotEmpty) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('The catalog is temporarily unavailable. Try again later.')),
      );
      }
    } finally {
      if (mounted && request == _productsRequest) setState(() => _productsLoading = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_brandLoading) return const _CenteredProgress(label: 'Loading brand…');
    if (_brandFailed) {
      return Column(mainAxisAlignment: MainAxisAlignment.center, children: [
        const Icon(Icons.error_outline, size: 48),
        const SizedBox(height: 12),
        Text('Something went wrong', style: Theme.of(context).textTheme.headlineSmall),
        const SizedBox(height: 8),
        const Padding(padding: EdgeInsets.symmetric(horizontal: 24),
          child: Text('We could not complete your request. Please try again.', textAlign: TextAlign.center)),
        const SizedBox(height: 8),
        TextButton(onPressed: _loadBrand, child: const Text('Try again')),
        TextButton(onPressed: widget.onHome, child: const Text('Go to Home')),
      ]);
    }
    final brand = _brand;
    if (brand == null) {
      return Column(mainAxisAlignment: MainAxisAlignment.center, children: [
        const _EmptyStorefrontSurface(icon: Icons.storefront_outlined, title: 'Brand not found',
          message: 'This brand is not available.'),
        TextButton(onPressed: widget.onOpenDirectory, child: const Text('Back to brands')),
      ]);
    }
    return ListView(padding: const EdgeInsets.all(16), children: [
      Row(children: [
        TextButton(onPressed: widget.onHome, child: const Text('Home')),
        const Text(' / '),
        TextButton(onPressed: widget.onOpenDirectory, child: const Text('Brands')),
        const Text(' / '),
        Flexible(child: Text(brand.name, overflow: TextOverflow.ellipsis)),
      ]),
      Card(margin: const EdgeInsets.only(bottom: 16), child: Padding(
        padding: const EdgeInsets.all(16),
        child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
          _BrandLogo(name: brand.name, url: brand.logoUrl, large: true),
          const SizedBox(width: 16),
          Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Wrap(crossAxisAlignment: WrapCrossAlignment.center, spacing: 8, runSpacing: 4, children: [
              Text(brand.name, style: Theme.of(context).textTheme.headlineSmall),
              Container(padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                decoration: BoxDecoration(color: Theme.of(context).colorScheme.primaryContainer,
                  borderRadius: BorderRadius.circular(999)),
                child: const Text('Official Brand', style: TextStyle(fontSize: 12))),
            ]),
            if (brand.description != null && brand.description!.trim().isNotEmpty) ...[
              const SizedBox(height: 8),
              Text(brand.description!, style: Theme.of(context).textTheme.bodySmall),
            ],
            if (brand.websiteUrl != null && brand.websiteUrl!.trim().isNotEmpty) ...[
              const SizedBox(height: 8),
              // External links stay visible without a tap: the sandbox has no URL launcher.
              Row(children: [
                Icon(Icons.open_in_new, size: 14, color: Theme.of(context).colorScheme.primary),
                const SizedBox(width: 4),
                Text('Official Website', style: TextStyle(color: Theme.of(context).colorScheme.primary,
                  fontWeight: FontWeight.w600, fontSize: 12)),
              ]),
            ],
          ])),
        ]),
      )),
      Row(mainAxisAlignment: MainAxisAlignment.spaceBetween, children: [
        Text('Brand Products', style: Theme.of(context).textTheme.titleLarge),
        if (_productsLoaded) Text('$_total products',
          style: Theme.of(context).textTheme.bodySmall?.copyWith(fontFamily: 'monospace')),
      ]),
      const SizedBox(height: 8),
      const Divider(height: 1),
      const SizedBox(height: 12),
      if (_productsUnavailable)
        const Padding(padding: EdgeInsets.symmetric(vertical: 16),
          child: Text('The catalog is temporarily unavailable. Try again later.')),
      if (_productsLoading && _items.isEmpty) const _CenteredProgress(label: 'Loading catalog…'),
      for (final item in _items) Padding(padding: const EdgeInsets.only(bottom: 12),
        child: _ProductCard(key: ValueKey(item.id), product: item, onOpen: widget.onOpenProduct)),
      if (_productsLoading && _items.isNotEmpty) const _CenteredProgress(label: 'Loading catalog…'),
      if (!_productsLoading && _hasNext)
        TextButton(onPressed: () => _loadProducts(brandId: brand.id), child: const Text('Load more')),
    ]);
  }
}

/// First-letter fallback with the public Media logo overlaid, mirroring web's
/// BrandLogo (an image failure degrades to the letter, never to a blank box).
class _BrandLogo extends StatelessWidget {
  const _BrandLogo({required this.name, this.url, this.large = false});

  final String name;
  final String? url;
  final bool large;

  @override
  Widget build(BuildContext context) {
    final size = large ? 80.0 : 48.0;
    final letter = name.trim().isEmpty ? '' : name.trim().characters.first.toUpperCase();
    return Container(
      width: size,
      height: size,
      decoration: BoxDecoration(
        color: Theme.of(context).colorScheme.primaryContainer,
        borderRadius: BorderRadius.circular(large ? 16 : 8),
      ),
      child: Stack(alignment: Alignment.center, children: [
        Text(letter, style: TextStyle(fontSize: large ? 28 : 18, fontWeight: FontWeight.bold,
          color: Theme.of(context).colorScheme.primary)),
        if (url != null && url!.trim().isNotEmpty)
          Positioned.fill(child: ClipRRect(
            borderRadius: BorderRadius.circular(large ? 16 : 8),
            child: Image.network(url!, fit: BoxFit.contain, padding: const EdgeInsets.all(4),
              errorBuilder: (_, __, ___) => const SizedBox.shrink()),
          )),
      ]),
    );
  }
}

// ==========================================================================
// Shop landing chrome and catalog surface (web's `ShopLanding`,
// `ShopCatalog`, `ShopCatalogCategories`, `ShopCatalogNewProducts` and
// `ShopOverviewUnavailable`, copy verbatim from `Catalog-*`).
// ==========================================================================

/// Web's `ShopCatalog` fallback container: category entrances plus the
/// newest-products rail behind the published-section border.
class ShopCatalogFallback extends StatelessWidget {
  const ShopCatalogFallback({
    super.key,
    required this.categories,
    required this.newProducts,
  });

  final Widget categories;
  final Widget newProducts;

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.only(top: 24),
      decoration: BoxDecoration(
        border: Border(top: BorderSide(color: Theme.of(context).colorScheme.outline)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          categories,
          const SizedBox(height: 24),
          newProducts,
        ],
      ),
    );
  }
}

/// Web's `CategoryEntrances`: the authored shop directory as navigable
/// cards. An empty preview hides the section (web `return null`), a
/// failed read is a retryable state, and every card opens its canonical
/// category on the host.
class ShopCategoriesBlock extends ConsumerStatefulWidget {
  const ShopCategoriesBlock({
    super.key,
    required this.onOpenCategory,
    this.unavailableLabel = 'Categories are temporarily unavailable.',
    this.retryLabel = 'Try again',
  });

  final ValueChanged<String> onOpenCategory;
  final String unavailableLabel;
  final String retryLabel;

  @override
  ConsumerState<ShopCategoriesBlock> createState() => _ShopCategoriesBlockState();
}

class _ShopCategoriesBlockState extends ConsumerState<ShopCategoriesBlock> {
  List<ShopCategoryCard>? _cards;
  bool _loading = true;
  bool _failed = false;
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  void _retry() => _load();

  Future<void> _load() async {
    final request = ++_request;
    setState(() {
      _loading = true;
      _failed = false;
    });
    try {
      final options =
          await ref.read(storefrontCatalogRepositoryProvider).shopCategoryOptions();
      if (!mounted || request != _request) return;
      setState(() {
        _cards = buildShopCategoryCards('/products', options);
        _loading = false;
      });
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _cards = null;
        _loading = false;
        _failed = true;
      });
    }
  }

  Widget _retryButton() => OutlinedButton(
        onPressed: _retry,
        child: Text(widget.retryLabel),
      );

  @override
  Widget build(BuildContext context) {
    final cards = _cards;
    if (_loading) {
      return const Center(
        child: Padding(
          padding: EdgeInsets.all(24),
          child: CircularProgressIndicator(),
        ),
      );
    }
    if (_failed) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Text(widget.unavailableLabel),
            const SizedBox(height: 8),
            _retryButton(),
          ],
        ),
      );
    }
    if (cards == null || cards.isEmpty) return const SizedBox.shrink();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        Padding(
          padding: const EdgeInsets.only(bottom: 12),
          child: Text('Shop by category', style: Theme.of(context).textTheme.titleLarge),
        ),
        for (final card in cards) _CategoryCard(card: card, onOpen: widget.onOpenCategory),
      ],
    );
  }
}

class _CategoryCard extends StatelessWidget {
  const _CategoryCard({required this.card, required this.onOpen});

  final ShopCategoryCard card;
  final ValueChanged<String> onOpen;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Card(
      margin: const EdgeInsets.only(bottom: 8),
      child: Padding(
        padding: const EdgeInsets.all(8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            InkWell(
              borderRadius: BorderRadius.circular(6),
              onTap: () => onOpen(card.root.id),
              child: Padding(
                padding: const EdgeInsets.all(4),
                child: Row(children: <Widget>[
                  ClipRRect(
                    borderRadius: BorderRadius.circular(6),
                    child: card.imageUrl == null
                        ? Container(
                            width: 44,
                            height: 44,
                            color: scheme.surfaceContainerHighest,
                            child: const Icon(Icons.category_outlined),
                          )
                        : Image.network(
                            card.imageUrl!,
                            width: 44,
                            height: 44,
                            fit: BoxFit.cover,
                            errorBuilder: (context, error, stackTrace) => Container(
                              width: 44,
                              height: 44,
                              color: scheme.surfaceContainerHighest,
                              child: const Icon(Icons.category_outlined),
                            ),
                          ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(child: Text(card.root.label, style: Theme.of(context).textTheme.titleSmall)),
                  const Icon(Icons.chevron_right, size: 16),
                ]),
              ),
            ),
            if (card.children.isNotEmpty)
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: <Widget>[
                    for (final child in card.children)
                      InkWell(
                        borderRadius: BorderRadius.circular(4),
                        onTap: () => onOpen(child.id),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 8),
                          child: Text(child.label, style: Theme.of(context).textTheme.bodyMedium),
                        ),
                      ),
                  ],
                ),
              ),
          ],
        ),
      ),
    );
  }
}

/// Web's `NewProducts`: the landing's newest-published rail with the
/// authored arrival count and optional category, the "Category: …" chip
/// for an authored arrival, the "View all products" handoff, and the
/// empty/retryable states with web copy verbatim.
class ShopNewProductsBlock extends ConsumerStatefulWidget {
  const ShopNewProductsBlock({
    super.key,
    required this.count,
    required this.categoryId,
    required this.onOpenProduct,
    this.onViewAll,
    this.onOpenPath,
    this.emptyLabel = 'No products have been published for this shop yet.',
    this.errorLabel = 'The catalog is temporarily unavailable. Try again later.',
    this.retryLabel = 'Try again',
    this.viewAllLabel = 'View all products',
    this.heading = 'Recently published products',
  });

  final int count;
  final String? categoryId;
  final ValueChanged<StorefrontProductSummary> onOpenProduct;
  final VoidCallback? onViewAll;
  final ValueChanged<String>? onOpenPath;
  final String emptyLabel;
  final String errorLabel;
  final String retryLabel;
  final String viewAllLabel;
  final String heading;

  @override
  ConsumerState<ShopNewProductsBlock> createState() => _ShopNewProductsBlockState();
}

class _ShopNewProductsBlockState extends ConsumerState<ShopNewProductsBlock> {
  StorefrontCatalogPage? _page;
  ShopCategoryLink? _categoryLink;
  bool _loading = true;
  bool _failed = false;
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(ShopNewProductsBlock oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.count != widget.count ||
        oldWidget.categoryId != widget.categoryId) {
      _load();
    }
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  void _retry() => _load();

  Future<void> _load() async {
    final request = ++_request;
    setState(() {
      _loading = true;
      _failed = false;
    });
    try {
      final repository = ref.read(storefrontCatalogRepositoryProvider);
      final category = widget.categoryId;
      final page = category == null || category.isEmpty
          ? await repository.catalog(page: 1, perPage: widget.count)
          : await repository.categoryCatalog(page: 1, perPage: widget.count, categoryId: category);
      ShopCategoryLink? categoryLink;
      if (category != null && category.isNotEmpty) {
        // Web resolves the arrival label through the same directory read;
        // a failed lookup only hides the chip.
        try {
          final options = await repository.shopCategoryOptions();
          categoryLink = findShopCategoryLink('/products', options, category);
        } catch (_) {
          categoryLink = null;
        }
      }
      if (!mounted || request != _request) return;
      setState(() {
        _page = page;
        _categoryLink = categoryLink;
        _loading = false;
      });
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _page = null;
        _loading = false;
        _failed = true;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final page = _page;
    final products = page?.items ?? const <StorefrontProductSummary>[];
    final categoryLink = _categoryLink;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        Row(
          children: <Widget>[
            Expanded(child: Text(widget.heading, style: Theme.of(context).textTheme.titleLarge)),
            if (categoryLink != null)
              Padding(
                padding: const EdgeInsets.only(left: 8),
                child: OutlinedButton(
                  onPressed: widget.onOpenPath == null
                      ? null
                      : () => widget.onOpenPath!(categoryLink.href),
                  style: OutlinedButton.styleFrom(
                    visualDensity: VisualDensity.compact,
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                  ),
                  child: Text('Category: ${categoryLink.label}'),
                ),
              ),
            if (widget.onViewAll != null && products.isNotEmpty)
              Padding(
                padding: const EdgeInsets.only(left: 8),
                child: OutlinedButton(
                  onPressed: widget.onViewAll,
                  style: OutlinedButton.styleFrom(
                    visualDensity: VisualDensity.compact,
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                  ),
                  child: Text(widget.viewAllLabel),
                ),
              ),
          ],
        ),
        const SizedBox(height: 12),
        if (_loading)
          const Center(
            child: Padding(
              padding: EdgeInsets.all(24),
              child: CircularProgressIndicator(),
            ),
          )
        else if (_failed)
          Center(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: <Widget>[
                Text(widget.errorLabel),
                const SizedBox(height: 8),
                OutlinedButton(
                  onPressed: _retry,
                  child: Text(widget.retryLabel),
                ),
              ],
            ),
          )
        else if (products.isEmpty)
          Container(
            padding: const EdgeInsets.all(16),
            decoration: BoxDecoration(
              border: Border.all(color: Theme.of(context).colorScheme.outline),
              borderRadius: BorderRadius.circular(8),
            ),
            child: Text(widget.emptyLabel, style: Theme.of(context).textTheme.bodySmall),
          )
        else
          Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: <Widget>[
              for (final product in products)
                Padding(
                  padding: const EdgeInsets.only(bottom: 12),
                  child: _ProductCard(
                    key: ValueKey(product.id),
                    product: product,
                    onOpen: widget.onOpenProduct,
                  ),
                ),
            ],
          ),
      ],
    );
  }
}

/// Web's `ShopOverviewUnavailable`: the published Shop read failed — an
/// explicit retryable state, never a silent empty landing.
class ShopOverviewUnavailable extends StatelessWidget {
  const ShopOverviewUnavailable({super.key, required this.onRetry});

  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          Text('The published Shop page could not be loaded.'),
          const SizedBox(height: 8),
          OutlinedButton(onPressed: onRetry, child: const Text('Try again')),
        ],
      ),
    );
  }
}

/// Web's `ShopLanding` chrome: title + intro, the catalog search form
/// (`/search?q=` on mobile V1), the `Browse catalog` primary CTA, and
/// the published-section decoration (or its fallback/unavailable state).
class ShopScreen extends StatefulWidget {
  const ShopScreen({
    super.key,
    required this.onSearch,
    required this.onOpenPath,
    required this.decoration,
  });

  /// Host search handoff with the trimmed query (`/search?q=`).
  final ValueChanged<String> onSearch;

  /// Host navigation for the `Browse catalog` CTA (`/products`).
  final ValueChanged<String> onOpenPath;

  /// The published section-home decoration (or its fallback state).
  final Widget decoration;

  @override
  State<ShopScreen> createState() => _ShopScreenState();
}

class _ShopScreenState extends State<ShopScreen> {
  late final TextEditingController _query;

  @override
  void initState() {
    super.initState();
    _query = TextEditingController();
  }

  @override
  void dispose() {
    _query.dispose();
    super.dispose();
  }

  void _submit() {
    final query = _query.text.trim();
    if (query.isEmpty) return;
    widget.onSearch(query);
  }

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        Text('Shop', style: Theme.of(context).textTheme.headlineMedium),
        const SizedBox(height: 8),
        Text(
          'Explore our collection of products, variants, and curated bundles',
          style: Theme.of(context).textTheme.bodyMedium,
        ),
        const SizedBox(height: 16),
        Row(
          children: <Widget>[
            Expanded(
              child: TextField(
                controller: _query,
                textInputAction: TextInputAction.search,
                onSubmitted: (_) => _submit(),
                decoration: InputDecoration(
                  hintText: 'Search products in catalog...',
                  border: const OutlineInputBorder(),
                  isDense: true,
                ),
              ),
            ),
            const SizedBox(width: 8),
            FilledButton(onPressed: _submit, child: const Text('Search catalog')),
          ],
        ),
        const SizedBox(height: 12),
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: OutlinedButton(
            onPressed: () => widget.onOpenPath('/products'),
            child: const Text('Browse catalog'),
          ),
        ),
        const SizedBox(height: 16),
        widget.decoration,
      ],
    );
  }
}
