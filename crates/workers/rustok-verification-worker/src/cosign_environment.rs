use std::{collections::BTreeMap, path::Path, process::Command};

/// Only explicitly selected, deployment-owned inputs are passed to the child.
/// Values (including provider tokens) are never included in diagnostics.
#[derive(Clone, Default)]
pub struct CosignExecutionEnvironment {
    values: BTreeMap<String, String>,
}

impl CosignExecutionEnvironment {
    pub fn from_deployment() -> Result<Self, String> {
        let names = match std::env::var("RUSTOK_COSIGN_ENV_NAMES_JSON") {
            Ok(json) => serde_json::from_str::<Vec<String>>(&json)
                .map_err(|_| "invalid Cosign environment name list".to_string())?,
            Err(std::env::VarError::NotPresent) => Vec::new(),
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("invalid Cosign environment name list".into());
            }
        };
        Self::from_names(names, |name| std::env::var(name).ok())
    }

    fn from_names(
        names: Vec<String>,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let mut values = BTreeMap::new();
        for name in names {
            if !allowed(&name) || values.contains_key(&name) {
                return Err("unsupported or repeated Cosign environment name".into());
            }
            let value = lookup(&name)
                .filter(|value| !value.trim().is_empty() && !value.contains('\0'))
                .ok_or_else(|| {
                    "selected Cosign environment input missing or invalid".to_string()
                })?;
            if is_absolute_path_input(&name) && !Path::new(&value).is_absolute() {
                return Err("Cosign mounted environment path must be absolute".into());
            }
            if matches!(name.as_str(), "PATH" | "SSL_CERT_DIR")
                && !std::env::split_paths(&value).all(|path| path.is_absolute())
            {
                return Err("Cosign search paths must be absolute".into());
            }
            if matches!(name.as_str(), "VAULT_ADDR" | "AZURE_AUTHORITY_HOST")
                && !value
                    .strip_prefix("https://")
                    .is_some_and(|rest| !rest.is_empty() && !rest.chars().any(char::is_whitespace))
            {
                return Err("Cosign verification provider authority must use HTTPS".into());
            }
            values.insert(name, value);
        }
        Ok(Self { values })
    }

    pub(crate) fn configure(&self, command: &mut Command, home: &Path) {
        command
            .env_clear()
            .envs(&self.values)
            .env("HOME", home)
            .env("TUF_ROOT", home.join(".sigstore/root"))
            .env("TMPDIR", home)
            .current_dir(home);
    }
}

fn is_absolute_path_input(name: &str) -> bool {
    matches!(
        name,
        "DOCKER_CONFIG"
            | "SSL_CERT_FILE"
            | "GOOGLE_APPLICATION_CREDENTIALS"
            | "AWS_WEB_IDENTITY_TOKEN_FILE"
            | "AWS_SHARED_CREDENTIALS_FILE"
            | "AWS_CONFIG_FILE"
            | "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE"
            | "AZURE_FEDERATED_TOKEN_FILE"
            | "AZURE_CLIENT_CERTIFICATE_PATH"
            | "VAULT_CACERT"
            | "VAULT_CAPATH"
            | "VAULT_CLIENT_CERT"
            | "VAULT_CLIENT_KEY"
            | "SIGSTORE_ROOT_FILE"
            | "SIGSTORE_REKOR_PUBLIC_KEY"
            | "SIGSTORE_CT_LOG_PUBLIC_KEY"
    )
}

fn allowed(name: &str) -> bool {
    is_absolute_path_input(name)
        || matches!(
            name,
            "PATH"
                | "SSL_CERT_DIR"
                | "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "NO_PROXY"
                | "http_proxy"
                | "https_proxy"
                | "no_proxy"
                | "AWS_REGION"
                | "AWS_DEFAULT_REGION"
                | "AWS_ACCESS_KEY_ID"
                | "AWS_SECRET_ACCESS_KEY"
                | "AWS_SESSION_TOKEN"
                | "AWS_PROFILE"
                | "AWS_ROLE_ARN"
                | "AWS_ROLE_SESSION_NAME"
                | "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"
                | "AWS_CONTAINER_CREDENTIALS_FULL_URI"
                | "AWS_CONTAINER_AUTHORIZATION_TOKEN"
                | "AWS_EC2_METADATA_DISABLED"
                | "GOOGLE_CLOUD_PROJECT"
                | "AZURE_TENANT_ID"
                | "AZURE_CLIENT_ID"
                | "AZURE_CLIENT_SECRET"
                | "AZURE_AUTHORITY_HOST"
                | "VAULT_ADDR"
                | "VAULT_TOKEN"
                | "VAULT_NAMESPACE"
                | "TRANSIT_SECRET_ENGINE_PATH"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_supported_inputs_enter_command() {
        let dir = tempfile::tempdir().unwrap();
        let environment = CosignExecutionEnvironment::from_names(
            vec!["DOCKER_CONFIG".into(), "AWS_SESSION_TOKEN".into()],
            |name| match name {
                "DOCKER_CONFIG" => Some("/mounted/docker".into()),
                "AWS_SESSION_TOKEN" => Some("test-token".into()),
                _ => None,
            },
        )
        .unwrap();
        let mut command = Command::new("/bin/sh");
        command.env("COSIGN_REPOSITORY", "foreign");
        environment.configure(&mut command, dir.path());
        let values = command.get_envs().collect::<BTreeMap<_, _>>();
        assert_eq!(values.len(), 5);
        assert_eq!(
            values[std::ffi::OsStr::new("DOCKER_CONFIG")],
            Some(std::ffi::OsStr::new("/mounted/docker"))
        );
        assert_eq!(
            values[std::ffi::OsStr::new("TUF_ROOT")],
            Some(dir.path().join(".sigstore/root").as_os_str())
        );
        assert_eq!(command.get_current_dir(), Some(dir.path()));
        #[cfg(unix)]
        assert!(command
            .args(["-c", r#"[ -z "${COSIGN_REPOSITORY+x}" ] && [ "$AWS_SESSION_TOKEN" = test-token ] && [ "$DOCKER_CONFIG" = /mounted/docker ]"#])
            .status().unwrap().success());
    }

    #[test]
    fn rejects_overrides_missing_values_and_relative_paths() {
        for name in [
            "COSIGN_INSECURE_IGNORE_TLOG",
            "COSIGN_REPOSITORY",
            "SIGSTORE_NO_CACHE",
            "TUF_ROOT",
            "HOME",
            "LD_PRELOAD",
            "RUSTOK_VERIFICATION_SERVER_KEY_PEM",
            "VAULT_SKIP_VERIFY",
        ] {
            assert!(
                CosignExecutionEnvironment::from_names(vec![name.into()], |_| Some(
                    "secret".into()
                ))
                .is_err()
            );
        }
        for (name, value) in [
            ("DOCKER_CONFIG", "relative"),
            ("PATH", "/usr/bin:"),
            ("SSL_CERT_DIR", "relative:/etc/ssl"),
            ("SIGSTORE_ROOT_FILE", ""),
            ("VAULT_ADDR", "http://127.0.0.1:8200"),
            ("AZURE_AUTHORITY_HOST", "http://authority.example"),
        ] {
            assert!(
                CosignExecutionEnvironment::from_names(vec![name.into()], |_| Some(value.into()))
                    .is_err()
            );
        }
        assert!(
            CosignExecutionEnvironment::from_names(vec!["AWS_SESSION_TOKEN".into()], |_| None)
                .is_err()
        );
        assert!(
            CosignExecutionEnvironment::from_names(
                vec!["AWS_REGION".into(), "AWS_REGION".into()],
                |_| Some("region".into())
            )
            .is_err()
        );
    }
}
