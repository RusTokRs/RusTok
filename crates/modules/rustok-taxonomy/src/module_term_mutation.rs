use chrono::{DateTime, Utc};
use rustok_api::locale::normalize_locale_code;
use rustok_core::SecurityContext;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseTransaction, EntityTrait, QueryFilter,
    QuerySelect, sea_query::Expr,
};
use uuid::Uuid;

use crate::dto::{TaxonomyScopeType, TaxonomyTermKind};
use crate::entities::{taxonomy_term, taxonomy_term_alias, taxonomy_term_translation};
use crate::error::{TaxonomyError, TaxonomyResult};
use crate::normalization::{TAXONOMY_ROUTE_KEY_MAX_CHARS, TAXONOMY_SCOPE_VALUE_MAX_CHARS};
use crate::route_key_registry::ensure_route_key_available_in_tx;
use crate::translation_evidence::{TranslationChangeEvidence, record_translation_change_in_tx};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleTermCreateInput {
    pub locale: String,
    pub name: String,
    pub slug: Option<String>,
    pub canonical_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleTermUpdateInput {
    pub locale: String,
    pub name: Option<String>,
    pub slug: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleTermMutationResult {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub locale: String,
    pub effective_locale: String,
    pub name: String,
    pub slug: String,
    pub created_at: DateTime<Utc>,
}

pub async fn update_module_term_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
    _security: &SecurityContext,
    kind: TaxonomyTermKind,
    module_slug: &str,
    input: ModuleTermUpdateInput,
) -> TaxonomyResult<ModuleTermMutationResult> {
    let module_scope = normalize_module_scope(module_slug)?;
    let locale = normalize_locale(&input.locale)?;
    let term = find_module_term_in_tx(txn, tenant_id, term_id, kind, &module_scope).await?;
    let now = Utc::now();

    let existing_translation = taxonomy_term_translation::Entity::find()
        .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
        .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term_translation::Column::Locale.eq(&locale))
        .one(txn)
        .await?;

    let (name, slug, target_revision) = match existing_translation {
        Some(existing) => {
            let name = input.name.clone().unwrap_or_else(|| existing.name.clone());
            validate_term_name(&name)?;
            let slug = match input.slug.as_deref() {
                Some(slug) => normalize_non_empty_slug(slug)?,
                None if input.name.is_some() => normalize_non_empty_slug(&name)?,
                None => existing.slug.clone(),
            };
            ensure_route_key_available_in_tx(
                txn,
                tenant_id,
                kind,
                TaxonomyScopeType::Module,
                &module_scope,
                &locale,
                &slug,
                Some(term_id),
            )
            .await?;

            sync_module_term_slug_history_in_tx(txn, &existing, &slug, now.fixed_offset()).await?;

            let revision = next_translation_revision(term_id, &locale, existing.revision)?;
            let updated = taxonomy_term_translation::Entity::update_many()
                .col_expr(
                    taxonomy_term_translation::Column::Name,
                    Expr::value(name.clone()),
                )
                .col_expr(
                    taxonomy_term_translation::Column::Slug,
                    Expr::value(slug.clone()),
                )
                .col_expr(
                    taxonomy_term_translation::Column::Revision,
                    Expr::value(revision),
                )
                .col_expr(
                    taxonomy_term_translation::Column::UpdatedAt,
                    Expr::value(now.fixed_offset()),
                )
                .filter(taxonomy_term_translation::Column::Id.eq(existing.id))
                .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
                .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
                .filter(taxonomy_term_translation::Column::Revision.eq(existing.revision))
                .exec(txn)
                .await?;
            if updated.rows_affected != 1 {
                return Err(TaxonomyError::conflict(
                    "taxonomy term translation changed before the module update could commit",
                ));
            }

            (name, slug, revision)
        }
        None => {
            let name = input.name.clone().ok_or_else(|| {
                TaxonomyError::validation("Name is required when adding a new locale")
            })?;
            validate_term_name(&name)?;
            let slug = normalize_non_empty_slug(input.slug.as_deref().unwrap_or(&name))?;
            ensure_route_key_available_in_tx(
                txn,
                tenant_id,
                kind,
                TaxonomyScopeType::Module,
                &module_scope,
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
                name: Set(name.clone()),
                slug: Set(slug.clone()),
                description: Set(None),
                revision: Set(1),
                created_at: Set(now.fixed_offset()),
                updated_at: Set(now.fixed_offset()),
            }
            .insert(txn)
            .await?;

            (name, slug, 1)
        }
    };

    let resource_revision = next_term_revision(&term)?;
    let updated = taxonomy_term::Entity::update_many()
        .col_expr(
            taxonomy_term::Column::Revision,
            Expr::value(resource_revision),
        )
        .col_expr(
            taxonomy_term::Column::UpdatedAt,
            Expr::value(now.fixed_offset()),
        )
        .filter(taxonomy_term::Column::Id.eq(term_id))
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(kind))
        .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
        .filter(taxonomy_term::Column::ScopeValue.eq(&module_scope))
        .filter(taxonomy_term::Column::Revision.eq(term.revision))
        .exec(txn)
        .await?;
    if updated.rows_affected != 1 {
        return Err(TaxonomyError::conflict(
            "taxonomy term changed before the module update could commit",
        ));
    }

    record_translation_change_in_tx(
        txn,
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

    Ok(ModuleTermMutationResult {
        id: term_id,
        tenant_id,
        locale: locale.clone(),
        effective_locale: locale,
        name,
        slug,
        created_at: term.created_at.with_timezone(&Utc),
    })
}

pub async fn lock_module_term_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
    kind: TaxonomyTermKind,
    module_slug: &str,
) -> TaxonomyResult<()> {
    let module_scope = normalize_module_scope(module_slug)?;
    taxonomy_term::Entity::find_by_id(term_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(kind))
        .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
        .filter(taxonomy_term::Column::ScopeValue.eq(&module_scope))
        .lock_exclusive()
        .one(txn)
        .await?
        .ok_or(TaxonomyError::TermNotFound(term_id))?;
    Ok(())
}

/// Update alias reservations while the owner holds the term writer lock.
pub(crate) async fn sync_module_term_slug_history_in_tx(
    txn: &DatabaseTransaction,
    existing: &taxonomy_term_translation::Model,
    slug: &str,
    now: DateTime<chrono::FixedOffset>,
) -> TaxonomyResult<()> {
    let tenant_id = existing.tenant_id;
    let term_id = existing.term_id;
    let locale = &existing.locale;
    taxonomy_term_alias::Entity::delete_many()
        .filter(taxonomy_term_alias::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term_alias::Column::TermId.eq(term_id))
        .filter(taxonomy_term_alias::Column::Locale.eq(locale))
        .filter(taxonomy_term_alias::Column::Slug.eq(slug))
        .exec(txn)
        .await?;

    if existing.slug != slug {
        let has_existing_alias = taxonomy_term_alias::Entity::find()
            .filter(taxonomy_term_alias::Column::TenantId.eq(tenant_id))
            .filter(taxonomy_term_alias::Column::TermId.eq(term_id))
            .filter(taxonomy_term_alias::Column::Locale.eq(locale))
            .filter(taxonomy_term_alias::Column::Slug.eq(&existing.slug))
            .one(txn)
            .await?
            .is_some();
        if !has_existing_alias {
            taxonomy_term_alias::ActiveModel {
                id: Set(Uuid::new_v4()),
                term_id: Set(term_id),
                tenant_id: Set(tenant_id),
                locale: Set(locale.clone()),
                name: Set(existing.slug.clone()),
                slug: Set(existing.slug.clone()),
                created_at: Set(now),
            }
            .insert(txn)
            .await?;
        }
    }
    Ok(())
}

pub async fn delete_module_term_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
    _security: &SecurityContext,
    kind: TaxonomyTermKind,
    module_slug: &str,
) -> TaxonomyResult<()> {
    let module_scope = normalize_module_scope(module_slug)?;
    let term = find_module_term_in_tx(txn, tenant_id, term_id, kind, &module_scope).await?;
    // This generic transaction-bound API has no admitted Events writer.
    // Do not let a module bypass protected Category deletion via term CRUD.
    let media_deletion = if kind == TaxonomyTermKind::Category {
        Some(
            crate::category_presentation::CategoryMediaDeletion::capture_in_tx(
                txn,
                tenant_id,
                term_id,
                _security.user_id,
                None,
            )
            .await?,
        )
    } else {
        None
    };
    let translations = taxonomy_term_translation::Entity::find()
        .filter(taxonomy_term_translation::Column::TermId.eq(term_id))
        .filter(taxonomy_term_translation::Column::TenantId.eq(tenant_id))
        .all(txn)
        .await?;
    let deletion_translation = translations.iter().min_by(|left, right| {
        left.locale
            .cmp(&right.locale)
            .then_with(|| left.id.cmp(&right.id))
    });
    let locale = deletion_translation
        .map(|translation| translation.locale.as_str())
        .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE);
    let target_revision = deletion_translation
        .map(|translation| translation.revision)
        .unwrap_or_default();
    let resource_revision = next_term_revision(&term)?;

    record_translation_change_in_tx(
        txn,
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

    let deleted = taxonomy_term::Entity::delete_many()
        .filter(taxonomy_term::Column::Id.eq(term_id))
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(kind))
        .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
        .filter(taxonomy_term::Column::ScopeValue.eq(&module_scope))
        .filter(taxonomy_term::Column::Revision.eq(term.revision))
        .exec(txn)
        .await?;
    if deleted.rows_affected != 1 {
        return Err(TaxonomyError::conflict(
            "taxonomy term changed before the module deletion could commit",
        ));
    }
    if let Some(media_deletion) = media_deletion {
        media_deletion.finish_in_tx(txn).await?;
    }

    Ok(())
}

async fn find_module_term_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    term_id: Uuid,
    kind: TaxonomyTermKind,
    module_scope: &str,
) -> TaxonomyResult<taxonomy_term::Model> {
    taxonomy_term::Entity::find_by_id(term_id)
        .filter(taxonomy_term::Column::TenantId.eq(tenant_id))
        .filter(taxonomy_term::Column::Kind.eq(kind))
        .filter(taxonomy_term::Column::ScopeType.eq(TaxonomyScopeType::Module))
        .filter(taxonomy_term::Column::ScopeValue.eq(module_scope))
        .lock_exclusive()
        .one(txn)
        .await?
        .ok_or(TaxonomyError::TermNotFound(term_id))
}

fn normalize_locale(locale: &str) -> TaxonomyResult<String> {
    normalize_locale_code(locale).ok_or_else(|| TaxonomyError::validation("Invalid locale"))
}

fn normalize_module_scope(module_slug: &str) -> TaxonomyResult<String> {
    let value = module_slug
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
        .collect::<String>();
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

fn normalize_non_empty_slug(value: &str) -> TaxonomyResult<String> {
    let slug = slug::slugify(value);
    if slug.is_empty() {
        return Err(TaxonomyError::validation(
            "Localized slug cannot be empty after normalization",
        ));
    }
    if slug.chars().count() > TAXONOMY_ROUTE_KEY_MAX_CHARS {
        return Err(TaxonomyError::validation(format!(
            "Localized slug cannot exceed {TAXONOMY_ROUTE_KEY_MAX_CHARS} characters after normalization",
        )));
    }
    Ok(slug)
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
