import 'package:app_module_contracts/app_module_contracts.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_admin_mobile/app_shell/auth_bootstrap.dart';
import 'package:rustok_admin_mobile/registry/module_entry_adapter.dart';
import 'package:rustok_admin_mobile/routes/app_router.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';

const _ordersRoute = ModuleRouteEntry(moduleKey: 'rustok_order', surfaceKind: MobileSurfaceKind.admin,
  routeSegment: 'orders', localeNamespace: 'order', permissions: [], path: '/modules/orders',
  navTitle: 'Orders', navIcon: 'receipt_long', childRoutes: []);

void main() {
  testWidgets('operator order flow opens module-owned detail and returns', (tester) async {
    final router = buildRouter(const ModuleRegistryAdaptationResult(routes: [_ordersRoute],
      rejectedModuleEntries: 0, rejectedChildEntries: 0), orderRepository: const _FakeOrders());
    await tester.pumpWidget(ProviderScope(overrides: [authBootstrapProbeProvider.overrideWith((ref) async =>
      const BootstrapProbeResult.authenticated(userEmail: 'operator@example.com', tenantSlug: 'default', tenantId: 'tenant',
        grantedPermissions: ['orders:list', 'orders:read']))], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    expect(find.text('Business operations'), findsOneWidget);
    await tester.tap(find.text('Orders'));
    await tester.pumpAndSettle();
    expect(find.text('order-1'), findsOneWidget);
    await tester.tap(find.text('order-1'));
    await tester.pumpAndSettle();
    expect(find.text('Order order-1'), findsOneWidget);
    await tester.tap(find.text('Back to orders'));
    await tester.pumpAndSettle();
    expect(find.text('order-1'), findsOneWidget);
  });

  testWidgets('technical module recovery route is not mounted', (tester) async {
    final router = buildRouter(const ModuleRegistryAdaptationResult(routes: [_ordersRoute],
      rejectedModuleEntries: 0, rejectedChildEntries: 0), orderRepository: const _FakeOrders());
    await tester.pumpWidget(ProviderScope(overrides: [authBootstrapProbeProvider.overrideWith((ref) async =>
      const BootstrapProbeResult.authenticated(userEmail: 'operator@example.com', tenantSlug: 'default', tenantId: 'tenant'))],
      child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go('/modules/recovery/blog');
    await tester.pumpAndSettle();
    expect(find.text('This module is not available on mobile.'), findsOneWidget);
    expect(find.text('Compensate'), findsNothing);
  });
}

class _FakeOrders implements OrderRepository {
  const _FakeOrders();
  static const _order = OrderSummary(id: 'order-1', status: 'pending', total: '12.00', currency: 'USD');
  @override
  Future<OrderPage> adminOrders({int page = 1, String? status}) async => const OrderPage(items: [_order], total: 1, hasNext: false);
  @override
  Future<OrderSummary?> adminOrder(String id) async => id == _order.id ? _order : null;
  @override
  Future<OrderPage> storefrontOrders({int page = 1, String? status}) async => throw UnsupportedError('operator surface only');
  @override
  Future<OrderSummary?> storefrontOrder(String id) async => throw UnsupportedError('operator surface only');
}
