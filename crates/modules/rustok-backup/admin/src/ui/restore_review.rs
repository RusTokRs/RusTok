use crate::{core, i18n::t, transport};
use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_backup_ports::BackupRestoreModuleReview;
use rustok_grid_leptos::DataGrid;
use rustok_ui_leptos::{Button, Card, CardContent, CardHeader, CardTitle};
use rustok_ui_transport::UiTransportPath;

#[component]
pub fn RestoreReviewPanel(
    digest: String,
    path: UiTransportPath,
    locale: Option<String>,
    on_close: Callback<()>,
) -> impl IntoView {
    let locale = StoredValue::new(locale);
    let text = move |key: &str, fallback: &str| t(locale.get_value().as_deref(), key, fallback);
    let digest = StoredValue::new(digest);
    let token = use_token();
    let tenant = use_tenant();
    let result = LocalResource::new(move || {
        let token = token.get();
        let tenant = tenant.get();
        async move {
            transport::fetch_restore_review(
                path,
                digest.get_value(),
                token,
                tenant,
                locale.get_value(),
            )
            .await
        }
    });
    view! {
        <Card>
            <CardHeader>
                <CardTitle>{text("backup-review-title","Restore review")}</CardTitle>
                <Button on_click=Box::new(move || on_close.run(()))>{text("backup-review-close","Close review")}</Button>
            </CardHeader>
            <CardContent>
                <p class="font-mono break-all">{digest.get_value()}</p>
                <p>{text("backup-review-note","Registration only, not tenant activation. Migration compatibility is not verified; restoration is not authorized.")}</p>
                <Suspense fallback=move || view! { <p role="status">{text("backup-review-loading","Checking archive modules…")}</p> }>
                    {move || match result.get() {
                        None => view! { <p role="status">{text("backup-review-loading","Checking archive modules…")}</p> }.into_any(),
                        Some(Err(error)) => view! { <p role="alert" class="text-destructive">{core::review_error(locale.get_value().as_deref(),error)}</p> }.into_any(),
                        Some(Ok(review)) => {
                            let membership = if review.membership_complete { text("backup-review-complete","All archived modules are registered.") } else { text("backup-review-incomplete","Archived modules are missing. Review the missing modules below.") };
                            let grid = review_grid(review.modules, locale.get_value());
                            view! {
                                <p role="status">{membership}</p>
                                <p>{text("backup-review-migrations","Archived migration entries")}" "{review.migration_count}</p>
                                {grid}
                            }.into_any()
                        }
                    }}
                </Suspense>
            </CardContent>
        </Card>
    }
}

// Erase the shared grid's concrete view at its own boundary, before the
// asynchronous report branch composes it with the surrounding status.
pub(super) fn review_grid(
    modules: Vec<BackupRestoreModuleReview>,
    locale: Option<String>,
) -> AnyView {
    let locale = StoredValue::new(locale);
    let columns = core::review_columns(locale.get_value().as_deref());
    let renderer = Callback::new(move |(row, column): (BackupRestoreModuleReview, String)| {
        view! { <span class="break-all">{core::review_cell(row,&column,locale.get_value().as_deref())}</span> }.into_any()
    });
    view! {
        <DataGrid columns=columns data=RwSignal::new(modules).into()
            key_fn=|row: &BackupRestoreModuleReview| row.slug.clone()
            cell_renderer=renderer
            aria_label=t(locale.get_value().as_deref(),"backup-review-title","Restore review")
            messages=rustok_grid::GridMessages::for_locale(locale.get_value().as_deref())
        />
    }
    .into_any()
}
