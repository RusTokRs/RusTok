use crate::error::{CommerceError, CommerceResult};
use uuid::Uuid;

pub use rustok_product_ports::{
    AdminProductList, AdminProductListItem, AdminProductListQuery, ProductAttributeFilter,
    StorefrontProductList, StorefrontProductListImage, StorefrontProductListItem,
    StorefrontProductListPrice, StorefrontProductListQuery, StorefrontProductSortBy,
    StorefrontProductSortDirection,
};

pub(crate) use rustok_product_ports::{MAX_ATTRIBUTE_FILTER_ENTRIES, MAX_ATTRIBUTE_FILTERS};

pub(crate) use rustok_product_ports::catalog_query_input::effective_product_title_search;
pub use rustok_product_ports::catalog_query_input::{
    MAX_STOREFRONT_PRODUCT_SEARCH_BYTES, ProductAttributeFilterSelection,
    group_product_attribute_filters,
};

fn owner_input_error(error: rustok_product_ports::ProductQueryInputError) -> CommerceError {
    CommerceError::Validation(error.0)
}

pub(crate) fn validate_product_attribute_filters(
    filters: &[ProductAttributeFilter],
) -> CommerceResult<()> {
    rustok_product_ports::catalog_query_input::validate_product_attribute_filters(filters)
        .map_err(owner_input_error)
}
pub(crate) fn validate_storefront_product_search(search: Option<&str>) -> CommerceResult<()> {
    rustok_product_ports::catalog_query_input::validate_storefront_product_search(search)
        .map_err(owner_input_error)
}
#[cfg(test)]
fn parse_product_attribute_filter(value: String) -> CommerceResult<ProductAttributeFilter> {
    rustok_product_ports::catalog_query_input::parse_product_attribute_filter(value)
        .map_err(owner_input_error)
}

pub trait StorefrontProductListQueryExt: Sized {
    fn try_new(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> CommerceResult<Self>;

    fn try_new_with_attribute_filters(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> CommerceResult<Self>;

    fn try_from_transport(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> CommerceResult<Self>;

    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> CommerceResult<Self>;

    fn with_currency_code(self, currency: Option<String>) -> CommerceResult<Self>;
}

impl StorefrontProductListQueryExt for StorefrontProductListQuery {
    fn try_new(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> CommerceResult<Self> {
        <Self as rustok_product_ports::StorefrontProductListQueryInputExt>::try_new(
            search,
            category_id,
            sort_by,
            sort_direction,
        )
        .map_err(owner_input_error)
    }
    fn try_new_with_attribute_filters(
        search: Option<String>,
        category_id: Option<Uuid>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> CommerceResult<Self> {
        <Self as rustok_product_ports::StorefrontProductListQueryInputExt>::try_new_with_attribute_filters(search, category_id, sort_by, sort_direction, attribute_filters).map_err(owner_input_error)
    }
    fn try_from_transport(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> CommerceResult<Self> {
        <Self as rustok_product_ports::StorefrontProductListQueryInputExt>::try_from_transport(
            search,
            category_id,
            sort_by,
            sort_direction,
        )
        .map_err(owner_input_error)
    }
    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> CommerceResult<Self> {
        <Self as rustok_product_ports::StorefrontProductListQueryInputExt>::try_from_transport_with_attribute_filters(search, category_id, sort_by, sort_direction, attribute_filters).map_err(owner_input_error)
    }
    fn with_currency_code(self, currency: Option<String>) -> CommerceResult<Self> {
        <Self as rustok_product_ports::StorefrontProductListQueryInputExt>::with_currency_code(
            self, currency,
        )
        .map_err(owner_input_error)
    }
}

pub trait AdminProductListQueryExt: Sized {
    fn try_from_transport(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> CommerceResult<Self>;

    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> CommerceResult<Self>;
}

impl AdminProductListQueryExt for AdminProductListQuery {
    fn try_from_transport(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
    ) -> CommerceResult<Self> {
        <Self as rustok_product_ports::AdminProductListQueryInputExt>::try_from_transport(
            search,
            status,
            category_id,
            sort_by,
            sort_direction,
        )
        .map_err(owner_input_error)
    }
    fn try_from_transport_with_attribute_filters(
        search: Option<String>,
        status: Option<String>,
        category_id: Option<String>,
        sort_by: Option<String>,
        sort_direction: Option<String>,
        attribute_filters: Vec<String>,
    ) -> CommerceResult<Self> {
        <Self as rustok_product_ports::AdminProductListQueryInputExt>::try_from_transport_with_attribute_filters(search, status, category_id, sort_by, sort_direction, attribute_filters).map_err(owner_input_error)
    }
}

#[derive(Debug, Clone)]
pub struct ProductTagState {
    pub tags: Vec<crate::dto::StorefrontCatalogTag>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storefront_search_bound_uses_effective_utf8_bytes() {
        let ascii = "a".repeat(MAX_STOREFRONT_PRODUCT_SEARCH_BYTES);
        assert_eq!(
            StorefrontProductListQuery::try_new(Some(format!("  {ascii}  ")), None, None, None)
                .expect("bounded search must be accepted")
                .search
                .as_deref(),
            Some(ascii.as_str())
        );
        assert!(
            StorefrontProductListQuery::try_new(
                Some("a".repeat(MAX_STOREFRONT_PRODUCT_SEARCH_BYTES + 1)),
                None,
                None,
                None,
            )
            .is_err()
        );

        let multibyte = "é".repeat(MAX_STOREFRONT_PRODUCT_SEARCH_BYTES / 2);
        assert_eq!(multibyte.len(), MAX_STOREFRONT_PRODUCT_SEARCH_BYTES);
        assert!(StorefrontProductListQuery::try_new(Some(multibyte), None, None, None).is_ok());
        assert!(
            StorefrontProductListQuery::try_new(
                Some("é".repeat(MAX_STOREFRONT_PRODUCT_SEARCH_BYTES / 2 + 1)),
                None,
                None,
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn catalog_text_filters_reject_nul_before_storage() {
        let search = "camera\0lens";
        assert!(validate_storefront_product_search(Some(search)).is_err());
        assert!(
            StorefrontProductListQuery::try_new(Some(search.to_owned()), None, None, None).is_err()
        );
        assert!(
            AdminProductListQuery::try_from_transport(
                Some(search.to_owned()),
                None,
                None,
                None,
                None,
            )
            .is_err()
        );
        assert!(parse_product_attribute_filter("color=red\0blue".to_owned()).is_err());
        assert!(
            validate_product_attribute_filters(&[ProductAttributeFilter {
                code: "color".to_owned(),
                value: "red\0blue".to_owned(),
            }])
            .is_err()
        );
    }

    #[test]
    fn typed_attribute_filters_normalize_and_group_repeated_codes() {
        let query = StorefrontProductListQuery::try_new_with_attribute_filters(
            None,
            None,
            None,
            None,
            vec![" color = red ".to_string(), "weight=12.5".to_string()],
        )
        .expect("valid typed filter syntax");
        assert_eq!(query.attribute_filters[0].code, "color");
        assert_eq!(query.attribute_filters[0].value, "red");

        let multi_select = StorefrontProductListQuery::try_new_with_attribute_filters(
            None,
            None,
            None,
            None,
            vec![
                "color=red".to_string(),
                "COLOR=blue".to_string(),
                "color=red".to_string(),
            ],
        )
        .expect("repeated attribute codes are the multi-select vocabulary");
        let selections = group_product_attribute_filters(multi_select.attribute_filters.as_slice());
        assert_eq!(selections.len(), 1);
        assert_eq!(selections[0].code, "color");
        assert_eq!(
            selections[0].values,
            vec!["red".to_string(), "blue".to_string()]
        );
    }

    #[test]
    fn admin_list_query_normalizes_and_validates_transport_values() {
        let query = AdminProductListQuery::try_from_transport_with_attribute_filters(
            Some("  camera  ".to_string()),
            Some("ACTIVE".to_string()),
            None,
            Some("created_at".to_string()),
            Some("asc".to_string()),
            vec!["color=red".to_string()],
        )
        .expect("valid admin list query");
        assert_eq!(query.search.as_deref(), Some("camera"));
        assert_eq!(
            query.status,
            Some(rustok_product_ports::ProductStatus::Active)
        );
        assert_eq!(query.sort_by, StorefrontProductSortBy::CreatedAt);
        assert_eq!(query.sort_direction, StorefrontProductSortDirection::Asc);
        assert_eq!(query.attribute_filters.len(), 1);

        assert!(
            AdminProductListQuery::try_from_transport(
                None,
                Some("deleted".to_string()),
                None,
                None,
                None,
            )
            .is_err()
        );
    }
}
