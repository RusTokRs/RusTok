use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub role: UserRole,
    pub status: UserStatus,
    pub created_at: Option<String>,
    pub tenant_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UserRole {
    SuperAdmin,
    Admin,
    Manager,
    Customer,
    #[serde(other)]
    Unknown,
}

impl std::fmt::Display for UserRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UserRole::SuperAdmin => write!(f, "Super Admin"),
            UserRole::Admin => write!(f, "Admin"),
            UserRole::Manager => write!(f, "Manager"),
            UserRole::Customer => write!(f, "Customer"),
            UserRole::Unknown => write!(f, "Unknown"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UserStatus {
    Active,
    Inactive,
    Banned,
    #[serde(other)]
    Unknown,
}

impl std::fmt::Display for UserStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UserStatus::Active => write!(f, "Active"),
            UserStatus::Inactive => write!(f, "Inactive"),
            UserStatus::Banned => write!(f, "Banned"),
            UserStatus::Unknown => write!(f, "Unknown"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppType {
    Embedded,
    FirstParty,
    Mobile,
    Service,
    ThirdParty,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateOAuthAppInput {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub app_type: AppType,
    pub redirect_uris: Option<Vec<String>>,
    pub scopes: Vec<String>,
    pub grant_types: Vec<String>,
    #[serde(default)]
    pub granted_permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateOAuthAppInput {
    pub name: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub redirect_uris: Vec<String>,
    pub scopes: Vec<String>,
    pub grant_types: Vec<String>,
    #[serde(default)]
    pub granted_permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OAuthApp {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub app_type: AppType,
    pub client_id: Uuid,
    pub redirect_uris: Vec<String>,
    pub scopes: Vec<String>,
    pub grant_types: Vec<String>,
    pub granted_permissions: Vec<String>,
    pub manifest_ref: Option<String>,
    pub auto_created: bool,
    pub managed_by_manifest: bool,
    pub is_active: bool,
    pub can_edit: bool,
    pub can_rotate_secret: bool,
    pub can_revoke: bool,
    pub active_token_count: i64,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphqlUser {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
    pub status: String,
    pub created_at: String,
    pub tenant_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphqlUserResponse {
    pub user: Option<GraphqlUser>,
    #[serde(default, rename = "rbacRoleAssignmentHistoryAllowed")]
    pub role_history_allowed: bool,
}

/// Non-secret intent details returned by the same transport as the user observation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserAdminScope {
    Native {
        tenant_id: uuid::Uuid,
        session_id: uuid::Uuid,
    },
    Graphql {
        tenant_slug: Option<String>,
        session_id: uuid::Uuid,
    },
}

pub const USER_ADMIN_SCOPE_CHANGED: &str =
    "Reopen the user administration form before making changes in the current session";

impl UserAdminScope {
    #[cfg(any(test, feature = "ssr"))]
    pub fn matches_native(&self, tenant_id: uuid::Uuid, session_id: uuid::Uuid) -> bool {
        !tenant_id.is_nil()
            && !session_id.is_nil()
            && matches!(
                self,
                Self::Native { tenant_id: expected_tenant, session_id: expected_session }
                    if *expected_tenant == tenant_id && *expected_session == session_id
            )
    }

    pub fn matches_graphql(
        &self,
        tenant_slug: Option<&str>,
        session_id: Option<uuid::Uuid>,
    ) -> bool {
        matches!(
            self,
            Self::Graphql { tenant_slug: expected_tenant, session_id: expected_session }
                if !expected_session.is_nil()
                    && expected_tenant.as_deref() == tenant_slug
                    && Some(*expected_session) == session_id
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserDetailsSnapshot {
    pub user: Option<GraphqlUser>,
    pub scope: Option<UserAdminScope>,
    #[serde(default)]
    pub role_history_allowed: bool,
}

pub fn matches_user_identity(requested: &str, returned: &str) -> bool {
    uuid::Uuid::parse_str(requested)
        .ok()
        .filter(|id| !id.is_nil())
        .is_some_and(|id| uuid::Uuid::parse_str(returned).ok() == Some(id))
}

/// Evidence for one creation attempt: only definitive rejection permits retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserCreationFailure {
    InvalidInput,
    Rejected,
    Unconfirmed,
}

pub fn confirm_user_creation(
    expected_email: &str,
    expected_role: Option<&UserRoleTarget>,
    expected_status: Option<&str>,
    response: Option<GraphqlUser>,
) -> Option<GraphqlUser> {
    let email = expected_email.trim().to_lowercase();
    let role = expected_role.map_or("customer", |target| target.slug.as_str());
    let status = expected_status.unwrap_or("active");
    response.filter(|user| {
        uuid::Uuid::parse_str(&user.id)
            .ok()
            .is_some_and(|id| !id.is_nil())
            && user.email == email
            && user.role.eq_ignore_ascii_case(role)
            && user.status.eq_ignore_ascii_case(status)
    })
}

pub fn confirm_user_update(
    requested_id: &str,
    expected_role: Option<&UserRoleTarget>,
    expected_status: Option<&str>,
    expected_name: Option<&str>,
    response: Option<GraphqlUser>,
) -> Option<GraphqlUser> {
    response.filter(|user| {
        matches_user_identity(requested_id, &user.id)
            && expected_role.is_none_or(|role| user.role.eq_ignore_ascii_case(&role.slug))
            && expected_status.is_none_or(|status| user.status.eq_ignore_ascii_case(status))
            && expected_name.is_none_or(|name| {
                let normalized = name.trim();
                if normalized.is_empty() {
                    user.name.is_none()
                } else {
                    user.name.as_deref() == Some(normalized)
                }
            })
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphqlUsersResponse {
    pub users: GraphqlUsersConnection,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphqlUsersConnection {
    pub edges: Vec<GraphqlUserEdge>,
    #[serde(rename = "pageInfo")]
    pub page_info: GraphqlPageInfo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphqlUserEdge {
    pub cursor: String,
    pub node: GraphqlUser,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraphqlPageInfo {
    #[serde(rename = "totalCount")]
    pub total_count: i64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateUserInput {
    pub email: String,
    pub password: String,
    pub name: Option<String>,
    pub role_target: Option<UserRoleTarget>,
    pub status: Option<String>,
}

impl std::fmt::Debug for CreateUserInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CreateUserInput")
            .field("email", &self.email)
            .field("password", &"<redacted>")
            .field("name", &self.name)
            .field("role_target", &self.role_target)
            .field("status", &self.status)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRoleTarget {
    pub id: uuid::Uuid,
    pub slug: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRoleChoice {
    pub id: uuid::Uuid,
    pub slug: String,
    pub display_name: String,
}

fn valid_user_role_slug(slug: &str) -> bool {
    (2..=64).contains(&slug.len())
        && slug.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

impl UserRoleChoice {
    pub(crate) fn valid_choices(choices: &[Self]) -> bool {
        let mut ids = std::collections::HashSet::new();
        let mut slugs = std::collections::HashSet::new();
        choices.iter().all(|role| {
            !role.id.is_nil()
                && valid_user_role_slug(&role.slug)
                && !role.display_name.trim().is_empty()
                && ids.insert(role.id)
                && slugs.insert(role.slug.as_str())
        })
    }

    pub(crate) fn valid_invite_choices(choices: &[Self]) -> bool {
        Self::valid_choices(choices) && choices.iter().all(|role| role.slug != "customer")
    }
}

#[cfg(test)]
#[test]
fn user_role_choices_allow_empty_but_reject_duplicate_and_blank_choices() {
    let role = UserRoleChoice {
        id: uuid::Uuid::from_u128(1),
        slug: "editor".into(),
        display_name: "Editor".into(),
    };
    assert!(UserRoleChoice::valid_choices(&[]));
    assert!(UserRoleChoice::valid_choices(&[role.clone()]));
    assert!(!UserRoleChoice::valid_choices(&[
        role.clone(),
        role.clone()
    ]));
    assert!(!UserRoleChoice::valid_choices(&[UserRoleChoice {
        display_name: " ".into(),
        ..role
    }]));
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateUserInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_target: Option<UserRoleTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthSessionItem {
    pub id: String,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub last_used_at: Option<String>,
    pub expires_at: String,
    pub created_at: String,
    pub current: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionListSnapshot {
    pub sessions: Vec<AuthSessionItem>,
    pub next_after: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionsPayload {
    pub sessions: Vec<AuthSessionItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionsQueryData {
    pub sessions: SessionsPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RevokeSessionResponse {
    #[serde(rename = "revokeSession")]
    pub revoke_session: RevokeSessionPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RevokeSessionPayload {
    pub success: bool,
    pub revoked: bool,
}

/// The owner confirmed the request, with or without a new revocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionRevocation {
    Revoked,
    AlreadyEnded,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RevokeAllSessionsResponse {
    #[serde(rename = "revokeAllSessions")]
    pub revoke_all_sessions: RevokeAllSessionsPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RevokeAllSessionsPayload {
    pub success: bool,
    #[serde(rename = "revokedCount")]
    pub revoked_count: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueUserInviteInput {
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_target: Option<UserRoleTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UserInviteStatus {
    Issued,
    Used,
    Expired,
    Revoked,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInvite {
    pub status: UserInviteStatus,
    pub id: String,
    pub email: String,
    pub role: String,
    pub issued_by: Option<String>,
    pub expires_at: String,
    pub revoked_at: Option<String>,
    pub created_at: String,
    pub consumed_at: Option<String>,
}

impl UserInvite {
    /// A structural check of the owner projection, not a new status decision.
    pub(crate) fn validated_id(&self) -> Option<uuid::Uuid> {
        let valid_timestamp = |value: &str| chrono::DateTime::parse_from_rfc3339(value).is_ok();
        let status_matches = match self.status {
            // A historical revoked row can retain a use timestamp.
            UserInviteStatus::Revoked => self.revoked_at.is_some(),
            UserInviteStatus::Used => self.revoked_at.is_none() && self.consumed_at.is_some(),
            UserInviteStatus::Issued | UserInviteStatus::Expired => {
                self.revoked_at.is_none() && self.consumed_at.is_none()
            }
        };
        if !rustok_auth_ui::core::canonical_session_id(&self.id)
            || self.email.is_empty()
            || self
                .email
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
            || !valid_user_role_slug(&self.role)
            || !valid_timestamp(&self.created_at)
            || !valid_timestamp(&self.expires_at)
            || !self.revoked_at.as_deref().is_none_or(valid_timestamp)
            || !self.consumed_at.as_deref().is_none_or(valid_timestamp)
            || !status_matches
        {
            return None;
        }
        self.id.parse().ok()
    }
}

pub const INVITE_LEDGER_PAGE_SIZE: usize = 20;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteLedgerFilters {
    pub search: Option<String>,
    pub issued_from: Option<NaiveDate>,
    pub issued_through: Option<NaiveDate>,
}

impl InviteLedgerFilters {
    pub(crate) fn is_empty(&self) -> bool {
        self.search.is_none() && self.issued_from.is_none() && self.issued_through.is_none()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInviteLedgerPage {
    pub items: Vec<UserInvite>,
    pub next_after: Option<uuid::Uuid>,
}

impl UserInviteLedgerPage {
    pub(crate) fn matches_request(
        &self,
        after: Option<uuid::Uuid>,
        status: Option<UserInviteStatus>,
    ) -> bool {
        let mut ids = std::collections::HashSet::new();
        self.items.len() <= INVITE_LEDGER_PAGE_SIZE
            && self.items.iter().all(|item| {
                item.validated_id().is_some_and(|id| {
                    Some(id) != after
                        && ids.insert(id)
                        && status.is_none_or(|status| item.status == status)
                })
            })
            && self.next_after.is_none_or(|next| {
                self.items.len() == INVITE_LEDGER_PAGE_SIZE
                    && self.items.last().and_then(UserInvite::validated_id) == Some(next)
            })
    }
}

#[cfg(test)]
#[test]
fn invitation_page_rejects_repeated_or_wrong_status_rows() {
    let id = uuid::Uuid::new_v4();
    let row = UserInvite {
        status: UserInviteStatus::Used,
        id: id.to_string(),
        email: "recipient@example.test".into(),
        role: "customer".into(),
        issued_by: None,
        expires_at: "2026-12-18T00:00:00Z".into(),
        revoked_at: None,
        created_at: "2026-12-11T00:00:00Z".into(),
        consumed_at: Some("2026-12-11T12:00:00Z".into()),
    };
    let mut page = UserInviteLedgerPage {
        items: vec![row.clone()],
        next_after: None,
    };
    assert!(page.matches_request(None, Some(UserInviteStatus::Used)));
    assert!(!page.matches_request(Some(id), None));
    assert!(!page.matches_request(None, Some(UserInviteStatus::Revoked)));
    page.next_after = Some(id);
    assert!(
        !page.matches_request(None, None),
        "continuation requires a full page"
    );
    page.next_after = None;
    page.items[0].consumed_at = None;
    assert!(!page.matches_request(None, Some(UserInviteStatus::Used)));
    for malformed in [
        UserInvite {
            email: "wrong address".into(),
            ..row.clone()
        },
        UserInvite {
            role: "CUSTOMER".into(),
            ..row.clone()
        },
        UserInvite {
            expires_at: "not a timestamp".into(),
            ..row.clone()
        },
        UserInvite {
            consumed_at: Some("not a timestamp".into()),
            ..row.clone()
        },
    ] {
        page.items[0] = malformed;
        assert!(!page.matches_request(None, None));
    }
    page.items[0] = row.clone();
    page.items.push(row);
    assert!(!page.matches_request(None, None));
}

#[derive(Clone, Serialize, Deserialize)]
pub struct IssuedUserInvite {
    pub invite: UserInvite,
    pub token: String,
}

impl std::fmt::Debug for IssuedUserInvite {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IssuedUserInvite")
            .field("invite", &self.invite)
            .field("token", &"<redacted>")
            .finish()
    }
}
