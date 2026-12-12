use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::use_route_query_value;
use rustok_auth_ui::ui::leptos::hooks::{use_current_user, use_tenant, use_token};
use rustok_ui_core::{AdminQueryKey, UiRouteContext};
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::core;
use crate::i18n::t;
use crate::model::{
    BlogModerationComment, BlogModerationCommentList, BlogModerationOutcome, BlogModerationStatus,
};
use crate::transport;

const MODERATION_PAGE_SIZE: u64 = 20;

#[component]
pub(crate) fn BlogModerationPanel() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let ui_locale = route_context.locale.clone();
    let resource_locale = ui_locale.clone();
    let action_locale = ui_locale.clone();
    let panel_locale = ui_locale;
    let selected_post_query = use_route_query_value(AdminQueryKey::PostId.as_str());
    let token = use_token();
    let tenant = use_tenant();
    let current_user = use_current_user();
    let principal = Memo::new(move |_| core::EditorPrincipal {
        actor_id: current_user.get().map(|user| user.id),
        tenant: tenant.get(),
    });
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (page, set_page) = signal(1_u64);
    let busy_request = RwSignal::new(None::<core::ModerationRequest>);
    let pending_request = RwSignal::new(None::<core::ModerationRequest>);
    let journal_scope =
        RwSignal::new(None::<(core::EditorPrincipal, String, core::creation::CreationScope)>);
    let journal_epoch = RwSignal::new(uuid::Uuid::new_v4());
    let journal_failed = RwSignal::new(false);
    let moderation_rejected = RwSignal::new(None::<BlogModerationOutcome>);

    Effect::new(move |_| {
        let selected = core::moderation_post_id(selected_post_query.get());
        let owner = principal.get();
        let epoch = uuid::Uuid::new_v4();
        journal_epoch.set(epoch);
        journal_scope.set(None);
        pending_request.set(None);
        busy_request.set(None);
        journal_failed.set(false);
        moderation_rejected.set(None);
        set_page.set(1);
        let Some(post_id) = selected else {
            return;
        };
        let credential = token.get();
        spawn_local(async move {
            let result =
                transport::fetch_creation_scope(credential.clone(), owner.tenant.clone()).await;
            if journal_epoch.try_get_untracked() != Some(epoch)
                || principal.try_get_untracked().as_ref() != Some(&owner)
                || token.try_get_untracked() != Some(credential.clone())
                || core::moderation_post_id(selected_post_query.try_get_untracked().flatten())
                    .as_deref()
                    != Some(post_id.as_str())
            {
                return;
            }
            match result {
                Ok(scope) if scope.matches_actor(owner.actor_id.as_deref()) => {
                    let saved = transport::creation_journal::load_moderation(scope, &post_id).await;
                    if journal_epoch.try_get_untracked() != Some(epoch)
                        || principal.try_get_untracked().as_ref() != Some(&owner)
                        || token.try_get_untracked() != Some(credential)
                        || core::moderation_post_id(
                            selected_post_query.try_get_untracked().flatten(),
                        )
                        .as_deref()
                            != Some(post_id.as_str())
                    {
                        return;
                    }
                    match saved {
                        Ok(saved) => {
                            pending_request.set(saved);
                            journal_scope.set(Some((owner, post_id, scope)));
                        }
                        Err(_) => journal_failed.set(true),
                    }
                }
                _ => journal_failed.set(true),
            }
        });
    });

    // Resolved by the request: the page mounts inside the `Async` admin layout, so a
    // `LocalResource` here leaves the reader with the `Suspense` fallback.
    let queue_key = Memo::new(move |_| {
        core::ModerationQueueKey::new(
            selected_post_query.get(),
            principal.get(),
            page.get(),
            refresh_nonce.get(),
        )
    });
    let comments_resource = Resource::new(
        move || (queue_key.get(), token.get(), resource_locale.clone()),
        move |(key, token, locale)| async move {
            let Some(post_id) = key.post_id.clone() else {
                return Ok::<
                    Option<(core::ModerationQueueKey, BlogModerationCommentList)>,
                    transport::ApiError,
                >(None);
            };
            transport::fetch_moderation_comments(
                token,
                key.tenant.clone(),
                post_id,
                locale,
                key.page,
                MODERATION_PAGE_SIZE,
            )
            .await
            .map(|comments| Some((key, comments)))
        },
    );
    Effect::new(move |_| {
        if let Some(Ok(Some((key, comments)))) = comments_resource.get() {
            if key == queue_key.get() {
                let corrected = key.corrected_page(MODERATION_PAGE_SIZE, comments.total);
                if corrected != key.page {
                    set_page.set(corrected);
                }
            }
        }
    });

    let submit = Callback::new(
        move |decision: Option<(String, String, BlogModerationStatus)>| {
            if journal_failed.get_untracked()
                || !core::ModerationRequest::can_start(busy_request.get_untracked().as_ref())
            {
                return;
            }
            let Some((owner, post_id, scope)) = journal_scope.get_untracked() else {
                return;
            };
            if principal.get_untracked() != owner
                || core::moderation_post_id(selected_post_query.get_untracked()).as_deref()
                    != Some(post_id.as_str())
            {
                return;
            }
            let pending = pending_request.get_untracked();
            let retry = pending.is_some();
            let request = match (pending, decision) {
                (Some(request), None) => request,
                (None, Some((comment_id, expected_revision, status))) => {
                    // Never start a new command from a queue belonging to an old
                    // post/principal/page or to the pre-acknowledgement generation.
                    let Some(Ok(Some((key, comments)))) = untrack(|| comments_resource.get())
                    else {
                        return;
                    };
                    if key != queue_key.get_untracked()
                        || key.corrected_page(MODERATION_PAGE_SIZE, comments.total) != key.page
                        || !comments.items.iter().any(|comment| {
                            comment.id == comment_id && comment.revision == expected_revision
                        })
                    {
                        return;
                    }
                    core::ModerationRequest::new(
                        Some(post_id),
                        comment_id,
                        expected_revision,
                        status,
                        action_locale.clone(),
                    )
                }
                _ => return,
            };
            let credential = token.get_untracked();
            let tenant = tenant.get_untracked();
            let epoch = journal_epoch.get_untracked();
            moderation_rejected.set(None);
            // Fence synchronous clicks before the asynchronous IndexedDB admission.
            busy_request.set(Some(request.clone()));
            spawn_local(async move {
                let is_current = || {
                    request.is_current_attempt(
                        epoch,
                        journal_epoch.try_get_untracked(),
                        busy_request.try_get_untracked().flatten().as_ref(),
                    ) && principal.try_get_untracked().as_ref() == Some(&owner)
                        && token.try_get_untracked() == Some(credential.clone())
                        && request.targets_post(
                            core::moderation_post_id(
                                selected_post_query.try_get_untracked().flatten(),
                            )
                            .as_deref(),
                        )
                };
                let admission =
                    transport::creation_journal::retain_moderation(scope, &request, retry).await;
                if !is_current() {
                    return;
                }
                if admission.is_err() {
                    journal_failed.set(true);
                    busy_request.set(None);
                    return;
                }
                pending_request.set(Some(request.clone()));
                let result = transport::moderate_comment(
                    credential.clone(),
                    tenant,
                    scope,
                    request.comment_id().to_string(),
                    request.command_id(),
                    request.expected_revision().to_string(),
                    request.status(),
                    request.locale(),
                )
                .await;
                let acknowledged = result.is_ok();
                let rejected = result
                    .ok()
                    .filter(|outcome| *outcome != BlogModerationOutcome::Applied);
                if !is_current() {
                    return;
                }
                let cleanup_failed = acknowledged
                    && transport::creation_journal::clear_moderation(scope, &request)
                        .await
                        .is_err();
                if !is_current() {
                    return;
                }
                if cleanup_failed {
                    journal_failed.set(true);
                } else if acknowledged {
                    pending_request.set(None);
                    moderation_rejected.set(rejected);
                    set_refresh_nonce.update(|value| *value += 1);
                }
                busy_request.set(None);
            });
        },
    );
    let moderate_comment =
        Callback::new(move |decision: (String, String, BlogModerationStatus)| {
            submit.run(Some(decision))
        });
    let previous_page = Callback::new(move |_| {
        set_page.update(|value| *value = value.saturating_sub(1).max(1));
    });
    let next_page = Callback::new(move |_| {
        set_page.update(|value| *value = value.saturating_add(1));
    });

    view! {
        <section class="mx-auto mt-6 max-w-7xl rounded-3xl border border-border bg-card p-6 shadow-sm">
            <div class="flex flex-wrap items-start justify-between gap-3">
                <div>
                    <h2 class="text-xl font-semibold text-card-foreground">
                        {t(panel_locale.as_deref(), "blog.moderation.title", "Comment moderation")}
                    </h2>
                    <p class="mt-1 text-sm text-muted-foreground">
                        {t(
                            panel_locale.as_deref(),
                            "blog.moderation.subtitle",
                            "Review the selected post's non-deleted comment queue through the Comments owner boundary.",
                        )}
                    </p>
                </div>
                <span class="rounded-full border border-border px-3 py-1 text-xs text-muted-foreground">
                        {t(panel_locale.as_deref(), "blog.moderation.transport", "Native and GraphQL")}
                </span>
            </div>

            {let locale = panel_locale.clone();
                move || {
                    if journal_failed.get() {
                        Some(view! {
                            <p role="alert" class="mt-4 text-sm text-destructive">
                                {t(locale.as_deref(), "blog.moderation.journalError", "The moderation recovery record could not be accessed. Reload before continuing.")}
                            </p>
                        }.into_any())
                    } else if pending_request.get().is_some() {
                        let retry_label = t(locale.as_deref(), "blog.moderation.retry", "Retry moderation");
                        Some(view! {
                            <div role="status" class="mt-4 space-y-2">
                                <p class="text-sm">
                                    {t(locale.as_deref(), "blog.moderation.outcomeUnknown", "Moderation is not confirmed. Retry the same decision before making another.")}
                                </p>
                                <Button size=Size::Sm variant=ButtonVariant::Outline
                                    disabled=busy_request.get().is_some() || journal_scope.get().is_none()
                                    on_click=Box::new(move || submit.run(None))
                                >
                                    {retry_label}
                                </Button>
                            </div>
                        }.into_any())
                    } else if let Some(outcome) = moderation_rejected.get() {
                        Some(view! {
                            <p role="alert" class="mt-4 text-sm text-destructive">
                                {if outcome == BlogModerationOutcome::StaleRevision {
                                    t(locale.as_deref(), "blog.moderation.staleRevision", "The comment changed after review. Review the refreshed version before making a new decision.")
                                } else {
                                    t(locale.as_deref(), "blog.moderation.rejected", "The moderation decision was rejected. Review the refreshed comment before trying again.")
                                }}
                            </p>
                        }.into_any())
                    } else { None }
                }
            }

            <div class="mt-5">
                <Suspense fallback=move || view! {
                    <div class="space-y-3">
                        <div class="h-20 animate-pulse rounded-xl bg-muted"></div>
                        <div class="h-20 animate-pulse rounded-xl bg-muted"></div>
                    </div>
                }>
                    {let view_comments = comments_resource;
                    move || {
                        view_comments.get().map(|result| {
                            match result {
                                Ok(None) => view! {
                                    <ModerationEmptyState
                                        message=t(
                                            panel_locale.as_deref(),
                                            "blog.moderation.selectPost",
                                            "Open a post to review its comments.",
                                        )
                                    />
                                }.into_any(),
                                Ok(Some((key, comments))) if key == queue_key.get()
                                    && key.corrected_page(MODERATION_PAGE_SIZE, comments.total) == key.page => view! {
                                    <ModerationQueue
                                        comments
                                        page=page.get()
                                        per_page=MODERATION_PAGE_SIZE
                                        busy_request=busy_request.get()
                                        actions_blocked=journal_scope.get().is_none() || journal_failed.get() || pending_request.get().is_some()
                                        on_moderate=moderate_comment
                                        on_previous=previous_page
                                        on_next=next_page
                                    />
                                }.into_any(),
                                Ok(Some(_)) => view! {
                                    <p role="status" class="text-sm text-muted-foreground">{t(panel_locale.as_deref(), "blog.moderation.loading", "Loading moderation queue...")}</p>
                                }.into_any(),
                                Err(error) if transport::is_moderation_contract_unavailable(&error) => view! {
                                    <ModerationEmptyState
                                        message=t(
                                            panel_locale.as_deref(),
                                            "blog.moderation.unavailable",
                                            "Comment moderation is unavailable in this reduced server build.",
                                        )
                                    />
                                }.into_any(),
                                Err(error) => view! {
                                    <div class="rounded-xl border border-destructive/30 bg-destructive/10 p-4 text-sm text-destructive">
                                        {format!(
                                            "{}: {}",
                                            t(
                                                panel_locale.as_deref(),
                                                "blog.moderation.loadError",
                                                "Failed to load comment moderation queue",
                                            ),
                                            error,
                                        )}
                                    </div>
                                }.into_any(),
                            }
                        })
                    }}
                </Suspense>
            </div>
        </section>
    }
}

#[component]
fn ModerationQueue(
    comments: BlogModerationCommentList,
    page: u64,
    per_page: u64,
    busy_request: Option<core::ModerationRequest>,
    actions_blocked: bool,
    on_moderate: Callback<(String, String, BlogModerationStatus)>,
    on_previous: Callback<()>,
    on_next: Callback<()>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let actions_disabled = actions_blocked || busy_request.is_some();
    if comments.items.is_empty() && comments.total == 0 {
        return view! {
            <ModerationEmptyState
                message=t(
                    locale.as_deref(),
                    "blog.moderation.empty",
                    "This post has no comments to moderate.",
                )
            />
        }
        .into_any();
    }

    let core::ModerationPageView {
        total_pages,
        current_page,
        can_previous,
        can_next,
    } = core::moderation_page_view(page, per_page, comments.total);
    let previous_label = t(locale.as_deref(), "blog.moderation.previous", "Previous");
    let next_label = t(locale.as_deref(), "blog.moderation.next", "Next");

    view! {
        <div class="space-y-3">
            <div class="flex flex-wrap items-center justify-between gap-3 text-sm text-muted-foreground">
                <span>
                    {t(locale.as_deref(), "blog.moderation.total", "Total")}
                    {": "}
                    {comments.total}
                </span>
                <span>
                    {t(locale.as_deref(), "blog.moderation.page", "Page")}
                    {" "}
                    {current_page}
                    {" / "}
                    {total_pages}
                </span>
            </div>
            {comments
                .items
                .into_iter()
                .map(|comment| {
                    let is_busy = busy_request.as_ref().is_some_and(|request| request.matches_comment(comment.id.as_str()));
                    view! {
                        <ModerationCommentCard comment is_busy actions_disabled on_moderate />
                    }
                })
                .collect_view()}
            <div class="flex items-center justify-end gap-2 pt-2">
                <Button
                    size=Size::Sm variant=ButtonVariant::Outline
                    disabled=!can_previous || actions_disabled
                    on_click=Box::new(move || on_previous.run(()))
                >
                    {previous_label}
                </Button>
                <Button
                    size=Size::Sm variant=ButtonVariant::Outline
                    disabled=!can_next || actions_disabled
                    on_click=Box::new(move || on_next.run(()))
                >
                    {next_label}
                </Button>
            </div>
        </div>
    }
    .into_any()
}

#[component]
fn ModerationCommentCard(
    comment: BlogModerationComment,
    is_busy: bool,
    actions_disabled: bool,
    on_moderate: Callback<(String, String, BlogModerationStatus)>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let approve_id = comment.id.clone();
    let spam_id = comment.id.clone();
    let trash_id = comment.id.clone();
    let approve_revision = comment.revision.clone();
    let spam_revision = comment.revision.clone();
    let trash_revision = comment.revision.clone();
    let approve_label = t(locale.as_deref(), "blog.moderation.approve", "Approve");
    let spam_label = t(locale.as_deref(), "blog.moderation.spam", "Mark spam");
    let trash_label = t(locale.as_deref(), "blog.moderation.trash", "Move to trash");
    let reply_label = comment
        .parent_comment_id
        .is_some()
        .then(|| t(locale.as_deref(), "blog.moderation.reply", "reply"));

    view! {
        <article class="rounded-xl border border-border bg-background p-4">
            <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <span class="rounded-full border border-border px-2 py-0.5 uppercase tracking-wide">
                    {comment.status.clone()}
                </span>
                <span>{comment.effective_locale.clone()}</span>
                <span>{"·"}</span>
                <span>{comment.created_at.clone()}</span>
                {reply_label.map(|label| view! {
                    <span class="rounded-full border border-border px-2 py-0.5">{label}</span>
                })}
                {is_busy.then(|| view! {
                    <span class="rounded-full border border-border px-2 py-0.5">{t(locale.as_deref(), "blog.moderation.saving", "Saving...")}</span>
                })}
            </div>
            <p class="mt-3 whitespace-pre-line text-sm leading-6 text-card-foreground">
                {comment.content_preview}
            </p>
            <div class="mt-4 flex flex-wrap gap-2">
                <Button
                    size=Size::Sm variant=ButtonVariant::Outline
                    disabled=actions_disabled
                    on_click=Box::new(move || on_moderate.run((approve_id.clone(), approve_revision.clone(), BlogModerationStatus::Approved)))
                >
                    {approve_label}
                </Button>
                <Button
                    size=Size::Sm variant=ButtonVariant::Outline
                    disabled=actions_disabled
                    on_click=Box::new(move || on_moderate.run((spam_id.clone(), spam_revision.clone(), BlogModerationStatus::Spam)))
                >
                    {spam_label}
                </Button>
                <Button
                    size=Size::Sm variant=ButtonVariant::Outline
                    disabled=actions_disabled
                    on_click=Box::new(move || on_moderate.run((trash_id.clone(), trash_revision.clone(), BlogModerationStatus::Trash)))
                >
                    {trash_label}
                </Button>
            </div>
        </article>
    }
}

#[component]
fn ModerationEmptyState(message: String) -> impl IntoView {
    view! {
        <div class="rounded-xl border border-dashed border-border p-5 text-sm text-muted-foreground">
            {message}
        </div>
    }
}
