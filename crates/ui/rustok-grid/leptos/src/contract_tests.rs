use super::*;

#[test]
fn test_package_metadata_contract() {
    assert_eq!(env!("CARGO_PKG_NAME"), "rustok-grid-leptos");
    assert!(!env!("CARGO_PKG_VERSION").is_empty());
    assert!(!env!("CARGO_PKG_DESCRIPTION").is_empty());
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

    assert_eq!(CHECKBOX_COLUMN_ID, "__checkbox");
}

fn init_executor() {
    static EXECUTOR: std::sync::Once = std::sync::Once::new();
    EXECUTOR.call_once(|| {
        any_spawner::Executor::init_futures_executor().expect("init grid render executor");
    });
}

#[test]
fn client_grid_renders_second_page_once_and_localizes_its_chrome() {
    use leptos::prelude::*;
    init_executor();
    let owner = Owner::new();
    owner.with(|| {
        let rows = RwSignal::new((1..=25).collect::<Vec<u64>>());
        let pagination = RwSignal::new(GridPagination::new(2, 10, 25));
        let render = || view! {
            <DataGrid columns=vec![GridColumnDef::new("id", "Identifiant").width(137)]
                data=Signal::derive(move || rows.get()) key_fn=|id: &u64| *id
                cell_renderer=Callback::new(|(id, _): (u64, String)| view! { <span>{format!("row-{id}")}</span> }.into_any())
                pagination=pagination messages=rustok_grid::GridMessages::for_locale(Some("fr")) />
        }.to_html();
        let second = render();
        assert!(second.contains("<col width=\"137\""));
        assert!(second.contains("row-11</span>"));
        assert!(second.contains("row-20</span>"));
        assert!(!second.contains("row-1</span>"));
        assert!(!second.contains("row-21</span>"));
        assert!(second.contains("Suivant"));
        assert!(!second.contains("Rows per page"));
        pagination.update(|page| page.set_page(3));
        let third = render();
        assert!(third.contains("row-21</span>"));
        assert!(!third.contains("row-11</span>"));
    });
    owner.cleanup();
}

#[test]
fn cursor_grid_renders_the_complete_server_page_without_a_total() {
    use leptos::prelude::*;

    init_executor();
    let owner = Owner::new();
    owner.with(|| {
        let rows = RwSignal::new((1..=100).collect::<Vec<u64>>());
        let navigation = GridCursorPagination {
            on_previous: None,
            on_next: Some(Callback::new(|()| {})),
        };
        let html = view! {
            <DataGrid columns=vec![GridColumnDef::new("id", "ID")]
                data=rows.into() key_fn=|id: &u64| *id
                cell_renderer=Callback::new(|(id, _): (u64, String)| format!("test-row-{id}").into_any())
                cursor_pagination=navigation />
        }.to_html();
        assert_eq!(html.matches("test-row-").count(), 100);
        assert!(html.contains("Previous"));
        assert!(html.contains("Next"));
        assert!(!html.contains("Total items"));
        assert!(!html.contains("Rows per page"));
        assert!(!html.contains("Sort by ID"));
    });
    owner.cleanup();
}

#[test]
fn numbered_grid_uses_the_current_page_when_infinite_scroll_is_disabled() {
    use leptos::prelude::*;

    init_executor();
    let owner = Owner::new();
    owner.with(|| {
        let rows = RwSignal::new((1..=25).collect::<Vec<u64>>());
        let mut state = GridPagination::new(2, 10, 25);
        state.mode = PaginationMode::Infinite;
        let pagination = RwSignal::new(state);
        let html = view! {
            <DataGrid columns=vec![GridColumnDef::new("id", "ID")]
                data=rows.into() key_fn=|id: &u64| *id
                cell_renderer=Callback::new(|(id, _): (u64, String)| view! { <span>{format!("test-row-{id}")}</span> }.into_any())
                pagination=pagination allow_infinite_scroll=false />
        }.to_html();

        assert_eq!(html.matches("test-row-").count(), 10);
        assert!(html.contains("test-row-11</span>"));
        assert!(html.contains("test-row-20</span>"));
        assert!(!html.contains("test-row-1</span>"));
        assert!(html.contains("Previous"));
        assert!(html.contains("Next"));
        assert!(!html.contains("Load more"));
    });
    owner.cleanup();
}

#[test]
fn server_grid_hides_page_size_without_a_handler() {
    init_executor();
    let owner = Owner::new();
    owner.with(|| {
        let pagination = RwSignal::new(GridPagination::new(1, 20, 60));
        let html = view! {
            <DataGrid columns=vec![GridColumnDef::new("id", "ID")]
                data=Signal::derive(|| vec![1_u64]) key_fn=|id: &u64| *id
                cell_renderer=Callback::new(|(id, _): (u64, String)| id.to_string().into_any())
                pagination=pagination
                on_page_change=Callback::new(|_: usize| {}) />
        }
        .to_html();

        assert!(html.contains("Next"));
        assert!(!html.contains("Rows per page"));
    });
    owner.cleanup();
}

#[test]
fn ambient_locale_names_only_movable_column_handles() {
    init_executor();
    let owner = Owner::new();
    owner.with(|| {
        provide_context(rustok_ui_core::UiRouteContext {
            locale: Some("fr".to_string()),
            ..Default::default()
        });
        assert_eq!(use_grid_locale().as_deref(), Some("fr"));
        provide_grid_locale(Signal::derive(|| Some("ru-RU".to_string())));
        let columns = vec![
            GridColumnDef::checkbox(),
            GridColumnDef::new("name", "Имя").filter(GridFilterType::text()),
            GridColumnDef::new("hidden", "Скрытый").hidden(),
            GridColumnDef::new("status", "Статус"),
            GridColumnDef::actions("tools", "Действия"),
        ];
        let html = view! {
            <DataGrid columns=columns
                data=Signal::derive(|| vec![1_u64]) key_fn=|id: &u64| *id
                cell_renderer=Callback::new(|(_, column): (u64, String)| column.into_any()) />
        }
        .to_html();
        assert_eq!(html.matches("data-column-handle=").count(), 2);
        assert!(html.contains("Переместите столбец"));
        assert!(html.contains("aria-valuenow=\"2\""));
        assert!(!html.contains("Вернуть исходный порядок столбцов"));
        assert!(!html.contains("grid.moveColumn"));
    });
    owner.cleanup();
}

#[test]
fn disabled_column_reordering_keeps_declaration_order_and_sort_controls() {
    init_executor();
    let owner = Owner::new();
    owner.with(|| {
        let html = view! {
            <DataGrid
                columns=vec![
                    GridColumnDef::new("second", "Second"),
                    GridColumnDef::new("first", "First"),
                ]
                enable_column_reordering=false
                data=Signal::derive(|| vec![1_u64])
                key_fn=|id: &u64| *id
                cell_renderer=Callback::new(|(id, column): (u64, String)| format!("{column}-{id}").into_any())
                sort_cell=Callback::new(|(id, _): (u64, String)| CellValue::Text(id.to_string()))
            />
        }.to_html();
        assert!(!html.contains("data-column-handle="));
        assert!(!html.contains("Reset column order"));
        assert!(html.contains("aria-sort="));
        assert!(html.find("second-1").unwrap() < html.find("first-1").unwrap());
    });
    owner.cleanup();
}
