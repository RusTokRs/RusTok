"""Source-backed contracts for the mobile Profiles package and its storefront host.

The mobile documents, fail-closed parsing, follow concurrency semantics and
screen copy must stay aligned with the owner GraphQL surface in
`crates/modules/rustok-profiles` and `crates/modules/rustok-social-graph`, and
with the Next.js storefront client (`apps/next-frontend/packages/rustok-profiles`).
"""

import re
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

PACKAGE = "rustok_mobile/packages/rustok_profiles_mobile/lib/src/"
STOREFRONT_ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
STOREFRONT_CONTEXT = "rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_context.dart"
STOREFRONT_SURFACE_REGISTRY = (
    "rustok_mobile/apps/rustok_frontend_mobile/lib/registry/storefront_surface_registry.dart"
)
WORKSPACE_PUBSPEC = "rustok_mobile/pubspec.yaml"

OWNER_QUERY = "crates/modules/rustok-profiles/src/graphql/query.rs"
OWNER_SOCIAL = "crates/modules/rustok-social-graph/src/graphql.rs"
OWNER_MODULE_TOML = "crates/modules/rustok-profiles/rustok-module.toml"

NEXT_CLIENT = "apps/next-frontend/packages/rustok-profiles/src/api.ts"
NEXT_TYPES = "apps/next-frontend/packages/rustok-profiles/src/types.ts"
NEXT_PANEL = "apps/next-frontend/packages/rustok-profiles/src/components/profile-panel.tsx"
NEXT_VIEW = "apps/next-frontend/packages/rustok-profiles/src/components/profiles-view.tsx"

FORBIDDEN_DOCUMENT_MARKERS = ("/api/flutter", "/api/mobile", "tenantId:", "$tenantId")


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def dart_const(source: str, name: str) -> str:
    match = re.search(rf"const\s+{re.escape(name)}\s*=\s*r'''(?P<body>.*?)''';", source, re.DOTALL)
    assert match is not None, f"missing Dart const `{name}`"
    return match.group("body")


def test_owner_resolvers_back_every_mobile_document() -> None:
    owner = read(OWNER_QUERY)
    for marker in (
        "async fn profile_by_handle",
        "require_module_enabled(ctx, MODULE_SLUG).await?",
        "ProfilePrivacyService",
        "public_profile_decision_allows_result(decision)",
        "Err(ProfileError::ProfileByHandleNotFound(_)) => Ok(None)",
    ):
        assert marker in owner, f"profiles query missing `{marker}`"
    social = read(OWNER_SOCIAL)
    for marker in (
        "async fn follow_state",
        "async fn follow_user",
        "async fn unfollow_user",
        "require_module_enabled(ctx, MODULE_SLUG).await?",
        "require_human_user(ctx)?",
        "idempotency_key: String",
        "expected_revision: Option<String>",
        "fn parse_expected_revision",
        "PortErrorKind::Validation | PortErrorKind::Conflict",
    ):
        assert marker in social, f"social graph missing `{marker}`"
    # Conflict maps to BAD_USER_INPUT: the client recovers by re-reading state,
    # exactly like the storefront web panel.
    conflict = social.split("fn map_port_error", 1)[1]
    assert "PortErrorKind::Conflict =>" in conflict
    assert "bad_user_input(&error.message)" in conflict
    toml = read(OWNER_MODULE_TOML)
    assert 'ui_classification = "storefront_only"' in toml
    assert 'route_segment = "profiles"' in toml


def test_next_client_wire_contract_matches_the_owner_schema() -> None:
    api = read(NEXT_CLIENT)
    for marker in (
        "query ProfilesStorefrontProfile($handle: String!, $locale: String)",
        "profileByHandle(handle: $handle, locale: $locale)",
        "query ProfilesStorefrontFollowState($userId: UUID!)",
        "followState(userId: $userId)",
        "mutation ProfilesStorefrontFollow($idempotencyKey: String!, $userId: UUID!, $expectedRevision: String)",
        "followUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision)",
        "unfollowUser(idempotencyKey: $idempotencyKey, userId: $userId, expectedRevision: $expectedRevision)",
        "idempotencyKey",
        "expectedRevision",
    ):
        assert marker in api, f"Next client missing `{marker}`"
    types = read(NEXT_TYPES)
    assert "visibility: string;" in types
    assert "revision: string | null;" in types
    panel = read(NEXT_PANEL)
    for copy in (
        "The follow state changed elsewhere. We refreshed it; try again.",
        "Follow controls are temporarily unavailable.",
        "This is your profile.",
        "Sign in to follow this profile.",
        "No biography has been added yet.",
        "This profile is unavailable.",
    ):
        assert copy in panel, f"web panel copy missing `{copy}`"
    assert "expectedRevision: followState?.revision ?? null" in panel
    view = read(NEXT_VIEW)
    assert "Failed to load profile" in view
    assert "Open a profile by handle and follow people whose updates you want to see." in view
    assert "'Open profile'" in view


def test_mobile_documents_mirror_owner_operations_without_mobile_only_context() -> None:
    repository = read(PACKAGE + "repository.dart")
    documents = {
        "mobileProfilesProfileQuery": ("MobileProfilesProfile", "profileByHandle"),
        "mobileProfilesViewerQuery": ("MobileProfilesViewer", "me"),
        "mobileProfilesFollowStateQuery": ("MobileProfilesFollowState", "followState"),
        "mobileProfilesFollowMutation": ("MobileProfilesFollow", "followUser"),
        "mobileProfilesUnfollowMutation": ("MobileProfilesUnfollow", "unfollowUser"),
    }
    for const_name, (operation, root_field) in documents.items():
        body = dart_const(repository, const_name)
        assert operation in body, const_name
        assert re.search(rf"\b{root_field}\s*(?:\(|\{{)", body), const_name
        for forbidden in FORBIDDEN_DOCUMENT_MARKERS:
            assert forbidden not in body, f"{const_name} contains `{forbidden}`"
    profile = dart_const(repository, "mobileProfilesProfileQuery")
    assert "$handle: String!" in profile
    assert "$locale: String" in profile
    assert "avatarImage { url alt width height mimeType }" in profile
    assert "preferredLocale visibility" in profile
    follow_state = dart_const(repository, "mobileProfilesFollowStateQuery")
    assert "$userId: UUID!" in follow_state
    assert "userId following revision" in follow_state
    for name in ("mobileProfilesFollowMutation", "mobileProfilesUnfollowMutation"):
        body = dart_const(repository, name)
        assert "$idempotencyKey: String!" in body
        assert "$expectedRevision: String" in body


def test_mobile_repository_fails_closed_on_visibility_handles_and_revisions() -> None:
    repository = read(PACKAGE + "repository.dart")
    for marker in (
        "case 'PUBLIC':",
        "case 'AUTHENTICATED':",
        "case 'FOLLOWERS_ONLY':",
        "case 'PRIVATE':",
        "throw const FormatException('Profile visibility is unrecognized')",
        "RegExp(r'^[1-9][0-9]*$')",
        "9223372036854775807",
        "throw const FormatException('Follow revision is out of range')",
        "throw const FormatException('Follow state belongs to a different profile')",
        "throw const FormatException('Follow idempotency key is required')",
        "throw const FormatException('Follow idempotency key is too long')",
        "_explicitlyUnauthenticated",
        "'code'] == 'UNAUTHENTICATED'",
        "if (error.linkException != null || error.graphqlErrors.isEmpty) return false;",
        "throw const FormatException('Malformed profile response')",
        "return null;",
    ):
        assert marker in repository, f"repository missing `{marker}`"
    # The guest mapping is explicit: only unauthenticated-only errors become null.
    viewer = repository.split("Future<String?> viewerUserId() async", 1)[1].split("@override", 1)[0]
    assert "_explicitlyUnauthenticated(exception)" in viewer
    assert "return null;" in viewer


def test_mobile_screens_keep_web_panel_feedback_and_host_owned_navigation() -> None:
    screens = read(PACKAGE + "screens.dart")
    for marker in (
        "required this.onOpenProfile",
        "widget.onOpenProfile(handle)",
        "required this.onBack",
        "widget.onBack",
        "'Open a profile by handle and follow people whose updates you want to see.'",
        "'Open profile'",
        "'This profile is unavailable.'",
        "'Failed to load profile'",
        "'No biography has been added yet.'",
        "'This is your profile.'",
        "'Sign in to follow this profile.'",
        "'Follow controls are temporarily unavailable.'",
        "'The follow state changed elsewhere. We refreshed it; try again.'",
        "'Updating...'",
        "'Unfollow'",
        "'Follow'",
        "'Sign in to follow this profile.'",
        "'follow-${profile.userId}-${DateTime.now().microsecondsSinceEpoch}'",
        "expectedRevision: state.revision",
        "if (_viewerFailed)",
        "repository.followState(profile.userId)",
    ):
        assert marker in screens, f"screens missing `{marker}`"
    # Follow failures run the web recovery: refresh, then ask the user to retry.
    toggle = screens.split("Future<void> _toggleFollow()", 1)[1]
    assert "repository.followState(profile.userId)" in toggle
    assert "We refreshed it; try again." in toggle


def test_storefront_host_mounts_profiles_and_validates_detail_paths() -> None:
    router = read(STOREFRONT_ROUTER)
    assert "const profilesPath = '/profiles';" in router
    assert "profilesRepositoryProvider.overrideWithValue" in router
    assert "ProfilesScreen(" in router
    assert "ProfileScreen(" in router
    assert "storefrontProfilesDetailPath" in router
    assert "Uri.encodeComponent(handle.trim())" in router
    assert "state.pathParameters['handle'] ?? ''" in router
    assert "'Invalid profile handle'" in router
    assert "onSignIn: () => context.go(storefrontAccountSignInPath())" in router
    context = read(STOREFRONT_CONTEXT)
    assert "storefrontProfilesRepositoryProvider" in context
    assert "GraphQlProfilesRepository(" in context
    registry = read(STOREFRONT_SURFACE_REGISTRY)
    assert "'rustok_profiles' => StorefrontMountedSurfaceKind.profiles" in registry
    assert "StorefrontMountedSurfaceKind.profiles => profilesPath" in router
    workspace = read(WORKSPACE_PUBSPEC)
    assert "- packages/rustok_profiles_mobile" in workspace


def test_profiles_stay_out_of_the_admin_host() -> None:
    # `ui_classification = "storefront_only"`: no admin surface exists to mount.
    admin_router = read("rustok_mobile/apps/rustok_admin_mobile/lib/routes/app_router.dart")
    assert "rustok_profiles" not in admin_router
    assert "profilesPath" not in admin_router
    admin_bootstrap = read("rustok_mobile/apps/rustok_admin_mobile/lib/app_shell/auth_bootstrap.dart")
    assert "ProfilesRepository" not in admin_bootstrap
