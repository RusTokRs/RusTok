import 'dart:async';
import 'package:app_graphql/app_graphql.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_admin_mobile/app_shell/app_shell_page.dart';
import 'package:rustok_admin_mobile/app_shell/auth_bootstrap.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';

void main() {
  Widget _wrap({
    required dynamic override,
    Widget? child,
  }) {
    return ProviderScope(
      overrides: [override],
      child: MaterialApp(
        home: AppShellPage(
          child: child ?? const Text('module-content'),
        ),
      ),
    );
  }

  testWidgets('shows loading while bootstrap probe is pending', (tester) async {
    final completer = Completer<BootstrapProbeResult>();
    await tester.pumpWidget(
      _wrap(
        override: authBootstrapProbeProvider.overrideWith(
          (ref) => completer.future,
        ),
      ),
    );

    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    completer.complete(const BootstrapProbeResult.unauthenticated());
    await tester.pumpAndSettle();
  });

  testWidgets('shows unauthenticated message', (tester) async {
    await tester.pumpWidget(
      _wrap(
        override: authBootstrapProbeProvider.overrideWith(
          (ref) async => const BootstrapProbeResult.unauthenticated(),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Sign in to RusTok'), findsOneWidget);
    expect(find.text('Email'), findsOneWidget);
    expect(find.text('Password'), findsOneWidget);
    expect(find.text('module-content'), findsNothing);
  });

  testWidgets('shows module content and auth context when authenticated', (
    tester,
  ) async {
    await tester.pumpWidget(
      _wrap(
        override: authBootstrapProbeProvider.overrideWith(
          (ref) async => const BootstrapProbeResult.authenticated(
            userEmail: 'user@example.com',
            tenantSlug: 'tenant-a',
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('module-content'), findsOneWidget);
    expect(find.text('me: user@example.com'), findsOneWidget);
    expect(find.textContaining('tenant: tenant-a'), findsOneWidget);
  });

  testWidgets('a failed admin session write retries the same sign-in session', (tester) async {
    final store = _FailingStore();
    final auth = _Auth();
    await tester.pumpWidget(ProviderScope(overrides: [
      authBootstrapProbeProvider.overrideWith((ref) async => const BootstrapProbeResult.unauthenticated()),
      authRepositoryProvider.overrideWithValue(auth), authSessionStoreProvider.overrideWithValue(store),
    ], child: const MaterialApp(home: AppShellPage(child: Text('module-content')))));
    await tester.pumpAndSettle();
    await tester.enterText(find.widgetWithText(TextFormField, 'Email'), 'operator@example.com');
    await tester.enterText(find.widgetWithText(TextFormField, 'Password'), 'secret');
    await tester.tap(find.widgetWithText(FilledButton, 'Sign in'));
    await tester.pumpAndSettle();
    expect(find.text('Sign-in could not be saved on this device. Try again.'), findsOneWidget);
    expect(auth.calls, 1);
    expect(store.attempts, [auth.session]);
    store.fail = false;
    await tester.tap(find.widgetWithText(FilledButton, 'Sign in'));
    await tester.pumpAndSettle();
    expect(auth.calls, 1);
    expect(store.attempts, [auth.session, auth.session]);
    expect(await store.read(), same(auth.session));
  });

  testWidgets('admin sign-out retries local cleanup without repeating confirmed logout', (tester) async {
    final store = _FailingStore()..fail = false;
    final auth = _Auth();
    await store.write(auth.session);
    store.failClear = true;
    await tester.pumpWidget(ProviderScope(overrides: [
      authBootstrapProbeProvider.overrideWith((ref) async => const BootstrapProbeResult.authenticated(userEmail: 'operator@example.com')),
      authSessionProvider.overrideWith((ref) async => store.read()),
      authRepositoryProvider.overrideWithValue(auth), authSessionStoreProvider.overrideWithValue(store),
    ], child: const MaterialApp(home: AppShellPage(child: Text('module-content')))));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Sign out'));
    await tester.pumpAndSettle();
    expect(find.text('Sign-out was confirmed, but this device could not clear the session. Retry.'), findsOneWidget);
    expect(auth.signOuts, 1);
    expect(await store.read(), same(auth.session));
    store.failClear = false;
    await tester.tap(find.byTooltip('Sign out'));
    await tester.pumpAndSettle();
    expect(auth.signOuts, 1);
    expect(auth.signOutBearers, ['token']);
    expect(store.clearAttempts, 2);
    expect(await store.read(), isNull);
  });

  testWidgets('unconfirmed admin refresh offers explicit reauthentication', (tester) async {
    final store = InMemoryAuthSessionStore();
    await store.write(const AuthSession(accessToken: 'old', refreshToken: 'refresh'));
    await tester.pumpWidget(ProviderScope(overrides: [
      authSessionStoreProvider.overrideWithValue(store),
      authSessionProvider.overrideWith((ref) async {
        final current = await store.read();
        if (current != null) throw RefreshUnconfirmed(current);
        return null;
      }),
    ], child: const MaterialApp(home: AppShellPage(child: Text('module-content')))));
    await tester.pumpAndSettle();
    expect(find.text('Session renewal could not be confirmed. Sign in again to continue.'), findsOneWidget);
    expect(find.text('Retry bootstrap'), findsNothing);
    await tester.tap(find.text('Sign in again'));
    await tester.pumpAndSettle();
    expect(await store.read(), isNull);
    expect(find.text('Sign in to RusTok'), findsOneWidget);
  });

  testWidgets('admin recovery never clears a replacement published after refresh failure', (tester) async {
    final store = InMemoryAuthSessionStore();
    const old = AuthSession(accessToken: 'old', refreshToken: 'refresh');
    const replacement = AuthSession(accessToken: 'new', refreshToken: 'new-refresh');
    await store.write(old);
    await tester.pumpWidget(ProviderScope(overrides: [
      authSessionStoreProvider.overrideWithValue(store),
      authSessionProvider.overrideWith((ref) async {
        final current = await store.read();
        if (current != null && current.accessToken == 'old') throw RefreshUnconfirmed(current);
        return current;
      }),
      authBootstrapProbeProvider.overrideWith((ref) async {
        final current = await ref.watch(authSessionProvider.future);
        return current == null ? const BootstrapProbeResult.unauthenticated() :
          const BootstrapProbeResult.authenticated(userEmail: 'replacement@example.com');
      }),
    ], child: const MaterialApp(home: AppShellPage(child: Text('module-content')))));
    await tester.pumpAndSettle();
    expect(find.text('Session renewal could not be confirmed. Sign in again to continue.'), findsOneWidget);
    await store.write(replacement);
    await tester.tap(find.text('Sign in again'));
    await tester.pumpAndSettle();
    expect(await store.read(), same(replacement));
    expect(find.text('module-content'), findsOneWidget);
  });

  testWidgets('shows error fallback with retry button', (tester) async {
    await tester.pumpWidget(
      _wrap(
        override: authBootstrapProbeProvider.overrideWith((ref) async {
          throw StateError('boom');
        }),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Failed to initialize host context.'), findsOneWidget);
    expect(find.text('Retry bootstrap'), findsOneWidget);
  });
}

class _Auth implements AuthRepository {
  int calls = 0;
  int signOuts = 0;
  final signOutBearers = <String?>[];
  final session = const AuthSession(accessToken: 'token', refreshToken: 'refresh');
  @override
  Future<AuthSession> signIn(String email, String password) async { calls++; return session; }
  @override
  Future<String?> currentEmail({String? accessToken}) async => null;
  @override
  Future<void> signOut({String? accessToken}) async { signOuts++; signOutBearers.add(accessToken); }
}

class _FailingStore extends InMemoryAuthSessionStore {
  bool fail = true;
  bool failClear = false;
  int clearAttempts = 0;
  final attempts = <AuthSession>[];
  @override
  Future<void> write(AuthSession session) async {
    attempts.add(session);
    if (fail) throw StateError('storage unavailable');
    await super.write(session);
  }
  @override
  Future<bool> clearIfCurrentSession(AuthSession session) async {
    clearAttempts++;
    if (failClear) throw StateError('storage unavailable');
    return await super.clearIfCurrentSession(session);
  }
}
