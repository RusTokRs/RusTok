//! Trusted admin admission for Product category images. Product owns the
//! storefront category; Taxonomy owns its presentation and revision.

use std::time::Duration;

use rustok_api::{Action, Resource};
use rustok_api::{
    AuthPrincipalKind, HostRuntimeContext, Permission, PortActor, PortContext, PortError,
    TenantLocale, has_any_effective_permission, module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_core::{PermissionScope, SecurityContext};
use uuid::Uuid;

use crate::{
    ProductCatalogCommandProfile, ProductCatalogCommandRuntime, ProductCatalogReadProfile,
    ProductCatalogReadRuntime, media_presentation::MediaPublicImageProvider,
    ports::SharedProductTaxonomyPort,
};

pub struct CategoryImageScope {
    pub tenant_id: Uuid,
    pub security: SecurityContext,
    pub media: Option<(MediaPublicImageProvider, PortContext)>,
}

use async_trait::async_trait;
pub use rustok_product_ports::{
    CategoryImageAdminContext, CategoryImageSnapshot, CategoryImageWrite,
    ProductCategoryImageAdminPort, category_image_unavailable, parse_category_image_revision,
};
use std::sync::Arc;

struct SelectedCategoryImageAdmin {
    owner: SharedProductTaxonomyPort,
    policy: SharedModuleEffectivePolicyReader,
    media: Option<MediaPublicImageProvider>,
}

/// Compose the capability only after host extension admission and policy/Media
/// registration are finalized. Absence is authoritative, not a factory fallback.
pub fn attach_product_category_image_admin_port(host: HostRuntimeContext) -> HostRuntimeContext {
    let port = selected_category_image_admin_port(&host);
    host.with_shared_value(port)
}

fn selected_category_image_admin_port(
    host: &HostRuntimeContext,
) -> Option<Arc<dyn ProductCategoryImageAdminPort>> {
    host.shared_get::<Option<Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
        .flatten()?;
    let read = host.shared_get::<ProductCatalogReadRuntime>()?;
    let write = host.shared_get::<ProductCatalogCommandRuntime>()?;
    if read.profile() != ProductCatalogReadProfile::EmbeddedNative
        || write.profile() != ProductCatalogCommandProfile::EmbeddedNative
    {
        return None;
    }
    let owner = write.selected_native_taxonomy_port()?;
    let policy = host.shared_get::<SharedModuleEffectivePolicyReader>()?;
    Some(Arc::new(SelectedCategoryImageAdmin {
        owner,
        policy,
        media: host.shared_get::<MediaPublicImageProvider>(),
    }))
}

#[async_trait]
impl ProductCategoryImageAdminPort for SelectedCategoryImageAdmin {
    async fn read_category_image(
        &self,
        context: CategoryImageAdminContext,
        category_id: Uuid,
    ) -> Result<CategoryImageSnapshot, PortError> {
        let scope = self
            .admit_category_image(context, category_id, None)
            .await?;
        self.owner.read_category_image(scope, category_id).await
    }

    async fn write_category_image(
        &self,
        context: CategoryImageAdminContext,
        category_id: Uuid,
        mutation: CategoryImageWrite,
    ) -> Result<CategoryImageSnapshot, PortError> {
        let scope = self
            .admit_category_image(context, category_id, Some(mutation))
            .await?;
        self.owner
            .write_category_image(scope, category_id, mutation)
            .await
    }
}

impl SelectedCategoryImageAdmin {
    async fn admit_category_image(
        &self,
        context: CategoryImageAdminContext,
        category_id: Uuid,
        mutation: Option<CategoryImageWrite>,
    ) -> Result<CategoryImageScope, PortError> {
        let principal = AuthPrincipalKind::from_authenticated_facts(
            &context.grant_type,
            context.client_id,
            context.session_id,
        );
        if context.tenant_id.is_nil()
            || context.authenticated_tenant_id != context.tenant_id
            || context.actor_id.is_nil()
            || principal != Some(AuthPrincipalKind::DirectUser)
            || !has_any_effective_permission(&context.permissions, &[Permission::PRODUCTS_MANAGE])
        {
            return Err(PortError::forbidden(
                "product.category_image_access_denied",
                "Category image access requires a signed-in Product administrator",
            ));
        }
        if category_id.is_nil() {
            return Err(PortError::validation(
                "product.category_image_category_invalid",
                "Category is required",
            ));
        }
        let security =
            SecurityContext::from_permission_snapshot(Some(context.actor_id), &context.permissions);
        let action = if mutation.is_some() {
            Action::Update
        } else {
            Action::Read
        };
        if security.get_scope(Resource::Taxonomy, action) != PermissionScope::All {
            return Err(PortError::forbidden(
                "product.category_image_access_denied",
                "Taxonomy permission is required",
            ));
        }
        if mutation.is_some_and(|write| write.expected_revision < 0) {
            return Err(PortError::validation(
                "product.category_image_revision_invalid",
                "A valid presentation revision is required",
            ));
        }
        let needs_media = mutation.is_some_and(|write| write.image_media_id.is_some());
        if needs_media
            && !has_any_effective_permission(&context.permissions, &[Permission::MEDIA_READ])
        {
            return Err(PortError::forbidden(
                "product.category_image_access_denied",
                "Media read permission is required",
            ));
        }
        let policy = self
            .policy
            .0
            .resolve(context.tenant_id)
            .await
            .map_err(|_| category_image_unavailable())?;
        let module_enabled = |slug| {
            policy
                .decisions
                .iter()
                .any(|row| row.module_slug == slug && row.enabled)
        };
        if !module_enabled("product")
            || !module_enabled("taxonomy")
            || (needs_media && !module_enabled("media"))
        {
            return Err(category_image_unavailable());
        }

        let locale = TenantLocale::new(&context.locale).map_err(|_| {
            PortError::validation(
                "product.category_image_locale_invalid",
                "Invalid catalog locale",
            )
        })?;
        let media = if needs_media {
            let provider = self.media.clone().ok_or_else(category_image_unavailable)?;
            let context = PortContext::new(
                context.tenant_id.to_string(),
                PortActor::user(context.actor_id.to_string()),
                locale.into_inner(),
                format!("write_product_category_image:{}", Uuid::new_v4()),
            )
            .with_deadline(Duration::from_secs(2));
            Some((provider, context))
        } else {
            None
        };
        Ok(CategoryImageScope {
            tenant_id: context.tenant_id,
            security,
            media,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::NoopProductTaxonomyPort;
    use rustok_api::module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
    };

    struct DenyPolicyBeforeAdmission;
    #[async_trait]
    impl ModuleEffectivePolicyReader for DenyPolicyBeforeAdmission {
        async fn resolve(
            &self,
            _: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            panic!(
                "untrusted category image request must be refused before consulting owner policy"
            )
        }
    }

    fn direct_admin() -> CategoryImageAdminContext {
        let tenant_id = Uuid::new_v4();
        CategoryImageAdminContext {
            tenant_id,
            authenticated_tenant_id: tenant_id,
            actor_id: Uuid::new_v4(),
            grant_type: "direct".to_owned(),
            client_id: None,
            session_id: Uuid::new_v4(),
            permissions: vec![
                Permission::PRODUCTS_MANAGE,
                Permission::TAXONOMY_READ,
                Permission::TAXONOMY_UPDATE,
            ],
            locale: "en".to_owned(),
        }
    }

    #[tokio::test]
    async fn trusted_category_image_port_refuses_foreign_and_delegated_actors_before_policy() {
        let service = SelectedCategoryImageAdmin {
            owner: Arc::new(NoopProductTaxonomyPort),
            policy: SharedModuleEffectivePolicyReader(Arc::new(DenyPolicyBeforeAdmission)),
            media: None,
        };
        let id = Uuid::new_v4();
        let mut foreign = direct_admin();
        foreign.authenticated_tenant_id = Uuid::new_v4();
        assert_eq!(
            service
                .read_category_image(foreign, id)
                .await
                .unwrap_err()
                .kind,
            rustok_api::PortErrorKind::Forbidden
        );
        let mut delegated = direct_admin();
        delegated.grant_type = "authorization_code".to_owned();
        delegated.session_id = Uuid::nil();
        delegated.client_id = Some(Uuid::new_v4());
        assert_eq!(
            service
                .read_category_image(delegated, id)
                .await
                .unwrap_err()
                .kind,
            rustok_api::PortErrorKind::Forbidden
        );
        let mut missing_taxonomy = direct_admin();
        missing_taxonomy
            .permissions
            .retain(|p| *p == Permission::PRODUCTS_MANAGE);
        assert_eq!(
            service
                .read_category_image(missing_taxonomy, id)
                .await
                .unwrap_err()
                .kind,
            rustok_api::PortErrorKind::Forbidden
        );
        let error = service
            .write_category_image(
                direct_admin(),
                id,
                CategoryImageWrite {
                    expected_revision: 1,
                    image_media_id: Some(Uuid::new_v4()),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.message, "Media read permission is required");
        assert_eq!(
            service
                .write_category_image(
                    direct_admin(),
                    id,
                    CategoryImageWrite {
                        expected_revision: -1,
                        image_media_id: None
                    }
                )
                .await
                .unwrap_err()
                .kind,
            rustok_api::PortErrorKind::Validation
        );
    }

    #[test]
    fn native_category_image_binding_reuses_selected_command_taxonomy_and_refuses_external_catalog()
    {
        let db = sea_orm::DatabaseConnection::default();
        let events = rustok_test_utils::mock_transactional_event_bus();
        let taxonomy: SharedProductTaxonomyPort = Arc::new(NoopProductTaxonomyPort);
        let read = ProductCatalogReadRuntime::in_process_with_collaborators(
            db.clone(),
            events.clone(),
            None,
            None,
            Some(taxonomy.clone()),
        );
        let write = ProductCatalogCommandRuntime::in_process_with_collaborators(
            db.clone(),
            events,
            None,
            None,
            Some(taxonomy.clone()),
        );
        assert!(Arc::ptr_eq(
            &write.selected_native_taxonomy_port().unwrap(),
            &taxonomy
        ));
        let host = HostRuntimeContext::new(db)
            .with_shared_value(Some(read.read_port()))
            .with_shared_value(read.clone())
            .with_shared_value(write)
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(
                DenyPolicyBeforeAdmission,
            )));
        let selected = attach_product_category_image_admin_port(host.clone());
        assert!(
            selected
                .shared_get::<Option<Arc<dyn ProductCategoryImageAdminPort>>>()
                .flatten()
                .is_some()
        );
        let external = ProductCatalogReadRuntime::external(read.read_port());
        let selected = attach_product_category_image_admin_port(host.with_shared_value(external));
        assert!(
            selected
                .shared_get::<Option<Arc<dyn ProductCategoryImageAdminPort>>>()
                .is_some_and(|port| port.is_none())
        );
    }

    #[test]
    fn absent_selected_catalog_is_not_a_category_image_owner() {
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default());
        let host = attach_product_category_image_admin_port(host);
        assert!(
            host.shared_get::<Option<Arc<dyn ProductCategoryImageAdminPort>>>()
                .is_some_and(|port| port.is_none())
        );
    }

    #[test]
    fn revision_is_nonnegative_full_width_and_never_coerced_to_js_number() {
        assert_eq!(parse_category_image_revision("0").unwrap(), 0);
        assert_eq!(
            parse_category_image_revision("9223372036854775807").unwrap(),
            i64::MAX
        );
        assert_eq!(
            parse_category_image_revision("9007199254740993").unwrap(),
            9_007_199_254_740_993
        );
        for invalid in [
            "",
            "-1",
            " 1",
            "1 ",
            "+1",
            "1.0",
            "١",
            "9223372036854775808",
        ] {
            let error = parse_category_image_revision(invalid).unwrap_err();
            assert_eq!(
                error.code, "product.category_image_revision_invalid",
                "{invalid:?}"
            );
        }
    }
}
