import 'dart:async';

import 'package:app_graphql/app_graphql.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:go_router/go_router.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';
import 'package:rustok_order_mobile/rustok_order_mobile.dart';
import 'package:rustok_frontend_mobile/app_shell/storefront_context.dart';
import 'package:rustok_frontend_mobile/wiring/storefront_catalog_wiring.dart';
import 'package:rustok_frontend_mobile/routes/storefront_router.dart';

import 'support/fake_pages_repository.dart';
import 'support/storefront_memory_storage.dart';

void main() {
  const orderId = '123e4567-e89b-12d3-a456-426614174000';

  test('account return targets are limited to canonical customer Orders paths', () {
    final list = Uri.parse(storefrontAccountSignInPath());
    expect(list.path, accountPath);
    expect(list.queryParameters['return_to'], ordersPath);
    final detail = storefrontAccountSignInPath(orderId: orderId);
    expect(storefrontAccountReturnPath(Uri.parse(detail)), '/orders/$orderId');
    expect(storefrontAccountReturnPath(Uri.parse('/account?return_to=%2Forders')), '/orders');
    expect(storefrontAccountReturnPath(Uri.parse('/account?return_to=%2Forders&return_to=%2Forders')), isNull);
    expect(storefrontAccountReturnPath(Uri.parse('/elsewhere?return_to=%2Forders')), isNull);
    for (final target in ['https://example.test/orders', '//example.test/orders', '/account', '/orders/../cart',
      '/orders/one/two', '/orders/%2f%2fexample.test', '/orders?id=1', '/orders#fragment', '/orders/', '/orders\n']) {
      expect(storefrontAccountReturnPath(Uri(path: '/account', queryParameters: {'return_to': target})), isNull, reason: target);
    }
  });

  Future<void> mount(WidgetTester tester, GoRouter router, _Auth auth, {MemoryStorefrontStorage? storage,
    AuthSession? session}) async {
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontSecureStorageProvider.overrideWithValue(storage ?? MemoryStorefrontStorage()),
      storefrontAuthRepositoryProvider.overrideWithValue(auth),
      if (session != null) storefrontSessionProvider.overrideWith((ref) async => session),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
  }

  Future<void> signIn(WidgetTester tester) async {
    await tester.enterText(find.widgetWithText(TextFormField, 'Email'), 'customer@example.com');
    await tester.enterText(find.widgetWithText(TextFormField, 'Password'), 'password');
    await tester.tap(find.widgetWithText(FilledButton, 'Sign in'));
    await tester.pumpAndSettle();
  }

  testWidgets('guest order detail returns to that exact order after sign-in', (tester) async {
    final auth = _Auth();
    final orders = _Orders(auth);
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, orderRepository: orders, authRepository: auth);
    await mount(tester, router, auth);
    router.go(storefrontOrderPath(orderId));
    await tester.pumpAndSettle();
    expect(find.text('Sign in to view this order.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    expect(tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex, 3);
    await tester.tap(find.text('Sign in'));
    await tester.pumpAndSettle();
    expect(router.routeInformationProvider.value.uri.path, accountPath);
    expect(storefrontAccountReturnPath(router.routeInformationProvider.value.uri), '/orders/$orderId');
    await signIn(tester);
    expect(auth.signIns, 1);
    expect(orders.details, [orderId, orderId]);
    expect(router.routeInformationProvider.value.uri.path, '/orders/$orderId');
    expect(find.text('Order $orderId'), findsOneWidget);
    expect(tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex, 3);
    await tester.tap(find.text('Back to orders'));
    await tester.pumpAndSettle();
    expect(find.text(orderId), findsOneWidget);
    expect(router.routeInformationProvider.value.uri.path, ordersPath);
  });

  testWidgets('guest list signs in and returns to Orders; an account alias redirects to the list', (tester) async {
    final auth = _Auth();
    final orders = _Orders(auth);
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, orderRepository: orders, authRepository: auth);
    await mount(tester, router, auth);
    router.go('$accountPath/orders');
    await tester.pumpAndSettle();
    expect(router.routeInformationProvider.value.uri.path, ordersPath);
    expect(find.text('Sign in to view your orders.'), findsOneWidget);
    await tester.tap(find.text('Sign in'));
    await tester.pumpAndSettle();
    expect(storefrontAccountReturnPath(router.routeInformationProvider.value.uri), ordersPath);
    await signIn(tester);
    expect(router.routeInformationProvider.value.uri.path, ordersPath);
    expect(find.text(orderId), findsOneWidget);
  });

  testWidgets('an already signed-in account is not automatically redirected from a forbidden order', (tester) async {
    final auth = _Auth()..signedIn = true;
    final orders = _Orders(auth)..alwaysGuest = true;
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, orderRepository: orders, authRepository: auth);
    await mount(tester, router, auth, session: const AuthSession(accessToken: 'token'));
    router.go('$accountPath/orders/$orderId');
    await tester.pumpAndSettle();
    expect(router.routeInformationProvider.value.uri.path, '/orders/$orderId');
    expect(find.text('Sign in to view this order.'), findsOneWidget);
    await tester.tap(find.text('Sign in'));
    await tester.pumpAndSettle();
    expect(router.routeInformationProvider.value.uri.path, accountPath);
    expect(find.byType(AccountScreen), findsOneWidget);
    expect(find.text('Back to order'), findsOneWidget);
    expect(find.text('Sign in to view this order.'), findsNothing);
    await tester.tap(find.text('Back to order'));
    await tester.pumpAndSettle();
    expect(router.routeInformationProvider.value.uri.path, '/orders/$orderId');
    expect(find.text('Sign in to view this order.'), findsOneWidget);
  });

  testWidgets('invalid return targets never navigate away from Account after sign-in', (tester) async {
    final auth = _Auth();
    final orders = _Orders(auth);
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, orderRepository: orders, authRepository: auth);
    await mount(tester, router, auth);
    router.go(Uri(path: accountPath, queryParameters: {'return_to': 'https://example.test'}).toString());
    await tester.pumpAndSettle();
    await signIn(tester);
    expect(router.routeInformationProvider.value.uri.path, accountPath);
    expect(find.byType(AccountScreen), findsOneWidget);
  });

  testWidgets('explicitly rejected account access clears the session and shows sign-in', (tester) async {
    final auth = _Auth()..signedIn = true;
    final store = InMemoryAuthSessionStore();
    const old = AuthSession(accessToken: 'old', refreshToken: 'old-refresh');
    await store.write(old);
    auth.emailError = const AuthFailure(AuthFailureKind.unauthenticated);
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store),
      storefrontSessionProvider.overrideWith((ref) async => store.read()),
      storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    expect(await store.read(), isNull);
    expect(find.widgetWithText(FilledButton, 'Sign in'), findsOneWidget);
    expect(find.byType(AccountScreen), findsNothing);
    expect(find.text('Account details are unavailable.'), findsNothing);
  });

  testWidgets('transient account details errors keep the session and offer retry', (tester) async {
    final auth = _Auth()..signedIn = true;
    final store = InMemoryAuthSessionStore();
    const old = AuthSession(accessToken: 'old', refreshToken: 'old-refresh');
    await store.write(old);
    auth.emailError = StateError('network');
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store),
      storefrontSessionProvider.overrideWith((ref) async => store.read()),
      storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    expect(find.text('Account details are unavailable.'), findsOneWidget);
    expect(find.byType(AccountScreen), findsOneWidget);
    expect(await store.read(), same(old));
    auth.emailError = null;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('customer@example.com'), findsOneWidget);
    expect(find.text('Account details are unavailable.'), findsNothing);
  });

  testWidgets('storefront sign-out retries local cleanup without repeating confirmed logout', (tester) async {
    final auth = _Auth()..signedIn = true;
    final store = _FailingSessionStore();
    const session = AuthSession(accessToken: 'old', refreshToken: 'refresh');
    await store.write(session);
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store),
      storefrontSecureStorageProvider.overrideWithValue(MemoryStorefrontStorage()),
      storefrontSessionProvider.overrideWith((ref) async => store.read()),
      storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Sign out'));
    await tester.pumpAndSettle();
    expect(find.text('Sign-out was confirmed, but this device could not clear the session. Retry.'), findsOneWidget);
    expect(auth.signOuts, 1);
    expect(await store.read(), same(session));
    store.failClear = false;
    await tester.tap(find.text('Sign out'));
    await tester.pumpAndSettle();
    expect(auth.signOuts, 1);
    expect(auth.signOutBearers, ['old']);
    expect(store.clearAttempts, 2);
    expect(await store.read(), isNull);
    expect(find.widgetWithText(FilledButton, 'Sign in'), findsOneWidget);
  });

  testWidgets('a replacement login survives storefront logout without clearing the cart', (tester) async {
    final auth = _Auth()..signedIn = true;
    final store = InMemoryAuthSessionStore();
    const session = AuthSession(accessToken: 'old', refreshToken: 'refresh');
    const replacement = AuthSession(accessToken: 'new', refreshToken: 'new-refresh');
    await store.write(session);
    final cart = _CartStore();
    auth.onSignOut = () async { await store.write(replacement); };
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store),
      storefrontCartIdStoreProvider.overrideWithValue(cart),
      storefrontSessionProvider.overrideWith((ref) async => store.read()),
      storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Sign out'));
    await tester.pumpAndSettle();
    expect(auth.signOuts, 1);
    expect(auth.signOutBearers, ['old']);
    expect(await store.read(), same(replacement));
    expect(cart.clears, 0);
    expect(cart.read(), 'cart');
    expect(find.byType(AccountScreen), findsOneWidget);
  });

  testWidgets('unconfirmed storefront refresh offers explicit reauthentication', (tester) async {
    final auth = _Auth();
    final store = InMemoryAuthSessionStore();
    await store.write(const AuthSession(accessToken: 'old', refreshToken: 'refresh'));
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store),
      storefrontSessionProvider.overrideWith((ref) async {
        final current = await store.read();
        if (current != null) throw RefreshUnconfirmed(current);
        return null;
      }),
      storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    expect(find.text('Session renewal could not be confirmed. Sign in again to continue.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    await tester.tap(find.text('Sign in again'));
    await tester.pumpAndSettle();
    expect(await store.read(), isNull);
    expect(find.widgetWithText(FilledButton, 'Sign in'), findsOneWidget);
  });

  testWidgets('storefront recovery never clears a replacement published after refresh failure', (tester) async {
    final auth = _Auth()..signedIn = true;
    final store = InMemoryAuthSessionStore();
    const old = AuthSession(accessToken: 'old', refreshToken: 'refresh');
    const replacement = AuthSession(accessToken: 'new', refreshToken: 'new-refresh');
    await store.write(old);
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store),
      storefrontSessionProvider.overrideWith((ref) async {
        final current = await store.read();
        if (current != null && current.accessToken == 'old') throw RefreshUnconfirmed(current);
        return current;
      }),
      storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    expect(find.text('Session renewal could not be confirmed. Sign in again to continue.'), findsOneWidget);
    await store.write(replacement);
    await tester.tap(find.text('Sign in again'));
    await tester.pumpAndSettle();
    expect(await store.read(), same(replacement));
    expect(find.byType(AccountScreen), findsOneWidget);
  });

  test('the storefront session provider rechecks access at expiry while open', () async {
    final manager = _ExpiryManager();
    final container = ProviderContainer(overrides: [storefrontSessionManagerProvider.overrideWithValue(manager)]);
    addTearDown(container.dispose);
    container.listen(storefrontSessionProvider, (_, __) {});
    final first = await container.read(storefrontSessionProvider.future);
    expect(first?.accessToken, 'old');
    await manager.rechecked.future.timeout(const Duration(seconds: 3));
    final second = await container.read(storefrontSessionProvider.future);
    expect(second?.accessToken, 'new');
    expect(manager.calls, 2);
  });

  testWidgets('HTTP 401 refreshes account access and retries with the recovered bearer', (tester) async {
    final auth = _Auth()..signedIn = true;
    final store = InMemoryAuthSessionStore();
    final old = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
    const recovered = AuthSession(accessToken: 'new', refreshToken: 'successor');
    await store.write(old);
    final service = _RefreshService(recovered);
    final manager = AuthSessionManager(store: store, refreshTokenService: service);
    auth.emailError = OperationException(linkException: const ServerException(statusCode: 401));
    auth.emailFailOnce = true;
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store), storefrontSessionManagerProvider.overrideWithValue(manager),
      storefrontSessionProvider.overrideWith((ref) async => store.read()), storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    expect(find.text('customer@example.com'), findsOneWidget);
    expect(auth.emailTokens, contains('new'));
    expect(service.calls, 1);
    expect(await store.read(), same(recovered));
  });

  testWidgets('unconfirmed account HTTP 401 offers explicit session recovery', (tester) async {
    final auth = _Auth()..signedIn = true;
    final store = InMemoryAuthSessionStore();
    final old = AuthSession(accessToken: 'old', refreshToken: 'refresh', expiresAt: DateTime.now().add(const Duration(hours: 1)));
    await store.write(old);
    final service = _RefreshService(null)..error = const RefreshUnconfirmed();
    final manager = AuthSessionManager(store: store, refreshTokenService: service);
    auth.emailError = OperationException(linkException: const ServerException(statusCode: 401));
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, authRepository: auth);
    await tester.pumpWidget(ProviderScope(overrides: [
      storefrontAuthSessionStoreProvider.overrideWithValue(store), storefrontSessionManagerProvider.overrideWithValue(manager),
      storefrontSessionProvider.overrideWith((ref) async => store.read()), storefrontAuthRepositoryProvider.overrideWithValue(auth),
    ], child: MaterialApp.router(routerConfig: router)));
    await tester.pumpAndSettle();
    router.go(accountPath);
    await tester.pumpAndSettle();
    expect(find.text('Session renewal could not be confirmed. Sign in again to continue.'), findsOneWidget);
    expect(await store.read(), same(old));
  });

  testWidgets('a failed session write preserves the requested order and allows retry', (tester) async {
    final auth = _Auth();
    final orders = _Orders(auth);
    final storage = MemoryStorefrontStorage();
    final router = buildStorefrontRouter(pagesRepository: absentPagesRepository, orderRepository: orders, authRepository: auth);
    await mount(tester, router, auth, storage: storage);
    router.go(storefrontAccountSignInPath(orderId: orderId));
    await tester.pumpAndSettle();
    storage.failWrite = true;
    await signIn(tester);
    expect(router.routeInformationProvider.value.uri.path, accountPath);
    expect(storefrontAccountReturnPath(router.routeInformationProvider.value.uri), '/orders/$orderId');
    expect(find.text('Sign-in could not be saved on this device. Try again.'), findsOneWidget);
    expect(auth.signIns, 1);
    storage.failWrite = false;
    await signIn(tester);
    expect(auth.signIns, 1);
    expect(router.routeInformationProvider.value.uri.path, '/orders/$orderId');
    expect(find.text('Order $orderId'), findsOneWidget);
  });
}

class _Auth implements AuthRepository {
  bool signedIn = false;
  int signIns = 0;
  int signOuts = 0;
  final signOutBearers = <String?>[];
  Object? emailError;
  bool emailFailOnce = false;
  final emailTokens = <String?>[];
  Future<void> Function()? onSignOut;
  @override
  Future<AuthSession> signIn(String email, String password) async {
    signIns++;
    signedIn = true;
    return const AuthSession(accessToken: 'token', refreshToken: 'refresh');
  }
  @override
  Future<String?> currentEmail({String? accessToken}) async {
    emailTokens.add(accessToken);
    if (emailError != null) { final error = emailError!; if (emailFailOnce) emailError = null; throw error; }
    return signedIn ? 'customer@example.com' : null;
  }
  @override
  Future<void> signOut({String? accessToken}) async {
    signOuts++;
    signOutBearers.add(accessToken);
    if (onSignOut != null) { await onSignOut!(); return; }
    signedIn = false;
  }
}

class _Orders implements OrderRepository {
  _Orders(this.auth);
  final _Auth auth;
  bool alwaysGuest = false;
  final details = <String>[];
  static const _order = OrderSummary(id: '123e4567-e89b-12d3-a456-426614174000',
    status: 'pending', total: '10', currency: 'USD');

  @override
  Future<OrderPage> storefrontOrders({int page = 1, String? status}) async {
    if (!auth.signedIn || alwaysGuest) throw const OrderAccessException(OrderAccess.unauthenticated);
    return const OrderPage(items: [_order], total: 1, hasNext: false);
  }
  @override
  Future<OrderSummary?> storefrontOrder(String id) async {
    details.add(id);
    if (!auth.signedIn || alwaysGuest) throw const OrderAccessException(OrderAccess.unauthenticated);
    return id == _order.id ? _order : null;
  }
  @override
  Future<OrderPage> adminOrders({int page = 1, String? status}) async => throw UnsupportedError('storefront only');
  @override
  Future<OrderSummary?> adminOrder(String id) async => throw UnsupportedError('storefront only');
}

class _FailingSessionStore extends InMemoryAuthSessionStore {
  bool failClear = true;
  int clearAttempts = 0;
  @override
  Future<bool> clearIfCurrentSession(AuthSession session) async {
    clearAttempts++;
    if (failClear) throw StateError('storage unavailable');
    return await super.clearIfCurrentSession(session);
  }
}

class _CartStore implements StorefrontCartIdStore {
  String? value = 'cart';
  int clears = 0;
  @override
  String? read() => value;
  @override
  Future<void> write(String? cartId) async { value = cartId; }
  @override
  Future<void> clear() async { clears++; value = null; }
}

class _RefreshService implements RefreshTokenService {
  _RefreshService(this.result);
  final AuthSession? result;
  Object? error;
  int calls = 0;
  @override
  Future<AuthSession?> refresh(AuthSession session) async { calls++; if (error != null) throw error!; return result; }
}

class _ExpiryManager extends AuthSessionManager {
  _ExpiryManager() : super(store: InMemoryAuthSessionStore(), refreshTokenService: _RefreshService(null));
  int calls = 0;
  final rechecked = Completer<void>();
  @override
  Future<AuthSession?> readValidSession() async {
    calls++;
    if (calls == 1) return AuthSession(accessToken: 'old', expiresAt: DateTime.now().add(const Duration(milliseconds: 150)));
    if (!rechecked.isCompleted) rechecked.complete();
    return const AuthSession(accessToken: 'new');
  }
}
