use leptos::prelude::*;
use rustok_grid::{ColumnFilters, GridColumnDef, RowSelection, SortState, encode_csv};

/// Applied table state sent to a server-owned selection or export action.
#[derive(Clone, Debug)]
pub struct GridResultScope {
    pub filters: ColumnFilters,
    pub sort: SortState,
    pub selection: RowSelection,
}

/// Explicit CSV projection for an allowed column. The matching visible
/// definition supplies its localized title and position.
pub struct GridExportColumn<T: 'static> {
    pub id: String,
    pub value: Callback<T, String>,
}

/// Resolve the allowed columns in their current visible order.
pub(crate) fn csv_columns<T>(
    columns: &[GridColumnDef],
    allowed: &[GridExportColumn<T>],
) -> Vec<(String, Callback<T, String>)> {
    columns
        .iter()
        .filter(|column| column.visible && !column.is_checkbox())
        .filter_map(|column| {
            allowed
                .iter()
                .find(|allowed| column.id.as_str() == allowed.id)
                .map(|allowed| (column.title.clone(), allowed.value))
        })
        .collect()
}

pub(crate) fn export_csv<T: Clone + 'static>(
    columns: &[(String, Callback<T, String>)],
    rows: impl Iterator<Item = T>,
) -> Result<(), ()> {
    let headers = columns
        .iter()
        .map(|(header, _)| header.clone())
        .collect::<Vec<_>>();
    let records = rows.map(|row| {
        columns
            .iter()
            .map(|(_, value)| value.run(row.clone()))
            .collect()
    });
    let bytes = encode_csv(&headers, records).map_err(|_| ())?;
    download_csv(&bytes)
}

fn download_csv(bytes: &[u8]) -> Result<(), ()> {
    #[cfg(target_arch = "wasm32")]
    {
        use web_sys::{
            Blob, BlobPropertyBag, HtmlAnchorElement, Url, js_sys, wasm_bindgen::JsCast,
        };

        let link = document()
            .create_element("a")
            .map_err(|_| ())?
            .dyn_into::<HtmlAnchorElement>()
            .map_err(|_| ())?;
        let parts = js_sys::Array::of2(
            &js_sys::Uint8Array::from(&[0xef, 0xbb, 0xbf][..]),
            &js_sys::Uint8Array::from(bytes),
        );
        let options = BlobPropertyBag::new();
        options.set_type("text/csv;charset=utf-8");
        let blob = Blob::new_with_u8_array_sequence_and_options(parts.as_ref(), &options)
            .map_err(|_| ())?;
        let url = Url::create_object_url_with_blob(&blob).map_err(|_| ())?;
        link.set_href(&url);
        link.set_download("table.csv");
        link.click();
        leptos::leptos_dom::helpers::set_timeout(
            move || drop(Url::revoke_object_url(&url)),
            std::time::Duration::from_secs(1),
        );
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = bytes;
        Err(())
    }
}
