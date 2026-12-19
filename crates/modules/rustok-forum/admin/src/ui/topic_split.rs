use super::root::ForumAdminScope;
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use rustok_api::normalize_locale_tag;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::UiRouteContext;

use crate::i18n::t;
use crate::topic_split_model::{
    ForumTopicSplitIdentity, ForumTopicSplitReceipt, ForumTopicSplitReplyPage,
    build_forum_topic_split_command, forum_topic_split_candidate_label,
    forum_topic_split_reply_label, new_forum_topic_split_identity,
};
use crate::transport;

fn forum_topic_split_content_lang(locale: &str) -> String {
    normalize_locale_tag(locale).unwrap_or_else(|| "und".to_string())
}

#[component]
pub fn ForumTopicSplitAdmin() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let ui_locale = route_context.locale.clone();
    let requested_locale = ui_locale.clone().unwrap_or_else(|| "en".to_string());
    let auth_scope = ForumAdminScope::child();
    let token = use_token();
    let tenant = use_tenant();
    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (source_topic_id, set_source_topic_id) = signal(String::new());
    let (selected_reply_ids, set_selected_reply_ids) = signal(Vec::<String>::new());
    let (target_locale, set_target_locale) = signal(requested_locale.clone());
    let (target_title, set_target_title) = signal(String::new());
    let (target_slug, set_target_slug) = signal(String::new());
    let (reason, set_reason) = signal(String::new());
    let (identity, set_identity) = signal(new_forum_topic_split_identity(""));
    let (busy, set_busy) = signal(false);
    let (error, set_error) = signal(None::<String>);
    let (receipt, set_receipt) = signal(None::<ForumTopicSplitReceipt>);

    let title = t(
        ui_locale.as_deref(),
        "forum.split.title",
        "Split topic replies",
    );
    let subtitle = t(
        ui_locale.as_deref(),
        "forum.split.subtitle",
        "Create a new topic from one parent-closed set of replies through the idempotent Forum owner.",
    );
    let source_label = t(ui_locale.as_deref(), "forum.split.source", "Source topic");
    let choose_label = t(ui_locale.as_deref(), "forum.split.choose", "Choose a topic");
    let replies_label = t(
        ui_locale.as_deref(),
        "forum.split.replies",
        "Replies to move",
    );
    let no_replies_label = t(
        ui_locale.as_deref(),
        "forum.split.noReplies",
        "Choose a source topic with at least two replies.",
    );
    let locale_label = t(ui_locale.as_deref(), "forum.split.locale", "Target locale");
    let target_title_label = t(
        ui_locale.as_deref(),
        "forum.split.targetTitle",
        "Target title",
    );
    let slug_label = t(
        ui_locale.as_deref(),
        "forum.split.slug",
        "Target slug (optional)",
    );
    let reason_label = t(ui_locale.as_deref(), "forum.split.reason", "Reason");
    let submit_label = t(ui_locale.as_deref(), "forum.split.submit", "Split topic");
    let pending_label = t(ui_locale.as_deref(), "forum.split.pending", "Splitting…");
    let operation_label = t(
        ui_locale.as_deref(),
        "forum.split.operation",
        "Retry identity",
    );
    let target_id_label = t(
        ui_locale.as_deref(),
        "forum.split.targetId",
        "New topic identity",
    );
    let retry_hint = t(
        ui_locale.as_deref(),
        "forum.split.retryHint",
        "Exact retries keep both identities. Editing the source, selection or target fields rotates both.",
    );
    let complete_label = t(
        ui_locale.as_deref(),
        "forum.split.complete",
        "Split committed",
    );

    // Resolved by the request: the split panel is served from an `Async` admin route, so a
    // `LocalResource` here leaves the reader with the `Suspense` fallback. Each reader below
    // names the handle it reads, so the swap does not depend on capture order.
    let candidates = Resource::new(
        move || {
            (
                token.get(),
                tenant.get(),
                requested_locale.clone(),
                refresh_nonce.get(),
            )
        },
        move |(token, tenant, locale, _generation)| async move {
            auth_scope
                .read(async move {
                    transport::fetch_topic_split_candidates(token, tenant, locale).await
                })
                .await
        },
    );

    let replies = Resource::new(
        move || {
            (
                source_topic_id.get(),
                token.get(),
                tenant.get(),
                target_locale.get(),
            )
        },
        move |(source_topic_id, token, tenant, locale)| async move {
            auth_scope
                .read(async move {
                    let page = if source_topic_id.trim().is_empty() {
                        ForumTopicSplitReplyPage { items: Vec::new() }
                    } else {
                        transport::fetch_topic_split_replies(
                            token,
                            tenant,
                            source_topic_id.clone(),
                            locale.clone(),
                        )
                        .await?
                    };
                    Ok((source_topic_id, locale, page))
                })
                .await
        },
    );

    let submit_replies = replies;
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        if !auth_scope.current() || busy.get_untracked() {
            return;
        }
        set_error.set(None);
        let Some(Ok((loaded_topic, loaded_locale, reply_page))) = submit_replies.get_untracked()
        else {
            set_error.set(Some("Source replies are not available".to_string()));
            return;
        };
        if loaded_topic != source_topic_id.get_untracked()
            || loaded_locale != target_locale.get_untracked()
        {
            set_error.set(Some("Source replies are not available".to_string()));
            return;
        }
        let current_identity = identity.get_untracked();
        let command = match build_forum_topic_split_command(
            &current_identity,
            source_topic_id.get_untracked().as_str(),
            &reply_page,
            selected_reply_ids.get_untracked().as_slice(),
            target_locale.get_untracked().as_str(),
            target_title.get_untracked().as_str(),
            target_slug.get_untracked().as_str(),
            reason.get_untracked().as_str(),
        ) {
            Ok(command) => command,
            Err(message) => {
                set_error.set(Some(message));
                return;
            }
        };
        let token = token.get_untracked();
        let tenant = tenant.get_untracked();
        set_busy.set(true);
        auth_scope.spawn(async move {
            match transport::split_topic(token, tenant, command).await {
                Ok(result) => {
                    set_receipt.set(Some(result));
                    set_source_topic_id.set(String::new());
                    set_selected_reply_ids.set(Vec::new());
                    set_target_title.set(String::new());
                    set_target_slug.set(String::new());
                    set_reason.set(String::new());
                    set_identity.set(new_forum_topic_split_identity(""));
                    set_refresh_nonce.update(|value| *value += 1);
                }
                Err(message) => set_error.set(Some(message)),
            }
            set_busy.set(false);
        });
    };

    view! {
        <section class="space-y-6">
            <header class="rounded-[2rem] border border-border bg-gradient-to-br from-card via-card to-muted/40 px-6 py-7 shadow-sm lg:px-8">
                <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">"FORUM-21V"</p>
                <h1 class="mt-3 text-3xl font-semibold tracking-tight text-card-foreground">{title}</h1>
                <p class="mt-3 max-w-3xl text-sm leading-6 text-muted-foreground">{subtitle}</p>
            </header>

            {move || error.get().map(|message| view! {
                <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{message}</div>
            })}

            {move || receipt.get().map(|receipt| view! {
                <article class="rounded-[1.75rem] border border-emerald-500/30 bg-emerald-500/10 p-5 text-sm">
                    <h2 class="font-semibold text-foreground">{complete_label.clone()}</h2>
                    <dl class="mt-3 grid gap-2 text-muted-foreground sm:grid-cols-2">
                        <div><dt class="font-medium text-foreground">"Operation"</dt><dd class="font-mono text-xs">{receipt.operation_id}</dd></div>
                        <div><dt class="font-medium text-foreground">"Target"</dt><dd class="font-mono text-xs">{receipt.target_topic_id}</dd></div>
                        <div><dt class="font-medium text-foreground">"Moved replies"</dt><dd>{receipt.moved_reply_count}</dd></div>
                        <div><dt class="font-medium text-foreground">"Target published replies"</dt><dd>{receipt.target_resulting_published_reply_count}</dd></div>
                    </dl>
                </article>
            })}

            <form class="grid gap-6 xl:grid-cols-[minmax(0,1fr)_22rem]" on:submit=submit>
                <section class="space-y-6 rounded-[1.75rem] border border-border bg-card p-6 shadow-sm">
                    <Suspense fallback=move || view! { <div class="h-20 animate-pulse rounded-2xl bg-muted"></div> }>
                        {let view_candidates = candidates;
                        move || view_candidates.get().map(|result| match result {
                            Ok(items) => view! {
                                <label class="block space-y-2 text-sm font-medium text-foreground">
                                    <span class="block">{source_label.clone()}</span>
                                    <select disabled=move || busy.get()
                                        class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm"
                                        prop:value=move || source_topic_id.get()
                                        on:change=move |event| {
                                        if !auth_scope.current() || busy.get_untracked() { return; }
                                            let value = event_target_value(&event);
                                            set_source_topic_id.set(value.clone());
                                            set_selected_reply_ids.set(Vec::new());
                                            rotate_command_identity(
                                                set_identity,
                                                set_receipt,
                                                set_error,
                                                value.as_str(),
                                            );
                                        }
                                    >
                                        <option value="">{choose_label.clone()}</option>
                                        {items.into_iter().filter(|item| item.reply_count >= 2).map(|item| {
                                            let label = forum_topic_split_candidate_label(&item);
                                            view! { <option value=item.id>{label}</option> }
                                        }).collect_view()}
                                    </select>
                                </label>
                            }.into_any(),
                            Err(message) => view! { <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{message}</div> }.into_any(),
                        })}
                    </Suspense>

                    <section class="space-y-3">
                        <h2 class="text-sm font-semibold text-foreground">{replies_label}</h2>
                        <Suspense fallback=move || view! { <div class="h-36 animate-pulse rounded-2xl bg-muted"></div> }>
                            {let view_replies = replies;
                            move || view_replies.get().map(|result| match result {
                                Ok((loaded_topic, loaded_locale, page)) if loaded_topic == source_topic_id.get() && loaded_locale == target_locale.get() && !page.items.is_empty() => view! {
                                    <div class="max-h-96 space-y-2 overflow-y-auto rounded-2xl border border-border p-3">
                                        {page.items.into_iter().map(|reply| {
                                            let reply_id = reply.id.clone();
                                            let checked_id = reply_id.clone();
                                            let change_id = reply_id.clone();
                                            let label = forum_topic_split_reply_label(&reply);
                                            view! {
                                                <label class="flex items-start gap-3 rounded-xl px-3 py-2 text-sm hover:bg-muted/50">
                                                    <input disabled=move || busy.get()
                                                        class="mt-1"
                                                        type="checkbox"
                                                        prop:checked=move || selected_reply_ids.get().iter().any(|value| value == &checked_id)
                                                        on:change=move |event| {
                                        if !auth_scope.current() || busy.get_untracked() { return; }
                                                            let checked = event_target_checked(&event);
                                                            set_selected_reply_ids.update(|values| {
                                                                values.retain(|value| value != &change_id);
                                                                if checked {
                                                                    values.push(change_id.clone());
                                                                }
                                                            });
                                                            rotate_command_identity(
                                                                set_identity,
                                                                set_receipt,
                                                                set_error,
                                                                source_topic_id.get_untracked().as_str(),
                                                            );
                                                        }
                                                    />
                                                    <span>
                                                        <span class="block text-foreground">{label}</span>
                                                        <span class="mt-1 block break-all font-mono text-[11px] text-muted-foreground">{reply_id}</span>
                                                    </span>
                                                </label>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any(),
                                Ok(_) => view! { <div class="rounded-2xl border border-dashed border-border p-6 text-sm text-muted-foreground">{no_replies_label.clone()}</div> }.into_any(),
                                Err(message) => view! { <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{message}</div> }.into_any(),
                            })}
                        </Suspense>
                    </section>

                    <div class="grid gap-5 md:grid-cols-2">
                        <label class="space-y-2 text-sm font-medium text-foreground">
                            <span class="block">{locale_label}</span>
                            <input disabled=move || busy.get()
                                class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm"
                                maxlength=64
                                dir="ltr"
                                spellcheck="false"
                                prop:value=move || target_locale.get()
                                on:input=move |event| {
                                        if !auth_scope.current() || busy.get_untracked() { return; }
                                    set_target_locale.set(event_target_value(&event));
                                    rotate_command_identity(set_identity, set_receipt, set_error, source_topic_id.get_untracked().as_str());
                                }
                            />
                        </label>
                        <label class="space-y-2 text-sm font-medium text-foreground">
                            <span class="block">{slug_label}</span>
                            <input disabled=move || busy.get()
                                class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm"
                                maxlength=255
                                dir="ltr"
                                spellcheck="false"
                                prop:value=move || target_slug.get()
                                on:input=move |event| {
                                        if !auth_scope.current() || busy.get_untracked() { return; }
                                    set_target_slug.set(event_target_value(&event));
                                    rotate_command_identity(set_identity, set_receipt, set_error, source_topic_id.get_untracked().as_str());
                                }
                            />
                        </label>
                    </div>

                    <label class="block space-y-2 text-sm font-medium text-foreground">
                        <span class="block">{target_title_label}</span>
                        <input disabled=move || busy.get()
                            class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm"
                            maxlength=500
                            lang=move || forum_topic_split_content_lang(target_locale.get().as_str())
                            dir="auto"
                            prop:value=move || target_title.get()
                            on:input=move |event| {
                                        if !auth_scope.current() || busy.get_untracked() { return; }
                                set_target_title.set(event_target_value(&event));
                                rotate_command_identity(set_identity, set_receipt, set_error, source_topic_id.get_untracked().as_str());
                            }
                        />
                    </label>

                    <label class="block space-y-2 text-sm font-medium text-foreground">
                        <span class="block">{reason_label}</span>
                        <textarea disabled=move || busy.get() class="min-h-28 w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm" maxlength=500 prop:value=move || reason.get() on:input=move |event| {
                                        if !auth_scope.current() || busy.get_untracked() { return; }
                            set_reason.set(event_target_value(&event));
                            rotate_command_identity(set_identity, set_receipt, set_error, source_topic_id.get_untracked().as_str());
                        }></textarea>
                    </label>
                </section>

                <aside class="rounded-[1.75rem] border border-border bg-card p-6 shadow-sm xl:sticky xl:top-6 xl:self-start">
                    <p class="text-xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">{operation_label}</p>
                    <p class="mt-3 break-all font-mono text-xs text-foreground">{move || identity.get().operation_id}</p>
                    <p class="mt-5 text-xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">{target_id_label}</p>
                    <p class="mt-3 break-all font-mono text-xs text-foreground">{move || identity.get().target_topic_id}</p>
                    <p class="mt-4 text-xs leading-5 text-muted-foreground">{retry_hint}</p>
                    <button type="submit" class="mt-6 w-full rounded-full bg-primary px-5 py-3 text-sm font-medium text-primary-foreground disabled:opacity-60" disabled=move || busy.get()>
                        {move || if busy.get() { pending_label.clone() } else { submit_label.clone() }}
                    </button>
                </aside>
            </form>
        </section>
    }
}

fn rotate_command_identity(
    set_identity: WriteSignal<ForumTopicSplitIdentity>,
    set_receipt: WriteSignal<Option<ForumTopicSplitReceipt>>,
    set_error: WriteSignal<Option<String>>,
    source_topic_id: &str,
) {
    set_identity.set(new_forum_topic_split_identity(source_topic_id));
    set_receipt.set(None);
    set_error.set(None);
}

#[cfg(test)]
mod tests {
    use super::forum_topic_split_content_lang;

    #[test]
    fn split_target_content_lang_uses_shared_locale_normalization() {
        assert_eq!(forum_topic_split_content_lang("ar_sa"), "ar-SA");
        assert_eq!(forum_topic_split_content_lang("pt_br"), "pt-BR");
    }

    #[test]
    fn split_target_content_lang_fails_closed_for_invalid_locale() {
        assert_eq!(forum_topic_split_content_lang("not a locale"), "und");
    }
}
