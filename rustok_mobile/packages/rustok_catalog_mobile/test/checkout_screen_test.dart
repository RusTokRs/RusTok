import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

void main() {
  testWidgets('an unconfirmed checkout retries the exact input and attempt key', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository();
    final store = _AttemptStore();
    final confirmed = <String>[];
    await _mount(tester, repository, store, confirmed.add);
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Checkout was not confirmed. Retry the same submission or check your orders.'), findsOneWidget);
    expect(find.text('Retry checkout'), findsOneWidget);
    expect(store.cleared, isEmpty);
    expect(tester.widget<TextFormField>(find.widgetWithText(TextFormField, 'Full name')).enabled, isFalse);
    await _submit(tester, 'Retry checkout');
    expect(repository.keys, hasLength(2));
    expect(repository.keys.first, repository.keys.last);
    expect(repository.inputs.first.metadata, repository.inputs.last.metadata);
    expect(store.fingerprints, [checkoutInputFingerprint(repository.inputs.first, 'en')]);
    expect(store.cleared, ['cart']);
    expect(find.text('Order confirmed'), findsOneWidget);
    expect(confirmed, ['cart']);
  });

  testWidgets('the same request reuses durable proof after checkout is remounted', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository();
    final store = _AttemptStore();
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(repository.keys, hasLength(1));
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(repository.keys, hasLength(2));
    expect(repository.keys.first, repository.keys.last);
    expect(store.fingerprints, hasLength(2));
    expect(store.fingerprints.first, store.fingerprints.last);
    expect(store.cleared, ['cart']);
    expect(find.text('Order confirmed'), findsOneWidget);
  });

  testWidgets('proof failures block transmission and allow retry without losing the form', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false);
    final store = _AttemptStore()..failKey = true;
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Checkout retry proof could not be recorded. Retry before submitting.'), findsOneWidget);
    expect(repository.keys, isEmpty);
    expect(find.text('Retry checkout'), findsNothing);
    store.failKey = false;
    await _submit(tester, 'Place order');
    expect(repository.keys, hasLength(1));
    expect(find.text('Order confirmed'), findsOneWidget);
  });

  testWidgets('a locale change cannot reuse an in-flight retry proof', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository();
    final store = _AttemptStore();
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(repository.keys, hasLength(1));
    await _mount(tester, repository, store, (_) {}, locale: 'ru');
    await _submit(tester, 'Retry checkout');
    expect(repository.keys, hasLength(1));
    expect(find.text('This cart already has a submission with different details. Check your orders or restore the original details before retrying.'), findsOneWidget);
    await _mount(tester, repository, store, (_) {});
    await _submit(tester, 'Retry checkout');
    expect(repository.keys, hasLength(2));
    expect(repository.keys.first, repository.keys.last);
    expect(find.text('Order confirmed'), findsOneWidget);
  });

  testWidgets('a completed cart recovers only the saved key and original shipping selection', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, status: 'completed', optionActive: false);
    final store = _AttemptStore();
    final key = await store.keyFor('cart', checkoutInputFingerprint(_input(), 'en'));
    await _mount(tester, repository, store, (_) {});
    expect(find.text('This checkout may already have been submitted.'), findsOneWidget);
    expect(find.text('Recover checkout'), findsOneWidget);
    await _submit(tester, 'Recover checkout');
    await _fill(tester);
    await _submit(tester, 'Retry checkout');
    expect(repository.keys, [key]);
    expect(repository.inputs.single.selections.single.optionId, 'option');
    expect(store.cleared, ['cart']);
    expect(find.text('Order confirmed'), findsOneWidget);
  });

  testWidgets('inactive carts without proof cannot start a new checkout', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, status: 'checking_out');
    final store = _AttemptStore();
    var openedOrders = false;
    await _mount(tester, repository, store, (_) {}, onOpenOrders: () => openedOrders = true);
    expect(find.text('This checkout may already have been submitted.'), findsOneWidget);
    expect(find.text('Recover checkout'), findsNothing);
    expect(find.text('Place order'), findsNothing);
    await _submit(tester, 'Check your orders');
    expect(openedOrders, isTrue);
    expect(repository.keys, isEmpty);
    expect(store.keys, isEmpty);
  });

  testWidgets('proof disappearing during recovery never creates a new checkout', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, status: 'completed');
    final store = _AttemptStore();
    await store.keyFor('cart', checkoutInputFingerprint(_input(), 'en'));
    await _mount(tester, repository, store, (_) {});
    await _submit(tester, 'Recover checkout');
    store.keys.remove('cart');
    await _fill(tester);
    await _submit(tester, 'Retry checkout');
    expect(find.text('No saved checkout attempt was found. Check your orders before starting again.'), findsOneWidget);
    expect(repository.keys, isEmpty);
    expect(store.keys, isEmpty);
  });

  testWidgets('recovery with changed contact data is blocked before transmission', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, status: 'completed');
    final store = _AttemptStore();
    await store.keyFor('cart', checkoutInputFingerprint(_input(), 'en'));
    await _mount(tester, repository, store, (_) {});
    await _submit(tester, 'Recover checkout');
    await _fill(tester);
    final email = find.widgetWithText(TextFormField, 'Email');
    await tester.ensureVisible(email);
    await tester.enterText(email, 'other@example.com');
    await _submit(tester, 'Retry checkout');
    expect(find.text('This cart already has a submission with different details. Check your orders or restore the original details before retrying.'), findsOneWidget);
    expect(repository.keys, isEmpty);
  });

  testWidgets('explicit retryable failures pin the same input and key', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, failure:
      const CheckoutSubmissionFailure(retryable: true, code: 'checkout_temporarily_unavailable'));
    final store = _AttemptStore();
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Checkout is temporarily unavailable. Retry the same submission or check your orders.'), findsOneWidget);
    expect(find.text('Retry checkout'), findsOneWidget);
    expect(store.cleared, isEmpty);
    expect(tester.widget<TextFormField>(find.widgetWithText(TextFormField, 'Full name')).enabled, isFalse);
    repository.failure = null;
    await _submit(tester, 'Retry checkout');
    expect(repository.keys, hasLength(2));
    expect(repository.keys.first, repository.keys.last);
    expect(repository.inputs.first.metadata, repository.inputs.last.metadata);
    expect(store.cleared, ['cart']);
    expect(find.text('Order confirmed'), findsOneWidget);
  });

  testWidgets('an explicit rejection keeps proof and does not offer a futile retry', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, failure:
      const CheckoutSubmissionFailure(retryable: false, code: 'checkout_reconciliation_required'));
    final store = _AttemptStore();
    var openedOrders = false;
    await _mount(tester, repository, store, (_) {}, onOpenOrders: () => openedOrders = true);
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Checkout requires reconciliation. Check your orders before retrying.'), findsOneWidget);
    expect(find.text('Retry checkout'), findsNothing);
    expect(find.text('Place order'), findsNothing);
    expect(store.cleared, isEmpty);
    expect(store.keys, hasLength(1));
    await _submit(tester, 'Check your orders');
    expect(openedOrders, isTrue);
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();
    repository.failure = null;
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(repository.keys, hasLength(2));
    expect(repository.keys.first, repository.keys.last);
    expect(store.cleared, ['cart']);
    expect(find.text('Order confirmed'), findsOneWidget);
  });

  testWidgets('other explicit rejections preserve proof and point to Orders', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, failure:
      const CheckoutSubmissionFailure(retryable: false, code: 'checkout_failed'));
    final store = _AttemptStore();
    await _mount(tester, repository, store, (_) {}, onOpenOrders: () {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Checkout was rejected. Check your orders before starting again.'), findsOneWidget);
    expect(find.text('Check your orders'), findsOneWidget);
    expect(find.text('Retry checkout'), findsNothing);
    expect(store.keys, hasLength(1));
    expect(store.cleared, isEmpty);
  });

  testWidgets('compensation pending remains retryable without creating another attempt', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false, failure:
      const CheckoutSubmissionFailure(retryable: true, code: 'checkout_compensation_pending'));
    final store = _AttemptStore();
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Checkout recovery is still in progress. Check your orders or retry the same submission later.'), findsOneWidget);
    expect(find.text('Retry checkout'), findsOneWidget);
    expect(store.keys, hasLength(1));
    expect(store.cleared, isEmpty);
  });

  testWidgets('confirmation cleanup is independent from retry-proof cleanup', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false);
    final store = _AttemptStore();
    final gate = Completer<void>();
    final confirmed = <String>[];
    await _mount(tester, repository, store, (id) async { confirmed.add(id); await gate.future; });
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Order confirmed'), findsOneWidget);
    expect(confirmed, ['cart']);
    expect(store.cleared, ['cart']);
    expect(store.keys, isEmpty);
    gate.complete();
    await tester.pumpAndSettle();
  });

  testWidgets('a host cleanup failure does not undo a confirmed order or retry-proof cleanup', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false);
    final store = _AttemptStore();
    await _mount(tester, repository, store, (_) async { throw StateError('cleanup failed'); });
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('Order confirmed'), findsOneWidget);
    expect(store.cleared, ['cart']);
    expect(store.keys, isEmpty);
  });

  testWidgets('a changed durable request is blocked and cleanup failure preserves confirmation', (tester) async {
    await _size(tester);
    final repository = _CheckoutRepository(failFirst: false);
    final store = _AttemptStore()..conflict = true;
    await _mount(tester, repository, store, (_) {});
    await _fill(tester);
    await _submit(tester, 'Place order');
    expect(find.text('This cart already has a submission with different details. Check your orders or restore the original details before retrying.'), findsOneWidget);
    expect(repository.keys, isEmpty);
    store.conflict = false;
    store.failClear = true;
    await _submit(tester, 'Place order');
    expect(repository.keys, hasLength(1));
    expect(store.cleared, ['cart']);
    expect(find.text('Order confirmed'), findsOneWidget);
  });
}

Future<void> _size(WidgetTester tester) async {
  tester.view.physicalSize = const Size(800, 1600);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

Future<void> _mount(WidgetTester tester, _CheckoutRepository repository, _AttemptStore store,
    FutureOr<void> Function(String) onConfirmed, {String locale = 'en', VoidCallback? onOpenOrders}) async {
  await tester.pumpWidget(ProviderScope(
    overrides: [storefrontCheckoutRepositoryProvider.overrideWithValue(repository)],
    child: MaterialApp(home: StorefrontCheckoutScreen(cartId: 'cart', expectedCartId: 'cart',
      defaultCountryCode: 'US', locale: locale, attemptStore: store, onBackToCart: () {}, onContinueShopping: () {},
      onOpenOrder: (_) {}, onOpenOrders: onOpenOrders, onConfirmed: onConfirmed)),
  ));
  await tester.pumpAndSettle();
  expect(find.text('Checkout'), findsOneWidget);
}

Future<void> _fill(WidgetTester tester) async {
  for (final field in {'Full name': 'Test Customer', 'Email': 'customer@example.com', 'Phone': '123456',
    'City': 'City', 'Street address': 'Street'}) {
    final finder = find.widgetWithText(TextFormField, field.key);
    await tester.ensureVisible(finder);
    await tester.enterText(finder, field.value);
  }
}

CheckoutInput _input() => const CheckoutInput(cartId: 'cart', fullName: 'Test Customer', email: 'customer@example.com',
  phone: '123456', countryCode: 'US', city: 'City', street: 'Street', postalCode: '', notes: '',
  selections: [CheckoutShippingSelection(profile: 'standard', optionId: 'option')]);

Future<void> _submit(WidgetTester tester, String button) async {
  await tester.ensureVisible(find.text(button));
  await tester.tap(find.text(button));
  await tester.pumpAndSettle();
}

class _AttemptStore implements CheckoutAttemptStore, CheckoutAttemptRecovery {
  final fingerprints = <String>[];
  final cleared = <String>[];
  final keys = <String, String>{};
  bool failKey = false;
  bool failClear = false;
  bool conflict = false;
  @override
  Future<String> keyFor(String cartId, String fingerprint) async {
    if (failKey) throw StateError('storage failed');
    if (conflict) throw const CheckoutAttemptConflict();
    fingerprints.add(fingerprint);
    if (keys.containsKey(cartId)) {
      if (fingerprints.first != fingerprint) throw const CheckoutAttemptConflict();
      return keys[cartId]!;
    }
    return keys[cartId] = newCheckoutAttemptKey();
  }
  @override
  Future<bool> contains(String cartId) async => keys.containsKey(cartId);
  @override
  Future<String?> existing(String cartId, String fingerprint) async {
    if (!keys.containsKey(cartId)) return null;
    if (fingerprints.first != fingerprint) throw const CheckoutAttemptConflict();
    return keys[cartId];
  }
  @override
  Future<void> clear(String cartId) async {
    cleared.add(cartId);
    if (failClear) throw StateError('cleanup failed');
    keys.remove(cartId);
  }
}

class _CheckoutRepository implements StorefrontCheckoutRepository {
  _CheckoutRepository({this.failFirst = true, this.status = 'active', this.optionActive = true, this.failure});
  final bool failFirst;
  final String status;
  final bool optionActive;
  CheckoutSubmissionFailure? failure;
  final keys = <String>[];
  final inputs = <CheckoutInput>[];
  CheckoutCart get cartValue => CheckoutCart(id: 'cart', status: status, currency: 'USD', total: '10',
    lineCount: 1, countryCode: 'US', groups: [CheckoutDeliveryGroup(profile: 'standard', selectedId: 'option',
      options: [CheckoutShippingOption(id: 'option', name: 'Standard', amount: '5', currency: 'USD', active: optionActive)])]);
  @override
  Future<CheckoutCart?> cart(String id) async => cartValue;
  @override
  Future<CheckoutCart> selectShipping(String cartId, List<CheckoutShippingSelection> selections) async => cartValue;
  @override
  Future<CheckoutResult> complete(String idempotencyKey, CheckoutInput input) async {
    keys.add(idempotencyKey);
    inputs.add(input);
    if (failure != null) throw failure!;
    if (failFirst && keys.length == 1) throw StateError('unconfirmed');
    return const CheckoutResult(orderId: 'order', orderStatus: 'pending');
  }
}
