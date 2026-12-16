// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_profiles_mobile/rustok_profiles_mobile.dart';

class _FakeProfilesRepository implements ProfilesRepository {
  _FakeProfilesRepository({
    this.profile,
    this.profileError,
    this.viewerId,
    this.viewerError,
  });

  ProfileDetail? profile;
  Object? profileError;
  String? viewerId;
  Object? viewerError;
  final List<Object?> followStateOutcomes = <Object?>[];
  final List<Object?> setFollowOutcomes = <Object?>[];
  int profileCalls = 0;
  int viewerCalls = 0;
  int followStateCalls = 0;
  final List<Map<String, Object?>> setFollowCalls = <Map<String, Object?>>[];

  @override
  Future<ProfileDetail?> profileByHandle(String handle) async {
    profileCalls += 1;
    final error = profileError;
    if (error != null) throw error;
    return profile;
  }

  @override
  Future<String?> viewerUserId() async {
    viewerCalls += 1;
    final error = viewerError;
    if (error != null) throw error;
    return viewerId;
  }

  @override
  Future<FollowState> followState(String userId) async {
    followStateCalls += 1;
    if (followStateOutcomes.isEmpty) {
      throw StateError('No scripted follow state outcome');
    }
    final outcome = followStateOutcomes.removeAt(0);
    if (outcome is FollowState) return outcome;
    throw outcome!;
  }

  @override
  Future<FollowState> setFollow(
    String userId, {
    required bool following,
    String? expectedRevision,
    required String idempotencyKey,
  }) async {
    setFollowCalls.add(<String, Object?>{
      'userId': userId,
      'following': following,
      'expectedRevision': expectedRevision,
      'idempotencyKey': idempotencyKey,
    });
    if (setFollowOutcomes.isEmpty) {
      throw StateError('No scripted follow outcome');
    }
    final outcome = setFollowOutcomes.removeAt(0);
    if (outcome is Object && outcome is! FollowState) {
      throw outcome;
    }
    return outcome! as FollowState;
  }
}

ProfileDetail _profile({String userId = 'user-1', String handle = 'alice'}) => ProfileDetail(
      userId: userId,
      handle: handle,
      displayName: 'Alice A',
      bio: 'Hello',
      tags: const <String>['rust'],
      avatarImage: null,
      bannerImage: null,
      preferredLocale: null,
      visibility: ProfileVisibility.publicProfile,
    );

Widget _app({
  required ProfilesRepository repository,
  required ProfileScreen screen,
}) {
  return ProviderScope(
    overrides: <Override>[
      profilesRepositoryProvider.overrideWithValue(repository),
    ],
    child: MaterialApp(home: screen),
  );
}

void main() {
  testWidgets('handle search validates input and emits a clean handle', (tester) async {
    final opened = <String>[];
    await tester.pumpWidget(
      ProviderScope(
        child: MaterialApp(
          home: ProfilesScreen(
            onOpenProfile: opened.add,
            onBack: () {},
          ),
        ),
      ),
    );
    expect(find.text('Open a profile by handle and follow people whose updates you want to see.'),
        findsOneWidget);
    expect(
      tester.widget<FilledButton>(find.byKey(const ValueKey('profiles-open-button'))).onPressed,
      isNull,
    );
    await tester.enterText(find.byKey(const ValueKey('profiles-handle-input')), '  @alice  ');
    await tester.pump();
    expect(
      tester.widget<FilledButton>(find.byKey(const ValueKey('profiles-open-button'))).onPressed,
      isNotNull,
    );
    await tester.tap(find.byKey(const ValueKey('profiles-open-button')));
    await tester.pump();
    expect(opened, <String>['alice']);
  });

  testWidgets('signed-in viewer gets follow controls with optimistic revision', (tester) async {
    final repository = _FakeProfilesRepository(
      profile: _profile(),
      viewerId: 'viewer-9',
    );
    repository.followStateOutcomes.add(
      const FollowState(userId: 'user-1', following: false, revision: '7'),
    );
    repository.setFollowOutcomes.add(
      const FollowState(userId: 'user-1', following: true, revision: '8'),
    );
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(handle: 'alice', onBack: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Alice A'), findsOneWidget);
    expect(find.text('@alice'), findsOneWidget);
    expect(find.text('Hello'), findsOneWidget);
    expect(find.text('VISIBILITY'), findsOneWidget);
    expect(find.text('rust'), findsOneWidget);
    expect(find.text('Follow'), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('profile-follow-button')));
    await tester.pumpAndSettle();

    expect(repository.setFollowCalls.single['userId'], 'user-1');
    expect(repository.setFollowCalls.single['following'], isTrue);
    expect(repository.setFollowCalls.single['expectedRevision'], '7');
    expect(
      repository.setFollowCalls.single['idempotencyKey'],
      startsWith('follow-user-1-'),
    );
    expect(find.text('Unfollow'), findsOneWidget);
    expect(find.text('The follow state changed elsewhere. We refreshed it; try again.'),
        findsNothing);
  });

  testWidgets('guest sees a sign-in affordance without follow controls', (tester) async {
    final repository = _FakeProfilesRepository(profile: _profile(), viewerId: null);
    var signedIn = false;
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(
          handle: 'alice',
          onBack: () {},
          onSignIn: () => signedIn = true,
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Sign in to follow this profile.'), findsOneWidget);
    expect(find.byKey(const ValueKey('profile-follow-button')), findsNothing);
    expect(repository.followStateCalls, 0);

    await tester.tap(find.byKey(const ValueKey('profile-sign-in')));
    await tester.pump();
    expect(signedIn, isTrue);
  });

  testWidgets('own profile shows the self status instead of follow controls', (tester) async {
    final repository = _FakeProfilesRepository(profile: _profile(), viewerId: 'user-1');
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(handle: 'alice', onBack: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('This is your profile.'), findsOneWidget);
    expect(find.byKey(const ValueKey('profile-follow-button')), findsNothing);
    expect(repository.followStateCalls, 0);
  });

  testWidgets('follow-state failure keeps the profile and marks controls unavailable',
      (tester) async {
    final repository = _FakeProfilesRepository(
      profile: _profile(),
      viewerId: 'viewer-9',
    );
    repository.followStateOutcomes.add(Exception('follow state failed'));
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(handle: 'alice', onBack: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Alice A'), findsOneWidget);
    expect(find.text('Follow controls are temporarily unavailable.'), findsOneWidget);
    expect(find.byKey(const ValueKey('profile-follow-button')), findsNothing);
  });

  testWidgets('viewer failure keeps the profile and marks controls unavailable',
      (tester) async {
    final repository = _FakeProfilesRepository(
      profile: _profile(),
      viewerError: Exception('viewer failed'),
    );
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(handle: 'alice', onBack: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Alice A'), findsOneWidget);
    expect(find.text('Follow controls are temporarily unavailable.'), findsOneWidget);
    expect(repository.followStateCalls, 0);
  });

  testWidgets('follow failure recovers the state and asks the user to retry', (tester) async {
    final repository = _FakeProfilesRepository(
      profile: _profile(),
      viewerId: 'viewer-9',
    );
    repository.followStateOutcomes.add(
      const FollowState(userId: 'user-1', following: false, revision: '7'),
    );
    repository.followStateOutcomes.add(
      const FollowState(userId: 'user-1', following: true, revision: '11'),
    );
    repository.setFollowOutcomes.add(Exception('revision mismatch'));
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(handle: 'alice', onBack: () {}),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const ValueKey('profile-follow-button')));
    await tester.pumpAndSettle();

    expect(repository.followStateCalls, 2);
    expect(
      find.text('The follow state changed elsewhere. We refreshed it; try again.'),
      findsOneWidget,
    );
    // The recovered state drives the button: the server says following now.
    expect(find.text('Unfollow'), findsOneWidget);
  });

  testWidgets('follow failure without recovery reports unavailable controls', (tester) async {
    final repository = _FakeProfilesRepository(
      profile: _profile(),
      viewerId: 'viewer-9',
    );
    repository.followStateOutcomes.add(
      const FollowState(userId: 'user-1', following: false, revision: '7'),
    );
    repository.followStateOutcomes.add(Exception('recovery failed'));
    repository.setFollowOutcomes.add(Exception('network'));
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(handle: 'alice', onBack: () {}),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const ValueKey('profile-follow-button')));
    await tester.pumpAndSettle();

    expect(find.text('Follow controls are temporarily unavailable.'), findsOneWidget);
    expect(find.text('Follow'), findsOneWidget);
  });

  testWidgets('missing profile reports unavailable with a back affordance', (tester) async {
    var wentBack = false;
    final repository = _FakeProfilesRepository(profile: null);
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(
          handle: 'ghost',
          onBack: () => wentBack = true,
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('This profile is unavailable.'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('profile-missing-back')));
    await tester.pump();
    expect(wentBack, isTrue);
  });

  testWidgets('load failure offers retry and recovers', (tester) async {
    final repository = _FakeProfilesRepository(profileError: Exception('offline'));
    repository.profile = _profile();
    await tester.pumpWidget(
      _app(
        repository: repository,
        screen: ProfileScreen(handle: 'alice', onBack: () {}),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Failed to load profile'), findsOneWidget);

    repository.profileError = null;
    await tester.tap(find.byKey(const ValueKey('profile-retry')));
    await tester.pumpAndSettle();

    expect(find.text('Alice A'), findsOneWidget);
    expect(repository.profileCalls, 2);
  });
}
