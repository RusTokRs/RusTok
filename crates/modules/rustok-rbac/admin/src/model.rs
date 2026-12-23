use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RbacAdminBootstrap {
    pub tenant_slug: String,
    pub current_user_id: String,
    pub inferred_role: String,
    pub granted_permissions: Vec<String>,
    pub module_permissions: Vec<RbacModulePermissionGroup>,
    pub roles: Vec<RbacRoleInfo>,
    pub write_capabilities: RbacWriteCapabilities,
    pub mutation_scope: Option<RbacMutationScope>,
    pub role_assignment_history_allowed: bool,
}

impl RbacAdminBootstrap {
    pub(crate) fn validate_catalog(self) -> Result<Self, String> {
        use std::collections::HashSet;
        let mut ids = HashSet::new();
        let mut slugs = HashSet::new();
        for role in &self.roles {
            if !role
                .validated_persisted_id()
                .is_some_and(|id| ids.insert(id))
                || !slugs.insert(role.slug.as_str())
            {
                return Err("Invalid RBAC role catalog".into());
            }
        }
        let mut modules = HashSet::new();
        let mut permission_keys = HashSet::new();
        for group in &self.module_permissions {
            if group.module_slug.trim().is_empty()
                || !modules.insert(group.module_slug.as_str())
                || !valid_permission_sets(&group.permissions, &group.inactive_permissions)
                || !group
                    .permissions
                    .iter()
                    .all(|key| permission_keys.insert(key))
            {
                return Err("Invalid RBAC permission catalog".into());
            }
        }
        Ok(self)
    }

    pub(crate) fn matches_catalog_scope(
        &self,
        scope: &RbacMutationScope,
        tenant_slug: &str,
    ) -> bool {
        !tenant_slug.is_empty()
            && self.tenant_slug == tenant_slug
            && self.mutation_scope.as_ref() == Some(scope)
    }
}

fn valid_permission_sets(permissions: &[String], inactive: &[String]) -> bool {
    use std::collections::HashSet;
    let grants: HashSet<_> = permissions.iter().collect();
    let dormant: HashSet<_> = inactive.iter().collect();
    grants.len() == permissions.len()
        && dormant.len() == inactive.len()
        && grants.iter().all(|key| !key.trim().is_empty())
        && dormant.is_subset(&grants)
}

#[cfg(test)]
#[test]
fn role_catalog_recovery_checks_snapshot_integrity_and_original_scope() {
    let tenant = Uuid::new_v4();
    let session = Uuid::new_v4();
    let native = RbacMutationScope::Native {
        tenant_id: tenant,
        session_id: session,
    };
    let data = RbacAdminBootstrap {
        tenant_slug: "original".into(),
        current_user_id: String::new(),
        inferred_role: String::new(),
        granted_permissions: vec![],
        module_permissions: vec![],
        roles: vec![],
        write_capabilities: Default::default(),
        mutation_scope: Some(native.clone()),
        role_assignment_history_allowed: false,
    };
    assert!(data.clone().validate_catalog().is_ok());
    let sample = RbacRoleInfo {
        id: Some(Uuid::new_v4().to_string()),
        slug: "support".into(),
        display_name: "Support".into(),
        description: None,
        is_system: false,
        grant_snapshot: "grants".into(),
        metadata_snapshot: "metadata".into(),
        permissions: vec!["users:read".into()],
        inactive_permissions: vec![],
    };
    let mut catalog = data.clone();
    catalog.roles.push(sample.clone());
    assert!(catalog.clone().validate_catalog().is_ok());
    catalog.roles.push(sample.clone());
    assert!(catalog.clone().validate_catalog().is_err());
    catalog.roles.pop().unwrap();
    catalog.roles[0]
        .inactive_permissions
        .push("settings:read".into());
    assert!(catalog.clone().validate_catalog().is_err());
    catalog.roles[0] = sample;
    catalog.roles[0].metadata_snapshot = " ".into();
    assert!(catalog.validate_catalog().is_err());

    let group = RbacModulePermissionGroup {
        module_slug: "users".into(),
        permissions: vec!["users:read".into()],
        inactive_permissions: vec![],
    };
    let mut catalog = data.clone();
    catalog.module_permissions.push(group.clone());
    assert!(catalog.clone().validate_catalog().is_ok());
    catalog.module_permissions.push(RbacModulePermissionGroup {
        module_slug: "other".into(),
        ..group
    });
    assert!(catalog.validate_catalog().is_err());

    assert!(data.matches_catalog_scope(&native, "original"));
    assert!(!data.matches_catalog_scope(&native, "other"));
    for other in [
        RbacMutationScope::Native {
            tenant_id: Uuid::new_v4(),
            session_id: session,
        },
        RbacMutationScope::Native {
            tenant_id: tenant,
            session_id: Uuid::new_v4(),
        },
        RbacMutationScope::Graphql {
            tenant_slug: Some("original".into()),
            session_id: session,
        },
    ] {
        assert!(!data.matches_catalog_scope(&other, "original"));
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbacWriteCapabilities {
    pub manage_role_definitions: bool,
    pub assign_user_roles: bool,
}

/// Carries the observed tenant/session boundary, never a credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RbacMutationScope {
    Native {
        tenant_id: Uuid,
        session_id: Uuid,
    },
    Graphql {
        tenant_slug: Option<String>,
        session_id: Uuid,
    },
}

pub const MUTATION_SCOPE_CHANGED: &str = "Reload RBAC before changing roles in the current session";

impl RbacMutationScope {
    pub(crate) fn matches_browser_session(&self, session: Option<Uuid>) -> bool {
        let session_id = match self {
            Self::Native { session_id, .. } | Self::Graphql { session_id, .. } => *session_id,
        };
        !session_id.is_nil() && session == Some(session_id)
    }

    #[cfg(any(feature = "ssr", test))]
    pub fn matches_native(&self, tenant_id: Uuid, session_id: Uuid) -> bool {
        !tenant_id.is_nil()
            && !session_id.is_nil()
            && matches!(
                self,
                Self::Native { tenant_id: expected_tenant, session_id: expected_session }
                    if *expected_tenant == tenant_id && *expected_session == session_id
            )
    }

    pub fn matches_graphql(&self, tenant_slug: Option<&str>, session_id: Option<Uuid>) -> bool {
        matches!(
            self,
            Self::Graphql { tenant_slug: expected_tenant, session_id: expected_session }
                if !expected_session.is_nil()
                    && expected_tenant.as_deref() == tenant_slug
                    && Some(*expected_session) == session_id
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RbacRoleCreation {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignableRole {
    pub id: Uuid,
    pub slug: String,
    pub display_name: String,
}

impl AssignableRole {
    pub(crate) fn valid_choices(choices: &[Self]) -> bool {
        let mut ids = std::collections::HashSet::new();
        let mut slugs = std::collections::HashSet::new();
        choices.iter().all(|role| {
            !role.id.is_nil()
                && !role.slug.is_empty()
                && role.slug == role.slug.trim()
                && !role.display_name.trim().is_empty()
                && ids.insert(role.id)
                && slugs.insert(role.slug.as_str())
        })
    }

    pub(crate) fn validate_choices(choices: Vec<Self>) -> Result<Vec<Self>, &'static str> {
        if Self::valid_choices(&choices) {
            Ok(choices)
        } else {
            Err("Invalid assignment role choices")
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbacRoleAssignment {
    pub user_id: Uuid,
    pub role_id: Uuid,
    pub role_slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacModulePermissionGroup {
    pub module_slug: String,
    pub permissions: Vec<String>,
    pub inactive_permissions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbacRoleInfo {
    #[serde(default)]
    pub id: Option<String>,
    pub grant_snapshot: String,
    pub metadata_snapshot: String,
    pub slug: String,
    pub display_name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub is_system: bool,
    pub permissions: Vec<String>,
    pub inactive_permissions: Vec<String>,
}

impl RbacRoleInfo {
    /// Both catalog rows and write receipts must carry a complete role
    /// snapshot. Snapshot tokens remain opaque to the client.
    fn validated_persisted_id(&self) -> Option<Uuid> {
        let raw = self.id.as_deref()?;
        let id = Uuid::parse_str(raw).ok()?;
        (!id.is_nil()
            && id.hyphenated().to_string().eq_ignore_ascii_case(raw)
            && !self.slug.trim().is_empty()
            && !self.grant_snapshot.trim().is_empty()
            && !self.metadata_snapshot.trim().is_empty()
            && valid_permission_sets(&self.permissions, &self.inactive_permissions))
        .then_some(id)
    }

    /// Creation has no known UUID yet, but must return a persisted identity
    /// and both snapshots for the requested role before it enters the editor.
    pub(crate) fn confirm_creation(self, requested_slug: &str) -> Result<Self, String> {
        if self.slug == requested_slug.trim().to_lowercase()
            && !self.is_system
            && self.validated_persisted_id().is_some()
        {
            Ok(self)
        } else {
            Err("Role creation was not confirmed for the requested slug".to_string())
        }
    }
}

/// Compare the owner-canonical permissions rather than transport order or
/// textual aliases. A syntactically valid role may still be a stale receipt.
fn confirm_requested_grants(role: &RbacRoleInfo, requested: &[String]) -> Result<(), String> {
    let expected = requested
        .iter()
        .map(|value| {
            value
                .parse::<rustok_api::Permission>()
                .map(|permission| permission.to_string())
        })
        .collect::<Result<std::collections::BTreeSet<_>, _>>()
        .map_err(|_| "Role grant replacement was not confirmed".to_string())?;
    let observed = role
        .permissions
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if observed != expected {
        return Err("Role grant replacement was not confirmed".to_string());
    }
    Ok(())
}

impl RbacRoleCreation {
    pub(crate) fn confirm_receipt(&self, role: RbacRoleInfo) -> Result<RbacRoleInfo, String> {
        let role = role.confirm_creation(&self.slug)?;
        confirm_requested_grants(&role, &self.permissions)?;
        Ok(role)
    }
}

/// A complete grant replacement from the role version opened by the operator.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RbacGrantReplacement {
    pub permissions: Vec<String>,
    pub expected_snapshot: String,
}

/// Persisted role identity captured by an editor or deletion confirmation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbacRoleTarget {
    pub slug: String,
    pub role_id: String,
}

impl RbacRoleTarget {
    pub fn matches(&self, role_id: &str, slug: &str) -> bool {
        role_id.eq_ignore_ascii_case(&self.role_id) && slug.eq_ignore_ascii_case(self.slug.trim())
    }

    pub fn confirm_update(&self, role: RbacRoleInfo) -> Result<RbacRoleInfo, String> {
        if role
            .validated_persisted_id()
            .is_some_and(|id| self.matches(&id.to_string(), &role.slug))
        {
            Ok(role)
        } else {
            Err("Role update was not confirmed for the requested identity".to_string())
        }
    }
}

/// The displayed role version captured when a deletion is requested.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RbacRoleDeletion {
    #[serde(flatten)]
    pub target: RbacRoleTarget,
    pub expected_grant_snapshot: String,
    pub expected_metadata_snapshot: String,
}

impl RbacRoleDeletion {
    pub fn from_role(role: RbacRoleInfo) -> Option<Self> {
        if role.slug == "super_admin" {
            return None;
        }
        Some(Self {
            target: RbacRoleTarget {
                slug: role.slug,
                role_id: role.id?,
            },
            expected_grant_snapshot: role.grant_snapshot,
            expected_metadata_snapshot: role.metadata_snapshot,
        })
    }
}

/// Description edits distinguish keeping the stored value from clearing it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RbacRoleDescriptionPatch {
    Keep,
    Clear,
    Set(String),
}

/// Only fields changed from the opened editor snapshot are sent to the owner.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RbacRoleUpdate {
    pub target: RbacRoleTarget,
    pub name: Option<String>,
    pub description: RbacRoleDescriptionPatch,
    pub expected_metadata_snapshot: Option<String>,
    pub grants: Option<RbacGrantReplacement>,
}

impl RbacRoleUpdate {
    pub(crate) fn confirm_receipt(&self, role: RbacRoleInfo) -> Result<RbacRoleInfo, String> {
        let role = self.target.confirm_update(role)?;
        if let Some(grants) = &self.grants {
            confirm_requested_grants(&role, &grants.permissions)?;
        }
        Ok(role)
    }

    pub fn has_changes(&self) -> bool {
        self.name.is_some()
            || !matches!(self.description, RbacRoleDescriptionPatch::Keep)
            || self.grants.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleAssignmentHistoryPage {
    pub items: Vec<RoleAssignmentHistoryEntry>,
    pub next_after: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleAssignmentHistoryFilters {
    pub user_id: Option<Uuid>,
    pub actor_id: Option<Uuid>,
    pub occurred_from: Option<chrono::NaiveDate>,
    pub occurred_through: Option<chrono::NaiveDate>,
}

impl RoleAssignmentHistoryFilters {
    pub(crate) fn is_empty(self) -> bool {
        self.user_id.is_none()
            && self.actor_id.is_none()
            && self.occurred_from.is_none()
            && self.occurred_through.is_none()
    }

    // Tenant, optional user, actor and date segments, and at most 28 base64 bytes.
    fn cursor_max_len(self) -> usize {
        65 + usize::from(self.user_id.is_some()) * 37
            + usize::from(self.actor_id.is_some()) * 43
            + usize::from(self.occurred_from.is_some() || self.occurred_through.is_some()) * 28
    }
}

impl RoleAssignmentHistoryPage {
    pub(crate) fn matches_request(
        &self,
        filters: RoleAssignmentHistoryFilters,
        after: Option<&str>,
    ) -> bool {
        let mut seen = std::collections::HashSet::new();
        self.items.len() <= 20
            && self.items.iter().all(|entry| {
                !entry.cursor.is_empty()
                    && entry.cursor.len() <= filters.cursor_max_len()
                    && Some(entry.cursor.as_str()) != after
                    && seen.insert(entry.cursor.as_str())
                    && !entry.actor_id.is_nil()
                    && !entry.user_id.is_nil()
                    && filters
                        .user_id
                        .is_none_or(|expected| entry.user_id == expected)
                    && filters
                        .actor_id
                        .is_none_or(|expected| entry.actor_id == expected)
                    && chrono::DateTime::parse_from_rfc3339(&entry.occurred_at).is_ok_and(|time| {
                        let day = time.to_utc().date_naive();
                        filters.occurred_from.is_none_or(|from| day >= from)
                            && filters
                                .occurred_through
                                .is_none_or(|through| day <= through)
                    })
                    && !entry.assigned_role.id.is_nil()
                    && entry
                        .previous_roles
                        .iter()
                        .all(|role| !role.id.is_nil() && !role.slug.is_empty())
                    && !entry.assigned_role.slug.is_empty()
            })
            && self.next_after.as_ref().is_none_or(|cursor| {
                self.items.len() == 20
                    && self
                        .items
                        .last()
                        .is_some_and(|entry| &entry.cursor == cursor)
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleAssignmentHistoryEntry {
    pub cursor: String,
    pub actor_id: Uuid,
    pub user_id: Uuid,
    pub occurred_at: String,
    pub previous_roles: Vec<HistoricalRole>,
    pub assigned_role: HistoricalRole,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoricalRole {
    pub id: Uuid,
    pub slug: String,
}
