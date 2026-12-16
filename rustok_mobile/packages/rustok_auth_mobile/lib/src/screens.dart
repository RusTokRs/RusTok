import 'package:app_graphql/app_graphql.dart';
import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';
import 'sign_out.dart';

class SignInScreen extends ConsumerStatefulWidget {
  const SignInScreen({super.key, required this.onSignedIn, this.title = 'Sign in'});
  final Future<void> Function(AuthSession) onSignedIn;
  final String title;
  @override
  ConsumerState<SignInScreen> createState() => _SignInScreenState();
}

class _SignInScreenState extends ConsumerState<SignInScreen> {
  final _form = GlobalKey<FormState>();
  final _email = TextEditingController();
  final _password = TextEditingController();
  bool _busy = false;
  String? _error;
  AuthSession? _pendingSession;
  String? _pendingEmail;
  String? _pendingPassword;

  @override
  void dispose() { _clearPending(); _email.dispose(); _password.dispose(); super.dispose(); }

  void _clearPending() { _pendingSession = null; _pendingEmail = null; _pendingPassword = null; }

  void _credentialsChanged(String _) {
    if (_pendingSession != null && _email.text == _pendingEmail && _password.text == _pendingPassword) return;
    if (_pendingSession == null && _error == null) return;
    setState(() { _clearPending(); _error = null; });
  }

  Future<void> _submit() async {
    if (_busy || !(_form.currentState?.validate() ?? false)) return;
    setState(() { _busy = true; _error = null; });
    try {
      final pending = _pendingSession;
      final AuthSession session;
      if (pending != null && !pending.isExpired) {
        session = pending;
      } else {
        _clearPending();
        try {
          session = await ref.read(authRepositoryProvider).signIn(_email.text, _password.text);
        } catch (error) {
          if (mounted) setState(() => _error = _signInMessage(error));
          return;
        }
      }
      if (!mounted) return;
      _pendingSession = session;
      _pendingEmail = _email.text;
      _pendingPassword = _password.text;
      try {
        await widget.onSignedIn(session);
        _clearPending();
      } catch (_) {
        if (mounted) setState(() => _error = 'Sign-in could not be saved on this device. Try again.');
      }
    } finally { if (mounted) setState(() => _busy = false); }
  }

  String _signInMessage(Object error) {
    final failure = authFailure(error);
    if (failure == null) return 'Sign-in could not be confirmed. Check your connection and try again.';
    return switch (failure.kind) {
      AuthFailureKind.unauthenticated || AuthFailureKind.invalidInput => 'Sign-in failed. Check your credentials and try again.',
      AuthFailureKind.permissionDenied => 'Sign-in is not allowed for this account.',
      AuthFailureKind.rateLimited => failure.retryAfter != null && failure.retryAfter! > 0 && failure.retryAfter! <= maxAuthRetryAfterSeconds
          ? 'Too many sign-in attempts. Try again in ${failure.retryAfter} seconds.'
          : 'Too many sign-in attempts. Try again later.',
      AuthFailureKind.conflict => 'Sign-in could not be completed. Try again.',
      AuthFailureKind.unavailable => 'Sign-in is temporarily unavailable. Try again.',
    };
  }

  @override
  Widget build(BuildContext context) => Center(child: SingleChildScrollView(padding: const EdgeInsets.all(24),
    child: Form(key: _form, child: Column(mainAxisSize: MainAxisSize.min, children: [
      Text(widget.title, style: Theme.of(context).textTheme.headlineMedium),
      const SizedBox(height: 24),
      TextFormField(controller: _email, keyboardType: TextInputType.emailAddress, enabled: !_busy,
        onChanged: _credentialsChanged, autofillHints: const [AutofillHints.username], decoration: const InputDecoration(labelText: 'Email'),
        validator: (value) => value == null || !value.trim().contains('@') ? 'Enter a valid email' : null),
      const SizedBox(height: 12),
      TextFormField(controller: _password, obscureText: true, enabled: !_busy, onChanged: _credentialsChanged,
        autofillHints: const [AutofillHints.password], decoration: const InputDecoration(labelText: 'Password'),
        validator: (value) => value == null || value.isEmpty ? 'Enter your password' : null),
      if (_error != null) Padding(padding: const EdgeInsets.all(8), child: Text(_error!,
        style: TextStyle(color: Theme.of(context).colorScheme.error))),
      const SizedBox(height: 16),
      FilledButton(onPressed: _busy ? null : _submit, child: _busy ? const CircularProgressIndicator() : const Text('Sign in')),
    ]))));
}

class AccountScreen extends StatefulWidget {
  const AccountScreen({super.key, required this.email, required this.onOrders, required this.onSignOut,
    this.onNotifications});
  final String email;
  final VoidCallback onOrders;
  final Future<void> Function() onSignOut;
  final VoidCallback? onNotifications;
  @override
  State<AccountScreen> createState() => _AccountScreenState();
}

class _AccountScreenState extends State<AccountScreen> {
  bool _busy = false;
  String? _error;
  Future<void> _signOut() async {
    if (_busy) return;
    setState(() { _busy = true; _error = null; });
    try { await widget.onSignOut(); }
    catch (error) { if (mounted) setState(() => _error = _signOutMessage(error)); }
    finally { if (mounted) setState(() => _busy = false); }
  }
  @override
  Widget build(BuildContext context) => ListView(padding: const EdgeInsets.all(16), children: [
    Text('Account', style: Theme.of(context).textTheme.headlineMedium), Text(widget.email),
    ListTile(leading: const Icon(Icons.receipt_long_outlined), title: const Text('Orders'), onTap: widget.onOrders),
    if (widget.onNotifications != null)
      ListTile(leading: const Icon(Icons.notifications_outlined), title: const Text('Notifications'),
        onTap: widget.onNotifications),
    ListTile(leading: const Icon(Icons.logout), title: const Text('Sign out'), onTap: _busy ? null : _signOut),
    if (_error != null) Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
  ]);
}

class SignOutButton extends StatefulWidget {
  const SignOutButton({super.key, required this.onSignOut});
  final Future<void> Function() onSignOut;
  @override
  State<SignOutButton> createState() => _SignOutButtonState();
}

class _SignOutButtonState extends State<SignOutButton> {
  bool _busy = false;
  Future<void> _signOut() async {
    if (_busy) return;
    setState(() => _busy = true);
    ScaffoldMessenger.of(context).hideCurrentSnackBar();
    try { await widget.onSignOut(); }
    catch (error) { if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(_signOutMessage(error)))); }
    finally { if (mounted) setState(() => _busy = false); }
  }
  @override
  Widget build(BuildContext context) => IconButton(tooltip: 'Sign out', onPressed: _busy ? null : _signOut, icon: const Icon(Icons.logout));
}

String _signOutMessage(Object error) {
  if (error is SignOutLocalFailure) return 'Sign-out was confirmed, but this device could not clear the session. Retry.';
  final failure = authFailure(error);
  if (failure?.kind == AuthFailureKind.rateLimited) {
    final retry = failure!.retryAfter;
    return retry != null && retry > 0 && retry <= maxAuthRetryAfterSeconds
      ? 'Too many sign-out attempts. Try again in $retry seconds.'
      : 'Too many sign-out attempts. Try again later.';
  }
  if (failure?.kind == AuthFailureKind.unavailable) return 'Sign-out is temporarily unavailable. Retry to end this session.';
  if (failure?.kind == AuthFailureKind.permissionDenied) return 'Sign-out was not allowed. Retry to end this session.';
  if (failure?.kind == AuthFailureKind.conflict) return 'Sign-out could not be completed. Retry to end this session.';
  return 'Sign-out was not confirmed. Retry to end this session.';
}

class AuthSessionRecoveryView extends StatefulWidget {
  const AuthSessionRecoveryView({super.key, required this.onSignInAgain});
  final Future<void> Function() onSignInAgain;
  @override
  State<AuthSessionRecoveryView> createState() => _AuthSessionRecoveryViewState();
}

class _AuthSessionRecoveryViewState extends State<AuthSessionRecoveryView> {
  bool _busy = false;
  String? _error;

  Future<void> _recover() async {
    if (_busy) return;
    setState(() { _busy = true; _error = null; });
    try { await widget.onSignInAgain(); }
    catch (_) { if (mounted) setState(() => _error = 'Session could not be cleared on this device. Retry.'); }
    finally { if (mounted) setState(() => _busy = false); }
  }

  @override
  Widget build(BuildContext context) => Center(child: Padding(padding: const EdgeInsets.all(24),
    child: Column(mainAxisSize: MainAxisSize.min, children: [
      const Text('Session renewal could not be confirmed. Sign in again to continue.'),
      if (_error != null) Padding(padding: const EdgeInsets.only(top: 12), child: Text(_error!,
        style: TextStyle(color: Theme.of(context).colorScheme.error))),
      const SizedBox(height: 12),
      FilledButton(onPressed: _busy ? null : _recover,
        child: _busy ? const CircularProgressIndicator() : const Text('Sign in again')),
    ])));
}
