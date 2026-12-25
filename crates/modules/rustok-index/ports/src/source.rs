use std::{collections::BTreeSet, num::NonZeroU64};

use async_trait::async_trait;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::Value as JsonValue;
use thiserror::Error;
use uuid::Uuid;

use crate::{EntityKey, IndexMutation, LocaleKey, SchemaIdentity, SchemaRef};

const MAX_CURSOR_BYTES: usize = 8 * 1024;
const MAX_SCAN_BATCH_SIZE: usize = 1_000;
const MAX_LOAD_KEYS: usize = 256;
const MAX_FAILURE_CODE_BYTES: usize = 128;

/// Opaque, source-owned continuation state with a stable JSON persistence boundary.
///
/// Construction and deserialization both reject JSON null and encoded values above
/// 8 KiB so a durable worker cannot bypass the bound by restoring a checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSourceCursor(JsonValue);

impl Serialize for IndexSourceCursor {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if serializer.is_human_readable() {
            self.0.serialize(serializer)
        } else {
            let json_str = serde_json::to_string(&self.0).map_err(serde::ser::Error::custom)?;
            json_str.serialize(serializer)
        }
    }
}

impl IndexSourceCursor {
    pub fn new(value: JsonValue) -> Result<Self, IndexSourceError> {
        if value.is_null() {
            return Err(IndexSourceError::NullCursor);
        }
        let encoded =
            serde_json::to_vec(&value).map_err(|_| IndexSourceError::CursorSerializationFailed)?;
        if encoded.len() > MAX_CURSOR_BYTES {
            return Err(IndexSourceError::CursorTooLarge {
                actual: encoded.len(),
                max: MAX_CURSOR_BYTES,
            });
        }
        Ok(Self(value))
    }

    pub fn value(&self) -> &JsonValue {
        &self.0
    }

    pub fn into_value(self) -> JsonValue {
        self.0
    }
}

impl<'de> Deserialize<'de> for IndexSourceCursor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = if deserializer.is_human_readable() {
            JsonValue::deserialize(deserializer)?
        } else {
            let json_str = String::deserialize(deserializer)?;
            serde_json::from_str(&json_str).map_err(serde::de::Error::custom)?
        };
        Self::new(value).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSourceScanRequest {
    tenant_id: Uuid,
    schema: SchemaRef,
    locale: Option<LocaleKey>,
    cursor: Option<IndexSourceCursor>,
    limit: usize,
}

impl IndexSourceScanRequest {
    /// Construct the existing schema-wide scan request.
    pub fn new(
        tenant_id: Uuid,
        schema: SchemaRef,
        cursor: Option<IndexSourceCursor>,
        limit: usize,
    ) -> Result<Self, IndexSourceError> {
        Self::new_scoped(tenant_id, schema, None, cursor, limit)
    }

    /// Construct an exact-locale scan request.
    ///
    /// The caller owns schema `LocaleMode` admission. Once this request reaches a source, the
    /// returned page is fail-closed: every mutation must carry exactly this canonical locale.
    pub fn for_locale(
        tenant_id: Uuid,
        schema: SchemaRef,
        locale: LocaleKey,
        cursor: Option<IndexSourceCursor>,
        limit: usize,
    ) -> Result<Self, IndexSourceError> {
        Self::new_scoped(tenant_id, schema, Some(locale), cursor, limit)
    }

    fn new_scoped(
        tenant_id: Uuid,
        schema: SchemaRef,
        locale: Option<LocaleKey>,
        cursor: Option<IndexSourceCursor>,
        limit: usize,
    ) -> Result<Self, IndexSourceError> {
        if tenant_id.is_nil() {
            return Err(IndexSourceError::NilTenantId);
        }
        if !(1..=MAX_SCAN_BATCH_SIZE).contains(&limit) {
            return Err(IndexSourceError::InvalidScanLimit {
                actual: limit,
                max: MAX_SCAN_BATCH_SIZE,
            });
        }
        Ok(Self {
            tenant_id,
            schema,
            locale,
            cursor,
            limit,
        })
    }

    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn locale(&self) -> Option<&LocaleKey> {
        self.locale.as_ref()
    }

    pub fn cursor(&self) -> Option<&IndexSourceCursor> {
        self.cursor.as_ref()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSourceLoadRequest {
    tenant_id: Uuid,
    schema: SchemaRef,
    keys: Vec<EntityKey>,
}

impl IndexSourceLoadRequest {
    pub fn new(keys: Vec<EntityKey>) -> Result<Self, IndexSourceError> {
        let Some(first) = keys.first() else {
            return Err(IndexSourceError::EmptyLoadKeys);
        };
        if keys.len() > MAX_LOAD_KEYS {
            return Err(IndexSourceError::TooManyLoadKeys {
                actual: keys.len(),
                max: MAX_LOAD_KEYS,
            });
        }
        if first.tenant_id.is_nil() {
            return Err(IndexSourceError::NilTenantId);
        }

        let tenant_id = first.tenant_id;
        let schema = first.schema.clone();
        let mut unique = BTreeSet::new();
        for (position, key) in keys.iter().enumerate() {
            // INVARIANT: batch load request validation enforces homogeneous tenant and schema scope before query execution.
            if key.tenant_id != tenant_id || key.schema != schema {
                return Err(IndexSourceError::MixedLoadScope { position });
            }
            if key.entity_id.is_nil() {
                return Err(IndexSourceError::NilLoadEntityId { position });
            }
            if !unique.insert(key.clone()) {
                return Err(IndexSourceError::DuplicateLoadKey { position });
            }
        }

        Ok(Self {
            tenant_id,
            schema,
            keys,
        })
    }

    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn keys(&self) -> &[EntityKey] {
        &self.keys
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSourcePage {
    mutations: Vec<IndexMutation>,
    next_cursor: Option<IndexSourceCursor>,
}

impl IndexSourcePage {
    pub fn new(
        request: &IndexSourceScanRequest,
        mutations: Vec<IndexMutation>,
        next_cursor: Option<IndexSourceCursor>,
    ) -> Result<Self, IndexSourceError> {
        let page = Self {
            mutations,
            next_cursor,
        };
        page.validate_for(request)?;
        Ok(page)
    }

    /// Revalidate this page against the request that the host actually dispatched.
    pub fn validate_for(&self, request: &IndexSourceScanRequest) -> Result<(), IndexSourceError> {
        validate_scan_page(request, self)
    }

    pub fn mutations(&self) -> &[IndexMutation] {
        &self.mutations
    }

    pub fn next_cursor(&self) -> Option<&IndexSourceCursor> {
        self.next_cursor.as_ref()
    }

    pub fn is_complete(&self) -> bool {
        self.next_cursor.is_none()
    }

    pub fn into_parts(self) -> (Vec<IndexMutation>, Option<IndexSourceCursor>) {
        (self.mutations, self.next_cursor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSourceLoadBatch {
    mutations: Vec<IndexMutation>,
    owner_revisions: Option<Vec<NonZeroU64>>,
}

impl IndexSourceLoadBatch {
    pub fn new(
        request: &IndexSourceLoadRequest,
        mutations: Vec<IndexMutation>,
    ) -> Result<Self, IndexSourceError> {
        let batch = Self {
            mutations,
            owner_revisions: None,
        };
        batch.validate_for(request)?;
        Ok(batch)
    }

    /// Bind each mutation to the owner revision checked by its refresh events.
    /// Use this when the materialized projection has its own mutation clock.
    pub fn with_owner_revisions(
        request: &IndexSourceLoadRequest,
        entries: Vec<(IndexMutation, NonZeroU64)>,
    ) -> Result<Self, IndexSourceError> {
        let (mutations, owner_revisions) = entries.into_iter().unzip();
        let batch = Self {
            mutations,
            owner_revisions: Some(owner_revisions),
        };
        batch.validate_for(request)?;
        Ok(batch)
    }

    /// Revalidate this batch against the request that the host actually dispatched.
    pub fn validate_for(&self, request: &IndexSourceLoadRequest) -> Result<(), IndexSourceError> {
        validate_load_batch(request, self)
    }

    /// The owner revision observed for this mutation, or its source version
    /// when the source does not use a distinct projection clock.
    pub fn refresh_revision_at(&self, position: usize) -> Option<u64> {
        self.mutations.get(position).map(|mutation| {
            self.owner_revisions.as_ref().map_or_else(
                || mutation.source_version(),
                |revisions| revisions[position].get(),
            )
        })
    }

    pub fn mutations(&self) -> &[IndexMutation] {
        &self.mutations
    }

    pub fn into_mutations(self) -> Vec<IndexMutation> {
        self.mutations
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexSourceFailureKind {
    Retryable,
    Permanent,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("Index source reported a {kind:?} failure ({code})")]
pub struct IndexSourceFailure {
    kind: IndexSourceFailureKind,
    code: String,
}

impl IndexSourceFailure {
    pub const INTERNAL_ERROR: &'static str = "internal_error";

    pub fn retryable(code: impl Into<String>) -> Result<Self, IndexSourceError> {
        Self::new(IndexSourceFailureKind::Retryable, code)
    }

    pub fn permanent(code: impl Into<String>) -> Result<Self, IndexSourceError> {
        Self::new(IndexSourceFailureKind::Permanent, code)
    }

    pub fn retryable_internal_error() -> Self {
        Self {
            kind: IndexSourceFailureKind::Retryable,
            code: Self::INTERNAL_ERROR.to_string(),
        }
    }

    pub fn permanent_internal_error() -> Self {
        Self {
            kind: IndexSourceFailureKind::Permanent,
            code: Self::INTERNAL_ERROR.to_string(),
        }
    }

    fn new(
        kind: IndexSourceFailureKind,
        code: impl Into<String>,
    ) -> Result<Self, IndexSourceError> {
        let code = code.into();
        if !valid_machine_name(&code, MAX_FAILURE_CODE_BYTES) {
            return Err(IndexSourceError::InvalidFailureCode(code));
        }
        Ok(Self { kind, code })
    }

    pub fn kind(&self) -> IndexSourceFailureKind {
        self.kind
    }

    pub fn is_retryable(&self) -> bool {
        self.kind == IndexSourceFailureKind::Retryable
    }

    pub fn code(&self) -> &str {
        &self.code
    }
}

#[async_trait]
pub trait IndexSource: Send + Sync {
    async fn scan(
        &self,
        request: IndexSourceScanRequest,
    ) -> Result<IndexSourcePage, IndexSourceFailure>;

    async fn load(
        &self,
        request: IndexSourceLoadRequest,
    ) -> Result<IndexSourceLoadBatch, IndexSourceFailure>;
}

#[async_trait]
impl IndexSource for std::sync::Arc<dyn IndexSource> {
    async fn scan(
        &self,
        request: IndexSourceScanRequest,
    ) -> Result<IndexSourcePage, IndexSourceFailure> {
        self.as_ref().scan(request).await
    }

    async fn load(
        &self,
        request: IndexSourceLoadRequest,
    ) -> Result<IndexSourceLoadBatch, IndexSourceFailure> {
        self.as_ref().load(request).await
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IndexSourceError {
    #[error("Index source owner module is invalid: {0}")]
    InvalidOwnerModule(String),
    #[error("Index source name is invalid: {0}")]
    InvalidSourceName(String),
    #[error("Index source failure code is invalid: {0}")]
    InvalidFailureCode(String),
    #[error("Index source {0} declares no schemas")]
    EmptySchemaSet(String),
    #[error("Index source name is already registered: {0}")]
    DuplicateSourceName(String),
    #[error("Index source {source_name} declares schema {schema} more than once")]
    DuplicateSchemaDeclaration {
        source_name: String,
        schema: SchemaRef,
    },
    #[error(
        "Index schema {schema} has multiple replay sources: existing={existing_source}, incoming={incoming_source}"
    )]
    SchemaSourceConflict {
        schema: SchemaRef,
        existing_source: String,
        incoming_source: String,
    },
    #[error(
        "Index schema identity {identity} changes replay source: existing={existing_owner}/{existing_source}, incoming={incoming_owner}/{incoming_source}"
    )]
    SchemaIdentitySourceConflict {
        identity: SchemaIdentity,
        existing_owner: String,
        existing_source: String,
        incoming_owner: String,
        incoming_source: String,
    },
    #[error("Index source catalog exists without an Index schema source catalog")]
    MissingSchemaCatalog,
    #[error("Index source {source_name} declares unpublished schema {schema}")]
    UnpublishedSourceSchema {
        source_name: String,
        schema: SchemaRef,
    },
    #[error(
        "Index source {source_name} owner does not match schema {schema}: schema={schema_owner}, source={source_owner}"
    )]
    SourceSchemaOwnerMismatch {
        source_name: String,
        schema: SchemaRef,
        schema_owner: String,
        source_owner: String,
    },
    #[error("Index source cursor cannot be JSON null")]
    NullCursor,
    #[error("Index source cursor serialization failed")]
    CursorSerializationFailed,
    #[error("Index source cursor is too large: actual={actual}, max={max}")]
    CursorTooLarge { actual: usize, max: usize },
    #[error("Index source request tenant cannot be nil")]
    NilTenantId,
    #[error("Index source targeted load key at position {position} has a nil entity id")]
    NilLoadEntityId { position: usize },
    #[error("Index source scan limit is invalid: actual={actual}, max={max}")]
    InvalidScanLimit { actual: usize, max: usize },
    #[error("Index source targeted load requires at least one entity key")]
    EmptyLoadKeys,
    #[error("Index source targeted load has too many keys: actual={actual}, max={max}")]
    TooManyLoadKeys { actual: usize, max: usize },
    #[error("Index source targeted load key at position {position} has another tenant or schema")]
    MixedLoadScope { position: usize },
    #[error("Index source targeted load key at position {position} is duplicated")]
    DuplicateLoadKey { position: usize },
    #[error("No Index source owns schema {0}")]
    UnknownSchemaSource(SchemaRef),
    #[error("Index source scan batch exceeds its request: actual={actual}, max={max}")]
    ScanBatchTooLarge { actual: usize, max: usize },
    #[error(
        "Index source scan mutation at position {position} escapes the requested tenant/schema"
    )]
    ScanMutationScopeMismatch { position: usize },
    #[error("Index source scan mutation at position {position} escapes the requested locale")]
    ScanMutationLocaleMismatch { position: usize },
    #[error("Index source scan mutation at position {position} duplicates an entity key")]
    DuplicateScanMutationKey { position: usize },
    #[error("Index source scan returned an empty page with a continuation cursor")]
    EmptyScanContinuation,
    #[error("Index source scan continuation cursor did not advance")]
    ScanCursorDidNotAdvance,
    #[error("Index source targeted load returned too many mutations: actual={actual}, max={max}")]
    LoadBatchTooLarge { actual: usize, max: usize },
    #[error("Index source targeted load mutation at position {position} was not requested")]
    LoadMutationNotRequested { position: usize },
    #[error("Index source targeted load mutation at position {position} duplicates an entity key")]
    DuplicateLoadMutationKey { position: usize },
    #[error("Index source {source_name} failed")]
    SourceFailure {
        source_name: String,
        #[source]
        failure: IndexSourceFailure,
    },
}

fn validate_scan_page(
    request: &IndexSourceScanRequest,
    page: &IndexSourcePage,
) -> Result<(), IndexSourceError> {
    if page.mutations.len() > request.limit {
        return Err(IndexSourceError::ScanBatchTooLarge {
            actual: page.mutations.len(),
            max: request.limit,
        });
    }

    let mut keys = BTreeSet::new();
    for (position, mutation) in page.mutations.iter().enumerate() {
        let key = mutation.key();
        if key.tenant_id != request.tenant_id || key.schema != request.schema {
            return Err(IndexSourceError::ScanMutationScopeMismatch { position });
        }
        if let Some(locale) = request.locale.as_ref()
            && key.locale.as_ref() != Some(locale)
        {
            return Err(IndexSourceError::ScanMutationLocaleMismatch { position });
        }
        if !keys.insert(key.clone()) {
            return Err(IndexSourceError::DuplicateScanMutationKey { position });
        }
    }

    if let Some(next_cursor) = &page.next_cursor {
        if page.mutations.is_empty() {
            return Err(IndexSourceError::EmptyScanContinuation);
        }
        if request.cursor.as_ref() == Some(next_cursor) {
            return Err(IndexSourceError::ScanCursorDidNotAdvance);
        }
    }
    Ok(())
}

fn validate_load_batch(
    request: &IndexSourceLoadRequest,
    batch: &IndexSourceLoadBatch,
) -> Result<(), IndexSourceError> {
    if batch.mutations.len() > request.keys.len() {
        return Err(IndexSourceError::LoadBatchTooLarge {
            actual: batch.mutations.len(),
            max: request.keys.len(),
        });
    }

    let requested = request.keys.iter().cloned().collect::<BTreeSet<_>>();
    let mut returned = BTreeSet::new();
    for (position, mutation) in batch.mutations.iter().enumerate() {
        let key = mutation.key();
        if !requested.contains(key) {
            return Err(IndexSourceError::LoadMutationNotRequested { position });
        }
        if !returned.insert(key.clone()) {
            return Err(IndexSourceError::DuplicateLoadMutationKey { position });
        }
    }
    Ok(())
}

fn valid_machine_name(value: &str, max_bytes: usize) -> bool {
    valid_bounded_ascii(value, max_bytes, true)
}

fn valid_bounded_ascii(value: &str, max_bytes: usize, allow_dot: bool) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'-' | b'_')
                || (allow_dot && byte == b'.')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EntityName, ModuleName, SchemaVersion};

    fn schema_ref(version: u32) -> SchemaRef {
        SchemaRef {
            module: ModuleName::new("rustok-product").unwrap(),
            entity: EntityName::new("product").unwrap(),
            version: SchemaVersion::new(version),
        }
    }

    #[test]
    fn cursor_and_scan_limits_are_bounded() {
        assert!(IndexSourceCursor::new(JsonValue::Null).is_err());
        assert!(IndexSourceCursor::new(JsonValue::String("x".repeat(MAX_CURSOR_BYTES))).is_err());
        assert!(serde_json::from_value::<IndexSourceCursor>(JsonValue::Null).is_err());
        assert!(
            serde_json::from_value::<IndexSourceCursor>(JsonValue::String(
                "x".repeat(MAX_CURSOR_BYTES)
            ))
            .is_err()
        );
        assert!(IndexSourceScanRequest::new(Uuid::new_v4(), schema_ref(1), None, 0).is_err());
        assert!(
            IndexSourceScanRequest::new(
                Uuid::new_v4(),
                schema_ref(1),
                None,
                MAX_SCAN_BATCH_SIZE + 1,
            )
            .is_err()
        );
    }

    #[test]
    fn locale_scan_request_preserves_exact_canonical_scope() {
        let locale = LocaleKey::new("EN-us").unwrap();
        let request = IndexSourceScanRequest::for_locale(
            Uuid::new_v4(),
            schema_ref(1),
            locale.clone(),
            None,
            10,
        )
        .unwrap();

        assert_eq!(request.locale(), Some(&locale));
        assert_eq!(request.locale().unwrap().as_str(), "en-US");
    }

    #[test]
    fn targeted_load_is_one_bounded_tenant_schema_scope() {
        let tenant_id = Uuid::new_v4();
        let key = EntityKey {
            tenant_id,
            schema: schema_ref(1),
            entity_id: Uuid::new_v4(),
            locale: None,
        };
        assert!(IndexSourceLoadRequest::new(vec![key.clone()]).is_ok());
        assert!(IndexSourceLoadRequest::new(vec![key.clone(), key.clone()]).is_err());

        let mut nil_first = key.clone();
        nil_first.entity_id = Uuid::nil();
        assert!(matches!(
            IndexSourceLoadRequest::new(vec![nil_first.clone()]),
            Err(IndexSourceError::NilLoadEntityId { position: 0 })
        ));
        assert!(matches!(
            IndexSourceLoadRequest::new(vec![key.clone(), nil_first]),
            Err(IndexSourceError::NilLoadEntityId { position: 1 })
        ));
        assert!(matches!(
            IndexSourceLoadRequest::new(vec![key.clone(), key]),
            Err(IndexSourceError::DuplicateLoadKey { position: 1 })
        ));
    }
}
