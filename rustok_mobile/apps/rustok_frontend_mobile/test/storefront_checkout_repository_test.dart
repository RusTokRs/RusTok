import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';
import 'package:rustok_frontend_mobile/data/storefront_checkout_repository.dart';

void main() {
  const cartId = '123e4567-e89b-12d3-a456-426614174000';
  const input = CheckoutInput(cartId: cartId, fullName: 'Customer', email: 'customer@example.com',
    phone: '123', countryCode: 'US', city: 'City', street: 'Street', postalCode: '12345', selections: []);

  GraphQlStorefrontCheckoutRepository service(List<Request> requests, Response response) {
    final link = Link.function((request, [forward]) {
      requests.add(request);
      return Stream.value(response);
    });
    return GraphQlStorefrontCheckoutRepository(client: GraphQLClient(cache: GraphQLCache(), link: link), locale: 'en');
  }

  GraphQlStorefrontCheckoutRepository repository(List<Request> requests, Map<String, dynamic> payload) =>
    service(requests, Response(data: payload, response: payload));

  Map<String, dynamic> completion(String id, {String? status = 'pending', String? orderId = 'order'}) => {
    'completeStorefrontCheckout': {'cart': {'id': id}, 'order': {'id': orderId, 'status': status},
      'paymentCollection': {'id': 'payment', 'status': 'authorized'}},
  };

  Response error(List<GraphQLError> errors) => Response(errors: errors, response: const {});

  test('checkout confirms its cart and forwards the unchanged attempt key', () async {
    final requests = <Request>[];
    final service = repository(requests, completion(cartId.toUpperCase()));
    final result = await service.complete('proof', input);
    expect(result.orderId, 'order');
    expect(result.orderStatus, 'pending');
    expect(result.paymentStatus, 'authorized');
    expect(requests.single.variables['idempotencyKey'], 'proof');
    final variables = requests.single.variables['input'] as Map<String, dynamic>;
    expect(variables['cartId'], cartId);
    expect(variables['locale'], 'en');
    expect(variables['createFulfillment'], isTrue);
    expect(variables['metadata'], input.metadata);
  });

  test('checkout rejects a different cart and unconfirmed order', () async {
    final wrong = repository(<Request>[], completion('123e4567-e89b-12d3-a456-426614174001'));
    await expectLater(wrong.complete('proof', input), throwsFormatException);
    final missing = repository(<Request>[], completion(cartId, status: null));
    await expectLater(missing.complete('proof', input), throwsFormatException);
    final blank = repository(<Request>[], completion(cartId, orderId: '  ', status: 'pending'));
    await expectLater(blank.complete('proof', input), throwsFormatException);
    final blankStatus = repository(<Request>[], completion(cartId, status: '  '));
    await expectLater(blankStatus.complete('proof', input), throwsFormatException);
    final trimmed = repository(<Request>[], completion(' $cartId ', orderId: ' order ', status: ' pending '));
    final result = await trimmed.complete('proof', input);
    expect(result.orderId, 'order');
    expect(result.orderStatus, 'pending');
  });

  test('explicit GraphQL retry advice is mapped without losing the code', () async {
    final rejected = service(<Request>[], error([GraphQLError(message: 'rejected',
      extensions: {'code': 'checkout_reconciliation_required', 'retryable': false})]));
    await expectLater(rejected.complete('proof', input), throwsA(isA<CheckoutSubmissionFailure>()
      .having((failure) => failure.retryable, 'retryable', isFalse)
      .having((failure) => failure.code, 'code', 'checkout_reconciliation_required')));
    final retryable = service(<Request>[], error([GraphQLError(message: 'temporary',
      extensions: {'code': 'checkout_temporarily_unavailable', 'retryable': true})]));
    await expectLater(retryable.complete('proof', input), throwsA(isA<CheckoutSubmissionFailure>()
      .having((failure) => failure.retryable, 'retryable', isTrue)
      .having((failure) => failure.code, 'code', 'checkout_temporarily_unavailable')));
  });

  test('missing, malformed or conflicting retry advice stays ambiguous', () async {
    final cases = [
      [GraphQLError(message: 'unknown')],
      [GraphQLError(message: 'malformed', extensions: {'retryable': 'false'})],
      [GraphQLError(message: 'first', extensions: {'retryable': false}),
        GraphQLError(message: 'second', extensions: {'retryable': true})],
    ];
    for (final errors in cases) {
      final ambiguous = service(<Request>[], error(errors));
      await expectLater(ambiguous.complete('proof', input), throwsA(isA<OperationException>()));
    }
  });
}
