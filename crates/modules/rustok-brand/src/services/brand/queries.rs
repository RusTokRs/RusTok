use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseTransaction, EntityTrait,
    Order, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    sea_query::{CaseStatement, Expr, ExprTrait, Func, LikeExpr, Query},
};
use uuid::Uuid;

use crate::{
    dto::{
        BrandCategoryDto, BrandDto, BrandFilter, BrandListResponse, StorefrontBrandDirectory,
        StorefrontBrandOption,
    },
    entities::{
        brand::{Column as BrandColumn, Entity as Brand},
        brand_category::{Column as BrandCategoryColumn, Entity as BrandCategory},
        brand_translation::{Column as TranslationColumn, Entity as Translation},
    },
    error::{BrandError, BrandResult},
};

use super::{
    BrandService,
    repository::{assemble_brand_dto, assemble_brand_list, load_translations},
};

const STOREFRONT_BRAND_DIRECTORY_LIMIT: u64 =
    rustok_brand_ports::STOREFRONT_BRAND_DIRECTORY_LIMIT as u64;
const STOREFRONT_BRAND_SEARCH_BYTES: usize = 128;

fn brand_directory_pattern(search: &str) -> String {
    let mut pattern = String::from("%");
    for ch in search.chars() {
        if matches!(ch, '%' | '_' | '!') {
            pattern.push('!');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

impl BrandService {
    pub(super) async fn storefront_directory(
        &self,
        tenant_id: Uuid,
        locale: &str,
        search: Option<&str>,
    ) -> BrandResult<StorefrontBrandDirectory> {
        let search = search.map(str::trim).filter(|value| !value.is_empty());
        if tenant_id.is_nil()
            || search.is_some_and(|s| s.len() > STOREFRONT_BRAND_SEARCH_BYTES || s.contains('\0'))
        {
            return Err(BrandError::InvalidInput(
                "Invalid storefront brand directory scope or search".into(),
            ));
        }

        // Search the very name that will be displayed. Prefer the requested locale,
        // then English, then a deterministic owner translation; fall back to the slug.
        let translation_locale = Expr::col((Translation, TranslationColumn::Locale));
        let priority = CaseStatement::new()
            .case(
                Func::lower(translation_locale.clone()).eq(locale.to_ascii_lowercase()),
                0,
            )
            .case(Func::lower(translation_locale).like("en%"), 1)
            .finally(2);
        let localized_name = Query::select()
            .column((Translation, TranslationColumn::Name))
            .from(Translation)
            .and_where(
                Expr::col((Translation, TranslationColumn::BrandId))
                    .equals((Brand, BrandColumn::Id)),
            )
            .and_where(TranslationColumn::Name.ne(""))
            .order_by_expr(priority.into(), Order::Asc)
            .order_by(TranslationColumn::Locale, Order::Asc)
            .order_by(TranslationColumn::Id, Order::Asc)
            .limit(1)
            .to_owned();
        let slug = Expr::col((Brand, BrandColumn::Slug));
        let name = Func::coalesce([Expr::from(localized_name), slug.clone()]);
        let mut query = Brand::find()
            .select_only()
            .column(BrandColumn::Id)
            .expr_as(name.clone(), "display_name")
            .filter(BrandColumn::TenantId.eq(tenant_id))
            .filter(BrandColumn::IsActive.eq(true))
            .filter(BrandColumn::Id.ne(Uuid::nil()));
        if let Some(search) = search {
            let pattern = brand_directory_pattern(search);
            let folded = pattern.to_lowercase();
            query = query.filter(
                Condition::any()
                    // Preserve Unicode exact-case search on SQLite's ASCII-only lower().
                    .add(name.clone().like(LikeExpr::new(pattern).escape('!')))
                    .add(Func::lower(name).like(LikeExpr::new(folded.clone()).escape('!')))
                    .add(Func::lower(slug).like(LikeExpr::new(folded).escape('!'))),
            );
        }
        let rows = query
            .order_by_asc(Expr::col(sea_orm::sea_query::Alias::new("display_name")))
            .order_by_asc(BrandColumn::Id)
            .limit(STOREFRONT_BRAND_DIRECTORY_LIMIT + 1)
            .into_tuple::<(Uuid, String)>()
            .all(&self.db)
            .await?;
        let limit = STOREFRONT_BRAND_DIRECTORY_LIMIT as usize;
        let has_more = rows.len() > limit;
        let entries = rows
            .into_iter()
            .take(limit)
            .filter_map(|(id, name)| {
                let name = name.trim();
                (!name.is_empty()).then(|| StorefrontBrandOption {
                    id,
                    name: name.into(),
                })
            })
            .collect();
        Ok(StorefrontBrandDirectory { entries, has_more })
    }

    pub(super) async fn get_brand(
        &self,
        tenant_id: Uuid,
        id: Uuid,
        locale: Option<&str>,
    ) -> BrandResult<BrandDto> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Brand ID cannot be nil".to_string(),
            ));
        }

        let brand = Brand::find_by_id(id)
            .filter(BrandColumn::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(BrandError::NotFound(id))?;

        let translations = load_translations(&self.db, id).await?;

        Ok(assemble_brand_dto(brand, translations, locale))
    }

    pub(super) async fn get_brand_by_slug(
        &self,
        tenant_id: Uuid,
        slug: &str,
        locale: Option<&str>,
    ) -> BrandResult<BrandDto> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        let clean_slug = slug.trim().to_lowercase();
        if clean_slug.is_empty() {
            return Err(BrandError::InvalidInput("Slug cannot be empty".to_string()));
        }

        let brand = Brand::find()
            .filter(BrandColumn::TenantId.eq(tenant_id))
            .filter(BrandColumn::Slug.eq(&clean_slug))
            .one(&self.db)
            .await?
            .ok_or_else(|| BrandError::SlugNotFound(slug.to_string()))?;

        let translations = load_translations(&self.db, brand.id).await?;

        Ok(assemble_brand_dto(brand, translations, locale))
    }

    pub(super) async fn list_brands(
        &self,
        tenant_id: Uuid,
        filter: BrandFilter,
        page: u64,
        per_page: u64,
        locale: Option<&str>,
    ) -> BrandResult<BrandListResponse> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        let page = if page == 0 { 1 } else { page };
        let per_page = if per_page == 0 {
            20
        } else {
            std::cmp::min(per_page, 100)
        };

        let mut query = Brand::find().filter(BrandColumn::TenantId.eq(tenant_id));

        if let Some(active) = filter.is_active {
            query = query.filter(BrandColumn::IsActive.eq(active));
        }

        if let Some(ref search) = filter.search {
            let s = search.trim();
            if !s.is_empty() {
                let bounded_s = &s[..s.floor_char_boundary(100)];
                query = query.filter(BrandColumn::Slug.contains(bounded_s));
            }
        }

        if let Some(cat_id) = filter.category_id {
            let brand_ids: Vec<Uuid> = BrandCategory::find()
                .filter(BrandCategoryColumn::TenantId.eq(tenant_id))
                .filter(BrandCategoryColumn::CategoryId.eq(cat_id))
                .all(&self.db)
                .await?
                .into_iter()
                .map(|bc| bc.brand_id)
                .collect();
            query = query.filter(BrandColumn::Id.is_in(brand_ids));
        }

        query = query.order_by(BrandColumn::Slug, Order::Asc);

        let paginator = query.paginate(&self.db, per_page);
        let total = paginator.num_items().await?;
        // An out-of-range page is empty. Do not pass an unbounded page
        // index to the paginator's offset multiplication.
        let brands = if page <= total.div_ceil(per_page) {
            paginator.fetch_page(page - 1).await?
        } else {
            Vec::new()
        };

        let items = assemble_brand_list(&self.db, brands, locale).await?;

        Ok(BrandListResponse {
            items,
            total,
            page,
            per_page,
        })
    }

    pub(super) async fn list_categories_for_brand(
        &self,
        tenant_id: Uuid,
        brand_id: Uuid,
    ) -> BrandResult<Vec<BrandCategoryDto>> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if brand_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Brand ID cannot be nil".to_string(),
            ));
        }

        let links = BrandCategory::find()
            .filter(BrandCategoryColumn::TenantId.eq(tenant_id))
            .filter(BrandCategoryColumn::BrandId.eq(brand_id))
            .all(&self.db)
            .await?;

        Ok(links
            .into_iter()
            .map(|m| BrandCategoryDto {
                id: m.id,
                tenant_id: m.tenant_id,
                brand_id: m.brand_id,
                category_id: m.category_id,
                is_featured: m.is_featured,
                created_at: m.created_at.into(),
            })
            .collect())
    }

    pub(super) async fn validate_brand_ids(
        &self,
        tenant_id: Uuid,
        brand_ids: &[Uuid],
    ) -> BrandResult<Vec<Uuid>> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if brand_ids.is_empty() {
            return Ok(Vec::new());
        }

        let valid_rows = active_brand_references(tenant_id, brand_ids)
            .all(&self.db)
            .await?;

        Ok(valid_rows.into_iter().map(|b| b.id).collect())
    }

    pub(super) async fn get_brands_batch(
        &self,
        tenant_id: Uuid,
        brand_ids: &[Uuid],
        locale: Option<&str>,
    ) -> BrandResult<Vec<BrandDto>> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if brand_ids.is_empty() {
            return Ok(Vec::new());
        }

        let brands = Brand::find()
            .filter(BrandColumn::TenantId.eq(tenant_id))
            .filter(BrandColumn::Id.is_in(brand_ids.to_vec()))
            .all(&self.db)
            .await?;

        let mut map: std::collections::HashMap<Uuid, BrandDto> =
            assemble_brand_list(&self.db, brands, locale)
                .await?
                .into_iter()
                .map(|brand| (brand.id, brand))
                .collect();

        let ordered = brand_ids.iter().filter_map(|id| map.remove(id)).collect();

        Ok(ordered)
    }

    pub(super) async fn list_brands_for_category(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        locale: Option<&str>,
    ) -> BrandResult<Vec<BrandDto>> {
        if tenant_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Tenant ID cannot be nil".to_string(),
            ));
        }
        if category_id.is_nil() {
            return Err(BrandError::InvalidInput(
                "Category ID cannot be nil".to_string(),
            ));
        }

        let brands = Brand::find()
            .inner_join(BrandCategory)
            .filter(BrandColumn::TenantId.eq(tenant_id))
            .filter(BrandColumn::IsActive.eq(true))
            .filter(BrandCategoryColumn::TenantId.eq(tenant_id))
            .filter(BrandCategoryColumn::CategoryId.eq(category_id))
            .order_by_desc(BrandCategoryColumn::IsFeatured)
            .order_by_asc(BrandColumn::Slug)
            .order_by_asc(BrandColumn::Id)
            .all(&self.db)
            .await?;

        assemble_brand_list(&self.db, brands, locale).await
    }
}

fn active_brand_references(tenant_id: Uuid, brand_ids: &[Uuid]) -> sea_orm::Select<Brand> {
    Brand::find()
        .filter(BrandColumn::TenantId.eq(tenant_id))
        .filter(BrandColumn::IsActive.eq(true))
        .filter(BrandColumn::Id.is_in(brand_ids.to_vec()))
        .order_by_asc(BrandColumn::Id)
}

pub(super) struct NativeBrandReferenceReader;

#[async_trait::async_trait]
impl rustok_brand_ports::BrandReferenceReadPort<DatabaseTransaction>
    for NativeBrandReferenceReader
{
    async fn validate_brand_ids_in(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        brand_ids: &[Uuid],
    ) -> Result<rustok_brand_ports::BrandReferenceAdmission, rustok_api::PortError> {
        use rustok_api::PortError;
        use rustok_brand_ports::BrandReferenceAdmission;
        if tenant_id.is_nil() || brand_ids.iter().any(Uuid::is_nil) {
            return Err(PortError::validation(
                "brand.reference_invalid",
                "Invalid Brand reference",
            ));
        }
        if brand_ids.is_empty() {
            return Ok(BrandReferenceAdmission {
                tenant_id,
                brand_ids: Vec::new(),
            });
        }

        let query = active_brand_references(tenant_id, brand_ids);
        let rows = match transaction.get_database_backend() {
            DatabaseBackend::Postgres => query.lock_shared().all(transaction).await,
            DatabaseBackend::Sqlite => {
                // SQLite serializes writers. Reserve the writer before reading, even
                // when the caller has not yet acquired its own write fence.
                use sea_orm::sea_query::Expr;
                Brand::update_many()
                    .col_expr(BrandColumn::UpdatedAt, Expr::col(BrandColumn::UpdatedAt))
                    .filter(BrandColumn::TenantId.eq(tenant_id))
                    .filter(BrandColumn::Id.is_in(brand_ids.to_vec()))
                    .exec(transaction)
                    .await
                    .map_err(|error| {
                        tracing::warn!(%error, "Brand reference fence unavailable");
                        PortError::unavailable(
                            "brand.reference_unavailable",
                            "Brand reference unavailable",
                        )
                    })?;
                query.all(transaction).await
            }
            _ => {
                return Err(PortError::unavailable(
                    "brand.reference_unavailable",
                    "Brand reference unavailable",
                ));
            }
        }
        .map_err(|error| {
            tracing::warn!(%error, "Brand reference read unavailable");
            PortError::unavailable("brand.reference_unavailable", "Brand reference unavailable")
        })?;

        Ok(BrandReferenceAdmission {
            tenant_id,
            brand_ids: rows.into_iter().map(|row| row.id).collect(),
        })
    }
}
