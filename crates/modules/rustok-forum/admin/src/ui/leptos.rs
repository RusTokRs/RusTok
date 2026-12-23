use super::category_visuals::CategoryVisualEditor;
use super::root::ForumAdminScope;
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos_ui_routing::{use_route_query_value, use_route_query_writer};
use rustok_api::{RichTextDocument, normalize_locale_tag};
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_seo_panel::SeoEntityPanel;
use rustok_seo_targets::{SeoTargetSlug, builtin_slug as seo_builtin_slug};
use rustok_ui_core::UiRouteContext;

use crate::core::{
    CategoryFormSnapshot, ForumAdminActionButtonKind, ForumAdminBusyAction, ForumAdminBusySurface,
    ForumAdminCategoryRenderLabels, ForumAdminCollectionState, ForumAdminFormErrorLabels,
    ForumAdminHeaderLabels, ForumAdminMetricSurface, ForumAdminQuerySurface, ForumAdminSection,
    ForumAdminSeoSurface, ForumAdminTitleEnvelopeLabels, ForumAdminTopicRenderLabels,
    ReplyFormSnapshot, TopicFormSnapshot, category_card_view_model, category_select_options,
    category_sidebar_total_count, category_sidebar_view_model, format_count,
    forum_admin_action_button_class, forum_admin_busy_key, forum_admin_category_form_labels,
    forum_admin_category_matrix_labels, forum_admin_collection_state, forum_admin_delete_outcome,
    forum_admin_editing_thread_label, forum_admin_form_error_message,
    forum_admin_header_view_model, forum_admin_metric_accent_class,
    forum_admin_moderator_notes_copy_labels, forum_admin_open_query_intent,
    forum_admin_placeholder_policy, forum_admin_position_value, forum_admin_reply_preview_labels,
    forum_admin_reply_preview_shown_label, forum_admin_reset_query_intent,
    forum_admin_saved_query_intent, forum_admin_section_for_subpath, forum_admin_seo_copy_labels,
    forum_admin_sidebar_category_class, forum_admin_sidebar_copy_labels,
    forum_admin_status_badge_class, forum_admin_tag_chips, forum_admin_title_envelope_view_model,
    forum_admin_topic_form_labels, forum_admin_topic_stream_labels,
    forum_admin_topic_tag_count_label, forum_admin_transport_error_message, reply_card_view_model,
    result_item_count, route_selection_pending, selected_category_filter_label, selected_query_id,
    toggle_topic_quote_removal, topic_card_view_model, topic_category_filter,
};
use crate::i18n::t;
use crate::locale_switch::{
    ForumAdminLocaleSwitchDecision, category_locale_switch_decision, category_target_form,
    locale_candidate_matches_active, topic_locale_switch_decision, topic_target_form,
};
use crate::model::{
    CategoryListItem, HistoricalQuote, ReplyListItem, SavedQuoteReference, TopicListItem,
};
use crate::transport;
use crate::ui::category_dnd::CategoryDndGrid;
use crate::ui::richtext::ForumRichTextEditor;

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

fn forum_admin_content_lang(locale: &str) -> String {
    normalize_locale_tag(locale).unwrap_or_else(|| "und".to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SelectedCategoryDisplay {
    label: String,
    content_lang: Option<String>,
}

fn forum_admin_selected_category_display(
    categories: Option<Result<Vec<CategoryListItem>, String>>,
    selected_id: &str,
    all_categories_label: &str,
    filtered_category_label: &str,
) -> SelectedCategoryDisplay {
    let label = selected_category_filter_label(
        categories.clone(),
        selected_id,
        all_categories_label,
        filtered_category_label,
    );
    let content_lang = match categories {
        Some(Ok(items)) if !selected_id.trim().is_empty() => items
            .into_iter()
            .find(|item| item.id == selected_id)
            .map(|item| forum_admin_content_lang(item.effective_locale.as_str())),
        _ => None,
    };
    SelectedCategoryDisplay {
        label,
        content_lang,
    }
}

fn render_selected_category_label(value: SelectedCategoryDisplay) -> AnyView {
    match value.content_lang {
        Some(content_lang) => view! {
            <span data-forum-target-localized="" lang=content_lang dir="auto">{value.label}</span>
        }
        .into_any(),
        None => view! { <span>{value.label}</span> }.into_any(),
    }
}

#[component]
pub fn ForumAdmin() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let ui_locale = route_context.locale.clone();
    let selected_category_query =
        use_route_query_value(ForumAdminQuerySurface::Category.query_key());
    let selected_topic_query = use_route_query_value(ForumAdminQuerySurface::Topic.query_key());
    let query_writer = use_route_query_writer();
    let auth_scope = ForumAdminScope::child();
    let token = use_token();
    let tenant = use_tenant();
    let default_locale = route_context
        .locale
        .as_deref()
        .and_then(normalize_locale_tag)
        .unwrap_or_default();
    // The module declares `topics` and `categories`, so the workspace split is a
    // module decision with one owner (`forum_admin_section_for_subpath`), not an
    // ad-hoc string test in the view.
    let is_categories_page = forum_admin_section_for_subpath(route_context.subpath.as_deref())
        == ForumAdminSection::Categories;
    let header_labels = ForumAdminHeaderLabels {
        badge: t(ui_locale.as_deref(), "forum.badge", "forum control room"),
        categories_title: t(
            ui_locale.as_deref(),
            "forum.header.categoriesTitle",
            "Category architecture",
        ),
        topics_title: t(
            ui_locale.as_deref(),
            "forum.header.topicsTitle",
            "NodeBB-style moderation workspace",
        ),
        categories_body: t(
            ui_locale.as_deref(),
            "forum.header.categoriesBody",
            "Shape navigation clusters, assign moderation rules, and keep every forum area ready for new threads.",
        ),
        topics_body: t(
            ui_locale.as_deref(),
            "forum.header.topicsBody",
            "Review topic flow, open a thread for reply preview, and keep publishing controls next to the live feed.",
        ),
    };
    let header_view_model = forum_admin_header_view_model(is_categories_page, &header_labels);
    let metric_categories = t(
        ui_locale.as_deref(),
        "forum.metric.categories",
        "Categories",
    );
    let metric_topics = t(ui_locale.as_deref(), "forum.metric.topics", "Topics");
    let metric_reply_preview = t(
        ui_locale.as_deref(),
        "forum.metric.replyPreview",
        "Reply preview",
    );
    let load_category_error = t(
        ui_locale.as_deref(),
        "forum.error.loadCategory",
        "Failed to load category",
    );
    let load_topic_error = t(
        ui_locale.as_deref(),
        "forum.error.loadTopic",
        "Failed to load topic",
    );
    let category_required_error = t(
        ui_locale.as_deref(),
        "forum.error.categoryRequired",
        "Category name and slug are required.",
    );
    let topic_required_error = t(
        ui_locale.as_deref(),
        "forum.error.topicRequired",
        "Category, title and body are required.",
    );
    let save_category_error = t(
        ui_locale.as_deref(),
        "forum.error.saveCategory",
        "Failed to save category",
    );
    let save_topic_error = t(
        ui_locale.as_deref(),
        "forum.error.saveTopic",
        "Failed to save topic",
    );
    let reply_required_error = t(
        ui_locale.as_deref(),
        "forum.error.replyRequired",
        "Reply content is required.",
    );
    let reply_topic_required_error = t(
        ui_locale.as_deref(),
        "forum.error.replyTopicRequired",
        "Open a topic before posting a reply.",
    );
    let save_reply_error = t(
        ui_locale.as_deref(),
        "forum.error.saveReply",
        "Failed to post reply",
    );
    let delete_category_error = t(
        ui_locale.as_deref(),
        "forum.error.deleteCategory",
        "Failed to delete category",
    );
    let delete_topic_error = t(
        ui_locale.as_deref(),
        "forum.error.deleteTopic",
        "Failed to delete topic",
    );
    let restore_topic_error = t(
        ui_locale.as_deref(),
        "forum.error.restoreTopic",
        "Failed to restore topic",
    );
    let restore_reply_error = t(
        ui_locale.as_deref(),
        "forum.error.restoreReply",
        "Failed to restore reply",
    );
    let pin_topic_error = t(
        ui_locale.as_deref(),
        "forum.error.pinTopic",
        "Failed to update topic pinned status",
    );
    let lock_topic_error = t(
        ui_locale.as_deref(),
        "forum.error.lockTopic",
        "Failed to update topic locked status",
    );
    let close_topic_error = t(
        ui_locale.as_deref(),
        "forum.error.closeTopic",
        "Failed to update topic closed status",
    );
    let delete_reply_error = t(
        ui_locale.as_deref(),
        "forum.error.deleteReply",
        "Failed to delete reply",
    );
    let approve_reply_error = t(
        ui_locale.as_deref(),
        "forum.error.approveReply",
        "Failed to approve reply",
    );
    let reject_reply_error = t(
        ui_locale.as_deref(),
        "forum.error.rejectReply",
        "Failed to reject reply",
    );
    let locale_switch_load_error = t(
        ui_locale.as_deref(),
        "forum.error.localeSwitchLoad",
        "Failed to switch content locale",
    );
    let locale_switch_dirty_error = t(
        ui_locale.as_deref(),
        "forum.error.localeSwitchDirty",
        "Save or reset unsaved changes before switching content locale.",
    );
    let locale_switch_invalid_error = t(
        ui_locale.as_deref(),
        "forum.error.localeSwitchInvalid",
        "Content locale must not be empty.",
    );
    let locale_switch_pending_error = t(
        ui_locale.as_deref(),
        "forum.error.localeSwitchPending",
        "Apply or reset the pending content locale before saving.",
    );
    let locale_switch_reply_error = t(
        ui_locale.as_deref(),
        "forum.error.localeSwitchReplyDirty",
        "Post or clear the unsaved reply before switching topic locale.",
    );

    let form_error_labels = ForumAdminFormErrorLabels {
        category_required: category_required_error.clone(),
        topic_required: topic_required_error.clone(),
    };

    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    let (error, set_error) = signal(Option::<String>::None);
    let (busy_key, set_busy_key) = signal(Option::<String>::None);

    let (editing_category_id, set_editing_category_id) = signal(Option::<String>::None);
    let (category_locale, set_category_locale) = signal(default_locale.clone());
    let (category_locale_input, set_category_locale_input) = signal(default_locale.clone());
    let (category_name, set_category_name) = signal(String::new());
    let (category_slug, set_category_slug) = signal(String::new());
    let (category_description, set_category_description) = signal(String::new());
    let (category_icon, set_category_icon) = signal(String::new());
    let (category_color, set_category_color) = signal(String::new());
    let (category_position, set_category_position) = signal(0_i32);
    let (category_moderated, set_category_moderated) = signal(false);

    let (editing_topic_id, set_editing_topic_id) = signal(Option::<String>::None);
    let (topic_expected_revision, set_topic_expected_revision) = signal(Option::<String>::None);
    let (topic_saved_quotes, set_topic_saved_quotes) = signal(Vec::<SavedQuoteReference>::new());
    let (topic_removed_quote_ids, set_topic_removed_quote_ids) = signal(Vec::<String>::new());
    let (topic_locale, set_topic_locale) = signal(default_locale.clone());
    let (topic_locale_input, set_topic_locale_input) = signal(default_locale);
    let (topic_category_id, set_topic_category_id) = signal(String::new());
    let (topic_title, set_topic_title) = signal(String::new());
    let (topic_slug, set_topic_slug) = signal(String::new());
    let (topic_body, set_topic_body) = signal(RichTextDocument::empty());
    let (topic_tags, set_topic_tags) = signal(String::new());
    let (topic_filter_category_id, set_topic_filter_category_id) = signal(String::new());
    let (reply_body, set_reply_body) = signal(RichTextDocument::empty());
    let (topic_editor_epoch, set_topic_editor_epoch) = signal(0_u64);
    let (reply_editor_epoch, set_reply_editor_epoch) = signal(0_u64);

    let categories = loaded_resource(
        move || {
            let locale = if is_categories_page {
                category_locale.get()
            } else {
                topic_locale.get()
            };
            (token.get(), tenant.get(), refresh_nonce.get(), locale)
        },
        move |(token_value, tenant_value, _, locale)| async move {
            auth_scope
                .read(async move {
                    transport::fetch_category_tree(token_value, tenant_value, locale).await
                })
                .await
        },
    );

    let topics = loaded_resource(
        move || {
            (
                token.get(),
                tenant.get(),
                refresh_nonce.get(),
                topic_locale.get(),
                topic_filter_category_id.get(),
            )
        },
        move |(token_value, tenant_value, _, locale, category_id)| async move {
            auth_scope
                .read(async move {
                    transport::fetch_topics(
                        token_value,
                        tenant_value,
                        locale,
                        topic_category_filter(category_id),
                    )
                    .await
                })
                .await
        },
    );

    let replies = loaded_resource(
        move || {
            (
                token.get(),
                tenant.get(),
                refresh_nonce.get(),
                topic_locale.get(),
                editing_topic_id.get(),
            )
        },
        move |(token_value, tenant_value, _, locale, topic_id)| async move {
            auth_scope
                .read(async move {
                    match topic_id {
                        Some(topic_id) => {
                            transport::fetch_replies(token_value, tenant_value, topic_id, locale)
                                .await
                        }
                        None => Ok(Vec::new()),
                    }
                })
                .await
        },
    );

    let edit_category = Callback::new(move |category_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let locale = category_locale.get_untracked();
        let load_category_error = load_category_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Category,
            ForumAdminBusyAction::Edit,
            Some(category_id.as_str()),
        )));
        auth_scope.spawn(async move {
            let result =
                transport::fetch_category(token_value, tenant_value, category_id.clone(), locale)
                    .await;
            if selected_query_id(selected_category_query.get_untracked()).as_deref()
                != Some(category_id.as_str())
            {
                set_busy_key.set(None);
                return;
            }
            match result {
                Ok(category) => {
                    let form = CategoryFormSnapshot::from_detail(&category);
                    set_category_locale_input.set(form.locale.clone());
                    apply_category_to_form(
                        set_editing_category_id,
                        set_category_locale,
                        set_category_name,
                        set_category_slug,
                        set_category_description,
                        set_category_icon,
                        set_category_color,
                        set_category_position,
                        set_category_moderated,
                        form,
                    );
                }
                Err(err) => {
                    set_category_locale_input.set(category_locale.get_untracked());
                    clear_category_form(
                        set_editing_category_id,
                        set_category_name,
                        set_category_slug,
                        set_category_description,
                        set_category_icon,
                        set_category_color,
                        set_category_position,
                        set_category_moderated,
                    );
                    set_error.set(Some(forum_admin_transport_error_message(
                        load_category_error.as_str(),
                        err,
                    )));
                }
            }
            set_busy_key.set(None);
        });
    });

    let edit_topic = Callback::new(move |topic_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let locale = topic_locale.get_untracked();
        let load_topic_error = load_topic_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Edit,
            Some(topic_id.as_str()),
        )));
        auth_scope.spawn(async move {
            let result =
                transport::fetch_topic(token_value, tenant_value, topic_id.clone(), locale).await;
            if selected_query_id(selected_topic_query.get_untracked()).as_deref()
                != Some(topic_id.as_str())
            {
                set_busy_key.set(None);
                return;
            }
            match result {
                Ok(topic) => {
                    let form = TopicFormSnapshot::from_detail(&topic);
                    set_topic_locale_input.set(form.locale.clone());
                    set_topic_editor_epoch.update(|epoch| *epoch += 1);
                    apply_topic_to_form(
                        set_editing_topic_id,
                        set_topic_expected_revision,
                        set_topic_saved_quotes,
                        set_topic_removed_quote_ids,
                        set_topic_locale,
                        set_topic_category_id,
                        set_topic_title,
                        set_topic_slug,
                        set_topic_body,
                        set_topic_tags,
                        form,
                    );
                }
                Err(err) => {
                    set_topic_locale_input.set(topic_locale.get_untracked());
                    set_topic_editor_epoch.update(|epoch| *epoch += 1);
                    clear_topic_form(
                        set_editing_topic_id,
                        set_topic_expected_revision,
                        set_topic_saved_quotes,
                        set_topic_removed_quote_ids,
                        set_topic_category_id,
                        set_topic_title,
                        set_topic_slug,
                        set_topic_body,
                        set_topic_tags,
                    );
                    set_error.set(Some(forum_admin_transport_error_message(
                        load_topic_error.as_str(),
                        err,
                    )));
                }
            }
            set_busy_key.set(None);
        });
    });

    let category_switch_load_error = locale_switch_load_error.clone();
    let category_switch_dirty_error = locale_switch_dirty_error.clone();
    let category_switch_invalid_error = locale_switch_invalid_error.clone();
    let switch_category_locale = Callback::new(move |requested_locale: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let active_locale = category_locale.get_untracked();
        let current = CategoryFormSnapshot {
            editing_id: editing_category_id.get_untracked(),
            locale: active_locale.clone(),
            name: category_name.get_untracked(),
            slug: category_slug.get_untracked(),
            description: category_description.get_untracked(),
            icon: category_icon.get_untracked(),
            color: category_color.get_untracked(),
            position: category_position.get_untracked(),
            moderated: category_moderated.get_untracked(),
        };
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let load_error = category_switch_load_error.clone();
        let dirty_error = category_switch_dirty_error.clone();
        let invalid_error = category_switch_invalid_error.clone();
        let busy_item_id = current.editing_id.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Category,
            ForumAdminBusyAction::Edit,
            busy_item_id.as_deref(),
        )));
        auth_scope.spawn(async move {
            let persisted = match current.editing_id.as_ref() {
                Some(category_id) => match transport::fetch_category(
                    token_value.clone(),
                    tenant_value.clone(),
                    category_id.clone(),
                    active_locale.clone(),
                )
                .await
                {
                    Ok(category) => Some(CategoryFormSnapshot::from_detail(&category)),
                    Err(err) => {
                        set_category_locale_input.set(active_locale.clone());
                        set_error.set(Some(forum_admin_transport_error_message(
                            load_error.as_str(),
                            err,
                        )));
                        set_busy_key.set(None);
                        return;
                    }
                },
                None => None,
            };

            match category_locale_switch_decision(
                &current,
                persisted.as_ref(),
                requested_locale.as_str(),
            ) {
                ForumAdminLocaleSwitchDecision::Noop { locale } => {
                    set_category_locale_input.set(locale);
                }
                ForumAdminLocaleSwitchDecision::Invalid => {
                    set_category_locale_input.set(active_locale.clone());
                    set_error.set(Some(invalid_error));
                }
                ForumAdminLocaleSwitchDecision::BlockedDirty => {
                    set_category_locale_input.set(active_locale.clone());
                    set_error.set(Some(dirty_error));
                }
                ForumAdminLocaleSwitchDecision::Reload { locale } => {
                    if let Some(category_id) = current.editing_id.clone() {
                        match transport::fetch_category(
                            token_value,
                            tenant_value,
                            category_id,
                            locale.clone(),
                        )
                        .await
                        {
                            Ok(category) => {
                                let form = category_target_form(&category);
                                set_category_locale_input.set(form.locale.clone());
                                apply_category_to_form(
                                    set_editing_category_id,
                                    set_category_locale,
                                    set_category_name,
                                    set_category_slug,
                                    set_category_description,
                                    set_category_icon,
                                    set_category_color,
                                    set_category_position,
                                    set_category_moderated,
                                    form,
                                );
                            }
                            Err(err) => {
                                set_category_locale_input.set(active_locale.clone());
                                set_error.set(Some(forum_admin_transport_error_message(
                                    load_error.as_str(),
                                    err,
                                )));
                            }
                        }
                    } else {
                        set_category_locale.set(locale.clone());
                        set_category_locale_input.set(locale);
                    }
                }
            }
            set_busy_key.set(None);
        });
    });

    let topic_switch_load_error = locale_switch_load_error;
    let topic_switch_dirty_error = locale_switch_dirty_error;
    let topic_switch_invalid_error = locale_switch_invalid_error;
    let topic_switch_reply_error = locale_switch_reply_error.clone();
    let switch_topic_locale = Callback::new(move |requested_locale: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let active_locale = topic_locale.get_untracked();
        let current = TopicFormSnapshot {
            editing_id: editing_topic_id.get_untracked(),
            expected_source_revision_id: topic_expected_revision.get_untracked(),
            saved_quotes: topic_saved_quotes.get_untracked(),
            removed_quote_ids: topic_removed_quote_ids.get_untracked(),
            locale: active_locale.clone(),
            category_id: topic_category_id.get_untracked(),
            title: topic_title.get_untracked(),
            slug: topic_slug.get_untracked(),
            body: topic_body.get_untracked(),
            tags_raw: topic_tags.get_untracked(),
        };
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let load_error = topic_switch_load_error.clone();
        let dirty_error = topic_switch_dirty_error.clone();
        let invalid_error = topic_switch_invalid_error.clone();
        let reply_error = topic_switch_reply_error.clone();
        let busy_item_id = current.editing_id.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Edit,
            busy_item_id.as_deref(),
        )));
        auth_scope.spawn(async move {
            let persisted = match current.editing_id.as_ref() {
                Some(topic_id) => match transport::fetch_topic(
                    token_value.clone(),
                    tenant_value.clone(),
                    topic_id.clone(),
                    active_locale.clone(),
                )
                .await
                {
                    Ok(topic) => Some(TopicFormSnapshot::from_detail(&topic)),
                    Err(err) => {
                        set_topic_locale_input.set(active_locale.clone());
                        set_error.set(Some(forum_admin_transport_error_message(
                            load_error.as_str(),
                            err,
                        )));
                        set_busy_key.set(None);
                        return;
                    }
                },
                None => None,
            };

            if topic_body.get_untracked() != current.body {
                set_topic_locale_input.set(active_locale.clone());
                set_error.set(Some(dirty_error));
                set_busy_key.set(None);
                return;
            }
            match topic_locale_switch_decision(
                &current,
                persisted.as_ref(),
                requested_locale.as_str(),
            ) {
                ForumAdminLocaleSwitchDecision::Noop { locale } => {
                    set_topic_locale_input.set(locale);
                }
                ForumAdminLocaleSwitchDecision::Invalid => {
                    set_topic_locale_input.set(active_locale.clone());
                    set_error.set(Some(invalid_error));
                }
                ForumAdminLocaleSwitchDecision::BlockedDirty => {
                    set_topic_locale_input.set(active_locale.clone());
                    set_error.set(Some(dirty_error));
                }
                ForumAdminLocaleSwitchDecision::Reload { locale } => {
                    if (ReplyFormSnapshot {
                        locale: active_locale.clone(),
                        content: reply_body.get_untracked(),
                    })
                    .to_draft()
                    .is_some()
                    {
                        set_topic_locale_input.set(active_locale.clone());
                        set_error.set(Some(reply_error));
                        set_busy_key.set(None);
                        return;
                    }

                    if let Some(topic_id) = current.editing_id.clone() {
                        match transport::fetch_topic(
                            token_value,
                            tenant_value,
                            topic_id,
                            locale.clone(),
                        )
                        .await
                        {
                            Ok(topic) => {
                                if topic_body.get_untracked() != current.body {
                                    set_topic_locale_input.set(active_locale.clone());
                                    set_error.set(Some(dirty_error));
                                    set_busy_key.set(None);
                                    return;
                                }
                                if (ReplyFormSnapshot {
                                    locale: active_locale.clone(),
                                    content: reply_body.get_untracked(),
                                })
                                .to_draft()
                                .is_some()
                                {
                                    set_topic_locale_input.set(active_locale.clone());
                                    set_error.set(Some(reply_error));
                                    set_busy_key.set(None);
                                    return;
                                }
                                set_reply_editor_epoch.update(|epoch| *epoch += 1);
                                let form = topic_target_form(&topic);
                                set_topic_locale_input.set(form.locale.clone());
                                set_topic_editor_epoch.update(|epoch| *epoch += 1);
                                apply_topic_to_form(
                                    set_editing_topic_id,
                                    set_topic_expected_revision,
                                    set_topic_saved_quotes,
                                    set_topic_removed_quote_ids,
                                    set_topic_locale,
                                    set_topic_category_id,
                                    set_topic_title,
                                    set_topic_slug,
                                    set_topic_body,
                                    set_topic_tags,
                                    form,
                                );
                            }
                            Err(err) => {
                                set_topic_locale_input.set(active_locale.clone());
                                set_error.set(Some(forum_admin_transport_error_message(
                                    load_error.as_str(),
                                    err,
                                )));
                            }
                        }
                    } else {
                        set_topic_editor_epoch.update(|epoch| *epoch += 1);
                        set_reply_editor_epoch.update(|epoch| *epoch += 1);
                        set_topic_locale.set(locale.clone());
                        set_topic_locale_input.set(locale);
                    }
                }
            }
            set_busy_key.set(None);
        });
    });

    let initial_edit_category = edit_category;
    let initial_edit_topic = edit_topic;
    let handled_category = StoredValue::new(None::<Option<String>>);
    let handled_topic = StoredValue::new(None::<Option<String>>);
    Effect::new(move |_| {
        if !is_categories_page {
            return;
        }
        let selected = selected_query_id(selected_category_query.get());
        if !route_selection_pending(
            handled_category.get_value().as_ref(),
            &selected,
            busy_key.get().is_some(),
        ) {
            return;
        }
        handled_category.set_value(Some(selected.clone()));
        match selected {
            Some(category_id) => initial_edit_category.run(category_id),
            None => {
                set_category_locale_input.set(category_locale.get_untracked());
                clear_category_form(
                    set_editing_category_id,
                    set_category_name,
                    set_category_slug,
                    set_category_description,
                    set_category_icon,
                    set_category_color,
                    set_category_position,
                    set_category_moderated,
                );
            }
        }
    });
    Effect::new(move |_| {
        if is_categories_page {
            return;
        }
        let selected = selected_query_id(selected_topic_query.get());
        if !route_selection_pending(
            handled_topic.get_value().as_ref(),
            &selected,
            busy_key.get().is_some(),
        ) {
            return;
        }
        handled_topic.set_value(Some(selected.clone()));
        if editing_topic_id.get_untracked() != selected {
            set_reply_editor_epoch.update(|epoch| *epoch += 1);
            set_reply_body.set(RichTextDocument::empty());
        }
        match selected {
            Some(topic_id) => {
                if editing_topic_id.get_untracked().as_deref() != Some(topic_id.as_str()) {
                    initial_edit_topic.run(topic_id);
                }
            }
            None => {
                set_topic_locale_input.set(topic_locale.get_untracked());
                set_topic_editor_epoch.update(|epoch| *epoch += 1);
                clear_topic_form(
                    set_editing_topic_id,
                    set_topic_expected_revision,
                    set_topic_saved_quotes,
                    set_topic_removed_quote_ids,
                    set_topic_category_id,
                    set_topic_title,
                    set_topic_slug,
                    set_topic_body,
                    set_topic_tags,
                );
            }
        }
    });

    let category_query_writer = query_writer.clone();
    let topic_query_writer = query_writer.clone();
    let category_form_error_labels = form_error_labels.clone();
    let topic_form_error_labels = form_error_labels.clone();
    let category_pending_locale_error = locale_switch_pending_error.clone();
    let submit_category = move |ev: SubmitEvent| {
        ev.prevent_default();
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        set_error.set(None);
        let category_query_writer = category_query_writer.clone();
        let active_locale = category_locale.get_untracked();
        if !locale_candidate_matches_active(
            category_locale_input.get_untracked().as_str(),
            active_locale.as_str(),
        ) {
            set_error.set(Some(category_pending_locale_error.clone()));
            return;
        }
        let form = CategoryFormSnapshot {
            editing_id: editing_category_id.get_untracked(),
            locale: active_locale,
            name: category_name.get_untracked(),
            slug: category_slug.get_untracked(),
            description: category_description.get_untracked(),
            icon: category_icon.get_untracked(),
            color: category_color.get_untracked(),
            position: category_position.get_untracked(),
            moderated: category_moderated.get_untracked(),
        };
        let draft = match form.to_draft() {
            Ok(draft) => draft,
            Err(err) => {
                set_error.set(Some(forum_admin_form_error_message(
                    err,
                    &category_form_error_labels,
                )));
                return;
            }
        };
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let editing_id = form.editing_id.clone();
        let submitted_selection = selected_query_id(selected_category_query.get_untracked());
        let save_category_error = save_category_error.clone();
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Category,
            ForumAdminBusyAction::Save,
            None,
        )));
        auth_scope.spawn(async move {
            let result = match editing_id {
                Some(id) => transport::update_category(token_value, tenant_value, id, draft).await,
                None => transport::create_category(token_value, tenant_value, draft).await,
            };
            match result {
                Ok(category) => {
                    let category_id = category.id.clone();
                    let form = CategoryFormSnapshot::from_detail(&category);
                    set_category_locale_input.set(form.locale.clone());
                    apply_category_to_form(
                        set_editing_category_id,
                        set_category_locale,
                        set_category_name,
                        set_category_slug,
                        set_category_description,
                        set_category_icon,
                        set_category_color,
                        set_category_position,
                        set_category_moderated,
                        form,
                    );
                    set_refresh_nonce.update(|value| *value += 1);
                    if selected_query_id(selected_category_query.get_untracked())
                        == submitted_selection
                    {
                        category_query_writer.apply_query_intent(forum_admin_saved_query_intent(
                            ForumAdminQuerySurface::Category,
                            category_id,
                        ));
                    }
                }
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    save_category_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    };

    let topic_pending_locale_error = locale_switch_pending_error.clone();
    let submit_topic = move |ev: SubmitEvent| {
        ev.prevent_default();
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        set_error.set(None);
        let topic_query_writer = topic_query_writer.clone();
        let active_locale = topic_locale.get_untracked();
        if !locale_candidate_matches_active(
            topic_locale_input.get_untracked().as_str(),
            active_locale.as_str(),
        ) {
            set_error.set(Some(topic_pending_locale_error.clone()));
            return;
        }
        let form = TopicFormSnapshot {
            editing_id: editing_topic_id.get_untracked(),
            expected_source_revision_id: topic_expected_revision.get_untracked(),
            saved_quotes: topic_saved_quotes.get_untracked(),
            removed_quote_ids: topic_removed_quote_ids.get_untracked(),
            locale: active_locale,
            category_id: topic_category_id.get_untracked(),
            title: topic_title.get_untracked(),
            slug: topic_slug.get_untracked(),
            body: topic_body.get_untracked(),
            tags_raw: topic_tags.get_untracked(),
        };
        let draft = match form.to_draft() {
            Ok(draft) => draft,
            Err(err) => {
                set_error.set(Some(forum_admin_form_error_message(
                    err,
                    &topic_form_error_labels,
                )));
                return;
            }
        };
        let submitted_body = draft.body.clone();
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let editing_id = form.editing_id.clone();
        let submitted_selection = selected_query_id(selected_topic_query.get_untracked());
        let save_topic_error = save_topic_error.clone();
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Save,
            None,
        )));
        auth_scope.spawn(async move {
            let result = match editing_id {
                Some(id) => transport::update_topic(token_value, tenant_value, id, draft).await,
                None => transport::create_topic(token_value, tenant_value, draft).await,
            };
            match result {
                Ok(topic) => {
                    let topic_id = topic.id.clone();
                    let mut form = TopicFormSnapshot::from_detail(&topic);
                    let latest_body = topic_body.get_untracked();
                    if latest_body != submitted_body {
                        form.body = latest_body;
                    }
                    set_topic_locale_input.set(form.locale.clone());
                    set_topic_editor_epoch.update(|epoch| *epoch += 1);
                    apply_topic_to_form(
                        set_editing_topic_id,
                        set_topic_expected_revision,
                        set_topic_saved_quotes,
                        set_topic_removed_quote_ids,
                        set_topic_locale,
                        set_topic_category_id,
                        set_topic_title,
                        set_topic_slug,
                        set_topic_body,
                        set_topic_tags,
                        form,
                    );
                    set_refresh_nonce.update(|value| *value += 1);
                    if selected_query_id(selected_topic_query.get_untracked())
                        == submitted_selection
                    {
                        topic_query_writer.apply_query_intent(forum_admin_saved_query_intent(
                            ForumAdminQuerySurface::Topic,
                            topic_id,
                        ));
                    }
                }
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    save_topic_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    };

    let reply_pending_locale_error = locale_switch_pending_error;
    let submit_reply = Callback::new(move |ev: SubmitEvent| {
        ev.prevent_default();
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        set_error.set(None);
        let active_locale = topic_locale.get_untracked();
        if !locale_candidate_matches_active(
            topic_locale_input.get_untracked().as_str(),
            active_locale.as_str(),
        ) {
            set_error.set(Some(reply_pending_locale_error.clone()));
            return;
        }
        let Some(topic_id) = editing_topic_id.get_untracked() else {
            set_error.set(Some(reply_topic_required_error.clone()));
            return;
        };
        let Some(draft) = (ReplyFormSnapshot {
            locale: active_locale,
            content: reply_body.get_untracked(),
        })
        .to_draft() else {
            set_error.set(Some(reply_required_error.clone()));
            return;
        };
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let submitted_body = draft.content.clone();
        let save_reply_error = save_reply_error.clone();
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Reply,
            ForumAdminBusyAction::Save,
            Some(topic_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::create_reply(token_value, tenant_value, topic_id, draft).await {
                Ok(_) => {
                    if reply_body.get_untracked() == submitted_body {
                        set_reply_editor_epoch.update(|epoch| *epoch += 1);
                        set_reply_body.set(RichTextDocument::empty());
                    }
                    set_refresh_nonce.update(|value| *value += 1);
                }
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    save_reply_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let delete_category_query_writer = query_writer.clone();
    let delete_category = Callback::new(move |category_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let delete_category_error = delete_category_error.clone();
        let delete_category_query_writer = delete_category_query_writer.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Category,
            ForumAdminBusyAction::Delete,
            Some(category_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::delete_category(token_value, tenant_value, category_id.clone()).await {
                Ok(()) => {
                    let outcome = forum_admin_delete_outcome(
                        ForumAdminQuerySurface::Category,
                        editing_category_id.get_untracked().as_deref(),
                        category_id.as_str(),
                    );
                    if let Some(intent) = outcome.route_query_intent
                        && selected_query_id(selected_category_query.get_untracked()).as_deref()
                            == Some(category_id.as_str())
                    {
                        delete_category_query_writer.apply_query_intent(intent);
                    }
                    if outcome.should_clear_form {
                        set_category_locale_input.set(category_locale.get_untracked());
                        clear_category_form(
                            set_editing_category_id,
                            set_category_name,
                            set_category_slug,
                            set_category_description,
                            set_category_icon,
                            set_category_color,
                            set_category_position,
                            set_category_moderated,
                        );
                    }
                    if outcome.should_refresh {
                        set_refresh_nonce.update(|value| *value += 1);
                    }
                }
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    delete_category_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let delete_topic_query_writer = query_writer.clone();
    let delete_topic = Callback::new(move |topic_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let delete_topic_error = delete_topic_error.clone();
        let delete_topic_query_writer = delete_topic_query_writer.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Delete,
            Some(topic_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::delete_topic(token_value, tenant_value, topic_id.clone()).await {
                Ok(()) => {
                    let outcome = forum_admin_delete_outcome(
                        ForumAdminQuerySurface::Topic,
                        editing_topic_id.get_untracked().as_deref(),
                        topic_id.as_str(),
                    );
                    if let Some(intent) = outcome.route_query_intent
                        && selected_query_id(selected_topic_query.get_untracked()).as_deref()
                            == Some(topic_id.as_str())
                    {
                        delete_topic_query_writer.apply_query_intent(intent);
                    }
                    if outcome.should_clear_form {
                        set_reply_editor_epoch.update(|epoch| *epoch += 1);
                        set_reply_body.set(RichTextDocument::empty());
                        set_topic_locale_input.set(topic_locale.get_untracked());
                        set_topic_editor_epoch.update(|epoch| *epoch += 1);
                        clear_topic_form(
                            set_editing_topic_id,
                            set_topic_expected_revision,
                            set_topic_saved_quotes,
                            set_topic_removed_quote_ids,
                            set_topic_category_id,
                            set_topic_title,
                            set_topic_slug,
                            set_topic_body,
                            set_topic_tags,
                        );
                    }
                    if outcome.should_refresh {
                        set_refresh_nonce.update(|value| *value += 1);
                    }
                }
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    delete_topic_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let restore_topic = Callback::new(move |topic_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let restore_topic_error = restore_topic_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Moderate,
            Some(topic_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::restore_topic(token_value, tenant_value, topic_id).await {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    restore_topic_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let restore_reply = Callback::new(move |reply_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let restore_reply_error = restore_reply_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Reply,
            ForumAdminBusyAction::Moderate,
            Some(reply_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::restore_reply(token_value, tenant_value, reply_id).await {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    restore_reply_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let pin_topic = Callback::new(move |(topic_id, pinned): (String, bool)| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let pin_topic_error = pin_topic_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Moderate,
            Some(topic_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::pin_topic(token_value, tenant_value, topic_id, pinned).await {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    pin_topic_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let lock_topic = Callback::new(move |(topic_id, locked): (String, bool)| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let lock_topic_error = lock_topic_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Moderate,
            Some(topic_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::lock_topic(token_value, tenant_value, topic_id, locked).await {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    lock_topic_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let toggle_close_topic = Callback::new(move |(topic_id, should_close): (String, bool)| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let close_topic_error = close_topic_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Topic,
            ForumAdminBusyAction::Moderate,
            Some(topic_id.as_str()),
        )));
        auth_scope.spawn(async move {
            let res = if should_close {
                transport::close_topic(token_value, tenant_value, topic_id).await
            } else {
                transport::reopen_topic(token_value, tenant_value, topic_id).await
            };
            match res {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    close_topic_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let delete_reply = Callback::new(move |reply_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let delete_reply_error = delete_reply_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Reply,
            ForumAdminBusyAction::Delete,
            Some(reply_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::delete_reply(token_value, tenant_value, reply_id).await {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    delete_reply_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let approve_reply = Callback::new(move |(reply_id, topic_id): (String, String)| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let approve_reply_error = approve_reply_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Reply,
            ForumAdminBusyAction::Moderate,
            Some(reply_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::approve_reply(token_value, tenant_value, reply_id, topic_id).await {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    approve_reply_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let reject_reply = Callback::new(move |(reply_id, topic_id): (String, String)| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        let token_value = token.get_untracked();
        let tenant_value = tenant.get_untracked();
        let reject_reply_error = reject_reply_error.clone();
        set_error.set(None);
        set_busy_key.set(Some(forum_admin_busy_key(
            ForumAdminBusySurface::Reply,
            ForumAdminBusyAction::Moderate,
            Some(reply_id.as_str()),
        )));
        auth_scope.spawn(async move {
            match transport::reject_reply(token_value, tenant_value, reply_id, topic_id).await {
                Ok(()) => set_refresh_nonce.update(|value| *value += 1),
                Err(err) => set_error.set(Some(forum_admin_transport_error_message(
                    reject_reply_error.as_str(),
                    err,
                ))),
            }
            set_busy_key.set(None);
        });
    });

    let topic_count = move || result_item_count(topics.get());
    let category_count = move || result_item_count(categories.get());
    let reply_preview_count = move || result_item_count(replies.get());
    let open_category_query_writer = query_writer.clone();
    let open_topic_query_writer = query_writer.clone();
    let reset_category_query_writer = query_writer.clone();
    let reset_topic_query_writer = query_writer.clone();
    let open_category = Callback::new(move |category_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        open_category_query_writer.apply_query_intent(forum_admin_open_query_intent(
            ForumAdminQuerySurface::Category,
            category_id,
        ));
    });
    let open_topic = Callback::new(move |topic_id: String| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        open_topic_query_writer.apply_query_intent(forum_admin_open_query_intent(
            ForumAdminQuerySurface::Topic,
            topic_id,
        ));
    });
    let reset_category = Callback::new(move |_| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        reset_category_query_writer.apply_query_intent(forum_admin_reset_query_intent(
            ForumAdminQuerySurface::Category,
        ));
        set_category_locale_input.set(category_locale.get_untracked());
        clear_category_form(
            set_editing_category_id,
            set_category_name,
            set_category_slug,
            set_category_description,
            set_category_icon,
            set_category_color,
            set_category_position,
            set_category_moderated,
        );
    });
    let reset_topic = Callback::new(move |_| {
        if !auth_scope.current() || busy_key.get_untracked().is_some() {
            return;
        }
        set_reply_editor_epoch.update(|epoch| *epoch += 1);
        set_reply_body.set(RichTextDocument::empty());
        reset_topic_query_writer.apply_query_intent(forum_admin_reset_query_intent(
            ForumAdminQuerySurface::Topic,
        ));
        set_topic_locale_input.set(topic_locale.get_untracked());
        set_topic_editor_epoch.update(|epoch| *epoch += 1);
        clear_topic_form(
            set_editing_topic_id,
            set_topic_expected_revision,
            set_topic_saved_quotes,
            set_topic_removed_quote_ids,
            set_topic_category_id,
            set_topic_title,
            set_topic_slug,
            set_topic_body,
            set_topic_tags,
        );
    });

    view! {
        <div class="space-y-6">
            <header class="overflow-hidden rounded-[2rem] border border-border bg-gradient-to-br from-card via-card to-muted/40 shadow-sm">
                <div class="grid gap-6 px-6 py-7 lg:grid-cols-[minmax(0,1.5fr)_minmax(0,1fr)] lg:px-8">
                    <div class="space-y-4">
                        <div class="inline-flex items-center gap-2 rounded-full border border-border/70 bg-background/80 px-3 py-1 text-[11px] font-semibold uppercase tracking-[0.26em] text-muted-foreground">
                            <span class="h-2 w-2 rounded-full bg-amber-500"></span>
                            {header_view_model.badge.clone()}
                        </div>
                        <div class="space-y-2">
                            <h1 class="text-3xl font-semibold tracking-tight text-card-foreground">
                                {header_view_model.title.clone()}
                            </h1>
                            <p class="max-w-2xl text-sm leading-6 text-muted-foreground">
                                {header_view_model.body.clone()}
                            </p>
                        </div>
                    </div>
                    <div class="grid gap-3 sm:grid-cols-3 lg:grid-cols-1 xl:grid-cols-3">
                        <MetricCard
                            label=metric_categories.clone()
                            value=Signal::derive(move || format_count(category_count()))
                            accent_class=forum_admin_metric_accent_class(ForumAdminMetricSurface::Categories)
                        />
                        <MetricCard
                            label=metric_topics.clone()
                            value=Signal::derive(move || format_count(topic_count()))
                            accent_class=forum_admin_metric_accent_class(ForumAdminMetricSurface::Topics)
                        />
                        <MetricCard
                            label=metric_reply_preview.clone()
                            value=Signal::derive(move || format_count(reply_preview_count()))
                            accent_class=forum_admin_metric_accent_class(ForumAdminMetricSurface::ReplyPreview)
                        />
                    </div>
                </div>
            </header>

            {move || error.get().map(|value| view! {
                <div class="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{value}</div>
            })}

            {if is_categories_page {
                view! {
                    <CategoriesPage
                        categories=categories
                        set_refresh_nonce=set_refresh_nonce
                        auth_scope=auth_scope
                        busy_key=busy_key
                        set_busy_key=set_busy_key
                        set_error=set_error
                        editing_id=editing_category_id
                        locale=category_locale
                        locale_input=category_locale_input
                        set_locale_input=set_category_locale_input
                        name=category_name
                        set_name=set_category_name
                        slug=category_slug
                        set_slug=set_category_slug
                        description=category_description
                        set_description=set_category_description
                        icon=category_icon
                        set_icon=set_category_icon
                        color=category_color
                        set_color=set_category_color
                        position=category_position
                        set_position=set_category_position
                        moderated=category_moderated
                        set_moderated=set_category_moderated
                        on_locale_switch=switch_category_locale
                        on_edit=open_category
                        on_delete=delete_category
                        on_submit=submit_category
                        on_reset=reset_category
                    />
                }.into_any()
            } else {
                view! {
                    <TopicsPage
                        categories=categories
                        topics=topics
                        replies=replies
                        reply_body=reply_body
                        set_reply_body=set_reply_body
                        topic_editor_epoch=topic_editor_epoch
                        reply_editor_epoch=reply_editor_epoch
                        busy_key=busy_key
                        editing_id=editing_topic_id
                        locale=topic_locale
                        locale_input=topic_locale_input
                        set_locale_input=set_topic_locale_input
                        category_id=topic_category_id
                        set_category_id=set_topic_category_id
                        title=topic_title
                        set_title=set_topic_title
                        slug=topic_slug
                        set_slug=set_topic_slug
                        body=topic_body
                        set_body=set_topic_body
                        tags=topic_tags
                        set_tags=set_topic_tags
                        quote_source_revision=topic_expected_revision
                        saved_quotes=topic_saved_quotes
                        removed_quote_ids=topic_removed_quote_ids
                        set_removed_quote_ids=set_topic_removed_quote_ids
                        filter_category_id=topic_filter_category_id
                        set_filter_category_id=set_topic_filter_category_id
                        on_locale_switch=switch_topic_locale
                        on_edit=open_topic
                        on_delete=delete_topic
                        on_restore=restore_topic
                        on_pin=pin_topic
                        on_lock=lock_topic
                        on_close_reopen=toggle_close_topic
                        on_delete_reply=delete_reply
                        on_restore_reply=restore_reply
                        on_approve_reply=approve_reply
                        on_reject_reply=reject_reply
                        on_submit=submit_topic
                        on_submit_reply=submit_reply
                        on_reset=reset_topic
                    />
                }.into_any()
            }}
        </div>
    }
}

#[derive(Clone)]
enum HistoricalPreviewState {
    Loading,
    Unavailable,
    Ready(HistoricalQuote),
}

#[component]
fn HistoricalQuotePreview(
    reference: SavedQuoteReference,
    editing_id: ReadSignal<Option<String>>,
    source_revision: ReadSignal<Option<String>>,
    source_locale: ReadSignal<String>,
    busy_key: ReadSignal<Option<String>>,
    removed_ids: ReadSignal<Vec<String>>,
) -> impl IntoView {
    let auth_scope = ForumAdminScope::child();
    let token = use_token();
    let tenant = use_tenant();
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let open_label = t(
        ui_locale.as_deref(),
        "forum.quotes.openHistory",
        "Open historical quote",
    );
    let close_label = t(
        ui_locale.as_deref(),
        "forum.quotes.closeHistory",
        "Close historical quote",
    );
    let loading_label = t(
        ui_locale.as_deref(),
        "forum.quotes.loadingHistory",
        "Loading historical quote…",
    );
    let unavailable_label = t(
        ui_locale.as_deref(),
        "forum.quotes.unavailableHistory",
        "Historical quote unavailable.",
    );
    let revision = StoredValue::new(reference.revision_id.clone());
    let reference = StoredValue::new(reference);
    let scope = Signal::derive(move || {
        (
            token.get(),
            tenant.get(),
            editing_id.get(),
            source_revision.get(),
            source_locale.get(),
            busy_key.get().is_none()
                && !removed_ids.with(|ids| revision.with_value(|id| ids.contains(id))),
        )
    });
    // Requests are scoped to this mounted preview; no server UUID dependency
    // or browser random source is needed to invalidate an older response.
    let generation = RwSignal::new(0_u64);
    let state = RwSignal::new(None);
    Effect::new(move |_| {
        scope.get();
        generation.update(|value| *value = value.wrapping_add(1));
        state.set(None);
    });
    let toggle = move |_| {
        if !auth_scope.current() {
            return;
        }
        let captured = scope.get_untracked();
        if !captured.5 || captured.0.is_none() || captured.2.is_none() {
            return;
        }
        generation.update(|value| *value = value.wrapping_add(1));
        let request = generation.get_untracked();
        if state.with_untracked(|value: &Option<(_, HistoricalPreviewState)>| {
            value
                .as_ref()
                .is_some_and(|(opened_scope, _)| opened_scope == &captured)
        }) {
            state.set(None);
            return;
        }
        state.set(Some((captured.clone(), HistoricalPreviewState::Loading)));
        let reference = reference.get_value();
        auth_scope.spawn(async move {
            let response = transport::fetch_historical_quote(
                captured.0.clone(),
                captured.1.clone(),
                reference,
            )
            .await;
            if generation.try_get_untracked() != Some(request) || scope.get_untracked() != captured
            {
                return;
            }
            state.set(Some((
                captured,
                match response {
                    Ok(Some(quote)) => HistoricalPreviewState::Ready(quote),
                    Ok(None) | Err(_) => HistoricalPreviewState::Unavailable,
                },
            )));
        });
    };
    view! {
        <div class="space-y-2">
            <button type="button" class="rounded-md border border-border px-3 py-1 text-xs"
                disabled=move || !scope.with(|value| value.5 && value.0.is_some() && value.2.is_some())
                aria-expanded=move || state.with(|value| value.as_ref().is_some_and(|(opened, _)| *opened == scope.get()))
                on:click=toggle>
                {move || if state.with(|value| value.as_ref().is_some_and(|(opened, _)| *opened == scope.get())) { close_label.clone() } else { open_label.clone() }}
            </button>
            {move || {
                if !scope.with(|value| value.5 && value.0.is_some() && value.2.is_some()) {
                    return ().into_any();
                }
                let current_scope = scope.get();
                match state.get().filter(|(opened, _)| opened == &current_scope).map(|(_, preview)| preview) {
                    Some(HistoricalPreviewState::Loading) => view! { <p role="status" class="text-xs text-muted-foreground">{loading_label.clone()}</p> }.into_any(),
                    Some(HistoricalPreviewState::Unavailable) => view! { <p role="status" class="text-xs text-muted-foreground">{unavailable_label.clone()}</p> }.into_any(),
                    Some(HistoricalPreviewState::Ready(quote)) => view! {
                        <div class="rounded-md border border-border p-3 text-sm" lang=quote.locale dir="auto">
                            {quote.title.map(|title| view! { <p class="font-semibold">{title}</p> })}
                            <p class="whitespace-pre-wrap break-words">{quote.content_plain_text}</p>
                        </div>
                    }.into_any(),
                    None => ().into_any(),
                }
            }}
        </div>
    }
}

#[component]
fn MetricCard(label: String, value: Signal<String>, accent_class: &'static str) -> impl IntoView {
    view! {
        <article class="rounded-[1.5rem] border border-border/80 bg-background/80 p-4 backdrop-blur">
            <div class="flex items-center gap-3">
                <span class=format!("h-3 w-3 rounded-full {}", accent_class)></span>
                <span class="text-xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                    {label}
                </span>
            </div>
            <div class="mt-4 text-2xl font-semibold text-foreground">{move || value.get()}</div>
        </article>
    }
}

#[component]
fn InsightTile(title: String, body: String) -> impl IntoView {
    view! {
        <article class="rounded-[1.35rem] border border-border bg-background/80 p-4">
            <h3 class="text-sm font-semibold text-foreground">{title}</h3>
            <p class="mt-2 text-sm leading-6 text-muted-foreground">{body}</p>
        </article>
    }
}

#[component]
fn FieldShell(label: String, hint: String, children: Children) -> impl IntoView {
    view! {
        <label class="block space-y-2">
            <span class="block text-sm font-medium text-foreground">{label}</span>
            <span class="block text-xs leading-5 text-muted-foreground">{hint}</span>
            {children()}
        </label>
    }
}

#[component]
fn SidebarStat(label: String, value: Signal<String>) -> impl IntoView {
    view! {
        <div class="rounded-2xl border border-border bg-card px-4 py-3">
            <p class="text-[11px] font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                {label}
            </p>
            <p class="mt-2 text-sm font-medium text-foreground">{move || value.get()}</p>
        </div>
    }
}

#[component]
fn StaticChip(label: String) -> impl IntoView {
    view! {
        <span class="rounded-full bg-muted px-2.5 py-1 text-xs font-medium text-muted-foreground">
            {label}
        </span>
    }
}

#[component]
fn CategoriesPage(
    categories: Resource<Result<Vec<CategoryListItem>, String>>,
    set_refresh_nonce: WriteSignal<u64>,
    auth_scope: ForumAdminScope,
    busy_key: ReadSignal<Option<String>>,
    set_busy_key: WriteSignal<Option<String>>,
    set_error: WriteSignal<Option<String>>,
    editing_id: ReadSignal<Option<String>>,
    locale: ReadSignal<String>,
    locale_input: ReadSignal<String>,
    set_locale_input: WriteSignal<String>,
    name: ReadSignal<String>,
    set_name: WriteSignal<String>,
    slug: ReadSignal<String>,
    set_slug: WriteSignal<String>,
    description: ReadSignal<String>,
    set_description: WriteSignal<String>,
    icon: ReadSignal<String>,
    set_icon: WriteSignal<String>,
    color: ReadSignal<String>,
    set_color: WriteSignal<String>,
    position: ReadSignal<i32>,
    set_position: WriteSignal<i32>,
    moderated: ReadSignal<bool>,
    set_moderated: WriteSignal<bool>,
    on_locale_switch: Callback<String>,
    on_edit: Callback<String>,
    on_delete: Callback<String>,
    on_submit: impl Fn(SubmitEvent) + 'static,
    on_reset: Callback<()>,
) -> impl IntoView {
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let placeholders = forum_admin_placeholder_policy(locale.get_untracked().as_str());
    let switch_locale_label = t(
        ui_locale.as_deref(),
        "forum.form.switchLocale",
        "Load locale",
    );
    let matrix_labels = forum_admin_category_matrix_labels(
        t(
            ui_locale.as_deref(),
            "forum.categories.matrixLabel",
            "Category matrix",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.matrixTitle",
            "Forum sections",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.matrixBody",
            "This view keeps category hierarchy, counts, and moderation switches close together so moderators can shape the forum like a community map instead of a plain CRUD table.",
        ),
        t(ui_locale.as_deref(), "forum.categories.new", "New category"),
    );
    let notes_copy = forum_admin_moderator_notes_copy_labels(
        t(
            ui_locale.as_deref(),
            "forum.categories.notesLabel",
            "Moderator notes",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.noteIconTitle",
            "Icon + color",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.noteIconBody",
            "Use both so each category reads like a quick visual stop in the sidebar.",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.notePositionTitle",
            "Initial order",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.notePositionBody",
            "Use the category tree to reorder and nest existing categories.",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.noteModeratedTitle",
            "Moderated",
        ),
        t(
            ui_locale.as_deref(),
            "forum.categories.noteModeratedBody",
            "Turn this on for queues that need stricter review before topics go live.",
        ),
    );
    let category_form_labels = forum_admin_category_form_labels(
        t(
            ui_locale.as_deref(),
            "forum.categories.composerLabel",
            "Composer",
        ),
        t(ui_locale.as_deref(), "forum.form.locale", "Locale"),
        t(
            ui_locale.as_deref(),
            "forum.form.localeHintCategory",
            "Published locale for this category. Load a different locale explicitly before editing its translation.",
        ),
        t(ui_locale.as_deref(), "forum.form.name", "Name"),
        t(
            ui_locale.as_deref(),
            "forum.form.nameHint",
            "Human-friendly label shown in the admin and forum nav.",
        ),
        t(ui_locale.as_deref(), "forum.form.slug", "Slug"),
        t(
            ui_locale.as_deref(),
            "forum.form.slugHintCategory",
            "Stable identifier for routing and lookups.",
        ),
        t(
            ui_locale.as_deref(),
            "forum.form.description",
            "Description",
        ),
        t(
            ui_locale.as_deref(),
            "forum.form.descriptionHint",
            "Short community-facing summary.",
        ),
        t(ui_locale.as_deref(), "forum.form.icon", "Icon"),
        t(
            ui_locale.as_deref(),
            "forum.form.iconHint",
            "Optional short token or icon name.",
        ),
        t(ui_locale.as_deref(), "forum.form.color", "Color"),
        t(
            ui_locale.as_deref(),
            "forum.form.colorHint",
            "Accent color, for example `#f59e0b`.",
        ),
        t(ui_locale.as_deref(), "forum.form.position", "Position"),
        t(
            ui_locale.as_deref(),
            "forum.form.positionHint",
            "Initial position for a new category. Reorder existing categories in the category tree.",
        ),
        t(
            ui_locale.as_deref(),
            "forum.form.moderatedTitle",
            "Moderated queue",
        ),
        t(
            ui_locale.as_deref(),
            "forum.form.moderatedHint",
            "Topics in this category should flow through stricter review.",
        ),
        t(
            ui_locale.as_deref(),
            "forum.form.saveCategory",
            "Save category",
        ),
        t(
            ui_locale.as_deref(),
            "forum.form.createCategory",
            "Create category",
        ),
        t(ui_locale.as_deref(), "forum.form.reset", "Reset"),
    );
    let edit_title = t(
        ui_locale.as_deref(),
        "forum.categories.editTitle",
        "Edit category",
    );
    let create_title = t(
        ui_locale.as_deref(),
        "forum.categories.createTitle",
        "Create category",
    );
    let live_edit_label = t(
        ui_locale.as_deref(),
        "forum.categories.liveEdit",
        "Live edit",
    );
    let category_title_labels = ForumAdminTitleEnvelopeLabels {
        edit_title: edit_title.clone(),
        create_title: create_title.clone(),
        active_badge: live_edit_label.clone(),
    };
    let category_heading_labels = category_title_labels.clone();
    let category_badge_labels = category_title_labels.clone();
    let category_seo_copy = forum_admin_seo_copy_labels(
        ForumAdminSeoSurface::Category,
        t(
            locale.get_untracked().as_str().into(),
            "forum.categories.seo.title",
            "Category SEO",
        ),
        t(
            locale.get_untracked().as_str().into(),
            "forum.categories.seo.subtitle",
            "Explicit metadata, social tags and diagnostics for the selected forum category.",
        ),
        t(
            locale.get_untracked().as_str().into(),
            "forum.categories.seo.empty",
            "Create or open a category first. SEO stays attached to the forum category editor.",
        ),
    );
    view! {
        <section class="grid gap-6 xl:grid-cols-[minmax(0,1.45fr)_24rem]">
            <div class="space-y-6">
                <section class="rounded-[1.75rem] border border-border bg-card p-6 shadow-sm">
                    <div class="flex flex-wrap items-center justify-between gap-4">
                        <div>
                            <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                                {matrix_labels.matrix_label.clone()}
                            </p>
                            <h2 class="mt-2 text-2xl font-semibold text-card-foreground">
                                {matrix_labels.matrix_title.clone()}
                            </h2>
                        </div>
                        <button
                            type="button"
                            class="rounded-full border border-border bg-background px-4 py-2 text-sm font-medium text-foreground transition hover:bg-muted"
                            disabled=move || busy_key.get().is_some()
                            on:click=move |_| on_reset.run(())
                        >
                            {matrix_labels.new_category_label.clone()}
                        </button>
                    </div>
                    <p class="mt-3 max-w-2xl text-sm leading-6 text-muted-foreground">
                        {matrix_labels.matrix_body.clone()}
                    </p>
                    <Suspense fallback=move || view! { <div class="mt-6 h-48 animate-pulse rounded-[1.5rem] bg-muted"></div> }>
                        {move || categories.get().map(|result| match result {
                  Ok(items) if !items.is_empty() => view! {
                      <CategoryDndGrid
                          items=items
                          editing_id=editing_id.get()
                          auth_scope=auth_scope
                          busy_key=busy_key
                          set_busy_key=set_busy_key
                          set_error=set_error
                          on_edit=on_edit
                          on_delete=on_delete
                          set_refresh_nonce=set_refresh_nonce
                          locale=ui_locale.clone()
                      />
                  }.into_any(),
                  other => render_category_grid(other, editing_id.get(), busy_key.get(), on_edit, on_delete, ui_locale.clone()),
              })}
                    </Suspense>
                </section>

                <section class="rounded-[1.75rem] border border-border bg-gradient-to-br from-card via-card to-muted/30 p-6 shadow-sm">
                    <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                        {notes_copy.notes_label.clone()}
                    </p>
                    <div class="mt-4 grid gap-4 md:grid-cols-3">
                        <InsightTile
                            title=notes_copy.note_icon_title.clone()
                            body=notes_copy.note_icon_body.clone()
                        />
                        <InsightTile
                            title=notes_copy.note_position_title.clone()
                            body=notes_copy.note_position_body.clone()
                        />
                        <InsightTile
                            title=notes_copy.note_moderated_title.clone()
                            body=notes_copy.note_moderated_body.clone()
                        />
                    </div>
                </section>
            </div>

            <section class="rounded-[1.75rem] border border-border bg-card p-6 shadow-sm xl:sticky xl:top-6 xl:self-start">
                <div class="flex items-center justify-between gap-3">
                    <div>
                        <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                            {category_form_labels.composer_label.clone()}
                        </p>
                        <h2 class="mt-2 text-xl font-semibold text-card-foreground">
                            {move || forum_admin_title_envelope_view_model(editing_id.get().is_some(), &category_heading_labels).title}
                        </h2>
                    </div>
                    {move || forum_admin_title_envelope_view_model(editing_id.get().is_some(), &category_badge_labels)
                        .active_badge
                        .map(|label| view! {
                            <span class="rounded-full bg-amber-500/15 px-3 py-1 text-xs font-medium text-amber-700 dark:text-amber-300">
                                {label}
                            </span>
                        })}
                </div>
                <form class="mt-6 space-y-4" lang=move || locale.get() on:submit=on_submit>
                    <fieldset class="space-y-4" disabled=move || busy_key.get().is_some()>
                    <FieldShell label=category_form_labels.locale_label.clone() hint=category_form_labels.locale_hint.clone()>
                        <div class="flex gap-2">
                            <input
                                class="min-w-0 flex-1 rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                                dir="ltr"
                                spellcheck="false"
                                prop:value=move || locale_input.get()
                                on:input=move |ev| set_locale_input.set(event_target_value(&ev))
                                placeholder=placeholders.locale.clone()
                                disabled=move || busy_key.get().is_some()
                            />
                            <button
                                type="button"
                                class="rounded-2xl border border-border px-4 py-3 text-sm font-medium transition hover:bg-muted"
                                on:click=move |_| on_locale_switch.run(locale_input.get_untracked())
                                disabled=move || busy_key.get().is_some()
                            >
                                {switch_locale_label.clone()}
                            </button>
                        </div>
                    </FieldShell>
                    <FieldShell label=category_form_labels.name_label.clone() hint=category_form_labels.name_hint.clone()>
                        <input
                            data-forum-target-localized=""
                            class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                            dir="auto"
                            prop:value=move || name.get()
                            on:input=move |ev| set_name.set(event_target_value(&ev))
                            placeholder=placeholders.category_name.clone()
                        />
                    </FieldShell>
                    <FieldShell label=category_form_labels.slug_label.clone() hint=category_form_labels.slug_hint.clone()>
                        <input
                            data-forum-route-identifier=""
                            class="w-full rounded-2xl border border-border bg-background px-4 py-3 font-mono text-sm outline-none transition focus:border-primary"
                            dir="ltr"
                            spellcheck="false"
                            prop:value=move || slug.get()
                            on:input=move |ev| set_slug.set(event_target_value(&ev))
                            placeholder=placeholders.category_slug.clone()
                        />
                    </FieldShell>
                    <FieldShell label=category_form_labels.description_label.clone() hint=category_form_labels.description_hint.clone()>
                        <textarea
                            data-forum-target-localized=""
                            class="min-h-24 w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                            dir="auto"
                            prop:value=move || description.get()
                            on:input=move |ev| set_description.set(event_target_value(&ev))
                            placeholder=placeholders.category_description.clone()
                        ></textarea>
                    </FieldShell>
                    <div class="grid gap-4 sm:grid-cols-2">
                        <FieldShell label=category_form_labels.icon_label.clone() hint=category_form_labels.icon_hint.clone()>
                            <input
                                class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                                prop:value=move || icon.get()
                                on:input=move |ev| set_icon.set(event_target_value(&ev))
                                placeholder=placeholders.category_icon.clone()
                            />
                        </FieldShell>
                        <FieldShell label=category_form_labels.color_label.clone() hint=category_form_labels.color_hint.clone()>
                            <input
                                class="w-full rounded-2xl border border-border bg-background px-4 py-3 font-mono text-sm outline-none transition focus:border-primary"
                                prop:value=move || color.get()
                                on:input=move |ev| set_color.set(event_target_value(&ev))
                                placeholder=placeholders.category_color.clone()
                            />
                        </FieldShell>
                    </div>
                    <FieldShell label=category_form_labels.position_label.clone() hint=category_form_labels.position_hint.clone()>
                        <input
                            type="number"
                            min="0"
                            step="1"
                            required
                            class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                            prop:value=move || position.get().to_string()
                            prop:disabled=move || editing_id.get().is_some() || busy_key.get().is_some()
                            on:input=move |ev| {
                                if let Some(value) = forum_admin_position_value(event_target_value(&ev).as_str()) {
                                    set_position.set(value);
                                }
                            }
                            placeholder=placeholders.category_position.clone()
                        />
                    </FieldShell>
                    <label class="flex items-start gap-3 rounded-2xl border border-border bg-background px-4 py-4 text-sm">
                        <input
                            type="checkbox"
                            class="mt-0.5"
                            prop:checked=move || moderated.get()
                            on:change=move |ev| set_moderated.set(event_target_checked(&ev))
                        />
                        <span class="space-y-1">
                            <span class="block font-medium text-foreground">{category_form_labels.moderated_title.clone()}</span>
                            <span class="block text-muted-foreground">
                                {category_form_labels.moderated_hint.clone()}
                            </span>
                        </span>
                    </label>
                    <div class="flex flex-wrap gap-3 pt-2">
                        <button
                            type="submit"
                            class="rounded-full bg-primary px-5 py-2.5 text-sm font-medium text-primary-foreground transition hover:opacity-95"
                            disabled=move || busy_key.get().is_some()
                        >
                            {move || if editing_id.get().is_some() { category_form_labels.save_category_label.clone() } else { category_form_labels.create_category_label.clone() }}
                        </button>
                        <button
                            type="button"
                            class="rounded-full border border-border px-5 py-2.5 text-sm font-medium transition hover:bg-muted"
                            disabled=move || busy_key.get().is_some()
                            on:click=move |_| on_reset.run(())
                        >
                            {category_form_labels.reset_label.clone()}
                        </button>
                    </div>

                    </fieldset>
                </form>

                {move || editing_id.get().map(|id| view! {
                    <CategoryVisualEditor category_id=id category_busy=busy_key />
                })}
                <div class="mt-6">
                    <SeoEntityPanel
                        // INVARIANT: builtin SEO target slug constant.
                        target_kind=SeoTargetSlug::new(seo_builtin_slug::FORUM_CATEGORY).expect("builtin SEO target slug")
                        target_id=Signal::derive(move || editing_id.get())
                        locale=Signal::derive(move || locale.get())
                        show_control_plane_widgets=true
                        panel_title={
                            let category_seo_copy = category_seo_copy.clone();
                            move || category_seo_copy.title.clone()
                        }
                        panel_subtitle={
                            let category_seo_copy = category_seo_copy.clone();
                            move || category_seo_copy.subtitle.clone()
                        }
                        empty_message=move || category_seo_copy.empty_message.clone()
                    />
                </div>
            </section>
        </section>
    }
}

#[component]
fn TopicsPage(
    categories: Resource<Result<Vec<CategoryListItem>, String>>,
    topics: Resource<Result<Vec<TopicListItem>, String>>,
    replies: Resource<Result<Vec<ReplyListItem>, String>>,
    reply_body: ReadSignal<RichTextDocument>,
    set_reply_body: WriteSignal<RichTextDocument>,
    topic_editor_epoch: ReadSignal<u64>,
    reply_editor_epoch: ReadSignal<u64>,
    busy_key: ReadSignal<Option<String>>,
    editing_id: ReadSignal<Option<String>>,
    locale: ReadSignal<String>,
    locale_input: ReadSignal<String>,
    set_locale_input: WriteSignal<String>,
    category_id: ReadSignal<String>,
    set_category_id: WriteSignal<String>,
    title: ReadSignal<String>,
    set_title: WriteSignal<String>,
    slug: ReadSignal<String>,
    set_slug: WriteSignal<String>,
    body: ReadSignal<RichTextDocument>,
    set_body: WriteSignal<RichTextDocument>,
    tags: ReadSignal<String>,
    set_tags: WriteSignal<String>,
    quote_source_revision: ReadSignal<Option<String>>,
    saved_quotes: ReadSignal<Vec<SavedQuoteReference>>,
    removed_quote_ids: ReadSignal<Vec<String>>,
    set_removed_quote_ids: WriteSignal<Vec<String>>,
    filter_category_id: ReadSignal<String>,
    set_filter_category_id: WriteSignal<String>,
    on_locale_switch: Callback<String>,
    on_edit: Callback<String>,
    on_delete: Callback<String>,
    on_restore: Callback<String>,
    on_pin: Callback<(String, bool)>,
    on_lock: Callback<(String, bool)>,
    on_close_reopen: Callback<(String, bool)>,
    on_delete_reply: Callback<String>,
    on_restore_reply: Callback<String>,
    on_approve_reply: Callback<(String, String)>,
    on_reject_reply: Callback<(String, String)>,
    on_submit: impl Fn(SubmitEvent) + 'static,
    on_submit_reply: Callback<SubmitEvent>,
    on_reset: Callback<()>,
) -> impl IntoView {
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let placeholders = forum_admin_placeholder_policy(locale.get_untracked().as_str());
    let switch_locale_label = t(
        ui_locale.as_deref(),
        "forum.form.switchLocale",
        "Load locale",
    );
    let saved_quotes_label = t(ui_locale.as_deref(), "forum.quotes.saved", "Saved quotes");
    let remove_quotes_hint = t(
        ui_locale.as_deref(),
        "forum.quotes.removeHint",
        "Select references to remove when you save. Historical revisions are not deleted.",
    );
    let all_categories_label = t(
        ui_locale.as_deref(),
        "forum.topics.allCategories",
        "All categories",
    );
    let filtered_category_label = t(
        ui_locale.as_deref(),
        "forum.topics.filteredCategory",
        "Filtered category",
    );
    // The tag counter is reactive, so the label resolves inside its closure with the locale cloned
    // in; a pre-resolved template could never bind `$count`.
    let ready_locale = ui_locale.clone();
    let sidebar_copy = forum_admin_sidebar_copy_labels(
        t(
            ui_locale.as_deref(),
            "forum.topics.navigationLabel",
            "Navigation",
        ),
        t(
            ui_locale.as_deref(),
            "forum.topics.navigationTitle",
            "Forum feed",
        ),
        t(
            ui_locale.as_deref(),
            "forum.topics.navigationBody",
            "A left rail similar to NodeBB: jump between categories, keep counts visible, and open a thread into the editor on the right.",
        ),
        t(
            ui_locale.as_deref(),
            "forum.topics.filterTitle",
            "Filter topics",
        ),
        t(ui_locale.as_deref(), "forum.topics.clear", "Clear"),
        t(
            ui_locale.as_deref(),
            "forum.topics.activeFilter",
            "Active filter",
        ),
        t(ui_locale.as_deref(), "forum.topics.draftTags", "Draft tags"),
        t(
            ui_locale.as_deref(),
            "forum.topics.editingThread",
            "Editing thread",
        ),
    );
    let open_inspector_label = t(
        ui_locale.as_deref(),
        "forum.topics.openInspector",
        "Open in inspector",
    );
    let nothing_selected_label = t(
        ui_locale.as_deref(),
        "forum.topics.nothingSelected",
        "Nothing selected",
    );
    let topic_stream_labels = forum_admin_topic_stream_labels(
        t(
            ui_locale.as_deref(),
            "forum.topics.streamLabel",
            "Topic stream",
        ),
        t(
            ui_locale.as_deref(),
            "forum.topics.streamBody",
            "Open a topic card to inspect replies and edit the thread without leaving the feed.",
        ),
        t(ui_locale.as_deref(), "forum.topics.new", "New topic"),
    );
    let topic_form_labels = forum_admin_topic_form_labels(
        t(
            ui_locale.as_deref(),
            "forum.topics.inspectorLabel",
            "Inspector",
        ),
        t(ui_locale.as_deref(), "forum.form.locale", "Locale"),
        t(
            ui_locale.as_deref(),
            "forum.form.localeHintTopic",
            "Thread locale for publishing and reads. Load another locale explicitly before editing its translation.",
        ),
        t(ui_locale.as_deref(), "forum.form.category", "Category"),
        t(
            ui_locale.as_deref(),
            "forum.form.categoryHint",
            "Choose where the topic should live.",
        ),
        t(
            ui_locale.as_deref(),
            "forum.form.chooseCategory",
            "Choose category",
        ),
        t(ui_locale.as_deref(), "forum.form.title", "Title"),
        t(
            ui_locale.as_deref(),
            "forum.form.titleHint",
            "Headline shown in the feed.",
        ),
        t(ui_locale.as_deref(), "forum.form.slug", "Slug"),
        t(
            ui_locale.as_deref(),
            "forum.form.slugHintTopic",
            "Stable thread identifier.",
        ),
        t(ui_locale.as_deref(), "forum.form.tags", "Tags"),
        t(
            ui_locale.as_deref(),
            "forum.form.tagsHint",
            "Comma-separated labels for discovery.",
        ),
        t(ui_locale.as_deref(), "forum.form.body", "Body"),
        t(
            ui_locale.as_deref(),
            "forum.form.bodyHint",
            "Main message shown in the topic detail.",
        ),
        t(ui_locale.as_deref(), "forum.form.saveTopic", "Save topic"),
        t(
            ui_locale.as_deref(),
            "forum.form.publishTopic",
            "Publish topic",
        ),
        t(ui_locale.as_deref(), "forum.form.reset", "Reset"),
    );
    let reply_preview_labels = forum_admin_reply_preview_labels(
        t(
            ui_locale.as_deref(),
            "forum.topics.previewLabel",
            "Thread preview",
        ),
        t(ui_locale.as_deref(), "forum.topics.previewTitle", "Replies"),
    );
    let reply_preview_locale = ui_locale.clone();
    let reply_body_label = t(ui_locale.as_deref(), "forum.replies.body", "Reply content");
    let reply_body_hint = t(
        ui_locale.as_deref(),
        "forum.replies.bodyHint",
        "Write a focused response using the shared discussion editor.",
    );
    let post_reply_label = t(ui_locale.as_deref(), "forum.replies.submit", "Post reply");
    let edit_topic_title = t(ui_locale.as_deref(), "forum.topics.editTitle", "Edit topic");
    let compose_topic_title = t(
        ui_locale.as_deref(),
        "forum.topics.composeTitle",
        "Compose topic",
    );
    let thread_open_label = t(
        ui_locale.as_deref(),
        "forum.topics.threadOpen",
        "Thread open",
    );
    let topic_title_labels = ForumAdminTitleEnvelopeLabels {
        edit_title: edit_topic_title.clone(),
        create_title: compose_topic_title.clone(),
        active_badge: thread_open_label.clone(),
    };
    let topic_heading_labels = topic_title_labels.clone();
    let topic_badge_labels = topic_title_labels.clone();
    let topic_seo_copy = forum_admin_seo_copy_labels(
        ForumAdminSeoSurface::Topic,
        t(
            locale.get_untracked().as_str().into(),
            "forum.topics.seo.title",
            "Topic SEO",
        ),
        t(
            locale.get_untracked().as_str().into(),
            "forum.topics.seo.subtitle",
            "Explicit metadata, social tags and diagnostics for the selected forum topic.",
        ),
        t(
            locale.get_untracked().as_str().into(),
            "forum.topics.seo.empty",
            "Create or open a topic first. SEO stays attached to the forum thread editor.",
        ),
    );
    let selected_category_display = Memo::new(move |_| {
        forum_admin_selected_category_display(
            categories.get(),
            filter_category_id.get().as_str(),
            all_categories_label.as_str(),
            filtered_category_label.as_str(),
        )
    });
    let sidebar_selected_category = selected_category_display;
    let heading_selected_category = selected_category_display;
    let topic_form_tag_count =
        move || forum_admin_topic_tag_count_label(tags.get().as_str(), ready_locale.as_deref());
    let sidebar_locale = ui_locale.clone();
    let topic_feed_locale = ui_locale.clone();
    let replies_locale = ui_locale.clone();

    view! {
        <section class="grid gap-6 xl:grid-cols-[17rem_minmax(0,1fr)_24rem]">
            <aside class="space-y-6 rounded-[1.75rem] border border-border bg-card p-5 shadow-sm xl:sticky xl:top-6 xl:self-start">
                <div>
                    <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                        {sidebar_copy.navigation_label.clone()}
                    </p>
                    <h2 class="mt-2 text-xl font-semibold text-card-foreground">{sidebar_copy.navigation_title.clone()}</h2>
                    <p class="mt-2 text-sm leading-6 text-muted-foreground">
                        {sidebar_copy.navigation_body.clone()}
                    </p>
                </div>

                <div class="rounded-[1.5rem] border border-border bg-background/80 p-4">
                    <div class="flex items-center justify-between gap-3">
                        <p class="text-sm font-medium text-foreground">{sidebar_copy.filter_title.clone()}</p>
                        <button
                            type="button"
                            class="text-xs font-medium text-muted-foreground transition hover:text-foreground"
                            on:click=move |_| set_filter_category_id.set(String::new())
                        >
                            {sidebar_copy.clear_label.clone()}
                        </button>
                    </div>
                    <Suspense fallback=move || view! { <div class="mt-4 h-24 animate-pulse rounded-2xl bg-muted"></div> }>
                        {move || categories.get().map(|result| render_category_sidebar(result, filter_category_id.get(), set_filter_category_id, sidebar_locale.clone()))}
                    </Suspense>
                </div>

                <div class="space-y-3 rounded-[1.5rem] border border-border bg-gradient-to-br from-background to-muted/40 p-4">
                    <div class="rounded-2xl border border-border bg-card px-4 py-3">
                        <p class="text-[11px] font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                            {sidebar_copy.active_filter_label.clone()}
                        </p>
                        <p class="mt-2 text-sm font-medium text-foreground">
                            {move || render_selected_category_label(sidebar_selected_category.get())}
                        </p>
                    </div>
                    <SidebarStat
                        label=sidebar_copy.draft_tags_label.clone()
                        value=Signal::derive(topic_form_tag_count)
                    />
                    <SidebarStat
                        label=sidebar_copy.editing_thread_label.clone()
                        value=Signal::derive(move || {
                            forum_admin_editing_thread_label(
                                editing_id.get().as_deref(),
                                open_inspector_label.as_str(),
                                nothing_selected_label.as_str(),
                            )
                        })
                    />
                </div>
            </aside>

            <div class="space-y-6">
                <section class="rounded-[1.75rem] border border-border bg-card p-6 shadow-sm">
                    <div class="flex flex-wrap items-start justify-between gap-4">
                        <div>
                            <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                                {topic_stream_labels.stream_label.clone()}
                            </p>
                            <h2 class="mt-2 text-2xl font-semibold text-card-foreground">
                                {move || render_selected_category_label(heading_selected_category.get())}
                            </h2>
                            <p class="mt-2 max-w-2xl text-sm leading-6 text-muted-foreground">
                                {topic_stream_labels.stream_body.clone()}
                            </p>
                        </div>
                        <button
                            type="button"
                            class="rounded-full border border-border bg-background px-4 py-2 text-sm font-medium transition hover:bg-muted"
                            disabled=move || busy_key.get().is_some()
                            on:click=move |_| on_reset.run(())
                        >
                            {topic_stream_labels.new_topic_label.clone()}
                        </button>
                    </div>
                    <Suspense fallback=move || view! { <div class="mt-6 h-72 animate-pulse rounded-[1.5rem] bg-muted"></div> }>
                        {move || topics.get().map(|result| render_topic_feed(
                            result,
                            editing_id.get(),
                            busy_key.get(),
                            on_edit,
                            on_delete,
                            on_restore,
                            on_pin,
                            on_lock,
                            on_close_reopen,
                            topic_feed_locale.clone(),
                        ))}
                    </Suspense>
                </section>
            </div>

            <div class="space-y-6 xl:sticky xl:top-6 xl:self-start">
                <section class="rounded-[1.75rem] border border-border bg-card p-6 shadow-sm">
                    <div class="flex items-center justify-between gap-3">
                        <div>
                            <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                                {topic_form_labels.inspector_label.clone()}
                            </p>
                            <h2 class="mt-2 text-xl font-semibold text-card-foreground">
                                {move || forum_admin_title_envelope_view_model(editing_id.get().is_some(), &topic_heading_labels).title}
                            </h2>
                        </div>
                        <div class="flex flex-wrap items-center gap-2">
                            {move || forum_admin_title_envelope_view_model(editing_id.get().is_some(), &topic_badge_labels)
                                .active_badge
                                .map(|label| view! {
                                    <span class="rounded-full bg-sky-500/15 px-3 py-1 text-xs font-medium text-sky-700 dark:text-sky-300">
                                        {label}
                                    </span>
                                })}
                            {move || {
                                let active_id = editing_id.get()?;
                                let topics_result = topics.get()?;
                                let list = topics_result.ok()?;
                                let topic = list.into_iter().find(|t| t.id == active_id)?;
                                let is_pinned = topic.is_pinned;
                                let is_locked = topic.is_locked;
                                let is_deleted = topic.is_deleted;
                                let status = topic.status.clone();
                                Some(view! {
                                    <span class=if is_pinned { "rounded-full bg-amber-500/15 px-2.5 py-0.5 text-xs font-medium text-amber-700 dark:text-amber-300" } else { "rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground" }>
                                        {if is_pinned { "Pinned" } else { "Normal" }}
                                    </span>
                                    <span class=if is_locked { "rounded-full bg-destructive/15 px-2.5 py-0.5 text-xs font-medium text-destructive" } else { "rounded-full border border-border px-2.5 py-0.5 text-xs font-medium text-muted-foreground" }>
                                        {if is_locked { "Locked" } else { "Unlocked" }}
                                    </span>
                                    <span class=if is_deleted {
                                        "rounded-full bg-destructive/15 px-2.5 py-0.5 text-xs font-medium text-destructive"
                                    } else if status == "open" {
                                        "rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-xs font-medium text-emerald-700 dark:text-emerald-300"
                                    } else if status == "closed" {
                                        "rounded-full bg-muted px-2.5 py-0.5 text-xs font-medium text-muted-foreground"
                                    } else {
                                        "rounded-full bg-destructive/15 px-2.5 py-0.5 text-xs font-medium text-destructive"
                                    }>
                                        {if is_deleted { "DELETED".to_string() } else { status.to_uppercase() }}
                                    </span>
                                })
                            }}
                        </div>
                    </div>

                    {move || {
                        let active_id = editing_id.get()?;
                        let topics_result = topics.get()?;
                        let list = topics_result.ok()?;
                        let topic = list.into_iter().find(|t| t.id == active_id)?;
                        let is_busy = busy_key.get().is_some();
                        let item_id = topic.id.clone();
                        let is_pinned = topic.is_pinned;
                        let is_locked = topic.is_locked;
                        let is_closed = topic.status == "closed";
                        let is_deleted = topic.is_deleted;
                        Some(view! {
                            <div class="mt-4 flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-border bg-muted/40 p-3">
                                <span class="text-xs font-semibold uppercase tracking-wider text-muted-foreground">
                                    "Moderator Actions"
                                </span>
                                <div class="flex flex-wrap items-center gap-2">
                                    <button
                                        type="button"
                                        class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                        disabled=is_busy
                                        on:click={
                                            let id = item_id.clone();
                                            move |_| on_pin.run((id.clone(), !is_pinned))
                                        }
                                    >
                                        {if is_pinned { "Unpin topic" } else { "Pin topic" }}
                                    </button>
                                    <button
                                        type="button"
                                        class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                        disabled=is_busy
                                        on:click={
                                            let id = item_id.clone();
                                            move |_| on_lock.run((id.clone(), !is_locked))
                                        }
                                    >
                                        {if is_locked { "Unlock topic" } else { "Lock topic" }}
                                    </button>
                                    <button
                                        type="button"
                                        class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                        disabled=is_busy
                                        on:click={
                                            let id = item_id.clone();
                                            let is_pending = topic.status == "pending";
                                            move |_| {
                                                if is_pending {
                                                    on_close_reopen.run((id.clone(), false))
                                                } else {
                                                    on_close_reopen.run((id.clone(), !is_closed))
                                                }
                                            }
                                        }
                                    >
                                        {if topic.status == "pending" { "Approve topic" } else if is_closed { "Reopen topic" } else { "Close topic" }}
                                    </button>
                                    <button
                                        type="button"
                                        class=forum_admin_action_button_class(if is_deleted { ForumAdminActionButtonKind::Action } else { ForumAdminActionButtonKind::Delete })
                                        disabled=is_busy
                                        on:click={
                                            let id = item_id.clone();
                                            move |_| {
                                                if is_deleted {
                                                    on_restore.run(id.clone());
                                                } else {
                                                    on_delete.run(id.clone());
                                                }
                                            }
                                        }
                                    >
                                        {if is_deleted { "Restore topic" } else { "Delete topic" }}
                                    </button>
                                </div>
                            </div>
                        })
                    }}

                    <form class="mt-6 space-y-4" lang=move || locale.get() on:submit=on_submit>
                    <fieldset class="space-y-4" disabled=move || busy_key.get().is_some()>
                        <FieldShell label=topic_form_labels.locale_label.clone() hint=topic_form_labels.locale_hint.clone()>
                            <div class="flex gap-2">
                                <input
                                    class="min-w-0 flex-1 rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                                    dir="ltr"
                                    spellcheck="false"
                                    prop:value=move || locale_input.get()
                                    on:input=move |ev| set_locale_input.set(event_target_value(&ev))
                                    placeholder=placeholders.locale.clone()
                                    disabled=move || busy_key.get().is_some()
                                />
                                <button
                                    type="button"
                                    class="rounded-2xl border border-border px-4 py-3 text-sm font-medium transition hover:bg-muted"
                                    on:click=move |_| on_locale_switch.run(locale_input.get_untracked())
                                    disabled=move || busy_key.get().is_some()
                                >
                                    {switch_locale_label.clone()}
                                </button>
                            </div>
                        </FieldShell>
                        <FieldShell label=topic_form_labels.category_label.clone() hint=topic_form_labels.category_hint.clone()>
                            <Suspense fallback=move || view! { <div class="h-14 animate-pulse rounded-2xl bg-muted"></div> }>
                                {move || categories.get().map(|result| match result {
                                    Ok(items) => view! {
                                        <select
                                            class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                                            disabled=move || editing_id.get().is_some() || busy_key.get().is_some()
                                            prop:value=move || category_id.get()
                                            on:change=move |ev| set_category_id.set(event_target_value(&ev))
                                        >
                                            <option value="">{topic_form_labels.choose_category_label.clone()}</option>
                                            {category_select_options(&items, category_id.get().as_str())
                                                .into_iter()
                                                .zip(items.iter())
                                                .map(|(option, item)| {
                                                    let content_lang = forum_admin_content_lang(item.effective_locale.as_str());
                                                    view! {
                                                        <option
                                                            data-forum-target-localized=""
                                                            lang=content_lang
                                                            dir="auto"
                                                            value=option.value
                                                            selected=option.is_selected
                                                        >
                                                            {option.label}
                                                        </option>
                                                    }
                                                })
                                                .collect_view()}
                                        </select>
                                    }.into_any(),
                                    Err(err) => view! {
                                        <div class="rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                                            {err}
                                        </div>
                                    }.into_any(),
                                })}
                            </Suspense>
                        </FieldShell>
                        <FieldShell label=topic_form_labels.title_label.clone() hint=topic_form_labels.title_hint.clone()>
                            <input
                                data-forum-target-localized=""
                                class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                                dir="auto"
                                prop:value=move || title.get()
                                on:input=move |ev| set_title.set(event_target_value(&ev))
                                placeholder=placeholders.topic_title.clone()
                            />
                        </FieldShell>
                        <FieldShell label=topic_form_labels.slug_label.clone() hint=topic_form_labels.slug_hint.clone()>
                            <input
                                data-forum-route-identifier=""
                                class="w-full rounded-2xl border border-border bg-background px-4 py-3 font-mono text-sm outline-none transition focus:border-primary"
                                dir="ltr"
                                spellcheck="false"
                                disabled=move || editing_id.get().is_some() || busy_key.get().is_some()
                                prop:value=move || slug.get()
                                on:input=move |ev| set_slug.set(event_target_value(&ev))
                                placeholder=placeholders.topic_slug.clone()
                            />
                        </FieldShell>
                        <div>
                            <FieldShell label=topic_form_labels.tags_label.clone() hint=topic_form_labels.tags_hint.clone()>
                                <input
                                    data-forum-target-localized=""
                                    class="w-full rounded-2xl border border-border bg-background px-4 py-3 text-sm outline-none transition focus:border-primary"
                                    dir="auto"
                                    prop:value=move || tags.get()
                                    on:input=move |ev| set_tags.set(event_target_value(&ev))
                                    placeholder=placeholders.topic_tags.clone()
                                />
                            </FieldShell>
                        </div>

                        {move || {
                            let parsed_tags = forum_admin_tag_chips(tags.get().as_str());
                            (!parsed_tags.is_empty()).then(|| {
                                view! {
                                    <div class="flex flex-wrap gap-2 rounded-2xl border border-border bg-background px-4 py-3">
                                        {parsed_tags.into_iter().map(|tag| view! {
                                            <span
                                                data-forum-target-localized=""
                                                lang=move || locale.get()
                                                dir="auto"
                                                class="rounded-full bg-amber-500/15 px-2.5 py-1 text-xs font-medium text-amber-700 dark:text-amber-300"
                                            >
                                                {tag}
                                            </span>
                                        }).collect_view()}
                                    </div>
                                }
                            })
                        }}

                        <ForumRichTextEditor
                            document=body
                            set_document=set_body
                            epoch=topic_editor_epoch
                            content_locale=locale
                            label=topic_form_labels.body_label.clone()
                            disabled=Signal::derive(move || busy_key.get().is_some())
                        />
                        <p class="text-xs text-muted-foreground">{topic_form_labels.body_hint.clone()}</p>
                        {move || {
                            let quotes = saved_quotes.get();
                            if quotes.is_empty() { return None; }
                            Some(view! {
                                <fieldset class="space-y-2 rounded-lg border border-border p-3" disabled=move || busy_key.get().is_some() || !quote_source_revision.with(|revision| revision.as_deref().is_some_and(|id| id != "0"))>
                                    <legend class="px-1 text-sm font-medium">{saved_quotes_label.clone()}</legend>
                                    <p class="text-xs text-muted-foreground">{remove_quotes_hint.clone()}</p>
                                    {quotes.into_iter().map(|quote| {
                                        let revision = quote.revision_id.clone();
                                        let selected_revision = revision.clone();
                                        let label = format!("{} · {} · #{}", quote.target_kind, quote.locale, revision);
                                        view! {
                                            <div class="space-y-2">
                                            <label class="flex items-start gap-2 text-sm">
                                                <input type="checkbox"
                                                    prop:checked=move || removed_quote_ids.with(|ids| ids.contains(&selected_revision))
                                                    on:change=move |_| {
                                                        if busy_key.get_untracked().is_none() && quote_source_revision.with_untracked(|revision| revision.as_deref().is_some_and(|id| id != "0")) {
                                                            saved_quotes.with_untracked(|saved| set_removed_quote_ids.update(|ids| toggle_topic_quote_removal(saved, ids, &revision)));
                                                        }
                                                    }
                                                />
                                                <span class="break-all" dir="auto">{label}</span>
                                            </label>
                                            <HistoricalQuotePreview
                                                reference=quote
                                                editing_id=editing_id
                                                source_revision=quote_source_revision
                                                source_locale=locale
                                                busy_key=busy_key
                                                removed_ids=removed_quote_ids
                                            />
                                            </div>
                                        }
                                    }).collect_view()}
                                </fieldset>
                            })
                        }}

                        <div class="flex flex-wrap gap-3 pt-2">
                            <button
                                type="submit"
                                class="rounded-full bg-primary px-5 py-2.5 text-sm font-medium text-primary-foreground transition hover:opacity-95"
                                disabled=move || busy_key.get().is_some()
                            >
                                {move || if editing_id.get().is_some() { topic_form_labels.save_topic_label.clone() } else { topic_form_labels.publish_topic_label.clone() }}
                            </button>
                            <button
                                type="button"
                                class="rounded-full border border-border px-5 py-2.5 text-sm font-medium transition hover:bg-muted"
                                disabled=move || busy_key.get().is_some()
                            on:click=move |_| on_reset.run(())
                            >
                                {topic_form_labels.reset_label.clone()}
                            </button>
                        </div>

                    </fieldset>
                </form>
                </section>

                <section class="rounded-[1.75rem] border border-border bg-card p-6 shadow-sm">
                    <div class="flex items-center justify-between gap-3">
                        <div>
                            <p class="text-xs font-semibold uppercase tracking-[0.24em] text-muted-foreground">
                                {reply_preview_labels.preview_label.clone()}
                            </p>
                            <h2 class="mt-2 text-xl font-semibold text-card-foreground">{reply_preview_labels.preview_title.clone()}</h2>
                        </div>
                        <span class="rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">
                            {move || forum_admin_reply_preview_shown_label(
                                reply_preview_locale.as_deref(),
                                replies.get(),
                            )}
                        </span>
                    </div>
                    {move || editing_id.get().is_some().then(|| view! {
                        <form class="mt-6 space-y-3" on:submit=move |ev| on_submit_reply.run(ev)>
                            <ForumRichTextEditor
                                document=reply_body
                                set_document=set_reply_body
                                epoch=reply_editor_epoch
                                content_locale=locale
                                label=reply_body_label.clone()
                                disabled=Signal::derive(move || busy_key.get().is_some())
                            />
                            <p class="text-xs text-muted-foreground">{reply_body_hint.clone()}</p>
                            <button
                                type="submit"
                                class="rounded-full bg-primary px-5 py-2.5 text-sm font-medium text-primary-foreground transition hover:opacity-95"
                                disabled=move || busy_key.get().is_some()
                            >
                                {post_reply_label.clone()}
                            </button>
                        </form>
                    })}
                    <Suspense fallback=move || view! { <div class="mt-6 h-40 animate-pulse rounded-[1.5rem] bg-muted"></div> }>
                        {move || replies.get().map(|result| render_reply_stack(
                            result.map(|items| {
                                let active = editing_id.get();
                                items.into_iter().filter(|item| active.as_deref() == Some(item.topic_id.as_str())).collect()
                            }),
                            busy_key.get(),
                            on_delete_reply,
                            on_restore_reply,
                            on_approve_reply,
                            on_reject_reply,
                            replies_locale.clone(),
                        ))}
                    </Suspense>
                </section>

                <SeoEntityPanel
                    // INVARIANT: builtin SEO target slug constant.
                    target_kind=SeoTargetSlug::new(seo_builtin_slug::FORUM_TOPIC).expect("builtin SEO target slug")
                    target_id=Signal::derive(move || editing_id.get())
                    locale=Signal::derive(move || locale.get())
                    show_control_plane_widgets=true
                    panel_title={
                        let topic_seo_copy = topic_seo_copy.clone();
                        move || topic_seo_copy.title.clone()
                    }
                    panel_subtitle={
                        let topic_seo_copy = topic_seo_copy.clone();
                        move || topic_seo_copy.subtitle.clone()
                    }
                    empty_message=move || topic_seo_copy.empty_message.clone()
                />
            </div>
        </section>
    }
}

fn render_category_grid(
    result: Result<Vec<CategoryListItem>, String>,
    editing_id: Option<String>,
    busy_key: Option<String>,
    on_edit: Callback<String>,
    on_delete: Callback<String>,
    locale: Option<String>,
) -> AnyView {
    let no_categories_label = t(
        locale.as_deref(),
        "forum.render.noCategories",
        "No categories yet.",
    );
    let category_labels = ForumAdminCategoryRenderLabels {
        no_description: t(
            locale.as_deref(),
            "forum.render.noDescription",
            "No description yet.",
        ),
        editing: t(locale.as_deref(), "forum.render.editing", "Editing"),
        edit: t(locale.as_deref(), "forum.render.edit", "Edit"),
    };
    let delete_label = t(locale.as_deref(), "forum.render.delete", "Delete");
    match forum_admin_collection_state(result) {
        ForumAdminCollectionState::Empty => view! { <div class="mt-6 rounded-[1.5rem] border border-dashed border-border p-8 text-sm text-muted-foreground">{no_categories_label}</div> }.into_any(),
        ForumAdminCollectionState::Ready(items) => view! {
            <div class="mt-6 grid gap-4 md:grid-cols-2">
                {items.into_iter().map(|item| {
                    let vm = category_card_view_model(
                        &item,
                        editing_id.as_deref(),
                        busy_key.as_deref(),
                        locale.as_deref(),
                        &category_labels,
                    );
                    let content_lang = forum_admin_content_lang(vm.effective_locale.as_str());
                    let description_lang = if item
                        .description
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|value| !value.is_empty())
                    {
                        content_lang.clone()
                    } else {
                        forum_admin_content_lang(locale.as_deref().unwrap_or_default())
                    };
                    let item_id = vm.id.clone();
                    view! {
                        <article class="relative overflow-hidden rounded-[1.5rem] border border-border bg-background p-5 shadow-sm">
                            <span class=format!("absolute inset-y-0 left-0 w-1.5 {}", rustok_ui_core::css_background_accent_class(vm.accent_style.as_str()))></span>
                            <div class="pl-3">
                                <div class="flex items-start justify-between gap-4">
                                    <div>
                                        <div dir="ltr" class="text-[11px] font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                                            {vm.effective_locale.clone()}
                                        </div>
                                        <h3
                                            data-forum-target-localized=""
                                            lang=content_lang
                                            dir="auto"
                                            class="mt-2 text-lg font-semibold text-foreground"
                                        >{vm.name.clone()}</h3>
                                    </div>
                                    <span
                                        data-forum-route-identifier=""
                                        dir="ltr"
                                        class="rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground"
                                    >{vm.slug_badge.clone()}</span>
                                </div>
                                <p
                                    data-forum-target-localized=""
                                    lang=description_lang
                                    dir="auto"
                                    class="mt-3 text-sm leading-6 text-muted-foreground"
                                >{vm.description.clone()}</p>
                                <div class="mt-4 flex flex-wrap gap-2">
                                    <StaticChip label=vm.topics_count_label.clone() />
                                    <StaticChip label=vm.replies_count_label.clone() />
                                    {vm.icon_label.clone().map(|label| view! {
                                        <StaticChip label=label />
                                    })}
                                </div>
                                <div class="mt-5 flex flex-wrap gap-2">
                                    <button type="button" class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action) on:click={ let item_id = item_id.clone(); move |_| on_edit.run(item_id.clone()) } disabled=busy_key.is_some()>{vm.action_label.clone()}</button>
                                    <button type="button" class=forum_admin_action_button_class(ForumAdminActionButtonKind::Delete) on:click={ let item_id = item_id.clone(); move |_| on_delete.run(item_id.clone()) } disabled=busy_key.is_some()>{delete_label.clone()}</button>
                                </div>
                            </div>
                        </article>
                    }
                }).collect_view()}
            </div>
        }.into_any(),
        ForumAdminCollectionState::Error(err) => view! { <div class="mt-6 rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{err}</div> }.into_any(),
    }
}

fn render_category_sidebar(
    result: Result<Vec<CategoryListItem>, String>,
    active_category_id: String,
    set_filter_category_id: WriteSignal<String>,
    locale: Option<String>,
) -> AnyView {
    let no_categories_label = t(
        locale.as_deref(),
        "forum.render.noCategories",
        "No categories yet.",
    );
    let all_categories_label = t(
        locale.as_deref(),
        "forum.topics.allCategories",
        "All categories",
    );
    match forum_admin_collection_state(result) {
        ForumAdminCollectionState::Empty => view! { <div class="mt-4 rounded-2xl border border-dashed border-border p-4 text-sm text-muted-foreground">{no_categories_label}</div> }.into_any(),
        ForumAdminCollectionState::Ready(items) => {
            let total_count = category_sidebar_total_count(&items);
            view! {
            <div class="mt-4 space-y-2">
                <button type="button" class=forum_admin_sidebar_category_class(active_category_id.is_empty()) on:click=move |_| set_filter_category_id.set(String::new())>
                    <span class="truncate">{all_categories_label}</span>
                    <span class="rounded-full bg-background/70 px-2 py-0.5 text-[11px] font-medium text-muted-foreground">{total_count}</span>
                </button>
                {items.into_iter().map(|item| {
                    let vm = category_sidebar_view_model(&item, active_category_id.as_str());
                    let content_lang = forum_admin_content_lang(item.effective_locale.as_str());
                    let item_id = vm.id.clone();
                    view! {
                        <button type="button" class=forum_admin_sidebar_category_class(vm.is_active) on:click=move |_| set_filter_category_id.set(item_id.clone())>
                            <span class="min-w-0">
                                <span
                                    data-forum-target-localized=""
                                    lang=content_lang
                                    dir="auto"
                                    class="block truncate text-left text-sm font-medium text-foreground"
                                >{vm.name.clone()}</span>
                                <span
                                    data-forum-route-identifier=""
                                    dir="ltr"
                                    class="block truncate text-left text-xs text-muted-foreground"
                                >{vm.slug.clone()}</span>
                            </span>
                            <span class="rounded-full bg-background/70 px-2 py-0.5 text-[11px] font-medium text-muted-foreground">{vm.topic_count}</span>
                        </button>
                    }
                }).collect_view()}
            </div>
        }.into_any()
        },
        ForumAdminCollectionState::Error(err) => view! { <div class="mt-4 rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{err}</div> }.into_any(),
    }
}

fn render_topic_feed(
    result: Result<Vec<TopicListItem>, String>,
    editing_id: Option<String>,
    busy_key: Option<String>,
    on_edit: Callback<String>,
    on_delete: Callback<String>,
    on_restore: Callback<String>,
    on_pin: Callback<(String, bool)>,
    on_lock: Callback<(String, bool)>,
    on_close_reopen: Callback<(String, bool)>,
    locale: Option<String>,
) -> AnyView {
    let no_topics_label = t(locale.as_deref(), "forum.render.noTopics", "No topics yet.");
    let pinned_label = t(locale.as_deref(), "forum.render.pinned", "Pinned");
    let locked_label = t(locale.as_deref(), "forum.render.locked", "Locked");
    let pin_label = t(locale.as_deref(), "forum.render.pin", "Pin");
    let unpin_label = t(locale.as_deref(), "forum.render.unpin", "Unpin");
    let lock_label = t(locale.as_deref(), "forum.render.lock", "Lock");
    let unlock_label = t(locale.as_deref(), "forum.render.unlock", "Unlock");
    let close_label = t(locale.as_deref(), "forum.render.close", "Close");
    let reopen_label = t(locale.as_deref(), "forum.render.reopen", "Reopen");
    let approve_label = t(locale.as_deref(), "forum.render.approve", "Approve");
    let topic_labels = ForumAdminTopicRenderLabels {
        opened: t(locale.as_deref(), "forum.render.opened", "Opened"),
        open_thread: t(locale.as_deref(), "forum.render.openThread", "Open thread"),
    };
    let replies_label = t(locale.as_deref(), "forum.render.replies", "Replies");
    let delete_label = t(locale.as_deref(), "forum.render.delete", "Delete");
    let restore_label = t(locale.as_deref(), "forum.render.restore", "Restore");
    match forum_admin_collection_state(result) {
        ForumAdminCollectionState::Empty => view! { <div class="mt-6 rounded-[1.5rem] border border-dashed border-border p-8 text-sm text-muted-foreground">{no_topics_label}</div> }.into_any(),
        ForumAdminCollectionState::Ready(items) => view! {
            <div class="mt-6 space-y-3">
                {items.into_iter().map(|item| {
                    let vm = topic_card_view_model(
                        &item,
                        editing_id.as_deref(),
                        busy_key.as_deref(),
                        locale.as_deref(),
                        &topic_labels,
                    );
                    let content_lang = forum_admin_content_lang(vm.effective_locale.as_str());
                    let item_id = vm.id.clone();
                    view! {
                        <article class="rounded-[1.5rem] border border-border bg-background p-5 shadow-sm transition hover:border-primary/30 hover:shadow-md">
                            <div class="flex flex-wrap items-start justify-between gap-4">
                                <div class="space-y-3">
                                    <div class="flex flex-wrap items-center gap-2">
                                        <span class=forum_admin_status_badge_class(vm.status_class)>{vm.status.clone()}</span>
                                        <span dir="ltr" class="rounded-full border border-border px-2.5 py-1 text-[11px] font-medium text-muted-foreground">{vm.effective_locale.clone()}</span>
                                        {vm.pinned.then(|| view! { <span class="rounded-full bg-amber-500/15 px-2.5 py-1 text-[11px] font-medium text-amber-700 dark:text-amber-300">{pinned_label.clone()}</span> })}
                                        {vm.locked.then(|| view! { <span class="rounded-full bg-destructive/10 px-2.5 py-1 text-[11px] font-medium text-destructive">{locked_label.clone()}</span> })}
                                    </div>
                                    <div>
                                        <h3
                                            data-forum-target-localized=""
                                            lang=content_lang
                                            dir="auto"
                                            class="text-lg font-semibold text-foreground"
                                        >{vm.title.clone()}</h3>
                                        <p
                                            data-forum-route-identifier=""
                                            dir="ltr"
                                            class="mt-1 text-sm text-muted-foreground"
                                        >{vm.thread_path.clone()}</p>
                                    </div>
                                </div>
                                <div class="text-right">
                                    <p class="text-[11px] font-semibold uppercase tracking-[0.22em] text-muted-foreground">{replies_label.clone()}</p>
                                    <p class="mt-1 text-2xl font-semibold text-foreground">{vm.reply_count}</p>
                                </div>
                            </div>
                            <div class="mt-5 flex flex-wrap gap-2">
                                {if item.is_deleted {
                                    view! {
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                            on:click={ let item_id = item_id.clone(); move |_| on_restore.run(item_id.clone()) }
                                            disabled=busy_key.is_some()
                                        >
                                            {restore_label.clone()}
                                        </button>
                                    }.into_any()
                                } else {
                                    view! {
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                            on:click={ let item_id = item_id.clone(); move |_| on_edit.run(item_id.clone()) }
                                            disabled=busy_key.is_some()
                                        >
                                            {vm.action_label.clone()}
                                        </button>
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                            on:click={ let item_id = item_id.clone(); let pinned = item.is_pinned; move |_| on_pin.run((item_id.clone(), !pinned)) }
                                            disabled=busy_key.is_some()
                                        >
                                            {if item.is_pinned { unpin_label.clone() } else { pin_label.clone() }}
                                        </button>
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                            on:click={ let item_id = item_id.clone(); let locked = item.is_locked; move |_| on_lock.run((item_id.clone(), !locked)) }
                                            disabled=busy_key.is_some()
                                        >
                                            {if item.is_locked { unlock_label.clone() } else { lock_label.clone() }}
                                        </button>
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                            on:click={
                                                let item_id = item_id.clone();
                                                let is_closed = item.status == "closed";
                                                let is_pending = item.status == "pending";
                                                move |_| {
                                                    if is_pending {
                                                        on_close_reopen.run((item_id.clone(), false))
                                                    } else {
                                                        on_close_reopen.run((item_id.clone(), !is_closed))
                                                    }
                                                }
                                            }
                                            disabled=busy_key.is_some()
                                        >
                                            {if item.status == "pending" { approve_label.clone() } else if item.status == "closed" { reopen_label.clone() } else { close_label.clone() }}
                                        </button>
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Delete)
                                            on:click={ let item_id = item_id.clone(); move |_| on_delete.run(item_id.clone()) }
                                            disabled=busy_key.is_some()
                                        >
                                            {delete_label.clone()}
                                        </button>
                                    }.into_any()
                                }}
                            </div>
                        </article>
                    }
                }).collect_view()}
            </div>
        }.into_any(),
        ForumAdminCollectionState::Error(err) => view! { <div class="mt-6 rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{err}</div> }.into_any(),
    }
}

fn render_reply_stack(
    result: Result<Vec<ReplyListItem>, String>,
    busy_key: Option<String>,
    on_delete: Callback<String>,
    on_restore: Callback<String>,
    on_approve: Callback<(String, String)>,
    on_reject: Callback<(String, String)>,
    locale: Option<String>,
) -> AnyView {
    let empty_label = t(
        locale.as_deref(),
        "forum.render.openTopicForReplies",
        "Open a topic card to preview replies.",
    );
    let approve_label = t(locale.as_deref(), "forum.render.approve", "Approve");
    let reject_label = t(locale.as_deref(), "forum.render.reject", "Reject");
    let delete_label = t(locale.as_deref(), "forum.render.delete", "Delete");
    let restore_label = t(locale.as_deref(), "forum.render.restore", "Restore");
    match forum_admin_collection_state(result) {
        ForumAdminCollectionState::Empty => view! { <div class="mt-6 rounded-[1.5rem] border border-dashed border-border p-6 text-sm text-muted-foreground">{empty_label}</div> }.into_any(),
        ForumAdminCollectionState::Ready(items) => view! {
            <div class="mt-6 space-y-3">
                {items.into_iter().map(|item| {
                    let vm = reply_card_view_model(&item);
                    let content_lang = forum_admin_content_lang(vm.effective_locale.as_str());
                    let item_id = item.id.clone();
                    let topic_id = item.topic_id.clone();
                    let is_busy = busy_key.is_some();
                    let is_pending = item.status == "pending";
                    let is_approved = item.status == "approved";
                    view! {
                        <article class="rounded-[1.35rem] border border-border bg-background p-4">
                            <div class="flex items-center justify-between gap-3">
                                <span class=forum_admin_status_badge_class(vm.status_class)>{vm.status.clone()}</span>
                                <span dir="ltr" class="text-[11px] font-semibold uppercase tracking-[0.22em] text-muted-foreground">{vm.effective_locale.clone()}</span>
                            </div>
                            <p
                                data-forum-target-localized=""
                                lang=content_lang
                                dir="auto"
                                class="mt-3 text-sm leading-6 text-muted-foreground"
                            >{vm.content_preview.clone()}</p>
                            <div class="mt-4 flex flex-wrap gap-2">
                                {if item.is_deleted {
                                    view! {
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                            on:click={ let item_id = item_id.clone(); move |_| on_restore.run(item_id.clone()) }
                                            disabled=is_busy
                                        >
                                            {restore_label.clone()}
                                        </button>
                                    }.into_any()
                                } else {
                                    view! {
                                        {if is_pending {
                                            view! {
                                                <button
                                                    type="button"
                                                    class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                                    on:click={
                                                        let item_id = item_id.clone();
                                                        let topic_id = topic_id.clone();
                                                        move |_| on_approve.run((item_id.clone(), topic_id.clone()))
                                                    }
                                                    disabled=is_busy
                                                >
                                                    {approve_label.clone()}
                                                </button>
                                                <button
                                                    type="button"
                                                    class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                                    on:click={
                                                        let item_id = item_id.clone();
                                                        let topic_id = topic_id.clone();
                                                        move |_| on_reject.run((item_id.clone(), topic_id.clone()))
                                                    }
                                                    disabled=is_busy
                                                >
                                                    {reject_label.clone()}
                                                </button>
                                            }.into_any()
                                        } else if !is_approved {
                                            view! {
                                                <button
                                                    type="button"
                                                    class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                                    on:click={
                                                        let item_id = item_id.clone();
                                                        let topic_id = topic_id.clone();
                                                        move |_| on_approve.run((item_id.clone(), topic_id.clone()))
                                                    }
                                                    disabled=is_busy
                                                >
                                                    {approve_label.clone()}
                                                </button>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <button
                                                    type="button"
                                                    class=forum_admin_action_button_class(ForumAdminActionButtonKind::Action)
                                                    on:click={
                                                        let item_id = item_id.clone();
                                                        let topic_id = topic_id.clone();
                                                        move |_| on_reject.run((item_id.clone(), topic_id.clone()))
                                                    }
                                                    disabled=is_busy
                                                >
                                                    {reject_label.clone()}
                                                </button>
                                            }.into_any()
                                        }}
                                        <button
                                            type="button"
                                            class=forum_admin_action_button_class(ForumAdminActionButtonKind::Delete)
                                            on:click={ let item_id = item_id.clone(); move |_| on_delete.run(item_id.clone()) }
                                            disabled=is_busy
                                        >
                                            {delete_label.clone()}
                                        </button>
                                    }.into_any()
                                }}
                            </div>
                        </article>
                    }
                }).collect_view()}
            </div>
        }.into_any(),
        ForumAdminCollectionState::Error(err) => view! { <div class="mt-6 rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">{err}</div> }.into_any(),
    }
}

fn apply_category_to_form(
    set_editing_category_id: WriteSignal<Option<String>>,
    set_category_locale: WriteSignal<String>,
    set_category_name: WriteSignal<String>,
    set_category_slug: WriteSignal<String>,
    set_category_description: WriteSignal<String>,
    set_category_icon: WriteSignal<String>,
    set_category_color: WriteSignal<String>,
    set_category_position: WriteSignal<i32>,
    set_category_moderated: WriteSignal<bool>,
    form: CategoryFormSnapshot,
) {
    set_editing_category_id.set(form.editing_id);
    set_category_locale.set(form.locale);
    set_category_name.set(form.name);
    set_category_slug.set(form.slug);
    set_category_description.set(form.description);
    set_category_icon.set(form.icon);
    set_category_color.set(form.color);
    set_category_position.set(form.position);
    set_category_moderated.set(form.moderated);
}

fn apply_topic_to_form(
    set_editing_topic_id: WriteSignal<Option<String>>,
    set_topic_expected_revision: WriteSignal<Option<String>>,
    set_topic_saved_quotes: WriteSignal<Vec<SavedQuoteReference>>,
    set_topic_removed_quote_ids: WriteSignal<Vec<String>>,
    set_topic_locale: WriteSignal<String>,
    set_topic_category_id: WriteSignal<String>,
    set_topic_title: WriteSignal<String>,
    set_topic_slug: WriteSignal<String>,
    set_topic_body: WriteSignal<RichTextDocument>,
    set_topic_tags: WriteSignal<String>,
    form: TopicFormSnapshot,
) {
    set_editing_topic_id.set(form.editing_id);
    set_topic_expected_revision.set(form.expected_source_revision_id);
    set_topic_saved_quotes.set(form.saved_quotes);
    set_topic_removed_quote_ids.set(Vec::new());
    set_topic_locale.set(form.locale);
    set_topic_category_id.set(form.category_id);
    set_topic_title.set(form.title);
    set_topic_slug.set(form.slug);
    set_topic_body.set(form.body);
    set_topic_tags.set(form.tags_raw);
}

fn clear_category_form(
    set_editing_category_id: WriteSignal<Option<String>>,
    set_category_name: WriteSignal<String>,
    set_category_slug: WriteSignal<String>,
    set_category_description: WriteSignal<String>,
    set_category_icon: WriteSignal<String>,
    set_category_color: WriteSignal<String>,
    set_category_position: WriteSignal<i32>,
    set_category_moderated: WriteSignal<bool>,
) {
    set_editing_category_id.set(None);
    set_category_name.set(String::new());
    set_category_slug.set(String::new());
    set_category_description.set(String::new());
    set_category_icon.set(String::new());
    set_category_color.set(String::new());
    set_category_position.set(0);
    set_category_moderated.set(false);
}

fn clear_topic_form(
    set_editing_topic_id: WriteSignal<Option<String>>,
    set_topic_expected_revision: WriteSignal<Option<String>>,
    set_topic_saved_quotes: WriteSignal<Vec<SavedQuoteReference>>,
    set_topic_removed_quote_ids: WriteSignal<Vec<String>>,
    set_topic_category_id: WriteSignal<String>,
    set_topic_title: WriteSignal<String>,
    set_topic_slug: WriteSignal<String>,
    set_topic_body: WriteSignal<RichTextDocument>,
    set_topic_tags: WriteSignal<String>,
) {
    set_editing_topic_id.set(None);
    set_topic_expected_revision.set(None);
    set_topic_saved_quotes.set(Vec::new());
    set_topic_removed_quote_ids.set(Vec::new());
    set_topic_category_id.set(String::new());
    set_topic_title.set(String::new());
    set_topic_slug.set(String::new());
    set_topic_body.set(RichTextDocument::empty());
    set_topic_tags.set(String::new());
}
