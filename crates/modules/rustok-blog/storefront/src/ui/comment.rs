use crate::{
    i18n::{comment_composer_copy, t},
    transport,
};
use leptos::prelude::*;
use rustok_auth_ui::ui::leptos::hooks::use_token;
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
    let token = use_token();
    let locale = props.ui_locale.clone();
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
        let parent_comment_id = parent.get_untracked();
        let token = token.get_untracked();
        let submission_identity = submission_identity;
        let set_submission_identity = set_submission_identity;
        async move {
            let mut identity = submission_identity.get_untracked();
            let command_id = identity.command_id_for(
                &post_id,
                &content_locale,
                parent_comment_id.as_deref(),
                &content,
            )?;
            *set_submission_identity.write_untracked() = identity;
            let request = crate::core::discussion::prepare_comment(
                &post_id,
                &content_locale,
                parent_comment_id,
                command_id,
                content,
            );
            transport::create_comment(token, request)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
    });
    Effect::new(move |_| {
        if !submit.pending().get() && matches!(submit.value().get(), Some(Ok(()))) {
            let mut identity = submission_identity.get_untracked();
            identity.acknowledge();
            *set_submission_identity.write_untracked() = identity;
            set_parent.set(None);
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
    let on_reply = Callback::new(move |id: String| set_parent.set(Some(id)));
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
                            <Button size=Size::Sm variant=ButtonVariant::Outline on_click=Box::new(move || set_parent.set(None))>{cancel_label.clone()}</Button>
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
