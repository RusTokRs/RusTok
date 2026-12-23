//! Exact author-scoped cover editor through the selected Forum transport.
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[cfg(feature = "ssr")]
use super::native_server_adapter;
use super::{ForumAudience, ForumAuth, TransportError, graphql_adapter};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TopicCover {
    pub media_id: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    pub source_revision: String,
    pub relation_revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TopicCoverChoice {
    pub id: String,
    pub original_name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TopicCoverEditorState {
    pub cover: TopicCover,
    pub choices: Vec<TopicCoverChoice>,
    pub can_choose: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
enum CoverCommand {
    Read,
    Set {
        snapshot: TopicCover,
        media_id: String,
    },
    Clear {
        snapshot: TopicCover,
    },
}

pub(crate) async fn load_cover_editor(
    scope: ForumAuth,
    topic_id: String,
    locale: String,
) -> Result<TopicCoverEditorState, TransportError> {
    scope.require_write()?;
    if super::use_native_transport() {
        native_cover_editor(scope.audience()?, topic_id, locale, CoverCommand::Read)
            .await
            .map_err(|error| TransportError::ServerFn(error.to_string()))
    } else {
        graphql_adapter::load_cover_editor(scope, topic_id, locale).await
    }
}

pub(crate) async fn save_cover(
    scope: ForumAuth,
    topic_id: String,
    locale: String,
    snapshot: TopicCover,
    media_id: Option<String>,
) -> Result<TopicCover, TransportError> {
    scope.require_write()?;
    if super::use_native_transport() {
        let command = match media_id {
            Some(media_id) => CoverCommand::Set { snapshot, media_id },
            None => CoverCommand::Clear { snapshot },
        };
        native_cover_editor(scope.audience()?, topic_id, locale, command)
            .await
            .map(|state| state.cover)
            .map_err(|error| TransportError::ServerFn(error.to_string()))
    } else {
        graphql_adapter::save_cover(scope, topic_id, locale, snapshot, media_id).await
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-topic-cover",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn native_cover_editor(
    audience: ForumAudience,
    topic_id: String,
    locale: String,
    command: CoverCommand,
) -> Result<TopicCoverEditorState, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::security_context_from_access_token;
        use rustok_forum::{
            ForumAttachmentRelationRevision, ForumAttachmentRelationService, ForumTopicCoverEdit,
            ForumTopicReadOperation, ForumTopicReadTransport, topic_read_audience_port_context,
        };
        use uuid::Uuid;

        let host = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .filter(|auth| audience.is_authenticated() && audience.admits(Some(auth), &tenant))
            .ok_or_else(|| ServerFnError::new("Forum session unavailable"))?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !native_server_adapter::forum_channel_enabled(&host, tenant.id, &request).await? {
            return Err(ServerFnError::new("Forum channel unavailable"));
        }
        for module in ["forum", "media"] {
            if !rustok_api::is_tenant_module_enabled(host.db(), tenant.id, module)
                .await
                .map_err(native_server_adapter::server_error)?
            {
                return Err(ServerFnError::new("Topic cover module unavailable"));
            }
        }
        let id = Uuid::parse_str(&topic_id).map_err(native_server_adapter::server_error)?;
        let context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::SelectedTopic,
            tenant.id,
            &auth,
            Some(&request),
            &locale,
        )
        .map_err(native_server_adapter::server_error)?;
        let security =
            security_context_from_access_token(auth.user_id, &auth.grant_type, &auth.permissions);
        let (service, scope) = ForumAttachmentRelationService::topic_cover_editor_from_host(
            &host,
            security,
            context,
            native_server_adapter::forum_taxonomy_port(&host),
        )
        .ok_or_else(|| ServerFnError::new("Topic cover Media owner unavailable"))?;

        let (snapshot, choices) = match command {
            CoverCommand::Read => {
                let snapshot = service
                    .topic_cover_snapshot(&scope, id, &locale)
                    .await
                    .map_err(native_server_adapter::server_error)?;
                let choices = if let Some(provider) = scope.own_images.as_ref() {
                    provider
                        .0
                        .list_own_ready_images(scope.context.clone())
                        .await
                        .map_err(|_| ServerFnError::new("Own images unavailable"))?
                        .into_iter()
                        .map(|image| TopicCoverChoice {
                            id: image.id.to_string(),
                            original_name: image.original_name,
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                (snapshot, choices)
            }
            command => {
                let (snapshot, media_id) = match command {
                    CoverCommand::Set { snapshot, media_id } => (
                        snapshot,
                        Some(
                            Uuid::parse_str(&media_id)
                                .map_err(native_server_adapter::server_error)?,
                        ),
                    ),
                    CoverCommand::Clear { snapshot } => (snapshot, None),
                    CoverCommand::Read => unreachable!(),
                };
                let source_revision = snapshot
                    .source_revision
                    .parse()
                    .map_err(native_server_adapter::server_error)?;
                let relation_revision = ForumAttachmentRelationRevision::new(
                    snapshot
                        .relation_revision
                        .parse()
                        .map_err(native_server_adapter::server_error)?,
                )
                .map_err(native_server_adapter::server_error)?;
                let snapshot = service
                    .set_topic_cover(
                        &scope,
                        id,
                        &locale,
                        ForumTopicCoverEdit {
                            media_id,
                            expected_source_revision: source_revision,
                            expected_relation_revision: relation_revision,
                        },
                    )
                    .await
                    .map_err(native_server_adapter::server_error)?;
                (snapshot, Vec::new())
            }
        };
        let cover_url = rustok_forum::topic_covers::resolve_topic_cover_image_from_host(
            &host,
            tenant.id,
            &locale,
            request.channel_slug.as_deref(),
            snapshot.media_id,
        )
        .await;
        Ok(TopicCoverEditorState {
            cover: TopicCover {
                cover_url,
                media_id: snapshot.media_id.map(|id| id.to_string()),
                source_revision: snapshot.source_revision.to_string(),
                relation_revision: snapshot.relation_revision.value().to_string(),
            },
            choices,
            can_choose: scope.own_images.is_some(),
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (audience, topic_id, locale, command);
        Err(ServerFnError::new("Topic cover requires the ssr feature"))
    }
}
