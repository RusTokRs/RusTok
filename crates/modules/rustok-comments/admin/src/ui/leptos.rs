use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::{use_route_query_value, use_route_query_writer};
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_comments::{CommentStatus, CommentThreadStatus};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::RichTextHtml;

use crate::core::{
    COMMENTS_ADMIN_LOCALE_QUERY_KEY, COMMENTS_ADMIN_THREAD_QUERY_KEY, CommentRowViewModel,
    CommentThreadDetailRequest, CommentThreadDetailViewModel, CommentThreadListItemViewModel,
    CommentThreadsRequest, SetCommentStatusCommand, SetThreadStatusCommand,
    comments_admin_locale_query_intent, comments_admin_select_thread_query_intent,
};
use crate::i18n::t;
use crate::transport;

/// Builds a resource the response resolves.
///
/// The module admin mounts inside the layout route that declares `SsrMode::Async`, so a
/// `LocalResource` here is `pending()` on the server and the reader is served the `Suspense`
/// fallback. See `DECISIONS/2026-11-13-standalone-admin-editor-delivery.md`.
fn loaded_resource<S, Fut, T>(
    source: impl Fn() -> S + Send + Sync + 'static,
    fetcher: impl Fn(S) -> Fut + Send + Sync + 'static,
) -> Resource<T>
where
    S: PartialEq + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = T> + Send + 'static,
    T: serde::Serialize + for<'de> serde::Deserialize<'de> + Send + Sync + 'static,
{
    Resource::new(source, fetcher)
}

#[component]
pub fn CommentsAdmin() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let ui_locale = route_context.locale.clone();
    let selected_thread_query = use_route_query_value(COMMENTS_ADMIN_THREAD_QUERY_KEY);
    let requested_locale_query = use_route_query_value(COMMENTS_ADMIN_LOCALE_QUERY_KEY);
    let query_writer = use_route_query_writer();
    let token = use_token();
    let tenant = use_tenant();
    let badge_text = t(ui_locale.as_deref(), "comments.badge", "comments");
    let title_text = t(
        ui_locale.as_deref(),
        "comments.title",
        "Comments Moderation",
    );
    let subtitle_text = t(
        ui_locale.as_deref(),
        "comments.subtitle",
        "Module-owned moderation surface for generic non-forum comments. This UI is native-first and intentionally does not invent a new GraphQL or REST transport.",
    );
    let target_type_placeholder = t(
        ui_locale.as_deref(),
        "comments.filters.targetTypePlaceholder",
        "Target type",
    );
    let all_thread_statuses = t(
        ui_locale.as_deref(),
        "comments.filters.allThreadStatuses",
        "All thread statuses",
    );
    let open_label = t(ui_locale.as_deref(), "comments.thread.open", "Open");
    let closed_label = t(ui_locale.as_deref(), "comments.thread.closed", "Closed");
    let all_comment_statuses = t(
        ui_locale.as_deref(),
        "comments.filters.allCommentStatuses",
        "All comment statuses",
    );
    let pending_label = t(ui_locale.as_deref(), "comments.comment.pending", "Pending");
    let approved_label = t(ui_locale.as_deref(), "comments.comment.approve", "Approve");
    let spam_label = t(ui_locale.as_deref(), "comments.comment.spam", "Spam");
    let trash_label = t(ui_locale.as_deref(), "comments.comment.trash", "Trash");
    let locale_placeholder = t(
        ui_locale.as_deref(),
        "comments.filters.localePlaceholder",
        "Locale",
    );
    let threads_title = t(ui_locale.as_deref(), "comments.threads.title", "Threads");
    let prev_label = t(ui_locale.as_deref(), "comments.pagination.prev", "Prev");
    let next_label = t(ui_locale.as_deref(), "comments.pagination.next", "Next");
    let load_threads_error = t(
        ui_locale.as_deref(),
        "comments.error.loadThreads",
        "Failed to load threads",
    );
    let thread_detail_title = t(
        ui_locale.as_deref(),
        "comments.detail.title",
        "Thread Detail",
    );
    let thread_label = t(ui_locale.as_deref(), "comments.detail.thread", "Thread");

    let (page, set_page) = signal(1_u64);
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (selected_thread_id, set_selected_thread_id) =
        signal(selected_thread_query.get_untracked());
    let (target_type_filter, set_target_type_filter) = signal(String::new());
    let (thread_status_filter, set_thread_status_filter) = signal("all".to_string());
    let (comment_status_filter, set_comment_status_filter) = signal("all".to_string());
    let (locale, set_locale) = signal(
        requested_locale_query
            .get_untracked()
            .or_else(|| ui_locale.clone())
            .unwrap_or_default(),
    );
    let (mutation_error, set_mutation_error) = signal(Option::<String>::None);
    let (busy_key, set_busy_key) = signal(Option::<String>::None);
    let locale_query_writer = query_writer.clone();
    let thread_query_writer = query_writer.clone();
    let select_thread_query_writer = thread_query_writer.clone();
    let detail_error_locale = ui_locale.clone();
    let route_effect_locale = ui_locale.clone();

    let threads = loaded_resource(
        move || {
            (
                token.get(),
                tenant.get(),
                page.get(),
                refresh_nonce.get(),
                target_type_filter.get(),
                thread_status_filter.get(),
                comment_status_filter.get(),
            )
        },
        move |(_, _, page_value, _, target_type, thread_status, comment_status)| async move {
            let request = CommentThreadsRequest::from_filters(
                page_value,
                crate::core::DEFAULT_PAGE_SIZE,
                target_type,
                &thread_status,
                &comment_status,
            );
            transport::fetch_threads(request).await
        },
    );

    let detail = loaded_resource(
        move || {
            (
                token.get(),
                tenant.get(),
                selected_thread_id.get(),
                refresh_nonce.get(),
                locale.get(),
            )
        },
        move |(_, _, thread_id, _, locale_value)| {
            let detail_error_locale = detail_error_locale.clone();
            async move {
                match thread_id {
                    Some(thread_id) => {
                        let request = CommentThreadDetailRequest::new(
                            thread_id,
                            locale_value,
                            1,
                            crate::core::DEFAULT_DETAIL_PER_PAGE,
                        );
                        if let Err(err) = request.validate() {
                            return Err(transport::CommentsAdminTransportError::ServerFn(
                                err.to_string(),
                            ));
                        }
                        transport::fetch_thread_detail(request).await
                    }
                    None => Err(transport::CommentsAdminTransportError::ServerFn(t(
                        detail_error_locale.as_deref(),
                        "comments.error.selectThread",
                        "Select a thread first",
                    ))),
                }
            }
        },
    );

    Effect::new(move |_| {
        set_selected_thread_id.set(selected_thread_query.get());
        set_locale.set(
            requested_locale_query
                .get()
                .or_else(|| route_effect_locale.clone())
                .unwrap_or_default(),
        );
    });

    let update_thread_status = move |status: CommentThreadStatus| {
        set_mutation_error.set(None);
        let Some(thread_id) = selected_thread_id.get_untracked() else {
            set_mutation_error.set(Some(
                t(
                    Some(locale.get_untracked().as_str()),
                    "comments.error.selectThread",
                    "Select a thread first",
                )
                .into_owned(),
            ));
            return;
        };
        let command = SetThreadStatusCommand::new(thread_id.clone(), status);
        if let Err(err) = command.validate() {
            set_mutation_error.set(Some(err.to_string()));
            return;
        }
        set_busy_key.set(Some(crate::core::format_busy_key("thread", &thread_id)));
        spawn_local(async move {
            match transport::set_thread_status(command).await {
                Ok(_) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_mutation_error.set(Some(format!(
                    "{}: {err}",
                    t(
                        Some(locale.get_untracked().as_str()),
                        "comments.error.updateThread",
                        "Failed to update thread",
                    )
                ))),
            }
            set_busy_key.set(None);
        });
    };

    let update_comment_status = move |comment_id: String, expected_revision: Option<i64>, status: CommentStatus| {
        let Some(expected_revision) = expected_revision else { return; };
        set_mutation_error.set(None);
        let locale_value = locale.get_untracked();
        let command =
            SetCommentStatusCommand::new(comment_id.clone(), expected_revision, status, locale_value.clone());
        if let Err(err) = command.validate() {
            set_mutation_error.set(Some(err.to_string()));
            return;
        }
        set_busy_key.set(Some(crate::core::format_busy_key("comment", &comment_id)));
        spawn_local(async move {
            match transport::set_comment_status(command).await {
                Ok(_) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => {
                    set_mutation_error.set(Some(format!(
                        "{}: {err}",
                        t(
                            Some(locale_value.as_str()),
                            "comments.error.updateComment",
                            "Failed to update comment",
                        )
                    )));
                    set_refresh_nonce.update(|value| *value += 1);
                }
            }
            set_busy_key.set(None);
        });
    };

    view! {
        <div class="space-y-6">
            <header class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="space-y-2">
                    <span class="inline-flex items-center rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">
                        {badge_text}
                    </span>
                    <h1 class="text-2xl font-semibold text-card-foreground">{title_text}</h1>
                    <p class="max-w-3xl text-sm text-muted-foreground">{subtitle_text}</p>
                </div>
            </header>

            {move || mutation_error.get().map(|error| view! {
                <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                    {error}
                </div>
            })}

            <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                <div class="grid gap-3 md:grid-cols-4">
                    <input
                        class="rounded-lg border border-border bg-background px-3 py-2 text-sm text-foreground"
                        placeholder=target_type_placeholder
                        prop:value=target_type_filter
                        on:input=move |ev| {
                            set_target_type_filter.set(event_target_value(&ev));
                            set_page.set(1);
                        }
                    />
                    <select
                        class="rounded-lg border border-border bg-background px-3 py-2 text-sm text-foreground"
                        on:change=move |ev| {
                            set_thread_status_filter.set(event_target_value(&ev));
                            set_page.set(1);
                        }
                    >
                        <option value="all">{all_thread_statuses}</option>
                        <option value="open">{open_label.clone()}</option>
                        <option value="closed">{closed_label.clone()}</option>
                    </select>
                    <select
                        class="rounded-lg border border-border bg-background px-3 py-2 text-sm text-foreground"
                        on:change=move |ev| {
                            set_comment_status_filter.set(event_target_value(&ev));
                            set_page.set(1);
                        }
                    >
                        <option value="all">{all_comment_statuses}</option>
                        <option value="pending">{pending_label.clone()}</option>
                        <option value="approved">{approved_label.clone()}</option>
                        <option value="spam">{spam_label.clone()}</option>
                        <option value="trash">{trash_label.clone()}</option>
                    </select>
                            <input
                                class="rounded-lg border border-border bg-background px-3 py-2 text-sm text-foreground"
                                placeholder=locale_placeholder
                                prop:value=locale
                                on:input=move |ev| {
                                    let next_value = event_target_value(&ev);
                                    set_locale.set(next_value.clone());
                                    locale_query_writer.apply_query_intent(
                                        comments_admin_locale_query_intent(&next_value),
                                    );
                                }
                            />
                </div>
            </section>

            {let paging_threads = threads;
            let view_threads = threads;
            let _view_detail = detail;
            view! { <div class="grid gap-6 xl:grid-cols-[1.1fr_1.3fr]">
                <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                    <div class="mb-4 flex items-center justify-between gap-4">
                        <h2 class="text-lg font-semibold text-card-foreground">{threads_title}</h2>
                        <div class="flex items-center gap-2">
                            <button
                                type="button"
                                class="rounded-lg border border-border px-3 py-2 text-sm disabled:opacity-60"
                                disabled=move || page.get() <= 1
                                on:click=move |_| set_page.update(|value| *value = value.saturating_sub(1).max(1))
                            >
                                {prev_label.clone()}
                            </button>
                            <span class="text-sm text-muted-foreground">{move || {
                                crate::i18n::format(
                                    Some(locale.get().as_str()),
                                    "comments.pagination.page",
                                    Some(&rustok_ui_i18n::fluent_args!("page" => page.get())),
                                    "Page {count}",
                                )
                            }}</span>
                            <button
                                type="button"
                                class="rounded-lg border border-border px-3 py-2 text-sm disabled:opacity-60"
                                disabled=move || {
                                    paging_threads
                                        .get()
                                        .and_then(|res| res.ok())
                                        .map(|payload| {
                                            (page.get() * crate::core::DEFAULT_PAGE_SIZE)
                                                >= payload.total
                                        })
                                        .unwrap_or(true)
                                }
                                on:click=move |_| set_page.update(|value| *value += 1)
                            >
                                {next_label.clone()}
                            </button>
                        </div>
                    </div>
                    <Suspense fallback=move || view! { <div class="h-64 animate-pulse rounded-xl bg-muted"></div> }>
                        {move || {
                            view_threads.get().map(|result| match result {
                                Ok(payload) => view! {
                                    <div class="space-y-3">
                                        <div class="text-sm text-muted-foreground">
                                            {crate::i18n::format(
                                                Some(locale.get().as_str()),
                                                "comments.threads.total",
                                                Some(&rustok_ui_i18n::fluent_args!("count" => payload.total)),
                                                "{count} matching threads",
                                            )}
                                        </div>
                                        <div class="space-y-2">
                                            {payload.items.into_iter().map(|thread| {
                                                let view_model = CommentThreadListItemViewModel::from_summary(&thread);
                                                let thread_id = view_model.id.clone();
                                                let thread_query_writer = select_thread_query_writer.clone();
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="w-full rounded-xl border border-border px-4 py-3 text-left transition hover:border-primary/50 hover:bg-accent/40"
                                                        on:click=move |_| {
                                                            set_mutation_error.set(None);
                                                            if let Some(intent) = comments_admin_select_thread_query_intent(&thread_id) {
                                                                thread_query_writer.apply_query_intent(intent);
                                                            }
                                                        }
                                                    >
                                                        <div class="space-y-1">
                                                            <div class="flex items-center justify-between gap-3">
                                                                <span class="text-sm font-semibold text-card-foreground">
                                                                    {view_model.target_label}
                                                                </span>
                                                                <span class="rounded-full border border-border px-2 py-1 text-[11px] text-muted-foreground">
                                                                    {view_model.status_label}
                                                                </span>
                                                            </div>
                                                            <div class="text-xs text-muted-foreground">
                                                                {crate::i18n::format(
                                                                    Some(locale.get().as_str()),
                                                                    "comments.threads.count",
                                                                    Some(&rustok_ui_i18n::fluent_args!("count" => view_model.comment_count)),
                                                                    "{count} comments",
                                                                )}
                                                            </div>
                                                        </div>
                                                    </button>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </div>
                                }.into_any(),
                                Err(err) => view! {
                                    <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                                        {format!("{}: {err}", load_threads_error.clone())}
                                    </div>
                                }.into_any(),
                            })
                        }}
                    </Suspense>
                </section>

                <section class="rounded-2xl border border-border bg-card p-6 shadow-sm">
                    <div class="mb-4 flex items-center justify-between gap-3">
                        <h2 class="text-lg font-semibold text-card-foreground">{thread_detail_title}</h2>
                        <div class="flex items-center gap-2">
                            <button
                                type="button"
                                class="rounded-lg border border-border px-3 py-2 text-sm disabled:opacity-50"
                                disabled=move || selected_thread_id.get().is_none() || busy_key.get().is_some()
                                on:click=move |_| update_thread_status(CommentThreadStatus::Open)
                            >
                                {open_label}
                            </button>
                            <button
                                type="button"
                                class="rounded-lg border border-border px-3 py-2 text-sm disabled:opacity-50"
                                disabled=move || selected_thread_id.get().is_none() || busy_key.get().is_some()
                                on:click=move |_| update_thread_status(CommentThreadStatus::Closed)
                            >
                                {closed_label}
                            </button>
                        </div>
                    </div>
                    <Suspense fallback=move || view! { <div class="h-72 animate-pulse rounded-xl bg-muted"></div> }>
                        {move || {
                            detail.get().map(|result| match result {
                                Ok(detail) => {
                                    let detail_view_model = CommentThreadDetailViewModel::from_detail(&detail);
                                    view! {
                                    <div class="space-y-4">
                                        <div class="rounded-xl border border-border bg-background/60 p-4 text-sm">
                                            <div class="text-xs uppercase tracking-wide text-muted-foreground">{thread_label.clone()}</div>
                                            <div class="mt-2 font-medium text-card-foreground">
                                                {detail_view_model.target_label}
                                            </div>
                                            <div class="mt-2 text-xs text-muted-foreground">
                                                {crate::i18n::format(
                                                    Some(locale.get().as_str()),
                                                    "comments.detail.statusLine",
                                                    Some(&rustok_ui_i18n::fluent_args!("count" => detail_view_model.comment_count, "status" => detail_view_model.status_label.to_string())),
                                                    "{count} comments, status {status}",
                                                )}
                                            </div>
                                        </div>
                                        <div class="space-y-3">
                                            {detail.comments.into_iter().map(|comment| {
                                                let comment_view_model = CommentRowViewModel::from_record(&comment);
                                                let comment_id = comment_view_model.id.clone();
                                                let comment_status = comment_view_model.status;
                                                let expected_revision = comment_view_model.revision;
                                                let is_comment_busy = {
                                                    let cid = comment_id.clone();
                                                    Signal::derive(move || !expected_revision.is_some_and(|revision| revision > 0) || crate::core::is_busy(busy_key.get().as_deref(), "comment", &cid) || busy_key.get().is_some())
                                                };
                                                view! {
                                                    <div class="rounded-xl border border-border p-4">
                                                        <div class="flex flex-wrap items-center justify-between gap-3">
                                                            <div class="flex items-center gap-2">
                                                                <span class="rounded-full border border-border px-2 py-0.5 text-[10px] uppercase tracking-wide text-muted-foreground">
                                                                    {comment_view_model.status_label}
                                                                </span>
                                                                <span class="text-xs text-muted-foreground">
                                                                    {crate::i18n::format(
                                                                        Some(locale.get().as_str()),
                                                                        "comments.detail.authorLine",
                                                                        Some(&rustok_ui_i18n::fluent_args!("author" => comment_view_model.author_id.to_string(), "created_at" => comment_view_model.created_at.to_string())),
                                                                        "author {author} · {created_at}",
                                                                    )}
                                                                </span>
                                                            </div>
                                                            <div class="flex flex-wrap gap-2">
                                                                <StatusButton
                                                                    label=pending_label.clone()
                                                                    active=comment_status == CommentStatus::Pending
                                                                    disabled=is_comment_busy
                                                                    on_click=Callback::new({
                                                                        let comment_id = comment_id.clone();
                                                                        move |_| update_comment_status(comment_id.clone(), expected_revision, CommentStatus::Pending)
                                                                    })
                                                                />
                                                                <StatusButton
                                                                    label=approved_label.clone()
                                                                    active=comment_status == CommentStatus::Approved
                                                                    disabled=is_comment_busy
                                                                    on_click=Callback::new({
                                                                        let comment_id = comment_id.clone();
                                                                        move |_| update_comment_status(comment_id.clone(), expected_revision, CommentStatus::Approved)
                                                                    })
                                                                />
                                                                <StatusButton
                                                                    label=spam_label.clone()
                                                                    active=comment_status == CommentStatus::Spam
                                                                    disabled=is_comment_busy
                                                                    on_click=Callback::new({
                                                                        let comment_id = comment_id.clone();
                                                                        move |_| update_comment_status(comment_id.clone(), expected_revision, CommentStatus::Spam)
                                                                    })
                                                                />
                                                                <StatusButton
                                                                    label=trash_label.clone()
                                                                    active=comment_status == CommentStatus::Trash
                                                                    disabled=is_comment_busy
                                                                    on_click=Callback::new(move |_| update_comment_status(comment_id.clone(), expected_revision, CommentStatus::Trash))
                                                                />
                                                            </div>
                                                        </div>
                                                        <RichTextHtml
                                                            view=comment_view_model.body
                                                            content_locale=comment_view_model.effective_locale.clone()
                                                            class="richtext mt-3 rounded-lg bg-muted/40 px-3 py-2 text-sm text-card-foreground"
                                                        />
                                                        <div class="mt-2 text-xs text-muted-foreground">
                                                            {crate::i18n::format(
                                                                Some(locale.get().as_str()),
                                                                "comments.detail.localeLine",
                                                                Some(&rustok_ui_i18n::fluent_args!("requested" => comment_view_model.requested_locale.to_string(), "effective" => comment_view_model.effective_locale.to_string())),
                                                                "locale {requested} -> {effective}",
                                                            )}
                                                        </div>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    </div>
                                }.into_any()
                                },
                                Err(err) => view! {
                                    <div class="rounded-xl border border-dashed border-border px-4 py-8 text-sm text-muted-foreground">
                                        {format!("{err}")}
                                    </div>
                                }.into_any(),
                            })
                        }}
                    </Suspense>
                </section>
            </div>
            } }
        </div>
    }
}

#[component]
fn StatusButton(
    label: String,
    #[prop(default = false)] active: bool,
    #[prop(into, default = false.into())] disabled: Signal<bool>,
    on_click: Callback<()>,
) -> impl IntoView {
    let class = if active {
        "rounded-full border border-primary bg-primary/10 px-3 py-1 text-[11px] font-semibold text-primary"
    } else {
        "rounded-full border border-border px-3 py-1 text-[11px] text-muted-foreground transition hover:border-foreground/30 disabled:opacity-50"
    };
    view! {
        <button
            type="button"
            class=class
            disabled=disabled
            on:click=move |_| on_click.run(())
        >
            {label}
        </button>
    }
}
