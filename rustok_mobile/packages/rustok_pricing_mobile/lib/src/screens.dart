// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

/// Public pricing atlas: catalog, channel/price-list/currency context and the
/// selected product's variant price matrix.
///
/// Discovery (channels, price lists, currency coverage) survives a failed
/// re-quote so the user can correct the context; the product data never does.
/// Amounts are displayed exactly as the server sends them — money arithmetic
/// stays owner-owned.
class PricingScreen extends ConsumerStatefulWidget {
  const PricingScreen({super.key, required this.onBack});

  final VoidCallback onBack;

  @override
  ConsumerState<PricingScreen> createState() => _PricingScreenState();
}

class _PricingScreenState extends ConsumerState<PricingScreen> {
  static const _quantityMin = 1;
  static const _quantityMax = 2147483647;

  PricingQuery _query = const PricingQuery(quantity: 1);
  PricingData? _data;
  List<PricingChannelOption> _channels = const <PricingChannelOption>[];
  List<PricingPriceListOption> _priceLists = const <PricingPriceListOption>[];
  Set<String> _currencies = <String>{};
  bool _loading = false;
  bool _invalidContext = false;
  bool _loadFailed = false;
  String? _quantityError;
  int _request = 0;
  final TextEditingController _quantityController = TextEditingController(text: '1');

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _request++;
    _quantityController.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final request = ++_request;
    // Admission happens before any I/O: an invalid context is a request
    // error, not a transport failure.
    try {
      normalizePricingQuery(pricingContextQuery(_query));
    } on FormatException {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _invalidContext = true;
        _loadFailed = false;
        _data = null;
      });
      return;
    }
    setState(() {
      _loading = true;
      _invalidContext = false;
      _loadFailed = false;
    });
    final PricingRepository repository;
    try {
      repository = ref.read(pricingRepositoryProvider);
    } catch (error) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _loadFailed = true;
        _data = null;
      });
      return;
    }
    try {
      final data = await repository.load(_query);
      if (!mounted || request != _request) return;
      setState(() {
        _data = data;
        _channels = data.availableChannels;
        _priceLists = data.activePriceLists;
        _currencies = <String>{
          for (final item in data.products.items) ...item.currencies,
          for (final variant in data.selectedProduct?.variants ?? const <PricingVariant>[])
            for (final price in variant.prices) price.currencyCode,
        };
        _loading = false;
      });
    } catch (_) {
      if (!mounted || request != _request) return;
      // Discovery is retained; the failed read's product data is dropped.
      setState(() {
        _loading = false;
        _loadFailed = true;
        _data = null;
      });
    }
  }

  void _applyContext(PricingQuery next) {
    setState(() => _query = next);
    _load();
  }

  void _toggleSelection(String handle) {
    final next = _query.selectedHandle == handle ? null : handle;
    _applyContext(_query.withSelectedHandle(next));
  }

  void _resetContext() {
    _quantityController.text = '1';
    _quantityError = null;
    _applyContext(const PricingQuery(quantity: 1));
  }

  void _submitQuantity(String raw) {
    final trimmed = raw.trim();
    final parsed = int.tryParse(trimmed);
    if (parsed == null || parsed < _quantityMin || parsed > _quantityMax) {
      setState(() => _quantityError = 'Enter a whole quantity from 1 to 2147483647.');
      return;
    }
    setState(() => _quantityError = null);
    _applyContext(_query.withQuantity(parsed));
  }

  Set<String> get _availableCurrencies =>
      pricingCurrencies(_currencies, _query.currencyCode);

  Widget _contextBar() {
    final theme = Theme.of(context);
    final currency = _query.currencyCode;
    final hasCurrency = currency != null && currency.isNotEmpty;
    return Wrap(
      spacing: 16,
      runSpacing: 12,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: <Widget>[
        if (_channels.isNotEmpty)
          _dropdown<String>(
            label: 'Channel:',
            value: _query.channelId,

            items: <DropdownMenuItem<String>>[
              const DropdownMenuItem<String>(value: null, child: Text('Current channel')),
              for (final channel in _channels)
                DropdownMenuItem<String>(
                  value: channel.id,
                  child: Text('${channel.name} (${channel.slug})'),
                ),
            ],
            onChanged: (value) => _applyContext(_query.withChannel(value, _channels)),
          ),
        if (_priceLists.isNotEmpty)
          _dropdown<String>(
            label: 'Price List:',
            value: _query.priceListId,

            enabled: hasCurrency,
            items: <DropdownMenuItem<String>>[
              const DropdownMenuItem<String>(value: null, child: Text('Default')),
              for (final list in _priceLists)
                DropdownMenuItem<String>(
                  value: list.id,
                  child: Text('${list.name} (${list.listType})'),
                ),
            ],
            onChanged: hasCurrency
                ? (value) => _applyContext(_query.withPriceListId(value))
                : null,
          ),
        _dropdown<String>(
          label: 'Currency:',
          value: hasCurrency ? currency : null,

          items: <DropdownMenuItem<String>>[
            const DropdownMenuItem<String>(value: null, child: Text('—')),
            for (final code in _availableCurrencies)
              DropdownMenuItem<String>(value: code, child: Text(code)),
          ],
          onChanged: (value) {
            _quantityError = null;
            _applyContext(_query.withCurrencyCode(value ?? ''));
          },
        ),
        SizedBox(
          width: 132,
          child: TextField(
            key: const ValueKey('pricing-quantity-input'),
            controller: _quantityController,
            enabled: hasCurrency,
            keyboardType: TextInputType.number,
            decoration: InputDecoration(
              labelText: 'Quantity:',
              errorText: _quantityError,
              isDense: true,
            ),
            onSubmitted: _submitQuantity,
          ),
        ),
      ],
    );
  }

  Widget _dropdown<T>({
    required String label,
    required T? value,
    required List<DropdownMenuItem<T>> items,
    required ValueChanged<T?>? onChanged,
    bool enabled = true,
  }) {
    return InputDecorator(
      decoration: InputDecoration(
        labelText: label,
        isDense: true,
        border: const OutlineInputBorder(),
        enabled: enabled,
      ),
      child: DropdownButtonHideUnderline(
        child: DropdownButton<T>(
          value: value,
          isDense: true,
          isExpanded: false,
          items: items,
          onChanged: enabled ? onChanged : null,
        ),
      ),
    );
  }

  Widget _errorSection() {
    final invalid = _invalidContext;
    final theme = Theme.of(context);
    return Container(
      key: ValueKey(invalid ? 'pricing-invalid-context' : 'pricing-load-error'),
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: theme.colorScheme.errorContainer,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          Text(
            invalid
                ? 'The price context in this link is invalid. Reset it before requesting prices.'
                : 'Failed to load pricing data',
            style: theme.textTheme.bodyMedium,
          ),
          const SizedBox(height: 8),
          FilledButton.tonal(
            key: ValueKey(invalid ? 'pricing-reset-context' : 'pricing-retry'),
            onPressed: invalid ? _resetContext : _load,
            child: Text(invalid ? 'Reset price context' : 'Retry'),
          ),
        ],
      ),
    );
  }

  Widget _productDetail(PricingProductDetail product) {
    final theme = Theme.of(context);
    final locale = Localizations.localeOf(context).toString();
    final translation = product.translations
            .where((item) => item.locale == locale)
            .firstOrNull ??
        (product.translations.isEmpty ? null : product.translations.first);
    final title = translation?.title ?? product.id;
    final description = translation?.description;
    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainerHighest.withValues(alpha: 0.5),
        borderRadius: BorderRadius.circular(16),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: <Widget>[
              Chip(label: Text((product.productType ?? 'Product').toUpperCase())),
              Chip(
                key: const ValueKey('pricing-product-status'),
                label: Text(_capitalize(product.status)),
                backgroundColor: theme.colorScheme.secondaryContainer,
              ),
            ],
          ),
          const SizedBox(height: 12),
          Text(title, style: theme.textTheme.titleLarge),
          if (description != null && description.isNotEmpty) ...<Widget>[
            const SizedBox(height: 8),
            Text(description, style: theme.textTheme.bodyMedium),
          ],
          const SizedBox(height: 16),
          Text(
            'VARIANT PRICE MATRIX',
            style: theme.textTheme.labelSmall?.copyWith(letterSpacing: 1.4),
          ),
          const SizedBox(height: 8),
          if (product.variants.isEmpty)
            Text('No variants.', style: theme.textTheme.bodyMedium)
          else
            for (final variant in product.variants) _variantRow(variant, product),
        ],
      ),
    );
  }

  Widget _variantRow(PricingVariant variant, PricingProductDetail product) {
    final theme = Theme.of(context);
    final view = pricingVariantView(variant, product.resolutionContext);
    final base = view.basePrice;
    final effective = view.effective;
    return Container(
      key: ValueKey('pricing-variant-${variant.id}'),
      padding: const EdgeInsets.symmetric(vertical: 10),
      decoration: BoxDecoration(
        border: Border(bottom: BorderSide(color: theme.dividerColor.withValues(alpha: 0.4))),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Row(
            children: <Widget>[
              Expanded(
                child: Text(variant.title, style: theme.textTheme.titleSmall),
              ),
              if (view.onSale)
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                  decoration: BoxDecoration(
                    color: theme.colorScheme.primaryContainer,
                    borderRadius: BorderRadius.circular(999),
                  ),
                  child: Text(
                    'On Sale',
                    style: theme.textTheme.labelSmall
                        ?.copyWith(color: theme.colorScheme.onPrimaryContainer),
                  ),
                )
              else if (effective != null)
                Text('Standard', style: theme.textTheme.labelSmall)
              else
                const Text('—'),
            ],
          ),
          const SizedBox(height: 4),
          if (variant.sku != null && variant.sku!.isNotEmpty)
            Text('SKU ${variant.sku}', style: theme.textTheme.bodySmall),
          const SizedBox(height: 4),
          Wrap(
            spacing: 12,
            runSpacing: 4,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: <Widget>[
              Text(
                'Base ${base == null ? '—' : '${base.amount} ${base.currencyCode}'}',
                style: theme.textTheme.bodySmall,
              ),
              if (effective != null)
                Row(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.baseline,
                  textBaseline: TextBaseline.alphabetic,
                  children: <Widget>[
                    Text(
                      '${effective.amount} ${effective.currencyCode}',
                      style: theme.textTheme.titleSmall
                          ?.copyWith(color: theme.colorScheme.primary),
                    ),
                    if (effective.compareAtAmount != null &&
                        effective.compareAtAmount!.isNotEmpty) ...<Widget>[
                      const SizedBox(width: 6),
                      Text(
                        effective.compareAtAmount!,
                        style: theme.textTheme.bodySmall
                            ?.copyWith(decoration: TextDecoration.lineThrough),
                      ),
                    ],
                    if (view.onSale &&
                        effective.discountPercent != null &&
                        effective.discountPercent!.isNotEmpty) ...<Widget>[
                      const SizedBox(width: 6),
                      Text(
                        '-${effective.discountPercent}%',
                        style: theme.textTheme.labelSmall
                            ?.copyWith(color: theme.colorScheme.error),
                      ),
                    ],
                  ],
                )
              else
                const Text('—'),
            ],
          ),
        ],
      ),
    );
  }

  Widget _catalogCard(PricingProductListItem item, {required bool selected}) {
    final theme = Theme.of(context);
    return InkWell(
      key: ValueKey('pricing-card-${item.handle}'),
      borderRadius: BorderRadius.circular(16),
      onTap: () => _toggleSelection(item.handle),
      child: Container(
        padding: const EdgeInsets.all(16),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(16),
          border: Border.all(
            color: selected ? theme.colorScheme.primary : theme.dividerColor,
          ),
          color: selected ? theme.colorScheme.primary.withValues(alpha: 0.05) : null,
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Row(
              children: <Widget>[
                Chip(label: Text((item.productType ?? 'Product').toUpperCase())),
                const Spacer(),
                if (item.saleVariantCount > 0)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                    decoration: BoxDecoration(
                      color: theme.colorScheme.errorContainer,
                      borderRadius: BorderRadius.circular(999),
                    ),
                    child: Text(
                      'Sale',
                      style: theme.textTheme.labelSmall
                          ?.copyWith(color: theme.colorScheme.onErrorContainer),
                    ),
                  ),
              ],
            ),
            const SizedBox(height: 8),
            Text(item.title, style: theme.textTheme.titleMedium),
            const SizedBox(height: 4),
            Text(
              '${item.vendor == null || item.vendor!.isEmpty ? '' : '${item.vendor} · '}@${item.handle}',
              style: theme.textTheme.bodySmall,
            ),
            const SizedBox(height: 12),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceBetween,
              children: <Widget>[
                Text('${item.variantCount} var.', style: theme.textTheme.bodySmall),
                Text(
                  selected ? 'Selected' : 'Inspect prices',
                  style: theme.textTheme.labelMedium?.copyWith(
                    color: theme.colorScheme.primary,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  static String _capitalize(String value) {
    if (value.isEmpty) return value;
    return value[0].toUpperCase() + value.substring(1);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final data = _data;
    final selectedProduct = data?.selectedProduct;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Pricing'),
        leading: IconButton(
          icon: const Icon(Icons.arrow_back),
          tooltip: 'Back',
          onPressed: widget.onBack,
        ),
      ),
      body: SafeArea(
        child: ListView(
          padding: const EdgeInsets.all(16),
          children: <Widget>[
            Container(
              padding: const EdgeInsets.all(16),
              decoration: BoxDecoration(
                color: theme.colorScheme.surfaceContainerHighest.withValues(alpha: 0.5),
                borderRadius: BorderRadius.circular(16),
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
                    decoration: BoxDecoration(
                      border: Border.all(color: theme.dividerColor),
                      borderRadius: BorderRadius.circular(999),
                    ),
                    child: Text(
                      'PRICING',
                      style: theme.textTheme.labelSmall?.copyWith(letterSpacing: 2),
                    ),
                  ),
                  const SizedBox(height: 12),
                  Text('Public pricing atlas from the pricing module',
                      style: theme.textTheme.headlineSmall),
                  const SizedBox(height: 8),
                  Text(
                    'This storefront route reads pricing visibility, currency coverage and sale markers through the pricing-owned package.',
                    style: theme.textTheme.bodyMedium,
                  ),
                  const SizedBox(height: 16),
                  _contextBar(),
                  const SizedBox(height: 8),
                  Align(
                    alignment: Alignment.centerLeft,
                    child: TextButton(
                      key: const ValueKey('pricing-reset'),
                      onPressed: _resetContext,
                      child: const Text('Reset price context'),
                    ),
                  ),
                ],
              ),
            ),
            if (_invalidContext || _loadFailed) ...<Widget>[
              const SizedBox(height: 16),
              _errorSection(),
            ],
            if (_loading && data == null) ...<Widget>[
              const SizedBox(height: 24),
              const Center(child: CircularProgressIndicator()),
            ],
            if (data != null) ...<Widget>[
              if (selectedProduct != null) ...<Widget>[
                const SizedBox(height: 24),
                Row(
                  mainAxisAlignment: MainAxisAlignment.spaceBetween,
                  children: <Widget>[
                    Expanded(
                      child: Text('Selected Product Detail',
                          style: theme.textTheme.titleMedium),
                    ),
                    TextButton(
                      key: const ValueKey('pricing-clear-selection'),
                      onPressed: () => _applyContext(_query.withSelectedHandle(null)),
                      child: const Text('Clear selection'),
                    ),
                  ],
                ),
                const SizedBox(height: 8),
                _productDetail(selectedProduct),
              ],
              const SizedBox(height: 24),
              Row(
                mainAxisAlignment: MainAxisAlignment.spaceBetween,
                children: <Widget>[
                  Expanded(
                    child:
                        Text('Product Pricing Catalog', style: theme.textTheme.titleMedium),
                  ),
                  Text('Total products: ${data.products.total}',
                      style: theme.textTheme.bodySmall),
                ],
              ),
              const SizedBox(height: 12),
              if (data.products.items.isEmpty)
                Container(
                  key: const ValueKey('pricing-empty-catalog'),
                  padding: const EdgeInsets.all(32),
                  alignment: Alignment.center,
                  decoration: BoxDecoration(
                    border: Border.all(color: theme.dividerColor, style: BorderStyle.solid),
                    borderRadius: BorderRadius.circular(16),
                  ),
                  child: Text('No products found', style: theme.textTheme.bodyMedium),
                )
              else
                for (final item in data.products.items) ...<Widget>[
                  const SizedBox(height: 12),
                  _catalogCard(
                    item,
                    // The card marks the raw selection, not the resolved
                    // default: the web client behaves the same way.
                    selected: _query.selectedHandle == item.handle,
                  ),
                ],
            ],
          ],
        ),
      ),
    );
  }
}
