use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::model::{ChangeGrant, CreateTenant, NativeAssignment, NativeGrant, RootTenantPage};

const ROOT_TENANTS: &str = "/api/root/tenants";

#[derive(Clone, Debug)]
pub struct RootRequestError {
    pub status: Option<u16>,
    pub message: String,
}

impl RootRequestError {
    fn unavailable() -> Self {
        Self {
            status: None,
            message: "Tenant operation outcome could not be confirmed".into(),
        }
    }
}

#[derive(Deserialize)]
struct HttpFailure {
    message: String,
}

#[derive(Clone)]
pub struct RootAccess {
    pub token: String,
    pub tenant: String,
}

impl RootAccess {
    pub async fn page(&self, page: u64) -> Result<RootTenantPage, RootRequestError> {
        self.request("GET", &format!("?page={page}&per_page=25"), None::<&()>)
            .await
    }

    pub async fn provision(&self, command: &CreateTenant) -> Result<(), RootRequestError> {
        self.request::<_, serde::de::IgnoredAny>("POST", "", Some(command))
            .await
            .map(|_| ())
    }

    pub async fn set_active(
        &self,
        id: uuid::Uuid,
        is_active: bool,
    ) -> Result<(), RootRequestError> {
        #[derive(Serialize)]
        struct SetActive {
            is_active: bool,
        }
        self.request::<_, serde::de::IgnoredAny>(
            "PUT",
            &format!("/{id}/active"),
            Some(&SetActive { is_active }),
        )
        .await
        .map(|_| ())
    }

    pub async fn assignments(
        &self,
        id: uuid::Uuid,
    ) -> Result<Vec<NativeAssignment>, RootRequestError> {
        self.request("GET", &format!("/{id}/modules"), None::<&()>)
            .await
    }

    pub async fn set_grant(
        &self,
        id: uuid::Uuid,
        slug: &str,
        command: &ChangeGrant,
    ) -> Result<(), RootRequestError> {
        if !rustok_api::is_valid_module_slug(slug) {
            return Err(RootRequestError::unavailable());
        }
        let receipt: NativeGrant = self
            .request("PUT", &format!("/{id}/modules/{slug}"), Some(command))
            .await?;
        if receipt.module_slug != slug
            || receipt.allowed != command.allowed
            || command.expected_revision.checked_add(1) != Some(receipt.revision)
        {
            return Err(RootRequestError::unavailable());
        }
        Ok(())
    }

    async fn request<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        method: &str,
        suffix: &str,
        body: Option<&B>,
    ) -> Result<T, RootRequestError> {
        let base = rustok_graphql::default_graphql_url();
        let base = base
            .strip_suffix(rustok_graphql::GRAPHQL_ENDPOINT)
            .ok_or_else(RootRequestError::unavailable)?;
        let url = format!("{base}{ROOT_TENANTS}{suffix}");
        let client =
            rustok_graphql::default_client().map_err(|_| RootRequestError::unavailable())?;
        let request = match method {
            "GET" => client.get(&url),
            "POST" => client.post(&url),
            "PUT" => client.put(&url),
            _ => return Err(RootRequestError::unavailable()),
        }
        .bearer_auth(&self.token)
        .header(rustok_graphql::TENANT_HEADER, &self.tenant);
        let request = if let Some(body) = body {
            request.json(body)
        } else {
            request
        };
        let response = request
            .send()
            .await
            .map_err(|_| RootRequestError::unavailable())?;
        let status = response.status();
        if !status.is_success() {
            let message = response
                .json::<HttpFailure>()
                .await
                .map(|error| error.message)
                .unwrap_or_else(|_| "Tenant request was rejected".into());
            return Err(RootRequestError {
                status: Some(status.as_u16()),
                message,
            });
        }
        response
            .json()
            .await
            .map_err(|_| RootRequestError::unavailable())
    }
}
