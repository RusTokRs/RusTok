import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

extension NotificationItemStateLabel on NotificationItemState {
  String get label => switch (this) {
    NotificationItemState.unread => 'Unread',
    NotificationItemState.seen => 'Seen',
    NotificationItemState.read => 'Read',
    NotificationItemState.archived => 'Archived',
  };
}

/// Grouped activity inbox. The host owns navigation: groups open through
/// [onOpenGroup], sign-in through [onSignIn], and nothing else.
class NotificationsScreen extends ConsumerStatefulWidget {
  const NotificationsScreen({super.key, required this.onOpenGroup, this.onSignIn});
  final ValueChanged<String> onOpenGroup;
  final VoidCallback? onSignIn;

  @override
  ConsumerState<NotificationsScreen> createState() => _NotificationsScreenState();
}

class _NotificationsScreenState extends ConsumerState<NotificationsScreen> {
  final _groups = <NotificationGroupSummary>[];
  final _seen = <String>{};
  final _cursors = <String>{};
  String? _cursor;
  int? _unread;
  bool _loading = true;
  bool _hasMore = true;
  bool _retryRefresh = false;
  int _request = 0;
  Object? _error;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  Future<void> _load({bool refresh = false}) async {
    final request = ++_request;
    final cursor = refresh ? null : _cursor;
    if (cursor != null) _cursors.add(cursor);
    final loadMore = cursor != null;
    setState(() {
      _loading = true;
      _error = null;
      _retryRefresh = refresh;
    });
    try {
      final repository = ref.read(notificationRepositoryProvider);
      final NotificationGroupPage page;
      if (loadMore) {
        page = await repository.groupSummaries(cursor: cursor);
      } else {
        final results = await Future.wait<Object?>([
          repository.unreadCount(),
          repository.groupSummaries(),
        ]);
        page = results[1] as NotificationGroupPage;
        final unread = results[0] as int;
        if (!mounted || request != _request) return;
        setState(() => _unread = unread);
      }
      if (!mounted || request != _request) return;
      setState(() {
        if (refresh) {
          _groups.clear();
          _seen.clear();
          _cursors.clear();
          _cursor = null;
        }
        for (final group in page.groups) {
          if (_seen.add(group.groupKey)) _groups.add(group);
        }
        final next = page.nextCursor;
        _hasMore = next != null &&
            next.isNotEmpty &&
            next != cursor &&
            !_cursors.contains(next) &&
            page.groups.isNotEmpty;
        _cursor = _hasMore ? next : null;
        _retryRefresh = false;
      });
    } catch (error) {
      if (mounted && request == _request) {
        setState(() {
          _error = error;
          _retryRefresh = refresh;
          if (notificationAccessFailure(error) != null) {
            _groups.clear();
            _seen.clear();
            _cursors.clear();
            _cursor = null;
            _hasMore = true;
            _unread = null;
          }
        });
      }
    } finally {
      if (mounted && request == _request) setState(() => _loading = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final access = notificationAccessFailure(_error);
    return RefreshIndicator(
      onRefresh: () => _load(refresh: true),
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.all(16),
        children: [
          Row(children: [
            Expanded(child: Text('Notifications', style: Theme.of(context).textTheme.headlineMedium)),
            if (_unread != null)
              Chip(label: Text('${_unread} unread')),
          ]),
          const SizedBox(height: 12),
          if (_loading && _groups.isEmpty) const Center(child: CircularProgressIndicator()),
          if (_error != null)
            _NotificationsError(
              access: access,
              onRetry: () => _load(refresh: _retryRefresh),
              onSignIn: widget.onSignIn,
            ),
          if (!_loading && _error == null && _groups.isEmpty) const Text('Your inbox is clear.'),
          for (final group in _groups)
            Card(
              child: ListTile(
                title: Text(group.latestItem.displayTitle),
                subtitle: Text('${group.itemCount} · ${group.unreadCount} unread'),
                trailing: const Icon(Icons.chevron_right),
                onTap: () => widget.onOpenGroup(group.groupKey),
              ),
            ),
          if (_loading && _groups.isNotEmpty) const Center(child: CircularProgressIndicator()),
          if (!_loading && _error == null && _hasMore)
            TextButton(onPressed: _load, child: const Text('Load more')),
        ],
      ),
    );
  }
}

/// One notification group: paged items, state filter, bounded group actions
/// and owner-authorized opens. Routes from `authorizeOpen` are handed to the
/// host unchanged; the host decides which of them mobile can open.
class NotificationGroupScreen extends ConsumerStatefulWidget {
  const NotificationGroupScreen({
    super.key,
    required this.groupKey,
    required this.onBack,
    required this.onOpenRoute,
    this.onSignIn,
  });
  final String groupKey;
  final VoidCallback onBack;
  final ValueChanged<String> onOpenRoute;
  final VoidCallback? onSignIn;

  @override
  ConsumerState<NotificationGroupScreen> createState() => _NotificationGroupScreenState();
}

class _NotificationGroupScreenState extends ConsumerState<NotificationGroupScreen> {
  final _items = <NotificationItem>[];
  final _seen = <String>{};
  final _cursors = <String>{};
  String? _cursor;
  NotificationItemState? _stateFilter;
  bool _loading = true;
  bool _hasMore = true;
  bool _retryRefresh = false;
  bool _actionBusy = false;
  String? _openBusyId;
  int _request = 0;
  int _actionSequence = 0;
  Object? _error;
  String? _feedback;
  String? _interactionError;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(NotificationGroupScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.groupKey != widget.groupKey) {
      _request++;
      _actionBusy = false;
      _openBusyId = null;
      _items.clear();
      _seen.clear();
      _cursors.clear();
      _cursor = null;
      _stateFilter = null;
      _hasMore = true;
      _error = null;
      _feedback = null;
      _interactionError = null;
      _load();
    }
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  Future<void> _load({bool refresh = false}) async {
    final request = ++_request;
    final cursor = refresh ? null : _cursor;
    if (cursor != null) _cursors.add(cursor);
    setState(() {
      _loading = true;
      _error = null;
      _retryRefresh = refresh;
    });
    try {
      final page = await ref.read(notificationRepositoryProvider).groupItems(
        widget.groupKey,
        state: _stateFilter,
        cursor: cursor,
      );
      if (!mounted || request != _request) return;
      setState(() {
        if (refresh) {
          _items.clear();
          _seen.clear();
          _cursors.clear();
          _cursor = null;
        }
        for (final item in page.items) {
          if (_seen.add(item.id)) _items.add(item);
        }
        final next = page.nextCursor;
        _hasMore = next != null &&
            next.isNotEmpty &&
            next != cursor &&
            !_cursors.contains(next) &&
            page.items.isNotEmpty;
        _cursor = _hasMore ? next : null;
        _retryRefresh = false;
      });
    } catch (error) {
      if (mounted && request == _request) {
        setState(() {
          _error = error;
          _retryRefresh = refresh;
          if (notificationAccessFailure(error) != null) {
            _items.clear();
            _seen.clear();
            _cursors.clear();
            _cursor = null;
            _hasMore = true;
          }
        });
      }
    } finally {
      if (mounted && request == _request) setState(() => _loading = false);
    }
  }

  void _selectState(NotificationItemState? state) {
    if (state == _stateFilter || _actionBusy) return;
    setState(() {
      _stateFilter = state;
      _items.clear();
      _seen.clear();
      _cursors.clear();
      _cursor = null;
      _hasMore = true;
      _error = null;
      _feedback = null;
      _interactionError = null;
    });
    _load(refresh: true);
  }

  String _idempotencyKey() {
    _actionSequence += 1;
    final stamp = DateTime.now().microsecondsSinceEpoch.toRadixString(36);
    return 'notifications-mobile-ui-$stamp-$_actionSequence';
  }

  Future<void> _applyAction(NotificationGroupStateAction action) async {
    if (_actionBusy) return;
    final groupKey = widget.groupKey;
    setState(() {
      _actionBusy = true;
      _feedback = null;
      _interactionError = null;
    });
    try {
      final page = await ref.read(notificationRepositoryProvider).applyGroupState(
        groupKey,
        action,
        idempotencyKey: _idempotencyKey(),
      );
      // A group change already reset busy state and reloads the new group;
      // the completed command must not paint feedback onto it.
      if (!mounted || groupKey != widget.groupKey) return;
      final continuation = page.hasMore
          ? ' More matching items remain; repeat the action after refresh.'
          : '';
      setState(() {
        _feedback = 'Updated ${page.changed} of ${page.scanned} notifications.$continuation';
        _actionBusy = false;
      });
      await _load(refresh: true);
    } catch (error) {
      if (mounted) {
        setState(() {
          _actionBusy = false;
          _interactionError = _interactionMessage(error);
        });
      }
    }
  }

  Future<void> _open(NotificationItem item) async {
    if (_actionBusy || _openBusyId != null) return;
    final groupKey = widget.groupKey;
    setState(() {
      _openBusyId = item.id;
      _feedback = null;
      _interactionError = null;
    });
    try {
      final authorization =
          await ref.read(notificationRepositoryProvider).authorizeOpen(item.id);
      if (!mounted || groupKey != widget.groupKey) return;
      final route = authorization.route;
      if (authorization.decision == NotificationOpenDecision.allowed && route != null) {
        setState(() => _openBusyId = null);
        widget.onOpenRoute(route);
        return;
      }
      setState(() {
        _openBusyId = null;
        _interactionError =
            'This notification target is no longer available.';
      });
    } catch (error) {
      if (mounted) {
        setState(() {
          _openBusyId = null;
          _interactionError = _openMessage(error);
        });
      }
    }
  }

  String _interactionMessage(Object error) {
    final access = notificationAccessFailure(error);
    if (access == NotificationAccess.unauthenticated) return 'Sign in to continue.';
    if (access == NotificationAccess.permissionDenied) {
      return 'This action is not allowed for this account.';
    }
    return 'Could not update notifications.';
  }

  String _openMessage(Object error) {
    final access = notificationAccessFailure(error);
    if (access == NotificationAccess.unauthenticated) return 'Sign in to open this notification.';
    if (access == NotificationAccess.permissionDenied) {
      return 'This notification is not available for this account.';
    }
    return 'Could not open this notification.';
  }

  @override
  Widget build(BuildContext context) {
    final access = notificationAccessFailure(_error);
    return RefreshIndicator(
      onRefresh: () => _load(refresh: true),
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.all(16),
        children: [
        TextButton(onPressed: widget.onBack, child: const Text('Back')),
        Text('Notifications', style: Theme.of(context).textTheme.headlineMedium),
        const SizedBox(height: 12),
        Wrap(spacing: 8, children: [
          for (final state in <NotificationItemState?>[
            null,
            NotificationItemState.unread,
            NotificationItemState.seen,
            NotificationItemState.read,
            NotificationItemState.archived,
          ])
            ChoiceChip(
              label: Text(state?.label ?? 'All'),
              selected: _stateFilter == state,
              onSelected: _actionBusy ? null : (_) => _selectState(state),
            ),
        ]),
        const SizedBox(height: 12),
        Wrap(spacing: 8, children: [
          OutlinedButton(
            onPressed: _actionBusy
                ? null
                : () => _applyAction(NotificationGroupStateAction.markRead),
            child: const Text('Mark read'),
          ),
          OutlinedButton(
            onPressed: _actionBusy
                ? null
                : () => _applyAction(NotificationGroupStateAction.markUnread),
            child: const Text('Mark unread'),
          ),
          OutlinedButton(
            onPressed: _actionBusy
                ? null
                : () => _applyAction(NotificationGroupStateAction.archive),
            child: const Text('Archive'),
          ),
        ]),
        if (_actionBusy) const Padding(padding: EdgeInsets.only(top: 8), child: LinearProgressIndicator()),
        if (_feedback != null)
          Padding(
            padding: const EdgeInsets.only(top: 8),
            child: Text(_feedback!),
          ),
        if (_interactionError != null)
          Padding(
            padding: const EdgeInsets.only(top: 8),
            child: Text(_interactionError!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
          ),
        const SizedBox(height: 12),
        if (_loading && _items.isEmpty) const Center(child: CircularProgressIndicator()),
        if (_error != null)
          _NotificationsError(
            access: access,
            onRetry: () => _load(refresh: _retryRefresh),
            onSignIn: widget.onSignIn,
          ),
        if (!_loading && _error == null && _items.isEmpty)
          const Text('No notifications in this group.'),
        for (final item in _items)
          Card(
            child: ListTile(
              title: Text(item.displayTitle),
              subtitle: Text('${item.state.label} · ${item.displayBody}'),
              trailing: _openBusyId == item.id
                  ? const SizedBox(width: 20, height: 20, child: CircularProgressIndicator(strokeWidth: 2))
                  : const Icon(Icons.chevron_right),
              onTap: _openBusyId == null && !_actionBusy ? () => _open(item) : null,
            ),
          ),
        if (_loading && _items.isNotEmpty) const Center(child: CircularProgressIndicator()),
        if (!_loading && _error == null && _hasMore)
          TextButton(onPressed: _load, child: const Text('Load more')),
        ],
      ),
    );
  }
}

class _NotificationsError extends StatelessWidget {
  const _NotificationsError({required this.access, required this.onRetry, this.onSignIn});
  final NotificationAccess? access;
  final VoidCallback onRetry;
  final VoidCallback? onSignIn;

  @override
  Widget build(BuildContext context) {
    final guest = access == NotificationAccess.unauthenticated && onSignIn != null;
    final forbidden = access == NotificationAccess.permissionDenied;
    final message = guest
        ? 'Sign in to see your notifications.'
        : forbidden
        ? 'Notifications are unavailable for this account.'
        : 'Notifications are unavailable';
    return Center(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(message),
          if (guest)
            TextButton(onPressed: onSignIn, child: const Text('Sign in')),
          if (!guest && !forbidden)
            TextButton(onPressed: onRetry, child: const Text('Retry')),
        ],
      ),
    );
  }
}
