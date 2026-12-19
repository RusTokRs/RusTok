use rustok_index::{DomainError, LinkName};
use rustok_product_ports::ProductVariantAxisSelection;

/// Translate a structurally admitted selection into one correlated Variant
/// predicate. The caller must separately establish dictionary, category,
/// visibility and projection freshness admission; this does not enable a
/// storefront route. Root conditions are combined outside this scope.
/// Additional SKU predicates (including future price/stock predicates) must
/// join the returned child predicate, never a second independent AnyLinked.
pub fn variant_axis_scope(
    selection: &ProductVariantAxisSelection,
) -> Result<Option<rustok_index::FilterExpr>, DomainError> {
    use rustok_index::{FieldName, FieldPath, FilterExpr, IndexValue};
    if selection.is_empty() {
        return Ok(None);
    }
    let link = LinkName::new("variants")?;
    let path = FieldPath::linked([link.clone()], FieldName::new("axis_terms")?);
    let terms = selection.url_values();
    let mut terms = terms.into_iter();
    let mut axes = Vec::new();
    for choices in selection
        .pairs()
        .chunk_by(|left, right| left.attribute_id == right.attribute_id)
    {
        let mut alternatives = terms
            .by_ref()
            .take(choices.len())
            .map(|term| FilterExpr::Contains(path.clone(), IndexValue::String(term)))
            .collect::<Vec<_>>();
        let predicate = if alternatives.len() == 1 {
            alternatives.remove(0)
        } else {
            FilterExpr::Or(alternatives)
        };
        axes.push(predicate);
    }
    Ok(Some(FilterExpr::AnyLinked {
        link,
        predicate: Box::new(FilterExpr::And(axes)),
    }))
}

/// Resolve current owner admission and compose it with the linked predicate.
/// No public serving path uses this yet: executing the graph in a later
/// independent snapshot could resurrect a withdrawn dictionary/category
/// permission. Root channel, publication and freshness checks remain mandatory.
pub async fn resolve_variant_axis_filter_in(
    catalog: &rustok_product::CatalogService,
    db: &sea_orm::DatabaseTransaction,
    tenant_id: uuid::Uuid,
    selection: &ProductVariantAxisSelection,
) -> rustok_product::CommerceResult<Option<rustok_index::FilterExpr>> {
    let categories = catalog
        .resolve_catalog_axis_categories_in(db, tenant_id, selection)
        .await?;
    admitted_variant_axis_filter(selection, categories)
        .map_err(|error| rustok_product::CommerceError::Validation(error.to_string()))
}

fn admitted_variant_axis_filter(
    selection: &ProductVariantAxisSelection,
    categories: Option<Vec<uuid::Uuid>>,
) -> Result<Option<rustok_index::FilterExpr>, DomainError> {
    use rustok_index::{FieldName, FieldPath, FilterExpr, IndexValue};
    let (Some(scope), Some(categories)) = (variant_axis_scope(selection)?, categories) else {
        return if selection.is_empty() {
            Ok(None)
        } else {
            // The owner must provide a category result for every nonempty selection.
            Err(DomainError::EmptySelection)
        };
    };
    if categories.is_empty() {
        let field = FieldPath::new(FieldName::new("published_at")?);
        return Ok(Some(FilterExpr::And(vec![
            FilterExpr::IsNull(field.clone(), true),
            FilterExpr::IsNull(field, false),
        ])));
    }
    Ok(Some(FilterExpr::And(vec![
        FilterExpr::In(
            FieldPath::new(FieldName::new("primary_category_id")?),
            categories.into_iter().map(IndexValue::Uuid).collect(),
        ),
        scope,
    ])))
}

#[cfg(test)]
use chrono::{DateTime, NaiveDate, Utc};
#[cfg(test)]
use rust_decimal::Decimal;
#[cfg(test)]
use rustok_index::{FieldName, FieldPath, FilterExpr, IndexValue, LocaleKey};
#[cfg(test)]
use uuid::Uuid;

#[cfg(test)]
pub(crate) use rustok_product::ProductAttributeTermError;

#[cfg(test)]
pub(crate) const PRODUCT_ATTRIBUTE_TERMS_FIELD: &str = "attribute_terms";

#[cfg(test)]
pub(crate) fn text_term(
    attribute_id: Uuid,
    value: &str,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_text_term(attribute_id, value)
}

#[cfg(test)]
pub(crate) fn localized_text_term(
    attribute_id: Uuid,
    locale: &LocaleKey,
    value: &str,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_localized_text_term(attribute_id, locale.as_str(), value)
}

#[cfg(test)]
pub(crate) fn localized_presence_term(
    attribute_id: Uuid,
    locale: &LocaleKey,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_localized_presence_term(attribute_id, locale.as_str())
}

#[cfg(test)]
pub(crate) fn integer_term(
    attribute_id: Uuid,
    value: i64,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_integer_term(attribute_id, value)
}

#[cfg(test)]
pub(crate) fn decimal_term(
    attribute_id: Uuid,
    value: Decimal,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_decimal_term(attribute_id, value)
}

#[cfg(test)]
pub(crate) fn boolean_term(
    attribute_id: Uuid,
    value: bool,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_boolean_term(attribute_id, value)
}

#[cfg(test)]
pub(crate) fn date_term(
    attribute_id: Uuid,
    value: NaiveDate,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_date_term(attribute_id, value)
}

#[cfg(test)]
pub(crate) fn datetime_term(
    attribute_id: Uuid,
    value: DateTime<Utc>,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_datetime_term(attribute_id, value)
}

#[cfg(test)]
pub(crate) fn option_term(
    attribute_id: Uuid,
    option_id: Uuid,
) -> Result<String, ProductAttributeTermError> {
    rustok_product::product_attribute_option_term(attribute_id, option_id)
}

#[cfg(test)]
pub(crate) fn contains_term_filter(term: String) -> FilterExpr {
    FilterExpr::Contains(attribute_terms_path(), IndexValue::String(term))
}

/// Reproduces the owner localized-text predicate exactly:
/// requested-value OR (requested-locale-absent AND fallback-value).
#[cfg(test)]
pub(crate) fn localized_text_filter(
    attribute_id: Uuid,
    requested_locale: &LocaleKey,
    fallback_locale: &LocaleKey,
    value: &str,
) -> Result<FilterExpr, ProductAttributeTermError> {
    let requested =
        contains_term_filter(localized_text_term(attribute_id, requested_locale, value)?);
    if requested_locale == fallback_locale {
        return Ok(requested);
    }

    let requested_present =
        contains_term_filter(localized_presence_term(attribute_id, requested_locale)?);
    let fallback = contains_term_filter(localized_text_term(attribute_id, fallback_locale, value)?);
    Ok(FilterExpr::Or(vec![
        requested,
        FilterExpr::And(vec![FilterExpr::Not(Box::new(requested_present)), fallback]),
    ]))
}

#[cfg(test)]
pub(crate) fn attribute_terms_path() -> FieldPath {
    let field = match FieldName::new(PRODUCT_ATTRIBUTE_TERMS_FIELD) {
        Ok(name) => name,
        Err(_) => unreachable!("static Product attribute term field name must be valid"),
    };
    FieldPath::new(field)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_query_requires_current_category_admission_at_the_root() {
        let selection = ProductVariantAxisSelection::try_from(vec![
            rustok_product_ports::VariantAxisValueInput {
                attribute_id: Uuid::from_u128(1),
                option_id: Uuid::from_u128(2),
            },
        ])
        .unwrap();
        assert!(admitted_variant_axis_filter(&selection, None).is_err());
        let category = Uuid::from_u128(3);
        let Some(FilterExpr::And(filters)) =
            admitted_variant_axis_filter(&selection, Some(vec![category])).unwrap()
        else {
            panic!("root category and linked Variant predicates required");
        };
        assert_eq!(
            filters[0],
            FilterExpr::In(
                FieldPath::new(FieldName::new("primary_category_id").unwrap()),
                vec![IndexValue::Uuid(category)],
            )
        );
        assert_eq!(
            Some(filters[1].clone()),
            variant_axis_scope(&selection).unwrap()
        );
        let Some(FilterExpr::And(refusal)) =
            admitted_variant_axis_filter(&selection, Some(vec![])).unwrap()
        else {
            panic!("empty eligible categories must not broaden the query");
        };
        assert!(matches!(
            &refusal[..],
            [FilterExpr::IsNull(_, true), FilterExpr::IsNull(_, false)]
        ));
        assert!(
            admitted_variant_axis_filter(&ProductVariantAxisSelection::default(), None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn axis_scope_groups_alternatives_under_one_variant_link() {
        use rustok_product_ports::VariantAxisValueInput;
        let pair = |attribute, option| VariantAxisValueInput {
            attribute_id: Uuid::from_u128(attribute),
            option_id: Uuid::from_u128(option),
        };
        let selection =
            ProductVariantAxisSelection::try_from(vec![pair(2, 21), pair(1, 12), pair(1, 11)])
                .unwrap();
        let FilterExpr::AnyLinked { link, predicate } =
            variant_axis_scope(&selection).unwrap().unwrap()
        else {
            panic!("one Variant scope required");
        };
        assert_eq!(link.as_str(), "variants");
        let FilterExpr::And(axes) = *predicate else {
            panic!("AND between axes");
        };
        assert_eq!(axes.len(), 2);
        let FilterExpr::Or(colors) = &axes[0] else {
            panic!("OR within color");
        };
        let field = FieldPath::linked([link], FieldName::new("axis_terms").unwrap());
        let terms = selection.url_values();
        assert_eq!(
            colors,
            &vec![
                FilterExpr::Contains(field.clone(), IndexValue::String(terms[0].clone())),
                FilterExpr::Contains(field.clone(), IndexValue::String(terms[1].clone())),
            ]
        );
        assert_eq!(
            axes[1],
            FilterExpr::Contains(field, IndexValue::String(terms[2].clone()))
        );
        assert!(
            variant_axis_scope(&ProductVariantAxisSelection::default())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn scalar_terms_are_product_owned_and_materialization_compatible() {
        let attribute_id = Uuid::from_u128(1);
        assert_eq!(
            text_term(attribute_id, "A|b").unwrap(),
            "00000000-0000-0000-0000-000000000001|text||417c62"
        );
        assert_eq!(
            integer_term(attribute_id, 42).unwrap(),
            "00000000-0000-0000-0000-000000000001|integer||3432"
        );
        assert_eq!(
            date_term(attribute_id, NaiveDate::from_ymd_opt(2026, 8, 8).unwrap()).unwrap(),
            "00000000-0000-0000-0000-000000000001|date||323032362d30382d3038"
        );
        assert_eq!(
            decimal_term(attribute_id, Decimal::new(12_300, 3)).unwrap(),
            "00000000-0000-0000-0000-000000000001|decimal||31322e33"
        );
        assert_eq!(
            boolean_term(attribute_id, true).unwrap(),
            "00000000-0000-0000-0000-000000000001|boolean||74727565"
        );
    }

    #[test]
    fn localized_filter_preserves_requested_presence_fallback_semantics() {
        let attribute_id = Uuid::from_u128(1);
        let requested = LocaleKey::new("de-DE").unwrap();
        let fallback = LocaleKey::new("en-US").unwrap();
        let filter = localized_text_filter(attribute_id, &requested, &fallback, "Red").unwrap();
        let FilterExpr::Or(branches) = filter else {
            panic!("localized fallback must be an OR expression");
        };
        assert_eq!(branches.len(), 2);
        let FilterExpr::And(fallback_branch) = &branches[1] else {
            panic!("fallback branch must combine absence and fallback value");
        };
        assert_eq!(fallback_branch.len(), 2);
        assert!(matches!(fallback_branch[0], FilterExpr::Not(_)));
        assert!(matches!(fallback_branch[1], FilterExpr::Contains(_, _)));
    }

    #[test]
    fn option_and_datetime_terms_use_stable_storage_identities() {
        let attribute_id = Uuid::from_u128(1);
        let option_id = Uuid::from_u128(2);
        let timestamp = DateTime::<Utc>::from_timestamp_micros(1_725_000_123_456_789).unwrap();
        assert!(option_term(attribute_id, option_id).unwrap().ends_with(
            "|option||30303030303030302d303030302d303030302d303030302d303030303030303030303032"
        ));
        assert!(
            datetime_term(attribute_id, timestamp)
                .unwrap()
                .ends_with("|datetime||31373235303030313233343536373839")
        );
    }

    #[test]
    fn nil_storage_identities_fail_closed() {
        assert_eq!(
            text_term(Uuid::nil(), "x"),
            Err(ProductAttributeTermError::NilAttributeId)
        );
        assert_eq!(
            option_term(Uuid::from_u128(1), Uuid::nil()),
            Err(ProductAttributeTermError::NilOptionId)
        );
    }
}
