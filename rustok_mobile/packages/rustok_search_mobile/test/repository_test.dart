import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';

void main() {
  GraphQlSearchRepository repository(List<Request> requests, Response response) => GraphQlSearchRepository(
    client: GraphQLClient(cache: GraphQLCache(), link: Link.function((request, [forward]) {
      requests.add(request);
      return Stream.value(response);
    })), locale: 'ru',
  );

  test('search forwards trimmed scope and maps source module and suggestion navigation fields', () async {
    final requests = <Request>[];
    final search = repository(requests, Response(data: const {'storefrontSearch': {'total': 1,
      'items': [{'id': 'id', 'title': 'Product', 'entityType': 'product', 'sourceModule': 'commerce',
        'snippet': null, 'url': '/store/products/id'}]}}, response: const {}));
    final page = await search.search('  phone ', presetKey: ' products ', offset: 12);
    expect(page.total, 1);
    expect(page.items.single.sourceModule, 'commerce');
    expect(requests.single.variables['input'], {'query': 'phone', 'locale': 'ru', 'limit': 12,
      'offset': 12, 'presetKey': 'products'});
    final suggestions = repository(requests, Response(data: const {'storefrontSearchSuggestions': [
      {'text': 'Product', 'kind': 'document', 'documentId': 'id', 'entityType': 'product', 'sourceModule': 'commerce', 'url': '/store/products/id'},
      {'text': 'phone', 'kind': 'query', 'documentId': null, 'entityType': null, 'url': null},
    ]}, response: const {}));
    final values = await suggestions.suggestions(' ph ');
    expect(values.first.kind, 'document');
    expect(values.first.documentId, 'id');
    expect(values.first.entityType, 'product');
    expect(values.first.sourceModule, 'commerce');
    expect(values.first.url, '/store/products/id');
    expect(values.last.kind, 'query');
    expect(requests.last.variables['input'], {'query': 'ph', 'limit': 6, 'locale': 'ru'});
  });

  test('query validation matches the owner UTF-8 byte limit and control rule', () async {
    expect(searchQueryError(List.filled(128, 'я').join()), isNull);
    expect(searchQueryError(List.filled(129, 'я').join()), 'Search is too long (maximum 256 bytes).');
    expect(searchQueryError('a\u0001b'), 'Search contains unsupported characters.');
    expect(searchQueryError('\n phone \n'), isNull);
    final requests = <Request>[];
    final search = repository(requests, Response(data: const {}, response: const {}));
    await expectLater(search.search(List.filled(129, 'я').join()), throwsFormatException);
    await expectLater(search.suggestions('a\u0001b'), throwsFormatException);
    await expectLater(search.search('phone', offset: -1), throwsFormatException);
    expect(requests, isEmpty);
  });

  test('negative totals and malformed collections are not empty results', () async {
    final negative = repository(<Request>[], Response(data: const {'storefrontSearch': {'total': -1, 'items': []}}, response: const {}));
    await expectLater(negative.search('phone'), throwsFormatException);
    final missing = repository(<Request>[], Response(data: const {'storefrontSearch': {'total': 0}}, response: const {}));
    await expectLater(missing.search('phone'), throwsFormatException);
  });
}
