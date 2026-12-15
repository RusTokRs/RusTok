import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

void main() {
  const option = CheckoutShippingOption(
    id: 'option', name: 'Standard', amount: '5', currency: 'USD', active: true,
  );
  CheckoutDeliveryGroup group(String profile, {String? seller, String? selected}) =>
    CheckoutDeliveryGroup(profile: profile, sellerId: seller, selectedId: selected, options: const [option]);
  CheckoutCart cart(List<CheckoutDeliveryGroup> groups) => CheckoutCart(
    id: 'cart', status: 'active', currency: 'USD', total: '10', lineCount: 1, groups: groups,
  );

  test('group identity and selections normalize seller and profile', () {
    final value = cart([group(' standard ', seller: ' seller ', selected: 'option')]);
    expect(value.addressable, isTrue);
    expect(value.deliveryReady, isTrue);
    expect(checkoutSelections(value), [isA<CheckoutShippingSelection>()
      .having((item) => item.profile, 'profile', 'standard')
      .having((item) => item.sellerId, 'seller', 'seller')]);
    expect(group(' standard ', seller: ' seller ').key, group('standard', seller: 'seller').key);
    expect(group('standard', seller: '  ').key, group('standard').key);
    expect(checkoutSelections(cart([group('standard', seller: '  ', selected: 'option')]))!.single.sellerId, isNull);
  });

  test('duplicate groups and unavailable selections fail closed', () {
    expect(cart([group('standard'), group(' standard ', seller: ' ')]).addressable, isFalse);
    expect(checkoutSelections(cart([group('standard'), group('standard')])), isNull);
    final value = cart([group('standard', selected: 'option')]);
    expect(checkoutSelections(value, groupKey: value.groups.single.key, optionId: 'unknown'), isNull);
    expect(value.groups.single.selected, option);
  });

  test('only checkout-in-progress and completed carts can recover saved attempts', () {
    CheckoutCart status(String value) => CheckoutCart(id: 'cart', status: value, currency: 'USD',
      total: '10', lineCount: 1, groups: const []);
    expect(status('active').recoverable, isFalse);
    expect(status('checking_out').recoverable, isTrue);
    expect(status('completed').recoverable, isTrue);
    expect(status('abandoned').recoverable, isFalse);
    final inactive = CheckoutShippingOption(id: 'old', name: 'Expired', amount: '5', currency: 'USD', active: false);
    final cart = CheckoutCart(id: 'cart', status: 'completed', currency: 'USD', total: '10', lineCount: 1,
      groups: [CheckoutDeliveryGroup(profile: 'standard', selectedId: 'old', options: [inactive])]);
    expect(checkoutSelections(cart), isEmpty);
    expect(checkoutSelections(cart, allowInactive: true)!.single.optionId, 'old');
  });

  test('delivery selections are stable across cart group order', () {
    final a = group('a', seller: 'seller', selected: 'option');
    final b = group('b', selected: 'option');
    final c = group('a', selected: 'option');
    final forward = checkoutSelections(cart([b, a, c]))!;
    final reverse = checkoutSelections(cart([c, a, b]))!;
    expect(forward.map((selection) => [selection.profile, selection.sellerId]).toList(), [
      ['a', null], ['a', 'seller'], ['b', null],
    ]);
    expect(forward.map((selection) => selection.toJson()).toList(), reverse.map((selection) => selection.toJson()).toList());
  });

  test('fingerprints bind every request field and normalize only typed UUIDs', () {
    const id = '123e4567-e89b-12d3-a456-426614174000';
    const optionId = '123e4567-e89b-12d3-a456-426614174001';
    CheckoutInput input({String cartId = id, String email = 'customer@example.com', String? notes,
      String option = optionId, String country = 'US', String seller = 'seller'}) => CheckoutInput(
      cartId: cartId, fullName: 'Customer', email: email, phone: '123', countryCode: country, city: 'City',
      street: 'Street', postalCode: '12345', notes: notes,
      selections: [CheckoutShippingSelection(profile: 'standard', sellerId: seller, optionId: option)]);
    final fingerprint = checkoutInputFingerprint(input(), 'en');
    expect(fingerprint, matches(RegExp(r'^[0-9a-f]{64}$')));
    expect(checkoutInputFingerprint(input(cartId: id.toUpperCase(), option: optionId.toUpperCase(), notes: ''), 'en'), fingerprint);
    expect(checkoutInputFingerprint(input(email: 'other@example.com'), 'en'), isNot(fingerprint));
    expect(checkoutInputFingerprint(input(notes: 'new'), 'en'), isNot(fingerprint));
    expect(checkoutInputFingerprint(input(country: 'CA'), 'en'), isNot(fingerprint));
    expect(checkoutInputFingerprint(input(seller: 'another'), 'en'), isNot(fingerprint));
    expect(checkoutInputFingerprint(input(option: '123e4567-e89b-12d3-a456-426614174002'), 'en'), isNot(fingerprint));
    expect(checkoutInputFingerprint(input(), 'ru'), isNot(fingerprint));
    expect(input().graphQlInput('en')['metadata'], input().metadata);
  });

  test('attempt keys are independent 256-bit hex values', () {
    final first = newCheckoutAttemptKey();
    final second = newCheckoutAttemptKey();
    expect(first, matches(RegExp(r'^[0-9a-f]{64}$')));
    expect(second, matches(RegExp(r'^[0-9a-f]{64}$')));
    expect(first, isNot(List.filled(64, '0').join()));
    expect(first, isNot(second));
  });
}
