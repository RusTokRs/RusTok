//! Mounted Auth-owner scope and non-secret native audience admission.
use leptos::prelude::*;
use rustok_auth_ui::{model::ClientAuthScope, ui::leptos::AuthContext};
use serde::{Deserialize, Serialize};

use super::TransportError;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ForumAudience {
    Guest,
    Authenticated {
        user_id: String,
        tenant_slug: String,
    },
}

impl ForumAudience {
    pub(crate) fn is_authenticated(&self) -> bool {
        matches!(self, Self::Authenticated { .. })
    }

    #[cfg(feature = "ssr")]
    pub(crate) fn admits(
        &self,
        auth: Option<&rustok_api::AuthContext>,
        tenant: &rustok_api::TenantContext,
    ) -> bool {
        match self {
            Self::Guest => auth.is_none(),
            Self::Authenticated {
                user_id,
                tenant_slug,
            } => {
                tenant_slug == &tenant.slug
                    && auth.is_some_and(|auth| {
                        auth.is_human_user_principal()
                            && auth.tenant_id == tenant.id
                            && auth.user_id.to_string() == *user_id
                    })
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ForumAuth {
    auth: StoredValue<AuthContext>,
    scope: ClientAuthScope,
    authenticated: bool,
}

impl ForumAuth {
    pub(crate) fn new(auth: AuthContext, scope: ClientAuthScope, authenticated: bool) -> Self {
        Self {
            auth: StoredValue::new(auth),
            scope,
            authenticated,
        }
    }

    pub(crate) fn current(self) -> bool {
        self.scope.is_ready()
            && self.auth.try_get_value().is_some_and(|auth| {
                auth.client_scope_untracked() == self.scope
                    && if self.authenticated {
                        untrack(|| auth.is_authenticated())
                    } else {
                        matches!(auth.user().try_get_untracked(), Some(None))
                            && matches!(auth.session().try_get_untracked(), Some(None))
                    }
            })
    }

    pub(crate) fn can_write(self) -> bool {
        self.authenticated && self.current()
    }

    pub(crate) fn require_write(self) -> Result<(), TransportError> {
        if self.can_write() {
            Ok(())
        } else {
            Err(scope_unavailable())
        }
    }

    pub(crate) fn credentials(self) -> Result<(Option<String>, Option<String>), TransportError> {
        if !self.current() {
            return Err(scope_unavailable());
        }
        if !self.authenticated {
            return Ok((None, None));
        }
        let auth = self.auth.get_value();
        let token = untrack(|| auth.get_token()).filter(|value| !value.trim().is_empty());
        let tenant = untrack(|| auth.get_tenant()).filter(|value| !value.trim().is_empty());
        if token.is_none() || tenant.is_none() {
            return Err(scope_unavailable());
        }
        Ok((token, tenant))
    }

    pub(crate) fn audience(self) -> Result<ForumAudience, TransportError> {
        let (_, tenant) = self.credentials()?;
        if !self.authenticated {
            return Ok(ForumAudience::Guest);
        }
        let user = self
            .auth
            .get_value()
            .user()
            .try_get_untracked()
            .flatten()
            .ok_or_else(scope_unavailable)?;
        Ok(ForumAudience::Authenticated {
            user_id: user.id,
            tenant_slug: tenant.ok_or_else(scope_unavailable)?,
        })
    }
}

pub(crate) fn scope_unavailable() -> TransportError {
    TransportError::Graphql("Forum session unavailable".into())
}
