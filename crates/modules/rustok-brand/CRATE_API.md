# CRATE_API: rustok-brand

Canonical public contract and domain architecture specification for `rustok-brand`.

---

## Public Modules
- `dto`: Input and output data transfer objects (`BrandDto`, `BrandCategoryDto`, `CreateBrandInput`, `UpdateBrandInput`, `BrandFilter`).
- `error`: Strongly typed domain error variants (`BrandError`, `BrandResult`).
- `migrations`: SeaORM migration chain for brand schemas.
- `module`: Lifecycle descriptor `BrandModule` implementing `RusToKModule`.
- `ports`: Runtime owner CRUD and directory/read traits `BrandPort` and `BrandReadPort`.
- [`rustok-brand-ports`](ports/README.md): Published storage-neutral `BrandReferenceReadPort<Tx>`, `BrandCatalogReadPort`, `BrandCatalogWritePort`, canonical DTOs, scoped key and logo validation; Brand runtime implements the bindings.
- `services`: Domain service layer (`BrandService`).

## Platform Capability Bindings

- **Module Identifier:** `brand`
- **Module Name:** `Brand`
- **Module Kind:** `ModuleKind::Optional`
- **Crate Version:** `0.1.0` (workspace)
- **Permissions:**
  - `Permission::PRODUCTS_READ`
  - `Permission::PRODUCTS_UPDATE`
- **Migration Source:**
  - `m20260915_000001_create_brands`
  - `m20261104_000002_create_brand_categories`
  - `m20261126_000003_drop_brand_products`
  - Upstream dependencies: `m20250130_000012_create_commerce_products`, `m20261104_000039_create_product_brands`

---

## Domain Collaborations

- **Upstream Modules:**
  - `rustok-core`: Common module lifecycle traits (`RusToKModule`, `MigrationSource`, `ModuleKind`, `ModuleHealth`).
  - `rustok-api`: Standard permission definitions (`Permission`).
- **Downstream Consumers:**
  - `rustok-product`: Native association writes consume selected `BrandReferenceReadPort<Tx>` from the pure ports package. It returns only active tenant-scoped IDs, with the native mutation fence held until transaction completion. Commerce consumes selected public catalog reads and receipt-bound commands; the existing runtime read trait remains as owner-local/legacy compatibility.
  - `rustok-commerce`: Exposes brand queries and mutations via GraphQL.
- **Persistence Layer:**
  - SeaORM entities: `brand`, `brand_translation`, `brand_category`.
  - Multi-tenant tenant scoping across all tables.

---

## Minimum Contract Set

- **Published `BrandReferenceReadPort<Tx>`**: validates requested active Brand
  identities in the borrowed native owner transaction; publication is storage-neutral.
  The Product owner checks exact tenant/set correlation before replacing links.
  No remote transaction adapter is advertised. The host selects
  `in_process_brand_reference_port()` only if Brand is selected.

- **`BrandPort` Trait:**
  ```rust
  #[async_trait]
  pub trait BrandPort: Send + Sync {
      async fn get_brand(&self, tenant_id: Uuid, id: Uuid, locale: Option<&str>) -> BrandResult<BrandDto>;
      async fn get_brand_by_slug(&self, tenant_id: Uuid, slug: &str, locale: Option<&str>) -> BrandResult<BrandDto>;
      async fn list_brands(&self, tenant_id: Uuid, filter: BrandFilter, page: u64, per_page: u64, locale: Option<&str>) -> BrandResult<BrandListResponse>;
      async fn create_brand(&self, tenant_id: Uuid, input: CreateBrandInput) -> BrandResult<BrandDto>;
      async fn update_brand(&self, tenant_id: Uuid, id: Uuid, input: UpdateBrandInput) -> BrandResult<BrandDto>;
      async fn delete_brand(&self, tenant_id: Uuid, id: Uuid) -> BrandResult<()>;

      // Category scoping
      async fn assign_brand_category(&self, tenant_id: Uuid, brand_id: Uuid, category_id: Uuid, is_featured: bool) -> BrandResult<()>;
      async fn unassign_brand_category(&self, tenant_id: Uuid, brand_id: Uuid, category_id: Uuid) -> BrandResult<()>;
      async fn list_categories_for_brand(&self, tenant_id: Uuid, brand_id: Uuid) -> BrandResult<Vec<BrandCategoryDto>>;
  }
  ```

- **`BrandReadPort` Trait:**
  ```rust
  #[async_trait]
  pub trait BrandReadPort: Send + Sync {
      async fn storefront_directory(&self, tenant_id: Uuid, locale: &str, search: Option<&str>) -> BrandResult<StorefrontBrandDirectory>;
      async fn validate_brand_ids(&self, tenant_id: Uuid, brand_ids: &[Uuid]) -> BrandResult<Vec<Uuid>>;
      async fn get_brand(&self, tenant_id: Uuid, id: Uuid, locale: Option<&str>) -> BrandResult<Option<BrandDto>>;
      async fn get_brands_batch(&self, tenant_id: Uuid, brand_ids: &[Uuid], locale: Option<&str>) -> BrandResult<Vec<BrandDto>>;
      async fn list_brands_for_category(&self, tenant_id: Uuid, category_id: Uuid, locale: Option<&str>) -> BrandResult<Vec<BrandDto>>;
  }
  ```

---

The storefront directory returns at most 24 active tenant Brands with only
their public ID and localized display name. Its optional search matches the
displayed name or the owner slug literally. `has_more` means the display page
was bounded, not that any item has a product in the current result grid. Both
storefront transports admit the Brand and Product modules for the channel
before requesting this selector projection.

### Input DTOs/Commands

- `CreateBrandInput`: Slug (trimmed/lowercased), optional logo and banner media UUIDs, website URL, active status flag, metadata JSON, and localized translations (`BrandTranslationInput`).
- `UpdateBrandInput`: Optional replacement fields for slug, logo, banner, website, active status, metadata, and localized translations.
- `BrandFilter`: Optional search string (matching slug), active status filter, and category scoping filter (`category_id`).
- `BrandDto`: Brand projection including localized name, description, media IDs, website URL, and translation records.
- `BrandCategoryDto`: Relational mapping between brand and category with `is_featured` flag.
- `BrandTranslationInput` / `BrandTranslationDto`: Localized content (locale, name, description).

---

### Domain Invariants

- **Tenant Scoping:** Brand reads and writes scope base rows and associations by `tenant_id`. Translation rows are scoped through their owning brand.
- **Slug Uniqueness:** Brand slugs must be unique within a given tenant. Slugs are trimmed and normalized to lowercase.
- **Slug Non-Empty:** Empty or whitespace-only slugs are strictly rejected with `BrandError::InvalidInput`.
- **Locale Resolution Fallback:** When a specific locale is requested, translation lookup matches requested locale first, then falls back to English (`en*`), then the first available translation, or defaults to the brand slug if no translation exists.
- **Category Scoping:** Brands can be assigned to multiple categories (M:N) via `brand_categories`. The category read returns only active brands in the tenant, with featured memberships first and ties ordered by slug and ID. General owner lookups and ID batches can still return inactive brands.

---

### Events / Outbox Side Effects

- Brand mutations (creation, update, deletion) are atomically transacted in PostgreSQL/SQLite with sealed `BrandLifecycleEvent` facts. Tenant and actor belong to the envelope. The host must supply the selected transactional writer; unavailable publication rolls back. `brand.deleted` requires acknowledged module delivery before the relay settles it.

---

### Errors / Failure Codes

- `BrandError::NotFound(Uuid)`: Brand not found by UUID for the given tenant.
- `BrandError::SlugNotFound(String)`: Brand not found by slug for the given tenant.
- `BrandError::SlugAlreadyExists(String)`: Duplicate slug within the same tenant.
- `BrandError::InvalidInput(String)`: Invalid input payload (empty slug, invalid values).
- `BrandError::InvalidLogo`: Provided ID does not identify a public image in the tenant.
- `BrandError::LogoUnavailable`: Media could not confirm an assignment; no write was made.
- `BrandError::Database(DbErr)`: Database query or transaction failure.
- `BrandError::Outbox(String)`: Outbox dispatch or publishing failure.
- `BrandError::Receipt(PortError)`: Shared owner-operation receipt failure, mapped to the portable typed error.
