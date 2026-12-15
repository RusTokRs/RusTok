import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';

void main() {
  const order = OrderSummary(id: 'order-1', status: 'pending', total: '10', currency: 'USD');

  Future<void> mount(WidgetTester tester, _Orders repository, Widget screen) async {
    await tester.pumpWidget(ProviderScope(overrides: [orderRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: screen))));
    await tester.pumpAndSettle();
  }

  testWidgets('storefront guest list offers sign-in, not retry, and reopens after login', (tester) async {
    final repository = _Orders()..listError = const OrderAccessException(OrderAccess.unauthenticated);
    var signIn = 0;
    await mount(tester, repository, OrdersScreen(surface: OrderSurface.storefront, onOpenOrder: (_) {},
      onSignIn: () => signIn++));
    expect(find.text('Sign in to view your orders.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    expect(find.text('No orders found.'), findsNothing);
    await tester.tap(find.text('Sign in'));
    expect(signIn, 1);
    repository.listError = null;
    repository.items = [order];
    await tester.pumpWidget(const SizedBox.shrink());
    await mount(tester, repository, OrdersScreen(surface: OrderSurface.storefront, onOpenOrder: (_) {}));
    expect(find.text('order-1'), findsOneWidget);
  });

  testWidgets('transient list failures retain retry and the failed page', (tester) async {
    final repository = _Orders()..items = [order]..hasNext = true;
    await mount(tester, repository, OrdersScreen(surface: OrderSurface.storefront, onOpenOrder: (_) {}));
    expect(find.text('order-1'), findsOneWidget);
    repository.listError = StateError('network');
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('Orders are unavailable'), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
    expect(find.text('Sign in'), findsNothing);
    expect(find.text('order-1'), findsOneWidget);
    expect(repository.pages, [1, 2]);
    repository.listError = null;
    repository.items = [const OrderSummary(id: 'order-2', status: 'pending', total: '10', currency: 'USD')];
    repository.hasNext = false;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('order-2'), findsOneWidget);
    expect(repository.pages, [1, 2, 2]);
  });

  testWidgets('invalid pagination keeps previous orders and retries the failed page', (tester) async {
    final repository = _Orders()..items = [order]..hasNext = true;
    await mount(tester, repository, OrdersScreen(surface: OrderSurface.storefront, onOpenOrder: (_) {}));
    repository.pageResult = const OrderPage(items: [], total: 21, hasNext: true);
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('order-1'), findsOneWidget);
    expect(find.text('Orders are unavailable'), findsOneWidget);
    expect(find.text('Load more'), findsNothing);
    expect(repository.pages, [1, 2]);
    repository.pageResult = null;
    repository.items = [const OrderSummary(id: 'order-2', status: 'pending', total: '10', currency: 'USD')];
    repository.hasNext = false;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('order-1'), findsOneWidget);
    expect(find.text('order-2'), findsOneWidget);
    expect(repository.pages, [1, 2, 2]);
  });

  testWidgets('detail rejects a mismatched order and retries the same selector', (tester) async {
    final repository = _Orders()..detailResult = order;
    await mount(tester, repository, OrderScreen(surface: OrderSurface.storefront, id: 'different', onBack: () {}));
    expect(find.text('Orders are unavailable'), findsOneWidget);
    expect(find.text('Order order-1'), findsNothing);
    expect(find.text('Order not found'), findsNothing);
    expect(repository.detailIds, ['different']);
    repository.detailResult = const OrderSummary(id: 'DIFFERENT', status: 'pending', total: '10', currency: 'USD');
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('Order DIFFERENT'), findsOneWidget);
    expect(repository.detailIds, ['different', 'different']);
  });

  testWidgets('changing status ignores a late page from the previous filter', (tester) async {
    final repository = _Orders()..items = [order];
    await mount(tester, repository, OrdersScreen(surface: OrderSurface.storefront, onOpenOrder: (_) {}));
    final gate = Completer<OrderPage>();
    repository.pendingPages['pending'] = gate;
    await tester.tap(find.text('pending'));
    await tester.pump();
    expect(find.text('order-1'), findsNothing);
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    repository.items = [const OrderSummary(id: 'shipped-order', status: 'shipped', total: '10', currency: 'USD')];
    await tester.tap(find.text('shipped'));
    await tester.pumpAndSettle();
    expect(find.text('shipped-order'), findsOneWidget);
    gate.complete(const OrderPage(items: [order], total: 1, hasNext: false));
    await tester.pumpAndSettle();
    expect(find.text('shipped-order'), findsOneWidget);
    expect(find.text('order-1'), findsNothing);
    expect(repository.pages, [1, 1, 1]);
    expect(repository.statuses, [null, 'pending', 'shipped']);
  });

  testWidgets('access loss on another page clears previously displayed orders', (tester) async {
    final repository = _Orders()..items = [order]..hasNext = true;
    await mount(tester, repository, OrdersScreen(surface: OrderSurface.storefront, onOpenOrder: (_) {}));
    repository.listError = const OrderAccessException(OrderAccess.permissionDenied);
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('order-1'), findsNothing);
    expect(find.text('You do not have permission to view orders.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    expect(find.text('Load more'), findsNothing);
  });

  testWidgets('storefront detail distinguishes guest, forbidden, missing and transient failure', (tester) async {
    final repository = _Orders()..detailError = const OrderAccessException(OrderAccess.unauthenticated);
    var signIn = 0;
    var back = 0;
    await mount(tester, repository, OrderScreen(surface: OrderSurface.storefront, id: 'order-1',
      onBack: () => back++, onSignIn: () => signIn++));
    expect(find.text('Sign in to view this order.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    await tester.tap(find.text('Sign in'));
    expect(signIn, 1);
    await tester.tap(find.text('Back to orders'));
    expect(back, 1);
    repository.detailError = const OrderAccessException(OrderAccess.permissionDenied);
    await tester.pumpWidget(const SizedBox.shrink());
    await mount(tester, repository, OrderScreen(surface: OrderSurface.storefront, id: 'order-1', onBack: () {}));
    expect(find.text('You do not have access to this order.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    expect(find.text('Sign in'), findsNothing);
    repository.detailError = StateError('network');
    await tester.pumpWidget(const SizedBox.shrink());
    await mount(tester, repository, OrderScreen(surface: OrderSurface.storefront, id: 'order-1', onBack: () {}));
    expect(find.text('Orders are unavailable'), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
    repository.detailError = null;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('Order not found'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
  });

  testWidgets('late detail responses cannot replace another order', (tester) async {
    final repository = _Orders();
    final gate = Completer<OrderSummary?>();
    repository.pending = gate;
    await tester.pumpWidget(ProviderScope(overrides: [orderRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: OrderScreen(surface: OrderSurface.storefront, id: 'old', onBack: () {})))));
    await tester.pump();
    await tester.pumpWidget(ProviderScope(overrides: [orderRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: OrderScreen(surface: OrderSurface.storefront, id: 'new', onBack: () {})))));
    await tester.pump();
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    await tester.pumpAndSettle();
    expect(find.text('Order not found'), findsOneWidget);
    gate.complete(order);
    await tester.pumpAndSettle();
    expect(find.text('Order order-1'), findsNothing);
    expect(find.text('Order not found'), findsOneWidget);
  });

  testWidgets('operator access failures do not offer a customer sign-in', (tester) async {
    final repository = _Orders()..listError = const OrderAccessException(OrderAccess.unauthenticated);
    await mount(tester, repository, OrdersScreen(surface: OrderSurface.admin, onOpenOrder: (_) {}));
    expect(find.text('Orders are unavailable'), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
    expect(find.text('Sign in'), findsNothing);
  });
}

class _Orders implements OrderRepository {
  List<OrderSummary> items = [];
  bool hasNext = false;
  Object? listError;
  Object? detailError;
  OrderPage? pageResult;
  OrderSummary? detailResult;
  Completer<OrderSummary?>? pending;
  final pages = <int>[];
  final statuses = <String?>[];
  final detailIds = <String>[];
  final pendingPages = <String?, Completer<OrderPage>>{};

  @override
  Future<OrderPage> storefrontOrders({int page = 1, String? status}) async {
    pages.add(page);
    statuses.add(status);
    final pending = pendingPages[status];
    if (pending != null) return pending.future;
    if (listError != null) throw listError!;
    return pageResult ?? OrderPage(items: items, total: items.length, hasNext: hasNext);
  }

  @override
  Future<OrderSummary?> storefrontOrder(String id) async {
    detailIds.add(id);
    if (id == 'old' && pending != null) return pending!.future;
    if (detailError != null) throw detailError!;
    return detailResult;
  }

  @override
  Future<OrderPage> adminOrders({int page = 1, String? status}) => storefrontOrders(page: page, status: status);
  @override
  Future<OrderSummary?> adminOrder(String id) => storefrontOrder(id);
}
