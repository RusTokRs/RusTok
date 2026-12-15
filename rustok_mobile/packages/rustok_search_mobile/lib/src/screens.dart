import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

class SearchScreen extends ConsumerStatefulWidget {
  const SearchScreen({super.key, this.initialQuery, required this.onOpenResult, this.onOpenSuggestion});
  final String? initialQuery;
  final ValueChanged<SearchItem> onOpenResult;
  /// Returns true when the host opened a document suggestion; otherwise its
  /// title is submitted as a normal query.
  final bool Function(SearchSuggestion)? onOpenSuggestion;

  @override
  ConsumerState<SearchScreen> createState() => _SearchScreenState();
}

class _SearchScreenState extends ConsumerState<SearchScreen> {
  late final TextEditingController _controller;
  Timer? _debounce;
  final _items = <SearchItem>[];
  final _seen = <String>{};
  List<SearchSuggestion> _suggestions = [];
  List<SearchPreset> _presets = [];
  String? _preset;
  String? _lastQuery;
  String? _lastPreset;
  int _total = 0;
  int _offset = 0;
  int _request = 0;
  int _suggestionRequest = 0;
  int _presetRequest = 0;
  bool _loading = false;
  bool _searched = false;
  bool _hasMore = false;
  bool _retryMore = false;
  bool _retryable = true;
  String? _error;
  String? _suggestionsError;
  String? _presetsError;

  @override
  void initState() {
    super.initState();
    _controller = TextEditingController(text: widget.initialQuery ?? '');
    if (_controller.text.trim().isNotEmpty) _search();
    _loadPresets();
  }

  @override
  void didUpdateWidget(SearchScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.initialQuery != widget.initialQuery) {
      _controller.text = widget.initialQuery ?? '';
      _search();
    }
  }

  @override
  void dispose() {
    _debounce?.cancel();
    _request++;
    _suggestionRequest++;
    _presetRequest++;
    _controller.dispose();
    super.dispose();
  }

  Future<void> _loadPresets() async {
    final request = ++_presetRequest;
    if (mounted) setState(() => _presetsError = null);
    try {
      final presets = await ref.read(searchRepositoryProvider).presets();
      if (mounted && request == _presetRequest) setState(() => _presets = presets);
    } catch (_) {
      if (mounted && request == _presetRequest) setState(() => _presetsError = 'Filter presets are unavailable');
    }
  }

  void _clearSuggestions() {
    _debounce?.cancel();
    _suggestionRequest++;
    _suggestions = [];
    _suggestionsError = null;
  }

  Future<void> _loadSuggestions(String query, int request) async {
    try {
      final suggestions = await ref.read(searchRepositoryProvider).suggestions(query);
      if (mounted && request == _suggestionRequest) {
        setState(() { _suggestions = suggestions; _suggestionsError = null; });
      }
    } catch (_) {
      if (mounted && request == _suggestionRequest) {
        setState(() { _suggestions = []; _suggestionsError = 'Suggestions are unavailable'; });
      }
    }
  }

  void _onChanged(String value) {
    _clearSuggestions();
    final request = _suggestionRequest;
    final query = value.trim();
    setState(() {});
    if (query.length < 2 || searchQueryError(query) != null) return;
    _debounce = Timer(const Duration(milliseconds: 300), () => _loadSuggestions(query, request));
  }

  void _retrySuggestions() {
    _debounce?.cancel();
    final query = _controller.text.trim();
    if (query.length < 2 || searchQueryError(query) != null) return;
    final request = ++_suggestionRequest;
    setState(() => _suggestionsError = null);
    _loadSuggestions(query, request);
  }

  void _selectSuggestion(SearchSuggestion suggestion) {
    _clearSuggestions();
    if (suggestion.kind == 'document' && widget.onOpenSuggestion?.call(suggestion) == true) {
      setState(() {});
      return;
    }
    _controller.text = suggestion.text;
    _search();
  }

  void _resetResults() {
    _items.clear(); _seen.clear(); _offset = 0; _total = 0; _hasMore = false; _retryMore = false;
  }

  Future<void> _search({bool more = false}) async {
    final query = _controller.text.trim();
    final request = ++_request;
    _clearSuggestions();
    final validation = searchQueryError(query);
    if (query.isEmpty || validation != null) {
      setState(() {
        _resetResults(); _lastQuery = null; _lastPreset = null; _searched = false; _loading = false;
        _error = validation; _retryable = false;
      });
      return;
    }
    final scopeChanged = _lastQuery != query || _lastPreset != _preset;
    final loadMore = more && !scopeChanged && _hasMore;
    if (scopeChanged) _resetResults();
    final offset = loadMore ? _offset : 0;
    _lastQuery = query;
    _lastPreset = _preset;
    setState(() { _loading = true; _error = null; _searched = true; _retryMore = loadMore; _retryable = true; });
    try {
      final page = await ref.read(searchRepositoryProvider).search(query, presetKey: _preset, offset: offset);
      if (!mounted || request != _request) return;
      setState(() {
        if (!loadMore) _resetResults();
        for (final item in page.items) {
          final key = '${item.sourceModule ?? ''}:${item.entityType}:${item.id}';
          if (_seen.add(key)) _items.add(item);
        }
        _offset += page.items.length;
        _total = page.total;
        _hasMore = page.items.isNotEmpty && _offset < _total;
        _retryMore = false;
      });
    } catch (_) {
      if (mounted && request == _request) setState(() { _error = 'Search is unavailable'; _retryable = true; });
    } finally {
      if (mounted && request == _request) setState(() => _loading = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    return ListView(padding: const EdgeInsets.all(16), children: [
      Text('Search', style: Theme.of(context).textTheme.headlineMedium),
      const SizedBox(height: 12),
      TextField(controller: _controller, onChanged: _onChanged, onSubmitted: (_) => _search(),
        decoration: InputDecoration(labelText: 'Search products and published content',
          suffixIcon: IconButton(tooltip: 'Search', onPressed: _search, icon: const Icon(Icons.search)))),
      if (_suggestions.isNotEmpty) Wrap(spacing: 8, children: [for (final suggestion in _suggestions)
        ActionChip(label: Text(suggestion.text), onPressed: () => _selectSuggestion(suggestion))]),
      if (_suggestionsError != null) Column(children: [Text(_suggestionsError!),
        TextButton(onPressed: _retrySuggestions, child: const Text('Retry suggestions'))]),
      if (_presetsError != null) Column(children: [Text(_presetsError!),
        TextButton(onPressed: _loadPresets, child: const Text('Retry filters'))]),
      if (_presets.isNotEmpty) Wrap(spacing: 8, children: [for (final preset in _presets)
        FilterChip(label: Text(preset.label), selected: _preset == preset.key, onSelected: (selected) {
          setState(() => _preset = selected ? preset.key : null); _search();
        })]),
      if (_loading) const Padding(padding: EdgeInsets.all(16), child: Center(child: CircularProgressIndicator())),
      if (_error != null) Column(children: [Text(_error!), if (_retryable)
        TextButton(onPressed: () => _search(more: _retryMore), child: const Text('Retry'))]),
      if (_searched && !_loading && _error == null) Text('$_total results'),
      if (_searched && !_loading && _error == null && _items.isEmpty && _total == 0) const Text('No results found.'),
      for (final item in _items) Card(child: ListTile(title: Text(item.title), subtitle: Text(item.snippet ?? item.entityType),
        trailing: const Icon(Icons.chevron_right), onTap: () => widget.onOpenResult(item))),
      if (!_loading && _error == null && _hasMore)
        TextButton(onPressed: () => _search(more: true), child: const Text('Load more')),
    ]);
  }
}
