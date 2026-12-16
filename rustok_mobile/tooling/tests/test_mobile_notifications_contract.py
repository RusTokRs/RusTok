"""Source-backed contracts for the mobile Notifications package and its hosts.

The mobile documents, page sizes, idempotency bound, presentation fallbacks
and open-route handling must stay aligned with the owner GraphQL surface in
`crates/modules/rustok-notifications`, the storefront core/Leptos reference,
and the Next.js storefront client (`apps/next-frontend/packages/rustok-notifications`).
"""

import re
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]

PACKAGE = "rustok_mobile/packages/rustok_notifications_mobile/lib/src/"
STOREFRONT_ROUTER = "rustok_mobile/apps/rustok_frontend_mobile/lib/routes/storefront_router.dart"
STOREFRONT_CONTEXT = "rustok_mobile/apps/rustok_frontend_mobile/lib/app_shell/storefront_context.dart"
STOREFRONT_SURFACE_REGISTRY = (
    "rustok_mobile/apps/rustok_frontend_mobile/lib/registry/storefront_surface_registry.dart"
)
ADMIN_ROUTER = "rustok_mobile/apps/rustok_admin_mobile/lib/routes/app_router.dart"
ADMIN_BOOTSTRAP = "rustok_mobile/apps/rustok_admin_mobile/lib/app_shell/auth_bootstrap.dart"

OWNER_GRAPHQL = "crates/modules/rustok-notifications/src/graphql.rs"
OWNER_CORE = "crates/modules/rustok-notifications/storefront/src/core.rs"
OWNER_UI = "crates/modules/rustok-notifications/storefront/src/ui/leptos.rs"
OWNER_PORT = "crates/modules/rustok-notifications/src/inbox_storefront_port.rs"

NEXT_CLIENT = "apps/next-frontend/packages/rustok-notifications/src/api.ts"
NEXT_TYPES = "apps/next-frontend/packages/rustok-notifications/src/types.ts"

FORBIDDEN_DOCUMENT_MARKERS = ("/api/flutter", "/api/mobile", "tenantId:", "$tenantId")


def read(path: str) -> str:
    return (REPO_ROOT / path).read_text(encoding="utf-8")


def dart_const(source: str, name: str) -> str:
    match = re.search(rf"const\s+{re.escape(name)}\s*=\s*r'''(?P<body>.*?)''';", source, re.DOTALL)
    assert match is not None, f"missing Dart const `{name}`"
    return match.group("body")


def test_owner_graphql_surface_stays_authenticated_and_bounded() -> None:
    owner = read(OWNER_GRAPHQL)
    for marker in (
        "async fn notification_inbox_unread_count",
        "async fn notification_inbox_group_summaries",
        "async fn notification_inbox_group_items",
        "async fn notification_inbox_apply_group_state",
        "async fn notification_inbox_authorize_open",
        '#[graphql(name = "NotificationInboxItemState")]',
        '#[graphql(name = "NotificationInboxGroupStateAction")]',
        'let scope = authenticated_scope(ctx)?;',
        "require_module_enabled(ctx, MODULE_SLUG).await?",
        "parse_idempotency_key(idempotency_key)?",
        "MAX_IDEMPOTENCY_KEY_BYTES: usize = 128",
        "pub route: Option<String>",
    ):
        assert marker in owner, f"owner GraphQL missing `{marker}`"
    open_resolver = owner.split("async fn notification_inbox_authorize_open", 1)[1]
    assert "let scope = authenticated_scope(ctx)?;" in open_resolver.split("#[derive(Clone)]")[0]


def test_owner_core_presentation_fallbacks_and_action_labels() -> None:
    core = read(OWNER_CORE)
    for marker in (
        'template_data\n            .get("title")',
        '.get("topic_title")',
        '.get("subject")',
        '.get("body")',
        '.get("message")',
        '.get("summary")',
        'Self::MarkRead => "mark_read"',
        'Self::MarkUnread => "mark_unread"',
        'Self::Archive => "archive"',
    ):
        assert marker in core, f"storefront core missing `{marker}`"
    ui = read(OWNER_UI)
    for marker in (
        "const SUMMARY_PAGE_SIZE: u16 = 20;",
        "const ITEM_PAGE_SIZE: u16 = 20;",
        "const GROUP_ACTION_PAGE_SIZE: u16 = 64;",
        "notifications-storefront-ui-",
        "More matching items remain; repeat the action after refresh.",
        "This notification target is no longer available.",
    ):
        assert marker in ui, f"storefront UI missing `{marker}`"
    port = read(OWNER_PORT)
    assert "PortCallPolicy::write()" in port


def test_next_client_wire_enums_match_the_owner_schema() -> None:
    types = read(NEXT_TYPES)
    assert "'UNREAD' | 'SEEN' | 'READ' | 'ARCHIVED'" in types
    assert "'MARK_READ' | 'MARK_UNREAD' | 'ARCHIVE'" in types
    api = read(NEXT_CLIENT)
    assert "$action: NotificationInboxGroupStateAction!" in api
    assert "$state: NotificationInboxItemState" in api
    assert "idempotencyKey: String!" in api


def test_mobile_documents_mirror_the_owner_operations_without_mobile_only_context() -> None:
    repository = read(PACKAGE + "repository.dart")
    documents = {
        "mobileNotificationUnreadCountQuery": ("MobileNotificationUnreadCount", "notificationInboxUnreadCount"),
        "mobileNotificationGroupSummariesQuery": (
            "MobileNotificationGroupSummaries",
            "notificationInboxGroupSummaries",
        ),
        "mobileNotificationGroupItemsQuery": ("MobileNotificationGroupItems", "notificationInboxGroupItems"),
        "mobileNotificationApplyGroupStateMutation": (
            "MobileNotificationApplyGroupState",
            "notificationInboxApplyGroupState",
        ),
        "mobileNotificationAuthorizeOpenQuery": (
            "MobileNotificationAuthorizeOpen",
            "notificationInboxAuthorizeOpen",
        ),
    }
    for const_name, (operation, root_field) in documents.items():
        body = dart_const(repository, const_name)
        assert operation in body, const_name
        assert root_field in body, const_name
        if const_name != "mobileNotificationUnreadCountQuery":
            assert f"{root_field}(" in body, const_name
        for forbidden in FORBIDDEN_DOCUMENT_MARKERS:
            assert forbidden not in body, f"{const_name} contains `{forbidden}`"
    items = dart_const(repository, "mobileNotificationGroupItemsQuery")
    assert "$groupKey: String!" in items
    assert "$state: NotificationInboxItemState" in items
    assert "nextCursor hasMore" in items
    mutation = dart_const(repository, "mobileNotificationApplyGroupStateMutation")
    assert "$idempotencyKey: String!" in mutation
    assert "scanned changed nextCursor hasMore" in mutation
    open_query = dart_const(repository, "mobileNotificationAuthorizeOpenQuery")
    assert "$notificationId: String!" in open_query
    assert "{ decision route }" in open_query


def test_mobile_repository_fails_closed_on_pagination_enums_and_decisions() -> None:
    repository = read(PACKAGE + "repository.dart")
    for marker in (
        "unread('UNREAD')",
        "markRead('MARK_READ')",
        "notificationSummaryPageSize = 20",
        "notificationItemPageSize = 20",
        "notificationGroupActionPageSize = 64",
        "notificationMaxIdempotencyKeyBytes = 128",
        "cursor is! String || cursor.isEmpty || cursor.trim() != cursor",
        "payload.containsKey('nextCursor')",
        "value is! bool",
        "_uuid.hasMatch(notificationId)",
        "'ALLOWED' when route is String",
        "'UNAVAILABLE' when route == null",
        "NotificationAccessException(access)",
        "'UNAUTHENTICATED' => NotificationAccess.unauthenticated",
        "'PERMISSION_DENIED' => NotificationAccess.permissionDenied",
        "templateData['title']",
        "templateData['topic_title']",
        "templateData['subject']",
        "templateData['body']",
        "templateData['message']",
        "templateData['summary']",
    ):
        assert marker in repository, f"repository missing `{marker}`"


def test_mobile_screens_keep_owner_feedback_and_host_owned_navigation() -> None:
    screens = read(PACKAGE + "screens.dart")
    for marker in (
        "Your inbox is clear.",
        "Sign in to see your notifications.",
        "Notifications are unavailable for this account.",
        "This notification target is no longer available.",
        "Updated ${page.changed} of ${page.scanned} notifications.",
        "More matching items remain; repeat the action after refresh.",
        "notifications-mobile-ui-",
        "required this.onOpenGroup",
        "required this.onOpenRoute",
        "widget.onOpenRoute(route)",
        "_hasMore = next != null",
        "notificationAccessFailure(error) != null",
    ):
        assert marker in screens, f"screens missing `{marker}`"


def test_storefront_host_mounts_notifications_and_validates_owner_routes() -> None:
    router = read(STOREFRONT_ROUTER)
    assert "const notificationsPath = '/notifications';" in router
    assert "notificationRepositoryProvider.overrideWithValue" in router
    assert "NotificationsScreen(" in router
    assert "NotificationGroupScreen(" in router
    assert "onOpenRoute: (route) => _openNotificationRoute(context, route)" in router
    assert "storefrontNotificationRoutePath" in router
    assert "This notification target is not available on mobile." in router
    assert "value.contains('#')" in router
    assert "value.startsWith('//')" in router
    assert "uri.hasScheme || uri.hasAuthority" in router
    context = read(STOREFRONT_CONTEXT)
    assert "storefrontNotificationRepositoryProvider" in context
    assert "GraphQlNotificationRepository(client: ref.watch(storefrontGraphQlClientProvider))" in context
    registry = read(STOREFRONT_SURFACE_REGISTRY)
    assert "'rustok_notifications' => StorefrontMountedSurfaceKind.notifications" in registry


def test_admin_host_registers_notifications_as_an_operator_surface() -> None:
    router = read(ADMIN_ROUTER)
    assert "const notificationsPath = '/notifications';" in router
    assert "'rustok_notifications': _notificationsSurface(context)" in router
    assert "'rustok_notifications': notificationsPath" in router
    assert "'rustok_order': ordersPath" in router
    assert "operatorModulePaths.containsKey(route.moduleKey)" in router
    assert "notificationRepositoryProvider.overrideWithValue" in router
    bootstrap = read(ADMIN_BOOTSTRAP)
    assert "adminNotificationRepositoryProvider" in bootstrap
    assert "GraphQlNotificationRepository(client: ref.watch(graphQlClientProvider))" in bootstrap
