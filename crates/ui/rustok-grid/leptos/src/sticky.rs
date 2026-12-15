use leptos::prelude::*;

/// Physical column positions are never computed in this adapter. One column
/// at each logical edge can use a static inset and remain compatible with CSP.
pub(crate) struct StickyColumns {
    pub header: bool,
    pub start: Option<String>,
    pub end: Option<String>,
}

pub(crate) fn column_position(
    columns: Option<StoredValue<StickyColumns>>,
    id: &str,
) -> &'static str {
    columns.map_or("", |columns| {
        columns.with_value(|columns| {
            if columns.start.as_deref() == Some(id) {
                "sticky start-0"
            } else if columns.end.as_deref() == Some(id) {
                "sticky end-0"
            } else {
                ""
            }
        })
    })
}
