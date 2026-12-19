use super::*;

#[test]
fn test_package_metadata_contract() {
    assert_eq!(env!("CARGO_PKG_NAME"), "rustok-grid-dioxus");
    assert!(!env!("CARGO_PKG_VERSION").is_empty());
    assert!(!env!("CARGO_PKG_DESCRIPTION").is_empty());
}

#[test]
fn test_filter_commit_mode_contract() {
    assert_eq!(FilterCommitMode::default(), FilterCommitMode::OnCommit);
    assert!(!FilterCommitMode::OnCommit.is_live());
    assert!(FilterCommitMode::Live.is_live());
}

#[test]
fn test_grid_cell_construction_contract() {
    let cell = GridCell {
        item: "item-123",
        column_id: "name".to_string(),
        row_id: "row-1".to_string(),
    };

    assert_eq!(cell.item, "item-123");
    assert_eq!(cell.column_id, "name");
    assert_eq!(cell.row_id, "row-1");
}

#[test]
fn test_reexported_types_contract() {
    let col = GridColumnDef::new("title", "Title");
    assert_eq!(col.id, "title");
    assert_eq!(col.title, "Title");

    let width = ColumnWidth::fixed(120);
    assert_eq!(width.current, 120);
    assert_eq!(width.min, 120);
    assert_eq!(width.max, 120);

    let state = GridState::new();
    assert_eq!(state.pagination.page, 1);
}

#[test]
fn numbered_grid_uses_the_current_page_when_infinite_scroll_is_disabled() {
    use dioxus::core::{Mutation, Mutations};
    use dioxus::prelude::*;

    fn test_grid() -> Element {
        let mut pagination = GridPagination::new(2, 10, 25);
        pagination.mode = PaginationMode::Infinite;
        rsx! {
            DataGrid {
                columns: vec![GridColumnDef::new("id", "ID")],
                data: (1..=25).collect::<Vec<u64>>(),
                row_key: |row: u64| row.to_string(),
                cell_renderer: |cell: GridCell<u64>| rsx! { span { "test-row-{cell.item}" } },
                pagination: pagination,
                allow_infinite_scroll: false,
            }
        }
    }

    let mut mutations = Mutations::default();
    VirtualDom::new(test_grid).rebuild(&mut mutations);
    let text: Vec<_> = mutations
        .edits
        .iter()
        .filter_map(|edit| match edit {
            Mutation::CreateTextNode { value, .. } => Some(value.as_str()),
            _ => None,
        })
        .collect();

    assert_eq!(
        text.iter()
            .filter(|value| value.starts_with("test-row-"))
            .count(),
        10
    );
    assert!(text.contains(&"test-row-11"));
    assert!(text.contains(&"test-row-20"));
    assert!(text.contains(&"Previous"));
    assert!(text.contains(&"Next"));
    assert!(!text.contains(&"Load more"));
}

#[test]
fn controlled_infinite_grid_exposes_only_supported_pagination_actions() {
    use dioxus::core::{Mutation, Mutations};
    use dioxus::prelude::*;

    fn test_grid() -> Element {
        let mut pagination = GridPagination::new(2, 10, 25);
        pagination.mode = PaginationMode::Infinite;
        rsx! {
            DataGrid {
                columns: vec![GridColumnDef::new("id", "ID")],
                data: (1..=20).collect::<Vec<u64>>(),
                row_key: |row: u64| row.to_string(),
                cell_renderer: |cell: GridCell<u64>| rsx! { span { "{cell.item}" } },
                pagination: pagination,
                on_page_change: |_| {},
            }
        }
    }

    let mut mutations = Mutations::default();
    VirtualDom::new(test_grid).rebuild(&mut mutations);
    let text: Vec<_> = mutations
        .edits
        .iter()
        .filter_map(|edit| match edit {
            Mutation::CreateTextNode { value, .. } => Some(value.as_str()),
            _ => None,
        })
        .collect();
    assert!(text.contains(&"Load more"));
    assert!(!text.contains(&"Rows per page"));
    assert!(!text.contains(&"Infinite scrolling"));
}
