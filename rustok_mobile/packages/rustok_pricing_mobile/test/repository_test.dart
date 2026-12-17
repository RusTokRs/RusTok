// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_pricing_mobile/rustok_pricing_mobile.dart';

void main() {
  GraphQlPricingRepository repository(
    List<Request> requests,
    Response discovery,
    Response product,
  ) {
    return GraphQlPricingRepository(
      client: GraphQLClient(
        cache: GraphQLCache(),
        link: Link.function((request, [forward]) {
          requests.add(request);
          final isProduct = request.variables.containsKey('handle');
          return Stream.value(isProduct ? product : discovery);
        }),
      ),
      locale: 'en',
    );
  }

  Response error(List<GraphQLError> errors) =>
      Response(errors: errors, response: const {});
  GraphQLError code(String code) =>
      GraphQLError(message: 'failure', extensions: {'code': code});
  Response data(Map<String, dynamic> value) =>
      Response(data: value, response: const {});

  Map<String, dynamic> catalogNode({
    List<dynamic> items = const <dynamic>[],
    List<dynamic> channels = const <dynamic>[],
    List<dynamic> priceLists = const <dynamic>[],
  }) =>
      <String, dynamic>{
        'storefrontPricingCatalog': <String, dynamic>{
          'items': items,
          'total': items.length,
          'page': 1,
          'perPage': 8,
          'hasNext': false,
        },
        'storefrontPricingChannels': channels,
        'storefrontActivePriceLists': priceLists,
      };

  Map<String, dynamic> catalogItem({String handle = 'premium-widget'}) =>
      <String, dynamic>{
        'id': 'prod-1',
        'title': 'Premium Widget',
        'handle': handle,
        'sellerId': null,
        'vendor': 'Acme',
        'productType': 'Physical',
        'createdAt': '2026-01-01T00:00:00Z',
        'publishedAt': null,
        'variantCount': 1,
        'saleVariantCount': 0,
        'currencies': <String>['EUR'],
      };

  Map<String, dynamic> channelNode({String id = 'chan-1'}) =>
      <String, dynamic>{
        'id': id,
        'slug': 'default',
        'name': 'Default Channel',
        'isActive': true,
        'isDefault': true,
        'status': 'active',
      };

  Map<String, dynamic> priceListNode({String id = 'pl-1'}) =>
      <String, dynamic>{
        'id': id,
        'name': 'Retail',
        'listType': 'standard',
        'channelId': 'chan-1',
        'channelSlug': 'default',
        'ruleKind': null,
        'adjustmentPercent': null,
      };

  Map<String, dynamic> inspectionProductNode() => <String, dynamic>{
        'resolutionContext': null,
        'resolvedAt': null,
        'id': 'prod-1',
        'status': 'active',
        'sellerId': null,
        'vendor': 'Acme',
        'productType': 'Physical',
        'publishedAt': null,
        'translations': <dynamic>[
          <String, dynamic>{
            'locale': 'en',
            'title': 'Premium Widget',
            'handle': 'premium-widget',
            'description': null,
          },
        ],
        'variants': <dynamic>[
          <String, dynamic>{
            'id': 'var-1',
            'title': 'Standard',
            'sku': 'WID-STD',
            'prices': <dynamic>[
              <String, dynamic>{
                'currencyCode': 'EUR',
                'amount': '50.00',
                'compareAtAmount': null,
                'discountPercent': null,
                'onSale': false,
              },
            ],
            'effectivePrice': null,
          },
        ],
      };

  Map<String, dynamic> quotedProductNode() => <String, dynamic>{
        'resolutionContext': <String, dynamic>{
          'currencyCode': 'JPY',
          'regionId': null,
          'priceListId': null,
          'channelId': '00000000-0000-4000-8000-00000000000c',
          'channelSlug': 'default',
          'quantity': 2,
        },
        'resolvedAt': '2026-10-30T10:00:00Z',
        'id': 'prod-1',
        'status': 'active',
        'sellerId': null,
        'vendor': null,
        'productType': null,
        'publishedAt': null,
        'translations': <dynamic>[
          <String, dynamic>{
            'locale': 'en',
            'title': 'Premium Widget',
            'handle': 'premium-widget',
            'description': null,
          },
        ],
        'variants': <dynamic>[
          <String, dynamic>{
            'id': 'var-1',
            'title': 'Standard',
            'sku': null,
            'prices': <dynamic>[
              <String, dynamic>{
                'currencyCode': 'JPY',
                'amount': '1200',
                'compareAtAmount': null,
                'discountPercent': null,
                'onSale': false,
              },
            ],
            'effectivePrice': <String, dynamic>{
              'currencyCode': 'JPY',
              'amount': '1200',
              'compareAtAmount': null,
              'discountPercent': null,
              'onSale': false,
              'regionId': null,
              'priceListId': null,
              'channelId': null,
              'channelSlug': null,
              'minQuantity': null,
              'maxQuantity': null,
            },
          },
        ],
      };

  test('documents carry the owner roots without mobile-only context', () {
    expect(mobilePricingCatalogQuery, matches(RegExp(r'storefrontPricingCatalog\s*\(')));
    expect(mobilePricingCatalogQuery, contains('storefrontPricingChannels'));
    expect(mobilePricingCatalogQuery,
        matches(RegExp(r'storefrontActivePriceLists\s*\(')));
    expect(mobilePricingCatalogQuery, contains('page: 1, perPage: 8'));
    expect(mobilePricingProductQuery, matches(RegExp(r'storefrontPricingProduct\s*\(')));
    expect(mobilePricingProductQuery, contains(r'$handle: String!'));
    for (final document in [mobilePricingCatalogQuery, mobilePricingProductQuery]) {
      expect(document, isNot(contains('tenantId')));
      expect(document, isNot(contains('\$tenantId')));
      expect(document, isNot(contains('/api/mobile')));
    }
  });

  test('uuid admission is canonical, non-nil and forgives wire spellings', () {
    expect(parsePricingUuid(' 00000000-0000-4000-8000-000000000001 '),
        '00000000-0000-4000-8000-000000000001');
    expect(parsePricingUuid('00000000000040008000000000000001'),
        '00000000-0000-4000-8000-000000000001');
    expect(parsePricingUuid('{00000000-0000-4000-8000-000000000001}'),
        '00000000-0000-4000-8000-000000000001');
    expect(parsePricingUuid('URN:UUID:00000000-0000-4000-8000-000000000001'),
        '00000000-0000-4000-8000-000000000001');
    for (final value in <String>[
      '00000000-0000-0000-0000-000000000000',
      'not-a-uuid',
      '',
      '00000000-0000-4000-8000-00000000000z',
    ]) {
      expect(() => parsePricingUuid(value), throwsFormatException, reason: value);
    }
  });

  test('query normalization refuses malformed contexts before any I/O', () {
    final ok = normalizePricingQuery(const PricingQuery(
      currencyCode: ' jpy ',
      quantity: 2,
      channelSlug: ' Web-Store ',
      regionId: '00000000-0000-4000-8000-000000000001',
    ));
    expect(ok.currencyCode, 'JPY');
    expect(ok.channelSlug, 'web-store');
    expect(ok.regionId, '00000000-0000-4000-8000-000000000001');

    for (final query in <PricingQuery>[
      const PricingQuery(currencyCode: 'EU1'),
      const PricingQuery(quantity: 1),
      const PricingQuery(currencyCode: 'USD', quantity: 0),
      const PricingQuery(currencyCode: 'USD', quantity: 2147483648),
      const PricingQuery(currencyCode: 'USD', quantity: -1),
      const PricingQuery(currencyCode: 'USD', channelSlug: ' '),
      const PricingQuery(currencyCode: 'USD', regionId: 'nope'),
      const PricingQuery(
          currencyCode: 'USD', regionId: '00000000-0000-0000-0000-000000000000'),
    ]) {
      expect(() => normalizePricingQuery(query), throwsFormatException);
    }
  });

  test('context conversion never invents quote intent for inspection', () {
    final converted = pricingContextQuery(
        const PricingQuery(quantity: 1, regionId: null, priceListId: null));
    expect(converted.currencyCode, isNull);
    expect(converted.quantity, isNull);
    final quoted = pricingContextQuery(const PricingQuery(
      currencyCode: 'JPY',
      quantity: 2,
      channelId: 'chan-1',
      channelSlug: 'default',
    ));
    expect(quoted.currencyCode, 'JPY');
    expect(quoted.quantity, 2);
    // A bare quantity without a currency is refused as raw intent.
    expect(() => normalizePricingQuery(const PricingQuery(quantity: 1)),
        throwsFormatException);
  });

  test('channel change supplies its slug and clears the price list', () {
    const current = PricingQuery(
      currencyCode: 'USD',
      channelId: 'web',
      channelSlug: 'web-store',
      priceListId: 'web-sale',
    );
    final next = current.withChannel('mobile', <PricingChannelOption>[
      const PricingChannelOption(
        id: 'mobile',
        slug: 'mobile-app',
        name: 'Mobile',
        isActive: true,
        isDefault: false,
        status: 'active',
      ),
    ]);
    expect(next.channelId, 'mobile');
    expect(next.channelSlug, 'mobile-app');
    expect(next.priceListId, isNull);
    expect(next.currencyCode, 'USD');
    final cleared = next.withChannel(null, const <PricingChannelOption>[]);
    expect(cleared.channelId, isNull);
    expect(cleared.channelSlug, isNull);
  });

  test('currency changes clear region and, when blank, the price list', () {
    const current = PricingQuery(
      currencyCode: 'EUR',
      regionId: '00000000-0000-4000-8000-000000000001',
      priceListId: 'sale',
      quantity: 2,
    );
    final changed = current.withCurrencyCode('JPY');
    expect(changed.regionId, isNull);
    expect(changed.priceListId, 'sale');
    expect(changed.quantity, 2);
    expect(current.withCurrencyCode('EUR').regionId,
        '00000000-0000-4000-8000-000000000001');
    final inspection = current.withCurrencyCode('');
    expect(inspection.currencyCode, isNull);
    expect(inspection.regionId, isNull);
    expect(inspection.priceListId, isNull);
  });

  test('currency coverage is sorted, unique and retains explicit intent', () {
    expect(
      pricingCurrencies(<String>{'KWD', 'JPY', 'KWD'}, 'EUR'),
      <String>['EUR', 'JPY', 'KWD'],
    );
    expect(pricingCurrencies(<String>{}, null), isEmpty);
    expect(pricingCurrencies(<String>{'CHF'}, 'KWD'), <String>['CHF', 'KWD']);
  });

  test('a missing contextual price never borrows another currency or a raw sale', () {
    const raw = PricingPrice(
        currencyCode: 'USD', amount: '12.00', onSale: true);
    const variant = PricingVariant(
      id: 'sku',
      title: 'Standard',
      prices: <PricingPrice>[raw],
      effectivePrice: null,
    );
    const jpyContext = PricingResolutionContext(currencyCode: 'JPY', quantity: 1);
    final view = pricingVariantView(variant, jpyContext);
    expect(view.basePrice, isNull);
    expect(view.effective, isNull);
    expect(view.onSale, isFalse);
    final inspection = pricingVariantView(variant, null);
    expect(inspection.basePrice?.currencyCode, 'USD');
    expect(inspection.effective, isNull);
    expect(inspection.onSale, isFalse);
  });

  group('validResolvedAt', () {
    test('accepts RFC3339 observations including leap seconds', () {
      expect(validResolvedAt('2026-10-30T10:00:00Z'), isTrue);
      expect(validResolvedAt('2026-10-30T10:00:00.123456789+03:00'), isTrue);
      expect(validResolvedAt('2016-12-31T23:59:60Z'), isTrue);
      expect(validResolvedAt('2024-02-29T00:00:00Z'), isTrue);
    });

    test('rejects prose, rollover, missing zones and bad offsets', () {
      for (final value in <String>[
        'October 30, 2026',
        '2026-02-30T10:00:00Z',
        '2026-02-29T10:00:00Z',
        '2026-10-30T24:00:00Z',
        '2026-10-30T10:00:00',
        '2026-10-30T10:00:00+24:00',
        ' 2026-10-30T10:00:00Z',
        '2026-13-01T10:00:00Z',
      ]) {
        expect(validResolvedAt(value), isFalse, reason: value);
      }
    });
  });

  group('assertPricingQuoteResponse', () {
    const inspection = PricingProductDetail(
      id: 'prod-1',
      status: 'active',
      resolutionContext: null,
      resolvedAt: null,
      translations: <PricingProductTranslation>[],
      variants: <PricingVariant>[
        PricingVariant(
          id: 'var-1',
          title: 'Standard',
          prices: <PricingPrice>[
            PricingPrice(currencyCode: 'USD', amount: '12.00', onSale: false),
          ],
          effectivePrice: null,
        ),
      ],
    );

    test('inspection mode never carries quote metadata', () {
      expect(() => assertPricingQuoteResponse(inspection, const PricingQuery()),
          returnsNormally);
      expect(
        () => assertPricingQuoteResponse(
            inspection, const PricingQuery(currencyCode: 'JPY')),
        throwsFormatException,
      );
      final quotedLike = const PricingProductDetail(
        id: 'prod-1',
        status: 'active',
        resolutionContext: PricingResolutionContext(currencyCode: 'JPY', quantity: 1),
        resolvedAt: null,
        translations: <PricingProductTranslation>[],
        variants: <PricingVariant>[],
      );
      expect(
        () => assertPricingQuoteResponse(quotedLike, const PricingQuery()),
        throwsFormatException,
      );
    });

    test('quotes must match currency, quantity, scope and observation', () {
      const quoted = PricingProductDetail(
        id: 'prod-1',
        status: 'active',
        resolutionContext: PricingResolutionContext(currencyCode: 'JPY', quantity: 2),
        resolvedAt: '2026-10-30T10:00:00Z',
        translations: <PricingProductTranslation>[],
        variants: <PricingVariant>[
          PricingVariant(
            id: 'var-1',
            title: 'Standard',
            prices: <PricingPrice>[],
            effectivePrice: PricingEffectivePrice(
                currencyCode: 'JPY', amount: '1200', onSale: false),
          ),
        ],
      );
      expect(
        () => assertPricingQuoteResponse(
            quoted, const PricingQuery(currencyCode: ' jpy ', quantity: 2)),
        returnsNormally,
      );
      for (final query in <PricingQuery>[
        const PricingQuery(),
        const PricingQuery(currencyCode: 'EUR', quantity: 2),
        const PricingQuery(currencyCode: 'JPY', quantity: 1),
      ]) {
        expect(() => assertPricingQuoteResponse(quoted, query), throwsFormatException,
            reason: query.currencyCode);
      }
      final wrongCurrencyVariant = PricingProductDetail(
        id: 'prod-1',
        status: 'active',
        resolutionContext: quoted.resolutionContext,
        resolvedAt: quoted.resolvedAt,
        translations: const <PricingProductTranslation>[],
        variants: const <PricingVariant>[
          PricingVariant(
            id: 'var-1',
            title: 'Standard',
            prices: <PricingPrice>[],
            effectivePrice: PricingEffectivePrice(
                currencyCode: 'USD', amount: '1', onSale: false),
          ),
        ],
      );
      expect(
        () => assertPricingQuoteResponse(
            wrongCurrencyVariant, const PricingQuery(currencyCode: 'JPY')),
        throwsFormatException,
      );
      final noTimestamp = PricingProductDetail(
        id: 'prod-1',
        status: 'active',
        resolutionContext: quoted.resolutionContext,
        resolvedAt: null,
        translations: const <PricingProductTranslation>[],
        variants: quoted.variants,
      );
      expect(
        () => assertPricingQuoteResponse(
            noTimestamp, const PricingQuery(currencyCode: 'JPY', quantity: 2)),
        throwsFormatException,
      );
      final scopeMismatch = PricingProductDetail(
        id: 'prod-1',
        status: 'active',
        resolutionContext: const PricingResolutionContext(
          currencyCode: 'JPY',
          quantity: 2,
          priceListId: '00000000-0000-4000-8000-000000000009',
        ),
        resolvedAt: quoted.resolvedAt,
        translations: const <PricingProductTranslation>[],
        variants: quoted.variants,
      );
      expect(
        () => assertPricingQuoteResponse(
            scopeMismatch, const PricingQuery(currencyCode: 'JPY', quantity: 2)),
        throwsFormatException,
      );
      final canonicalScope = PricingProductDetail(
        id: 'prod-1',
        status: 'active',
        resolutionContext: const PricingResolutionContext(
          currencyCode: 'JPY',
          quantity: 2,
          regionId: '00000000-0000-4000-8000-000000000001',
        ),
        resolvedAt: quoted.resolvedAt,
        translations: const <PricingProductTranslation>[],
        variants: quoted.variants,
      );
      expect(
        () => assertPricingQuoteResponse(
            canonicalScope,
            const PricingQuery(
              currencyCode: 'JPY',
              quantity: 2,
              regionId: '00000000-0000-4000-8000-000000000001',
            )),
        returnsNormally,
      );
    });
  });

  test('load sequences discovery then product and defaults to the first handle',
      () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(catalogNode(
        items: <dynamic>[catalogItem()],
        channels: <dynamic>[channelNode()],
        priceLists: <dynamic>[priceListNode()],
      )),
      data({'storefrontPricingProduct': inspectionProductNode()}),
    );
    final result = await client.load(const PricingQuery());
    expect(result.products.total, 1);
    expect(result.products.items.single.handle, 'premium-widget');
    expect(result.availableChannels.single.slug, 'default');
    expect(result.activePriceLists.single.name, 'Retail');
    expect(result.selectedHandle, 'premium-widget');
    expect(result.selectedProduct, isNotNull);
    expect(result.selectedProduct!.variants.single.effectivePrice, isNull);
    expect(requests, hasLength(2));
    expect(requests.first.variables, {
      'locale': 'en',
      'channelId': null,
      'channelSlug': null,
    });
    expect(requests.last.variables['handle'], 'premium-widget');
    expect(requests.last.variables['quantity'], isNull);
    expect(requests.last.variables['currencyCode'], isNull);
  });

  test('an explicit handle wins and a null product is not an error', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(catalogNode(items: <dynamic>[catalogItem()])),
      data({'storefrontPricingProduct': null}),
    );
    final result = await client.load(
        const PricingQuery(selectedHandle: 'gadget-x', currencyCode: 'USD'));
    expect(result.selectedHandle, 'gadget-x');
    expect(result.selectedProduct, isNull);
    expect(requests.last.variables['handle'], 'gadget-x');
    expect(requests.last.variables['currencyCode'], 'USD');
  });

  test('a quoted read transports the full context and asserts the response',
      () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(catalogNode(items: <dynamic>[catalogItem()])),
      data({'storefrontPricingProduct': quotedProductNode()}),
    );
    final result = await client.load(const PricingQuery(
      currencyCode: 'JPY',
      quantity: 2,
      channelId: '00000000-0000-4000-8000-00000000000c',
      channelSlug: 'default',
    ));
    expect(result.selectedProduct!.resolutionContext!.quantity, 2);
    expect(requests.last.variables['quantity'], 2);
    expect(requests.last.variables['channelId'], '00000000-0000-4000-8000-00000000000c');
  });

  test('a mismatched quote fails the read instead of rendering it', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(catalogNode(items: <dynamic>[catalogItem()])),
      data({'storefrontPricingProduct': quotedProductNode()}),
    );
    await expectLater(
      () => client.load(const PricingQuery(currencyCode: 'JPY', quantity: 3)),
      throwsFormatException,
    );
  });

  test('invalid contexts are refused before any request', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(catalogNode()),
      data({'storefrontPricingProduct': null}),
    );
    await expectLater(
      () => client.load(const PricingQuery(currencyCode: 'EU1')),
      throwsFormatException,
    );
    expect(requests, isEmpty);
  });

  test('partial data with errors is a failed read, never a not-found', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      error([code('INTERNAL_ERROR')]),
      data({'storefrontPricingProduct': null}),
    );
    await expectLater(
      () => client.load(const PricingQuery()),
      throwsA(isA<OperationException>()),
    );
  });
}
