use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    TransactionTrait, sea_query::Expr,
};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{
    Action, PLATFORM_FALLBACK_LOCALE, Patch, Resource,
    locale::{available_locales_from, normalize_locale_code, resolve_by_locale_with_fallback},
};
use rustok_core::events::TransactionalEventBus;
use rustok_core::{PermissionScope, SecurityContext};
use rustok_events::DomainEvent;
use rustok_search_ports::embedded::SearchProjectionSource;

use crate::dto::{
    ApplyExactTaxonomyTranslationInput, CreateTaxonomyTermInput, ListTaxonomyTermsFilter,
    ResolveTaxonomyTermInput, TaxonomyScopeType, TaxonomyTermKind, TaxonomyTermListItem,
    TaxonomyTermResponse, TaxonomyTranslationApplyResult, UpdateTaxonomyTermInput,
};
use crate::entities::{
    taxonomy_term, taxonomy_term_alias, taxonomy_term_route_key, taxonomy_term_translation,
};
use crate::error::{TaxonomyError, TaxonomyResult};
use crate::module_term_mutation::{ModuleTermCreateInput, sync_module_term_slug_history_in_tx};
use crate::normalization::{TAXONOMY_ROUTE_KEY_MAX_CHARS, TAXONOMY_SCOPE_VALUE_MAX_CHARS};
use crate::owner_category_route_sync::category_alias_history_for_slug_in_tx;
use crate::owner_category_sync::sync_append_only_aliases;
use crate::route_key_registry::ensure_route_key_available_in_tx;
use crate::translation_evidence::{TranslationChangeEvidence, record_translation_change_in_tx};

pub struct TaxonomyService {
    db: DatabaseConnection,
    events: Option<TransactionalEventBus>,
    tag_search_sources: Vec<Arc<dyn SearchProjectionSource>>,
}

#[derive(Clone, Copy)]
struct TermScope<'a> {
    tenant_id: Uuid,
    kind: TaxonomyTermKind,
    scope_type: TaxonomyScopeType,
    scope_value: &'a str,
}

struct ModuleTerm<'a> {
    tenant_id: Uuid,
    kind: TaxonomyTermKind,
    module_scope: &'a str,
    locale: &'a str,
    name: &'a str,
    canonical_key: &'a str,
    normalized_slug: &'a str,
}

impl TaxonomyService {
    /// Composes lookups and owner operations that require no external delivery.
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            events: None,
            tag_search_sources: Vec::new(),
        }
    }

    /// Composes mutations that must deliver a global Tag invalidation to Search.
    pub fn with_event_bus(db: DatabaseConnection, events: TransactionalEventBus) -> Self {
        Self {
            db,
            events: Some(events),
            tag_search_sources: Vec::new(),
        }
    }

    pub fn with_tag_search_sources(
        mut self,
        sources: Vec<Arc<dyn SearchProjectionSource>>,
    ) -> Self {
        self.tag_search_sources = sources;
        self
    }

    pub fn database(&self) -> &DatabaseConnection {
        &self.db
    }

    pub(crate) fn event_bus(&self) -> Option<&TransactionalEventBus> {
        self.events.as_ref()
    }

    #[instrument(skip(self, security, input))]
    pub async fn create_term(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        input: CreateTaxonomyTermInput,
    ) -> TaxonomyResult<Uuid> {
        enforce_scope(&security, Resource::Taxonomy, Action::Create)?;
        if input.scope_type == TaxonomyScopeType::Module {
            return Err(TaxonomyError::forbidden(
                "Module-owned Taxonomy terms must be created by the owning module",
            ));
        }

        let locale = normalize_locale(&input.locale)?;
        let scope_value = normalize_scope_value(input.scope_type, input.scope_value.as_deref())?;
        let canonical_key = normalize_term_slug(
            input
                .canonical_key
                .as_deref()
                .or(input.slug.as_deref())
                .unwrap_or(&input.name),
        )?;

        validate_term_name(&input.name)?;
        validate_optional_description(input.description.as_deref())?;
        let translation_slug =
            normalize_non_empty_slug(input.slug.as_deref().unwrap_or(&input.name))?;
        let aliases = normalize_aliases(&input.aliases)?;
        if aliases.iter().any(|alias| alias == &translation_slug) {
            return Err(TaxonomyError::validation(
                "Taxonomy alias cannot equal the current localized slug",
            ));
        }

        let txn = self.db.begin().await?;
        let scope = TermScope {
            tenant_id,
            kind: input.kind,
            scope_type: input.scope_type,
            scope_value: &scope_value,
        };
        self.ensure_canonical_key_available_in_tx(&txn, scope, &canonical_key, None)
            .await?;
        ensure_route_key_available_in_tx(
            &txn,
            tenant_id,
            input.kind,
            input.scope_type,
            &scope_value,
            &locale,
            &translation_slug,
            None,
        )
        .await?;
        self.ensure_aliases_available_in_tx(&txn, scope, &locale, &aliases, None)
            .await?;

        let now = Utc::now();
        let term_id = Uuid::new_v4();
        let term = taxonomy_term::ActiveModel {
            id: Set(term_id),
            tenant_id: Set(tenant_id),
            kind: Set(input.kind),
            scope_type: Set(input.scope_type),
            scope_value: Set(scope_value),
            canonical_key: Set(canonical_key),
            revision: Set(1),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&txn)
        .await?;

        let translation = taxonomy_term_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            term_id: Set(term_id),
            tenant_id: Set(tenant_id),
            locale: Set(locale.clone()),
            name: Set(input.name),
            slug: Set(translation_slug),
            description: Set(input.description),
            revision: Set(1),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&txn)
        .await?;

        self.replace_aliases_in_tx(&txn, tenant_id, term_id, &locale, &aliases)
            .await?;
        record_translation_change_in_tx(
            &txn,
            TranslationChangeEvidence {
                tenant_id,
                term_id,
                locale: &locale,
                resource_revision: term.revision,
                target_revision: translation.revision,
                operation: "upsert",
            },
        )
        .await?;

        txn.commit().await?;
        Ok(term_id)
    }

    /// Create one module-owned term inside the caller transaction.
    ///
    /// Authorization belongs to the owning domain module. This primitive only validates the
    /// requested module scope and persists the canonical Taxonomy term plus its first locale.
    #[tracing::instrument(skip(self, txn, input), fields(tenant_id = %tenant_id, module_slug = %module_slug))]
    pub async fn create_module_term_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        kind: TaxonomyTermKind,
        module_slug: &str,
        input: ModuleTermCreateInput,
    ) -> TaxonomyResult<Uuid> {
        let module_scope = normalize_scope_value(TaxonomyScopeType::Module, Some(module_slug))?;
        let locale = normalize_locale(&input.locale)?;
        validate_term_name(&input.name)?;
        let normalized_slug = match input.slug.as_deref() {
            Some(slug) => normalize_non_empty_slug(slug)?,
            None => normalize_non_empty_slug(&input.name)?,
        };
        let canonical_key = match input.canonical_key.as_deref() {
            Some(key) => normalize_term_slug(key)?,
            None => normalized_slug.clone(),
        };

        self.create_module_term_record_in_tx(
            txn,
            ModuleTerm {
                tenant_id,
                kind,
                module_scope: &module_scope,
                locale: &locale,
                name: &input.name,
                canonical_key: &canonical_key,
                normalized_slug: &normalized_slug,
            },
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn get_term(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        term_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> TaxonomyResult<TaxonomyTermResponse> {
        enforce_scope(&security, Resource::Taxonomy, Action::Read)?;

        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let term = self.find_term(tenant_id, term_id).await?;
        let translations = self.load_translations(tenant_id, term_id).await?;
        let aliases = self.load_aliases(tenant_id, term_id).await?;

        Ok(build_term_response(
            term,
            translations,
            aliases,
            &locale,
            fallback_locale.as_deref(),
        ))
    }

    #[instrument(skip(self, security, input))]
    pub async fn update_term(
        &self,
        tenant_id: Uuid,
        term_id: Uuid,
        security: SecurityContext,
        input: UpdateTaxonomyTermInput,
    ) -> TaxonomyResult<TaxonomyTermResponse> {
        enforce_scope(&security, Resource::Taxonomy, Action::Update)?;

        let locale = normalize_locale(&input.locale)?;
        let txn = self.db.begin().await?;
        let term = taxonomy_term::Entity::find_by_id(term_id)
            .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await?
            .ok_or(TaxonomyError::TermNotFound(term_id))?;
        if term.scope_type == TaxonomyScopeType::Module {
            return Err(TaxonomyError::forbidden(
                "Module-owned Taxonomy terms must be updated by their owning module",
            ));
        }
        let now = Utc::now();
        let scope = TermScope {
            tenant_id,
            kind: term.kind,
            scope_type: term.scope_type,
            scope_value: &term.scope_value,
        };

        let existing_translation = taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::Locale.eq(&locale))
            .one(&txn)
            .await?;

        let (target_revision, search_label_changed) = match existing_translation {
            Some(existing) => {
                let revision = next_translation_revision(term_id, &locale, existing.revision)?;
                let previous_name = existing.name.clone();
                let previous_slug = existing.slug.clone();
                let mut active: taxonomy_term_translation::ActiveModel = existing.into();
                if let Some(name) = &input.name {
                    validate_term_name(name)?;
                    active.name = Set(name.clone());
                    if input.slug.is_none() {
                        let slug = normalize_non_empty_slug(name)?;
                        ensure_route_key_available_in_tx(
                            &txn,
                            tenant_id,
                            term.kind,
                            term.scope_type,
                            &term.scope_value,
                            &locale,
                            &slug,
                            Some(term_id),
                        )
                        .await?;
                        active.slug = Set(slug);
                    }
                }
                if let Some(slug) = input.slug.as_deref() {
                    let slug = normalize_non_empty_slug(slug)?;
                    ensure_route_key_available_in_tx(
                        &txn,
                        tenant_id,
                        term.kind,
                        term.scope_type,
                        &term.scope_value,
                        &locale,
                        &slug,
                        Some(term_id),
                    )
                    .await?;
                    active.slug = Set(slug);
                }
                if let Some(description) = input.description.as_deref() {
                    validate_optional_description(Some(description))?;
                    active.description = Set(input.description);
                }
                active.revision = Set(revision);
                active.updated_at = Set(now.into());
                let updated = active.update(&txn).await?;
                (
                    revision,
                    updated.name != previous_name || updated.slug != previous_slug,
                )
            }
            None => {
                let name = input.name.as_deref().ok_or_else(|| {
                    TaxonomyError::validation("Name is required when adding a new locale")
                })?;
                validate_term_name(name)?;
                validate_optional_description(input.description.as_deref())?;
                let slug = normalize_non_empty_slug(input.slug.as_deref().unwrap_or(name))?;
                ensure_route_key_available_in_tx(
                    &txn,
                    tenant_id,
                    term.kind,
                    term.scope_type,
                    &term.scope_value,
                    &locale,
                    &slug,
                    Some(term_id),
                )
                .await?;

                taxonomy_term_translation::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    term_id: Set(term_id),
                    tenant_id: Set(tenant_id),
                    locale: Set(locale.clone()),
                    name: Set(name.to_string()),
                    slug: Set(slug),
                    description: Set(input.description),
                    revision: Set(1),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(&txn)
                .await?;
                (1, true)
            }
        };

        if let Some(aliases) = input.aliases.as_ref() {
            let aliases = normalize_aliases(aliases)?;
            let canonical_slug = taxonomy_term_translation::Entity::find()
                .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
                .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
                .filter(taxonomy_term_translation::Column::Locale.eq(&locale))
                .one(&txn)
                .await?
                .map(|translation| translation.slug);
            if canonical_slug
                .as_deref()
                .is_some_and(|slug| aliases.iter().any(|alias| alias == slug))
            {
                return Err(TaxonomyError::validation(
                    "Taxonomy alias cannot equal the current localized slug",
                ));
            }
            self.ensure_aliases_available_in_tx(&txn, scope, &locale, &aliases, Some(term_id))
                .await?;
            self.replace_aliases_in_tx(&txn, tenant_id, term_id, &locale, &aliases)
                .await?;
        }

        let resource_revision = self.update_term_revision_in_tx(&txn, &term, now).await?;
        record_translation_change_in_tx(
            &txn,
            TranslationChangeEvidence {
                tenant_id,
                term_id,
                locale: &locale,
                resource_revision,
                target_revision,
                operation: "upsert",
            },
        )
        .await?;

        if search_label_changed {
            self.publish_tag_search_refreshes(&txn, &term).await?;
        }

        txn.commit().await?;
        self.get_term(
            tenant_id,
            security,
            term_id,
            &locale,
            Some(PLATFORM_FALLBACK_LOCALE),
        )
        .await
    }

    #[instrument(skip(self, security))]
    pub async fn delete_term(
        &self,
        tenant_id: Uuid,
        term_id: Uuid,
        security: SecurityContext,
    ) -> TaxonomyResult<()> {
        enforce_scope(&security, Resource::Taxonomy, Action::Delete)?;
        let txn = self.db.begin().await?;
        let term = taxonomy_term::Entity::find_by_id(term_id)
            .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await?
            .ok_or(TaxonomyError::TermNotFound(term_id))?;
        if term.scope_type == TaxonomyScopeType::Module {
            return Err(TaxonomyError::forbidden(
                "Module-owned Taxonomy terms must be deleted by their owning module",
            ));
        }
        let media_deletion = if term.kind == TaxonomyTermKind::Category {
            Some(
                crate::category_presentation::CategoryMediaDeletion::capture_in_tx(
                    &txn,
                    tenant_id,
                    term_id,
                    security.user_id,
                    self.event_bus(),
                )
                .await?,
            )
        } else {
            None
        };
        let translations = taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .all(&txn)
            .await?;
        let deletion_translation = translations.iter().min_by(|left, right| {
            left.locale
                .cmp(&right.locale)
                .then_with(|| left.id.cmp(&right.id))
        });
        let locale = deletion_translation
            .map(|translation| translation.locale.as_str())
            .unwrap_or(PLATFORM_FALLBACK_LOCALE);
        let target_revision = deletion_translation
            .map(|translation| translation.revision)
            .unwrap_or_default();
        let resource_revision = next_term_revision(&term)?;
        record_translation_change_in_tx(
            &txn,
            TranslationChangeEvidence {
                tenant_id,
                term_id,
                locale,
                resource_revision,
                target_revision,
                operation: "delete",
            },
        )
        .await?;
        self.publish_tag_search_refreshes(&txn, &term).await?;

        let deleted = taxonomy_term::Entity::delete_many()
            .filter(taxonomy_term::Column::Id.eq(term_id))
            .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term::Column::Revision.eq(term.revision))
            .exec(&txn)
            .await?;
        if deleted.rows_affected != 1 {
            return Err(TaxonomyError::conflict(
                "taxonomy term changed before deletion could commit",
            ));
        }
        if let Some(media_deletion) = media_deletion {
            media_deletion.finish_in_tx(&txn).await?;
        }
        txn.commit().await?;
        Ok(())
    }

    #[instrument(skip(self, security))]
    pub async fn list_terms(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        filter: ListTaxonomyTermsFilter,
        fallback_locale: Option<&str>,
    ) -> TaxonomyResult<(Vec<TaxonomyTermListItem>, u64)> {
        enforce_scope(&security, Resource::Taxonomy, Action::List)?;

        let locale =
            normalize_locale(filter.locale.as_deref().unwrap_or(PLATFORM_FALLBACK_LOCALE))?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        let mut select =
            taxonomy_term::Entity::find().filter(taxonomy_term::Column::TenantId.eq(tenant_id));
        if let Some(kind) = filter.kind {
            select = select.filter(taxonomy_term::Column::Kind.eq(kind));
        }
        if let Some(scope_type) = filter.scope_type {
            select = select.filter(taxonomy_term::Column::ScopeType.eq(scope_type));
        }
        if let Some(scope_value) = filter.scope_value.as_deref() {
            select = select.filter(
                taxonomy_term::Column::ScopeValue.eq(normalize_optional_scope_label(scope_value)),
            );
        }

        let paginator = select
            .order_by_asc(taxonomy_term::Column::Kind)
            .order_by_asc(taxonomy_term::Column::ScopeType)
            .order_by_asc(taxonomy_term::Column::ScopeValue)
            .order_by_asc(taxonomy_term::Column::CanonicalKey)
            .paginate(&self.db, filter.per_page());
        let total = paginator.num_items().await?;
        let terms = paginator.fetch_page(filter.page() - 1).await?;
        if terms.is_empty() {
            return Ok((Vec::new(), total));
        }

        let term_ids = terms.iter().map(|term| term.id).collect::<Vec<_>>();
        let translations_by_term = self.load_translations_map(tenant_id, &term_ids).await?;
        let items = terms
            .into_iter()
            .map(|term| {
                let translations = translations_by_term
                    .get(&term.id)
                    .cloned()
                    .unwrap_or_default();
                let resolved = resolve_by_locale_with_fallback(
                    &translations,
                    &locale,
                    fallback_locale.as_deref(),
                    |translation| translation.locale.as_str(),
                );
                TaxonomyTermListItem {
                    id: term.id,
                    kind: term.kind,
                    scope_type: term.scope_type,
                    scope_value: decode_scope_value(term.scope_type, &term.scope_value),
                    canonical_key: term.canonical_key,
                    requested_locale: locale.clone(),
                    effective_locale: resolved.effective_locale,
                    available_locales: available_locales_from(&translations, |translation| {
                        translation.locale.as_str()
                    }),
                    name: resolved
                        .item
                        .map(|translation| translation.name.clone())
                        .unwrap_or_default(),
                    slug: resolved
                        .item
                        .map(|translation| translation.slug.clone())
                        .unwrap_or_default(),
                    description: resolved
                        .item
                        .and_then(|translation| translation.description.clone()),
                    created_at: term.created_at.into(),
                }
            })
            .collect();

        Ok((items, total))
    }

    /// Resolves labels through module-first/global fallback and creates a new term
    /// only when the owning domain explicitly permits module-term creation.
    #[instrument(skip(self, txn, labels))]
    pub async fn ensure_module_terms_for_owner_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        kind: TaxonomyTermKind,
        module_slug: &str,
        locale: &str,
        labels: &[String],
        allow_create: bool,
    ) -> TaxonomyResult<Vec<Uuid>> {
        let locale = normalize_locale(locale)?;
        let module_scope = normalize_scope_value(TaxonomyScopeType::Module, Some(module_slug))?;
        let mut term_ids = Vec::new();
        let mut seen = HashSet::new();

        for label in labels
            .iter()
            .map(|label| label.trim())
            .filter(|label| !label.is_empty())
        {
            validate_term_name(label)?;
            let normalized_slug = normalize_non_empty_slug(label)?;
            let term_id = if let Some(term_id) = self
                .find_term_id_for_module_in_tx(
                    txn,
                    tenant_id,
                    kind,
                    &module_scope,
                    &locale,
                    &normalized_slug,
                )
                .await?
            {
                term_id
            } else if allow_create {
                self.create_module_term_record_in_tx(
                    txn,
                    ModuleTerm {
                        tenant_id,
                        kind,
                        module_scope: &module_scope,
                        locale: &locale,
                        name: label,
                        canonical_key: &normalized_slug,
                        normalized_slug: &normalized_slug,
                    },
                )
                .await?
            } else {
                return Err(TaxonomyError::forbidden(
                    "Creating module-owned taxonomy term requires the owning module permission",
                ));
            };

            if seen.insert(term_id) {
                term_ids.push(term_id);
            }
        }

        Ok(term_ids)
    }

    #[instrument(skip(self, txn, labels))]
    pub async fn ensure_terms_for_module_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        kind: TaxonomyTermKind,
        module_slug: &str,
        locale: &str,
        labels: &[String],
    ) -> TaxonomyResult<Vec<Uuid>> {
        let locale = normalize_locale(locale)?;
        let module_scope = normalize_scope_value(TaxonomyScopeType::Module, Some(module_slug))?;
        let mut term_ids = Vec::new();
        let mut seen = HashSet::new();

        for label in labels
            .iter()
            .map(|label| label.trim())
            .filter(|label| !label.is_empty())
        {
            validate_term_name(label)?;
            let normalized_slug = normalize_non_empty_slug(label)?;
            let term_id = if let Some(term_id) = self
                .find_term_id_for_module_in_tx(
                    txn,
                    tenant_id,
                    kind,
                    &module_scope,
                    &locale,
                    &normalized_slug,
                )
                .await?
            {
                term_id
            } else {
                self.create_module_term_record_in_tx(
                    txn,
                    ModuleTerm {
                        tenant_id,
                        kind,
                        module_scope: &module_scope,
                        locale: &locale,
                        name: label,
                        canonical_key: &normalized_slug,
                        normalized_slug: &normalized_slug,
                    },
                )
                .await?
            };
            if seen.insert(term_id) {
                term_ids.push(term_id);
            }
        }

        Ok(term_ids)
    }

    #[instrument(skip(self, term_ids))]
    pub async fn resolve_term_names(
        &self,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> TaxonomyResult<HashMap<Uuid, String>> {
        self.resolve_term_names_in(&self.db, tenant_id, term_ids, locale, fallback_locale)
            .await
    }

    /// Resolve canonical/localized names on the caller's connection, including
    /// terms created in an aggregate transaction that has not committed yet.
    pub async fn resolve_term_names_in<C: ConnectionTrait>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> TaxonomyResult<HashMap<Uuid, String>> {
        self.resolve_term_names_in_before(conn, tenant_id, term_ids, locale, fallback_locale, None)
            .await
    }

    pub(crate) async fn resolve_term_names_in_before<C: ConnectionTrait>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        term_ids: &[Uuid],
        locale: &str,
        fallback_locale: Option<&str>,
        deadline: Option<std::time::Instant>,
    ) -> TaxonomyResult<HashMap<Uuid, String>> {
        let locale = normalize_locale(locale)?;
        let fallback_locale = fallback_locale.map(normalize_locale).transpose()?;
        if term_ids.is_empty() {
            return Ok(HashMap::new());
        }
        if let Some(deadline) = deadline {
            crate::term_names::set_lookup_timeout(conn, deadline).await?;
        }
        let terms = taxonomy_term::Entity::find()
            .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term::Column::Id.is_in(term_ids.to_vec()))
            .all(conn)
            .await?;
        if let Some(deadline) = deadline {
            crate::term_names::set_lookup_timeout(conn, deadline).await?;
        }
        let translations_by_term = self
            .load_translations_map_in(conn, tenant_id, term_ids)
            .await?;
        let mut names = HashMap::new();
        for term in terms {
            let translations = translations_by_term
                .get(&term.id)
                .cloned()
                .unwrap_or_default();
            let resolved = resolve_by_locale_with_fallback(
                &translations,
                &locale,
                fallback_locale.as_deref(),
                |translation| translation.locale.as_str(),
            );
            names.insert(
                term.id,
                resolved
                    .item
                    .map(|translation| translation.name.clone())
                    .unwrap_or_else(|| term.canonical_key.clone()),
            );
        }
        Ok(names)
    }

    #[instrument(skip(self, security, input))]
    pub async fn resolve_term_for_module(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        input: ResolveTaxonomyTermInput,
    ) -> TaxonomyResult<Option<TaxonomyTermResponse>> {
        enforce_scope(&security, Resource::Taxonomy, Action::Read)?;
        let locale = normalize_locale(&input.locale)?;
        let fallback_locale = input
            .fallback_locale
            .as_deref()
            .map(normalize_locale)
            .transpose()?;
        let Some(term_id) = self
            .resolve_term_id_for_module(
                tenant_id,
                input.kind,
                &input.module_slug,
                &locale,
                fallback_locale.as_deref(),
                &input.slug_or_alias,
            )
            .await?
        else {
            return Ok(None);
        };
        self.get_term(
            tenant_id,
            security,
            term_id,
            &locale,
            fallback_locale.as_deref(),
        )
        .await
        .map(Some)
    }

    async fn find_term(
        &self,
        tenant_id: Uuid,
        term_id: Uuid,
    ) -> TaxonomyResult<taxonomy_term::Model> {
        taxonomy_term::Entity::find_by_id(term_id)
            .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(TaxonomyError::TermNotFound(term_id))
    }

    async fn load_translations(
        &self,
        tenant_id: Uuid,
        term_id: Uuid,
    ) -> TaxonomyResult<Vec<taxonomy_term_translation::Model>> {
        Ok(taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
            .all(&self.db)
            .await?)
    }

    async fn load_aliases(
        &self,
        tenant_id: Uuid,
        term_id: Uuid,
    ) -> TaxonomyResult<Vec<taxonomy_term_alias::Model>> {
        Ok(taxonomy_term_alias::Entity::find()
            .filter(taxonomy_term_alias::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_alias::Column::TermId.eq(term_id))
            .all(&self.db)
            .await?)
    }

    async fn load_translations_map(
        &self,
        tenant_id: Uuid,
        term_ids: &[Uuid],
    ) -> TaxonomyResult<HashMap<Uuid, Vec<taxonomy_term_translation::Model>>> {
        self.load_translations_map_in(&self.db, tenant_id, term_ids)
            .await
    }

    async fn load_translations_map_in<C: ConnectionTrait>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        term_ids: &[Uuid],
    ) -> TaxonomyResult<HashMap<Uuid, Vec<taxonomy_term_translation::Model>>> {
        if term_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let mut map = HashMap::new();
        for translation in taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::TermId.is_in(term_ids.to_vec()))
            .all(conn)
            .await?
        {
            map.entry(translation.term_id)
                .or_insert_with(Vec::new)
                .push(translation);
        }
        Ok(map)
    }

    async fn ensure_canonical_key_available_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: TermScope<'_>,
        canonical_key: &str,
        exclude_term_id: Option<Uuid>,
    ) -> TaxonomyResult<()> {
        let mut select = taxonomy_term::Entity::find()
            .filter(taxonomy_term::Column::TenantId.eq(scope.tenant_id))
            .filter(taxonomy_term::Column::Kind.eq(scope.kind))
            .filter(taxonomy_term::Column::ScopeType.eq(scope.scope_type))
            .filter(taxonomy_term::Column::ScopeValue.eq(scope.scope_value))
            .filter(taxonomy_term::Column::CanonicalKey.eq(canonical_key));
        if let Some(exclude_term_id) = exclude_term_id {
            select = select.filter(taxonomy_term::Column::Id.ne(exclude_term_id));
        }
        if select.one(txn).await?.is_some() {
            return Err(TaxonomyError::DuplicateCanonicalKey(
                canonical_key.to_string(),
            ));
        }
        Ok(())
    }

    async fn ensure_aliases_available_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: TermScope<'_>,
        locale: &str,
        aliases: &[String],
        exclude_term_id: Option<Uuid>,
    ) -> TaxonomyResult<()> {
        for alias in aliases {
            match ensure_route_key_available_in_tx(
                txn,
                scope.tenant_id,
                scope.kind,
                scope.scope_type,
                scope.scope_value,
                locale,
                alias,
                exclude_term_id,
            )
            .await
            {
                Ok(()) => {}
                Err(TaxonomyError::DuplicateSlug(_)) => {
                    return Err(TaxonomyError::DuplicateAlias(alias.clone()));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    async fn replace_aliases_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        term_id: Uuid,
        locale: &str,
        aliases: &[String],
    ) -> TaxonomyResult<()> {
        taxonomy_term_alias::Entity::delete_many()
            .filter(taxonomy_term_alias::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_alias::Column::TermId.eq(term_id))
            .filter(taxonomy_term_alias::Column::Locale.eq(locale))
            .exec(txn)
            .await?;

        let now = Utc::now();
        for alias in aliases {
            taxonomy_term_alias::ActiveModel {
                id: Set(Uuid::new_v4()),
                term_id: Set(term_id),
                tenant_id: Set(tenant_id),
                locale: Set(locale.to_string()),
                name: Set(alias.clone()),
                slug: Set(alias.clone()),
                created_at: Set(now.into()),
            }
            .insert(txn)
            .await?;
        }
        Ok(())
    }

    async fn find_term_id_for_module_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        kind: TaxonomyTermKind,
        module_scope: &str,
        locale: &str,
        route_key: &str,
    ) -> TaxonomyResult<Option<Uuid>> {
        for (scope_type, scope_value) in [
            (TaxonomyScopeType::Module, module_scope),
            (TaxonomyScopeType::Global, ""),
        ] {
            for candidate_locale in locale_candidates(locale) {
                if let Some(route) = taxonomy_term_route_key::Entity::find()
                    .filter(taxonomy_term_route_key::Column::TenantId.eq(tenant_id))
                    .filter(taxonomy_term_route_key::Column::Kind.eq(kind))
                    .filter(taxonomy_term_route_key::Column::ScopeType.eq(scope_type))
                    .filter(taxonomy_term_route_key::Column::ScopeValue.eq(scope_value))
                    .filter(taxonomy_term_route_key::Column::Locale.eq(&candidate_locale))
                    .filter(taxonomy_term_route_key::Column::RouteKey.eq(route_key))
                    .one(txn)
                    .await?
                {
                    let Some(term) = taxonomy_term::Entity::find_by_id(route.term_id)
                        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
                        .filter(taxonomy_term::Column::Kind.eq(kind))
                        .filter(taxonomy_term::Column::ScopeType.eq(scope_type))
                        .filter(taxonomy_term::Column::ScopeValue.eq(scope_value))
                        .lock_exclusive()
                        .one(txn)
                        .await?
                    else {
                        continue;
                    };
                    return Ok(Some(term.id));
                }
            }

            if let Some(term) = taxonomy_term::Entity::find()
                .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
                .filter(taxonomy_term::Column::Kind.eq(kind))
                .filter(taxonomy_term::Column::ScopeType.eq(scope_type))
                .filter(taxonomy_term::Column::ScopeValue.eq(scope_value))
                .filter(taxonomy_term::Column::CanonicalKey.eq(route_key))
                .lock_exclusive()
                .one(txn)
                .await?
            {
                return Ok(Some(term.id));
            }
        }
        Ok(None)
    }

    async fn create_module_term_record_in_tx(
        &self,
        txn: &DatabaseTransaction,
        term: ModuleTerm<'_>,
    ) -> TaxonomyResult<Uuid> {
        let scope = TermScope {
            tenant_id: term.tenant_id,
            kind: term.kind,
            scope_type: TaxonomyScopeType::Module,
            scope_value: term.module_scope,
        };
        self.ensure_canonical_key_available_in_tx(txn, scope, term.canonical_key, None)
            .await?;
        ensure_route_key_available_in_tx(
            txn,
            term.tenant_id,
            term.kind,
            TaxonomyScopeType::Module,
            term.module_scope,
            term.locale,
            term.normalized_slug,
            None,
        )
        .await?;

        let now = Utc::now();
        let term_id = Uuid::new_v4();
        let model = taxonomy_term::ActiveModel {
            id: Set(term_id),
            tenant_id: Set(term.tenant_id),
            kind: Set(term.kind),
            scope_type: Set(TaxonomyScopeType::Module),
            scope_value: Set(term.module_scope.to_string()),
            canonical_key: Set(term.canonical_key.to_string()),
            revision: Set(1),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        };
        let created_term = match model.insert(txn).await {
            Ok(term) => term,
            Err(error) if is_unique_constraint(&error) => {
                return Err(TaxonomyError::DuplicateCanonicalKey(
                    term.canonical_key.to_string(),
                ));
            }
            Err(error) => return Err(error.into()),
        };
        let created_translation = taxonomy_term_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            term_id: Set(term_id),
            tenant_id: Set(term.tenant_id),
            locale: Set(term.locale.to_string()),
            name: Set(term.name.to_string()),
            slug: Set(term.normalized_slug.to_string()),
            description: Set(None),
            revision: Set(1),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(txn)
        .await
        .map_err(|error| {
            if is_unique_constraint(&error) {
                TaxonomyError::conflict("Module term localized copy was created concurrently")
            } else {
                error.into()
            }
        })?;
        record_translation_change_in_tx(
            txn,
            TranslationChangeEvidence {
                tenant_id: term.tenant_id,
                term_id,
                locale: term.locale,
                resource_revision: created_term.revision,
                target_revision: created_translation.revision,
                operation: "upsert",
            },
        )
        .await?;
        Ok(term_id)
    }

    pub(crate) async fn apply_exact_translation_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        authorized_term: &taxonomy_term::Model,
        input: ApplyExactTaxonomyTranslationInput,
    ) -> TaxonomyResult<TaxonomyTranslationApplyResult> {
        let term_id = authorized_term.id;
        if authorized_term.kind == TaxonomyTermKind::Category {
            crate::lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?;
        }
        let term = taxonomy_term::Entity::find_by_id(term_id)
            .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term::Column::Kind.eq(authorized_term.kind))
            .filter(taxonomy_term::Column::ScopeType.eq(authorized_term.scope_type))
            .filter(taxonomy_term::Column::ScopeValue.eq(&authorized_term.scope_value))
            .lock_exclusive()
            .one(txn)
            .await?
            .ok_or(TaxonomyError::TermNotFound(term_id))?;
        if term.revision != input.expected_resource_revision {
            return Err(TaxonomyError::conflict(
                "taxonomy term resource revision does not match the translation proposal",
            ));
        }

        let source = taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::Locale.eq(input.source_locale.as_str()))
            .one(txn)
            .await?
            .ok_or_else(|| TaxonomyError::validation("Exact source locale is not present"))?;
        if source.revision != input.expected_source_revision {
            return Err(TaxonomyError::conflict(
                "source locale revision does not match the translation proposal",
            ));
        }

        validate_term_name(&input.name)?;
        let slug = normalize_non_empty_slug(&input.slug)?;
        ensure_route_key_available_in_tx(
            txn,
            tenant_id,
            term.kind,
            term.scope_type,
            &term.scope_value,
            input.target_locale.as_str(),
            &slug,
            Some(term_id),
        )
        .await?;

        let existing_target = taxonomy_term_translation::Entity::find()
            .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
            .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_translation::Column::Locale.eq(input.target_locale.as_str()))
            .one(txn)
            .await?;
        let description = match input.description {
            Patch::Keep => existing_target
                .as_ref()
                .and_then(|target| target.description.clone()),
            Patch::Clear => None,
            Patch::Set(description) => {
                validate_optional_description(Some(&description))?;
                normalize_optional_text(Some(&description))
            }
        };
        let category_aliases = if term.kind == TaxonomyTermKind::Category {
            Some(
                category_alias_history_for_slug_in_tx(
                    txn,
                    tenant_id,
                    term_id,
                    input.target_locale.as_str(),
                    existing_target.as_ref().map(|copy| copy.slug.as_str()),
                    &slug,
                )
                .await?,
            )
        } else {
            None
        };
        let search_label_changed = existing_target
            .as_ref()
            .is_none_or(|target| target.name != input.name || target.slug != slug);
        let now = Utc::now().fixed_offset();
        let target_revision = match existing_target {
            Some(target) => {
                if input.expected_target_revision != Some(target.revision) {
                    return Err(TaxonomyError::conflict(
                        "target locale revision does not match the translation proposal",
                    ));
                }
                let revision = next_translation_revision(
                    term_id,
                    input.target_locale.as_str(),
                    target.revision,
                )?;
                if term.kind == TaxonomyTermKind::Tag
                    && term.scope_type == TaxonomyScopeType::Module
                {
                    sync_module_term_slug_history_in_tx(txn, &target, &slug, now).await?;
                }
                let updated = taxonomy_term_translation::Entity::update_many()
                    .col_expr(
                        taxonomy_term_translation::Column::Name,
                        Expr::value(input.name.clone()),
                    )
                    .col_expr(
                        taxonomy_term_translation::Column::Slug,
                        Expr::value(slug.clone()),
                    )
                    .col_expr(
                        taxonomy_term_translation::Column::Description,
                        Expr::value(description.clone()),
                    )
                    .col_expr(
                        taxonomy_term_translation::Column::Revision,
                        Expr::value(revision),
                    )
                    .col_expr(
                        taxonomy_term_translation::Column::UpdatedAt,
                        Expr::value(now),
                    )
                    .filter(taxonomy_term_translation::Column::Id.eq(target.id))
                    .filter(taxonomy_term_translation::Column::Revision.eq(target.revision))
                    .exec(txn)
                    .await?;
                if updated.rows_affected != 1 {
                    return Err(TaxonomyError::conflict(
                        "target locale changed before translation apply could commit",
                    ));
                }
                revision
            }
            None => {
                if input.expected_target_revision.is_some() {
                    return Err(TaxonomyError::conflict(
                        "translation proposal expected a target locale that does not exist",
                    ));
                }
                let inserted = taxonomy_term_translation::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    term_id: Set(term_id),
                    tenant_id: Set(tenant_id),
                    locale: Set(input.target_locale.as_str().to_string()),
                    name: Set(input.name),
                    slug: Set(slug),
                    description: Set(description),
                    revision: Set(1),
                    created_at: Set(now),
                    updated_at: Set(now),
                }
                .insert(txn)
                .await;
                match inserted {
                    Ok(_) => 1,
                    Err(error) if is_unique_constraint(&error) => {
                        return Err(TaxonomyError::conflict(
                            "target locale was created before translation apply could commit",
                        ));
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        };

        if let Some(aliases) = category_aliases {
            let aliases = aliases.into_iter().collect::<Vec<_>>();
            sync_append_only_aliases(
                txn,
                tenant_id,
                term_id,
                input.target_locale.as_str(),
                &aliases,
            )
            .await?;
        }
        let resource_revision = self
            .update_term_revision_in_tx(txn, &term, Utc::now())
            .await?;
        if search_label_changed {
            self.publish_tag_search_refreshes(txn, &term).await?;
        }
        Ok(TaxonomyTranslationApplyResult {
            resource_revision,
            target_revision,
        })
    }

    async fn publish_tag_search_refreshes(
        &self,
        txn: &DatabaseTransaction,
        term: &taxonomy_term::Model,
    ) -> TaxonomyResult<()> {
        if term.kind != TaxonomyTermKind::Tag || term.scope_type != TaxonomyScopeType::Global {
            return Ok(());
        }

        const BATCH_SIZE: u64 = 100;
        for source in &self.tag_search_sources {
            if let Some(target_type) = source.tag_reindex_target() {
                let mut after = None;
                loop {
                    let ids = source
                        .list_tag_reindex_ids(txn, term.tenant_id, term.id, after, BATCH_SIZE)
                        .await
                        .map_err(|error| {
                            TaxonomyError::internal(format!(
                                "Could not read {target_type} links for a global Tag: {error}"
                            ))
                        })?;
                    for &id in &ids {
                        if id.is_nil() || after.is_some_and(|cursor| id <= cursor) {
                            return Err(TaxonomyError::internal(
                                "Global Tag Search target cursor did not advance",
                            ));
                        }
                        let events = self.events.as_ref().ok_or_else(|| {
                            TaxonomyError::internal("Global Tag Search refresh requires Events")
                        })?;
                        events
                            .publish_in_tx(
                                txn,
                                term.tenant_id,
                                None,
                                DomainEvent::ReindexRequested {
                                    target_type: target_type.to_string(),
                                    target_id: Some(id),
                                },
                            )
                            .await
                            .map_err(|error| {
                                TaxonomyError::internal(format!(
                                    "Could not enqueue {target_type} Search refresh: {error}"
                                ))
                            })?;
                        after = Some(id);
                    }
                    if ids.len() < BATCH_SIZE as usize {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    async fn update_term_revision_in_tx(
        &self,
        txn: &DatabaseTransaction,
        term: &taxonomy_term::Model,
        now: chrono::DateTime<Utc>,
    ) -> TaxonomyResult<i64> {
        let revision = next_term_revision(term)?;
        let updated = taxonomy_term::Entity::update_many()
            .col_expr(taxonomy_term::Column::Revision, Expr::value(revision))
            .col_expr(
                taxonomy_term::Column::UpdatedAt,
                Expr::value(now.fixed_offset()),
            )
            .filter(taxonomy_term::Column::Id.eq(term.id))
            .filter(taxonomy_term::Column::TenantId.eq(term.tenant_id))
            .filter(taxonomy_term::Column::Revision.eq(term.revision))
            .exec(txn)
            .await?;
        if updated.rows_affected != 1 {
            return Err(TaxonomyError::conflict(
                "taxonomy term changed before the localized update could commit",
            ));
        }
        Ok(revision)
    }
}

fn next_term_revision(term: &taxonomy_term::Model) -> TaxonomyResult<i64> {
    term.revision
        .checked_add(1)
        .filter(|revision| term.revision > 0 && *revision > 0)
        .ok_or_else(|| {
            TaxonomyError::conflict(format!(
                "taxonomy term {} has an invalid or exhausted resource revision",
                term.id
            ))
        })
}

fn next_translation_revision(term_id: Uuid, locale: &str, revision: i64) -> TaxonomyResult<i64> {
    revision
        .checked_add(1)
        .filter(|next_revision| revision > 0 && *next_revision > 0)
        .ok_or_else(|| TaxonomyError::TranslationRevisionExhausted {
            term_id,
            locale: locale.to_string(),
        })
}

fn normalize_optional_text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn is_unique_constraint(error: &sea_orm::DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

fn build_term_response(
    term: taxonomy_term::Model,
    translations: Vec<taxonomy_term_translation::Model>,
    aliases: Vec<taxonomy_term_alias::Model>,
    locale: &str,
    fallback_locale: Option<&str>,
) -> TaxonomyTermResponse {
    let resolved =
        resolve_by_locale_with_fallback(&translations, locale, fallback_locale, |translation| {
            translation.locale.as_str()
        });
    TaxonomyTermResponse {
        id: term.id,
        tenant_id: term.tenant_id,
        kind: term.kind,
        scope_type: term.scope_type,
        scope_value: decode_scope_value(term.scope_type, &term.scope_value),
        canonical_key: term.canonical_key,
        requested_locale: locale.to_string(),
        effective_locale: resolved.effective_locale,
        available_locales: available_locales_from(&translations, |translation| {
            translation.locale.as_str()
        }),
        name: resolved
            .item
            .map(|translation| translation.name.clone())
            .unwrap_or_default(),
        slug: resolved
            .item
            .map(|translation| translation.slug.clone())
            .unwrap_or_default(),
        description: resolved
            .item
            .and_then(|translation| translation.description.clone()),
        aliases: resolve_aliases_for_locale(&aliases, locale, fallback_locale),
        created_at: term.created_at.into(),
        updated_at: term.updated_at.into(),
    }
}

fn enforce_scope(
    security: &SecurityContext,
    resource: Resource,
    action: Action,
) -> TaxonomyResult<()> {
    if matches!(security.get_scope(resource, action), PermissionScope::None) {
        return Err(TaxonomyError::forbidden("Permission denied"));
    }
    Ok(())
}

fn normalize_locale(locale: &str) -> TaxonomyResult<String> {
    normalize_locale_code(locale).ok_or_else(|| TaxonomyError::validation("Invalid locale"))
}

fn validate_term_name(name: &str) -> TaxonomyResult<()> {
    if name.trim().is_empty() {
        return Err(TaxonomyError::validation("Term name cannot be empty"));
    }
    if name.chars().count() > 120 {
        return Err(TaxonomyError::validation(
            "Term name cannot exceed 120 characters",
        ));
    }
    Ok(())
}

fn validate_optional_description(description: Option<&str>) -> TaxonomyResult<()> {
    if let Some(description) = description
        && description.chars().count() > 2_000
    {
        return Err(TaxonomyError::validation(
            "Description cannot exceed 2000 characters",
        ));
    }
    Ok(())
}

fn normalize_scope_value(
    scope_type: TaxonomyScopeType,
    scope_value: Option<&str>,
) -> TaxonomyResult<String> {
    match scope_type {
        TaxonomyScopeType::Global => Ok(String::new()),
        TaxonomyScopeType::Module => {
            let value = normalize_optional_scope_label(scope_value.unwrap_or_default());
            if value.is_empty() {
                return Err(TaxonomyError::validation(
                    "Module scope requires a non-empty scope_value",
                ));
            }
            if value.chars().count() > TAXONOMY_SCOPE_VALUE_MAX_CHARS {
                return Err(TaxonomyError::validation(format!(
                    "Module scope value cannot exceed {TAXONOMY_SCOPE_VALUE_MAX_CHARS} characters after normalization",
                )));
            }
            Ok(value)
        }
    }
}

fn normalize_optional_scope_label(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect()
}

fn decode_scope_value(scope_type: TaxonomyScopeType, scope_value: &str) -> Option<String> {
    match scope_type {
        TaxonomyScopeType::Global => None,
        TaxonomyScopeType::Module => Some(scope_value.to_string()),
    }
}

pub(crate) fn normalize_non_empty_slug(value: &str) -> TaxonomyResult<String> {
    let slug = slug::slugify(value);
    if slug.is_empty() {
        return Err(TaxonomyError::validation(
            "Localized slug cannot be empty after normalization",
        ));
    }
    validate_route_key_length(&slug, "Localized slug")?;
    Ok(slug)
}

fn normalize_term_slug(value: &str) -> TaxonomyResult<String> {
    let slug = slug::slugify(value);
    if slug.is_empty() {
        return Err(TaxonomyError::validation(
            "Canonical key cannot be empty after normalization",
        ));
    }
    validate_route_key_length(&slug, "Canonical key")?;
    Ok(slug)
}

fn normalize_aliases(aliases: &[String]) -> TaxonomyResult<Vec<String>> {
    let mut normalized = Vec::with_capacity(aliases.len());
    for alias in aliases {
        let slug = slug::slugify(alias);
        if slug.is_empty() {
            continue;
        }
        validate_route_key_length(&slug, "Taxonomy alias")?;
        normalized.push(slug);
    }
    normalized.sort();
    normalized.dedup();
    Ok(normalized)
}

pub(crate) fn validate_route_key_length(value: &str, field: &str) -> TaxonomyResult<()> {
    if value.chars().count() > TAXONOMY_ROUTE_KEY_MAX_CHARS {
        return Err(TaxonomyError::validation(format!(
            "{field} cannot exceed {TAXONOMY_ROUTE_KEY_MAX_CHARS} characters after normalization",
        )));
    }
    Ok(())
}

fn resolve_aliases_for_locale(
    aliases: &[taxonomy_term_alias::Model],
    locale: &str,
    fallback_locale: Option<&str>,
) -> Vec<String> {
    for candidate in resolve_locale_candidates(locale, fallback_locale) {
        let matching = aliases
            .iter()
            .filter(|alias| alias.locale == candidate)
            .map(|alias| alias.name.clone())
            .collect::<Vec<_>>();
        if !matching.is_empty() {
            return matching;
        }
    }
    Vec::new()
}

fn resolve_locale_candidates(locale: &str, fallback_locale: Option<&str>) -> Vec<String> {
    let mut candidates = vec![locale.to_string()];
    if let Some(fallback_locale) = fallback_locale
        && fallback_locale != locale
    {
        candidates.push(fallback_locale.to_string());
    }
    if locale != PLATFORM_FALLBACK_LOCALE && fallback_locale != Some(PLATFORM_FALLBACK_LOCALE) {
        candidates.push(PLATFORM_FALLBACK_LOCALE.to_string());
    }
    candidates
}

fn locale_candidates(locale: &str) -> Vec<String> {
    if locale == PLATFORM_FALLBACK_LOCALE {
        vec![locale.to_string()]
    } else {
        vec![locale.to_string(), PLATFORM_FALLBACK_LOCALE.to_string()]
    }
}

#[cfg(test)]
mod tests {
    use rustok_core::{MigrationSource, UserRole};
    use rustok_test_utils::db::setup_test_db;
    use sea_orm::DatabaseConnection;
    use sea_orm_migration::prelude::SchemaManager;

    use super::*;
    use crate::TaxonomyModule;

    use rustok_outbox_storage::{OutboxTransport, SysEventsMigration};
    use sea_orm_migration::MigrationTrait;

    async fn setup() -> (DatabaseConnection, TaxonomyService) {
        let db = setup_test_db().await;
        let schema_manager = SchemaManager::new(&db);
        SysEventsMigration
            .up(&schema_manager)
            .await
            .expect("failed to run sys_events migration");
        for migration in TaxonomyModule.migrations() {
            migration
                .up(&schema_manager)
                .await
                .expect("failed to run taxonomy migration");
        }
        let events =
            TransactionalEventBus::new(std::sync::Arc::new(OutboxTransport::new(db.clone())));
        let service = TaxonomyService::with_event_bus(db.clone(), events);
        (db, service)
    }

    fn admin() -> SecurityContext {
        SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
    }

    #[tokio::test]
    async fn create_and_get_global_term_with_aliases() {
        let (_db, service) = setup().await;
        let tenant_id = Uuid::new_v4();
        let term_id = service
            .create_term(
                tenant_id,
                admin(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: None,
                    canonical_key: None,
                    description: Some("Systems language".to_string()),
                    aliases: vec!["rust-lang".to_string(), "rust language".to_string()],
                },
            )
            .await
            .expect("term should be created");
        let term = service
            .get_term(tenant_id, admin(), term_id, "en", Some("ru"))
            .await
            .expect("term should load");
        assert_eq!(term.kind, TaxonomyTermKind::Tag);
        assert_eq!(term.scope_type, TaxonomyScopeType::Global);
        assert_eq!(term.scope_value, None);
        assert_eq!(term.canonical_key, "rust");
        assert_eq!(term.name, "Rust");
        assert_eq!(term.slug, "rust");
        assert_eq!(
            term.aliases,
            vec!["rust-lang".to_string(), "rust-language".to_string()]
        );
    }

    #[tokio::test]
    async fn module_and_global_terms_can_share_canonical_key() {
        let (_db, service) = setup().await;
        let tenant_id = Uuid::new_v4();
        let security = admin();
        service
            .create_term(
                tenant_id,
                security.clone(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: None,
                    canonical_key: None,
                    description: None,
                    aliases: vec![],
                },
            )
            .await
            .expect("global term should be created");

        let txn = service.database().begin().await.unwrap();
        service
            .create_module_term_in_tx(
                &txn,
                tenant_id,
                TaxonomyTermKind::Tag,
                "blog",
                ModuleTermCreateInput {
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: None,
                    canonical_key: None,
                },
            )
            .await
            .expect("module term should be created");
        txn.commit().await.unwrap();
    }

    #[tokio::test]
    async fn duplicate_slug_is_rejected_within_same_scope() {
        let (_db, service) = setup().await;
        let tenant_id = Uuid::new_v4();
        let security = admin();
        service
            .create_term(
                tenant_id,
                security.clone(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: Some("systems".to_string()),
                    canonical_key: None,
                    description: None,
                    aliases: vec![],
                },
            )
            .await
            .expect("first term should be created");
        let error = service
            .create_term(
                tenant_id,
                security,
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Zig".to_string(),
                    slug: Some("systems".to_string()),
                    canonical_key: Some("zig".to_string()),
                    description: None,
                    aliases: vec![],
                },
            )
            .await
            .expect_err("duplicate localized slug should be rejected");
        assert!(matches!(error, TaxonomyError::DuplicateSlug(slug) if slug == "systems"));
    }

    #[tokio::test]
    async fn alias_cannot_shadow_another_terms_translation_slug() {
        let (_db, service) = setup().await;
        let tenant_id = Uuid::new_v4();
        let security = admin();
        service
            .create_term(
                tenant_id,
                security.clone(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: Some("systems".to_string()),
                    canonical_key: Some("rust".to_string()),
                    description: None,
                    aliases: vec![],
                },
            )
            .await
            .expect("first term should be created");
        let error = service
            .create_term(
                tenant_id,
                security,
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Zig".to_string(),
                    slug: Some("zig".to_string()),
                    canonical_key: Some("zig".to_string()),
                    description: None,
                    aliases: vec!["systems".to_string()],
                },
            )
            .await
            .expect_err("alias must not shadow another term translation slug");
        assert!(matches!(error, TaxonomyError::DuplicateAlias(alias) if alias == "systems"));
    }

    #[tokio::test]
    async fn translation_slug_cannot_shadow_another_terms_alias() {
        let (_db, service) = setup().await;
        let tenant_id = Uuid::new_v4();
        let security = admin();
        service
            .create_term(
                tenant_id,
                security.clone(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: Some("rust".to_string()),
                    canonical_key: Some("rust".to_string()),
                    description: None,
                    aliases: vec!["systems".to_string()],
                },
            )
            .await
            .expect("first term should be created");
        let error = service
            .create_term(
                tenant_id,
                security,
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Zig".to_string(),
                    slug: Some("systems".to_string()),
                    canonical_key: Some("zig".to_string()),
                    description: None,
                    aliases: vec![],
                },
            )
            .await
            .expect_err("translation slug must not shadow another term alias");
        assert!(matches!(error, TaxonomyError::DuplicateSlug(slug) if slug == "systems"));
    }

    #[tokio::test]
    async fn get_term_uses_translation_fallback() {
        let (_db, service) = setup().await;
        let tenant_id = Uuid::new_v4();
        let security = admin();
        let term_id = service
            .create_term(
                tenant_id,
                security.clone(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: None,
                    canonical_key: None,
                    description: Some("Systems language".to_string()),
                    aliases: vec!["rust language".to_string()],
                },
            )
            .await
            .expect("term should be created");
        service
            .update_term(
                tenant_id,
                term_id,
                security.clone(),
                UpdateTaxonomyTermInput {
                    locale: "ru".to_string(),
                    name: Some("Раст".to_string()),
                    slug: Some("rast".to_string()),
                    description: Some("Язык системного программирования".to_string()),
                    aliases: Some(vec!["rust-ru".to_string()]),
                },
            )
            .await
            .expect("ru translation should be added");
        let term = service
            .get_term(tenant_id, security, term_id, "de", Some("ru"))
            .await
            .expect("term should resolve with fallback");
        assert_eq!(term.requested_locale, "de");
        assert_eq!(term.effective_locale, "ru");
        assert_eq!(term.name, "Раст");
        assert_eq!(term.slug, "rast");
        assert_eq!(term.aliases, vec!["rust-ru".to_string()]);
        assert_eq!(
            term.available_locales,
            vec!["en".to_string(), "ru".to_string()]
        );
    }

    #[tokio::test]
    async fn resolve_term_for_module_prefers_module_scope_before_global() {
        let (_db, service) = setup().await;
        let tenant_id = Uuid::new_v4();
        let security = admin();
        let global_term_id = service
            .create_term(
                tenant_id,
                security.clone(),
                CreateTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    scope_type: TaxonomyScopeType::Global,
                    scope_value: None,
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: Some("rust".to_string()),
                    canonical_key: None,
                    description: None,
                    aliases: vec![],
                },
            )
            .await
            .expect("global term should be created");
        let txn = service.database().begin().await.unwrap();
        let module_term_id = service
            .create_module_term_in_tx(
                &txn,
                tenant_id,
                TaxonomyTermKind::Tag,
                "blog",
                ModuleTermCreateInput {
                    locale: "en".to_string(),
                    name: "Rust".to_string(),
                    slug: Some("rust".to_string()),
                    canonical_key: None,
                },
            )
            .await
            .expect("module term should be created");
        txn.commit().await.unwrap();
        let resolved = service
            .resolve_term_for_module(
                tenant_id,
                security,
                ResolveTaxonomyTermInput {
                    kind: TaxonomyTermKind::Tag,
                    module_slug: "blog".to_string(),
                    locale: "en".to_string(),
                    slug_or_alias: "rust".to_string(),
                    fallback_locale: Some("en".to_string()),
                },
            )
            .await
            .expect("resolve should succeed")
            .expect("term should resolve");
        assert_eq!(resolved.id, module_term_id);
        assert_ne!(resolved.id, global_term_id);
    }
}
