import 'package:app_module_contracts/app_module_contracts.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:go_router/go_router.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_notifications_mobile/rustok_notifications_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';

import '../app_shell/app_shell_page.dart';
import '../app_shell/auth_bootstrap.dart';
import '../registry/mobile_module_icons.dart';
import '../registry/module_entry_adapter.dart';
import '../registry/registry_adaptation_summary.dart';
import 'registry_warnings_card.dart';

const operatorHomePath = '/';
const ordersPath = '/orders';
const notificationsPath = '/notifications';

/// Canonical home destinations for business-operator module surfaces.
/// Home tiles and module routes resolve through this one map; no module
/// tile may hardcode another module's path.
const operatorModulePaths = <String, String>{
  'rustok_order': ordersPath,
  'rustok_notifications': notificationsPath,
};

GoRouter buildRouter(ModuleRegistryAdaptationResult registryReport,
    {OrderRepository? orderRepository, AuthRepository? authRepository,
    NotificationRepository? notificationRepository}) {
  return GoRouter(initialLocation: operatorHomePath, routes: [
    ShellRoute(builder: (context, state, child) => Consumer(builder: (context, ref, _) => ProviderScope(
      overrides: [
        orderRepositoryProvider.overrideWithValue(orderRepository ?? ref.watch(adminOrderRepositoryProvider)),
        authRepositoryProvider.overrideWithValue(authRepository ?? ref.watch(adminAuthRepositoryProvider)),
        notificationRepositoryProvider.overrideWithValue(
            notificationRepository ?? ref.watch(adminNotificationRepositoryProvider)),
      ], child: AppShellPage(child: child),
    )), routes: [
      GoRoute(path: operatorHomePath, builder: (context, state) => OperatorHomePage(
        moduleRoutes: registryReport.routes, adaptationSummary: buildRegistryAdaptationSummary(registryReport))),
      GoRoute(path: modulesRootPath, redirect: (_, __) => operatorHomePath),
      GoRoute(path: ordersPath, builder: (context, state) => _ordersSurface(context).build(const MobileSurfaceRoute()),
        routes: [GoRoute(path: ':id', builder: (context, state) => _ordersSurface(context).build(
          MobileSurfaceRoute(pathParameters: state.pathParameters)))]),
      GoRoute(path: notificationsPath, builder: (context, state) =>
          _notificationsSurface(context).build(const MobileSurfaceRoute()),
        routes: [GoRoute(path: ':groupKey', builder: (context, state) => _notificationsSurface(context).build(
          MobileSurfaceRoute(pathParameters: state.pathParameters)))]),
      GoRoute(path: '$modulesRootPath/:routeSegment', builder: (context, state) {
        final segment = state.pathParameters['routeSegment'];
        final entry = _entryFor(registryReport.routes, segment);
        final registration = entry == null ? null : _registrations(context).resolve(entry.moduleKey);
        if (registration == null) return const Center(child: Text('This module is not available on mobile.'));
        return registration.build(MobileSurfaceRoute(pathParameters: state.pathParameters));
      }, routes: [GoRoute(path: ':id', builder: (context, state) {
        final segment = state.pathParameters['routeSegment'];
        final entry = _entryFor(registryReport.routes, segment);
        final registration = entry == null ? null : _registrations(context).resolve(entry.moduleKey);
        if (registration == null) return const Center(child: Text('This module is not available on mobile.'));
        return registration.build(MobileSurfaceRoute(pathParameters: state.pathParameters));
      })]),
    ]),
  ]);
}

ModuleRouteEntry? _entryFor(List<ModuleRouteEntry> routes, String? segment) {
  for (final route in routes) { if (route.routeSegment == segment) return route; }
  return null;
}

MobileSurface<Widget> _ordersSurface(BuildContext context) => MobileSurface<Widget>(build: (route) {
  final id = route.pathParameters['id'];
  return id == null || id.isEmpty
    ? OrdersScreen(surface: OrderSurface.admin, onOpenOrder: (value) => context.go('$ordersPath/${Uri.encodeComponent(value)}'))
    : OrderScreen(surface: OrderSurface.admin, id: id, onBack: () => context.go(ordersPath));
});

MobileSurface<Widget> _notificationsSurface(BuildContext context) => MobileSurface<Widget>(build: (route) {
  final groupKey = route.pathParameters['groupKey'] ?? route.pathParameters['id'] ?? '';
  if (groupKey.isEmpty) {
    return NotificationsScreen(
      onOpenGroup: (value) => context.go('$notificationsPath/${Uri.encodeComponent(value)}'));
  }
  return NotificationGroupScreen(groupKey: groupKey,
    onBack: () => context.go(notificationsPath),
    onOpenRoute: (value) {
      // Operator surfaces open only routes the admin host itself can mount;
      // every other owner route fails closed with explicit feedback.
      final target = _operatorNotificationRoute(value);
      if (target != null) { context.go(target); return; }
      ScaffoldMessenger.of(context).showSnackBar(const SnackBar(
        content: Text('This notification target is not available on mobile.')));
    });
});

String? _operatorNotificationRoute(String raw) {
  final value = raw.trim();
  if (value.isEmpty || !value.startsWith('/') || value.startsWith('//') || value.contains('#')) return null;
  final uri = Uri.tryParse(value);
  if (uri == null || uri.hasScheme || uri.hasAuthority || uri.hasFragment) return null;
  final segments = uri.pathSegments.toList();
  if (segments.isNotEmpty && segments.last.isEmpty) segments.removeLast();
  if (segments.isEmpty || segments.any((segment) => segment.isEmpty || segment == '.' || segment == '..')) return null;
  if (segments.first == 'modules') segments.removeAt(0);
  if (segments.isEmpty) return null;
  return switch (segments.first) {
    'orders' when segments.length == 2 => '$ordersPath/${Uri.encodeComponent(segments[1])}',
    'orders' when segments.length == 1 && uri.queryParameters.isEmpty => ordersPath,
    'notifications' when segments.length == 1 && uri.queryParameters.isEmpty => notificationsPath,
    _ => null,
  };
}

MobileSurfaceRegistry<Widget> _registrations(BuildContext context) => MobileSurfaceRegistry({
  'rustok_order': _ordersSurface(context),
  'rustok_notifications': _notificationsSurface(context),
});

class OperatorHomePage extends StatelessWidget {
  const OperatorHomePage({super.key, required this.moduleRoutes, required this.adaptationSummary});
  final List<ModuleRouteEntry> moduleRoutes;
  final RegistryAdaptationSummary adaptationSummary;
  @override
  Widget build(BuildContext context) => ListView(padding: const EdgeInsets.all(16), children: [
    Text('Business operations', style: Theme.of(context).textTheme.headlineMedium),
    RegistryWarningsCard(summary: adaptationSummary),
    for (final route in moduleRoutes.where((route) => operatorModulePaths.containsKey(route.moduleKey)))
      Card(child: ListTile(leading: Icon(iconForModuleRoute(route)), title: Text(route.navTitle),
        subtitle: Text(operatorModulePaths[route.moduleKey]!), trailing: const Icon(Icons.chevron_right),
        onTap: () => context.go(operatorModulePaths[route.moduleKey]!))),
    if (!moduleRoutes.any((route) => operatorModulePaths.containsKey(route.moduleKey)))
      const Text('No business modules are available.'),
  ]);
}
