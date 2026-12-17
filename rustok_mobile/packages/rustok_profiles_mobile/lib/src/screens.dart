// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

/// Handle search for the profiles directory.
///
/// The host owns navigation; this screen only validates the handle and emits
/// it through [onOpenProfile].
class ProfilesScreen extends StatefulWidget {
  const ProfilesScreen({super.key, required this.onOpenProfile, this.onBack});

  final ValueChanged<String> onOpenProfile;
  final VoidCallback? onBack;

  @override
  State<ProfilesScreen> createState() => _ProfilesScreenState();
}

class _ProfilesScreenState extends State<ProfilesScreen> {
  final TextEditingController _controller = TextEditingController();
  String _query = '';

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  static String _sanitize(String value) {
    var handle = value.trim();
    while (handle.startsWith('@')) {
      handle = handle.substring(1).trim();
    }
    return handle;
  }

  void _submit() {
    final handle = _sanitize(_controller.text);
    if (handle.isEmpty) return;
    widget.onOpenProfile(handle);
  }

  @override
  Widget build(BuildContext context) {
    final handle = _sanitize(_query);
    return Scaffold(
      appBar: AppBar(
        title: const Text('Profiles'),
        leading: widget.onBack == null
            ? null
            : IconButton(
                icon: const Icon(Icons.arrow_back),
                tooltip: 'Back',
                onPressed: widget.onBack,
              ),
      ),
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: <Widget>[
              Text(
                'Open a profile by handle and follow people whose updates you want to see.',
                style: Theme.of(context).textTheme.bodyMedium,
              ),
              const SizedBox(height: 16),
              TextField(
                key: const ValueKey('profiles-handle-input'),
                controller: _controller,
                autofocus: false,
                autocorrect: false,
                enableSuggestions: false,
                keyboardType: TextInputType.text,
                textInputAction: TextInputAction.go,
                decoration: const InputDecoration(
                  labelText: 'Profile handle',
                  hintText: 'alice',
                  prefixIcon: Icon(Icons.person_outline),
                ),
                onChanged: (value) => setState(() => _query = value),
                onSubmitted: (_) => _submit(),
              ),
              const SizedBox(height: 16),
              FilledButton(
                key: const ValueKey('profiles-open-button'),
                onPressed: handle.isEmpty ? null : _submit,
                child: const Text('Open profile'),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Follow-relation lifecycle for one loaded profile.
enum _FollowMode { self, guest, controls, unavailable }

/// Public profile detail: identity, visibility, interests and follow controls.
///
/// The profile load is primary: `null` means the profile is not visible on
/// this tenant (absent, hidden or privacy-restricted — the server does not
/// say which). Follow state loads separately and never hides the profile.
class ProfileScreen extends ConsumerStatefulWidget {
  const ProfileScreen({
    super.key,
    required this.handle,
    required this.onBack,
    this.onSignIn,
  });

  final String handle;
  final VoidCallback onBack;
  final VoidCallback? onSignIn;

  @override
  ConsumerState<ProfileScreen> createState() => _ProfileScreenState();
}

class _ProfileScreenState extends ConsumerState<ProfileScreen> {
  ProfileDetail? _profile;
  String? _viewerId;
  FollowState? _followState;
  Object? _loadError;
  bool _missing = false;
  bool _loading = false;
  bool _viewerFailed = false;
  bool _followStateFailed = false;
  bool _followBusy = false;
  String? _followFeedback;
  // Stale-response guard: a superseded load or follow write must not paint
  // over a newer handle's state.
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(covariant ProfileScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.handle != widget.handle) {
      // A new handle owns every field of the previous load.
      _profile = null;
      _viewerId = null;
      _followState = null;
      _loadError = null;
      _missing = false;
      _viewerFailed = false;
      _followStateFailed = false;
      _followFeedback = null;
      // The previous handle's in-flight write is guarded by `_request`; its
      // busy flag must not stick to the new handle's controls.
      _followBusy = false;
      _load();
    }
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  Future<void> _load() async {
    final request = ++_request;
    setState(() {
      _loading = true;
      _loadError = null;
      _missing = false;
      _followFeedback = null;
    });
    final ProfilesRepository repository;
    try {
      repository = ref.read(profilesRepositoryProvider);
    } catch (error) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _loadError = error;
      });
      return;
    }
    try {
      final profile = await repository.profileByHandle(widget.handle);
      if (!mounted || request != _request) return;
      if (profile == null) {
        setState(() {
          _loading = false;
          _missing = true;
        });
        return;
      }
      // The viewer and follow state are secondary: a failure keeps the
      // profile visible and only marks the follow controls unavailable.
      String? viewerId;
      var viewerFailed = false;
      try {
        viewerId = await repository.viewerUserId();
      } catch (_) {
        viewerFailed = true;
      }
      if (!mounted || request != _request) return;
      FollowState? followState;
      var followStateFailed = false;
      final isSelf = !viewerFailed && viewerId != null && viewerId == profile.userId;
      if (!viewerFailed && viewerId != null && !isSelf) {
        try {
          followState = await repository.followState(profile.userId);
        } catch (_) {
          followStateFailed = true;
        }
      }
      if (!mounted || request != _request) return;
      setState(() {
        _profile = profile;
        _viewerId = viewerId;
        _viewerFailed = viewerFailed;
        _followState = followState;
        _followStateFailed = followStateFailed;
        _loading = false;
      });
    } catch (error) {
      if (!mounted || request != _request) return;
      setState(() {
        _loading = false;
        _loadError = error;
      });
    }
  }

  _FollowMode get _followMode {
    final profile = _profile;
    if (profile == null) return _FollowMode.unavailable;
    if (_viewerFailed) return _FollowMode.unavailable;
    if (_viewerId == null) return _FollowMode.guest;
    if (_viewerId == profile.userId) return _FollowMode.self;
    if (_followStateFailed || _followState == null) return _FollowMode.unavailable;
    return _FollowMode.controls;
  }

  Future<void> _toggleFollow() async {
    final repository = ref.read(profilesRepositoryProvider);
    final profile = _profile;
    final state = _followState;
    if (_followBusy || profile == null || state == null) return;
    // The write belongs to the handle it started on.
    final request = _request;
    final targetFollowing = !state.following;
    setState(() {
      _followBusy = true;
      _followFeedback = null;
    });
    try {
      final next = await repository.setFollow(
        profile.userId,
        following: targetFollowing,
        expectedRevision: state.revision,
        idempotencyKey:
            'follow-${profile.userId}-${DateTime.now().microsecondsSinceEpoch}',
      );
      if (!mounted || request != _request) return;
      setState(() {
        _followState = next;
        _followBusy = false;
      });
    } catch (_) {
      // Any failure attempts the same recovery as the storefront web panel:
      // refresh the relation and tell the user to try again.
      try {
        final recovered = await repository.followState(profile.userId);
        if (!mounted || request != _request) return;
        setState(() {
          _followState = recovered;
          _followFeedback =
              'The follow state changed elsewhere. We refreshed it; try again.';
          _followBusy = false;
        });
      } catch (_) {
        if (!mounted || request != _request) return;
        setState(() {
          _followFeedback = 'Follow controls are temporarily unavailable.';
          _followBusy = false;
        });
      }
    }
  }

  Widget _followSection() {
    final mode = _followMode;
    final state = _followState;
    switch (mode) {
      case _FollowMode.self:
        return _statusCard('This is your profile.');
      case _FollowMode.guest:
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            _statusCard('Sign in to follow this profile.'),
            if (widget.onSignIn != null) ...<Widget>[
              const SizedBox(height: 8),
              OutlinedButton(
                key: const ValueKey('profile-sign-in'),
                onPressed: widget.onSignIn,
                child: const Text('Sign in'),
              ),
            ],
          ],
        );
      case _FollowMode.unavailable:
        return _statusCard('Follow controls are temporarily unavailable.');
      case _FollowMode.controls:
        final following = state?.following ?? false;
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            FilledButton(
              key: const ValueKey('profile-follow-button'),
              onPressed: _followBusy ? null : _toggleFollow,
              child: Text(
                _followBusy
                    ? 'Updating...'
                    : following
                        ? 'Unfollow'
                        : 'Follow',
              ),
            ),
            if (_followFeedback != null) ...<Widget>[
              const SizedBox(height: 8),
              Semantics(
                liveRegion: true,
                child: Text(
                  _followFeedback!,
                  key: const ValueKey('profile-follow-feedback'),
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ),
            ],
          ],
        );
    }
  }

  Widget _statusCard(String text) {
    return Container(
      key: ValueKey('profile-status-$text'),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: Theme.of(context).colorScheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Text(text, style: Theme.of(context).textTheme.bodyMedium),
    );
  }

  Widget _profilePanel(ProfileDetail profile) {
    final theme = Theme.of(context);
    return SingleChildScrollView(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                _ProfileAvatar(profile: profile),
                const SizedBox(width: 16),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      Text(profile.displayName, style: theme.textTheme.titleLarge),
                      Text('@${profile.handle}', style: theme.textTheme.bodyMedium),
                    ],
                  ),
                ),
              ],
            ),
            const SizedBox(height: 16),
            Text(
              profile.bio ?? 'No biography has been added yet.',
              style: theme.textTheme.bodyMedium,
            ),
            const SizedBox(height: 24),
            _followSection(),
            const SizedBox(height: 24),
            _infoCard('Visibility', _visibilityLabel(profile.visibility)),
            const SizedBox(height: 12),
            _infoCard('Interests', _tagsLabel(profile.tags)),
          ],
        ),
      ),
    );
  }

  Widget _infoCard(String title, String value) {
    final theme = Theme.of(context);
    return Container(
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainerHighest.withValues(alpha: 0.5),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text(
            title.toUpperCase(),
            style: theme.textTheme.labelSmall?.copyWith(letterSpacing: 1.4),
          ),
          const SizedBox(height: 8),
          Text(value, style: theme.textTheme.bodyMedium),
        ],
      ),
    );
  }

  static String _visibilityLabel(ProfileVisibility visibility) {
    switch (visibility) {
      case ProfileVisibility.publicProfile:
        return 'Public';
      case ProfileVisibility.authenticated:
        return 'Authenticated';
      case ProfileVisibility.followersOnly:
        return 'Followers only';
      case ProfileVisibility.privateProfile:
        return 'Private';
    }
  }

  static String _tagsLabel(List<String> tags) {
    if (tags.isEmpty) return 'No tags specified';
    return tags.join(', ');
  }

  @override
  Widget build(BuildContext context) {
    if (_loading && _profile == null && !_missing && _loadError == null) {
      return Scaffold(
        appBar: AppBar(
          title: const Text('Profile'),
          leading: IconButton(
            icon: const Icon(Icons.arrow_back),
            tooltip: 'Back',
            onPressed: widget.onBack,
          ),
        ),
        body: const Center(child: CircularProgressIndicator()),
      );
    }
    if (_missing) {
      return Scaffold(
        appBar: AppBar(
          title: const Text('Profile'),
          leading: IconButton(
            icon: const Icon(Icons.arrow_back),
            tooltip: 'Back',
            onPressed: widget.onBack,
          ),
        ),
        body: SafeArea(
          child: Padding(
            padding: const EdgeInsets.all(24),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: <Widget>[
                Text('This profile is unavailable.', style: Theme.of(context).textTheme.bodyLarge),
                const SizedBox(height: 16),
                OutlinedButton(
                  key: const ValueKey('profile-missing-back'),
                  onPressed: widget.onBack,
                  child: const Text('Back'),
                ),
              ],
            ),
          ),
        ),
      );
    }
    if (_loadError != null) {
      return Scaffold(
        appBar: AppBar(
          title: const Text('Profile'),
          leading: IconButton(
            icon: const Icon(Icons.arrow_back),
            tooltip: 'Back',
            onPressed: widget.onBack,
          ),
        ),
        body: SafeArea(
          child: Padding(
            padding: const EdgeInsets.all(24),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: <Widget>[
                Text('Failed to load profile', style: Theme.of(context).textTheme.bodyLarge),
                const SizedBox(height: 16),
                Row(
                  children: <Widget>[
                    FilledButton(
                      key: const ValueKey('profile-retry'),
                      onPressed: _load,
                      child: const Text('Retry'),
                    ),
                    const SizedBox(width: 12),
                    OutlinedButton(
                      onPressed: widget.onBack,
                      child: const Text('Back'),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      );
    }
    final profile = _profile;
    if (profile == null) {
      // Loading with no profile yet: the guard above covers the first frame.
      return Scaffold(
        appBar: AppBar(
          title: const Text('Profile'),
          leading: IconButton(
            icon: const Icon(Icons.arrow_back),
            tooltip: 'Back',
            onPressed: widget.onBack,
          ),
        ),
        body: const Center(child: CircularProgressIndicator()),
      );
    }
    return Scaffold(
      appBar: AppBar(
        title: const Text('Profile'),
        leading: IconButton(
          icon: const Icon(Icons.arrow_back),
          tooltip: 'Back',
          onPressed: widget.onBack,
        ),
      ),
      body: SafeArea(child: _profilePanel(profile)),
    );
  }
}

class _ProfileAvatar extends StatelessWidget {
  const _ProfileAvatar({required this.profile});

  final ProfileDetail profile;

  static String initials(ProfileDetail profile) {
    final words = profile.displayName.trim().split(RegExp(r'\s+')).where((part) => part.isNotEmpty);
    final letters = words
        .take(2)
        .map((word) => word.substring(0, 1).toUpperCase())
        .join();
    if (letters.isNotEmpty) return letters;
    final handle = profile.handle.trim();
    return handle.isEmpty ? '?' : handle.substring(0, 1).toUpperCase();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final url = profile.avatarImage?.url;
    final fallback = Container(
      width: 72,
      height: 72,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: theme.colorScheme.primaryContainer,
        shape: BoxShape.circle,
      ),
      child: Text(
        initials(profile),
        style: theme.textTheme.titleLarge?.copyWith(color: theme.colorScheme.onPrimaryContainer),
      ),
    );
    if (url == null) return fallback;
    return ClipOval(
      child: Image.network(
        url,
        width: 72,
        height: 72,
        fit: BoxFit.cover,
        errorBuilder: (context, error, stackTrace) => fallback,
        loadingBuilder: (context, child, progress) {
          if (progress == null) return child;
          return fallback;
        },
      ),
    );
  }
}
