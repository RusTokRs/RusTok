use std::collections::BTreeSet;

use rustok_grid::{ColumnAlign, GridColumnDef};

use crate::i18n::t;
use crate::model::{
    RbacAdminBootstrap, RbacGrantReplacement, RbacModulePermissionGroup, RbacRoleDescriptionPatch,
    RbacRoleInfo, RbacRoleTarget, RbacRoleUpdate,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RbacInfoCardViewModel {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RbacPermissionsSectionViewModel {
    pub title: String,
    pub subtitle: String,
    pub count_label: String,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RbacPermissionRowViewModel {
    pub module_slug: String,
    pub permission: String,
    pub inactive: bool,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RbacAdminOverviewViewModel {
    pub info_cards: Vec<RbacInfoCardViewModel>,
    pub granted_permissions: RbacPermissionsSectionViewModel,
    pub roles: Vec<RbacRoleInfo>,
    pub module_permissions: Vec<RbacModulePermissionGroup>,
}

pub fn rbac_role_grid_columns(locale: Option<&str>, include_actions: bool) -> Vec<GridColumnDef> {
    let mut columns = vec![
        GridColumnDef::new("name", t(locale, "rbac.roles.name", "Role"))
            .width(200)
            .align(ColumnAlign::Left),
        GridColumnDef::new("slug", t(locale, "rbac.roles.slug", "Slug"))
            .width(160)
            .align(ColumnAlign::Left),
        GridColumnDef::new("type", t(locale, "rbac.roles.type", "Type"))
            .width(130)
            .align(ColumnAlign::Center),
        GridColumnDef::new(
            "permissions_count",
            t(locale, "rbac.roles.permissions", "Permissions"),
        )
        .width(130)
        .align(ColumnAlign::Center),
        GridColumnDef::new(
            "preview",
            t(locale, "rbac.roles.preview", "Permission List"),
        )
        .width(400)
        .align(ColumnAlign::Left)
        .not_sortable(),
    ];
    if include_actions {
        columns.push(
            GridColumnDef::new("actions", t(locale, "rbac.roles.actions", "Actions"))
                .width(170)
                .align(ColumnAlign::Center)
                .not_sortable(),
        );
    }
    columns
}

/// Parse multiline/comma/semicolon separated editor input without duplicates.
/// The RBAC owner still validates each permission against live actor authority.
pub fn parse_role_permission_text(value: &str) -> Vec<String> {
    value
        .split(['\n', ',', ';'])
        .map(str::trim)
        .filter(|permission| !permission.is_empty())
        .map(ToOwned::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Return every persisted grant for an editor, including dormant grants.
pub fn role_permissions_for_edit(role: &RbacRoleInfo) -> Vec<String> {
    role.permissions
        .iter()
        .chain(&role.inactive_permissions)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Compare with the opened role, not the current role list or default values.
pub fn build_role_update(
    role: &RbacRoleInfo,
    name: &str,
    description: Option<&str>,
    permissions: &[String],
) -> Option<RbacRoleUpdate> {
    let target = RbacRoleTarget {
        slug: role.slug.clone(),
        role_id: role.id.clone()?,
    };
    let current_description = role
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let description = match description {
        value if value == current_description => RbacRoleDescriptionPatch::Keep,
        Some(value) => RbacRoleDescriptionPatch::Set(value.to_owned()),
        None => RbacRoleDescriptionPatch::Clear,
    };
    let grants = (role.slug != "super_admin" && role_permissions_for_edit(role) != permissions)
        .then(|| RbacGrantReplacement {
            permissions: permissions.to_vec(),
            expected_snapshot: role.grant_snapshot.clone(),
        });
    let name = (name != role.display_name.trim()).then(|| name.to_owned());
    let expected_metadata_snapshot = (name.is_some()
        || !matches!(description, RbacRoleDescriptionPatch::Keep))
    .then(|| role.metadata_snapshot.clone());
    Some(RbacRoleUpdate {
        target,
        name,
        expected_metadata_snapshot,
        description,
        grants,
    })
}

/// Bind user intent to a selected role from the current target's owner preview.
pub fn build_role_assignment(
    choices: &[crate::model::AssignableRole],
    selected_role_id: &str,
    user_id: uuid::Uuid,
) -> Option<crate::model::RbacRoleAssignment> {
    let role_id = uuid::Uuid::parse_str(selected_role_id).ok()?;
    if role_id.is_nil() || user_id.is_nil() || !crate::model::AssignableRole::valid_choices(choices)
    {
        return None;
    }
    let role = choices.iter().find(|role| role.id == role_id)?;
    Some(crate::model::RbacRoleAssignment {
        user_id,
        role_id,
        role_slug: role.slug.clone(),
    })
}

pub fn rbac_permission_grid_columns(locale: Option<&str>) -> Vec<GridColumnDef> {
    vec![
        GridColumnDef::new("module", t(locale, "rbac.permissions.module", "Module"))
            .width(150)
            .align(ColumnAlign::Left),
        GridColumnDef::new(
            "permission",
            t(locale, "rbac.permissions.key", "Permission Key"),
        )
        .width(260)
        .align(ColumnAlign::Left),
        GridColumnDef::new(
            "roles",
            t(locale, "rbac.permissions.roles", "Granted to Roles"),
        )
        .width(350)
        .align(ColumnAlign::Left)
        .not_sortable(),
    ]
}

pub fn build_rbac_permission_rows(
    groups: &[RbacModulePermissionGroup],
    roles: &[RbacRoleInfo],
) -> Vec<RbacPermissionRowViewModel> {
    let mut rows = Vec::new();
    for group in groups {
        for perm in &group.permissions {
            let mut matching_roles = Vec::new();
            for role in roles {
                if role.permissions.contains(perm) || role.inactive_permissions.contains(perm) {
                    matching_roles.push(role.display_name.clone());
                }
            }
            rows.push(RbacPermissionRowViewModel {
                module_slug: group.module_slug.clone(),
                permission: perm.clone(),
                inactive: group.inactive_permissions.contains(perm),
                roles: matching_roles,
            });
        }
    }
    rows.sort_by(|a, b| a.permission.cmp(&b.permission));
    rows
}

pub fn filter_rbac_roles(roles: &[RbacRoleInfo], search: &str) -> Vec<RbacRoleInfo> {
    let query = search.trim().to_lowercase();
    if query.is_empty() {
        return roles.to_vec();
    }
    roles
        .iter()
        .filter(|role| {
            role.display_name.to_lowercase().contains(&query)
                || role.slug.to_lowercase().contains(&query)
                || role
                    .permissions
                    .iter()
                    .chain(&role.inactive_permissions)
                    .any(|p| p.to_lowercase().contains(&query))
        })
        .cloned()
        .collect()
}

pub fn filter_rbac_permission_rows(
    rows: &[RbacPermissionRowViewModel],
    search: &str,
    module_filter: Option<&str>,
) -> Vec<RbacPermissionRowViewModel> {
    let query = search.trim().to_lowercase();
    rows.iter()
        .filter(|row| {
            if let Some(m) = module_filter
                && m != "all"
                && !m.is_empty()
                && row.module_slug != m
            {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            row.permission.to_lowercase().contains(&query)
                || row.module_slug.to_lowercase().contains(&query)
                || row.roles.iter().any(|r| r.to_lowercase().contains(&query))
        })
        .cloned()
        .collect()
}

pub fn build_rbac_admin_overview_view_model(
    locale: Option<&str>,
    bootstrap: RbacAdminBootstrap,
) -> RbacAdminOverviewViewModel {
    let permission_count = bootstrap.granted_permissions.len();
    RbacAdminOverviewViewModel {
        info_cards: vec![
            RbacInfoCardViewModel {
                label: t(locale, "rbac.info.tenant", "Tenant"),
                value: bootstrap.tenant_slug,
            },
            RbacInfoCardViewModel {
                label: t(locale, "rbac.info.role", "Role"),
                value: bootstrap.inferred_role,
            },
            RbacInfoCardViewModel {
                label: t(locale, "rbac.info.userId", "User ID"),
                value: bootstrap.current_user_id,
            },
        ],
        granted_permissions: RbacPermissionsSectionViewModel {
            title: t(locale, "rbac.permissions.title", "Granted Permissions"),
            subtitle: t(
                locale,
                "rbac.permissions.subtitle",
                "Live snapshot derived from the current security context.",
            ),
            count_label: crate::i18n::format(
                locale,
                "rbac.permissions.count",
                Some(&rustok_ui_i18n::fluent_args!("count" => permission_count)),
                &format!("{permission_count} permissions"),
            ),
            permissions: bootstrap.granted_permissions,
        },
        roles: bootstrap.roles,
        module_permissions: bootstrap.module_permissions,
    }
}

pub fn format_rbac_admin_bootstrap_error(
    locale: Option<&str>,
    error: impl std::fmt::Display,
) -> String {
    format!(
        "{}: {error}",
        t(
            locale,
            "rbac.error.loadBootstrap",
            "Failed to load RBAC bootstrap"
        )
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn role_assignment_requires_the_selected_role_in_the_current_preview() {
        let current = uuid::Uuid::from_u128(1);
        let stale = uuid::Uuid::from_u128(2);
        let user = uuid::Uuid::from_u128(3);
        let choices = [crate::model::AssignableRole {
            id: current,
            slug: "tenant-editor".into(),
            display_name: "Editor".into(),
        }];
        assert!(super::build_role_assignment(&choices, &stale.to_string(), user).is_none());
        assert!(
            super::build_role_assignment(&choices, &current.to_string(), uuid::Uuid::nil())
                .is_none()
        );
        let selected = super::build_role_assignment(&choices, &current.to_string(), user).unwrap();
        assert_eq!(selected.role_id, current);
        assert_eq!(selected.user_id, user);
        assert_eq!(selected.role_slug, "tenant-editor");
    }

    #[test]
    fn role_assignment_choices_reject_ambiguous_and_invalid_rows() {
        use crate::model::AssignableRole;
        let role = AssignableRole {
            id: uuid::Uuid::from_u128(1),
            slug: "editor".into(),
            display_name: "Editor".into(),
        };
        assert!(AssignableRole::validate_choices(vec![]).unwrap().is_empty());
        assert!(AssignableRole::validate_choices(vec![role.clone()]).is_ok());
        for bad in [
            AssignableRole {
                slug: "other".into(),
                ..role.clone()
            },
            AssignableRole {
                id: uuid::Uuid::from_u128(2),
                ..role.clone()
            },
        ] {
            let choices = vec![role.clone(), bad];
            assert!(AssignableRole::validate_choices(choices.clone()).is_err());
            assert!(
                super::build_role_assignment(
                    &choices,
                    &role.id.to_string(),
                    uuid::Uuid::from_u128(3)
                )
                .is_none()
            );
        }
        assert!(
            AssignableRole::validate_choices(vec![AssignableRole {
                id: uuid::Uuid::nil(),
                ..role
            }])
            .is_err()
        );
    }

    use super::*;

    fn without_bidi_isolates(value: &str) -> String {
        value.replace(['\u{2068}', '\u{2069}'], "")
    }

    #[test]
    fn role_permission_text_parser_trims_splits_and_deduplicates() {
        assert_eq!(
            parse_role_permission_text(
                " users:read,\nproducts:update ; users:read \n\norders:read "
            ),
            vec![
                "orders:read".to_string(),
                "products:update".to_string(),
                "users:read".to_string(),
            ]
        );
    }

    #[test]
    fn overview_view_model_formats_bootstrap_without_framework_runtime() {
        let view_model = build_rbac_admin_overview_view_model(
            Some("en"),
            RbacAdminBootstrap {
                write_capabilities: Default::default(),
                mutation_scope: None,
                role_assignment_history_allowed: false,
                tenant_slug: "acme".to_string(),
                current_user_id: "user-1".to_string(),
                inferred_role: "Admin".to_string(),
                granted_permissions: vec!["catalog.read".to_string(), "rbac.manage".to_string()],
                module_permissions: vec![RbacModulePermissionGroup {
                    module_slug: "catalog".to_string(),
                    permissions: vec!["catalog.read".to_string()],
                    inactive_permissions: Vec::new(),
                }],
                roles: vec![RbacRoleInfo {
                    id: None,
                    grant_snapshot: "fixture:0".to_string(),
                    metadata_snapshot: "fixture-metadata".to_string(),
                    slug: "admin".to_string(),
                    display_name: "Admin".to_string(),
                    description: None,
                    is_system: true,
                    permissions: vec!["settings:read".to_string()],
                    inactive_permissions: Vec::new(),
                }],
            },
        );

        assert_eq!(view_model.info_cards.len(), 3);
        assert_eq!(view_model.info_cards[0].value, "acme");
        assert_eq!(view_model.info_cards[1].value, "Admin");
        assert_eq!(
            without_bidi_isolates(&view_model.granted_permissions.count_label),
            "2 permissions"
        );
        assert_eq!(view_model.granted_permissions.permissions.len(), 2);
        assert_eq!(view_model.module_permissions[0].module_slug, "catalog");
        assert_eq!(view_model.roles[0].slug, "admin");
    }

    #[test]
    fn overview_view_model_pluralizes_russian_permission_counts() {
        let make_bootstrap = |count: usize| RbacAdminBootstrap {
            write_capabilities: Default::default(),
            mutation_scope: None,
            role_assignment_history_allowed: false,
            tenant_slug: "acme".to_string(),
            current_user_id: "user-1".to_string(),
            inferred_role: "Admin".to_string(),
            granted_permissions: (0..count).map(|i| format!("perm.{i}")).collect(),
            module_permissions: vec![],
            roles: vec![],
        };

        let vm1 = build_rbac_admin_overview_view_model(Some("ru"), make_bootstrap(1));
        assert_eq!(
            without_bidi_isolates(&vm1.granted_permissions.count_label),
            "1 право"
        );

        let vm2 = build_rbac_admin_overview_view_model(Some("ru"), make_bootstrap(2));
        assert_eq!(
            without_bidi_isolates(&vm2.granted_permissions.count_label),
            "2 права"
        );

        let vm5 = build_rbac_admin_overview_view_model(Some("ru"), make_bootstrap(5));
        assert_eq!(
            without_bidi_isolates(&vm5.granted_permissions.count_label),
            "5 прав"
        );
    }

    #[test]
    fn bootstrap_error_formats_localized_messages() {
        let en_err = format_rbac_admin_bootstrap_error(Some("en"), "forbidden");
        assert_eq!(en_err, "Failed to load RBAC bootstrap: forbidden");

        let ru_err = format_rbac_admin_bootstrap_error(Some("ru"), "отказано в доступе");
        assert_eq!(
            ru_err,
            "Не удалось загрузить RBAC bootstrap: отказано в доступе"
        );
    }

    #[test]
    fn role_editor_selection_includes_dormant_grants_without_duplicates() {
        let role = RbacRoleInfo {
            id: None,
            grant_snapshot: "fixture:0".to_string(),
            metadata_snapshot: "fixture-metadata".to_string(),
            slug: "editor".to_string(),
            display_name: "Editor".to_string(),
            description: None,
            is_system: false,
            permissions: vec!["catalog:read".to_string(), "users:read".to_string()],
            inactive_permissions: vec!["posts:read".to_string(), "users:read".to_string()],
        };

        assert_eq!(
            role_permissions_for_edit(&role),
            vec![
                "catalog:read".to_string(),
                "posts:read".to_string(),
                "users:read".to_string(),
            ]
        );
    }

    #[test]
    fn filter_rbac_roles_by_name_and_permission() {
        let roles = vec![
            RbacRoleInfo {
                id: None,
                grant_snapshot: "fixture:0".to_string(),
                metadata_snapshot: "fixture-metadata".to_string(),
                slug: "admin".to_string(),
                display_name: "Admin".to_string(),
                description: None,
                is_system: true,
                permissions: vec!["settings:read".to_string(), "users:create".to_string()],
                inactive_permissions: Vec::new(),
            },
            RbacRoleInfo {
                id: None,
                grant_snapshot: "fixture:0".to_string(),
                metadata_snapshot: "fixture-metadata".to_string(),
                slug: "customer".to_string(),
                display_name: "Customer".to_string(),
                description: None,
                is_system: true,
                permissions: vec!["catalog:read".to_string()],
                inactive_permissions: vec!["legacy:read".to_string()],
            },
        ];

        assert_eq!(filter_rbac_roles(&roles, "admin").len(), 1);
        assert_eq!(filter_rbac_roles(&roles, "settings").len(), 1);
        assert_eq!(filter_rbac_roles(&roles, "legacy:read").len(), 1);
        assert_eq!(filter_rbac_roles(&roles, "nonexistent").len(), 0);
        assert_eq!(filter_rbac_roles(&roles, "").len(), 2);
    }

    #[test]
    fn build_and_filter_permission_rows() {
        let groups = vec![
            RbacModulePermissionGroup {
                module_slug: "users".to_string(),
                permissions: vec!["users:create".to_string(), "users:read".to_string()],
                inactive_permissions: vec!["users:create".to_string()],
            },
            RbacModulePermissionGroup {
                module_slug: "catalog".to_string(),
                permissions: vec!["catalog:read".to_string()],
                inactive_permissions: Vec::new(),
            },
        ];
        let roles = vec![RbacRoleInfo {
            id: None,
            grant_snapshot: "fixture:0".to_string(),
            metadata_snapshot: "fixture-metadata".to_string(),
            slug: "admin".to_string(),
            display_name: "Admin".to_string(),
            description: None,
            is_system: true,
            permissions: vec!["catalog:read".to_string()],
            inactive_permissions: vec!["users:create".to_string()],
        }];

        let rows = build_rbac_permission_rows(&groups, &roles);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].permission, "catalog:read");
        assert_eq!(rows[0].roles, vec!["Admin".to_string()]);
        let dormant = rows
            .iter()
            .find(|row| row.permission == "users:create")
            .unwrap();
        assert!(dormant.inactive);
        assert_eq!(dormant.roles, vec!["Admin".to_string()]);

        let filtered_mod = filter_rbac_permission_rows(&rows, "", Some("users"));
        assert_eq!(filtered_mod.len(), 2);

        let filtered_search = filter_rbac_permission_rows(&rows, "create", None);
        assert_eq!(filtered_search.len(), 1);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InvalidHistoryUuid;

pub(crate) fn parse_history_uuid(value: &str) -> Result<Option<uuid::Uuid>, InvalidHistoryUuid> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() != 36 {
        return Err(InvalidHistoryUuid);
    }
    uuid::Uuid::parse_str(value)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string().eq_ignore_ascii_case(value))
        .map(Some)
        .ok_or(InvalidHistoryUuid)
}

#[cfg(test)]
#[test]
fn role_history_filter_distinguishes_clear_from_invalid_uuid() {
    let id = uuid::Uuid::new_v4();
    assert_eq!(parse_history_uuid(" "), Ok(None));
    assert_eq!(
        parse_history_uuid(&format!(" {} ", id.to_string().to_uppercase())),
        Ok(Some(id))
    );
    assert_eq!(parse_history_uuid("bad uuid"), Err(InvalidHistoryUuid));
    assert_eq!(
        parse_history_uuid(&id.simple().to_string()),
        Err(InvalidHistoryUuid)
    );
    assert_eq!(
        parse_history_uuid(&uuid::Uuid::nil().to_string()),
        Err(InvalidHistoryUuid)
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InvalidHistoryFilters {
    User,
    Actor,
    Dates,
}

pub(crate) fn parse_history_filters(
    user: &str,
    actor: &str,
    from: &str,
    through: &str,
) -> Result<crate::model::RoleAssignmentHistoryFilters, InvalidHistoryFilters> {
    use chrono::{Datelike, NaiveDate};

    let user_id = parse_history_uuid(user).map_err(|_| InvalidHistoryFilters::User)?;
    let actor_id = parse_history_uuid(actor).map_err(|_| InvalidHistoryFilters::Actor)?;
    let date = |draft: &str| {
        if draft.is_empty() {
            return Ok(None);
        }
        let day = NaiveDate::parse_from_str(draft, "%Y-%m-%d")
            .map_err(|_| InvalidHistoryFilters::Dates)?;
        if !(1..=9999).contains(&day.year()) || day.format("%Y-%m-%d").to_string() != draft {
            return Err(InvalidHistoryFilters::Dates);
        }
        Ok(Some(day))
    };
    let occurred_from = date(from)?;
    let occurred_through = date(through)?;
    if occurred_from
        .zip(occurred_through)
        .is_some_and(|(from, through)| from > through)
    {
        return Err(InvalidHistoryFilters::Dates);
    }
    Ok(crate::model::RoleAssignmentHistoryFilters {
        user_id,
        actor_id,
        occurred_from,
        occurred_through,
    })
}

#[cfg(test)]
#[test]
fn role_history_dates_preserve_open_and_inclusive_bounds() {
    let exact = parse_history_filters("", "", "2024-02-29", "2024-02-29").unwrap();
    assert_eq!(exact.occurred_from, exact.occurred_through);
    assert!(!exact.is_empty());
    let actor = uuid::Uuid::new_v4();
    let actor_only = parse_history_filters("", &actor.to_string(), "", "").unwrap();
    assert_eq!(actor_only.actor_id, Some(actor));
    assert_eq!(actor_only.user_id, None);
    assert!(!actor_only.is_empty());
    assert_eq!(
        parse_history_filters("", &uuid::Uuid::nil().to_string(), "", ""),
        Err(InvalidHistoryFilters::Actor)
    );
    let until = parse_history_filters("", "", "", "2024-02-29").unwrap();
    assert_eq!(until.occurred_from, None);
    assert!(until.occurred_through.is_some());
    for (from, through) in [
        ("2025-02-29", ""),
        ("0000-01-01", ""),
        ("2024-2-29", ""),
        ("2024-03-01", "2024-02-29"),
    ] {
        assert_eq!(
            parse_history_filters("", "", from, through),
            Err(InvalidHistoryFilters::Dates)
        );
    }
}
