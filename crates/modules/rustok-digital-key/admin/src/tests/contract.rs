use std::collections::BTreeMap;

use serde_json::json;

use crate::{
    core::{editable, set_edit},
    model::{Field, FieldValues},
};

fn number_field() -> Field {
    Field {
        field_key: "supplier_number".into(),
        field_type: "integer".into(),
        label: BTreeMap::new(),
        is_active: true,
        is_localized: false,
        is_required: false,
    }
}

#[test]
fn editor_keeps_shared_fields_and_preserves_exact_integer_values() {
    let mut field = number_field();
    assert!(editable(&field));
    let mut patch = FieldValues::new();
    assert!(set_edit(&mut patch, &field, "9007199254740992").is_err());
    assert!(set_edit(&mut patch, &field, "12.5").is_err());
    set_edit(&mut patch, &field, "9007199254740991").unwrap();
    assert_eq!(patch["supplier_number"], json!(9_007_199_254_740_991_i64));
    field.is_localized = true;
    assert!(!editable(&field));
}
