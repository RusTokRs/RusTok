// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_pricing_mobile/rustok_pricing_mobile.dart';

class _FakePricingRepository implements PricingRepository {
  _FakePricingRepository({this.fallback});

  PricingData? fallback;
  final List<Object?> outcomes = <Object?>[];
  final List<PricingQuery> loads = <PricingQuery>[];

  @override
  Future<PricingData> load(PricingQuery query) async {
    loads.add(query);
    if (outcomes.isNotEmpty) {
      final outcome = outcomes.removeAt(0);
      if (outcome is PricingData) return outcome;
      throw outcome!;
    }
    final data = fallback;
    if (data == null) throw StateError('No scripted pricing outcome');
    return data;
  }
}

PricingData _inspectionData({
  bool withDiscovery = true,
  String handle = 'premium-widget',
}) {
  const item = PricingProductListItem(
    id: 'prod-1',
    title: 'Premium Widget',
    handle: 'premium-widget',
    vendor: 'Acme',
    productType: 'Physical',
    createdAt: '2026-01-01T00:00:00Z',
    variantCount: 1,
    saleVariantCount: 0,
    currencies: <String>['EUR'],
  );
  const product = PricingProductDetail(
    id: 'prod-1',
    status: 'active',
    vendor: 'Acme',
    productType: 'Physical',
    translations: <PricingProductTranslation>[
      PricingProductTranslation(
        locale: 'en',
        title: 'Premium Widget',
        handle: 'premium-widget',
      ),
    ],
    variants: <PricingVariant>[
      PricingVariant(
        id: 'var-1',
        title: 'Standard',
        sku: 'WID-STD',
        prices: <PricingPrice>[
          PricingPrice(currencyCode: 'EUR', amount: '50.00', onSale: false),
        ],
        effectivePrice: null,
      ),
    ],
  );
  return PricingData(
    products: const PricingProductList(
      items: <PricingProductListItem>[item],
      total: 1,
      page: 1,
      perPage: 8,
      hasNext: false,
    ),
    selectedHandle: handle,
    selectedProduct: product,
    availableChannels: withDiscovery
        ? const <PricingChannelOption>[
            PricingChannelOption(
              id: 'chan-1',
              slug: 'default',
              name: 'Default Channel',
              isActive: true,
              isDefault: true,
              status: 'active',
            ),
          ]
        : const <PricingChannelOption>[],
    activePriceLists: withDiscovery
        ? const <PricingPriceListOption>[
            PricingPriceListOption(
              id: 'pl-1',
              name: 'Retail',
              listType: 'standard',
            ),
          ]
        : const <PricingPriceListOption>[],
  );
}

Widget _app(PricingRepository repository) {
  return ProviderScope(
    overrides: <Override>[
      pricingRepositoryProvider.overrideWithValue(repository),
    ],
    child: const MaterialApp(home: PricingScreen(onBack: _noop)),
  );
}

void _noop() {}

void main() {
  testWidgets('renders header, discovery controls and the price matrix',
      (tester) async {
    final repository = _FakePricingRepository(fallback: _inspectionData());
    await tester.pumpWidget(_app(repository));
    await tester.pumpAndSettle();

    expect(find.text('Public pricing atlas from the pricing module'), findsOneWidget);
    expect(find.text('Channel:'), findsOneWidget);
    expect(find.text('Price List:'), findsOneWidget);
    expect(find.text('Currency:'), findsOneWidget);
    expect(find.text('Reset price context'), findsOneWidget);
    expect(find.text('Selected Product Detail'), findsOneWidget);
    expect(find.text('Premium Widget'), findsWidgets);
    expect(find.text('Total products: 1'), findsOneWidget);
    expect(find.text('VARIANT PRICE MATRIX'), findsOneWidget);
    expect(find.text('SKU WID-STD'), findsOneWidget);
    expect(find.text('Base 50.00 EUR'), findsOneWidget);
    expect(find.text('Inspect prices'), findsOneWidget);
    // Quantity is quote-only: disabled while the context is inspection.
    final quantity = tester.widget<TextField>(
      find.byKey(const ValueKey('pricing-quantity-input')),
    );
    expect(quantity.enabled, isFalse);
    expect(repository.loads, hasLength(1));
    expect(repository.loads.single.currencyCode, isNull);
    // The raw intent keeps the displayed default; conversion to inspection
    // happens inside the repository.
    expect(repository.loads.single.quantity, 1);
    expect(repository.loads.single.selectedHandle, isNull);
  });

  testWidgets('selecting a card and clearing the selection re-quote',
      (tester) async {
    final repository = _FakePricingRepository(fallback: _inspectionData());
    await tester.pumpWidget(_app(repository));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const ValueKey('pricing-card-premium-widget')));
    await tester.pumpAndSettle();
    expect(repository.loads.last.selectedHandle, 'premium-widget');
    expect(find.text('Selected'), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('pricing-clear-selection')));
    await tester.pumpAndSettle();
    expect(repository.loads.last.selectedHandle, isNull);
  });

  testWidgets('a failed read keeps discovery and offers retry', (tester) async {
    final repository = _FakePricingRepository();
    repository.outcomes.add(Exception('network'));
    repository.fallback = _inspectionData();
    await tester.pumpWidget(_app(repository));
    await tester.pumpAndSettle();

    expect(find.text('Failed to load pricing data'), findsOneWidget);
    // Discovery controls survive the failed quote.
    expect(find.text('Channel:'), findsOneWidget);
    expect(find.text('Currency:'), findsOneWidget);
    expect(find.byKey(const ValueKey('pricing-load-error')), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('pricing-retry')));
    await tester.pumpAndSettle();
    expect(find.text('Total products: 1'), findsOneWidget);
    expect(repository.loads, hasLength(2));
  });

  testWidgets('quantity is validated and only applied on submit', (tester) async {
    final repository = _FakePricingRepository(fallback: _inspectionData(withDiscovery: false));
    await tester.pumpWidget(_app(repository));
    await tester.pumpAndSettle();

    // One dropdown only: the currency selector.
    await tester.tap(find.byType(DropdownButton<String>));
    await tester.pumpAndSettle();
    await tester.tap(find.text('EUR').last);
    await tester.pumpAndSettle();
    expect(repository.loads.last.currencyCode, 'EUR');

    final quantityField = find.byKey(const ValueKey('pricing-quantity-input'));
    expect(tester.widget<TextField>(quantityField).enabled, isTrue);

    await tester.enterText(quantityField, '0');
    await tester.showKeyboard(quantityField);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(find.text('Enter a whole quantity from 1 to 2147483647.'), findsOneWidget);
    final loadsAfterInvalid = repository.loads.length;

    await tester.enterText(quantityField, '5');
    await tester.showKeyboard(quantityField);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expect(repository.loads.length, loadsAfterInvalid + 1);
    expect(repository.loads.last.quantity, 5);
    expect(find.text('Enter a whole quantity from 1 to 2147483647.'), findsNothing);
  });

  testWidgets('reset restores the inspection context', (tester) async {
    final repository = _FakePricingRepository(fallback: _inspectionData());
    await tester.pumpWidget(_app(repository));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const ValueKey('pricing-card-premium-widget')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('pricing-reset')));
    await tester.pumpAndSettle();

    final last = repository.loads.last;
    expect(last.currencyCode, isNull);
    expect(last.quantity, 1);
    expect(last.selectedHandle, isNull);
    expect(last.channelId, isNull);
  });
}
