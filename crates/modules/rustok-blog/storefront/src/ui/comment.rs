use crate::{
    i18n::{comment_composer_copy, t},
    transport,
};
use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::{use_auth, use_token};
use rustok_comments_storefront_support::CommentComposer;
use rustok_reactions_storefront::ReactionBar;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

#[component]
pub fn BlogDiscussion(props: crate::model::BlogDiscussionProps) -> impl IntoView {
    let mut route = use_context::<UiRouteContext>().unwrap_or_default();
    route.locale = props.ui_locale.clone();
    provide_context(route);
    let reaction = crate::core::discussion::reaction_subject(&props);
    let (parent, set_parent) = signal(None::<String>);
    let auth = use_auth();
    let token = use_token();
    let locale = props.ui_locale.clone();
    let submit_error = t(
        locale.as_deref(),
        "blog.comments.composer.submitError",
        "The comment could not be confirmed. Retry the same comment.",
    );
    let journal_full = t(
        locale.as_deref(),
        "blog.comments.composer.journalFull",
        "Too many unconfirmed comments. Retry an earlier submission before sending a new one.",
    );
    let copy = comment_composer_copy(locale.as_deref());
    let post_id = props.post_id;
    let content_locale = props.content_locale.clone();
    let comments_available =
        crate::core::discussion::comments_view(&props.comments, props.comments_page).can_reply;
    let (submission_identity, set_submission_identity) =
        signal(crate::core::discussion::CommentSubmissionIdentity::default());
    let submit = Action::new_local(move |content: &rustok_api::RichTextDocument| {
        let content = content.clone();
        let post_id = post_id.clone();
        let content_locale = content_locale.clone();
        let parent_comment_id = parent.try_get_untracked();
        let token = token.try_get_untracked().flatten();
        let auth = auth.clone();
        let scope = auth.client_scope_untracked();
        let actor = auth.user().try_get_untracked().flatten().map(|user| user.id);
        let tenant = auth.session().try_get_untracked().flatten().map(|session| session.tenant);
        let submit_error = submit_error.clone();
        let journal_full = journal_full.clone();
        async move {
            let (Some(actor), Some(tenant), Some(token), Some(parent_comment_id)) =
                (actor, tenant, token, parent_comment_id)
            else {
                return Err(submit_error);
            };
            if !scope.is_ready() || auth.client_scope_untracked() != scope {
                return Err(submit_error);
            }
            let Some(mut identity) = submission_identity.try_get_untracked() else {
                return Err(submit_error);
            };
            let command_id = identity.command_id_for(
                (&tenant, &actor),
                &post_id,
                &content_locale,
                parent_comment_id.as_deref(),
                &content,
            ).map_err(|_| journal_full)?;
            if set_submission_identity.try_set(identity).is_some() {
                return Err(submit_error);
            }
            let request = crate::core::discussion::prepare_comment(
                &post_id,
                &content_locale,
                parent_comment_id.clone(),
                command_id.clone(),
                content,
            );
            let result = transport::create_comment(Some(token), request).await;
            if result.is_err() || auth.client_scope_untracked() != scope {
                // Failure or a retired scope does not establish rollback.
                return Err(submit_error);
            }
            if set_submission_identity.try_update(|identity| identity.acknowledge(&command_id)).is_none() {
                return Err(submit_error);
            }
            if parent.try_get_untracked() == Some(parent_comment_id) {
                drop(set_parent.try_set(None));
            }
            Ok(())
        }
    });
    let cancel_label = t(
        locale.as_deref(),
        "blog.comments.cancelReply",
        "Cancel reply",
    );
    let reply_label = t(
        locale.as_deref(),
        "blog.comments.replying",
        "Replying to a comment",
    );
    let on_reply = Callback::new(move |id: String| {
        if submit.pending().try_get_untracked() == Some(false) {
            drop(set_parent.try_set(Some(id)));
        }
    });
    view! {
        <section class="space-y-6">
            {match reaction {
                Ok(subject) => view! { <ReactionBar subject /> }.into_any(),
                Err(_) => view! { <p role="status">{t(locale.as_deref(), "blog.reactions.invalid", "Reactions are unavailable for this article.")}</p> }.into_any(),
            }}
            {comments_available.then(|| view! {
                <section id="comment-composer-box" class="space-y-3">
                    {move || parent.get().map(|_| {
                        let cancel_label = cancel_label.clone();
                        view! {
                        <div role="status" class="flex items-center gap-2">
                            <span>{reply_label.clone()}</span>
                            <Button size=Size::Sm variant=ButtonVariant::Outline disabled=Signal::derive(move || submit.pending().get()) on_click=Box::new(move || {
                                if submit.pending().try_get_untracked() == Some(false) {
                                    drop(set_parent.try_set(None));
                                }
                            })>{cancel_label.clone()}</Button>
                        </div>
                        }
                    })}
                    <CommentComposer content_locale=props.content_locale submit_action=submit copy />
                </section>
            })}
            <super::comments_list::PublicCommentsList comments=props.comments comments_page=props.comments_page on_reply=on_reply />
        </section>
    }
}
