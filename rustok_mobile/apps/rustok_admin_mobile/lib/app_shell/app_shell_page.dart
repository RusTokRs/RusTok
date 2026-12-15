import 'package:app_graphql/app_graphql.dart';
import 'package:flutter/material.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';

import 'auth_bootstrap.dart';

class AppShellPage extends ConsumerWidget {
  const AppShellPage({super.key, required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final probe = ref.watch(authBootstrapProbeProvider);
    return Scaffold(
      appBar: AppBar(title: const Text('RusTok Admin Mobile'), actions: [
        if (probe.asData?.value.isAuthenticated == true) SignOutButton(onSignOut: () async {
          final container = ProviderScope.containerOf(context, listen: false);
          final session = container.read(authSessionProvider).asData?.value;
          await container.read(signOutCoordinatorProvider).signOut(
            repository: container.read(authRepositoryProvider), store: container.read(authSessionStoreProvider), session: session);
          container.invalidate(authSessionProvider);
          container.invalidate(authBootstrapProbeProvider);
        }),
      ]),
      body: probe.when(
        data: (data) {
          if (!data.isAuthenticated) {
            return const _UnauthenticatedView();
          }
          return Column(
            children: [
              if (kDebugMode) _AuthContextBanner(data: data),
              Expanded(
                child: Material(
                  color: Colors.transparent,
                  child: child,
                ),
              ),
            ],
          );
        },
        loading: () => const Center(child: CircularProgressIndicator()),
        error: (error, _) {
          if (error is RefreshUnconfirmed) {
            final target = error.session;
            return AuthSessionRecoveryView(onSignInAgain: () async {
              final container = ProviderScope.containerOf(context, listen: false);
              await discardStoredAuthSession(container.read(authSessionStoreProvider), expected: target);
              container.invalidate(authSessionProvider);
              container.invalidate(authBootstrapProbeProvider);
            });
          }
          return _BootstrapErrorView(onRetry: () {
            ref.invalidate(authSessionProvider);
            ref.invalidate(authBootstrapProbeProvider);
          });
        },
      ),
    );
  }
}

class _UnauthenticatedView extends ConsumerWidget {
  const _UnauthenticatedView();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    return SignInScreen(title: 'Sign in to RusTok', onSignedIn: (session) async {
      final container = ProviderScope.containerOf(context, listen: false);
      await container.read(authSessionStoreProvider).write(session);
      container.invalidate(authSessionProvider);
      container.invalidate(authBootstrapProbeProvider);
    });
  }
}

class _BootstrapErrorView extends StatelessWidget {
  const _BootstrapErrorView({required this.onRetry});

  final VoidCallback onRetry;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          const Text('Failed to initialize host context.'),
          const SizedBox(height: 12),
          FilledButton(onPressed: onRetry, child: const Text('Retry bootstrap')),
        ],
      ),
    );
  }
}

class _AuthContextBanner extends StatelessWidget {
  const _AuthContextBanner({required this.data});

  final BootstrapProbeResult data;

  @override
  Widget build(BuildContext context) {
    final meEmail = data.userEmail ?? 'unknown';
    final tenantSlug = data.tenantSlug ?? 'unknown';
    final permissionsCount = data.grantedPermissions.length;
    return Material(
      color: Theme.of(context).colorScheme.surfaceContainerHighest,
      child: ListTile(
        dense: true,
        title: Text('me: $meEmail'),
        subtitle: Text('tenant: $tenantSlug · permissions: $permissionsCount'),
      ),
    );
  }
}
