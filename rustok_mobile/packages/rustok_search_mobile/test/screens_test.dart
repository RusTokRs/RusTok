import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_search_mobile/rustok_search_mobile.dart';

void main() {
  const first = SearchItem(id: '1', title: 'First', entityType: 'product', sourceModule: 'commerce');
  const second = SearchItem(id: '2', title: 'Second', entityType: 'product', sourceModule: 'commerce');

  Future<void> mount(WidgetTester tester, _Search repository, {String? initialQuery,
    bool Function(SearchSuggestion)? onSuggestion}) async {
    await tester.pumpWidget(ProviderScope(overrides: [searchRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: SearchScreen(initialQuery: initialQuery, onOpenResult: (_) {},
        onOpenSuggestion: onSuggestion)))));
    await tester.pumpAndSettle();
  }

  testWidgets('a successful empty search is distinct from a failure', (tester) async {
    final repository = _Search();
    await mount(tester, repository, initialQuery: 'nothing');
    expect(find.text('0 results'), findsOneWidget);
    expect(find.text('No results found.'), findsOneWidget);
    expect(find.text('Search is unavailable'), findsNothing);
  });

  testWidgets('failed pagination keeps results and retries the same offset', (tester) async {
    final repository = _Search();
    repository.searcher = (query, preset, offset) async {
      if (offset == 0) return const SearchPage(items: [first], total: 2);
      if (repository.failMore) throw StateError('network');
      return const SearchPage(items: [second], total: 2);
    };
    repository.failMore = true;
    await mount(tester, repository, initialQuery: 'phone');
    expect(find.text('First'), findsOneWidget);
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(find.text('Search is unavailable'), findsOneWidget);
    expect(repository.calls, [('phone', null, 0), ('phone', null, 1)]);
    repository.failMore = false;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(find.text('Second'), findsOneWidget);
    expect(repository.calls, [('phone', null, 0), ('phone', null, 1), ('phone', null, 1)]);
  });

  testWidgets('a failed same-scope search keeps results and retries offset zero', (tester) async {
    final repository = _Search();
    repository.searcher = (query, preset, offset) async {
      if (repository.failMore) throw StateError('network');
      return SearchPage(items: [repository.calls.length == 1 ? first : second], total: 1);
    };
    await mount(tester, repository, initialQuery: 'phone');
    expect(find.text('First'), findsOneWidget);
    repository.failMore = true;
    await tester.tap(find.byTooltip('Search'));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsOneWidget);
    expect(find.text('Search is unavailable'), findsOneWidget);
    expect(repository.calls, [('phone', null, 0), ('phone', null, 0)]);
    repository.failMore = false;
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(repository.calls, [('phone', null, 0), ('phone', null, 0), ('phone', null, 0)]);
    expect(find.text('First'), findsNothing);
    expect(find.text('Second'), findsOneWidget);
  });

  testWidgets('changing presets resets the result scope and stale responses are ignored', (tester) async {
    final repository = _Search()..presetsValue = const [SearchPreset(key: 'products', label: 'Products')];
    final gate = Completer<SearchPage>();
    repository.searcher = (query, preset, offset) async {
      if (preset == null) return gate.future;
      return const SearchPage(items: [second], total: 1);
    };
    await tester.pumpWidget(ProviderScope(overrides: [searchRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: SearchScreen(initialQuery: 'phone', onOpenResult: (_) {})))));
    await tester.pump();
    await tester.pump();
    await tester.tap(find.text('Products'));
    await tester.pumpAndSettle();
    expect(find.text('Second'), findsOneWidget);
    gate.complete(const SearchPage(items: [first], total: 1));
    await tester.pumpAndSettle();
    expect(find.text('First'), findsNothing);
    expect(repository.calls, [('phone', null, 0), ('phone', 'products', 0)]);
  });

  testWidgets('document suggestions open through the host and query suggestions search their text', (tester) async {
    final repository = _Search();
    repository.suggestionsValue = const [SearchSuggestion(text: 'Product', kind: 'document', documentId: 'id',
      entityType: 'product', sourceModule: 'commerce', url: '/store/products/id')];
    SearchSuggestion? opened;
    await mount(tester, repository, onSuggestion: (suggestion) { opened = suggestion; return true; });
    await tester.enterText(find.byType(TextField), 'pr');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    expect(find.text('Product'), findsOneWidget);
    await tester.tap(find.text('Product'));
    expect(opened?.documentId, 'id');
    expect(opened?.sourceModule, 'commerce');
    expect(repository.calls, isEmpty);
    repository.suggestionsValue = const [SearchSuggestion(text: 'phone')];
    await tester.enterText(find.byType(TextField), 'ph');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    await tester.tap(find.text('phone'));
    await tester.pumpAndSettle();
    expect(repository.calls, [('phone', null, 0)]);
  });

  testWidgets('a document the host cannot open falls back to a text search', (tester) async {
    final repository = _Search()..suggestionsValue = const [SearchSuggestion(text: 'Unknown article',
      kind: 'document', documentId: 'id', entityType: 'unknown', sourceModule: 'other')];
    await mount(tester, repository, onSuggestion: (_) => false);
    await tester.enterText(find.byType(TextField), 'un');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(ActionChip, 'Unknown article'));
    await tester.pumpAndSettle();
    expect(repository.calls, [('Unknown article', null, 0)]);
  });

  testWidgets('stale suggestions disappear when the query changes or is submitted', (tester) async {
    final repository = _Search();
    final gate = Completer<List<SearchSuggestion>>();
    repository.suggester = (query) => query == 'old' ? gate.future : Future.value(const [SearchSuggestion(text: 'new')]);
    await mount(tester, repository);
    await tester.enterText(find.byType(TextField), 'old');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.enterText(find.byType(TextField), 'new');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(ActionChip, 'new'), findsOneWidget);
    gate.complete(const [SearchSuggestion(text: 'stale')]);
    await tester.pumpAndSettle();
    expect(find.widgetWithText(ActionChip, 'stale'), findsNothing);
    await tester.tap(find.byTooltip('Search'));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(ActionChip, 'new'), findsNothing);
    expect(repository.calls, [('new', null, 0)]);
  });

  testWidgets('suggestion failures can be retried without submitting a search', (tester) async {
    final repository = _Search();
    var calls = 0;
    repository.suggester = (query) async {
      calls++;
      if (calls == 1) throw StateError('network');
      return const [SearchSuggestion(text: 'phone')];
    };
    await mount(tester, repository);
    await tester.enterText(find.byType(TextField), 'ph');
    await tester.pump(const Duration(milliseconds: 300));
    await tester.pumpAndSettle();
    expect(find.text('Suggestions are unavailable'), findsOneWidget);
    await tester.tap(find.text('Retry suggestions'));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(ActionChip, 'phone'), findsOneWidget);
    expect(repository.calls, isEmpty);
  });

  testWidgets('presets can be retried and invalid queries never offer a futile retry', (tester) async {
    final repository = _Search()..failPresets = true;
    await mount(tester, repository);
    expect(find.text('Filter presets are unavailable'), findsOneWidget);
    repository.failPresets = false;
    repository.presetsValue = const [SearchPreset(key: 'products', label: 'Products')];
    await tester.tap(find.text('Retry filters'));
    await tester.pumpAndSettle();
    expect(find.text('Products'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'a\u0001b');
    await tester.tap(find.byTooltip('Search'));
    await tester.pumpAndSettle();
    expect(find.text('Search contains unsupported characters.'), findsOneWidget);
    expect(find.text('Retry'), findsNothing);
    expect(repository.calls, isEmpty);
  });
}

class _Search implements SearchRepository {
  Future<SearchPage> Function(String, String?, int)? searcher;
  Future<List<SearchSuggestion>> Function(String)? suggester;
  List<SearchSuggestion> suggestionsValue = [];
  List<SearchPreset> presetsValue = [];
  bool failMore = false;
  bool failPresets = false;
  final calls = <(String, String?, int)>[];

  @override
  Future<SearchPage> search(String query, {String? presetKey, int offset = 0}) async {
    calls.add((query, presetKey, offset));
    if (searcher != null) return searcher!(query, presetKey, offset);
    return const SearchPage(items: [], total: 0);
  }
  @override
  Future<List<SearchSuggestion>> suggestions(String query) async {
    if (suggester != null) return suggester!(query);
    return suggestionsValue;
  }
  @override
  Future<List<SearchPreset>> presets() async {
    if (failPresets) throw StateError('network');
    return presetsValue;
  }
}
