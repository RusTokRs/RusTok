use std::{path::PathBuf, sync::Arc};

use object_store::{ObjectStore, local::LocalFileSystem, signer::Signer};
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct StorageRuntime {
    pub objects: Arc<dyn ObjectStore>,
    pub signer: Option<Arc<dyn Signer>>,
    pub kind: StorageKind,
    public_base_url: Option<String>,
    original_objects: Arc<dyn ObjectStore>,
    original_kind: StorageKind,
    #[cfg(unix)]
    local_placement: Option<LocalPlacement>,
}

/// Host-local placement evidence, not a globally unique storage identity.
/// Bind it to independently verified host/mount identity and writer exclusion.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalStoragePlacement {
    pub canonical_root: PathBuf,
    pub device: u64,
    pub inode: u64,
}

#[cfg(unix)]
#[derive(Clone)]
struct LocalPlacement {
    identity: LocalStoragePlacement,
}

impl StorageRuntime {
    pub async fn from_config(config: &StorageConfig) -> object_store::Result<Self> {
        match config.driver {
            StorageDriver::Local => Self::local_async(&config.local).await,
            #[cfg(feature = "s3")]
            StorageDriver::S3 => Self::s3(&config.s3),
        }
    }

    /// Initialize the local backend off the async executor's worker threads.
    pub async fn local_async(config: &LocalStorageConfig) -> object_store::Result<Self> {
        let (base_dir, public_base_url) = validate_local_config(config)?;
        let fsync = config.fsync;
        tokio::task::spawn_blocking(move || Self::build_local(base_dir, fsync, public_base_url))
            .await
            .map_err(|source| object_store::Error::Generic {
                store: "LocalFileSystem",
                source: Box::new(source),
            })?
    }

    /// Synchronously creates a local file system storage runtime for bootstrap environments.
    pub fn local(config: &LocalStorageConfig) -> object_store::Result<Self> {
        let (base_dir, public_base_url) = validate_local_config(config)?;
        Self::build_local(base_dir, config.fsync, public_base_url)
    }

    fn build_local(
        base_dir: PathBuf,
        fsync: bool,
        public_base_url: Option<String>,
    ) -> object_store::Result<Self> {
        let base_dir = prepare_local_root(&base_dir, fsync)?;
        #[cfg(unix)]
        let identity = read_local_placement(&base_dir)?;
        let store = LocalFileSystem::new_with_prefix(&base_dir)?
            .with_automatic_cleanup(true)
            .with_fsync(fsync);
        let objects: Arc<dyn ObjectStore> = Arc::new(store);
        #[cfg(unix)]
        let local_placement = {
            if read_local_placement(&base_dir)? != identity {
                return Err(config_error(
                    "native local storage root changed during construction",
                ));
            }
            Some(LocalPlacement { identity })
        };
        Ok(Self {
            original_objects: objects.clone(),
            original_kind: StorageKind::Local,
            objects,
            signer: None,
            kind: StorageKind::Local,
            public_base_url,
            #[cfg(unix)]
            local_placement,
        })
    }

    /// Creates an in-memory storage runtime suitable for fallbacks, tests, and temporary stores.
    pub fn in_memory() -> Self {
        let objects: Arc<dyn ObjectStore> = Arc::new(object_store::memory::InMemory::new());
        Self {
            original_objects: objects.clone(),
            original_kind: StorageKind::Local,
            objects,
            signer: None,
            kind: StorageKind::Local,
            public_base_url: None,
            #[cfg(unix)]
            local_placement: None,
        }
    }

    pub fn with_signer(mut self, signer: Arc<dyn Signer>) -> Self {
        self.signer = Some(signer);
        self
    }

    #[cfg(feature = "s3")]
    fn s3(config: &S3StorageConfig) -> object_store::Result<Self> {
        let public_base_url = normalize_public_base_url(config.public_base_url.as_deref())?;
        let store = configure_s3_builder(object_store::aws::AmazonS3Builder::from_env(), config)?
            .build()?;
        let objects: Arc<dyn ObjectStore> = Arc::new(store.clone());
        Ok(Self {
            original_objects: objects.clone(),
            original_kind: StorageKind::S3,
            objects,
            signer: Some(Arc::new(store)),
            kind: StorageKind::S3,
            public_base_url,
            #[cfg(unix)]
            local_placement: None,
        })
    }

    /// Verify that the public handle and kind still match construction.
    /// This does not authenticate the external deployment or credentials.
    pub fn verify_original_backend(&self) -> object_store::Result<StorageKind> {
        if self.kind != self.original_kind || !Arc::ptr_eq(&self.original_objects, &self.objects) {
            return Err(config_error("storage runtime backend was replaced"));
        }
        Ok(self.original_kind)
    }

    /// Verify the actual native Local handle and current canonical root.
    /// This is host-local evidence; it is not a fleet/mount fence.
    #[cfg(unix)]
    pub fn local_storage_placement(&self) -> object_store::Result<LocalStoragePlacement> {
        self.verify_original_backend()?;
        let placement = self
            .local_placement
            .as_ref()
            .filter(|_| self.kind == StorageKind::Local)
            .ok_or_else(|| config_error("native local storage placement is unavailable"))?;
        if read_local_placement(&placement.identity.canonical_root)? != placement.identity {
            return Err(config_error("native local storage root identity changed"));
        }
        Ok(placement.identity.clone())
    }

    /// Inspect exact owner-authorized ASCII paths before destructive I/O.
    /// Reject links, cross-device descendants and replaced runtime handles.
    /// Caller must already establish exclusive writer and mount control.
    pub async fn inspect_local_cleanup_paths(
        &self,
        paths: &[object_store::path::Path],
    ) -> object_store::Result<()> {
        self.check_local_cleanup_paths(paths, false).await
    }

    /// Confirm absence and sync surviving containing directories after unlink
    /// (including ancestors of directories removed by automatic cleanup).
    /// This is not proof of physical erasure, mount durability or quiescence.
    pub async fn sync_local_cleanup_absence(
        &self,
        paths: &[object_store::path::Path],
    ) -> object_store::Result<()> {
        self.check_local_cleanup_paths(paths, true).await
    }

    async fn check_local_cleanup_paths(
        &self,
        paths: &[object_store::path::Path],
        require_absence: bool,
    ) -> object_store::Result<()> {
        #[cfg(unix)]
        {
            let runtime = self.clone();
            let paths = paths.to_vec();
            tokio::task::spawn_blocking(move || {
                let placement = runtime.local_storage_placement()?;
                for path in &paths {
                    let directories =
                        inspect_local_cleanup_path(&placement, path, require_absence)?;
                    if require_absence {
                        // Sync bottom-up even if automatic cleanup removed
                        // the immediate parent (or multiple parents).
                        for (directory, device, inode) in directories.iter().rev() {
                            use std::os::unix::fs::MetadataExt;
                            let handle =
                                std::fs::File::open(directory).map_err(local_cleanup_error)?;
                            let meta = handle.metadata().map_err(local_cleanup_error)?;
                            if !meta.is_dir() || meta.dev() != *device || meta.ino() != *inode {
                                return Err(config_error(
                                    "local cleanup directory identity changed",
                                ));
                            }
                            handle.sync_all().map_err(local_cleanup_error)?;
                        }
                        if inspect_local_cleanup_path(&placement, path, true)? != directories {
                            return Err(config_error("local cleanup directory chain changed"));
                        }
                    }
                }
                runtime.local_storage_placement()?;
                Ok(())
            })
            .await
            .map_err(|source| object_store::Error::Generic {
                store: "LocalFileSystem",
                source: Box::new(source),
            })?
        }
        #[cfg(not(unix))]
        {
            let _ = (paths, require_absence);
            Err(config_error(
                "native local cleanup durability requires Unix",
            ))
        }
    }

    /// Formats a direct URL for an owner-approved object, if a delivery
    /// base is explicitly configured. This is not an authorization check:
    /// the owner and the serving origin must independently enforce access.
    /// Staging and noncanonical paths have no direct public URL.
    pub fn public_url(&self, path: &object_store::path::Path) -> Option<String> {
        let key = path.as_ref();
        let mut segments = key.split('/');
        let namespace = segments.next()?;
        if !safe_url_segment(namespace)
            || segments.next() != Some("objects")
            || segments.clone().count() < 2
            || !segments.all(safe_url_segment)
        {
            return None;
        }
        self.public_base_url
            .as_ref()
            .map(|base| format!("{base}/{key}"))
    }

    /// Builds backend-compatible write metadata without wrapping the object operation.
    ///
    /// `LocalFileSystem` rejects custom attributes, while S3 persists the content type.
    pub fn put_options(&self, content_type: impl Into<String>) -> object_store::PutOptions {
        if self.kind == StorageKind::Local {
            return object_store::PutOptions::default();
        }
        let mut attributes = object_store::Attributes::new();
        attributes.insert(
            object_store::Attribute::ContentType,
            object_store::AttributeValue::from(content_type.into()),
        );
        object_store::PutOptions {
            attributes,
            ..Default::default()
        }
    }

    pub async fn signed_download_url(
        &self,
        path: &object_store::path::Path,
        expires_in: std::time::Duration,
    ) -> object_store::Result<Option<String>> {
        validate_signing_request(path, expires_in)?;
        let Some(signer) = &self.signer else {
            return Ok(None);
        };
        signer
            .signed_url(reqwest::Method::GET, path, expires_in)
            .await
            .map(|url| Some(url.to_string()))
    }

    pub async fn signed_upload_url(
        &self,
        path: &object_store::path::Path,
        expires_in: std::time::Duration,
    ) -> object_store::Result<Option<String>> {
        validate_signing_request(path, expires_in)?;
        let Some(signer) = &self.signer else {
            return Ok(None);
        };
        signer
            .signed_url(reqwest::Method::PUT, path, expires_in)
            .await
            .map(|url| Some(url.to_string()))
    }
}

#[cfg(unix)]
fn local_cleanup_error(source: std::io::Error) -> object_store::Error {
    object_store::Error::Generic {
        store: "LocalFileSystem",
        source: Box::new(source),
    }
}

#[cfg(unix)]
fn read_local_placement(root: &std::path::Path) -> object_store::Result<LocalStoragePlacement> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(root).map_err(local_cleanup_error)?;
    validate_local_root_metadata(&meta)?;
    if std::fs::canonicalize(root).map_err(local_cleanup_error)? != root {
        return Err(config_error(
            "native local storage root is no longer canonical",
        ));
    }
    Ok(LocalStoragePlacement {
        canonical_root: root.to_path_buf(),
        device: meta.dev(),
        inode: meta.ino(),
    })
}

#[cfg(unix)]
fn inspect_local_cleanup_path(
    placement: &LocalStoragePlacement,
    path: &object_store::path::Path,
    require_absence: bool,
) -> object_store::Result<Vec<(PathBuf, u64, u64)>> {
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    let segments: Vec<_> = path.as_ref().split('/').collect();
    // Native path mapping is only asserted for this canonical ASCII subset.
    if segments.is_empty() || !segments.iter().all(|segment| safe_url_segment(segment)) {
        return Err(config_error(
            "local cleanup requires canonical ASCII path segments",
        ));
    }
    if read_local_placement(&placement.canonical_root)? != *placement {
        return Err(config_error("native local storage root identity changed"));
    }
    let mut current = placement.canonical_root.clone();
    let mut directories = vec![(current.clone(), placement.device, placement.inode)];
    for (index, segment) in segments.iter().enumerate() {
        current.push(segment);
        let metadata = match fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(directories),
            Err(error) => return Err(local_cleanup_error(error)),
        };
        if metadata.dev() != placement.device || metadata.file_type().is_symlink() {
            return Err(config_error("local cleanup path crosses a device or link"));
        }
        if index + 1 == segments.len() {
            if require_absence || !metadata.is_file() || metadata.nlink() != 1 {
                return Err(config_error(
                    "local cleanup path is not an absent or single-link regular object",
                ));
            }
        } else {
            if !metadata.is_dir() {
                return Err(config_error("local cleanup ancestor is not a directory"));
            }
            if metadata.permissions().mode() & 0o022 != 0 {
                return Err(config_error(
                    "local cleanup ancestor must not be group- or world-writable",
                ));
            }
            directories.push((current.clone(), metadata.dev(), metadata.ino()));
        }
    }
    Ok(directories)
}

fn validate_signing_request(
    path: &object_store::path::Path,
    expires_in: std::time::Duration,
) -> object_store::Result<()> {
    if path.as_ref().is_empty() {
        return Err(config_error("signed URL requires a non-empty object key"));
    }
    // S3 SigV4 uses integer seconds and has a seven-day upper bound.
    if expires_in < std::time::Duration::from_secs(1)
        || expires_in > std::time::Duration::from_secs(7 * 24 * 60 * 60)
    {
        return Err(config_error(
            "signed URL validity must be between one second and seven days",
        ));
    }
    Ok(())
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn config_error(message: &'static str) -> object_store::Error {
    object_store::Error::Generic {
        store: "StorageRuntime",
        source: Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            message,
        )),
    }
}

fn safe_url_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~'))
}

fn normalize_public_base_url(value: Option<&str>) -> object_store::Result<Option<String>> {
    let Some(value) = non_empty(value) else {
        return Ok(None);
    };
    let invalid = || {
        config_error(
            "public storage base must be an HTTP(S) URL or a root-relative path without credentials, query or fragment",
        )
    };
    if value
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
        || value.contains(['\\', '?', '#'])
    {
        return Err(invalid());
    }
    let path = if let Some(path) = value.strip_prefix('/') {
        // Remove exactly the root separator; an additional separator is
        // an empty path segment, not a different spelling of the same base.
        path
    } else {
        let authority_and_path = value
            .strip_prefix("https://")
            .or_else(|| value.strip_prefix("http://"))
            .ok_or_else(invalid)?;
        let (authority, path) = authority_and_path
            .split_once('/')
            .unwrap_or((authority_and_path, ""));
        let parsed = reqwest::Url::parse(value).map_err(|_| invalid())?;
        if authority.is_empty()
            || authority.contains('@')
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(invalid());
        }
        path
    };
    if path.starts_with('/') || path.contains("//") {
        return Err(invalid());
    }
    let path = path.trim_end_matches('/');
    if !path.is_empty() && !path.split('/').all(safe_url_segment) {
        return Err(invalid());
    }
    Ok(Some(value.trim_end_matches('/').to_string()))
}

// The native LocalFileSystem follows descendant symlinks. This is a
// bootstrap check of the configured root, NOT a per-operation confinement
// mechanism. The host must protect its entire tree and ancestors.
fn prepare_local_root(base_dir: &std::path::Path, fsync: bool) -> object_store::Result<PathBuf> {
    use std::fs;
    // Strip trailing separators / dot components so lstat examines the
    // configured final entry instead of following a directory symlink.
    let base_dir: PathBuf = base_dir.components().collect();
    let io_error = |source: std::io::Error| object_store::Error::Generic {
        store: "LocalFileSystem",
        source: Box::new(source),
    };
    #[cfg(not(unix))]
    let _ = fsync;
    match fs::symlink_metadata(&base_dir) {
        Ok(metadata) => validate_local_root_metadata(&metadata)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&base_dir).map_err(io_error)?;
        }
        Err(error) => return Err(io_error(error)),
    }
    validate_local_root_metadata(&fs::symlink_metadata(&base_dir).map_err(io_error)?)?;
    let canonical = fs::canonicalize(&base_dir).map_err(io_error)?;
    if canonical.parent().is_none() {
        return Err(config_error("local storage must not use a filesystem root"));
    }
    // Repeat the complete same-device chain even when mkdir succeeded on
    // an earlier failed startup. Existing directories are not proof that
    // their parent entries were synced before a crash.
    #[cfg(unix)]
    if fsync {
        sync_local_root_chain(&canonical, |_, directory| directory.sync_all()).map_err(io_error)?;
    }
    Ok(canonical)
}

#[cfg(unix)]
fn sync_local_root_chain(
    canonical: &std::path::Path,
    mut sync: impl FnMut(&std::path::Path, &std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::{fs, os::unix::fs::MetadataExt};

    let device = fs::metadata(canonical)?.dev();
    for path in canonical.ancestors() {
        // The mount topology is host-owned. Do not sync unrelated ancestor
        // filesystems; include the root of this device when it is reachable.
        if fs::metadata(path)?.dev() != device {
            break;
        }
        let directory = fs::File::open(path)?;
        let metadata = directory.metadata()?;
        if !metadata.is_dir() || metadata.dev() != device {
            return Err(std::io::Error::other(
                "local storage ancestor changed during initialization",
            ));
        }
        sync(path, &directory)?;
    }
    Ok(())
}

fn validate_local_root_metadata(metadata: &std::fs::Metadata) -> object_store::Result<()> {
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(config_error(
            "local storage root must be a real directory, not a symlink",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(config_error(
                "local storage root must not be a reparse point",
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err(config_error(
                "local storage root must not be group- or world-writable",
            ));
        }
    }
    Ok(())
}

fn validate_local_config(
    config: &LocalStorageConfig,
) -> object_store::Result<(PathBuf, Option<String>)> {
    if config.base_dir.trim().is_empty() {
        return Err(config_error(
            "local storage base directory must not be empty",
        ));
    }
    Ok((
        PathBuf::from(&config.base_dir),
        normalize_public_base_url(Some(&config.base_url))?,
    ))
}

#[cfg(feature = "s3")]
fn validate_s3_config(config: &S3StorageConfig) -> object_store::Result<()> {
    if config.bucket.trim().is_empty() {
        return Err(config_error("S3 bucket must not be empty"));
    }
    for value in [
        config.access_key_id.as_deref(),
        config.secret_access_key.as_deref(),
        config.session_token.as_deref(),
    ] {
        if value.is_some_and(|value| value.trim().is_empty()) {
            return Err(config_error("explicit S3 credentials must not be empty"));
        }
    }
    if config.access_key_id.is_some() != config.secret_access_key.is_some()
        || (config.session_token.is_some() && config.access_key_id.is_none())
    {
        return Err(config_error(
            "explicit S3 credentials require an access key and secret key together",
        ));
    }
    if config
        .endpoint_url
        .as_ref()
        .is_some_and(|value| value.trim().is_empty())
    {
        return Err(config_error("explicit S3 endpoint must not be empty"));
    }
    Ok(())
}

#[cfg(feature = "s3")]
fn configure_s3_builder(
    builder: object_store::aws::AmazonS3Builder,
    config: &S3StorageConfig,
) -> object_store::Result<object_store::aws::AmazonS3Builder> {
    use object_store::{
        StaticCredentialProvider,
        aws::{AmazonS3ConfigKey, AwsCredential},
    };

    validate_s3_config(config)?;
    let mut builder = builder
        .with_bucket_name(config.bucket.trim())
        .with_allow_http(config.allow_http)
        .with_virtual_hosted_style_request(config.virtual_hosted_style_request);
    if let Some(region) = non_empty(config.region.as_deref()) {
        builder = builder.with_region(region);
    }
    if let Some(endpoint) = non_empty(config.endpoint_url.as_deref()) {
        // object_store gives S3Endpoint precedence over Endpoint. Set the
        // effective higher-priority value, not just the generic endpoint.
        builder = builder.with_config(AmazonS3ConfigKey::S3Endpoint, endpoint);
    }
    if let Some(endpoint) = builder
        .get_config_value(&AmazonS3ConfigKey::S3Endpoint)
        .or_else(|| builder.get_config_value(&AmazonS3ConfigKey::Endpoint))
    {
        validate_s3_endpoint(&endpoint, config.allow_http)?;
    }
    if let (Some(key_id), Some(secret_key)) = (
        non_empty(config.access_key_id.as_deref()),
        non_empty(config.secret_access_key.as_deref()),
    ) {
        // An explicit credential tuple is indivisible. In particular, never
        // inherit an unrelated AWS_SESSION_TOKEN for explicit long-lived keys.
        builder =
            builder.with_credentials(Arc::new(StaticCredentialProvider::new(AwsCredential {
                key_id: key_id.to_owned(),
                secret_key: secret_key.to_owned(),
                token: non_empty(config.session_token.as_deref()).map(str::to_owned),
            })));
    }
    Ok(builder)
}

#[cfg(feature = "s3")]
fn validate_s3_endpoint(endpoint: &str, allow_http: bool) -> object_store::Result<()> {
    let parsed =
        reqwest::Url::parse(endpoint).map_err(|_| config_error("invalid S3 endpoint URL"))?;
    if endpoint
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
        || endpoint.contains('\\')
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !(parsed.scheme() == "https" || (allow_http && parsed.scheme() == "http"))
    {
        return Err(config_error(
            "S3 endpoint requires HTTP(S) without credentials, query or fragment; HTTP requires allow_http",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StorageDriver {
    #[default]
    Local,
    #[cfg(feature = "s3")]
    S3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageKind {
    Local,
    S3,
}

impl StorageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::S3 => "s3",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    #[serde(default)]
    pub driver: StorageDriver,
    #[serde(default)]
    pub local: LocalStorageConfig,
    #[cfg(feature = "s3")]
    #[serde(default)]
    pub s3: S3StorageConfig,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            driver: StorageDriver::Local,
            local: LocalStorageConfig::default(),
            #[cfg(feature = "s3")]
            s3: S3StorageConfig::default(),
        }
    }
}

impl StorageConfig {
    /// Binds the local adapter to a host-owned physical root.
    ///
    /// Object keys remain portable and content-addressed; this path is only
    /// local placement evidence and is ignored by external storage drivers.
    pub fn bind_local_base_dir(&mut self, base_dir: impl AsRef<std::path::Path>) {
        if self.driver == StorageDriver::Local {
            self.local.base_dir = base_dir.as_ref().display().to_string();
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LocalStorageConfig {
    pub base_dir: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub fsync: bool,
}

impl std::fmt::Debug for LocalStorageConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LocalStorageConfig")
            .field("base_dir", &self.base_dir)
            .field("base_url_configured", &!self.base_url.trim().is_empty())
            .field("fsync", &self.fsync)
            .finish()
    }
}

impl Default for LocalStorageConfig {
    fn default() -> Self {
        Self {
            base_dir: "storage".to_string(),
            base_url: String::new(),
            fsync: false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct S3StorageConfig {
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub endpoint_url: Option<String>,
    #[serde(default)]
    pub access_key_id: Option<String>,
    #[serde(default)]
    pub secret_access_key: Option<String>,
    #[serde(default)]
    pub session_token: Option<String>,
    #[serde(default)]
    pub public_base_url: Option<String>,
    #[serde(default)]
    pub allow_http: bool,
    #[serde(default)]
    pub virtual_hosted_style_request: bool,
}

impl std::fmt::Debug for S3StorageConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("S3StorageConfig")
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("endpoint_url_configured", &self.endpoint_url.is_some())
            .field("access_key_id_configured", &self.access_key_id.is_some())
            .field(
                "secret_access_key_configured",
                &self.secret_access_key.is_some(),
            )
            .field("session_token_configured", &self.session_token.is_some())
            .field(
                "public_base_url_configured",
                &self.public_base_url.is_some(),
            )
            .field("allow_http", &self.allow_http)
            .field(
                "virtual_hosted_style_request",
                &self.virtual_hosted_style_request,
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::S3StorageConfig;

    #[cfg(unix)]
    #[test]
    fn local_root_sync_retries_existing_directory_chain_after_failure() {
        let temporary = tempfile::tempdir().unwrap();
        let parent = temporary.path().join("new");
        let root = parent.join("storage");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let parent = parent.canonicalize().unwrap();
        let mut first = Vec::new();
        let error = super::sync_local_root_chain(&root, |path, _| {
            first.push(path.to_path_buf());
            if path == parent.as_path() {
                return Err(std::io::Error::other("injected ancestor sync failure"));
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Other);
        assert_eq!(first, vec![root.clone(), parent.clone()]);
        let mut retry = Vec::new();
        super::sync_local_root_chain(&root, |path, _| {
            retry.push(path.to_path_buf());
            Ok(())
        })
        .unwrap();
        assert!(retry.starts_with(&first));
        assert!(retry.contains(&temporary.path().canonicalize().unwrap()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cleanup_checks_native_placement_and_syncs_surviving_directories() {
        use object_store::{ObjectStoreExt, path::Path};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("storage");
        let mut runtime = super::StorageRuntime::local(&super::LocalStorageConfig {
            base_dir: root.display().to_string(),
            ..Default::default()
        })
        .unwrap();
        let key = Path::from("module/objects/tenant/key.restore");
        let paths = [key.clone()];
        runtime
            .objects
            .put(&key, bytes::Bytes::from_static(b"bytes").into())
            .await
            .unwrap();
        runtime.inspect_local_cleanup_paths(&paths).await.unwrap();
        assert!(runtime.sync_local_cleanup_absence(&paths).await.is_err());
        runtime.objects.delete(&key).await.unwrap();
        runtime.sync_local_cleanup_absence(&paths).await.unwrap();
        // The clone is valid; replacing the public object handle is not.
        runtime
            .clone()
            .sync_local_cleanup_absence(&paths)
            .await
            .unwrap();
        let original = runtime.objects.clone();
        runtime.objects = super::StorageRuntime::in_memory().objects;
        assert!(runtime.sync_local_cleanup_absence(&paths).await.is_err());
        runtime.objects = original;
        runtime.kind = super::StorageKind::S3;
        assert!(runtime.verify_original_backend().is_err());
        runtime.kind = super::StorageKind::Local;
        std::fs::rename(&root, temp.path().join("old")).unwrap();
        std::fs::create_dir(&root).unwrap();
        assert!(runtime.inspect_local_cleanup_paths(&paths).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cleanup_rejects_descendant_symlinks_and_hardlinks_before_io() {
        use object_store::path::Path;
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("storage");
        let runtime = super::StorageRuntime::local(&super::LocalStorageConfig {
            base_dir: root.display().to_string(),
            ..Default::default()
        })
        .unwrap();
        let outside = temp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("key"), b"do not touch").unwrap();
        symlink(&outside, root.join("alias")).unwrap();
        assert!(
            runtime
                .inspect_local_cleanup_paths(&[Path::from("alias/key")])
                .await
                .is_err()
        );
        std::fs::hard_link(outside.join("key"), root.join("hardlink")).unwrap();
        assert!(
            runtime
                .inspect_local_cleanup_paths(&[Path::from("hardlink")])
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(outside.join("key")).unwrap(), b"do not touch");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cleanup_rejects_writable_descendant_even_for_absent_object() {
        use object_store::path::Path;
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("storage");
        let runtime = super::StorageRuntime::local(&super::LocalStorageConfig {
            base_dir: root.display().to_string(),
            ..Default::default()
        })
        .unwrap();
        let directory = root.join("shared");
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::fs::write(directory.join("present.bin"), b"unchanged").unwrap();
        let present = Path::from("shared/present.bin");
        let absent = Path::from("shared/absent.bin");
        assert!(
            runtime
                .inspect_local_cleanup_paths(std::slice::from_ref(&present))
                .await
                .is_err()
        );
        assert!(
            runtime
                .inspect_local_cleanup_paths(std::slice::from_ref(&absent))
                .await
                .is_err()
        );
        assert!(
            runtime
                .sync_local_cleanup_absence(std::slice::from_ref(&absent))
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read(directory.join("present.bin")).unwrap(),
            b"unchanged"
        );
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
        runtime
            .inspect_local_cleanup_paths(&[present])
            .await
            .unwrap();
        runtime.sync_local_cleanup_absence(&[absent]).await.unwrap();
    }

    #[cfg(feature = "s3")]
    #[tokio::test]
    async fn explicit_s3_credentials_and_endpoint_override_ambient_values() {
        use object_store::aws::{AmazonS3Builder, AmazonS3ConfigKey};
        let ambient = || {
            AmazonS3Builder::new()
                .with_config(AmazonS3ConfigKey::S3Endpoint, "https://ambient.example")
                .with_endpoint("https://generic.example")
                .with_access_key_id("ambient-id")
                .with_secret_access_key("ambient-secret")
                .with_token("ambient-token")
        };
        for token in [None, Some("explicit-token".to_string())] {
            let config = S3StorageConfig {
                bucket: "assets".into(),
                endpoint_url: Some("https://explicit.example".into()),
                access_key_id: Some("explicit-id".into()),
                secret_access_key: Some("explicit-secret".into()),
                session_token: token.clone(),
                ..Default::default()
            };
            let builder = super::configure_s3_builder(ambient(), &config).unwrap();
            assert_eq!(
                builder
                    .get_config_value(&AmazonS3ConfigKey::S3Endpoint)
                    .as_deref(),
                Some("https://explicit.example")
            );
            let store = builder.build().unwrap();
            let credential = store.credentials().get_credential().await.unwrap();
            assert_eq!(credential.key_id, "explicit-id");
            assert_eq!(credential.secret_key, "explicit-secret");
            assert_eq!(credential.token, token);
        }
        let config = S3StorageConfig {
            bucket: "assets".into(),
            ..Default::default()
        };
        let store = super::configure_s3_builder(ambient(), &config)
            .unwrap()
            .build()
            .unwrap();
        let credential = store.credentials().get_credential().await.unwrap();
        assert_eq!(credential.key_id, "ambient-id");
        assert_eq!(credential.token.as_deref(), Some("ambient-token"));
    }

    #[cfg(feature = "s3")]
    #[test]
    fn inherited_s3_endpoint_is_validated_before_build() {
        use object_store::aws::{AmazonS3Builder, AmazonS3ConfigKey};
        let config = S3StorageConfig {
            bucket: "assets".into(),
            ..Default::default()
        };
        for endpoint in [
            "",
            "http://localhost:9000",
            "https://user:secret@host",
            "https://host?token=secret",
        ] {
            for key in [AmazonS3ConfigKey::Endpoint, AmazonS3ConfigKey::S3Endpoint] {
                let builder = AmazonS3Builder::new().with_config(key, endpoint);
                assert!(super::configure_s3_builder(builder, &config).is_err());
            }
        }
        // The effective endpoint is validated, not an overridden lower-priority one.
        let builder = AmazonS3Builder::new()
            .with_endpoint("http://unused.example")
            .with_config(AmazonS3ConfigKey::S3Endpoint, "https://effective.example");
        assert!(super::configure_s3_builder(builder, &config).is_ok());
    }

    #[test]
    fn s3_debug_redacts_credential_bearing_urls_and_keys() {
        let config = S3StorageConfig {
            bucket: "assets".to_string(),
            endpoint_url: Some("https://endpoint-user:endpoint-password@s3.example".to_string()),
            access_key_id: Some("access-key-secret".to_string()),
            secret_access_key: Some("secret-access-key-secret".to_string()),
            session_token: Some("session-token-secret".to_string()),
            public_base_url: Some("https://cdn.example/path?token=public-url-secret".to_string()),
            ..Default::default()
        };

        let debug = format!("{config:?}");
        for secret in [
            "endpoint-user",
            "endpoint-password",
            "access-key-secret",
            "secret-access-key-secret",
            "session-token-secret",
            "public-url-secret",
        ] {
            assert!(
                !debug.contains(secret),
                "Debug output leaked {secret}: {debug}"
            );
        }
    }
}
