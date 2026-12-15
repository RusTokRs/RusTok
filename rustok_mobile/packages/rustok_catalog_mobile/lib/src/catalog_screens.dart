import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'catalog_repository.dart';
import 'product_summary.dart';

class StorefrontCatalogScreen extends ConsumerStatefulWidget {
  const StorefrontCatalogScreen({super.key, this.onOpenCart, this.onOpenProduct});

  final VoidCallback? onOpenCart;
  final ValueChanged<StorefrontProductSummary>? onOpenProduct;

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

  @override
  void initState() { super.initState(); _load(); }
  @override
  void dispose() { _request++; super.dispose(); }

  Future<void> _load({bool refresh = false}) async {
    if (_loading && _loaded && !refresh) return;
    final request = ++_request;
    final repository = ref.read(storefrontCatalogRepositoryProvider);
    if (refresh) { _page = 1; _hasNext = false; }
    final requested = _page;
    setState(() { _loading = true; _error = null; });
    try {
      final page = await repository.catalog(page: requested);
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

  @override
  Widget build(BuildContext context) => RefreshIndicator(
    onRefresh: () => _load(refresh: true),
    child: ListView(physics: const AlwaysScrollableScrollPhysics(), padding: const EdgeInsets.all(16), children: [
      _CatalogHeader(onOpenCart: widget.onOpenCart),
      const SizedBox(height: 12),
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
  const StorefrontProductScreen({super.key, this.id, this.handle, required this.onBack});
  final String? id;
  final String? handle;
  final VoidCallback onBack;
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
      if (product.description != null) Text(product.description!),
      const SizedBox(height: 12),
      if (product.variants.isEmpty) const Text('No variants are available.'),
      if (product.variants.isNotEmpty && !available) const Text('All variants are unavailable.'),
      for (final variant in product.variants) Card(child: ListTile(
        title: Text(variant.title.trim().isEmpty ? (variant.sku?.trim().isNotEmpty == true ? variant.sku! : variant.id) : variant.title),
        subtitle: Text(variant.priceLabel), trailing: FilledButton(onPressed: _busy || !variant.inStock || variant.id.trim().isEmpty ? null : () => _add(variant.id),
          child: Text(variant.inStock ? 'Add to cart' : 'Unavailable')))),
    ]);
  });
}
