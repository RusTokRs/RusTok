// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';

void main() {
  test('parseLandingHtml builds a node tree from sanitized markup', () {
    final nodes = parseLandingHtml('<h1 class="hero">Spring <em>sale</em></h1>');
    expect(nodes, hasLength(1));
    final heading = nodes.single as LandingElement;
    expect(heading.tag, 'h1');
    expect(heading.attributes['class'], 'hero');
    final children = heading.children;
    expect(children.first, isA<LandingText>());
    expect((children.first as LandingText).text, 'Spring ');
    final emphasis = children[1] as LandingElement;
    expect(emphasis.tag, 'em');
    expect((emphasis.children.single as LandingText).text, 'sale');
  });

  test('entities decode, stray angle brackets stay text, void tags stay leafless', () {
    expect(decodeLandingEntities('Tom &amp; Jerry &lt;3 &#65;'), 'Tom & Jerry <3 A');
    final nodes = parseLandingHtml('<p>a < b</p><br>');
    expect((nodes[0] as LandingElement).tag, 'p');
    expect((nodes[0] as LandingElement).children.single, isA<LandingText>());
    expect((nodes[0] as LandingElement).children.single as LandingText, predicate<LandingText>(
      (text) => text.text.contains('a < b'),
    ));
    expect((nodes[1] as LandingElement).tag, 'br');
    expect((nodes[1] as LandingElement).children, isEmpty);
  });

  test('unclosed tags auto-close instead of dropping content', () {
    final nodes = parseLandingHtml('<section><p>Open');
    expect(nodes, hasLength(1));
    final section = nodes.single as LandingElement;
    expect(section.tag, 'section');
    expect(section.children.single, isA<LandingElement>());
    expect(((section.children.single as LandingElement).children.single as LandingText).text, 'Open');
  });

  testWidgets('buildLandingView renders text and routes internal links', (tester) async {
    final opened = <String>[];
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: buildLandingView(
          parseLandingHtml(
            '<p>Hello <strong>world</strong></p><a href="/pages/about">About</a><a href="https://example.com">External</a>',
          ),
          onOpenPath: opened.add,
        ),
      ),
    ));

    expect(find.textContaining('Hello world'), findsOneWidget);
    await tester.tap(find.text('About'));
    expect(opened, ['/pages/about']);
    // The external link renders but has no tap handler: no URL launcher.
    final external = tester.widget<Text>(find.text('External'));
    expect((external.textSpan as TextSpan).onTap, isNull);
  });

  testWidgets('shop catalog markers sink live content at their positions', (tester) async {
    final nodes = parseLandingHtml(
      '<p>Before</p>'
      '<div data-rustok-shop-catalog="categories-v1">  </div>'
      '<p>Between</p>'
      '<div data-rustok-shop-catalog="new-products-v1" data-rustok-shop-category="42010000-0000-4000-8000-000000000001"></div>'
      '<div data-rustok-shop-catalog="new-products-4-v1"></div>'
      '<p>After</p>',
    );
    final plan = readShopCatalogPlan(nodes);
    expect(plan.categories, isTrue);
    expect(plan.arrivals, const ShopArrival(count: 8, categoryId: '42010000-0000-4000-8000-000000000001'));
    final slots = resolveShopCatalogSlots(plan, const ShopCatalogBlocks(
      categories: Text('LIVE CATEGORIES'),
      newProducts: null,
    ));
    // With no arrival content the dedicated markers stay published.
    expect(slots, isNotNull);
    expect(slots!.categories, isA<Text>());
    expect(slots.newProducts, isNull);

    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: buildLandingView(
          nodes,
          onOpenPath: (_) {},
          shopCatalog: resolveShopCatalogSlots(plan, ShopCatalogBlocks(
            categories: const Text('LIVE CATEGORIES'),
            newProducts: (arrival) => Text('LIVE ARRIVAL ${arrival.count}'),
          )),
        ),
      ),
    ));
    expect(find.text('Before'), findsOneWidget);
    expect(find.text('Between'), findsOneWidget);
    expect(find.text('After'), findsOneWidget);
    expect(find.text('LIVE CATEGORIES'), findsOneWidget);
    // Only the first arrival marker is substituted; the later one stays empty.
    expect(find.text('LIVE ARRIVAL 8'), findsOneWidget);
  });

  testWidgets('a combined marker composes both blocks only when nothing dedicated is declared', (tester) async {
    final combinedOnly = parseLandingHtml('<p>Intro</p><div data-rustok-shop-catalog="v1"></div>');
    final plan = readShopCatalogPlan(combinedOnly);
    expect(plan.combined, isTrue);
    expect(plan.categories, isFalse);
    expect(plan.arrivals, isNull);
    final slots = resolveShopCatalogSlots(plan, const ShopCatalogBlocks(
      categories: Text('LIVE CATEGORIES'),
      newProducts: null,
    ));
    expect(slots, isNotNull);
    expect(slots!.allowCombined, isTrue);
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: buildLandingView(
          combinedOnly,
          onOpenPath: (_) {},
          shopCatalog: resolveShopCatalogSlots(plan, ShopCatalogBlocks(
            categories: const Text('LIVE CATEGORIES'),
            newProducts: (arrival) => Text('LIVE ARRIVAL ${arrival.count}'),
          )),
        ),
      ),
    ));
    expect(find.text('Intro'), findsOneWidget);
    expect(find.text('LIVE CATEGORIES'), findsOneWidget);
    expect(find.text('LIVE ARRIVAL 8'), findsOneWidget);

    // A dedicated marker suppresses the combined one (first-wins).
    final withDedicated = parseLandingHtml(
      '<div data-rustok-shop-catalog="categories-v1"></div>'
      '<div data-rustok-shop-catalog="v1"></div>',
    );
    final dedicatedPlan = readShopCatalogPlan(withDedicated);
    final dedicatedSlots = resolveShopCatalogSlots(dedicatedPlan, const ShopCatalogBlocks(
      categories: Text('DEDICATED'),
      newProducts: null,
    ));
    expect(dedicatedSlots!.allowCombined, isFalse);
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: buildLandingView(
          withDedicated,
          onOpenPath: (_) {},
          shopCatalog: dedicatedSlots,
        ),
      ),
    ));
    expect(find.text('DEDICATED'), findsOneWidget);
    // The combined marker renders as published: one live block only.
    expect(find.text('DEDICATED'), findsOneWidget);
  });

  test('page-builder roots never leak markers and slotless landings render as published', () {
    // Page-builder roots keep their own markers out of the plan.
    final rooted = parseLandingHtml(
      '<div data-fly-page-body>'
      '<div data-rustok-shop-catalog="categories-v1"></div>'
      '<div data-rustok-shop-catalog="new-products-v1"></div>'
      '</div>',
    );
    final rootedPlan = readShopCatalogPlan(rooted);
    expect(rootedPlan.categories, isFalse);
    expect(rootedPlan.arrivals, isNull);
    expect(resolveShopCatalogSlots(rootedPlan, const ShopCatalogBlocks(
      categories: Text('LIVE'),
      newProducts: null,
    )), isNull);

    // No markers at all → no substitution: the landing renders as published.
    final slotless = parseLandingHtml('<h1>Published only</h1>');
    expect(resolveShopCatalogSlots(readShopCatalogPlan(slotless), const ShopCatalogBlocks(
      categories: Text('LIVE'),
      newProducts: null,
    )), isNull);

    // Arrival admission: canonical non-nil lowercase UUID or nothing.
    expect(readShopArrival('new-products-v1', null), const ShopArrival(count: 8, categoryId: null));
    expect(readShopArrival('new-products-12-v1', '42010000-0000-4000-8000-000000000001'),
        const ShopArrival(count: 12, categoryId: '42010000-0000-4000-8000-000000000001'));
    expect(readShopArrival('new-products-v1', 'not-a-uuid'), isNull);
    expect(readShopArrival('new-products-v1', '00000000-0000-0000-0000-000000000000'), isNull);
    expect(readShopArrival('unknown-marker', null), isNull);
  });
}
