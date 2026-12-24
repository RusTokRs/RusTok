//! Product-owned catalog input grammar, independent of owner runtime/storage.
use crate::{
    AdminProductListQuery, MAX_ATTRIBUTE_FILTER_CODE_LENGTH, MAX_ATTRIBUTE_FILTER_ENTRIES,
    MAX_ATTRIBUTE_FILTER_VALUE_LENGTH, MAX_ATTRIBUTE_FILTERS, ProductAttributeFilter,
    StorefrontProductListQuery, StorefrontProductSortBy, StorefrontProductSortDirection,
};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ProductQueryInputError(pub String);
pub type ProductQueryResult<T> = Result<T, ProductQueryInputError>;

/// Maximum effective Storefront Product title-search input in UTF-8 bytes.
pub const MAX_STOREFRONT_PRODUCT_SEARCH_BYTES: usize = 1022;

pub fn parse_storefront_sort_by(
    value: Option<String>,
) -> ProductQueryResult<StorefrontProductSortBy> {
    match value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("published_at") => Ok(StorefrontProductSortBy::PublishedAt),
        Some("created_at") => Ok(StorefrontProductSortBy::CreatedAt),
        Some(_) => Err(ProductQueryInputError(
            "sort_by must be `published_at` or `created_at`".to_string(),
        )),
    }
}

pub fn parse_storefront_sort_direction(
    value: Option<String>,
) -> ProductQueryResult<StorefrontProductSortDirection> {
    match value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("desc") => Ok(StorefrontProductSortDirection::Desc),
        Some("asc") => Ok(StorefrontProductSortDirection::Asc),
        Some(_) => Err(ProductQueryInputError(
            "sort_direction must be `asc` or `desc`".to_string(),
        )),
    }
}

pub fn parse_product_attribute_filter(value: String) -> ProductQueryResult<ProductAttributeFilter> {
    let (code, raw_value) = value.split_once('=').ok_or_else(|| {
        ProductQueryInputError("attribute_filters entries must use `code=value`".to_string())
    })?;
    let filter = ProductAttributeFilter {
        code: code.trim().to_string(),
        value: raw_value.trim().to_string(),
    };
    validate_attribute_filter(&filter)?;
    Ok(filter)
}

fn validate_attribute_filter(filter: &ProductAttributeFilter) -> ProductQueryResult<()> {
    let code = filter.code.as_str();
    if code.is_empty()
        || code.len() > MAX_ATTRIBUTE_FILTER_CODE_LENGTH
        || !code
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return Err(ProductQueryInputError(
            "attribute filter code must contain 1..128 ASCII letters, digits, `_`, or `-`"
                .to_string(),
        ));
    }
    if filter.value.is_empty() || filter.value.len() > MAX_ATTRIBUTE_FILTER_VALUE_LENGTH {
        return Err(ProductQueryInputError(
            "attribute filter value must contain 1..512 characters".to_string(),
        ));
    }
    if filter.value.contains('\0') {
        return Err(ProductQueryInputError(
            "attribute filter value must not contain NUL".to_string(),
        ));
    }
    Ok(())
}

/// One attribute of a list query together with every value the caller selected for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductAttributeFilterSelection {
    pub code: String,
    pub values: Vec<String>,
}

/// Groups `code=value` entries into one selection per attribute code, keeping first-seen order.
pub fn group_product_attribute_filters(
    filters: &[ProductAttributeFilter],
) -> Vec<ProductAttributeFilterSelection> {
    let mut selections: Vec<ProductAttributeFilterSelection> = Vec::new();
    for filter in filters {
        match selections
            .iter_mut()
            .find(|selection| selection.code.eq_ignore_ascii_case(filter.code.as_str()))
        {
            Some(selection) => {
                if !selection.values.iter().any(|value| value == &filter.value) {
                    selection.values.push(filter.value.clone());
                }
            }
            None => selections.push(ProductAttributeFilterSelection {
                code: filter.code.clone(),
                values: vec![filter.value.clone()],
            }),
        }
    }
    selections
}

/// Validates every `code=value` entry and both list limits.
pub fn validate_product_attribute_filters(
    filters: &[ProductAttributeFilter],
) -> ProductQueryResult<()> {
    if filters.len() > MAX_ATTRIBUTE_FILTER_ENTRIES {
        return Err(ProductQueryInputError(format!(
            "attribute_filters supports at most {MAX_ATTRIBUTE_FILTER_ENTRIES} code=value entries"
        )));
    }
    for filter in filters {
        validate_attribute_filter(filter)?;
    }
    let selection_count = group_product_attribute_filters(filters).len();
    if selection_count > MAX_ATTRIBUTE_FILTERS {
        return Err(ProductQueryInputError(format!(
            "attribute_filters supports at most {MAX_ATTRIBUTE_FILTERS} attributes"
        )));
    }
    Ok(())
}

fn parse_attribute_filters(values: Vec<String>) -> ProductQueryResult<Vec<ProductAttributeFilter>> {
    let filters = values
        .into_iter()
        .map(parse_product_attribute_filter)
        .collect::<ProductQueryResult<Vec<_>>>()?;
    validate_product_attribute_filters(&filters)?;
    Ok(filters)
}

pub trait StorefrontProductListQueryInputExt: Sized {
    fn try_new(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> ProductQueryResult<Self>;

    fn try_new_with_attribute_filters(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> ProductQueryResult<Self>;

    fn try_from_transport(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> ProductQueryResult<Self>;

    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> ProductQueryResult<Self>;

    fn with_currency_code(self, currency: Option<String>) -> ProductQueryResult<Self>;
}

impl StorefrontProductListQueryInputExt for StorefrontProductListQuery {
    fn with_currency_code(mut self, currency: Option<String>) -> ProductQueryResult<Self> {
        let currency = currency
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Some(ref code) = currency
            && (code.len() != 3 || !code.chars().all(|ch| ch.is_ascii_alphabetic()))
        {
            return Err(ProductQueryInputError(
                "currency_code must be a 3-letter ISO code".to_string(),
            ));
        }
        self.currency_code = currency.map(|value| value.to_ascii_uppercase());
        Ok(self)
    }

    fn try_new(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> ProductQueryResult<Self> {
        Self::try_new_with_attribute_filters(
            search,
            category_id,
            sort_by,
            sort_direction,
            Vec::new(),
        )
    }

    fn try_new_with_attribute_filters(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> ProductQueryResult<Self> {
        Ok(Self {
            search: normalize_storefront_product_search(search)?,
            category_id,
            sort_by: parse_storefront_sort_by(sort_by)?,
            sort_direction: parse_storefront_sort_direction(sort_direction)?,
            attribute_filters: parse_attribute_filters(attribute_filters)?,
            ..Self::default()
        })
    }

    fn try_from_transport(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> ProductQueryResult<Self> {
        Self::try_from_transport_with_attribute_filters(
            search,
            category_id,
            sort_by,
            sort_direction,
            Vec::new(),
        )
    }

    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> ProductQueryResult<Self> {
        Self::try_new_with_attribute_filters(
            search,
            parse_optional_uuid(category_id, "category_id")?,
            sort_by,
            sort_direction,
            attribute_filters,
        )
    }
}

pub trait AdminProductListQueryInputExt: Sized {
    fn try_from_transport(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> ProductQueryResult<Self>;

    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> ProductQueryResult<Self>;
}

impl AdminProductListQueryInputExt for AdminProductListQuery {
    fn try_from_transport(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> ProductQueryResult<Self> {
        Self::try_from_transport_with_attribute_filters(
            search,
            status,
            category_id,
            sort_by,
            sort_direction,
            Vec::new(),
        )
    }

    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> ProductQueryResult<Self> {
        let status = normalize_optional_text(status)
            .map(|value| match value.to_ascii_lowercase().as_str() {
                "draft" => Ok(crate::ProductStatus::Draft),
                "active" => Ok(crate::ProductStatus::Active),
                "archived" => Ok(crate::ProductStatus::Archived),
                _ => Err(ProductQueryInputError(
                    "status must be `draft`, `active`, or `archived`".to_string(),
                )),
            })
            .transpose()?;
        Ok(Self {
            search: normalize_storefront_product_search(search)?,
            status,
            category_id: parse_optional_uuid(category_id, "category_id")?,
            sort_by: parse_storefront_sort_by(sort_by)?,
            sort_direction: parse_storefront_sort_direction(sort_direction)?,
            attribute_filters: parse_attribute_filters(attribute_filters)?,
        })
    }
}

pub fn effective_product_title_search(search: Option<&str>) -> Option<&str> {
    search.map(str::trim).filter(|search| !search.is_empty())
}

pub fn validate_storefront_product_search(search: Option<&str>) -> ProductQueryResult<()> {
    let Some(search) = effective_product_title_search(search) else {
        return Ok(());
    };
    if search.contains('\0') {
        return Err(ProductQueryInputError(
            "search must not contain NUL".to_string(),
        ));
    }
    if search.len() > MAX_STOREFRONT_PRODUCT_SEARCH_BYTES {
        return Err(ProductQueryInputError(format!(
            "search must contain at most {MAX_STOREFRONT_PRODUCT_SEARCH_BYTES} UTF-8 bytes"
        )));
    }
    Ok(())
}

fn normalize_storefront_product_search(
    value: Option<String>,
) -> ProductQueryResult<Option<String>> {
    let search = effective_product_title_search(value.as_deref());
    validate_storefront_product_search(search)?;
    Ok(search.map(str::to_owned))
}

fn normalize_optional_text(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_optional_uuid(value: Option<String>, field: &str) -> ProductQueryResult<Option<Uuid>> {
    normalize_optional_text(value)
        .map(|value| {
            Uuid::parse_str(value.as_str())
                .map_err(|_| ProductQueryInputError(format!("{field} must be a UUID")))
        })
        .transpose()
}
