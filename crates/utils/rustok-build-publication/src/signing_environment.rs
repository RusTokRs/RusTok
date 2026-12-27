use std::{collections::BTreeMap, fs::File, io::Read, path::Path, process::Command};

use serde::Deserialize;

const MAX_ENVIRONMENT_BYTES: u64 = 64 * 1024;
const MAX_ENVIRONMENT_INPUTS: usize = 48;

/// Explicit deployment-mounted provider and TLS inputs. The values are never
/// formatted, passed to a build job, or inherited from the publisher's ambient
/// environment. The mount is protected by the deployment and read once when
/// the signer is constructed; credential files can themselves be rotated.
#[derive(Default)]
pub struct CosignSigningEnvironment {
    values: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvironmentInput {
    name: String,
    value: String,
}

impl CosignSigningEnvironment {
    /// Read the optional absolute deployment mount. Absence means no extra
    /// environment, not inheritance. Errors never expose provider secrets.
    pub fn from_mount(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        if !path.is_absolute() || !path.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err("Cosign signing environment must be an absolute regular file".into());
        }
        let file = File::open(path)
            .map_err(|_| "Cosign signing environment cannot be opened".to_string())?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err("Cosign signing environment is not a regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_ENVIRONMENT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cosign signing environment cannot be read".to_string())?;
        if bytes.len() as u64 > MAX_ENVIRONMENT_BYTES {
            return Err("Cosign signing environment exceeds its size bound".into());
        }
        let environment = Self::parse(&bytes)?;
        environment.validate_mounted_paths()?;
        Ok(environment)
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let inputs: Vec<EnvironmentInput> = serde_json::from_slice(bytes)
            .map_err(|_| "invalid Cosign signing environment JSON".to_string())?;
        if inputs.len() > MAX_ENVIRONMENT_INPUTS {
            return Err("Cosign signing environment has too many inputs".into());
        }
        let mut values = BTreeMap::new();
        for EnvironmentInput { name, value } in inputs {
            if !allowed(&name)
                || values.contains_key(&name)
                || value.trim().is_empty()
                || value.contains('\0')
            {
                return Err("unsupported, invalid or repeated Cosign signing input".into());
            }
            if absolute_path_input(&name) && !Path::new(&value).is_absolute() {
                return Err("Cosign signing environment paths must be absolute".into());
            }
            if name == "SSL_CERT_DIR"
                && !std::env::split_paths(&value).all(|path| path.is_absolute())
            {
                return Err("Cosign signing certificate search paths must be absolute".into());
            }
            if matches!(name.as_str(), "VAULT_ADDR" | "AZURE_AUTHORITY_HOST")
                && !value
                    .strip_prefix("https://")
                    .is_some_and(|rest| !rest.is_empty() && !rest.chars().any(char::is_whitespace))
            {
                return Err("Cosign signing provider authority must use HTTPS".into());
            }
            values.insert(name, value);
        }
        Ok(Self { values })
    }

    /// Missing explicitly selected files cannot silently select a provider's
    /// default credential or CA search path. Projected symlinks are supported;
    /// deployments must protect the directory and its replacement policy.
    pub(crate) fn validate_mounted_paths(&self) -> Result<(), String> {
        for (name, value) in &self.values {
            let valid = if name == "SSL_CERT_DIR" {
                std::env::split_paths(value)
                    .all(|path| path.metadata().is_ok_and(|metadata| metadata.is_dir()))
            } else if name == "VAULT_CAPATH" {
                Path::new(value)
                    .metadata()
                    .is_ok_and(|metadata| metadata.is_dir())
            } else if absolute_path_input(name) {
                Path::new(value)
                    .metadata()
                    .is_ok_and(|metadata| metadata.is_file())
            } else {
                true
            };
            if !valid {
                return Err("required Cosign signing provider or CA mount is unavailable".into());
            }
        }
        Ok(())
    }

    pub(crate) fn configure(&self, command: &mut Command) {
        command.env_clear().envs(&self.values);
    }
}

fn absolute_path_input(name: &str) -> bool {
    matches!(
        name,
        "SSL_CERT_FILE"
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
    )
}

fn allowed(name: &str) -> bool {
    absolute_path_input(name)
        || matches!(
            name,
            "SSL_CERT_DIR"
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
    fn rejects_ambient_authority_overrides_duplicates_and_relative_paths() {
        for name in [
            "DOCKER_CONFIG",
            "COSIGN_REPOSITORY",
            "COSIGN_PASSWORD",
            "HOME",
            "PATH",
            "TUF_ROOT",
            "LD_PRELOAD",
            "VAULT_SKIP_VERIFY",
            "SIGSTORE_ROOT_FILE",
        ] {
            let json = serde_json::json!([{ "name": name, "value": "/test" }]);
            assert!(
                CosignSigningEnvironment::parse(&serde_json::to_vec(&json).unwrap()).is_err(),
                "{name}"
            );
        }
        for invalid in [
            r#"[{"name":"VAULT_TOKEN","value":"a"},{"name":"VAULT_TOKEN","value":"b"}]"#,
            r#"[{"name":"SSL_CERT_FILE","value":"relative.pem"}]"#,
            r#"[{"name":"SSL_CERT_DIR","value":"/certs:relative"}]"#,
            r#"[{"name":"VAULT_TOKEN","value":""}]"#,
            r#"[{"name":"VAULT_ADDR","value":"http://127.0.0.1:8200"}]"#,
            r#"[{"name":"VAULT_TOKEN","value":"token","extra":true}]"#,
        ] {
            assert!(CosignSigningEnvironment::parse(invalid.as_bytes()).is_err());
        }
        assert!(CosignSigningEnvironment::from_mount(Some(Path::new("relative"))).is_err());
    }

    #[test]
    fn protected_mount_enforces_size_path_and_json_bounds() {
        let directory = crate::credentials::CosignWorkDirectory::create().unwrap();
        assert!(CosignSigningEnvironment::from_mount(None).is_ok());
        assert!(CosignSigningEnvironment::from_mount(Some(directory.path())).is_err());
        assert!(
            CosignSigningEnvironment::from_mount(Some(&directory.path().join("missing"))).is_err()
        );
        let oversized = directory
            .write_file("oversized", &vec![b' '; MAX_ENVIRONMENT_BYTES as usize + 1])
            .unwrap();
        assert!(CosignSigningEnvironment::from_mount(Some(&oversized)).is_err());
        let valid = directory
            .write_file(
                "valid.json",
                br#"[{"name":"VAULT_ADDR","value":"https://vault.example:8200"}]"#,
            )
            .unwrap();
        assert!(CosignSigningEnvironment::from_mount(Some(&valid)).is_ok());
        let missing = directory.write_file("missing-input.json", &serde_json::to_vec(&serde_json::json!([{"name":"VAULT_CACERT","value":directory.path().join("missing-cert.pem")}])).unwrap()).unwrap();
        assert!(CosignSigningEnvironment::from_mount(Some(&missing)).is_err());
        let cert = directory
            .write_file("fixture-cert.pem", b"fixture only")
            .unwrap();
        let selected = directory
            .write_file(
                "selected-input.json",
                &serde_json::to_vec(&serde_json::json!([{"name":"SSL_CERT_FILE","value":cert}]))
                    .unwrap(),
            )
            .unwrap();
        let mounted = CosignSigningEnvironment::from_mount(Some(&selected)).unwrap();
        std::fs::remove_file(cert).unwrap();
        assert!(mounted.validate_mounted_paths().is_err());
    }

    #[test]
    fn explicit_provider_and_ca_values_are_the_only_child_inputs() {
        let environment = CosignSigningEnvironment::parse(br#"[{"name":"VAULT_TOKEN","value":"fixture"},{"name":"SSL_CERT_FILE","value":"/mnt/ca.pem"}]"#).unwrap();
        let mut command = Command::new("/bin/sh");
        command.env("COSIGN_REPOSITORY", "foreign");
        environment.configure(&mut command);
        let env = command.get_envs().collect::<BTreeMap<_, _>>();
        assert_eq!(env.len(), 2);
        assert_eq!(
            env[std::ffi::OsStr::new("VAULT_TOKEN")],
            Some(std::ffi::OsStr::new("fixture"))
        );
        assert_eq!(
            env[std::ffi::OsStr::new("SSL_CERT_FILE")],
            Some(std::ffi::OsStr::new("/mnt/ca.pem"))
        );
    }
}
