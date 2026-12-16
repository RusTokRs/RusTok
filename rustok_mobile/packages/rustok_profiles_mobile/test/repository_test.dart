// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_profiles_mobile/rustok_profiles_mobile.dart';

void main() {
  GraphQlProfilesRepository repository(List<Request> requests, Response response) =>
      GraphQlProfilesRepository(
        client: GraphQLClient(
          cache: GraphQLCache(),
          link: Link.function((request, [forward]) {
            requests.add(request);
            return Stream.value(response);
          }),
        ),
        locale: 'en',
      );
  Response error(List<GraphQLError> errors) => Response(errors: errors, response: const {});
  GraphQLError code(String code) => GraphQLError(message: 'failure', extensions: {'code': code});
  Response data(Map<String, dynamic> value) => Response(data: value, response: const {});

  const profileNode = <String, dynamic>{
    'userId': 'user-1',
    'handle': 'alice',
    'displayName': 'Alice A',
    'bio': 'Hello',
    'tags': <String>['rust', 'graphql'],
    'avatarMediaId': 'media-1',
    'bannerMediaId': null,
    'avatarImage': <String, dynamic>{
      'url': 'https://cdn.example/avatar.png',
      'alt': 'Alice',
      'width': 256,
      'height': 256,
      'mimeType': 'image/png',
    },
    'bannerImage': null,
    'preferredLocale': 'en',
    'visibility': 'PUBLIC',
  };

  test('profile query carries only the profileByHandle root', () {
    expect(mobileProfilesProfileQuery, contains('profileByHandle'));
    expect(mobileProfilesProfileQuery, isNot(contains('signIn')));
    expect(mobileProfilesProfileQuery, isNot(contains('followUser')));
    expect(mobileProfilesProfileQuery, matches(RegExp(r'profileByHandle\s*(?:\(|\{)')));
  });

  test('viewer and follow documents carry their exact roots', () {
    expect(mobileProfilesViewerQuery, contains('me { id }'));
    expect(mobileProfilesViewerQuery, isNot(contains('signIn')));
    expect(mobileProfilesFollowStateQuery, matches(RegExp(r'followState\s*(?:\(|\{)')));
    expect(mobileProfilesFollowMutation, matches(RegExp(r'followUser\s*\(')));
    expect(mobileProfilesUnfollowMutation, matches(RegExp(r'unfollowUser\s*\(')));
    expect(mobileProfilesFollowMutation, contains('idempotencyKey'));
    expect(mobileProfilesFollowMutation, contains('expectedRevision'));
    expect(mobileProfilesFollowStateQuery, isNot(contains('profileByHandle')));
  });

  test('missing profile resolves to null without inventing data', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(const {'profileByHandle': null}),
    );
    expect(await client.profileByHandle('ghost'), isNull);
    expect(requests.single.variables, {'handle': 'ghost', 'locale': 'en'});
  });

  test('full profile payload parses with visibility and images', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(const {'profileByHandle': profileNode}),
    );
    final profile = await client.profileByHandle('alice');
    expect(profile, isNotNull);
    expect(profile!.userId, 'user-1');
    expect(profile.handle, 'alice');
    expect(profile.displayName, 'Alice A');
    expect(profile.bio, 'Hello');
    expect(profile.tags, <String>['rust', 'graphql']);
    expect(profile.avatarImage?.url, 'https://cdn.example/avatar.png');
    expect(profile.avatarImage?.width, 256);
    expect(profile.bannerImage, isNull);
    expect(profile.visibility, ProfileVisibility.publicProfile);
  });

  test('all four visibility wire values map to typed labels', () async {
    for (final (wire, expected) in <(String, ProfileVisibility)>[
      ('PUBLIC', ProfileVisibility.publicProfile),
      ('AUTHENTICATED', ProfileVisibility.authenticated),
      ('FOLLOWERS_ONLY', ProfileVisibility.followersOnly),
      ('PRIVATE', ProfileVisibility.privateProfile),
    ]) {
      final node = Map<String, dynamic>.from(profileNode)..['visibility'] = wire;
      final client = repository(
        <Request>[],
        data({'profileByHandle': node}),
      );
      final profile = await client.profileByHandle('alice');
      expect(profile!.visibility, expected, reason: wire);
    }
  });

  test('unknown visibility fails closed', () async {
    final node = Map<String, dynamic>.from(profileNode)..['visibility'] = 'SOMETIMES_VISIBLE';
    final client = repository(
      <Request>[],
      data({'profileByHandle': node}),
    );
    await expectLater(client.profileByHandle('alice'), throwsFormatException);
  });

  test('whitespace handle is rejected before any request', () async {
    final requests = <Request>[];
    final client = repository(requests, data(const {'profileByHandle': null}));
    await expectLater(client.profileByHandle('   '), throwsFormatException);
    expect(requests, isEmpty);
  });

  test('viewer id resolves for a signed-in user', () async {
    final client = repository(
      <Request>[],
      data(const {'me': {'id': 'user-9'}}),
    );
    expect(await client.viewerUserId(), 'user-9');
  });

  test('an explicit unauthenticated response maps to a guest', () async {
    final client = repository(<Request>[], error([code('UNAUTHENTICATED')]));
    expect(await client.viewerUserId(), isNull);
  });

  test('mixed or non-auth failures surface instead of faking a guest', () async {
    for (final errors in <List<GraphQLError>>[
      [code('PERMISSION_DENIED')],
      [code('UNAUTHENTICATED'), code('INTERNAL_ERROR')],
      [GraphQLError(message: 'Authentication required')],
    ]) {
      final client = repository(<Request>[], error(errors));
      await expectLater(client.viewerUserId(), throwsA(isA<OperationException>()));
    }
  });

  test('network failures surface instead of faking a guest', () async {
    final client = GraphQlProfilesRepository(
      client: GraphQLClient(
        cache: GraphQLCache(),
        link: Link.function((request, [forward]) => Stream<Response>.error(Exception('network'))),
      ),
      locale: 'en',
    );
    await expectLater(client.viewerUserId(), throwsA(isA<OperationException>()));
  });

  test('follow state parses revision and validates the target user', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(const {
        'followState': {'userId': 'user-1', 'following': true, 'revision': '7'},
      }),
    );
    final state = await client.followState('user-1');
    expect(state.userId, 'user-1');
    expect(state.following, isTrue);
    expect(state.revision, '7');
    expect(requests.single.variables, {'userId': 'user-1'});

    await expectLater(client.followState('user-2'), throwsFormatException);
  });

  test('non-positive follow revision fails closed', () async {
    final client = repository(
      <Request>[],
      data(const {
        'followState': {'userId': 'user-1', 'following': false, 'revision': '0'},
      }),
    );
    await expectLater(client.followState('user-1'), throwsFormatException);
  });

  test('follow mutation sends idempotency key and expected revision', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(const {
        'followUser': {'userId': 'user-1', 'following': true, 'revision': '8'},
      }),
    );
    final state = await client.setFollow(
      'user-1',
      following: true,
      expectedRevision: '7',
      idempotencyKey: 'follow-user-1-123',
    );
    expect(state.following, isTrue);
    expect(state.revision, '8');
    expect(requests.single.variables, {
      'idempotencyKey': 'follow-user-1-123',
      'userId': 'user-1',
      'expectedRevision': '7',
    });
  });

  test('unfollow selects the unfollow payload and a null revision', () async {
    final requests = <Request>[];
    final client = repository(
      requests,
      data(const {
        'unfollowUser': {'userId': 'user-1', 'following': false, 'revision': '9'},
      }),
    );
    final state = await client.setFollow(
      'user-1',
      following: false,
      idempotencyKey: 'follow-user-1-456',
    );
    expect(state.following, isFalse);
    expect(requests.single.variables['expectedRevision'], isNull);
  });

  test('idempotency keys are validated before any request', () async {
    final requests = <Request>[];
    final client = repository(requests, data(const {'followUser': <String, dynamic>{}}));
    for (final key in <String>[
      '   ',
      List<String>.filled(129, 'a').join(),
      'bad\u0000key',
    ]) {
      await expectLater(
        () => client.setFollow('user-1', following: true, idempotencyKey: key),
        throwsFormatException,
      );
    }
    expect(requests, isEmpty);
  });

  test('malformed expected revision is rejected before any request', () async {
    final requests = <Request>[];
    final client = repository(requests, data(const {'followUser': <String, dynamic>{}}));
    await expectLater(
      () => client.setFollow(
        'user-1',
        following: true,
        expectedRevision: '0',
        idempotencyKey: 'follow-user-1-789',
      ),
      throwsFormatException,
    );
    expect(requests, isEmpty);
  });

  test('mutation response without a revision fails closed', () async {
    final client = repository(
      <Request>[],
      data(const {
        'followUser': {'userId': 'user-1', 'following': true, 'revision': null},
      }),
    );
    await expectLater(
      () => client.setFollow('user-1', following: true, idempotencyKey: 'follow-user-1-999'),
      throwsFormatException,
    );
  });
}
