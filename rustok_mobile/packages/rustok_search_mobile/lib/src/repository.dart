import 'dart:convert';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

class SearchItem {
  const SearchItem({required this.id, required this.title, required this.entityType,
    this.snippet, this.url, this.sourceModule});
  factory SearchItem.fromJson(Map<String, dynamic> json) => SearchItem(
    id: _required(json['id'], 'Search item ID'), title: _required(json['title'], 'Search item title', allowEmpty: true),
    entityType: _required(json['entityType'], 'Search entity type'),
    snippet: _optional(json['snippet']), url: _optional(json['url']), sourceModule: _optional(json['sourceModule']),
  );
  final String id;
  final String title;
  final String entityType;
  final String? snippet;
  final String? url;
  final String? sourceModule;
}

class SearchPage {
  const SearchPage({required this.items, required this.total});
  final List<SearchItem> items;
  final int total;
}

class SearchSuggestion {
  const SearchSuggestion({required this.text, this.kind = 'query', this.documentId, this.entityType,
    this.sourceModule, this.url});
  factory SearchSuggestion.fromJson(Map<String, dynamic> json) => SearchSuggestion(
    text: _required(json['text'], 'Search suggestion'), kind: _required(json['kind'], 'Search suggestion kind'),
    documentId: _optional(json['documentId']), entityType: _optional(json['entityType']),
    sourceModule: _optional(json['sourceModule']), url: _optional(json['url']),
  );
  final String text;
  final String kind;
  final String? documentId;
  final String? entityType;
  final String? sourceModule;
  final String? url;
}

class SearchPreset {
  const SearchPreset({required this.key, required this.label});
  final String key;
  final String label;
}

abstract interface class SearchRepository {
  Future<SearchPage> search(String query, {String? presetKey, int offset = 0});
  Future<List<SearchSuggestion>> suggestions(String query);
  Future<List<SearchPreset>> presets();
}

final searchRepositoryProvider = Provider<SearchRepository>((ref) => throw StateError(
  'The host must provide the Search repository and locale.',
));

const mobileSearchQuery = r'''
query MobileStorefrontSearch($input: SearchPreviewInput!) {
  storefrontSearch(input: $input) {
    total items { id entityType sourceModule title snippet url }
  }
}''';

const mobileSearchSuggestionsQuery = r'''
query MobileStorefrontSearchSuggestions($input: SearchSuggestionsInput!) {
  storefrontSearchSuggestions(input: $input) { text kind documentId entityType sourceModule locale url score }
}''';

const mobileSearchPresetsQuery = r'''
query MobileStorefrontSearchPresets {
  storefrontSearchFilterPresets { key label entityTypes sourceModules statuses rankingProfile }
}''';

class GraphQlSearchRepository implements SearchRepository {
  GraphQlSearchRepository({required this.client, required this.locale});
  final GraphQLClient client;
  final String locale;

  @override
  Future<SearchPage> search(String query, {String? presetKey, int offset = 0}) async {
    final value = query.trim();
    final validation = searchQueryError(value);
    if (validation != null) throw FormatException(validation);
    if (offset < 0) throw const FormatException('Search offset is invalid');
    final data = await _query(mobileSearchQuery, {'input': <String, dynamic>{
      'query': value, 'locale': locale, 'limit': 12, 'offset': offset,
      if (presetKey != null && presetKey.trim().isNotEmpty) 'presetKey': presetKey.trim(),
    }});
    final payload = _object(data['storefrontSearch'], 'storefrontSearch');
    final total = payload['total'];
    if (total is! int || total < 0) throw const FormatException('Search total is invalid');
    return SearchPage(items: _items(payload['items']).map(SearchItem.fromJson).toList(), total: total);
  }

  @override
  Future<List<SearchSuggestion>> suggestions(String query) async {
    final value = query.trim();
    final validation = searchQueryError(value);
    if (validation != null) throw FormatException(validation);
    final data = await _query(mobileSearchSuggestionsQuery,
      {'input': {'query': value, 'limit': 6, 'locale': locale}});
    return _items(data['storefrontSearchSuggestions']).map(SearchSuggestion.fromJson).toList();
  }

  @override
  Future<List<SearchPreset>> presets() async {
    final data = await _query(mobileSearchPresetsQuery, {});
    return _items(data['storefrontSearchFilterPresets']).map((item) =>
      SearchPreset(key: _required(item['key'], 'Search preset key'), label: _required(item['label'], 'Search preset label'))).toList();
  }

  Future<Map<String, dynamic>> _query(String document, Map<String, dynamic> variables) async {
    final result = await client.query(QueryOptions(document: gql(document),
      variables: variables, fetchPolicy: FetchPolicy.networkOnly));
    if (result.hasException) throw result.exception!;
    return _object(result.data, 'GraphQL response');
  }
}

String? searchQueryError(String value) {
  final trimmed = value.trim();
  if (utf8.encode(trimmed).length > 256) return 'Search is too long (maximum 256 bytes).';
  if (RegExp(r'[\x00-\x1F\x7F-\x9F]').hasMatch(trimmed)) return 'Search contains unsupported characters.';
  return null;
}

String _required(Object? value, String name, {bool allowEmpty = false}) {
  if (value is String && (allowEmpty || value.trim().isNotEmpty)) return value;
  throw FormatException('$name response is invalid');
}
String? _optional(Object? value) => value is String && value.trim().isNotEmpty ? value.trim() : null;
Map<String, dynamic> _object(Object? value, String name) {
  if (value is Map<String, dynamic>) return value;
  throw FormatException('$name response is invalid');
}
List<Map<String, dynamic>> _items(Object? value) {
  if (value is List && value.every((item) => item is Map<String, dynamic>)) {
    return value.cast<Map<String, dynamic>>();
  }
  throw const FormatException('Search collection response is invalid');
}
