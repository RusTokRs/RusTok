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

#[test]
fn localized_text_and_stock_times_use_the_selected_language() {
    use crate::core::{issue_interval, journal_time, label, utc_time};
    let mut field = number_field();
    field.is_localized = true;
    field.field_type = "text".into();
    field.label = BTreeMap::from([
        ("ru".into(), "Заметка".into()),
        ("en".into(), "Note".into()),
    ]);
    assert_eq!(label(&field, "ru-RU"), "Заметка");
    assert_eq!(label(&field, "en"), "Note");
    let mut patch = FieldValues::new();
    set_edit(&mut patch, &field, "Получено").unwrap();
    assert_eq!(patch[&field.field_key], "Получено");
    set_edit(&mut patch, &field, "").unwrap();
    assert!(patch[&field.field_key].is_null());
    field.is_required = true;
    assert!(set_edit(&mut patch, &field, "").is_err());
    let (from, until) = issue_interval("2026-12-31", "2026-12-31").unwrap();
    assert_eq!(until.unwrap() - from.unwrap(), 86_400_000);
    assert!(issue_interval("2026-12-31", "2026-12-30").is_err());
    assert_ne!(utc_time("ru", from), utc_time("en", from));
    assert_eq!(
        journal_time("ru", "2026-12-31T03:00:00+03:00"),
        format!("{} UTC", utc_time("ru", from))
    );
}

#[test]
fn only_undecided_receipts_allow_an_operator_decision() {
    use crate::{
        core::{order_status, pending_order},
        model::OrderDetails,
    };
    let mut detail: OrderDetails = serde_json::from_value(json!({
        "id":"receipt","store_id":"shop","invoice_number":"N","order_id":"O",
        "received_at":10,"lines":[{"line_id":"line","pool":"sku","quantity":2}]
    }))
    .unwrap();
    assert!(pending_order(&detail.order));
    detail.order.approved_at = Some(12);
    assert!(!pending_order(&detail.order));
    assert_eq!(order_status(&detail.order).0, "digital-keys-handoffWaiting");
    detail.order.approved_at = None;
    detail.order.rejected_at = Some(12);
    assert!(!pending_order(&detail.order));
    assert_eq!(order_status(&detail.order).0, "digital-keys-orderRejected");
}
