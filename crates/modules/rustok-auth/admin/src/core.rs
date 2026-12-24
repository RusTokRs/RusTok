use chrono::{DateTime, Datelike, NaiveDate, Utc};
use rustok_grid::{
    ColumnAlign, ColumnFilters, FilterOption, FilterValue, GridColumnDef, GridFilterType,
};

use crate::model::{
    AppType, CreateOAuthAppInput, CreateUserInput, GraphqlUser, InviteLedgerFilters,
    IssueUserInviteInput, IssuedUserInvite, UpdateOAuthAppInput, UpdateUserInput, UserInvite,
    UserInviteStatus,
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct UserDirectoryAccess {
    pub can_list: bool,
    pub can_create: bool,
    pub can_manage: bool,
}

impl UserDirectoryAccess {
    /// A presentation hint from the verified Auth projection. Reads and
    /// mutations must still authorize against the routed server principal.
    pub fn from_permission_keys(keys: &[String]) -> Self {
        use rustok_api::{Permission, has_effective_permission};
        let permissions = keys
            .iter()
            .filter_map(|key| key.parse().ok())
            .collect::<Vec<_>>();
        Self {
            can_list: has_effective_permission(&permissions, &Permission::USERS_LIST),
            can_create: has_effective_permission(&permissions, &Permission::USERS_CREATE),
            can_manage: has_effective_permission(&permissions, &Permission::USERS_MANAGE),
        }
    }

    pub fn can_open(self) -> bool {
        self.can_list || self.can_create
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InviteDraftError {
    MissingEmail,
    RoleUnavailable,
}

/// Empty selection intentionally omits roleTarget. An unavailable explicit
/// selection is rejected rather than silently issuing a Customer invitation.
pub(crate) fn prepare_invite_input(
    access: UserDirectoryAccess,
    email: &str,
    selected: &str,
    choices: &[crate::model::UserRoleChoice],
) -> Result<IssueUserInviteInput, InviteDraftError> {
    let email = email.trim();
    if !access.can_create {
        return Err(InviteDraftError::RoleUnavailable);
    }
    if email.is_empty() {
        return Err(InviteDraftError::MissingEmail);
    }
    let role_target = if selected.is_empty() {
        None
    } else {
        Some(
            (access.can_manage && crate::model::UserRoleChoice::valid_invite_choices(choices))
                .then(|| selected_user_role(choices, selected))
                .flatten()
                .ok_or(InviteDraftError::RoleUnavailable)?,
        )
    };
    Ok(IssueUserInviteInput {
        email: email.to_owned(),
        role_target,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InvalidInviteDateRange;

/// Calendar input has no timezone; the owner applies these dates in UTC.
pub(crate) fn prepare_invite_ledger_filters(
    email: &str,
    from: &str,
    through: &str,
) -> Result<InviteLedgerFilters, InvalidInviteDateRange> {
    let parse = |value: &str| {
        if value.is_empty() {
            return Ok(None);
        }
        let day =
            NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| InvalidInviteDateRange)?;
        if !(1..=9999).contains(&day.year()) || day.format("%Y-%m-%d").to_string() != value {
            return Err(InvalidInviteDateRange);
        }
        Ok(Some(day))
    };
    let issued_from = parse(from)?;
    let issued_through = parse(through)?;
    if issued_from
        .zip(issued_through)
        .is_some_and(|(from, through)| from > through)
    {
        return Err(InvalidInviteDateRange);
    }
    let email = email.trim();
    Ok(InviteLedgerFilters {
        search: (!email.is_empty()).then(|| email.to_owned()),
        issued_from,
        issued_through,
    })
}

pub(crate) fn invite_issue_matches(
    input: &IssueUserInviteInput,
    actor: uuid::Uuid,
    issued: &IssuedUserInvite,
) -> bool {
    let mut segments = issued.token.split('.');
    let valid_token_shape = (0..3).all(|_| {
        segments.next().is_some_and(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
    }) && segments.next().is_none();
    valid_token_shape
        && issued.invite.validated_id().is_some()
        && invite_is_revocable(&issued.invite)
        && issued.invite.email == input.email.trim().to_lowercase()
        && issued.invite.role
            == input
                .role_target
                .as_ref()
                .map_or("customer", |target| target.slug.as_str())
        && issued
            .invite
            .issued_by
            .as_deref()
            .filter(|id| rustok_auth_ui::core::canonical_session_id(id))
            .and_then(|id| id.parse().ok())
            == Some(actor)
}

pub(crate) fn invite_is_revocable(invite: &UserInvite) -> bool {
    invite.status == UserInviteStatus::Issued
        && invite.revoked_at.is_none()
        && invite.consumed_at.is_none()
}

pub(crate) fn invite_revoke_matches(expected: &UserInvite, receipt: &UserInvite) -> bool {
    expected.validated_id().is_some_and(|id| {
        invite_is_revocable(expected)
            && receipt.validated_id() == Some(id)
            && receipt.status == UserInviteStatus::Revoked
            && receipt.consumed_at.is_none()
            && receipt.email == expected.email
            && receipt.role == expected.role
            && receipt.created_at == expected.created_at
            && receipt.expires_at == expected.expires_at
    })
}

pub(crate) fn invite_link(origin: &str, token: &str, tenant: &str) -> Option<String> {
    if origin.is_empty() || token.trim().is_empty() || tenant.trim().is_empty() {
        return None;
    }
    let query = serde_urlencoded::to_string([("token", token), ("tenant", tenant)]).ok()?;
    Some(format!("{origin}/accept-invite?{query}"))
}

// Leptos-free copy definitions and auth UI helpers.
pub struct AuthCopy {
    pub title: String,
    pub subtitle: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateUserInputError {
    MissingCredentials,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthFormInputError {
    MissingRequiredFields,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginRequest {
    pub tenant: String,
    pub email: String,
    pub password: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisterRequest {
    pub tenant: String,
    pub email: String,
    pub password: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordResetRequest {
    pub tenant: String,
    pub email: String,
}

pub(crate) struct PasswordConfirmationInput {
    pub tenant: String,
    pub token: String,
    pub password: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasswordConfirmationInputError {
    MissingRequiredFields,
    PasswordMismatch,
}

pub(crate) struct EmailChangeRequest {
    pub email: String,
    pub current_password: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangePasswordRequest {
    pub token: String,
    pub tenant: String,
    pub current_password: String,
    pub new_password: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangePasswordInputError {
    MissingPasswords,
    Unauthorized,
    MissingTenant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AuthTransportErrorKind {
    Unauthorized,
    Http,
    Network,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OAuthAppTypeDefaults {
    pub redirect_uris: &'static str,
    pub grant_types: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OAuthAppListItemViewModel {
    pub app: crate::model::OAuthApp,
    pub description: Option<String>,
    pub scopes_summary: String,
    pub grants_summary: String,
    pub capability_label: &'static str,
    pub client_id: String,
    pub last_used_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserEditFormValues {
    pub name: String,
    pub role: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphqlUserViewModel {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: String,
    pub status: String,
    pub created_at: String,
    pub tenant_name: String,
    pub detail_href: String,
    pub is_active: bool,
    pub edit_form: UserEditFormValues,
}

pub const USER_LIST_DEFAULT_PAGE_SIZE: usize = 12;
pub const USER_LIST_MAX_PAGE_SIZE: usize = 100;

const USER_DIRECTORY_STATUSES: [(&str, &str, &str); 3] = [
    ("active", "Active", "Активен"),
    ("inactive", "Inactive", "Неактивен"),
    ("banned", "Banned", "Заблокирован"),
];

pub fn user_list_status(raw: &str) -> Option<&'static str> {
    USER_DIRECTORY_STATUSES
        .iter()
        .map(|(value, _, _)| *value)
        .find(|value| raw.trim().eq_ignore_ascii_case(value))
}

pub fn user_list_page(raw: Option<&str>) -> usize {
    raw.and_then(|value| value.parse::<u32>().ok())
        .filter(|page| *page > 0)
        .map_or(1, |page| page as usize)
}

pub fn user_list_page_size(raw: Option<&str>) -> usize {
    raw.and_then(|value| value.parse::<usize>().ok())
        .filter(|size| *size > 0)
        .map_or(USER_LIST_DEFAULT_PAGE_SIZE, |size| {
            size.min(USER_LIST_MAX_PAGE_SIZE)
        })
}

pub(crate) fn user_list_offset(page: i64, limit: i64) -> Option<i64> {
    if page < 1 || limit < 1 {
        return None;
    }
    let end = page.checked_mul(limit)?;
    end.checked_sub(limit).filter(|offset| *offset >= 0)
}

pub fn user_list_query_params(
    search: String,
    role: String,
    status: String,
    page: usize,
    page_size: usize,
) -> Vec<(&'static str, String)> {
    let mut params = Vec::new();
    push_non_empty_query(&mut params, "search", search);
    push_non_empty_query(&mut params, "role", role);
    push_non_empty_query(&mut params, "status", status);
    if page > 1 {
        params.push(("page", page.to_string()));
    }
    if page_size != USER_LIST_DEFAULT_PAGE_SIZE {
        params.push(("perPage", page_size.to_string()));
    }
    params
}

pub fn user_grid_columns(locale: Option<&str>) -> Vec<GridColumnDef> {
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    vec![
        GridColumnDef::new("email", if is_ru { "Эл. почта" } else { "Email" })
            .width(240)
            .align(ColumnAlign::Left),
        GridColumnDef::new("name", if is_ru { "Имя" } else { "Name" })
            .width(200)
            .align(ColumnAlign::Left),
        GridColumnDef::new("role", if is_ru { "Роль" } else { "Role" })
            .width(140)
            .align(ColumnAlign::Left)
            .filter(GridFilterType::Text {
                placeholder: Some(
                    if is_ru {
                        "Слаг роли"
                    } else {
                        "Role slug"
                    }
                    .to_string(),
                ),
            }),
        GridColumnDef::new("status", if is_ru { "Статус" } else { "Status" })
            .width(130)
            .align(ColumnAlign::Center)
            .filter(GridFilterType::Select {
                options: USER_DIRECTORY_STATUSES
                    .into_iter()
                    .map(|(value, en, ru)| FilterOption {
                        value: value.to_string(),
                        label: if is_ru { ru } else { en }.to_string(),
                    })
                    .collect(),
                placeholder: Some(if is_ru {
                    "Все статусы".to_string()
                } else {
                    "All statuses".to_string()
                }),
            }),
        GridColumnDef::new("created_at", if is_ru { "Создан" } else { "Created" })
            .width(160)
            .align(ColumnAlign::Right),
        GridColumnDef::new("actions", if is_ru { "Действия" } else { "Actions" })
            .width(100)
            .align(ColumnAlign::Right)
            .not_sortable(),
    ]
}

/// Resolve the operator's selection only against the presented tenant catalog.
pub fn selected_user_role(
    choices: &[crate::model::UserRoleChoice],
    selected: &str,
) -> Option<crate::model::UserRoleTarget> {
    let id = uuid::Uuid::parse_str(selected)
        .ok()
        .filter(|id| !id.is_nil())?;
    let choice = choices.iter().find(|choice| choice.id == id)?;
    Some(crate::model::UserRoleTarget {
        id,
        slug: choice.slug.clone(),
    })
}

pub fn prepare_create_user_input(
    email: String,
    password: String,
    name: String,
    role_target: Option<crate::model::UserRoleTarget>,
    status: String,
) -> Result<CreateUserInput, CreateUserInputError> {
    if email.is_empty() || password.is_empty() {
        return Err(CreateUserInputError::MissingCredentials);
    }

    Ok(CreateUserInput {
        email,
        password,
        name: optional_value(name),
        role_target,
        status: optional_value(status).map(|value| value.to_uppercase()),
    })
}

/// Build a patch against the values displayed when the edit started.
pub fn prepare_update_user_input(
    original: &UserEditFormValues,
    name: String,
    status: String,
    role_target: Option<crate::model::UserRoleTarget>,
) -> Option<UpdateUserInput> {
    // Empty string explicitly clears the name; None omits the field.
    let name = (name.trim() != original.name.trim()).then(|| name.trim().to_string());
    let status = (!status.eq_ignore_ascii_case(&original.status))
        .then(|| optional_trimmed(status))
        .flatten();

    (name.is_some() || role_target.is_some() || status.is_some()).then_some(UpdateUserInput {
        name,
        role_target,
        status,
    })
}

pub(crate) fn login_tenant_slug(
    binding: &rustok_api::context::LoginTenant,
    entered: String,
) -> String {
    use rustok_api::context::LoginTenant;
    match binding {
        LoginTenant::Select => entered,
        LoginTenant::Fixed { slug } => slug.clone(),
    }
}

pub fn prepare_login_request(
    tenant: String,
    email: String,
    password: String,
) -> Result<LoginRequest, AuthFormInputError> {
    let tenant = tenant.trim().to_string();
    let email = email.trim().to_string();
    if tenant.is_empty() || email.is_empty() || password.is_empty() {
        return Err(AuthFormInputError::MissingRequiredFields);
    }
    Ok(LoginRequest {
        tenant,
        email,
        password,
    })
}

pub fn prepare_register_request(
    tenant: String,
    email: String,
    password: String,
    name: String,
) -> Result<RegisterRequest, AuthFormInputError> {
    let login = prepare_login_request(tenant, email, password)?;
    Ok(RegisterRequest {
        tenant: login.tenant,
        email: login.email,
        password: login.password,
        name: optional_trimmed(name),
    })
}

pub fn prepare_password_reset_request(
    tenant: String,
    email: String,
) -> Result<PasswordResetRequest, AuthFormInputError> {
    let tenant = tenant.trim().to_string();
    let email = email.trim().to_string();
    if tenant.is_empty() || email.is_empty() {
        return Err(AuthFormInputError::MissingRequiredFields);
    }
    Ok(PasswordResetRequest { tenant, email })
}

pub(crate) fn prepare_password_reset_link(
    query_tenant: String,
    account_tenant: impl FnOnce() -> Option<String>,
    query_token: String,
) -> (String, String, bool) {
    let tenant = optional_trimmed(query_tenant)
        .or_else(account_tenant)
        .unwrap_or_default();
    let token = optional_trimmed(query_token);
    let confirmation_mode = token.is_some();
    (tenant, token.unwrap_or_default(), confirmation_mode)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CredentialFormFailure {
    Rejected,
    RateLimited,
    Unconfirmed,
}

pub(crate) fn credential_form_failure(
    error: rustok_auth_ui::model::AuthError,
) -> CredentialFormFailure {
    use rustok_auth_ui::model::AuthError;

    match error {
        AuthError::Http(429) => CredentialFormFailure::RateLimited,
        AuthError::Network | AuthError::Http(408 | 499) => CredentialFormFailure::Unconfirmed,
        AuthError::InvalidCredentials | AuthError::Unauthorized | AuthError::Http(400..=499) => {
            CredentialFormFailure::Rejected
        }
        _ => CredentialFormFailure::Unconfirmed,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConfirmationFailure {
    UnusableToken,
    RejectedInput,
    RateLimited,
    RejectedRequest,
    Unconfirmed,
}

pub(crate) fn confirmation_failure(error: rustok_auth_ui::model::AuthError) -> ConfirmationFailure {
    use rustok_auth_ui::model::AuthError;

    match error {
        AuthError::Unauthorized | AuthError::Http(401) => ConfirmationFailure::UnusableToken,
        AuthError::Http(400 | 422) => ConfirmationFailure::RejectedInput,
        AuthError::Http(429) => ConfirmationFailure::RateLimited,
        AuthError::Http(408 | 499) => ConfirmationFailure::Unconfirmed,
        AuthError::Http(400..=499) => ConfirmationFailure::RejectedRequest,
        // Timeout, malformed acknowledgement, and service/transport failure
        // do not prove the single-use confirmation failed to commit.
        _ => ConfirmationFailure::Unconfirmed,
    }
}

pub(crate) fn prepare_password_confirmation(
    tenant: String,
    token: String,
    password: String,
    confirmation: String,
) -> Result<PasswordConfirmationInput, PasswordConfirmationInputError> {
    let (Some(tenant), Some(token)) = (optional_trimmed(tenant), optional_trimmed(token)) else {
        return Err(PasswordConfirmationInputError::MissingRequiredFields);
    };
    if password.is_empty() {
        return Err(PasswordConfirmationInputError::MissingRequiredFields);
    }
    if password != confirmation {
        return Err(PasswordConfirmationInputError::PasswordMismatch);
    }
    Ok(PasswordConfirmationInput {
        tenant,
        token,
        password,
    })
}

pub(crate) fn prepare_email_change_request(
    email: String,
    current_password: String,
) -> Option<EmailChangeRequest> {
    if current_password.is_empty() {
        return None;
    }
    Some(EmailChangeRequest {
        email: optional_trimmed(email)?,
        current_password,
    })
}

pub(crate) fn prepare_email_change_confirmation(token: String) -> Option<String> {
    optional_trimmed(token)
}

pub fn prepare_change_password_request(
    token: Option<String>,
    tenant: Option<String>,
    current_password: String,
    new_password: String,
) -> Result<ChangePasswordRequest, ChangePasswordInputError> {
    if current_password.is_empty() || new_password.is_empty() {
        return Err(ChangePasswordInputError::MissingPasswords);
    }

    let token = token.ok_or(ChangePasswordInputError::Unauthorized)?;
    let tenant = tenant
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or(ChangePasswordInputError::MissingTenant)?;

    Ok(ChangePasswordRequest {
        token,
        tenant,
        current_password,
        new_password,
    })
}

pub fn prepare_profile_name(name: String) -> String {
    // An explicit empty string clears the stored name; omission leaves it alone.
    name.trim().to_owned()
}

pub fn classify_auth_transport_error(error: &str) -> AuthTransportErrorKind {
    if error.contains("Unauthorized") {
        AuthTransportErrorKind::Unauthorized
    } else if error.contains("HTTP") {
        AuthTransportErrorKind::Http
    } else if error.contains("Network") {
        AuthTransportErrorKind::Network
    } else {
        AuthTransportErrorKind::Unknown
    }
}

pub fn oauth_app_type_defaults(app_type: &str) -> OAuthAppTypeDefaults {
    match app_type {
        "Mobile" => OAuthAppTypeDefaults {
            redirect_uris: "com.example.app:/oauth/callback",
            grant_types: "authorization_code\nrefresh_token",
        },
        "Service" => OAuthAppTypeDefaults {
            redirect_uris: "",
            grant_types: "client_credentials",
        },
        _ => OAuthAppTypeDefaults {
            redirect_uris: "",
            grant_types: "authorization_code\nrefresh_token",
        },
    }
}

pub struct CreateOAuthAppForm {
    pub name: String,
    pub slug: String,
    pub description: String,
    pub icon_url: String,
    pub app_type: String,
    pub redirect_uris: String,
    pub scopes: String,
    pub grant_types: String,
    pub granted_permissions: String,
}

pub fn prepare_create_oauth_app_input(form: CreateOAuthAppForm) -> CreateOAuthAppInput {
    let redirect_uris = normalize_lines(&form.redirect_uris);
    CreateOAuthAppInput {
        name: form.name.trim().to_string(),
        slug: form.slug.trim().to_string(),
        description: optional_trimmed(form.description),
        icon_url: optional_trimmed(form.icon_url),
        app_type: match form.app_type.as_str() {
            "Mobile" => AppType::Mobile,
            "Service" => AppType::Service,
            _ => AppType::ThirdParty,
        },
        redirect_uris: (!redirect_uris.is_empty()).then_some(redirect_uris),
        scopes: normalize_lines(&form.scopes),
        grant_types: normalize_lines(&form.grant_types),
        granted_permissions: normalize_lines(&form.granted_permissions),
    }
}

pub fn prepare_update_oauth_app_input(
    name: String,
    description: String,
    icon_url: String,
    redirect_uris: String,
    scopes: String,
    grant_types: String,
    granted_permissions: String,
) -> UpdateOAuthAppInput {
    UpdateOAuthAppInput {
        name: name.trim().to_string(),
        description: optional_trimmed(description),
        icon_url: optional_trimmed(icon_url),
        redirect_uris: normalize_lines(&redirect_uris),
        scopes: normalize_lines(&scopes),
        grant_types: normalize_lines(&grant_types),
        granted_permissions: normalize_lines(&granted_permissions),
    }
}

pub fn format_oauth_app_timestamp(value: Option<DateTime<Utc>>) -> String {
    value
        .map(|timestamp| timestamp.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "Never".to_string())
}

pub fn oauth_app_list_item_view(app: crate::model::OAuthApp) -> OAuthAppListItemViewModel {
    let description = app.description.clone().filter(|value| !value.is_empty());
    let scopes_summary = list_summary(&app.scopes);
    let grants_summary = list_summary(&app.grant_types);
    let capability_label = if app.managed_by_manifest {
        "Managed by config/manifest"
    } else {
        "Manual app"
    };
    let client_id = app.client_id.to_string();
    let last_used_at = format_oauth_app_timestamp(app.last_used_at);

    OAuthAppListItemViewModel {
        app,
        description,
        scopes_summary,
        grants_summary,
        capability_label,
        client_id,
        last_used_at,
    }
}

pub fn oauth_app_grid_columns(locale: Option<&str>) -> Vec<GridColumnDef> {
    let is_ru = locale.map(|l| l.starts_with("ru")).unwrap_or(false);
    vec![
        GridColumnDef::new("name", if is_ru { "Приложение" } else { "App" })
            .width(240)
            .align(ColumnAlign::Left)
            .filter(GridFilterType::Text {
                placeholder: Some(if is_ru {
                    "Фильтр приложений...".to_string()
                } else {
                    "Filter apps...".to_string()
                }),
            }),
        GridColumnDef::new("type", if is_ru { "Тип" } else { "Type" })
            .width(130)
            .align(ColumnAlign::Center)
            .filter(GridFilterType::Select {
                options: vec![
                    FilterOption {
                        value: "ThirdParty".to_string(),
                        label: if is_ru {
                            "Стороннее".to_string()
                        } else {
                            "Third Party".to_string()
                        },
                    },
                    FilterOption {
                        value: "FirstParty".to_string(),
                        label: if is_ru {
                            "Собственное".to_string()
                        } else {
                            "First Party".to_string()
                        },
                    },
                    FilterOption {
                        value: "Mobile".to_string(),
                        label: if is_ru {
                            "Мобильное".to_string()
                        } else {
                            "Mobile".to_string()
                        },
                    },
                    FilterOption {
                        value: "Service".to_string(),
                        label: if is_ru {
                            "Служебное".to_string()
                        } else {
                            "Service".to_string()
                        },
                    },
                    FilterOption {
                        value: "Embedded".to_string(),
                        label: if is_ru {
                            "Встроенное".to_string()
                        } else {
                            "Embedded".to_string()
                        },
                    },
                ],
                placeholder: Some(if is_ru {
                    "Все типы".to_string()
                } else {
                    "All types".to_string()
                }),
            }),
        GridColumnDef::new(
            "scopes_grants",
            if is_ru {
                "Области / Доступы"
            } else {
                "Scopes / Grants"
            },
        )
        .width(220)
        .align(ColumnAlign::Left),
        GridColumnDef::new(
            "client_id",
            if is_ru {
                "ID клиента"
            } else {
                "Client ID"
            },
        )
        .width(160)
        .align(ColumnAlign::Left),
        GridColumnDef::new("tokens", if is_ru { "Токены" } else { "Tokens" })
            .width(90)
            .align(ColumnAlign::Right),
        GridColumnDef::new(
            "last_used",
            if is_ru {
                "Использовано"
            } else {
                "Last Used"
            },
        )
        .width(140)
        .align(ColumnAlign::Right),
        GridColumnDef::new("actions", if is_ru { "Действия" } else { "Actions" })
            .width(240)
            .align(ColumnAlign::Right)
            .not_sortable(),
    ]
}

pub fn matches_oauth_app_filter(item: &OAuthAppListItemViewModel, filters: &ColumnFilters) -> bool {
    for (col_id, filter_val) in filters.iter() {
        match (col_id.as_str(), filter_val) {
            ("name", FilterValue::Text(q)) => {
                let term = q.to_lowercase();
                if !item.app.name.to_lowercase().contains(&term)
                    && !item.app.slug.to_lowercase().contains(&term)
                    && !item.client_id.to_lowercase().contains(&term)
                {
                    return false;
                }
            }
            ("type", FilterValue::Select(s)) => {
                let app_type_str = format!("{:?}", item.app.app_type);
                if !app_type_str.eq_ignore_ascii_case(s) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

pub fn filter_oauth_apps(
    apps: &[OAuthAppListItemViewModel],
    filters: &ColumnFilters,
    search: Option<&str>,
) -> Vec<OAuthAppListItemViewModel> {
    let search_term = search
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());

    apps.iter()
        .filter(|item| {
            if let Some(ref term) = search_term {
                let matches_global = item.app.name.to_lowercase().contains(term)
                    || item.app.slug.to_lowercase().contains(term)
                    || item.client_id.to_lowercase().contains(term)
                    || item
                        .description
                        .as_deref()
                        .map(|d| d.to_lowercase().contains(term))
                        .unwrap_or(false);
                if !matches_global {
                    return false;
                }
            }

            matches_oauth_app_filter(item, filters)
        })
        .cloned()
        .collect()
}

pub fn graphql_user_view(user: GraphqlUser, missing_value: String) -> GraphqlUserViewModel {
    let edit_form = UserEditFormValues {
        name: user.name.clone().unwrap_or_default(),
        role: user.role.clone(),
        status: user.status.clone(),
    };

    GraphqlUserViewModel {
        detail_href: format!("/users/{}", user.id),
        is_active: user.status.eq_ignore_ascii_case("active"),
        id: user.id,
        email: user.email,
        name: user.name.unwrap_or_else(|| missing_value.clone()),
        role: user.role,
        status: user.status,
        created_at: user.created_at,
        tenant_name: user.tenant_name.unwrap_or(missing_value),
        edit_form,
    }
}

fn push_non_empty_query(
    params: &mut Vec<(&'static str, String)>,
    key: &'static str,
    value: String,
) {
    if !value.is_empty() {
        params.push((key, value));
    }
}

fn optional_value(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn optional_trimmed(value: String) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn normalize_lines(value: &str) -> Vec<String> {
    value
        .lines()
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn list_summary(values: &[String]) -> String {
    if values.is_empty() {
        "None".to_string()
    } else {
        values.join(", ")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn invite_ledger_form_accepts_inclusive_or_open_date_ranges() {
        let exact =
            super::prepare_invite_ledger_filters(" editor@ ", "2024-02-29", "2024-02-29").unwrap();
        assert_eq!(exact.search.as_deref(), Some("editor@"));
        assert_eq!(exact.issued_from, exact.issued_through);
        let open = super::prepare_invite_ledger_filters("", "", "2024-02-29").unwrap();
        assert_eq!(open.issued_from, None);
        assert!(open.issued_through.is_some());
        assert!(
            super::prepare_invite_ledger_filters("", "", "")
                .unwrap()
                .is_empty()
        );

        for (from, through) in [
            ("2025-02-29", ""),
            ("2024-2-29", ""),
            ("0000-01-01", ""),
            ("2024-03-01", "2024-02-29"),
        ] {
            assert!(super::prepare_invite_ledger_filters("", from, through).is_err());
        }
    }

    use super::*;

    #[test]
    fn recovery_and_email_change_trim_metadata_without_changing_passwords() {
        let reset = prepare_password_confirmation(
            " demo ".into(),
            " receipt ".into(),
            " password ".into(),
            " password ".into(),
        )
        .expect("valid form");
        assert_eq!(
            (reset.tenant.as_str(), reset.token.as_str()),
            ("demo", "receipt")
        );
        assert_eq!(reset.password, " password ");
        assert!(matches!(
            prepare_password_confirmation(
                "demo".into(),
                "receipt".into(),
                " password ".into(),
                "password".into()
            ),
            Err(PasswordConfirmationInputError::PasswordMismatch)
        ));
        let change = prepare_email_change_request(" a@example.test ".into(), " password ".into())
            .expect("valid form");
        assert_eq!(change.email, "a@example.test");
        assert_eq!(change.current_password, " password ");
        assert_eq!(prepare_email_change_confirmation("  ".into()), None);
    }

    #[test]
    fn reset_link_uses_fallback_only_when_tenant_missing() {
        assert_eq!(
            prepare_password_reset_link(" ".into(), || Some("demo".into()), " ".into()),
            ("demo".into(), String::new(), false)
        );
        assert_eq!(
            prepare_password_reset_link(
                " example ".into(),
                || panic!("unused fallback"),
                " receipt ".into()
            ),
            ("example".into(), "receipt".into(), true)
        );
    }

    #[test]
    fn list_page_rejects_missing_invalid_and_non_positive_values() {
        assert_eq!(user_list_page(None), 1);
        assert_eq!(user_list_page(Some("invalid")), 1);
        assert_eq!(user_list_page(Some("0")), 1);
        assert_eq!(user_list_page(Some("3")), 3);
    }

    #[test]
    fn list_query_omits_default_and_empty_values() {
        assert_eq!(
            user_list_query_params("alice".into(), String::new(), "active".into(), 2, 50),
            vec![
                ("search", "alice".to_string()),
                ("status", "active".to_string()),
                ("page", "2".to_string()),
                ("perPage", "50".to_string()),
            ]
        );
        assert!(
            user_list_query_params(String::new(), String::new(), String::new(), 1, 12).is_empty()
        );
    }

    #[test]
    fn user_directory_separates_create_and_list_access() {
        let access = |key: &str| super::UserDirectoryAccess::from_permission_keys(&[key.into()]);
        let create = access("users:create");
        assert!(create.can_open() && create.can_create && !create.can_list && !create.can_manage);
        let list = access("users:list");
        assert!(list.can_open() && !list.can_create && list.can_list && !list.can_manage);
        let manage = access("users:manage");
        assert!(manage.can_open() && manage.can_create && manage.can_list && manage.can_manage);
        for denied in ["users:read", "posts:manage", "admin", "invalid"] {
            assert!(!access(denied).can_open());
        }
    }

    #[test]
    fn invite_drafts_never_replace_a_stale_role_with_customer() {
        use super::{InviteDraftError, UserDirectoryAccess, prepare_invite_input};
        let access = |key: &str| UserDirectoryAccess::from_permission_keys(&[key.into()]);
        let id = uuid::Uuid::new_v4();
        let selected = id.to_string();
        let roles = [crate::model::UserRoleChoice {
            id,
            slug: "editor".into(),
            display_name: "Editor".into(),
        }];
        let email = " Invitee@example.test ";
        let create_only = prepare_invite_input(access("users:create"), email, "", &[]).unwrap();
        assert_eq!(create_only.email, "Invitee@example.test");
        assert_eq!(create_only.role_target, None);
        assert_eq!(
            prepare_invite_input(access("users:list"), email, "", &[]),
            Err(InviteDraftError::RoleUnavailable)
        );
        assert_eq!(
            prepare_invite_input(access("users:create"), email, &selected, &roles),
            Err(InviteDraftError::RoleUnavailable)
        );
        assert_eq!(
            prepare_invite_input(access("users:manage"), email, &selected, &[]),
            Err(InviteDraftError::RoleUnavailable)
        );
        let target = prepare_invite_input(access("users:manage"), email, &selected, &roles)
            .unwrap()
            .role_target
            .unwrap();
        assert_eq!((target.id, target.slug.as_str()), (id, "editor"));
        let manager = access("users:manage");
        for bad in [
            vec![roles[0].clone(), roles[0].clone()],
            vec![crate::model::UserRoleChoice {
                slug: "customer".into(),
                ..roles[0].clone()
            }],
            vec![crate::model::UserRoleChoice {
                display_name: " ".into(),
                ..roles[0].clone()
            }],
        ] {
            assert_eq!(
                prepare_invite_input(manager, email, &selected, &bad),
                Err(InviteDraftError::RoleUnavailable)
            );
            assert_eq!(
                prepare_invite_input(manager, email, "", &bad)
                    .unwrap()
                    .role_target,
                None
            );
        }
        assert_eq!(
            prepare_invite_input(access("users:manage"), " ", "", &[]),
            Err(InviteDraftError::MissingEmail)
        );
    }

    #[test]
    fn invite_receipts_must_match_issuance_and_revocation_intent() {
        use crate::model::{IssueUserInviteInput, IssuedUserInvite, UserInvite};
        use uuid::Uuid;
        let id = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let input = IssueUserInviteInput {
            email: "Invitee@example.test".into(),
            role_target: None,
        };
        let mut issued = IssuedUserInvite {
            invite: UserInvite {
                status: crate::model::UserInviteStatus::Issued,
                id: id.to_string(),
                email: "invitee@example.test".into(),
                role: "customer".into(),
                issued_by: Some(actor.to_string()),
                expires_at: "2026-12-11T16:30:00Z".into(),
                revoked_at: None,
                created_at: "2026-12-11T16:00:00Z".into(),
                consumed_at: None,
            },
            token: "synthetic.payload.signature".into(),
        };
        assert!(super::invite_issue_matches(&input, actor, &issued));
        for invalid in ["one-time-token", "a.b.", "a.b.c.d", "a.b.c="] {
            let mut malformed = issued.clone();
            malformed.token = invalid.into();
            assert!(!super::invite_issue_matches(&input, actor, &malformed));
        }
        let expected = issued.invite.clone();
        assert!(!super::invite_issue_matches(
            &input,
            Uuid::new_v4(),
            &issued
        ));
        issued.invite.role = "admin".into();
        assert!(!super::invite_issue_matches(&input, actor, &issued));
        issued.invite.role = "customer".into();
        assert!(!super::invite_revoke_matches(&expected, &issued.invite));
        for terminal in [
            crate::model::UserInviteStatus::Used,
            crate::model::UserInviteStatus::Expired,
        ] {
            issued.invite.status = terminal;
            assert!(!super::invite_is_revocable(&issued.invite));
            assert!(!super::invite_issue_matches(&input, actor, &issued));
        }
        issued.invite.revoked_at = Some("2026-12-11T16:20:00Z".into());
        assert!(!super::invite_revoke_matches(&expected, &issued.invite));
        issued.invite.status = crate::model::UserInviteStatus::Revoked;
        assert!(!super::invite_issue_matches(&input, actor, &issued));
        assert!(super::invite_revoke_matches(&expected, &issued.invite));
        for mismatch in [
            UserInvite {
                id: Uuid::new_v4().to_string(),
                ..issued.invite.clone()
            },
            UserInvite {
                email: "other@example.test".into(),
                ..issued.invite.clone()
            },
            UserInvite {
                role: "editor".into(),
                ..issued.invite.clone()
            },
            UserInvite {
                created_at: "2026-12-11T15:00:00Z".into(),
                ..issued.invite.clone()
            },
            UserInvite {
                expires_at: "2026-12-11T16:40:00Z".into(),
                ..issued.invite.clone()
            },
            UserInvite {
                consumed_at: Some("2026-12-11T16:10:00Z".into()),
                ..issued.invite.clone()
            },
        ] {
            assert!(!super::invite_revoke_matches(&expected, &mismatch));
        }
        issued.invite.revoked_at = Some(String::new());
        assert!(!super::invite_revoke_matches(&expected, &issued.invite));
    }

    #[test]
    fn invite_link_keeps_token_and_tenant_as_separate_query_values() {
        assert_eq!(
            super::invite_link(
                "https://admin.example.test",
                "abc+def",
                "tenant&other=value"
            )
            .as_deref(),
            Some(
                "https://admin.example.test/accept-invite?token=abc%2Bdef&tenant=tenant%26other%3Dvalue"
            ),
        );
        assert!(super::invite_link("https://admin.example.test", "abc", "").is_none());
    }

    #[test]
    fn user_directory_page_size_and_offset_are_bounded() {
        assert_eq!(user_list_page(Some("4294967296")), 1);
        assert_eq!(user_list_page_size(None), 12);
        assert_eq!(user_list_page_size(Some("0")), 12);
        assert_eq!(user_list_page_size(Some("500")), 100);
        assert_eq!(user_list_offset(2, 12), Some(12));
        assert_eq!(user_list_offset(i64::MAX, 100), None);
    }

    #[test]
    fn create_user_input_preserves_the_persisted_role_destination() {
        assert_eq!(
            prepare_create_user_input(
                String::new(),
                "secret".into(),
                String::new(),
                None,
                String::new(),
            ),
            Err(CreateUserInputError::MissingCredentials)
        );

        let input = prepare_create_user_input(
            "user@example.com".into(),
            "secret".into(),
            "Alice".into(),
            Some(crate::model::UserRoleTarget {
                id: uuid::Uuid::from_u128(1),
                slug: "warehouse-supervisor".into(),
            }),
            "active".into(),
        )
        .expect("valid input");
        assert_eq!(input.name.as_deref(), Some("Alice"));
        assert_eq!(
            input.role_target.as_ref().map(|target| target.id),
            Some(uuid::Uuid::from_u128(1))
        );
        assert_eq!(
            input
                .role_target
                .as_ref()
                .map(|target| target.slug.as_str()),
            Some("warehouse-supervisor")
        );
        assert_eq!(input.status.as_deref(), Some("ACTIVE"));
    }

    #[test]
    fn user_name_patch_omits_unchanged_role_and_status_from_the_wire() {
        let original = UserEditFormValues {
            name: "Alice".into(),
            role: "warehouse-supervisor".into(),
            status: "active".into(),
        };
        let patch = prepare_update_user_input(&original, " Alicia ".into(), "ACTIVE".into(), None)
            .expect("name changed");
        assert_eq!(
            serde_json::to_value(patch).unwrap(),
            serde_json::json!({"name": "Alicia"})
        );
    }

    #[test]
    fn user_access_patch_preserves_intent_and_ignores_noop() {
        let original = UserEditFormValues {
            name: "Alice".into(),
            role: "customer".into(),
            status: "active".into(),
        };
        assert_eq!(
            prepare_update_user_input(&original, "Alice".into(), "ACTIVE".into(), None),
            None
        );
        let cleared = prepare_update_user_input(&original, "  ".into(), "ACTIVE".into(), None)
            .expect("explicit name clearing");
        assert_eq!(
            serde_json::to_value(cleared).unwrap(),
            serde_json::json!({"name": ""})
        );
        let role_id = uuid::Uuid::new_v4();
        let target = crate::model::UserRoleTarget {
            id: role_id,
            slug: "warehouse-supervisor".into(),
        };
        let patch =
            prepare_update_user_input(&original, "Alice".into(), "INACTIVE".into(), Some(target))
                .expect("access changed");
        assert_eq!(
            serde_json::to_value(patch).unwrap(),
            serde_json::json!({
                "roleTarget": { "id": role_id, "slug": "warehouse-supervisor" },
                "status": "INACTIVE"
            })
        );
        assert!(
            serde_json::from_value::<UpdateUserInput>(serde_json::json!({"role": "MANAGER"}))
                .is_err()
        );
    }

    #[test]
    fn fixed_login_uses_the_admitted_slug_without_an_entered_value() {
        use rustok_api::context::LoginTenant;
        let fixed = LoginTenant::Fixed {
            slug: "my-site".into(),
        };
        assert_eq!(login_tenant_slug(&fixed, String::new()), "my-site");
        assert_eq!(login_tenant_slug(&fixed, "foreign".into()), "my-site");
        assert_eq!(
            login_tenant_slug(&LoginTenant::Select, "chosen".into()),
            "chosen"
        );
        assert!(
            prepare_login_request(
                login_tenant_slug(&LoginTenant::Select, String::new()),
                "user@example.org".into(),
                "password".into()
            )
            .is_err()
        );
    }

    #[test]
    fn auth_form_requests_trim_identity_fields_and_preserve_passwords() {
        let login = prepare_login_request(
            " demo ".into(),
            " admin@example.com ".into(),
            " password with spaces ".into(),
        )
        .expect("valid login");
        assert_eq!(login.tenant, "demo");
        assert_eq!(login.email, "admin@example.com");
        assert_eq!(login.password, " password with spaces ");

        let generated_password = format!(
            "pw-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        );
        let register = prepare_register_request(
            " demo ".into(),
            " user@example.com ".into(),
            generated_password,
            " Alice ".into(),
        )
        .expect("valid registration");
        assert_eq!(register.name.as_deref(), Some("Alice"));
    }

    #[test]
    fn auth_form_requests_reject_whitespace_only_required_fields() {
        assert_eq!(
            prepare_login_request(" ".into(), "user@example.com".into(), "secret".into()),
            Err(AuthFormInputError::MissingRequiredFields)
        );
        assert_eq!(
            prepare_password_reset_request("demo".into(), "  ".into()),
            Err(AuthFormInputError::MissingRequiredFields)
        );
    }

    #[test]
    fn profile_name_normalization_and_error_classification_are_stable() {
        assert_eq!(prepare_profile_name(" Alice ".into()), "Alice");
        assert_eq!(prepare_profile_name("  ".into()), "");
        assert_eq!(
            classify_auth_transport_error("Unauthorized request"),
            AuthTransportErrorKind::Unauthorized
        );
        assert_eq!(
            classify_auth_transport_error("HTTP 500"),
            AuthTransportErrorKind::Http
        );
        assert_eq!(
            classify_auth_transport_error("Network unavailable"),
            AuthTransportErrorKind::Network
        );
        assert_eq!(
            classify_auth_transport_error("unexpected"),
            AuthTransportErrorKind::Unknown
        );
    }

    #[test]
    fn change_password_request_preserves_credentials_and_requires_auth_and_tenant() {
        assert_eq!(
            prepare_change_password_request(
                Some("token".into()),
                Some("tenant".into()),
                String::new(),
                "new-secret".into(),
            ),
            Err(ChangePasswordInputError::MissingPasswords)
        );
        assert_eq!(
            prepare_change_password_request(
                None,
                Some("tenant".into()),
                "current-secret".into(),
                "new-secret".into(),
            ),
            Err(ChangePasswordInputError::Unauthorized)
        );
        assert_eq!(
            prepare_change_password_request(
                Some("token".into()),
                None,
                "current-secret".into(),
                "new-secret".into(),
            ),
            Err(ChangePasswordInputError::MissingTenant)
        );
        assert_eq!(
            prepare_change_password_request(
                Some("token".into()),
                Some("   ".into()),
                "current-secret".into(),
                "new-secret".into(),
            ),
            Err(ChangePasswordInputError::MissingTenant)
        );

        let request = prepare_change_password_request(
            Some("token".into()),
            Some("  tenant-alpha  ".into()),
            " current secret ".into(),
            " new secret ".into(),
        )
        .expect("valid request");
        assert_eq!(request.tenant, "tenant-alpha");
        assert_eq!(request.current_password, " current secret ");
        assert_eq!(request.new_password, " new secret ");
    }

    #[test]
    fn oauth_app_defaults_follow_app_type_policy() {
        assert_eq!(
            oauth_app_type_defaults("Mobile"),
            OAuthAppTypeDefaults {
                redirect_uris: "com.example.app:/oauth/callback",
                grant_types: "authorization_code\nrefresh_token",
            }
        );
        assert_eq!(
            oauth_app_type_defaults("Service"),
            OAuthAppTypeDefaults {
                redirect_uris: "",
                grant_types: "client_credentials",
            }
        );
    }

    #[test]
    fn manual_third_party_oauth_has_no_loopback_redirect_default() {
        assert!(
            oauth_app_type_defaults("ThirdParty")
                .redirect_uris
                .is_empty()
        );
    }

    #[test]
    fn create_oauth_app_input_normalizes_form_values() {
        let input = prepare_create_oauth_app_input(CreateOAuthAppForm {
            name: " Integration ".into(),
            slug: " com.example.app ".into(),
            description: "  Description  ".into(),
            icon_url: "   ".into(),
            app_type: "Mobile".into(),
            redirect_uris: " myapp://one \n\n myapp://two ".into(),
            scopes: " read \n write ".into(),
            grant_types: " authorization_code ".into(),
            granted_permissions: " catalog:read \n\n orders:read ".into(),
        });

        assert_eq!(input.name, "Integration");
        assert_eq!(input.slug, "com.example.app");
        assert_eq!(input.description.as_deref(), Some("Description"));
        assert_eq!(input.icon_url, None);
        assert_eq!(input.app_type, AppType::Mobile);
        assert_eq!(
            input.redirect_uris,
            Some(vec!["myapp://one".to_string(), "myapp://two".to_string()])
        );
        assert_eq!(input.scopes, vec!["read".to_string(), "write".to_string()]);
        assert_eq!(
            input.granted_permissions,
            vec!["catalog:read".to_string(), "orders:read".to_string()]
        );
    }

    #[test]
    fn update_oauth_app_input_preserves_empty_collections() {
        let input = prepare_update_oauth_app_input(
            " App ".into(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            " client_credentials ".into(),
            " catalog:read ".into(),
        );

        assert_eq!(input.name, "App");
        assert_eq!(input.description, None);
        assert!(input.redirect_uris.is_empty());
        assert!(input.scopes.is_empty());
        assert_eq!(input.grant_types, vec!["client_credentials".to_string()]);
        assert_eq!(input.granted_permissions, vec!["catalog:read".to_string()]);
    }

    #[test]
    fn oauth_app_timestamp_uses_stable_never_fallback() {
        assert_eq!(format_oauth_app_timestamp(None), "Never");
    }

    #[test]
    fn oauth_app_list_item_view_owns_summary_and_capability_fallbacks() {
        let app = crate::model::OAuthApp {
            id: uuid::Uuid::nil(),
            name: "Managed app".into(),
            slug: "managed-app".into(),
            description: Some(String::new()),
            icon_url: None,
            app_type: AppType::FirstParty,
            client_id: uuid::Uuid::nil(),
            redirect_uris: Vec::new(),
            scopes: vec!["read".into(), "write".into()],
            grant_types: Vec::new(),
            granted_permissions: Vec::new(),
            manifest_ref: Some("module.toml".into()),
            auto_created: true,
            managed_by_manifest: true,
            is_active: true,
            can_edit: false,
            can_rotate_secret: false,
            can_revoke: false,
            active_token_count: 0,
            last_used_at: None,
            created_at: Utc::now(),
        };

        let view = oauth_app_list_item_view(app);
        assert_eq!(view.description, None);
        assert_eq!(view.scopes_summary, "read, write");
        assert_eq!(view.grants_summary, "None");
        assert_eq!(view.capability_label, "Managed by config/manifest");
        assert_eq!(view.client_id, uuid::Uuid::nil().to_string());
        assert_eq!(view.last_used_at, "Never");
    }

    #[test]
    fn graphql_user_view_is_shared_by_list_detail_and_edit_surfaces() {
        let view = graphql_user_view(
            GraphqlUser {
                id: "user-1".into(),
                email: "user@example.com".into(),
                name: None,
                role: "ADMIN".into(),
                status: "active".into(),
                created_at: "2026-06-29".into(),
                tenant_name: None,
            },
            "—".into(),
        );

        assert_eq!(view.name, "—");
        assert_eq!(view.tenant_name, "—");
        assert_eq!(view.detail_href, "/users/user-1");
        assert!(view.is_active);
        assert_eq!(view.edit_form.name, "");
        assert_eq!(view.edit_form.role, "ADMIN");
        assert_eq!(view.edit_form.status, "active");
    }

    #[test]
    fn user_grid_columns_localization() {
        let cols_en = user_grid_columns(Some("en"));
        assert_eq!(cols_en[0].title, "Email");
        assert_eq!(cols_en[1].title, "Name");
        assert_eq!(cols_en[2].title, "Role");
        assert_eq!(cols_en[3].title, "Status");

        let cols_ru = user_grid_columns(Some("ru"));
        assert_eq!(cols_ru[0].title, "Эл. почта");
        assert_eq!(cols_ru[1].title, "Имя");
        assert_eq!(cols_ru[2].title, "Роль");
        assert_eq!(cols_ru[3].title, "Статус");
    }

    #[test]
    fn user_directory_exposes_only_server_owned_filters() {
        let columns = user_grid_columns(Some("en"));
        assert!(columns[0].filter_type.is_none());
        assert!(columns[1].filter_type.is_none());
        assert_eq!(user_list_status(" BANNED "), Some("banned"));
        assert_eq!(user_list_status("inactive"), Some("inactive"));
        assert_eq!(user_list_status("active"), Some("active"));
        assert_eq!(user_list_status("pending"), None);
        assert_eq!(user_list_status("disabled"), None);
    }

    #[test]
    fn oauth_app_grid_columns_localization() {
        let cols_en = oauth_app_grid_columns(Some("en"));
        assert_eq!(cols_en[0].title, "App");
        assert_eq!(cols_en[1].title, "Type");
        assert_eq!(cols_en[6].title, "Actions");

        let cols_ru = oauth_app_grid_columns(Some("ru"));
        assert_eq!(cols_ru[0].title, "Приложение");
        assert_eq!(cols_ru[1].title, "Тип");
        assert_eq!(cols_ru[6].title, "Действия");
    }

    #[test]
    fn filter_oauth_apps_by_search_and_type() {
        let app1 = crate::model::OAuthApp {
            id: uuid::Uuid::nil(),
            name: "Mobile Client".into(),
            slug: "mobile-client".into(),
            description: Some("Android and iOS app".into()),
            icon_url: None,
            app_type: AppType::Mobile,
            client_id: uuid::Uuid::nil(),
            redirect_uris: vec![],
            scopes: vec!["read".into()],
            grant_types: vec!["authorization_code".into()],
            granted_permissions: Vec::new(),
            manifest_ref: None,
            auto_created: false,
            managed_by_manifest: false,
            is_active: true,
            can_edit: true,
            can_rotate_secret: true,
            can_revoke: true,
            active_token_count: 5,
            last_used_at: None,
            created_at: Utc::now(),
        };
        let app2 = crate::model::OAuthApp {
            id: uuid::Uuid::new_v4(),
            name: "Third Party ERP".into(),
            slug: "erp-sync".into(),
            description: None,
            icon_url: None,
            app_type: AppType::ThirdParty,
            client_id: uuid::Uuid::new_v4(),
            redirect_uris: vec![],
            scopes: vec!["write".into()],
            grant_types: vec!["client_credentials".into()],
            granted_permissions: Vec::new(),
            manifest_ref: None,
            auto_created: false,
            managed_by_manifest: false,
            is_active: true,
            can_edit: true,
            can_rotate_secret: false,
            can_revoke: true,
            active_token_count: 0,
            last_used_at: None,
            created_at: Utc::now(),
        };
        let item1 = oauth_app_list_item_view(app1);
        let item2 = oauth_app_list_item_view(app2);
        let list = vec![item1.clone(), item2.clone()];

        // Filter by search
        let res = filter_oauth_apps(&list, &ColumnFilters::new(), Some("mobile"));
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].app.name, "Mobile Client");

        // Filter by type
        let mut filters = ColumnFilters::new();
        filters.set("type", FilterValue::Select("ThirdParty".into()));
        let res = filter_oauth_apps(&list, &filters, None);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].app.name, "Third Party ERP");
    }

    #[test]
    fn credential_form_failure_preserves_quota_denial_and_unknown_outcomes() {
        use super::{CredentialFormFailure, credential_form_failure};
        use rustok_auth_ui::model::AuthError;

        for (error, outcome) in [
            (
                AuthError::InvalidCredentials,
                CredentialFormFailure::Rejected,
            ),
            (AuthError::Http(422), CredentialFormFailure::Rejected),
            (AuthError::Http(429), CredentialFormFailure::RateLimited),
            (AuthError::Http(408), CredentialFormFailure::Unconfirmed),
            (AuthError::Http(499), CredentialFormFailure::Unconfirmed),
            (AuthError::Http(503), CredentialFormFailure::Unconfirmed),
            (AuthError::Network, CredentialFormFailure::Unconfirmed),
        ] {
            assert_eq!(credential_form_failure(error), outcome);
        }
    }

    #[test]
    fn confirmation_failure_does_not_confuse_rejection_with_lost_receipt() {
        use super::{ConfirmationFailure, confirmation_failure};
        use rustok_auth_ui::model::AuthError;

        for (error, expected) in [
            (AuthError::Unauthorized, ConfirmationFailure::UnusableToken),
            (AuthError::Http(400), ConfirmationFailure::RejectedInput),
            (AuthError::Http(422), ConfirmationFailure::RejectedInput),
            (AuthError::Http(429), ConfirmationFailure::RateLimited),
            (AuthError::Http(404), ConfirmationFailure::RejectedRequest),
            (AuthError::Http(408), ConfirmationFailure::Unconfirmed),
            (AuthError::Http(499), ConfirmationFailure::Unconfirmed),
            (AuthError::Http(502), ConfirmationFailure::Unconfirmed),
            (AuthError::Network, ConfirmationFailure::Unconfirmed),
        ] {
            assert_eq!(confirmation_failure(error), expected);
        }
    }
}
