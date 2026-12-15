import 'dart:async';

import 'package:app_graphql/app_graphql.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';

void main() {
  Future<void> mount(WidgetTester tester, _Auth auth, Future<void> Function(AuthSession) onSignedIn) async {
    await tester.pumpWidget(ProviderScope(overrides: [authRepositoryProvider.overrideWithValue(auth)],
      child: MaterialApp(home: Scaffold(body: SignInScreen(onSignedIn: onSignedIn)))));
    await tester.pumpAndSettle();
  }

  Future<void> fill(WidgetTester tester, {String email = 'user@example.com', String password = 'secret'}) async {
    await tester.enterText(find.widgetWithText(TextFormField, 'Email'), email);
    await tester.enterText(find.widgetWithText(TextFormField, 'Password'), password);
  }

  Future<void> submit(WidgetTester tester) async {
    await tester.tap(find.widgetWithText(FilledButton, 'Sign in'));
    await tester.pumpAndSettle();
  }

  testWidgets('credential rejection, rate limit and transient errors are distinct', (tester) async {
    final auth = _Auth();
    final published = <AuthSession>[];
    await mount(tester, auth, (session) async => published.add(session));
    await fill(tester);
    auth.error = OperationException(graphqlErrors: [GraphQLError(message: 'private detail', extensions: {'code': 'UNAUTHENTICATED'})]);
    await submit(tester);
    expect(find.text('Sign-in failed. Check your credentials and try again.'), findsOneWidget);
    expect(find.text('private detail'), findsNothing);
    auth.error = const AuthFailure(AuthFailureKind.rateLimited, retryAfter: 42);
    await submit(tester);
    expect(find.text('Too many sign-in attempts. Try again in 42 seconds.'), findsOneWidget);
    auth.error = const AuthFailure(AuthFailureKind.rateLimited);
    await submit(tester);
    expect(find.text('Too many sign-in attempts. Try again later.'), findsOneWidget);
    auth.error = const AuthFailure(AuthFailureKind.unavailable);
    await submit(tester);
    expect(find.text('Sign-in is temporarily unavailable. Try again.'), findsOneWidget);
    auth.error = OperationException(graphqlErrors: [GraphQLError(message: 'network detail')]);
    await submit(tester);
    expect(find.text('Sign-in could not be confirmed. Check your connection and try again.'), findsOneWidget);
    expect(find.text('network detail'), findsNothing);
    expect(published, isEmpty);
  });

  testWidgets('a failed host publication retries the same session without signing in again', (tester) async {
    final auth = _Auth();
    final published = <AuthSession>[];
    var fail = true;
    await mount(tester, auth, (session) async {
      published.add(session);
      if (fail) throw StateError('storage unavailable');
    });
    await fill(tester);
    await submit(tester);
    expect(find.text('Sign-in could not be saved on this device. Try again.'), findsOneWidget);
    expect(auth.calls, 1);
    expect(published, [auth.sessions.single]);
    fail = false;
    await submit(tester);
    expect(auth.calls, 1);
    expect(published, [auth.sessions.single, auth.sessions.single]);
    expect(find.text('Sign-in could not be saved on this device. Try again.'), findsNothing);
  });

  testWidgets('editing credentials discards the pending session and signs in afresh', (tester) async {
    final auth = _Auth();
    final published = <AuthSession>[];
    var fail = true;
    await mount(tester, auth, (session) async {
      published.add(session);
      if (fail) throw StateError('storage unavailable');
    });
    await fill(tester);
    await submit(tester);
    await tester.enterText(find.widgetWithText(TextFormField, 'Password'), 'changed');
    fail = false;
    await submit(tester);
    expect(auth.calls, 2);
    expect(published.map((session) => session.accessToken), ['token-1', 'token-2']);
    expect(auth.passwords, ['secret', 'changed']);
  });

  testWidgets('an expired pending session is replaced instead of publishing stale credentials', (tester) async {
    final auth = _Auth()..expiredFirst = true;
    var fail = true;
    final published = <AuthSession>[];
    await mount(tester, auth, (session) async {
      published.add(session);
      if (fail) throw StateError('storage unavailable');
    });
    await fill(tester);
    await submit(tester);
    fail = false;
    await submit(tester);
    expect(auth.calls, 2);
    expect(published.map((session) => session.accessToken), ['token-1', 'token-2']);
  });

  testWidgets('a disposed screen never publishes a late sign-in result', (tester) async {
    final auth = _Auth()..pending = Completer<AuthSession>();
    var published = 0;
    await mount(tester, auth, (_) async { published++; });
    await fill(tester);
    await tester.tap(find.widgetWithText(FilledButton, 'Sign in'));
    await tester.pump();
    await tester.pumpWidget(const SizedBox.shrink());
    auth.pending!.complete(const AuthSession(accessToken: 'late'));
    await tester.pump();
    expect(published, 0);
  });

  testWidgets('account sign-out separates local cleanup and rate-limit failures', (tester) async {
    Object error = const SignOutLocalFailure();
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: AccountScreen(email: 'user@example.com',
      onOrders: () {}, onSignOut: () async { throw error; }))));
    await tester.tap(find.text('Sign out'));
    await tester.pumpAndSettle();
    expect(find.text('Sign-out was confirmed, but this device could not clear the session. Retry.'), findsOneWidget);
    error = const AuthFailure(AuthFailureKind.rateLimited, retryAfter: 42);
    await tester.tap(find.text('Sign out'));
    await tester.pumpAndSettle();
    expect(find.text('Too many sign-out attempts. Try again in 42 seconds.'), findsOneWidget);
    expect(find.text('Sign-out was confirmed, but this device could not clear the session. Retry.'), findsNothing);
  });

  testWidgets('sign-out icon reports transient failures without raw diagnostics', (tester) async {
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: SignOutButton(onSignOut: () async {
      throw OperationException(graphqlErrors: [GraphQLError(message: 'private detail', extensions: {'code': 'INTERNAL_ERROR'})]);
    }))));
    await tester.tap(find.byTooltip('Sign out'));
    await tester.pumpAndSettle();
    expect(find.text('Sign-out is temporarily unavailable. Retry to end this session.'), findsOneWidget);
    expect(find.text('private detail'), findsNothing);
  });

  testWidgets('session recovery retries a failed local discard explicitly', (tester) async {
    var calls = 0;
    var fail = true;
    await tester.pumpWidget(MaterialApp(home: Scaffold(body: AuthSessionRecoveryView(onSignInAgain: () async {
      calls++;
      if (fail) throw StateError('storage unavailable');
    }))));
    expect(find.text('Session renewal could not be confirmed. Sign in again to continue.'), findsOneWidget);
    await tester.tap(find.text('Sign in again'));
    await tester.pumpAndSettle();
    expect(find.text('Session could not be cleared on this device. Retry.'), findsOneWidget);
    fail = false;
    await tester.tap(find.text('Sign in again'));
    await tester.pumpAndSettle();
    expect(calls, 2);
    expect(find.text('Session could not be cleared on this device. Retry.'), findsNothing);
  });

  testWidgets('validation does not call the repository and in-flight submissions are single-flight', (tester) async {
    final auth = _Auth()..pending = Completer<AuthSession>();
    await mount(tester, auth, (_) async {});
    await fill(tester, email: 'invalid', password: '');
    await submit(tester);
    expect(auth.calls, 0);
    expect(find.text('Enter a valid email'), findsOneWidget);
    expect(find.text('Enter your password'), findsOneWidget);
    await fill(tester);
    await tester.tap(find.widgetWithText(FilledButton, 'Sign in'));
    await tester.pump();
    expect(tester.widget<FilledButton>(find.byType(FilledButton)).onPressed, isNull);
    await tester.tap(find.byType(FilledButton));
    await tester.pump();
    expect(auth.calls, 1);
    auth.pending!.complete(const AuthSession(accessToken: 'done'));
    await tester.pumpAndSettle();
  });
}

class _Auth implements AuthRepository {
  int calls = 0;
  Object? error;
  Completer<AuthSession>? pending;
  bool expiredFirst = false;
  final sessions = <AuthSession>[];
  final passwords = <String>[];
  @override
  Future<AuthSession> signIn(String email, String password) async {
    calls++;
    passwords.add(password);
    if (error != null) throw error!;
    if (pending != null) return pending!.future;
    final session = AuthSession(accessToken: 'token-$calls', refreshToken: 'refresh-$calls',
      expiresAt: expiredFirst && calls == 1 ? DateTime.now().subtract(const Duration(seconds: 1)) : null);
    sessions.add(session);
    return session;
  }
  @override
  Future<String?> currentEmail({String? accessToken}) async => null;
  @override
  Future<void> signOut({String? accessToken}) async {}
}
