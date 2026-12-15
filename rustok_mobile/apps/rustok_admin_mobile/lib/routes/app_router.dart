import 'package:app_module_contracts/app_module_contracts.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:go_router/go_router.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';

import '../app_shell/app_shell_page.dart';
import '../app_shell/auth_bootstrap.dart';
import '../registry/mobile_module_icons.dart';
import '../registry/module_entry_adapter.dart';
import '../registry/registry_adaptation_summary.dart';
import 'registry_warnings_card.dart';

const operatorHomePath = '/';
const ordersPath = '/orders';

GoRouter buildRouter(ModuleRegistryAdaptationResult registryReport,
    {OrderRepository? orderRepository, AuthRepository? authRepository}) {
  return GoRouter(initialLocation: operatorHomePath, routes: [
    ShellRoute(builder: (context, state, child) => Consumer(builder: (context, ref, _) => ProviderScope(
      overrides: [
        orderRepositoryProvider.overrideWithValue(orderRepository ?? ref.watch(adminOrderRepositoryProvider)),
        authRepositoryProvider.overrideWithValue(authRepository ?? ref.watch(adminAuthRepositoryProvider)),
      ], child: AppShellPage(child: child),
    )), routes: [
      GoRoute(path: operatorHomePath, builder: (context, state) => OperatorHomePage(
        moduleRoutes: registryReport.routes, adaptationSummary: buildRegistryAdaptationSummary(registryReport))),
      GoRoute(path: modulesRootPath, redirect: (_, __) => operatorHomePath),
      GoRoute(path: ordersPath, builder: (context, state) => _ordersSurface(context).build(const MobileSurfaceRoute()),
        routes: [GoRoute(path: ':id', builder: (context, state) => _ordersSurface(context).build(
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

MobileSurfaceRegistry<Widget> _registrations(BuildContext context) => MobileSurfaceRegistry({
  'rustok_order': _ordersSurface(context),
});

const operatorModuleKeys = <String>{'rustok_order'};

class OperatorHomePage extends StatelessWidget {
  const OperatorHomePage({super.key, required this.moduleRoutes, required this.adaptationSummary});
  final List<ModuleRouteEntry> moduleRoutes;
  final RegistryAdaptationSummary adaptationSummary;
  @override
  Widget build(BuildContext context) => ListView(padding: const EdgeInsets.all(16), children: [
    Text('Business operations', style: Theme.of(context).textTheme.headlineMedium),
    RegistryWarningsCard(summary: adaptationSummary),
    for (final route in moduleRoutes.where((route) => operatorModuleKeys.contains(route.moduleKey)))
      Card(child: ListTile(leading: Icon(iconForModuleRoute(route)), title: Text(route.navTitle),
        subtitle: Text(ordersPath), trailing: const Icon(Icons.chevron_right), onTap: () => context.go(ordersPath))),
    if (!moduleRoutes.any((route) => operatorModuleKeys.contains(route.moduleKey)))
      const Text('No business modules are available.'),
  ]);
}
