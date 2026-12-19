//! # RusToK Grid
//!
//! Framework-agnostic DataGrid core for the RusToK platform.
//!
//! This crate owns the *state machine* of a data grid — columns, widths,
//! filters, sorting, selection and pagination — and deliberately knows
//! nothing about DOM, HTTP or any web framework (Hexagonal / Ports &
//! Adapters). UI adapters such as `rustok-grid-leptos` translate this state
//! into a rendering, and servers can reuse exactly the same types to answer
//! a query.
//!
//! Every type upholds its invariants internally: widths stay inside
//! `min..=max`, pagination stays inside `1..=total_pages()`, and filters only
//! ever store normalized, non-empty values.
//!
//! The [`cell`] module additionally owns *what a grid understands about a row* — the value kinds a
//! filter or a sort can act on — so an admin table maps its rows onto cells instead of writing its
//! own predicate and comparator loops.

#![forbid(unsafe_code)]

pub mod cell;
pub mod column;
pub mod csv_export;
pub mod facet;
pub mod facet_panel;
pub mod filter;
pub mod layout;
pub mod messages;
pub mod pagination;
pub mod resize;
pub mod selection;
pub mod sort;
pub mod state;

pub use cell::{CellValue, text_contains_ignore_case};
pub use column::{
    CHECKBOX_COLUMN_ID, ColumnAlign, ColumnId, ColumnWidth, GridColumnDef, PinnedSide,
    apply_column_order, has_filter_row, movable_column_ids, move_column, visible_column_count,
    visible_columns,
};
pub use csv_export::encode_csv;
pub use facet::{
    FacetDomain, FacetValue, GridFacet, MAX_GRID_FACET_VALUES, MAX_GRID_FACETS,
    SELECTION_LIST_SEPARATOR, SELECTION_SEPARATOR, parse_selection, selection_except,
    selection_key, serialize_selection,
};
pub use facet_panel::{
    FacetPanel, FacetPanelFacet, FacetPanelLabels, FacetPanelValue, count_label,
    has_selection_for_key, is_selection_selected, selection_after_clear, selection_after_clear_key,
    selection_after_toggle, selection_entry, selection_for_key, split_selection,
};
pub use filter::{ColumnFilters, FilterOption, FilterValue, GridFilterType};
pub use layout::{GridLayout, grid_layout_storage_key};
pub use messages::GridMessages;
pub use pagination::{
    DEFAULT_PAGE_SIZE, DEFAULT_PAGE_SIZE_OPTIONS, GridPagination, PaginationMode, pagination_items,
    parse_page_number,
};
pub use resize::{ColumnWidths, KEYBOARD_RESIZE_STEP, calculate_resized_width, step_resized_width};
pub use selection::RowSelection;
pub use sort::{SortDirection, SortState};
pub use state::GridState;

pub mod prelude {
    pub use crate::cell::{CellValue, text_contains_ignore_case};
    pub use crate::column::{
        CHECKBOX_COLUMN_ID, ColumnAlign, ColumnId, ColumnWidth, GridColumnDef, PinnedSide,
        apply_column_order, has_filter_row, movable_column_ids, move_column, visible_column_count,
        visible_columns,
    };
    pub use crate::csv_export::encode_csv;
    pub use crate::facet::{
        FacetDomain, FacetValue, GridFacet, MAX_GRID_FACET_VALUES, MAX_GRID_FACETS,
        SELECTION_LIST_SEPARATOR, SELECTION_SEPARATOR, parse_selection, selection_except,
        selection_key, serialize_selection,
    };
    pub use crate::facet_panel::{
        FacetPanel, FacetPanelFacet, FacetPanelLabels, FacetPanelValue, count_label,
        has_selection_for_key, is_selection_selected, selection_after_clear,
        selection_after_clear_key, selection_after_toggle, selection_entry, selection_for_key,
        split_selection,
    };
    pub use crate::filter::{ColumnFilters, FilterOption, FilterValue, GridFilterType};
    pub use crate::layout::{GridLayout, grid_layout_storage_key};
    pub use crate::messages::GridMessages;
    pub use crate::pagination::{
        DEFAULT_PAGE_SIZE, DEFAULT_PAGE_SIZE_OPTIONS, GridPagination, PaginationMode,
        pagination_items, parse_page_number,
    };
    pub use crate::resize::{
        ColumnWidths, KEYBOARD_RESIZE_STEP, calculate_resized_width, step_resized_width,
    };
    pub use crate::selection::RowSelection;
    pub use crate::sort::{SortDirection, SortState};
    pub use crate::state::GridState;
}

#[cfg(test)]
mod contract_tests;
