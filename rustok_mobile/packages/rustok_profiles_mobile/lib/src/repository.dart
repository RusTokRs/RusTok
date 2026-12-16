// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

/// Profile and follow reads/writes backed by the storefront GraphQL contract.
///
/// - The repository resolves tenant and session context itself; the host only
///   supplies the client and the UI locale.
/// - `viewerUserId` maps an explicitly unauthenticated response to `null` (a
///   guest has no viewer); every other failure is surfaced to the screen.
/// - `profileByHandle` returns `null` for a hidden, absent or non-resolvable
///   profile: the server does not reveal which of those occurred.
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

const mobileProfilesProfileQuery = r'''
query MobileProfilesProfile($handle: String!, $locale: String) {
  profileByHandle(handle: $handle, locale: $locale) {
    userId handle displayName bio tags avatarMediaId bannerMediaId
    avatarImage { url alt width height mimeType }
    bannerImage { url alt width height mimeType }
    preferredLocale visibility
  }
}''';

const mobileProfilesViewerQuery = r'''query MobileProfilesViewer { me { id } }''';

const mobileProfilesFollowStateQuery = r'''
query MobileProfilesFollowState($userId: UUID!) {
  followState(userId: $userId) { userId following revision }
}''';

const mobileProfilesFollowMutation = r'''
mutation MobileProfilesFollow($idempotencyKey: String!, $userId: UUID!, $expectedRevision: String) {
  followUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision) {
    userId following revision
  }
}''';

const mobileProfilesUnfollowMutation = r'''
mutation MobileProfilesUnfollow($idempotencyKey: String!, $userId: UUID!, $expectedRevision: String) {
  unfollowUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision) {
    userId following revision
  }
}''';

final profilesRepositoryProvider = Provider<ProfilesRepository>((ref) => throw StateError(
      'The host must provide the Profiles repository and locale.',
    ));

/// Profile visibility as exposed by the storefront contract.
enum ProfileVisibility { publicProfile, authenticated, followersOnly, privateProfile }

/// A resolved avatar or banner presentation.
class ProfileImage {
  const ProfileImage({
    required this.url,
    this.alt,
    this.width,
    this.height,
    this.mimeType,
  });

  final String url;
  final String? alt;
  final int? width;
  final int? height;
  final String? mimeType;
}

/// A public profile as returned by `profileByHandle`.
class ProfileDetail {
  const ProfileDetail({
    required this.userId,
    required this.handle,
    required this.displayName,
    this.bio,
    required this.tags,
    this.avatarMediaId,
    this.bannerMediaId,
    this.avatarImage,
    this.bannerImage,
    this.preferredLocale,
    required this.visibility,
  });

  final String userId;
  final String handle;
  final String displayName;
  final String? bio;
  final List<String> tags;
  final String? avatarMediaId;
  final String? bannerMediaId;
  final ProfileImage? avatarImage;
  final ProfileImage? bannerImage;
  final String? preferredLocale;
  final ProfileVisibility visibility;
}

/// The viewer's follow relation toward one profile.
///
/// [revision] is an opaque optimistic-concurrency token; `null` means the
/// server has no recorded relation yet.
class FollowState {
  const FollowState({required this.userId, required this.following, this.revision});

  final String userId;
  final bool following;
  final String? revision;
}

abstract interface class ProfilesRepository {
  /// `null` when the handle does not resolve to a visible profile.
  Future<ProfileDetail?> profileByHandle(String handle);

  /// The signed-in user's id, or `null` when there is no signed-in session.
  Future<String?> viewerUserId();

  Future<FollowState> followState(String userId);

  /// Applies [following] with optimistic concurrency: [expectedRevision] is the
  /// last observed revision and [idempotencyKey] must be fresh per press.
  Future<FollowState> setFollow(
    String userId, {
    required bool following,
    String? expectedRevision,
    required String idempotencyKey,
  });
}

bool _explicitlyUnauthenticated(OperationException error) {
  // Only an unauthenticated-only error is a guest: a mixed or malformed
  // response is a failure the screen must surface.
  if (error.linkException != null || error.graphqlErrors.isEmpty) return false;
  return error.graphqlErrors.every((failure) => failure.extensions?['code'] == 'UNAUTHENTICATED');
}

String _readHandle(Object? value) {
  if (value is! String) throw const FormatException('Profile handle is malformed');
  final trimmed = value.trim();
  if (trimmed.isEmpty) throw const FormatException('Profile handle is empty');
  if (trimmed.codeUnits.any((unit) => unit < 0x20 || unit == 0x7f)) {
    throw const FormatException('Profile handle is invalid');
  }
  return trimmed;
}

String _readNonEmpty(Object? value, String name) {
  if (value is! String || value.isEmpty) throw FormatException('$name is missing');
  return value;
}

String? _readOptionalString(Object? value, String name) {
  if (value == null) return null;
  if (value is! String) throw FormatException('$name is malformed');
  return value;
}

ProfileImage? _readImage(Object? value, String name) {
  if (value == null) return null;
  if (value is! Map<String, dynamic>) throw FormatException('$name is malformed');
  return ProfileImage(
    url: _readNonEmpty(value['url'], '$name.url'),
    alt: _readOptionalString(value['alt'], '$name.alt'),
    width: value['width'] is int ? value['width'] as int : null,
    height: value['height'] is int ? value['height'] as int : null,
    mimeType: _readOptionalString(value['mimeType'], '$name.mimeType'),
  );
}

ProfileVisibility _readVisibility(Object? value) {
  switch (value) {
    case 'PUBLIC':
      return ProfileVisibility.publicProfile;
    case 'AUTHENTICATED':
      return ProfileVisibility.authenticated;
    case 'FOLLOWERS_ONLY':
      return ProfileVisibility.followersOnly;
    case 'PRIVATE':
      return ProfileVisibility.privateProfile;
  }
  throw const FormatException('Profile visibility is unrecognized');
}

List<String> _readTags(Object? value) {
  if (value is! List<Object?>) throw const FormatException('Profile tags are malformed');
  final tags = <String>[];
  for (final tag in value) {
    if (tag is! String || tag.isEmpty) throw const FormatException('Profile tags are malformed');
    tags.add(tag);
  }
  return tags;
}

String? _readRevision(Object? value, {required bool allowNull}) {
  if (value == null) {
    if (allowNull) return null;
    throw const FormatException('Follow revision is missing');
  }
  if (value is! String || !RegExp(r'^[1-9][0-9]*$').hasMatch(value) || value.length > 19) {
    throw const FormatException('Follow revision is malformed');
  }
  // Positive i64 only: the write path rejects anything larger.
  if (value.length == 19 && value.compareTo('9223372036854775807') > 0) {
    throw const FormatException('Follow revision is out of range');
  }
  return value;
}

/// Server-backed repository for the storefront profile contract.
///
/// All errors are either access failures, explicit GraphQL failures, or
/// `FormatException` for a response that violates the contract.
class GraphQlProfilesRepository implements ProfilesRepository {
  GraphQlProfilesRepository({required this.client, required this.locale});

  final GraphQLClient client;
  final String locale;

  ProfileDetail _readProfile(Map<String, dynamic> node) {
    final avatarImage = _readImage(node['avatarImage'], 'avatarImage');
    final bannerImage = _readImage(node['bannerImage'], 'bannerImage');
    final avatarMediaId = _readOptionalString(node['avatarMediaId'], 'avatarMediaId');
    final bannerMediaId = _readOptionalString(node['bannerMediaId'], 'bannerMediaId');
    final bio = _readOptionalString(node['bio'], 'bio');
    final preferredLocale = _readOptionalString(node['preferredLocale'], 'preferredLocale');
    return ProfileDetail(
      userId: _readNonEmpty(node['userId'], 'userId'),
      handle: _readHandle(node['handle']),
      displayName: _readNonEmpty(node['displayName'], 'displayName'),
      bio: bio == null || bio.isEmpty ? null : bio,
      tags: _readTags(node['tags']),
      avatarMediaId: avatarMediaId == null || avatarMediaId.isEmpty ? null : avatarMediaId,
      bannerMediaId: bannerMediaId == null || bannerMediaId.isEmpty ? null : bannerMediaId,
      avatarImage: avatarImage,
      bannerImage: bannerImage,
      preferredLocale:
          preferredLocale == null || preferredLocale.isEmpty ? null : preferredLocale,
      visibility: _readVisibility(node['visibility']),
    );
  }

  FollowState _readFollowState(Map<String, dynamic> node, {required String? expectedUserId}) {
    final userId = _readNonEmpty(node['userId'], 'userId');
    if (expectedUserId != null && userId != expectedUserId) {
      throw const FormatException('Follow state belongs to a different profile');
    }
    final following = node['following'];
    if (following is! bool) throw const FormatException('Follow state is malformed');
    return FollowState(
      userId: userId,
      following: following,
      revision: _readRevision(node['revision'], allowNull: true),
    );
  }

  @override
  Future<ProfileDetail?> profileByHandle(String handle) async {
    final cleanHandle = _readHandle(handle);
    final result = await client.query(QueryOptions(
      document: gql(mobileProfilesProfileQuery),
      fetchPolicy: FetchPolicy.networkOnly,
      variables: {'handle': cleanHandle, 'locale': locale},
    ));
    final exception = result.exception;
    if (exception != null) throw exception;
    final data = result.data;
    if (data == null || !data.containsKey('profileByHandle')) {
      throw const FormatException('Malformed profile response');
    }
    final node = data['profileByHandle'];
    if (node == null) return null;
    if (node is! Map<String, dynamic>) throw const FormatException('Malformed profile response');
    return _readProfile(node);
  }

  @override
  Future<String?> viewerUserId() async {
    final result = await client.query(QueryOptions(
      document: gql(mobileProfilesViewerQuery),
      fetchPolicy: FetchPolicy.networkOnly,
    ));
    final exception = result.exception;
    if (exception != null) {
      // A guest has no viewer: only an unauthenticated-only error maps to null.
      if (_explicitlyUnauthenticated(exception)) {
        return null;
      }
      throw exception;
    }
    final data = result.data;
    if (data == null || data['me'] is! Map<String, dynamic>) {
      throw const FormatException('Malformed viewer response');
    }
    final id = _readNonEmpty((data['me'] as Map<String, dynamic>)['id'], 'me.id');
    return id;
  }

  @override
  Future<FollowState> followState(String userId) async {
    final target = _readNonEmpty(userId, 'userId');
    final result = await client.query(QueryOptions(
      document: gql(mobileProfilesFollowStateQuery),
      fetchPolicy: FetchPolicy.networkOnly,
      variables: {'userId': target},
    ));
    final exception = result.exception;
    if (exception != null) throw exception;
    final data = result.data;
    if (data == null || !data.containsKey('followState')) {
      throw const FormatException('Malformed follow state response');
    }
    final node = data['followState'];
    if (node is! Map<String, dynamic>) throw const FormatException('Malformed follow state response');
    return _readFollowState(node, expectedUserId: target);
  }

  @override
  Future<FollowState> setFollow(
    String userId, {
    required bool following,
    String? expectedRevision,
    required String idempotencyKey,
  }) async {
    final target = _readNonEmpty(userId, 'userId');
    if (idempotencyKey.trim().isEmpty) {
      throw const FormatException('Follow idempotency key is required');
    }
    if (idempotencyKey.length > 128) {
      throw const FormatException('Follow idempotency key is too long');
    }
    if (idempotencyKey.codeUnits.any((unit) => unit < 0x20 || unit == 0x7f)) {
      throw const FormatException('Follow idempotency key is invalid');
    }
    final revision = expectedRevision == null
        ? null
        : _readRevision(expectedRevision, allowNull: false);
    final result = await client.mutate(MutationOptions(
      document: gql(following ? mobileProfilesFollowMutation : mobileProfilesUnfollowMutation),
      fetchPolicy: FetchPolicy.noCache,
      variables: {
        'idempotencyKey': idempotencyKey,
        'userId': target,
        'expectedRevision': revision,
      },
    ));
    final exception = result.exception;
    if (exception != null) throw exception;
    final data = result.data;
    final node = following
        ? (data == null ? null : data['followUser'])
        : (data == null ? null : data['unfollowUser']);
    if (node is! Map<String, dynamic>) throw const FormatException('Malformed follow response');
    // The mutation result carries a non-null revision.
    final state = _readFollowState(node, expectedUserId: target);
    if (state.revision == null) throw const FormatException('Follow response is missing a revision');
    return state;
  }
}
