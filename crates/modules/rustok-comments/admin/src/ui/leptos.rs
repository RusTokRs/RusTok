use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::{use_route_query_value, use_route_query_writer};
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_comments_ports::{CommentStatus, CommentThreadStatus};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, RichTextHtml, Size};

use crate::core::{
    COMMENTS_ADMIN_LOCALE_QUERY_KEY, COMMENTS_ADMIN_THREAD_QUERY_KEY, CommentRowViewModel,
    CommentThreadDetailRequest, CommentThreadDetailViewModel, CommentThreadListItemViewModel,
    CommentThreadsRequest, DetailKey, ModerationCommand, ModerationDecision, ModerationOutcome,
    ModerationSession, RetainedModeration, SetCommentStatusCommand, SetThreadStatusCommand,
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
    let current_user = use_current_user();
    let principal = Memo::new(move |_| (current_user.get().map(|user| user.id), tenant.get()));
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
    let pending = RwSignal::new(None::<RetainedModeration>);
    let session = RwSignal::new(
        None::<(
            (Option<String>, Option<String>),
            Option<String>,
            ModerationSession,
        )>,
    );
    let journal_failed = RwSignal::new(false);
    let epoch = RwSignal::new(uuid::Uuid::new_v4());

    // Recover independently of the currently selected thread.
    Effect::new(move |_| {
        let owner = principal.get();
        let credential = token.get();
        let attempt = uuid::Uuid::new_v4();
        epoch.set(attempt);
        session.set(None);
        pending.set(None);
        set_busy_key.set(None);
        set_mutation_error.set(None);
        journal_failed.set(false);
        set_refresh_nonce.update(|value| *value = value.saturating_add(1));
        if owner.0.is_none() || credential.is_none() {
            return;
        }
        spawn_local(async move {
            let result = transport::fetch_moderation_session().await;
            if epoch.try_get_untracked() != Some(attempt)
                || principal.try_get_untracked().as_ref() != Some(&owner)
                || token.try_get_untracked().as_ref() != Some(&credential)
            {
                return;
            }
            match result {
                Ok(current) if current.scope.matches_actor(owner.0.as_deref()) => {
                    let saved = transport::moderation_journal::load(current.scope).await;
                    if epoch.try_get_untracked() != Some(attempt)
                        || principal.try_get_untracked().as_ref() != Some(&owner)
                        || token.try_get_untracked().as_ref() != Some(&credential)
                    {
                        return;
                    }
                    match saved {
                        Ok(saved) => {
                            pending.set(saved);
                            session.set(Some((owner, credential, current)));
                        }
                        Err(_) => journal_failed.set(true),
                    }
                }
                _ => journal_failed.set(true),
            }
        });
    });
    let locale_query_writer = query_writer.clone();
    let thread_query_writer = query_writer.clone();
    let select_thread_query_writer = thread_query_writer.clone();
    let detail_error_locale = ui_locale.clone();
    let route_effect_locale = ui_locale.clone();

    let threads_key = Memo::new(move |_| {
        (
            principal.get(),
            page.get(),
            refresh_nonce.get(),
            target_type_filter.get(),
            thread_status_filter.get(),
            comment_status_filter.get(),
        )
    });
    let threads = loaded_resource(
        move || (threads_key.get(), token.get()),
        move |(key, _)| async move {
            let request = CommentThreadsRequest::from_filters(
                key.1,
                crate::core::DEFAULT_PAGE_SIZE,
                key.3.clone(),
                &key.4,
                &key.5,
            );
            transport::fetch_threads(request)
                .await
                .map(|payload| (key, payload))
        },
    );

    let detail_key = Memo::new(move |_| {
        let (actor_id, tenant) = principal.get();
        DetailKey {
            actor_id,
            tenant,
            thread_id: selected_thread_query.get(),
            locale: locale.get(),
            generation: refresh_nonce.get(),
        }
    });
    let detail = loaded_resource(
        move || (detail_key.get(), token.get()),
        move |(key, _)| {
            let detail_error_locale = detail_error_locale.clone();
            async move {
                match key.thread_id.clone() {
                    Some(thread_id) => {
                        let request = CommentThreadDetailRequest::new(
                            thread_id,
                            key.locale.clone(),
                            1,
                            crate::core::DEFAULT_DETAIL_PER_PAGE,
                        );
                        if let Err(err) = request.validate() {
                            return Err(transport::CommentsAdminTransportError::ServerFn(
                                err.to_string(),
                            ));
                        }
                        transport::fetch_thread_detail(request)
                            .await
                            .map(|payload| (key, payload))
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

    let submit = Callback::new(move |decision: Option<ModerationDecision>| {
        if busy_key.get_untracked().is_some() || journal_failed.get_untracked() {
            return;
        }
        let Some((owner, credential, current)) = session.get_untracked() else {
            return;
        };
        if principal.get_untracked() != owner
            || token.get_untracked() != credential
            || !current.scope.matches_actor(owner.0.as_deref())
        {
            return;
        }
        let retained = pending.get_untracked();
        let retry = retained.is_some();
        let request = match (retained, decision) {
            (Some(request), None) => request,
            (
                None,
                Some(ModerationDecision::Comment(
                    rendered_key,
                    comment_id,
                    expected_revision,
                    status,
                )),
            ) => {
                let Some(Ok((key, loaded))) = untrack(|| detail.get()) else {
                    return;
                };
                if loaded.thread.tenant_id != current.scope.tenant_id
                    || key != rendered_key
                    || !key.admits(
                        &detail_key.get_untracked(),
                        &loaded,
                        &comment_id,
                        expected_revision,
                    )
                {
                    return;
                }
                let Some(row) = loaded
                    .comments
                    .iter()
                    .find(|row| row.id.to_string() == comment_id)
                else {
                    return;
                };
                let command = SetCommentStatusCommand::new(
                    comment_id,
                    expected_revision,
                    status,
                    row.requested_locale.clone(),
                );
                RetainedModeration::new(current, command)
            }
            (None, Some(ModerationDecision::Thread(status))) => {
                let Some(Ok((key, loaded))) = untrack(|| detail.get()) else {
                    return;
                };
                if loaded.thread.tenant_id != current.scope.tenant_id
                    || key != detail_key.get_untracked()
                    || key
                        .thread_id
                        .as_deref()
                        .and_then(|id| uuid::Uuid::parse_str(id).ok())
                        != Some(loaded.thread.id)
                {
                    return;
                }
                let command = SetThreadStatusCommand::new(
                    loaded.thread.id.to_string(),
                    status,
                    loaded.thread.status_revision,
                );
                if command.validate().is_err() {
                    return;
                }
                RetainedModeration::new_thread(current, command)
            }
            _ => return,
        };
        let attempt = epoch.get_untracked();
        set_mutation_error.set(None);
        set_busy_key.set(Some(request.command.busy_key()));
        spawn_local(async move {
            let is_current = || {
                epoch.try_get_untracked() == Some(attempt)
                    && principal.try_get_untracked().as_ref() == Some(&owner)
                    && token.try_get_untracked() == Some(credential.clone())
                    && busy_key.try_get_untracked().flatten().as_ref()
                        == Some(&request.command.busy_key())
            };
            let admission = transport::moderation_journal::retain(&request, retry).await;
            if !is_current() {
                return;
            }
            if admission.is_err() {
                journal_failed.set(true);
                set_busy_key.set(None);
                return;
            }
            pending.set(Some(request.clone()));
            let result = match &request.command {
                ModerationCommand::Comment(_) => {
                    transport::set_comment_status(request.clone()).await
                }
                ModerationCommand::Thread(_) => transport::set_thread_status(request.clone()).await,
            };
            if !is_current() || pending.try_get_untracked().flatten().as_ref() != Some(&request) {
                return;
            }
            if let Ok(outcome) = result {
                let cleanup = transport::moderation_journal::clear(&request).await;
                if !is_current() || pending.try_get_untracked().flatten().as_ref() != Some(&request)
                {
                    return;
                }
                if cleanup.is_err() {
                    journal_failed.set(true);
                } else {
                    pending.set(None);
                    set_refresh_nonce.update(|value| *value = value.saturating_add(1));
                    if outcome == ModerationOutcome::StaleRevision {
                        set_mutation_error.set(Some(t(
                            Some(locale.get_untracked().as_str()), "comments.moderation.staleRevision",
                            "The moderation target changed after review. Review the refreshed version before making a new decision.",
                        ).into_owned()));
                    } else if outcome == ModerationOutcome::Rejected {
                        set_mutation_error.set(Some(t(
                            Some(locale.get_untracked().as_str()), "comments.moderation.rejected",
                            "Decision rejected. Review the refreshed target before trying again.",
                        ).into_owned()));
                    }
                }
            }
            set_busy_key.set(None);
        });
    });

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

            {move || {
                if journal_failed.get() {
                    Some(view! {
                        <p role="alert" class="text-sm text-destructive">
                            {t(Some(locale.get().as_str()), "comments.moderation.journalError",
                                "Moderation recovery is unavailable. Reload before continuing.")}
                        </p>
                    }.into_any())
                } else if let Some(request) = pending.get() {
                    Some(view! {
                        <div role="status" class="space-y-2 rounded-xl border border-border p-4 text-sm">
                            <p>{t(Some(locale.get().as_str()), "comments.moderation.outcomeUnknown",
                                "Moderation outcome is not confirmed. Retry the exact decision before continuing.")}</p>
                            <p class="text-muted-foreground">{request.command.summary()}</p>
                            <Button
                                variant=ButtonVariant::Outline
                                size=Size::Sm
                                class="rounded-lg border border-border px-3 py-2 disabled:opacity-50"
                                disabled=Signal::derive(move || busy_key.get().is_some() || session.get().is_none())
                                on_click=Box::new(move || submit.run(None))
                            >
                                {t(Some(locale.get().as_str()), "comments.moderation.retry", "Retry moderation")}
                            </Button>
                        </div>
                    }.into_any())
                } else { None }
            }}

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
                                        .map(|(key, payload)| {
                                            key != threads_key.get() || page.get().saturating_mul(crate::core::DEFAULT_PAGE_SIZE) >= payload.total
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
                                Ok((key, payload)) if key == threads_key.get() => view! {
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
                                Ok(_) => view! { <div role="status" class="h-16 animate-pulse rounded-xl bg-muted"></div> }.into_any(),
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
                                disabled=move || selected_thread_id.get().is_none() || busy_key.get().is_some() || pending.get().is_some() || journal_failed.get() || session.get().is_none()
                                on:click=move |_| submit.run(Some(ModerationDecision::Thread(CommentThreadStatus::Open)))
                            >
                                {open_label}
                            </button>
                            <button
                                type="button"
                                class="rounded-lg border border-border px-3 py-2 text-sm disabled:opacity-50"
                                disabled=move || selected_thread_id.get().is_none() || busy_key.get().is_some() || pending.get().is_some() || journal_failed.get() || session.get().is_none()
                                on:click=move |_| submit.run(Some(ModerationDecision::Thread(CommentThreadStatus::Closed)))
                            >
                                {closed_label}
                            </button>
                        </div>
                    </div>
                    <Suspense fallback=move || view! { <div class="h-72 animate-pulse rounded-xl bg-muted"></div> }>
                        {move || {
                            detail.get().map(|result| match result {
                                Ok((key, detail)) if key == detail_key.get() => {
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
                                                let is_comment_busy = Signal::derive(move || !expected_revision.is_some_and(|revision| revision > 0)
                                                    || busy_key.get().is_some() || pending.get().is_some()
                                                    || journal_failed.get() || session.get().is_none());
                                                let rendered_key = key.clone();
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
                                                                        let key = rendered_key.clone();
                                                                        move |_| { if let Some(revision) = expected_revision { submit.run(Some(ModerationDecision::Comment(key.clone(), comment_id.clone(), revision, CommentStatus::Pending))); } }
                                                                    })
                                                                />
                                                                <StatusButton
                                                                    label=approved_label.clone()
                                                                    active=comment_status == CommentStatus::Approved
                                                                    disabled=is_comment_busy
                                                                    on_click=Callback::new({
                                                                        let comment_id = comment_id.clone();
                                                                        let key = rendered_key.clone();
                                                                        move |_| { if let Some(revision) = expected_revision { submit.run(Some(ModerationDecision::Comment(key.clone(), comment_id.clone(), revision, CommentStatus::Approved))); } }
                                                                    })
                                                                />
                                                                <StatusButton
                                                                    label=spam_label.clone()
                                                                    active=comment_status == CommentStatus::Spam
                                                                    disabled=is_comment_busy
                                                                    on_click=Callback::new({
                                                                        let comment_id = comment_id.clone();
                                                                        let key = rendered_key.clone();
                                                                        move |_| { if let Some(revision) = expected_revision { submit.run(Some(ModerationDecision::Comment(key.clone(), comment_id.clone(), revision, CommentStatus::Spam))); } }
                                                                    })
                                                                />
                                                                <StatusButton
                                                                    label=trash_label.clone()
                                                                    active=comment_status == CommentStatus::Trash
                                                                    disabled=is_comment_busy
                                                                    on_click=Callback::new(move |_| { if let Some(revision) = expected_revision { submit.run(Some(ModerationDecision::Comment(rendered_key.clone(), comment_id.clone(), revision, CommentStatus::Trash))); } })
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
                                Ok(_) => view! { <div role="status" class="h-16 animate-pulse rounded-xl bg-muted"></div> }.into_any(),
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
