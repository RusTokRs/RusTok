// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice or license header.

import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_catalog_mobile/rustok_catalog_mobile.dart';

void main() {
  const rootId = '42010000-0000-4000-8000-000000000001';
  const childId = '42020000-0000-4000-8000-000000000002';
  const otherId = '42030000-0000-4000-8000-000000000003';
  const missingParentId = '42040000-0000-4000-8000-000000000004';

  ShopCategoryOption option(
    String value, {
    String name = '',
    String label = '',
    String? parentId,
  }) =>
      ShopCategoryOption(
        value: value,
        name: name,
        label: label,
        parentId: parentId,
        parentBroken: false,
        imageUrl: null,
      );

  test('duplicate identities invalidate their row and never touch others', () {
    final cards = buildShopCategoryCards('/products', [
      option(rootId, name: 'Broken root'),
      option(rootId, name: 'Duplicate root'),
      option(otherId, name: 'Solo root'),
    ]);
    expect(cards.map((card) => card.root.label), ['Solo root']);
    expect(cards.single.root.href, '/products?category_id=$otherId');
  });

  test('blank labels invalidate the row after row-level trim', () {
    final cards = buildShopCategoryCards('/products', [
      option('42050000-0000-4000-8000-000000000005', name: '   ', label: ' \t '),
      option(childId, name: 'Child', parentId: '42050000-0000-4000-8000-000000000005'),
      option(otherId, name: ' Solo root '),
    ]);
    // The blank root drops with its child; the surviving label is trimmed.
    expect(cards.map((card) => card.root.label), ['Solo root']);
    expect(cards.single.children, isEmpty);
  });

  test('missing parents and broken chains never become roots or child links', () {
    final cards = buildShopCategoryCards('/products', [
      option(rootId, name: 'Root category'),
      option(childId, name: 'Child category', parentId: rootId),
      // Valid canonical id that is simply absent from the directory.
      option(otherId, name: 'Orphan', parentId: missingParentId),
      // A malformed parent breaks the chain without inventing a root.
      ShopCategoryOption(
        value: '42060000-0000-4000-8000-000000000006',
        name: 'Broken chain',
        label: '',
        parentId: null,
        parentBroken: true,
        imageUrl: null,
      ),
    ]);
    expect(cards.map((card) => card.root.label), ['Root category']);
    expect(cards.single.children.map((child) => child.label), ['Child category']);
  });

  test('findShopCategoryLink resolves exact canonical ids only', () {
    final options = [
      option(rootId, name: 'Root category'),
      option(childId, name: 'Child category', parentId: rootId),
    ];
    final link = findShopCategoryLink('/products', options, ' $rootId ');
    expect(link, isNotNull);
    expect(link!.label, 'Root category');
    expect(link.href, '/products?category_id=$rootId');
    expect(findShopCategoryLink('/products', options, missingParentId), isNull);
    expect(findShopCategoryLink('/products', options, 'not-a-uuid'), isNull);
    expect(
      findShopCategoryLink('/products', options, '00000000-0000-0000-0000-000000000000'),
      isNull,
    );
  });
}
