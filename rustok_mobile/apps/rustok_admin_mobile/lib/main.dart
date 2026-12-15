import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:go_router/go_router.dart';

import 'registry/mobile_module_registry.dart';
import 'routes/app_router.dart';

final mobileRegistryReportProvider = Provider((ref) => buildAdaptedMobileModuleRegistryWithReport());
final adminRouterProvider = Provider<GoRouter>((ref) => buildRouter(ref.watch(mobileRegistryReportProvider)));

void main() { runApp(const ProviderScope(child: RusTokAdminMobileApp())); }

class RusTokAdminMobileApp extends ConsumerWidget {
  const RusTokAdminMobileApp({super.key});
  @override
  Widget build(BuildContext context, WidgetRef ref) => MaterialApp.router(
    title: 'RusTok Admin Mobile', theme: ThemeData(useMaterial3: true, colorSchemeSeed: Colors.deepPurple),
    routerConfig: ref.watch(adminRouterProvider),
  );
}
