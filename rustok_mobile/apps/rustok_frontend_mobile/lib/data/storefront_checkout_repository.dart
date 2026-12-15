import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

import '../app_shell/storefront_context.dart';

const storefrontMobileCheckoutCartQuery = r'''
query MobileCheckoutCart($id: UUID!) {
  storefrontCart(id: $id) {
    id status currencyCode totalAmount countryCode email lineItems { id }
    deliveryGroups {
      shippingProfileSlug sellerId lineItemIds selectedShippingOptionId
      availableShippingOptions { id name currencyCode amount providerId active }
    }
  }
}''';

const storefrontMobileCheckoutShippingMutation = r'''
mutation MobileCheckoutShipping($cartId: UUID!, $input: UpdateStorefrontCartContextInput!) {
  updateStorefrontCartContext(cartId: $cartId, input: $input) { cart {
    id status currencyCode totalAmount countryCode email lineItems { id }
    deliveryGroups {
      shippingProfileSlug sellerId lineItemIds selectedShippingOptionId
      availableShippingOptions { id name currencyCode amount providerId active }
    }
  } }
}''';

const storefrontMobileCheckoutMutation = r'''
mutation MobileCompleteStorefrontCheckout($idempotencyKey: String!, $input: CompleteStorefrontCheckoutInput!) {
  completeStorefrontCheckout(idempotencyKey: $idempotencyKey, input: $input) {
    cart { id }
    order { id status }
    paymentCollection { id status }
  }
}''';

final hostStorefrontCheckoutRepositoryProvider = Provider<StorefrontCheckoutRepository>((ref) =>
  GraphQlStorefrontCheckoutRepository(client: ref.watch(storefrontGraphQlClientProvider),
    locale: ref.watch(storefrontRuntimeContextProvider).locale));

class GraphQlStorefrontCheckoutRepository implements StorefrontCheckoutRepository {
  GraphQlStorefrontCheckoutRepository({required this.client, required this.locale});
  final GraphQLClient client;
  final String locale;

  @override
  Future<CheckoutCart?> cart(String id) async {
    final data = await _query(storefrontMobileCheckoutCartQuery, {'id': id});
    if (!data.containsKey('storefrontCart')) throw const FormatException('Checkout cart response is incomplete');
    if (data['storefrontCart'] == null) return null;
    final cart = _cart(data['storefrontCart']);
    if (cart.id.toLowerCase() != id.toLowerCase()) throw const FormatException('Cart reference mismatch');
    return cart;
  }

  @override
  Future<CheckoutCart> selectShipping(String cartId, List<CheckoutShippingSelection> selections) async {
    final data = await _mutate(storefrontMobileCheckoutShippingMutation, {'cartId': cartId,
      'input': {'shippingSelections': selections.map((selection) => selection.toJson()).toList()}});
    final envelope = _object(data['updateStorefrontCartContext'], 'updateStorefrontCartContext');
    final cart = _cart(envelope['cart']);
    if (cart.id.toLowerCase() != cartId.toLowerCase()) throw const FormatException('Cart reference mismatch');
    return cart;
  }

  @override
  Future<CheckoutResult> complete(String idempotencyKey, CheckoutInput input) async {
    final Map<String, dynamic> data;
    try {
      data = await _mutate(storefrontMobileCheckoutMutation, {'idempotencyKey': idempotencyKey,
        'input': input.graphQlInput(locale)});
    } on OperationException catch (error) {
      final failure = storefrontCheckoutSubmissionFailure(error);
      if (failure != null) throw failure;
      rethrow;
    }
    final envelope = _object(data['completeStorefrontCheckout'], 'completeStorefrontCheckout');
    final cart = _object(envelope['cart'], 'checkout cart');
    final cartId = _text(cart['id']).trim();
    if (cartId.isEmpty || cartId.toLowerCase() != input.cartId.trim().toLowerCase()) {
      throw const FormatException('Checkout cart reference mismatch');
    }
    final order = _object(envelope['order'], 'order');
    final payment = envelope['paymentCollection'] is Map<String, dynamic>
      ? envelope['paymentCollection'] as Map<String, dynamic> : null;
    final id = _text(order['id']).trim();
    final status = _text(order['status']).trim();
    if (id.isEmpty || status.isEmpty) throw const FormatException('Checkout order was not confirmed');
    return CheckoutResult(orderId: id, orderStatus: status, paymentStatus: _optional(payment?['status']));
  }

  Future<Map<String, dynamic>> _query(String document, Map<String, dynamic> variables) async {
    final result = await client.query(QueryOptions(document: gql(document), variables: variables,
      fetchPolicy: FetchPolicy.networkOnly));
    if (result.hasException) throw result.exception!;
    return _object(result.data, 'GraphQL response');
  }

  Future<Map<String, dynamic>> _mutate(String document, Map<String, dynamic> variables) async {
    final result = await client.mutate(MutationOptions(document: gql(document), variables: variables,
      fetchPolicy: FetchPolicy.noCache));
    if (result.hasException) throw result.exception!;
    return _object(result.data, 'GraphQL response');
  }
}

CheckoutSubmissionFailure? storefrontCheckoutSubmissionFailure(OperationException exception) {
  if (exception.linkException != null || exception.graphqlErrors.isEmpty) return null;
  bool? retryable;
  String? code;
  var seenCode = false;
  for (final error in exception.graphqlErrors) {
    final extensions = error.extensions;
    final value = extensions?['retryable'];
    if (value is! bool || (retryable != null && retryable != value)) return null;
    retryable = value;
    final rawCode = extensions?['code'];
    if (rawCode is String && rawCode.trim().isNotEmpty) {
      final normalized = rawCode.trim();
      if (!seenCode) { code = normalized; seenCode = true; }
      else if (code != normalized) code = null;
    }
  }
  return retryable == null ? null : CheckoutSubmissionFailure(retryable: retryable, code: code);
}

CheckoutCart _cart(Object? value) {
  final data = _object(value, 'storefront cart');
  final id = _text(data['id']);
  if (id.isEmpty) throw const FormatException('Cart ID is missing');
  return CheckoutCart(id: id, status: _text(data['status']), currency: _text(data['currencyCode']),
    total: _text(data['totalAmount']), countryCode: _optional(data['countryCode']), email: _optional(data['email']),
    lineCount: _items(data['lineItems']).length,
    groups: _items(data['deliveryGroups']).map((group) => CheckoutDeliveryGroup(
      profile: _text(group['shippingProfileSlug']), sellerId: _optional(group['sellerId']),
      selectedId: _optional(group['selectedShippingOptionId']),
      options: _items(group['availableShippingOptions']).map((option) => CheckoutShippingOption(
        id: _text(option['id']), name: _text(option['name']), amount: _text(option['amount']),
        currency: _text(option['currencyCode']), active: option['active'] == true)).toList(),
    )).toList());
}

String _text(Object? value) => value is String ? value : '';
String? _optional(Object? value) => value is String && value.trim().isNotEmpty ? value : null;
Map<String, dynamic> _object(Object? value, String name) {
  if (value is Map<String, dynamic>) return value;
  throw FormatException('$name response is invalid');
}
List<Map<String, dynamic>> _items(Object? value) {
  if (value is List && value.every((item) => item is Map<String, dynamic>)) return value.cast<Map<String, dynamic>>();
  throw const FormatException('Checkout collection response is invalid');
}
