import 'package:app_module_contracts/app_module_contracts.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_admin_mobile/registry/module_entry_adapter.dart';
import 'package:rustok_admin_mobile/registry/registry_adaptation_summary.dart';
import 'package:rustok_admin_mobile/routes/app_router.dart';

void main() {
  Widget wrap(Widget child) => MaterialApp(home: Scaffold(body: child));

  testWidgets('shows adaptation warning card when rejected counters are non-zero', (tester) async {
    await tester.pumpWidget(wrap(const OperatorHomePage(moduleRoutes: [], adaptationSummary:
      RegistryAdaptationSummary(hasWarnings: true, message: 'Rejected modules: 2 · Rejected child pages: 1'))));
    expect(find.text('Registry adaptation warnings'), findsOneWidget);
    expect(find.text('Rejected modules: 2 · Rejected child pages: 1'), findsOneWidget);
  });

  testWidgets('does not show adaptation warning card when counters are zero', (tester) async {
    await tester.pumpWidget(wrap(const OperatorHomePage(moduleRoutes: [], adaptationSummary:
      RegistryAdaptationSummary(hasWarnings: false, message: 'Registry adaptation completed with no rejected entries.'))));
    expect(find.text('Registry adaptation warnings'), findsNothing);
  });

  testWidgets('renders business entries with their canonical paths and excludes technical modules', (tester) async {
    const routes = <ModuleRouteEntry>[
      ModuleRouteEntry(moduleKey: 'rustok_order', surfaceKind: MobileSurfaceKind.admin,
        routeSegment: 'orders', localeNamespace: 'order', permissions: [], path: '/modules/orders',
        navTitle: 'Orders', navIcon: 'receipt_long', childRoutes: []),
      ModuleRouteEntry(moduleKey: 'rustok_notifications', surfaceKind: MobileSurfaceKind.admin,
        routeSegment: 'notifications', localeNamespace: 'notifications', permissions: [], path: '/modules/notifications',
        navTitle: 'Notifications', navIcon: 'module', childRoutes: []),
      ModuleRouteEntry(moduleKey: 'rustok_modules', surfaceKind: MobileSurfaceKind.admin,
        routeSegment: 'modules', localeNamespace: 'modules', permissions: [], path: '/modules/modules',
        navTitle: 'Technical modules', navIcon: 'extension', childRoutes: []),
    ];
    await tester.pumpWidget(wrap(const OperatorHomePage(moduleRoutes: routes, adaptationSummary:
      RegistryAdaptationSummary(hasWarnings: false, message: 'Registry adaptation completed with no rejected entries.'))));
    expect(find.text('Orders'), findsOneWidget);
    expect(find.text('/orders'), findsOneWidget);
    expect(find.text('Notifications'), findsOneWidget);
    expect(find.text('/notifications'), findsOneWidget);
    expect(find.text('Technical modules'), findsNothing);
  });
}
