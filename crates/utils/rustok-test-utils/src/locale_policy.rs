//! Explicit selected Channel language fixture for detached owner tests.
use rustok_api::PortError;
use std::sync::Arc;
use uuid::Uuid;

/// Explicitly selected Channel-language fixture for detached Cart integration
/// tests. Real native scope and withdrawal are tested against Channel rows.
struct FixtureChannelPolicy;

#[async_trait::async_trait]
impl<T: Sync> rustok_channel_ports::ChannelLocalePolicyTransactionPort<T> for FixtureChannelPolicy {
    async fn read_in(
        &self,
        _: &T,
        context: rustok_api::PortContext,
        channel_id: Uuid,
        slug: Option<&str>,
    ) -> Result<rustok_channel_ports::ChannelLocaleProjection, PortError> {
        use rustok_channel_ports::{
            ChannelLocaleConfiguration, ChannelLocalePolicy, ChannelLocaleProjection,
        };
        let tenant_id = context
            .tenant_id
            .parse::<Uuid>()
            .map_err(|_| PortError::validation("fixture.tenant", "Tenant required"))?;
        let locale =
            |tag| rustok_api::RuntimeLocale::new(tag).expect("valid fixture runtime locale");
        let proof = ChannelLocaleProjection {
            tenant_id,
            channel_id,
            slug: slug
                .or(context.channel.as_deref())
                .unwrap_or("fixture-channel")
                .into(),
            is_active: true,
            configuration: ChannelLocaleConfiguration {
                revision: 1,
                policy: ChannelLocalePolicy {
                    default_locale: locale("en"),
                    locales: [
                        "en", "ru", "ru-RU", "de", "de-DE", "fr", "fr-FR", "ar", "en-US", "pl-PL",
                        "pt-BR",
                    ]
                    .into_iter()
                    .map(locale)
                    .collect(),
                    fallbacks: Default::default(),
                },
            },
        };
        proof.verify_scope(tenant_id, channel_id, slug)?;
        Ok(proof)
    }

    async fn read_for_authoring_in(
        &self,
        transaction: &T,
        context: rustok_api::PortContext,
        channel_id: Uuid,
        slug: Option<&str>,
    ) -> Result<rustok_channel_ports::ChannelLocaleProjection, PortError> {
        self.read_in(transaction, context, channel_id, slug).await
    }
}

pub fn fixture_channel_locale_policy<T: Sync>()
-> rustok_channel_ports::SharedChannelLocalePolicyTransactionPort<T> {
    Arc::new(FixtureChannelPolicy)
}

#[async_trait::async_trait]
impl rustok_channel_ports::ChannelLocalePolicyPort for FixtureChannelPolicy {
    async fn read_locale_policy(
        &self,
        context: rustok_api::PortContext,
        channel_id: Uuid,
    ) -> Result<rustok_channel_ports::ChannelLocaleProjection, PortError> {
        rustok_channel_ports::ChannelLocalePolicyTransactionPort::read_in(
            self,
            &(),
            context,
            channel_id,
            None,
        )
        .await
    }
    async fn replace_publication_locale_policy(
        &self,
        _: rustok_api::PortContext,
        _: Uuid,
        _: rustok_channel_ports::ReplaceChannelLocalePolicy,
    ) -> Result<rustok_channel_ports::ChannelLocaleProjection, PortError> {
        Err(PortError::forbidden(
            "fixture.read_only",
            "Fixture language policy is read-only",
        ))
    }
}
pub fn fixture_channel_locale_read_policy() -> rustok_channel_ports::SharedChannelLocalePolicyPort {
    Arc::new(FixtureChannelPolicy)
}
