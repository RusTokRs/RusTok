import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

class CheckoutShippingOption {
  const CheckoutShippingOption({required this.id, required this.name, required this.amount,
    required this.currency, required this.active});
  final String id;
  final String name;
  final String amount;
  final String currency;
  final bool active;
}

class CheckoutDeliveryGroup {
  const CheckoutDeliveryGroup({required this.profile, this.sellerId, this.selectedId,
    required this.options});
  final String profile;
  final String? sellerId;
  final String? selectedId;
  final List<CheckoutShippingOption> options;
  String? get normalizedSeller => sellerId?.trim().isEmpty == true ? null : sellerId?.trim();
  String get key => jsonEncode([profile.trim(), normalizedSeller]);
  CheckoutShippingOption? get selected {
    for (final option in options) { if (option.active && option.id == selectedId) return option; }
    return null;
  }
}

class CheckoutCart {
  const CheckoutCart({required this.id, required this.status, required this.currency,
    required this.total, required this.lineCount, this.countryCode, this.email, required this.groups});
  final String id;
  final String status;
  final String currency;
  final String total;
  final int lineCount;
  final String? countryCode;
  final String? email;
  final List<CheckoutDeliveryGroup> groups;
  bool get active => status == 'active';
  bool get recoverable => status == 'checking_out' || status == 'completed';
  bool get addressable => groups.every((group) => group.profile.trim().isNotEmpty) &&
    groups.map((group) => group.key).toSet().length == groups.length;
  bool get deliveryReady => addressable && groups.every((group) => group.selected != null);
}

class CheckoutShippingSelection {
  const CheckoutShippingSelection({required this.profile, this.sellerId, required this.optionId});
  final String profile;
  final String? sellerId;
  final String optionId;
  Map<String, dynamic> toJson() => {'shippingProfileSlug': profile, 'sellerId': sellerId,
    'selectedShippingOptionId': optionId};
}

List<CheckoutShippingSelection>? checkoutSelections(CheckoutCart cart,
    {String? groupKey, String? optionId, bool allowInactive = false}) {
  if (!cart.addressable) return null;
  if (groupKey != null && (optionId == null || !cart.groups.any((group) => group.key == groupKey &&
    group.options.any((option) => option.id == optionId && option.active)))) return null;
  final selected = <CheckoutShippingSelection>[];
  for (final group in cart.groups) {
    final id = group.key == groupKey ? optionId : allowInactive ? group.selectedId : group.selected?.id;
    if (allowInactive && (id == null || id.trim().isEmpty)) return null;
    if (id != null) selected.add(CheckoutShippingSelection(profile: group.profile.trim(),
      sellerId: group.normalizedSeller, optionId: id));
  }
  selected.sort((first, second) {
    final profile = first.profile.compareTo(second.profile);
    if (profile != 0) return profile;
    if (first.sellerId == null) return second.sellerId == null ? 0 : -1;
    if (second.sellerId == null) return 1;
    return first.sellerId!.compareTo(second.sellerId!);
  });
  return selected;
}

class CheckoutInput {
  const CheckoutInput({required this.cartId, required this.fullName, required this.email,
    required this.phone, required this.countryCode, required this.city, required this.street,
    required this.postalCode, this.notes, required this.selections});
  final String cartId;
  final String fullName;
  final String email;
  final String phone;
  final String countryCode;
  final String city;
  final String street;
  final String postalCode;
  final String? notes;
  final List<CheckoutShippingSelection> selections;

  String get metadata => jsonEncode({'customer': {'fullName': fullName, 'email': email, 'phone': phone},
    'shippingAddress': {'countryCode': countryCode, 'city': city, 'streetAddress': street, 'postalCode': postalCode},
    'notes': notes?.isEmpty == true ? null : notes});

  Map<String, dynamic> graphQlInput(String locale) => <String, dynamic>{
    'cartId': cartId, 'countryCode': countryCode, 'locale': locale, 'createFulfillment': true,
    'metadata': metadata, if (selections.isNotEmpty) 'shippingSelections': selections.map((selection) => selection.toJson()).toList(),
  };
}

const _checkoutAttemptConflictMessage = 'This cart already has a submission with different details. Check your orders or restore the original details before retrying.';

class CheckoutAttemptConflict implements Exception {
  const CheckoutAttemptConflict();
}

class CheckoutAttemptUnavailable implements Exception {
  const CheckoutAttemptUnavailable();
}

class CheckoutAttemptMissing implements Exception {
  const CheckoutAttemptMissing();
}

/// Explicit owner advice after transmission; absence remains ambiguous.
class CheckoutSubmissionFailure implements Exception {
  const CheckoutSubmissionFailure({required this.retryable, this.code});
  final bool retryable;
  final String? code;
}

abstract interface class CheckoutAttemptStore {
  /// Persists a key before returning it, or rejects a different fingerprint.
  Future<String> keyFor(String cartId, String fingerprint);
  /// Called only after confirmation; failure does not undo the order.
  Future<void> clear(String cartId);
}

/// Optional host capability: recovery never creates a new checkout identity.
abstract interface class CheckoutAttemptRecovery {
  Future<bool> contains(String cartId);
  Future<String?> existing(String cartId, String fingerprint);
}

String checkoutInputFingerprint(CheckoutInput input, String locale) {
  final request = input.graphQlInput(locale);
  request['cartId'] = input.cartId.toLowerCase();
  request['metadata'] = jsonDecode(input.metadata);
  if (input.selections.isNotEmpty) {
    request['shippingSelections'] = input.selections.map((selection) => {
      ...selection.toJson(), 'selectedShippingOptionId': _checkoutUuid(selection.optionId),
    }).toList();
  }
  return sha256.convert(utf8.encode(jsonEncode(_canonicalCheckoutValue(request)))).toString();
}

String _checkoutUuid(String value) => RegExp(r'^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$').hasMatch(value) ? value.toLowerCase() : value;

Object? _canonicalCheckoutValue(Object? value) {
  if (value is Map<String, dynamic>) {
    final keys = value.keys.toList()..sort();
    return <String, dynamic>{for (final key in keys) key: _canonicalCheckoutValue(value[key])};
  }
  if (value is List) return value.map(_canonicalCheckoutValue).toList();
  return value;
}

class CheckoutResult {
  const CheckoutResult({required this.orderId, required this.orderStatus, this.paymentStatus});
  final String orderId;
  final String orderStatus;
  final String? paymentStatus;
}

abstract interface class StorefrontCheckoutRepository {
  Future<CheckoutCart?> cart(String id);
  Future<CheckoutCart> selectShipping(String cartId, List<CheckoutShippingSelection> selections);
  Future<CheckoutResult> complete(String idempotencyKey, CheckoutInput input);
}

final storefrontCheckoutRepositoryProvider = Provider<StorefrontCheckoutRepository>((ref) => throw StateError(
  'The host must provide the storefront checkout repository.',
));

String newCheckoutAttemptKey() {
  final random = Random.secure();
  List<int> bytes;
  do { bytes = List<int>.generate(32, (_) => random.nextInt(256)); }
  while (bytes.every((value) => value == 0));
  return bytes.map((value) => value.toRadixString(16).padLeft(2, '0')).join();
}

class StorefrontCheckoutScreen extends ConsumerStatefulWidget {
  const StorefrontCheckoutScreen({super.key, required this.cartId, this.expectedCartId, this.defaultCountryCode,
    required this.onBackToCart, required this.onContinueShopping, required this.onOpenOrder, this.onConfirmed,
    this.onOpenOrders, this.attemptStore, this.locale = 'en'});
  final String? cartId;
  final String? expectedCartId;
  final String? defaultCountryCode;
  final VoidCallback onBackToCart;
  final VoidCallback onContinueShopping;
  final ValueChanged<String> onOpenOrder;
  final FutureOr<void> Function(String)? onConfirmed;
  final VoidCallback? onOpenOrders;
  final CheckoutAttemptStore? attemptStore;
  final String locale;
  @override
  ConsumerState<StorefrontCheckoutScreen> createState() => _StorefrontCheckoutScreenState();
}

class _StorefrontCheckoutScreenState extends ConsumerState<StorefrontCheckoutScreen> {
  final _form = GlobalKey<FormState>();
  final _name = TextEditingController();
  final _email = TextEditingController();
  final _phone = TextEditingController();
  final _country = TextEditingController();
  final _city = TextEditingController();
  final _street = TextEditingController();
  final _postal = TextEditingController();
  final _notes = TextEditingController();
  CheckoutCart? _cart;
  CheckoutResult? _result;
  CheckoutInput? _unconfirmedInput;
  String? _attemptKey;
  String? _attemptLocale;
  bool _loading = true;
  bool _busy = false;
  bool _recovering = false;
  bool _hasSavedAttempt = false;
  bool _submissionRejected = false;
  String? _error;
  int _loadRequest = 0;
  int _cartGeneration = 0;
  bool _sameCart(int generation, String cartId) => mounted && generation == _cartGeneration &&
    widget.cartId?.toLowerCase() == cartId.toLowerCase();
  bool _current(int generation, String cartId) => _sameCart(generation, cartId) && (widget.expectedCartId == null ||
    widget.expectedCartId!.toLowerCase() == cartId.toLowerCase());
  bool get _countryMatches => _cart?.countryCode == null ||
    _cart!.countryCode!.trim().toUpperCase() == _country.text.trim().toUpperCase();
  bool get _retryInactive => _recovering || (_unconfirmedInput != null && _attemptKey != null);

  @override
  void initState() { super.initState(); _country.text = widget.defaultCountryCode ?? ''; _load(); }
  @override
  void didUpdateWidget(StorefrontCheckoutScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.cartId?.toLowerCase() != widget.cartId?.toLowerCase()) {
      _cartGeneration++; _busy = false;
      _unconfirmedInput = null; _attemptKey = null; _attemptLocale = null; _result = null; _cart = null; _error = null;
      _recovering = false; _hasSavedAttempt = false; _submissionRejected = false;
      _country.text = widget.defaultCountryCode ?? ''; _email.clear(); _load();
    } else if (oldWidget.expectedCartId?.toLowerCase() != widget.expectedCartId?.toLowerCase()) {
      _load();
    }
  }
  @override
  void dispose() {
    _loadRequest++;
    for (final controller in [_name, _email, _phone, _country, _city, _street, _postal, _notes]) { controller.dispose(); }
    super.dispose();
  }

  Future<void> _load() async {
    final request = ++_loadRequest;
    _submissionRejected = false;
    final id = widget.cartId;
    if (widget.expectedCartId != null && (id == null || widget.expectedCartId!.isEmpty || widget.expectedCartId!.toLowerCase() != id.toLowerCase())) {
      setState(() { _loading = false; _cart = null; _error = 'The checkout cart does not match the current cart.'; }); return;
    }
    if (id == null || id.trim().isEmpty) { setState(() { _loading = false; _cart = null; _error = null; }); return; }
    setState(() { _loading = true; _error = null; });
    try {
      final cart = await ref.read(storefrontCheckoutRepositoryProvider).cart(id);
      if (!mounted || request != _loadRequest) return;
      if (cart != null && cart.id.toLowerCase() != id.toLowerCase()) throw const FormatException('Cart reference mismatch');
      var saved = false;
      if (cart != null && cart.recoverable && widget.attemptStore is CheckoutAttemptRecovery) {
        try { saved = await (widget.attemptStore as CheckoutAttemptRecovery).contains(cart.id); }
        catch (_) { debugPrint('Checkout attempt lookup failed'); }
      }
      if (!mounted || request != _loadRequest) return;
      setState(() { _cart = cart; _hasSavedAttempt = saved; if (cart?.countryCode != null && (_country.text.trim().isEmpty || _country.text == widget.defaultCountryCode)) _country.text = cart!.countryCode!; if (cart?.email != null && _email.text.isEmpty) _email.text = cart!.email!; });
    } catch (_) { if (mounted && request == _loadRequest) setState(() => _error = 'Checkout details could not be confirmed.'); }
    finally { if (mounted && request == _loadRequest) setState(() => _loading = false); }
  }

  Future<void> _select(CheckoutDeliveryGroup group, String option) async {
    final cart = _cart;
    if (_busy || cart == null || !cart.active || !_countryMatches) return;
    final generation = _cartGeneration;
    final selections = checkoutSelections(cart, groupKey: group.key, optionId: option);
    if (selections == null) { setState(() => _error = 'This shipping option is unavailable.'); return; }
    setState(() { _busy = true; _error = null; });
    try {
      final updated = await ref.read(storefrontCheckoutRepositoryProvider).selectShipping(cart.id, selections);
      if (!_current(generation, cart.id)) return;
      if (updated.id.toLowerCase() != cart.id.toLowerCase()) throw const FormatException('Cart reference mismatch');
      setState(() => _cart = updated);
    } catch (_) { if (_current(generation, cart.id)) setState(() => _error = 'Shipping could not be updated.'); }
    finally { if (_sameCart(generation, cart.id)) setState(() => _busy = false); }
  }

  Future<void> _submit() async {
    final cart = _cart;
    if (_busy || _submissionRejected || cart == null || cart.lineCount <= 0 || (!cart.active && !_retryInactive) || !(_form.currentState?.validate() ?? false)) return;
    if (_attemptKey != null && _attemptLocale != null && _attemptLocale != widget.locale) {
      setState(() => _error = _checkoutAttemptConflictMessage); return;
    }
    if (_unconfirmedInput != null && _unconfirmedInput!.cartId.toLowerCase() != cart.id.toLowerCase()) {
      setState(() => _error = 'The cart changed. Check your previous order before retrying.'); return;
    }
    if (_unconfirmedInput == null && (!_countryMatches || (cart.active && !cart.deliveryReady))) {
      setState(() => _error = 'Confirm a shipping option for every delivery group and the delivery country.'); return;
    }
    final selections = checkoutSelections(cart, allowInactive: _recovering);
    if (_unconfirmedInput == null && selections == null) {
      setState(() => _error = 'The original shipping selections could not be confirmed. Check your orders before retrying.'); return;
    }
    final input = _unconfirmedInput ?? CheckoutInput(cartId: cart.id, fullName: _name.text.trim(),
      email: _email.text.trim(), phone: _phone.text.trim(), countryCode: _country.text.trim().toUpperCase(),
      city: _city.text.trim(), street: _street.text.trim(), postalCode: _postal.text.trim(),
      notes: _notes.text.trim(), selections: selections!);
    final generation = _cartGeneration;
    var transmitted = false;
    setState(() { _busy = true; _error = null; });
    try {
      final String key;
      if (_attemptKey != null) {
        key = _attemptKey!;
      } else if (_recovering) {
        final recovery = widget.attemptStore;
        if (recovery is! CheckoutAttemptRecovery) throw const CheckoutAttemptMissing();
        final existing = await (recovery as CheckoutAttemptRecovery).existing(cart.id, checkoutInputFingerprint(input, widget.locale));
        if (existing == null) throw const CheckoutAttemptMissing();
        key = _attemptKey = existing;
      } else {
        key = _attemptKey = widget.attemptStore == null ? newCheckoutAttemptKey()
          : await widget.attemptStore!.keyFor(cart.id, checkoutInputFingerprint(input, widget.locale));
      }
      _attemptLocale = widget.locale;
      transmitted = true;
      final result = await ref.read(storefrontCheckoutRepositoryProvider).complete(key, input);
      if (!_current(generation, cart.id)) return;
      if (result.orderId.trim().isEmpty || result.orderStatus.trim().isEmpty) {
        throw const FormatException('Checkout order was not confirmed');
      }
      setState(() { _result = result; _unconfirmedInput = null; });
      final cleanup = <Future<void>>[];
      if (widget.onConfirmed != null) {
        cleanup.add(Future<void>.sync(() async { await widget.onConfirmed!(cart.id); })
          .then<void>((_) {}, onError: (Object _, StackTrace __) { debugPrint('Checkout confirmation cleanup failed'); }));
      }
      if (widget.attemptStore != null) {
        cleanup.add(Future<void>.sync(() async { await widget.attemptStore!.clear(cart.id); })
          .then<void>((_) {}, onError: (Object _, StackTrace __) { debugPrint('Checkout attempt cleanup failed'); }));
      }
      await Future.wait(cleanup);
    } on CheckoutAttemptConflict {
      if (_current(generation, cart.id)) setState(() => _error = _checkoutAttemptConflictMessage);
    } on CheckoutAttemptMissing {
      if (_current(generation, cart.id)) setState(() => _error = 'No saved checkout attempt was found. Check your orders before starting again.');
    } on CheckoutSubmissionFailure catch (failure) {
      if (_current(generation, cart.id)) setState(() {
        if (transmitted) _unconfirmedInput = input;
        _submissionRejected = !failure.retryable;
        _error = _submissionFailureMessage(failure);
      });
    } catch (_) {
      if (_current(generation, cart.id)) setState(() {
        if (transmitted) {
          _unconfirmedInput = input;
          _error = 'Checkout was not confirmed. Retry the same submission or check your orders.';
        } else {
          _error = 'Checkout retry proof could not be recorded. Retry before submitting.';
        }
      });
    } finally { if (_sameCart(generation, cart.id)) setState(() => _busy = false); }
  }

  @override
  Widget build(BuildContext context) {
    if (_loading) return const Center(child: CircularProgressIndicator());
    if (_result != null) return Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
      const Icon(Icons.check_circle_outline, size: 48), const Text('Order confirmed'), Text(_result!.orderId),
      Text(_result!.orderStatus), if (_result!.paymentStatus != null) Text('Payment: ${_result!.paymentStatus}'),
      FilledButton(onPressed: () => widget.onOpenOrder(_result!.orderId), child: const Text('View order')),
      TextButton(onPressed: widget.onContinueShopping, child: const Text('Continue shopping')),
    ]));
    final cart = _cart;
    if (cart == null && _error == null) return Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
      Text('Checkout', style: Theme.of(context).textTheme.headlineMedium), const Text('Start a cart before checkout.'), TextButton(onPressed: widget.onBackToCart, child: const Text('Back to cart')),
      TextButton(onPressed: widget.onContinueShopping, child: const Text('Open catalog'))]));
    if (cart == null) return Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
      Text('Checkout', style: Theme.of(context).textTheme.headlineMedium), Text(_error!),
      TextButton(onPressed: _load, child: const Text('Retry')),
      if (widget.onOpenOrders != null) TextButton(onPressed: widget.onOpenOrders, child: const Text('Check your orders')),
      TextButton(onPressed: widget.onBackToCart, child: const Text('Back to cart'))]));
    if (cart.lineCount <= 0 || (!cart.active && !_retryInactive)) return Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
      Text('Checkout', style: Theme.of(context).textTheme.headlineMedium),
      Text(cart.recoverable ? 'This checkout may already have been submitted.' : 'This cart is not ready for checkout.'),
      if (_hasSavedAttempt && cart.recoverable && cart.lineCount > 0) FilledButton(onPressed: () => setState(() => _recovering = true), child: const Text('Recover checkout')),
      if (widget.onOpenOrders != null) TextButton(onPressed: widget.onOpenOrders, child: const Text('Check your orders')),
      TextButton(onPressed: widget.onBackToCart, child: const Text('Back to cart'))]));
    return ListView(padding: const EdgeInsets.all(16), children: [
      Text('Checkout', style: Theme.of(context).textTheme.headlineMedium),
      Text('${cart.total} ${cart.currency}'), const SizedBox(height: 12),
      if (_recovering) const Text('Enter the original checkout details to recover the same submission.'),
      for (final group in cart.groups) Card(child: Padding(padding: const EdgeInsets.all(12), child: Column(
        crossAxisAlignment: CrossAxisAlignment.start, children: [Text(group.profile),
          for (final option in group.options.where((option) => option.active)) ListTile(
            title: Text('${option.name} · ${option.amount} ${option.currency}'),
            leading: Icon(group.selectedId == option.id ? Icons.radio_button_checked : Icons.radio_button_unchecked),
            selected: group.selectedId == option.id,
            onTap: _busy || _unconfirmedInput != null || _recovering || !_countryMatches || !cart.addressable ? null : () => _select(group, option.id)),
        ]))),
      Form(key: _form, child: Column(children: [
        _field(_name, 'Full name'), _field(_email, 'Email', email: true), _field(_phone, 'Phone'),
        _field(_country, 'Country code'), _field(_city, 'City'), _field(_street, 'Street address'),
        _field(_postal, 'Postal code', required: false), _field(_notes, 'Notes', required: false),
      ])),
      if (!_countryMatches) const Text('Update the cart delivery country before checking out.'),
      if (_error != null) Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
      if (!_submissionRejected) FilledButton(onPressed: _busy || (_unconfirmedInput == null && (!_countryMatches || (cart.active && !cart.deliveryReady))) ? null : _submit,
        child: Text(_unconfirmedInput != null || _recovering ? 'Retry checkout' : 'Place order')),
      if (widget.onOpenOrders != null) TextButton(onPressed: widget.onOpenOrders, child: const Text('Check your orders')),
      TextButton(onPressed: widget.onBackToCart, child: const Text('Back to cart')),
    ]);
  }

  String _submissionFailureMessage(CheckoutSubmissionFailure failure) {
    if (failure.code == 'checkout_reconciliation_required') return 'Checkout requires reconciliation. Check your orders before retrying.';
    if (failure.code == 'checkout_compensation_pending') return 'Checkout recovery is still in progress. Check your orders or retry the same submission later.';
    if (failure.retryable) return 'Checkout is temporarily unavailable. Retry the same submission or check your orders.';
    return 'Checkout was rejected. Check your orders before starting again.';
  }

  Widget _field(TextEditingController controller, String label, {bool required = true, bool email = false}) =>
    TextFormField(controller: controller, enabled: _unconfirmedInput == null, decoration: InputDecoration(labelText: label),
      onChanged: label == 'Country code' ? (_) => setState(() {}) : null,
      validator: (value) {
        final text = value?.trim() ?? '';
        if (required && (text.isEmpty || (email && !text.contains('@')))) return 'Enter $label';
        if (label == 'Country code' && !RegExp(r'^[A-Za-z]{2}$').hasMatch(text)) return 'Enter a two-letter country code';
        return null;
      });
}
