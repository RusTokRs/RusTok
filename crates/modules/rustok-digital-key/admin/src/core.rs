use serde_json::{Value, json};

use crate::model::{Field, FieldValues, SaleOrder, Unit};

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub fn editable(field: &Field) -> bool {
    field.is_active
        && (!field.is_localized || field.field_type == "text")
        && matches!(field.field_type.as_str(), "text" | "integer" | "boolean")
}

pub fn label(field: &Field, locale: &str) -> String {
    rustok_ui_i18n::locale_candidates(Some(locale), "en")
        .iter()
        .find_map(|candidate| field.label.get(candidate))
        .or_else(|| field.label.values().next())
        .cloned()
        .unwrap_or_else(|| field.field_key.clone())
}

pub fn input_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(value)) => value.clone(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(value)) => value.to_string(),
        _ => String::new(),
    }
}

pub fn set_edit(patch: &mut FieldValues, field: &Field, raw: &str) -> Result<(), ()> {
    if !editable(field) || (raw.is_empty() && field.is_required) {
        return Err(());
    }
    let value = match (field.field_type.as_str(), raw) {
        (_, "") => Value::Null,
        ("text", text) => json!(text),
        ("integer", number) => json!(
            number
                .parse::<i64>()
                .ok()
                .filter(|value| (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(value))
                .ok_or(())?
        ),
        ("boolean", "true") => json!(true),
        ("boolean", "false") => json!(false),
        _ => return Err(()),
    };
    patch.insert(field.field_key.clone(), value);
    Ok(())
}

pub fn manual_csv(input: &str) -> Vec<u8> {
    let mut csv = String::from("product_key\n");
    for key in input.lines().filter(|line| !line.is_empty()) {
        csv.push('"');
        csv.push_str(&key.replace('"', "\"\""));
        csv.push_str("\"\n");
    }
    csv.into_bytes()
}

pub fn issue_interval(from: &str, through: &str) -> Result<(Option<i64>, Option<i64>), ()> {
    let midnight = |value: &str, add_day: bool| -> Result<Option<i64>, ()> {
        if value.is_empty() {
            return Ok(None);
        }
        let mut day = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| ())?;
        if add_day {
            day = day.succ_opt().ok_or(())?;
        }
        Ok(Some(
            day.and_hms_opt(0, 0, 0)
                .ok_or(())?
                .and_utc()
                .timestamp_millis(),
        ))
    };
    let from = midnight(from, false)?;
    let until = midnight(through, true)?;
    if from.zip(until).is_some_and(|(from, until)| from >= until) {
        return Err(());
    }
    Ok((from, until))
}

pub(crate) const IMPORT_FORMATS: [&str; 3] = ["csv", "xlsx", "xml"];

#[cfg(target_arch = "wasm32")]
pub fn file_format(name: &str) -> Option<&'static str> {
    let extension = name.rsplit_once('.')?.1;
    IMPORT_FORMATS
        .into_iter()
        .find(|format| format.eq_ignore_ascii_case(extension))
}

type StatusText = (&'static str, &'static str);

pub fn stock_status(unit: &Unit) -> StatusText {
    if unit.issued_at.is_some() {
        ("digital-keys-issued", "Issued")
    } else {
        ("digital-keys-available", "Available")
    }
}

pub fn handoff_status(
    delivered_at: Option<i64>,
    started_at: Option<i64>,
) -> (StatusText, Option<i64>) {
    if let Some(delivered) = delivered_at {
        (
            ("digital-keys-handoffConfirmed", "Handoff confirmed"),
            Some(delivered),
        )
    } else if let Some(started) = started_at {
        (
            (
                "digital-keys-handoffFetched",
                "Fetched, awaiting confirmation",
            ),
            Some(started),
        )
    } else {
        (("digital-keys-handoffWaiting", "Awaiting pickup"), None)
    }
}

pub fn order_status(order: &SaleOrder) -> StatusText {
    if order.rejected_at.is_some() {
        ("digital-keys-orderRejected", "Rejected")
    } else if order.approved_at.is_none() {
        ("digital-keys-orderAwaitingIssue", "Awaiting issue")
    } else {
        handoff_status(order.delivered_at, order.delivery_started_at).0
    }
}

pub fn pending_order(order: &SaleOrder) -> bool {
    order.approved_at.is_none() && order.rejected_at.is_none()
}

pub fn utc_time(locale: &str, millis: Option<i64>) -> String {
    use rustok_ui_i18n::{UiDateStyle, UiDateTimeFormatter, UiTimeStyle};
    millis
        .and_then(|value| {
            UiDateTimeFormatter::new(locale, Some(UiDateStyle::Short), Some(UiTimeStyle::Short))
                .and_then(|formatter| formatter.format_unix_millis(value))
                .ok()
        })
        .unwrap_or_else(|| "—".into())
}

pub fn journal_time(locale: &str, value: &str) -> String {
    let millis = chrono::DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.timestamp_millis());
    format!("{} UTC", utc_time(locale, millis))
}

pub fn unit_cost(locale: &str, unit: &Unit) -> String {
    let amount = rustok_ui_i18n::UiDecimalFormatter::new(locale, true)
        .and_then(|formatter| formatter.format(&unit.unit_cost))
        .unwrap_or_else(|_| unit.unit_cost.clone());
    format!("{amount} {}", unit.currency)
}
