pub use rustok_product_ports::dto::ProductFulfillmentRequirement;

use crate::{CommerceError, CommerceResult};

fn is_digital_product_type(product_type: Option<&str>) -> bool {
    matches!(
        ProductFulfillmentRequirement::from_product_type(product_type),
        ProductFulfillmentRequirement::Digital
    )
}

/// Digital delivery has no owning module yet, so the owner must not admit new digital catalog
/// records through a transport that can bypass the admin UI.
pub(crate) fn validate_product_type_for_creation(
    product_type: Option<&str>,
) -> CommerceResult<()> {
    if is_digital_product_type(product_type) {
        return Err(CommerceError::Validation(
            "Digital products cannot be created until digital fulfillment is supported".to_owned(),
        ));
    }
    Ok(())
}

/// Existing digital records remain editable, but a physical record cannot be changed into an
/// unsupported fulfillment mode.
pub(crate) fn validate_product_type_transition(
    current_product_type: Option<&str>,
    requested_product_type: Option<&str>,
) -> CommerceResult<()> {
    if !is_digital_product_type(current_product_type)
        && is_digital_product_type(requested_product_type)
    {
        return Err(CommerceError::Validation(
            "A physical product cannot be changed to digital until digital fulfillment is supported"
                .to_owned(),
        ));
    }
    Ok(())
}

/// A digital Product or Variant must never receive a new physical shipping-profile assignment.
pub(crate) fn validate_shipping_profile_assignment(
    product_type: Option<&str>,
    shipping_profile_slug: Option<&str>,
) -> CommerceResult<()> {
    if is_digital_product_type(product_type)
        && shipping_profile_slug.is_some_and(|slug| !slug.trim().is_empty())
    {
        return Err(CommerceError::Validation(
            "Digital products must not have a shipping profile".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        ProductFulfillmentRequirement, validate_product_type_for_creation,
        validate_product_type_transition, validate_shipping_profile_assignment,
    };
    use crate::CommerceError;

    #[test]
    fn digital_product_type_includes_the_legacy_virtual_alias() {
        for product_type in ["Digital", " digital ", "VIRTUAL", " virtual "] {
            assert_eq!(
                ProductFulfillmentRequirement::from_product_type(Some(product_type)),
                ProductFulfillmentRequirement::Digital
            );
        }
        assert_eq!(
            ProductFulfillmentRequirement::from_product_type(Some("physical")),
            ProductFulfillmentRequirement::Physical
        );
        assert_eq!(
            ProductFulfillmentRequirement::from_product_type(None),
            ProductFulfillmentRequirement::Physical
        );
    }

    #[test]
    fn new_digital_products_and_physical_to_digital_transitions_are_refused() {
        for product_type in [Some("digital"), Some("virtual"), Some(" DIGITAL ")] {
            assert!(matches!(
                validate_product_type_for_creation(product_type),
                Err(CommerceError::Validation(_))
            ));
        }
        assert!(validate_product_type_for_creation(Some("physical")).is_ok());
        assert!(validate_product_type_for_creation(None).is_ok());

        assert!(matches!(
            validate_product_type_transition(Some("simple"), Some("virtual")),
            Err(CommerceError::Validation(_))
        ));
        assert!(validate_product_type_transition(Some("virtual"), Some("digital")).is_ok());
        assert!(validate_product_type_transition(Some("digital"), Some("physical")).is_ok());
    }

    #[test]
    fn digital_products_cannot_receive_new_shipping_profiles() {
        assert!(matches!(
            validate_shipping_profile_assignment(Some("virtual"), Some("standard")),
            Err(CommerceError::Validation(_))
        ));
        assert!(validate_shipping_profile_assignment(Some("digital"), Some("  ")).is_ok());
        assert!(validate_shipping_profile_assignment(Some("digital"), None).is_ok());
        assert!(validate_shipping_profile_assignment(Some("physical"), Some("standard")).is_ok());
    }
}
