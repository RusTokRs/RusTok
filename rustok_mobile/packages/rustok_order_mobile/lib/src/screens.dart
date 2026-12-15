import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

enum OrderSurface { storefront, admin }

class OrdersScreen extends ConsumerStatefulWidget {
  const OrdersScreen({super.key, required this.surface, required this.onOpenOrder, this.onSignIn});
  final OrderSurface surface;
  final ValueChanged<String> onOpenOrder;
  final VoidCallback? onSignIn;

  @override
  ConsumerState<OrdersScreen> createState() => _OrdersScreenState();
}

class _OrdersScreenState extends ConsumerState<OrdersScreen> {
  final _items = <OrderSummary>[];
  final _seen = <String>{};
  int _page = 1;
  String? _status;
  bool _hasNext = false;
  bool _loading = true;
  int _request = 0;
  Object? _error;

  @override
  void initState() { super.initState(); _load(); }
  @override
  void didUpdateWidget(OrdersScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.surface != widget.surface) _load(reset: true);
  }
  @override
  void dispose() { _request++; super.dispose(); }

  Future<void> _load({bool reset = false}) async {
    final request = ++_request;
    if (reset) { _page = 1; _items.clear(); _seen.clear(); _hasNext = false; }
    setState(() { _loading = true; _error = null; });
    try {
      final repository = ref.read(orderRepositoryProvider);
      final page = widget.surface == OrderSurface.admin
        ? await repository.adminOrders(page: _page, status: _status)
        : await repository.storefrontOrders(page: _page, status: _status);
      if (!mounted || request != _request) return;
      if (page.total < 0 || page.items.length > orderPageSize ||
          (page.total == 0 && (page.items.isNotEmpty || page.hasNext)) || (page.hasNext && page.items.isEmpty)) {
        throw const FormatException('Order pagination is inconsistent');
      }
      setState(() {
        for (final order in page.items) { if (_seen.add(order.id.trim().toLowerCase())) _items.add(order); }
        _hasNext = page.hasNext && _page < maxOrderPage;
        if (_hasNext) _page++;
      });
    } catch (error) {
      if (mounted && request == _request) setState(() {
        _error = error;
        if (orderAccessFailure(error) != null) {
          _items.clear(); _seen.clear(); _page = 1; _hasNext = false;
        }
      });
    } finally { if (mounted && request == _request) setState(() => _loading = false); }
  }

  @override
  Widget build(BuildContext context) {
    final access = orderAccessFailure(_error);
    return ListView(padding: const EdgeInsets.all(16), children: [
      Text('Orders', style: Theme.of(context).textTheme.headlineMedium),
      Wrap(spacing: 8, children: [for (final status in [null, 'pending', 'confirmed', 'shipped', 'delivered', 'cancelled'])
        ChoiceChip(label: Text(status ?? 'All'), selected: _status == status, onSelected: access == null ? (_) {
          setState(() => _status = status); _load(reset: true);
        } : null)]),
      if (_loading && _items.isEmpty) const Center(child: CircularProgressIndicator()),
      if (_error != null) _OrderError(error: _error, surface: widget.surface,
        onRetry: () => _load(), onSignIn: widget.onSignIn),
      if (!_loading && _error == null && _items.isEmpty) const Text('No orders found.'),
      for (final order in _items) Card(child: ListTile(title: Text(order.id),
        subtitle: Text('${order.status} · ${order.total} ${order.currency}'),
        trailing: const Icon(Icons.chevron_right), onTap: () => widget.onOpenOrder(order.id))),
      if (!_loading && _error == null && _hasNext)
        TextButton(onPressed: _load, child: const Text('Load more')),
    ]);
  }
}

class OrderScreen extends ConsumerStatefulWidget {
  const OrderScreen({super.key, required this.surface, required this.id, required this.onBack, this.onSignIn});
  final OrderSurface surface;
  final String id;
  final VoidCallback onBack;
  final VoidCallback? onSignIn;
  @override
  ConsumerState<OrderScreen> createState() => _OrderScreenState();
}

class _OrderScreenState extends ConsumerState<OrderScreen> {
  Future<OrderSummary?>? _future;
  @override
  void initState() { super.initState(); _load(); }
  @override
  void didUpdateWidget(OrderScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.id != widget.id || oldWidget.surface != widget.surface) _load();
  }
  void _load() {
    final repository = ref.read(orderRepositoryProvider);
    final surface = widget.surface;
    final subject = widget.id.trim();
    _future = Future<OrderSummary?>.sync(() async {
      final order = await (surface == OrderSurface.admin
        ? repository.adminOrder(subject) : repository.storefrontOrder(subject));
      if (order != null && order.id.trim().toLowerCase() != subject.toLowerCase()) {
        throw const FormatException('Order response does not match the selector');
      }
      return order;
    });
  }
  @override
  Widget build(BuildContext context) => FutureBuilder<OrderSummary?>(future: _future,
    builder: (context, snapshot) {
      if (snapshot.connectionState != ConnectionState.done) return const Center(child: CircularProgressIndicator());
      if (snapshot.hasError) return Center(child: _OrderError(error: snapshot.error, surface: widget.surface,
        onRetry: () => setState(_load), onSignIn: widget.onSignIn, onBack: widget.onBack, detail: true));
      final order = snapshot.data;
      if (order == null) return Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
        const Text('Order not found'), TextButton(onPressed: widget.onBack, child: const Text('Back to orders'))]));
      return ListView(padding: const EdgeInsets.all(16), children: [
        TextButton(onPressed: widget.onBack, child: const Text('Back to orders')),
        Text('Order ${order.id}', style: Theme.of(context).textTheme.headlineSmall),
        Text(order.status), Text('${order.total} ${order.currency}'),
        if (order.createdAt != null) Text(order.createdAt!),
        if (order.trackingNumber != null) Text('Tracking: ${order.trackingNumber}'),
        if (order.carrier != null) Text('Carrier: ${order.carrier}'),
        const SizedBox(height: 16),
        for (final line in order.lines) Card(child: ListTile(title: Text(line.title),
          subtitle: Text('${line.quantity} × · ${line.total} ${line.currency}'))),
      ]);
    });
}

class _OrderError extends StatelessWidget {
  const _OrderError({required this.error, required this.surface, required this.onRetry,
    this.onSignIn, this.onBack, this.detail = false});
  final Object? error;
  final OrderSurface surface;
  final VoidCallback onRetry;
  final VoidCallback? onSignIn;
  final VoidCallback? onBack;
  final bool detail;
  @override
  Widget build(BuildContext context) {
    final access = orderAccessFailure(error);
    final guest = surface == OrderSurface.storefront && access == OrderAccess.unauthenticated;
    final forbidden = access == OrderAccess.permissionDenied;
    return Column(mainAxisSize: MainAxisSize.min, children: [
      Text(guest ? (detail ? 'Sign in to view this order.' : 'Sign in to view your orders.')
        : forbidden ? (detail ? 'You do not have access to this order.' : 'You do not have permission to view orders.')
        : 'Orders are unavailable'),
      if (guest && onSignIn != null) TextButton(onPressed: onSignIn, child: const Text('Sign in')),
      if (!guest && !forbidden) TextButton(onPressed: onRetry, child: const Text('Retry')),
      if (onBack != null) TextButton(onPressed: onBack, child: const Text('Back to orders')),
    ]);
  }
}
