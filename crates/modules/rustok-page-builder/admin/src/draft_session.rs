use crate::AdminCanvasController;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Identity a draft session is bound to (audit §2.5).
///
/// Records carry the owner that created them; `load`, `commit`, and `remove`
/// verify the caller against it, so a leaked draft token cannot be used by
/// another editor to read, overwrite, or delete someone else's unsaved work.
/// `None` means "unattributed": records written before owner binding or by
/// internal hosts without a user identity. They may only be accessed by an
/// unattributed caller. An authenticated caller cannot safely claim a legacy
/// record because its original owner is unknowable; it fails closed instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSessionOwner {
    pub tenant_id: String,
    pub user_id: String,
}

/// Hard cap on one serialized draft session record (controller + runtime
/// context). Page Builder bounds a project at 16 MiB; this leaves headroom and
/// stops a single session from exhausting memory or disk (audit §2.5).
pub const MAX_DRAFT_SESSION_RECORD_BYTES: usize = 20 * 1024 * 1024;

/// How many draft sessions one owner may keep simultaneously; the oldest
/// same-owner session is evicted first (audit §2.5).
pub const MAX_DRAFT_SESSIONS_PER_OWNER: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SsrDraftSessionSnapshot {
    pub token: String,
    pub generation: u64,
    pub controller: AdminCanvasController,
    pub runtime_context: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<DraftSessionOwner>,
}

/// Draft identity of the exact session snapshot used to render a browser canvas.
/// Hosts provide this even for a saved-page render (`session: None`), so the
/// browser cannot silently act on a different session restored from storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsrDraftRenderBinding {
    pub session: Option<(String, u64)>,
    pub document_locale_query_key: Option<&'static str>,
}

/// Current on-disk shape of a persisted draft session record.
///
/// A record written by an older build is upgraded in place on read (its missing `format` is
/// `0`) and rewritten with this value on the next commit. Format 2 introduces prepared
/// save receipts; format 3 binds Pages drafts to a document locale. Old binaries must refuse
/// these records rather than interpret them without their scope.
pub const DRAFT_SESSION_RECORD_FORMAT: u32 = 3;

/// A bounded, session-owned acknowledgement of one browser intent. The response is a compact
/// transport projection; the canonical controller remains the session's source of truth.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SsrDraftOperationReceipt {
    pub operation_id: String,
    pub request_hash: String,
    pub generation: u64,
    pub response: Value,
}

/// Result of committing an operation receipt together with its new draft generation.
#[derive(Debug, Clone, PartialEq)]
pub enum SsrDraftOperationCommit {
    Committed(SsrDraftSessionSnapshot),
    Replayed(Value),
}

/// Maximum number of distinct browser operation identities retained per draft session.
/// Receipts are never evicted silently: once this bound is reached, writes fail closed.
pub const MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION: usize = 2048;
/// Operation acknowledgements are compact projections, never full document snapshots.
pub const MAX_DRAFT_OPERATION_RECEIPT_BYTES: usize = 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersistentDraftSessionRecord {
    /// Shape of this record; absent in records written before the field existed, which is the
    /// format `0` this build still reads.
    ///
    /// Without it the store could not tell the record of another build from a damaged file: both
    /// fail to parse, and both were left in place until the file had not been written for a whole
    /// TTL, so an editor holding the token of such a session got an error for every action for up
    /// to a TTL. See [`Self::decode`].
    #[serde(default)]
    pub format: u32,
    pub token: String,
    pub generation: u64,
    pub controller: AdminCanvasController,
    pub runtime_context: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<DraftSessionOwner>,
    pub expires_at_unix_secs: u64,
    /// Format 1 introduced final receipts. Format 2 also permits a prepared-save
    /// reservation, which must not be interpreted as a final acknowledgement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operation_receipts: Vec<SsrDraftOperationReceipt>,
}

impl PersistentDraftSessionRecord {
    /// Reads a stored record, forgiving the shapes this build still understands.
    ///
    /// * A record with the current format is returned as stored.
    /// * A record without a `format` field was written before the field existed (format `0`); it
    ///   is understood and upgraded on the next write.
    /// * A record of a **newer** format is refused with [`SsrDraftSessionError::UnsupportedFormat`]
    ///   instead of a parse error: it parses cleanly, so treating it as damaged would hide the
    ///   real cause (a build ahead of this binary writing the same store) and the editor would
    ///   keep retrying a session that cannot be served.
    pub fn decode(bytes: &[u8]) -> Result<Self, SsrDraftSessionError> {
        ensure_record_size(bytes.len())?;
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| SsrDraftSessionError::Serialization(error.to_string()))?;
        let format = value.get("format").and_then(Value::as_u64).unwrap_or(0);
        if format > u64::from(DRAFT_SESSION_RECORD_FORMAT) {
            return Err(SsrDraftSessionError::UnsupportedFormat {
                found: u32::try_from(format).unwrap_or(u32::MAX),
                supported: DRAFT_SESSION_RECORD_FORMAT,
            });
        }
        let record: Self = serde_json::from_value(value)
            .map_err(|error| SsrDraftSessionError::Serialization(error.to_string()))?;
        record.validate()?;
        Ok(record)
    }

    /// Validate before both reads and writes so the store never persists a record
    /// that its own next read would reject. Legacy format 0 is accepted only
    /// without receipts and is upgraded on its next write.
    fn validate_storage_key(&self, token: &str) -> Result<(), SsrDraftSessionError> {
        FileSsrDraftSessionStore::validate_token(&self.token)?;
        if self.token != token.trim() {
            return Err(SsrDraftSessionError::Serialization(
                "draft record token does not match its storage key".to_string(),
            ));
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), SsrDraftSessionError> {
        if self.format > DRAFT_SESSION_RECORD_FORMAT {
            return Err(SsrDraftSessionError::UnsupportedFormat {
                found: self.format,
                supported: DRAFT_SESSION_RECORD_FORMAT,
            });
        }
        if self.format == 0 && !self.operation_receipts.is_empty() {
            return Err(SsrDraftSessionError::Serialization(
                "legacy draft format cannot contain operation receipts".to_string(),
            ));
        }
        if let Some(locale) = self.controller.document_locale()
            && (self.format < 3 || fly::normalize_locale_tag(locale).as_deref() != Some(locale))
        {
            return Err(SsrDraftSessionError::Serialization(
                "draft document locale is not canonical or has an unsupported record format"
                    .to_string(),
            ));
        }
        self.validate_receipt_ledger()?;
        self.validate_controller_revision()
    }

    /// The document and core revision own the working state. Persisted UI
    /// projections must agree rather than silently overriding save admission.
    fn validate_controller_revision(&self) -> Result<(), SsrDraftSessionError> {
        let editor = self.controller.editor();
        let revision = editor.revision();
        if fly::ProjectHash::try_from_document(editor.document()) != Some(revision.project_hash) {
            return Err(SsrDraftSessionError::Serialization(
                "draft document does not match its recorded project fingerprint".to_string(),
            ));
        }
        let ui = &self.controller.ui().state.dirty;
        if ui.project_hash != Some(revision.project_hash)
            || ui.command_sequence != revision.command_sequence
            || ui.dirty != revision.dirty
            || ui.save_failed != revision.save_failed
            || ui.save_conflict != revision.save_conflict
            || ui.last_acknowledged_revision != revision.last_acknowledged_revision
        {
            return Err(SsrDraftSessionError::Serialization(
                "draft UI revision does not match the core revision".to_string(),
            ));
        }
        if revision.save_conflict && (!revision.dirty || !revision.save_failed) {
            return Err(SsrDraftSessionError::Serialization(
                "draft save conflict has inconsistent save flags".to_string(),
            ));
        }
        Ok(())
    }

    fn validate_receipt_ledger(&self) -> Result<(), SsrDraftSessionError> {
        let invalid = |message: &str| SsrDraftSessionError::Serialization(message.to_string());
        if self.generation == 0 {
            return Err(invalid("draft record has zero generation"));
        }
        if self.operation_receipts.len() > MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION {
            return Err(invalid("draft receipt ledger exceeds capacity"));
        }
        let mut operation_ids = BTreeSet::new();
        let mut previous_generation = 1;
        for receipt in &self.operation_receipts {
            validate_operation_receipt_input(
                &receipt.operation_id,
                &receipt.request_hash,
                &receipt.response,
            )
            .map_err(|error| invalid(&error.to_string()))?;
            if !operation_ids.insert(receipt.operation_id.as_str()) {
                return Err(invalid("duplicate draft operation identity"));
            }
            if receipt.generation <= previous_generation || receipt.generation > self.generation {
                return Err(invalid("invalid draft operation generation"));
            }
            if receipt_is_prepared(&receipt.response)
                && (self.format < 2
                    || receipt.generation != self.generation
                    || self.generation == u64::MAX)
            {
                return Err(invalid("invalid prepared save generation or format"));
            }
            previous_generation = receipt.generation;
        }
        Ok(())
    }

    /// Reads a record from text; see [`Self::decode`].
    pub fn decode_str(content: &str) -> Result<Self, SsrDraftSessionError> {
        Self::decode(content.as_bytes())
    }
}

pub trait SsrDraftSessionStore: Send + Sync {
    /// Whether this store atomically persists operation receipts with session generations.
    /// Custom stores must opt in only when both lookup and commit are durable and race-safe.
    fn supports_operation_receipts(&self) -> bool {
        false
    }

    /// Looks up an operation acknowledgement without changing the session generation.
    /// The caller must already have authenticated and bound `token` to this page and owner.
    fn lookup_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: Option<&str>,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        let _ = (token, page_id, owner, operation_id, request_hash);
        Err(SsrDraftSessionError::OperationReceiptsUnsupported)
    }

    /// Preflight a new receipt-bearing operation before external side effects.
    /// Return an existing matching receipt even if its original generation is stale.
    /// This is a read-only admission check, not a reservation: commit must recheck
    /// the same conditions atomically, since another writer can win in between.
    fn admit_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        expected_generation: u64,
        operation_id: &str,
        request_hash: &str,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        let _ = (
            token,
            page_id,
            owner,
            expected_generation,
            operation_id,
            request_hash,
        );
        Err(SsrDraftSessionError::OperationReceiptsUnsupported)
    }

    /// Atomically advances a live session and records the response projection under the same
    /// operation identity. A duplicate key replays its original acknowledgement before the
    /// generation check; a different request under the same key is rejected.
    /// The internal prepared-save projection reserves a generation. Completing
    /// the exact receipt at that generation replaces it atomically.
    fn commit_with_operation_receipt(
        &self,
        token: &str,
        expected_generation: u64,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: &str,
        response: Value,
    ) -> Result<SsrDraftOperationCommit, SsrDraftSessionError> {
        let _ = (
            token,
            expected_generation,
            controller,
            runtime_context,
            owner,
            operation_id,
            request_hash,
            response,
        );
        Err(SsrDraftSessionError::OperationReceiptsUnsupported)
    }

    /// Loads the session for `token` if it belongs to `page_id` and `owner`.
    ///
    /// Returns `OwnerMismatch` when the session is bound to a different
    /// owner, and `None` only when no live session exists for the token.
    fn load(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<SsrDraftSessionSnapshot>, SsrDraftSessionError>;

    /// Commits `controller`, keeping the runtime context already stored for
    /// the session; a new session starts with an empty context (audit §6.5).
    /// Every store in this crate honours this — use
    /// [`Self::commit_with_context`] to replace the context.
    fn commit(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError>;

    /// Commits `controller` and replaces the stored runtime context.
    ///
    /// The default implementation is for stores that keep no runtime
    /// context: it drops `runtime_context` and delegates to [`Self::commit`].
    fn commit_with_context(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        let _ = runtime_context;
        self.commit(token, expected_generation, controller, owner)
    }

    /// Deletes the session, but only when the caller owns it.
    fn remove(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<(), SsrDraftSessionError>;

    /// Removes expired sessions and enforces the capacity limits; returns
    /// how many stored entries were deleted.
    fn prune(&self) -> Result<usize, SsrDraftSessionError>;
}

fn validate_operation_id(operation_id: &str) -> Result<(), SsrDraftSessionError> {
    let valid_id = (1..=128).contains(&operation_id.len())
        && operation_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if valid_id {
        Ok(())
    } else {
        Err(SsrDraftSessionError::InvalidOperationId)
    }
}

fn validate_operation_receipt_input(
    operation_id: &str,
    request_hash: &str,
    response: &Value,
) -> Result<(), SsrDraftSessionError> {
    validate_operation_id(operation_id)?;
    if request_hash.len() != 64 || !request_hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(SsrDraftSessionError::InvalidOperationHash);
    }
    // The prepared_save field is a reserved internal sentinel, never an arbitrary
    // response field. Malformed lookalikes must not be replayed as completed saves.
    if response.get("prepared_save").is_some()
        && (response.get("prepared_save").and_then(Value::as_bool) != Some(true)
            || response.as_object().is_none_or(|object| object.len() != 1))
    {
        return Err(SsrDraftSessionError::Serialization(
            "invalid prepared-save receipt marker".to_string(),
        ));
    }
    let bytes = serde_json::to_vec(response)
        .map_err(|error| SsrDraftSessionError::Serialization(error.to_string()))?
        .len();
    if bytes > MAX_DRAFT_OPERATION_RECEIPT_BYTES {
        return Err(SsrDraftSessionError::OperationReceiptTooLarge {
            bytes,
            maximum: MAX_DRAFT_OPERATION_RECEIPT_BYTES,
        });
    }
    Ok(())
}

fn lookup_operation_receipt(
    receipts: &[SsrDraftOperationReceipt],
    operation_id: &str,
) -> Option<Value> {
    receipts
        .iter()
        .find(|receipt| receipt.operation_id == operation_id)
        .map(|receipt| receipt.response.clone())
}

fn receipt_is_prepared(response: &Value) -> bool {
    response.get("prepared_save").and_then(Value::as_bool) == Some(true)
}

fn has_prepared_save(receipts: &[SsrDraftOperationReceipt]) -> bool {
    receipts
        .iter()
        .any(|receipt| receipt_is_prepared(&receipt.response))
}

fn ensure_no_prepared_save(
    receipts: &[SsrDraftOperationReceipt],
) -> Result<(), SsrDraftSessionError> {
    if has_prepared_save(receipts) {
        return Err(SsrDraftSessionError::OperationReceiptPending);
    }
    Ok(())
}

/// Preparation and completion consume distinct generations. An original
/// request retried at its old generation only replays the prepared checkpoint.
fn receipt_completion_index(
    receipts: &[SsrDraftOperationReceipt],
    generation: u64,
    expected_generation: u64,
    operation_id: &str,
    request_hash: &str,
    response: &Value,
) -> Result<Option<usize>, SsrDraftSessionError> {
    if let Some((index, receipt)) = receipts
        .iter()
        .enumerate()
        .find(|(_, receipt)| receipt.operation_id == operation_id)
    {
        if receipt.request_hash != request_hash {
            return Err(SsrDraftSessionError::OperationReceiptConflict);
        }
        if receipt_is_prepared(&receipt.response)
            && !receipt_is_prepared(response)
            && receipt.generation == generation
            && generation == expected_generation
        {
            return Ok(Some(index));
        }
        return Ok(None);
    }
    ensure_no_prepared_save(receipts)?;
    if receipt_is_prepared(response) {
        generation
            .checked_add(2)
            .ok_or(SsrDraftSessionError::GenerationExhausted)?;
    }
    Ok(None)
}

fn admit_operation_receipt(
    receipts: &[SsrDraftOperationReceipt],
    generation: u64,
    expected_generation: u64,
    operation_id: &str,
    request_hash: &str,
) -> Result<Option<Value>, SsrDraftSessionError> {
    validate_operation_receipt_input(operation_id, request_hash, &Value::Null)?;
    if let Some(receipt) = check_operation_receipt_hash(receipts, operation_id, request_hash)? {
        return Ok(Some(receipt));
    }
    ensure_no_prepared_save(receipts)?;
    if generation != expected_generation {
        return Err(SsrDraftSessionError::GenerationConflict {
            expected: generation,
            actual: expected_generation,
        });
    }
    if receipts.len() >= MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION {
        return Err(SsrDraftSessionError::OperationReceiptCapacity {
            maximum: MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION,
        });
    }
    generation
        .checked_add(1)
        .ok_or(SsrDraftSessionError::GenerationExhausted)?;
    Ok(None)
}

fn check_operation_receipt_hash(
    receipts: &[SsrDraftOperationReceipt],
    operation_id: &str,
    request_hash: &str,
) -> Result<Option<Value>, SsrDraftSessionError> {
    let Some(receipt) = receipts
        .iter()
        .find(|receipt| receipt.operation_id == operation_id)
    else {
        return Ok(None);
    };
    if receipt.request_hash != request_hash {
        return Err(SsrDraftSessionError::OperationReceiptConflict);
    }
    Ok(Some(receipt.response.clone()))
}

#[derive(Clone)]
pub struct InMemorySsrDraftSessionStore {
    entries: Arc<RwLock<HashMap<String, DraftEntry>>>,
    ttl: Duration,
    maximum_entries: usize,
    /// Reference point for [`EntryDeadline`] values.
    epoch: Instant,
}

/// Expiry deadline of one entry, in nanoseconds since the store epoch.
///
/// Atomic so that `load` can extend a session's TTL while holding only the
/// shared map lock (audit §5.3): concurrent readers of different — or the
/// same — sessions no longer serialize on an exclusive lock.
#[derive(Debug)]
struct EntryDeadline(AtomicU64);

impl EntryDeadline {
    fn new(deadline: u64) -> Self {
        Self(AtomicU64::new(deadline))
    }

    fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    /// Moves the deadline forward; never backwards, so a slower concurrent
    /// reader cannot shorten a TTL that a faster one already extended.
    fn extend_to(&self, deadline: u64) {
        self.0.fetch_max(deadline, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct DraftEntry {
    controller: AdminCanvasController,
    runtime_context: Value,
    generation: u64,
    owner: Option<DraftSessionOwner>,
    operation_receipts: Vec<SsrDraftOperationReceipt>,
    expires_at: EntryDeadline,
}

impl InMemorySsrDraftSessionStore {
    pub fn new(ttl: Duration, maximum_entries: usize) -> Self {
        Self {
            entries: Arc::new(RwLock::new(HashMap::new())),
            ttl: ttl.max(Duration::from_secs(30)),
            maximum_entries: maximum_entries.max(1),
            epoch: Instant::now(),
        }
    }

    pub fn editor_default() -> Self {
        Self::new(DEFAULT_EDITOR_DRAFT_SESSION_TTL, 10_000)
    }

    pub fn len(&self) -> Result<usize, SsrDraftSessionError> {
        self.entries
            .read()
            .map(|entries| entries.len())
            .map_err(|_| SsrDraftSessionError::Poisoned)
    }

    pub fn is_empty(&self) -> Result<bool, SsrDraftSessionError> {
        self.len().map(|len| len == 0)
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    pub fn maximum_entries(&self) -> usize {
        self.maximum_entries
    }

    /// Generation of the live session stored for `token`, if any.
    ///
    /// A read-only probe: unlike [`SsrDraftSessionStore::load`] it neither
    /// extends the TTL nor checks page and owner, so callers can compare
    /// cache freshness without side effects (audit §5.3).
    pub fn generation(&self, token: &str) -> Result<Option<u64>, SsrDraftSessionError> {
        let entries = self
            .entries
            .read()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        Ok(entries
            .get(token.trim())
            .filter(|entry| entry.expires_at.get() > now)
            .map(|entry| entry.generation))
    }

    pub fn insert_snapshot(
        &self,
        snapshot: SsrDraftSessionSnapshot,
    ) -> Result<(), SsrDraftSessionError> {
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        Self::prune_locked(&mut entries, now);
        // Replacing an existing cache entry does not consume another slot.
        if !entries.contains_key(&snapshot.token) {
            Self::evict_oldest(&mut entries, self.maximum_entries)?;
            if let Some(owner) = snapshot.owner.as_ref() {
                Self::evict_oldest_for_owner(
                    &mut entries,
                    owner,
                    MAX_DRAFT_SESSIONS_PER_OWNER.saturating_sub(1),
                )?;
            }
        }
        entries.insert(
            snapshot.token,
            DraftEntry {
                controller: snapshot.controller,
                runtime_context: snapshot.runtime_context,
                generation: snapshot.generation,
                owner: snapshot.owner,
                operation_receipts: Vec::new(),
                expires_at: EntryDeadline::new(self.deadline_from(now)),
            },
        );
        Ok(())
    }

    /// Drops the entry cached for `token` without an ownership check.
    ///
    /// For [`DurableSsrDraftSessionStore`] only. Its memory tier is a cache
    /// of the backend, so an entry the backend did not accept must not
    /// outlive the failed write; dropping a cache entry never loses a stored
    /// session.
    fn evict(&self, token: &str) -> Result<(), SsrDraftSessionError> {
        self.entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?
            .remove(token.trim());
        Ok(())
    }

    /// Nanoseconds elapsed since the store epoch (saturating after ~584 years).
    fn now(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_nanos()).unwrap_or(u64::MAX)
    }

    fn deadline_from(&self, now: u64) -> u64 {
        now.saturating_add(u64::try_from(self.ttl.as_nanos()).unwrap_or(u64::MAX))
    }

    fn fresh_token(entries: &HashMap<String, DraftEntry>) -> String {
        loop {
            let token = Uuid::new_v4().simple().to_string();
            if !entries.contains_key(&token) {
                return token;
            }
        }
    }

    fn empty_context() -> Value {
        Value::Object(Map::new())
    }

    fn prune_locked(entries: &mut HashMap<String, DraftEntry>, now: u64) -> usize {
        let before = entries.len();
        entries.retain(|_, entry| entry.expires_at.get() > now);
        before.saturating_sub(entries.len())
    }

    fn evict_oldest(
        entries: &mut HashMap<String, DraftEntry>,
        maximum_entries: usize,
    ) -> Result<(), SsrDraftSessionError> {
        while entries.len() >= maximum_entries {
            let Some(oldest) = entries
                .iter()
                .filter(|(_, entry)| !has_prepared_save(&entry.operation_receipts))
                .min_by_key(|(_, entry)| entry.expires_at.get())
                .map(|(token, _)| token.clone())
            else {
                return Err(SsrDraftSessionError::OperationReceiptPending);
            };
            entries.remove(&oldest);
        }
        Ok(())
    }

    /// Enforces the per-owner session cap: keeps at most `keep` live entries
    /// of one owner, evicting the ones expiring soonest first.
    fn evict_oldest_for_owner(
        entries: &mut HashMap<String, DraftEntry>,
        owner: &DraftSessionOwner,
        keep: usize,
    ) -> Result<(), SsrDraftSessionError> {
        let mut owned: Vec<(String, u64, bool)> = entries
            .iter()
            .filter(|(_, entry)| entry.owner.as_ref() == Some(owner))
            .map(|(token, entry)| {
                (
                    token.clone(),
                    entry.expires_at.get(),
                    has_prepared_save(&entry.operation_receipts),
                )
            })
            .collect();
        if owned.iter().filter(|(_, _, prepared)| *prepared).count() > keep {
            return Err(SsrDraftSessionError::OperationReceiptPending);
        }
        while owned.len() > keep {
            let index = owned
                .iter()
                .enumerate()
                .filter(|(_, (_, _, prepared))| !prepared)
                .min_by_key(|(_, (_, expires_at, _))| *expires_at)
                .map(|(index, _)| index)
                .ok_or(SsrDraftSessionError::OperationReceiptPending)?;
            let (token, _, _) = owned.swap_remove(index);
            entries.remove(&token);
        }
        Ok(())
    }

    /// Shared commit path. `runtime_context: None` keeps the context already
    /// stored for the session (an empty object for a new one); `Some`
    /// replaces it.
    fn commit_internal(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Option<Value>,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        Self::prune_locked(&mut entries, now);

        let trimmed_token = token.map(str::trim).filter(|token| !token.is_empty());
        if let Some(token) = trimmed_token {
            let entry = entries.get_mut(token);
            if let Some(entry) = entry {
                ensure_same_draft_document(&entry.controller, &controller)?;
                ensure_session_owner(entry.owner.as_ref(), owner)?;
                ensure_no_prepared_save(&entry.operation_receipts)?;
                if expected_generation.is_some_and(|generation| generation != entry.generation) {
                    return Err(SsrDraftSessionError::GenerationConflict {
                        expected: entry.generation,
                        actual: expected_generation.unwrap_or_default(),
                    });
                }
                let generation = entry
                    .generation
                    .checked_add(1)
                    .ok_or(SsrDraftSessionError::GenerationExhausted)?;
                entry.controller = controller;
                if let Some(runtime_context) = runtime_context {
                    entry.runtime_context = runtime_context;
                }
                // Keep the verified owner binding on every attributed update.
                // ensure_session_owner has already rejected unowned legacy
                // records and every mismatched caller.
                if owner.is_some() {
                    entry.owner = owner.cloned();
                }
                entry.generation = generation;
                entry.expires_at = EntryDeadline::new(self.deadline_from(now));
                return Ok(SsrDraftSessionSnapshot {
                    token: token.to_string(),
                    generation: entry.generation,
                    controller: entry.controller.clone(),
                    runtime_context: entry.runtime_context.clone(),
                    owner: entry.owner.clone(),
                });
            }
        }

        Self::evict_oldest(&mut entries, self.maximum_entries)?;
        if let Some(owner) = owner {
            Self::evict_oldest_for_owner(
                &mut entries,
                owner,
                MAX_DRAFT_SESSIONS_PER_OWNER.saturating_sub(1),
            )?;
        }
        let token = Self::fresh_token(&entries);
        let generation = 1;
        let runtime_context = runtime_context.unwrap_or_else(Self::empty_context);
        entries.insert(
            token.clone(),
            DraftEntry {
                controller: controller.clone(),
                runtime_context: runtime_context.clone(),
                generation,
                owner: owner.cloned(),
                operation_receipts: Vec::new(),
                expires_at: EntryDeadline::new(self.deadline_from(now)),
            },
        );
        Ok(SsrDraftSessionSnapshot {
            token,
            generation,
            controller,
            runtime_context,
            owner: owner.cloned(),
        })
    }
}

impl Default for InMemorySsrDraftSessionStore {
    fn default() -> Self {
        Self::editor_default()
    }
}

impl SsrDraftSessionStore for InMemorySsrDraftSessionStore {
    fn supports_operation_receipts(&self) -> bool {
        true
    }

    fn admit_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        expected_generation: u64,
        operation_id: &str,
        request_hash: &str,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        let entries = self
            .entries
            .read()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        let entry = entries
            .get(token.trim())
            .filter(|entry| entry.expires_at.get() > now)
            .ok_or(SsrDraftSessionError::DraftUnavailable)?;
        if entry.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: entry.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(entry.owner.as_ref(), owner)?;
        admit_operation_receipt(
            &entry.operation_receipts,
            entry.generation,
            expected_generation,
            operation_id,
            request_hash,
        )
    }

    fn lookup_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: Option<&str>,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        validate_operation_id(operation_id)?;
        let entries = self
            .entries
            .read()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        let Some(entry) = entries
            .get(token.trim())
            .filter(|entry| entry.expires_at.get() > now)
        else {
            return Ok(None);
        };
        if entry.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: entry.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(entry.owner.as_ref(), owner)?;
        match request_hash {
            Some(hash) => {
                check_operation_receipt_hash(&entry.operation_receipts, operation_id, hash)
            }
            None => Ok(lookup_operation_receipt(
                &entry.operation_receipts,
                operation_id,
            )),
        }
    }

    fn commit_with_operation_receipt(
        &self,
        token: &str,
        expected_generation: u64,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: &str,
        response: Value,
    ) -> Result<SsrDraftOperationCommit, SsrDraftSessionError> {
        validate_operation_receipt_input(operation_id, request_hash, &response)?;
        let token = token.trim();
        if token.is_empty() {
            return Err(SsrDraftSessionError::OperationReceiptRequiresSession);
        }
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        Self::prune_locked(&mut entries, now);
        let entry = entries
            .get_mut(token)
            .ok_or(SsrDraftSessionError::DraftUnavailable)?;
        ensure_same_draft_document(&entry.controller, &controller)?;
        ensure_session_owner(entry.owner.as_ref(), owner)?;
        let completion = receipt_completion_index(
            &entry.operation_receipts,
            entry.generation,
            expected_generation,
            operation_id,
            request_hash,
            &response,
        )?;
        if completion.is_none()
            && let Some(response) =
                check_operation_receipt_hash(&entry.operation_receipts, operation_id, request_hash)?
        {
            return Ok(SsrDraftOperationCommit::Replayed(response));
        }
        if entry.generation != expected_generation {
            return Err(SsrDraftSessionError::GenerationConflict {
                expected: entry.generation,
                actual: expected_generation,
            });
        }
        if completion.is_none()
            && entry.operation_receipts.len() >= MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION
        {
            return Err(SsrDraftSessionError::OperationReceiptCapacity {
                maximum: MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION,
            });
        }
        let generation = entry
            .generation
            .checked_add(1)
            .ok_or(SsrDraftSessionError::GenerationExhausted)?;
        entry.controller = controller;
        entry.runtime_context = runtime_context;
        if owner.is_some() {
            entry.owner = owner.cloned();
        }
        entry.generation = generation;
        let receipt = SsrDraftOperationReceipt {
            operation_id: operation_id.to_string(),
            request_hash: request_hash.to_string(),
            generation,
            response,
        };
        if let Some(index) = completion {
            entry.operation_receipts[index] = receipt;
        } else {
            entry.operation_receipts.push(receipt);
        }
        entry.expires_at = EntryDeadline::new(self.deadline_from(now));
        Ok(SsrDraftOperationCommit::Committed(
            SsrDraftSessionSnapshot {
                token: token.to_string(),
                generation,
                controller: entry.controller.clone(),
                runtime_context: entry.runtime_context.clone(),
                owner: entry.owner.clone(),
            },
        ))
    }

    fn load(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<SsrDraftSessionSnapshot>, SsrDraftSessionError> {
        let token = token.trim();
        if token.is_empty() {
            return Ok(None);
        }
        // Shared lock only (audit §5.3): the TTL refresh goes through the
        // entry's atomic deadline. Expired entries are skipped here and
        // reclaimed by the next commit or `prune`, which hold the map
        // exclusively anyway.
        let entries = self
            .entries
            .read()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        let Some(entry) = entries
            .get(token)
            .filter(|entry| entry.expires_at.get() > now)
        else {
            return Ok(None);
        };
        if entry.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: entry.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(entry.owner.as_ref(), owner)?;
        entry.expires_at.extend_to(self.deadline_from(now));
        Ok(Some(SsrDraftSessionSnapshot {
            token: token.to_string(),
            generation: entry.generation,
            controller: entry.controller.clone(),
            runtime_context: entry.runtime_context.clone(),
            owner: entry.owner.clone(),
        }))
    }

    fn commit(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        self.commit_internal(token, expected_generation, controller, None, owner)
    }

    fn commit_with_context(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        self.commit_internal(
            token,
            expected_generation,
            controller,
            Some(runtime_context),
            owner,
        )
    }

    fn remove(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<(), SsrDraftSessionError> {
        let token = token.trim();
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        if let Some(entry) = entries.get(token) {
            ensure_session_owner(entry.owner.as_ref(), owner)?;
            ensure_no_prepared_save(&entry.operation_receipts)?;
            entries.remove(token);
        }
        Ok(())
    }

    fn prune(&self) -> Result<usize, SsrDraftSessionError> {
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = self.now();
        Ok(Self::prune_locked(&mut entries, now))
    }
}

/// Pluggable persistent storage backend for SSR draft sessions.
///
/// Backends may be local filesystem directories (`FileSsrDraftSessionStore`),
/// distributed key-value caches (`ExternalKvDraftSessionBackend` for Redis/KV),
/// or database tables.
pub trait PersistentDraftSessionBackend: Send + Sync {
    /// Loads the persistent record for the given token.
    ///
    /// `owner` is the caller's identity. Backends that partition storage by
    /// tenant (the file store, audit §2.6) use it to route the lookup and
    /// report a token held by another tenant as `OwnerMismatch`; flat
    /// backends may ignore it. Either way the caller still verifies the
    /// returned record's owner.
    fn load_record(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<PersistentDraftSessionRecord>, SsrDraftSessionError>;

    /// Persists or updates the draft session record.
    fn save_record(
        &self,
        record: &PersistentDraftSessionRecord,
    ) -> Result<(), SsrDraftSessionError>;

    /// Atomically persists `new_record` only while the stored record still
    /// matches `expected` (audit §4.1).
    ///
    /// `expected: None` means "no record for the token may exist" (create);
    /// `Some(record)` means the stored record must still be that exact record
    /// (same token, generation, page, and owner). Returns `Ok(false)` — not an
    /// error — when the comparison fails: the caller lost the race and must
    /// resolve the conflict. This is the compare-and-set that makes the
    /// generation check race-free across processes and pods.
    fn compare_and_save_record(
        &self,
        expected: Option<&PersistentDraftSessionRecord>,
        new_record: &PersistentDraftSessionRecord,
    ) -> Result<bool, SsrDraftSessionError>;

    /// Deletes an ordinary record associated with the token. The backend
    /// checks ownership and absence of a prepared save under the same lock
    /// or generation CAS as deletion. A concurrent update must not be erased.
    /// An absent record is already removed.
    fn delete_record(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<(), SsrDraftSessionError>;

    /// Prunes expired records and enforces capacity limits.
    fn prune_records(
        &self,
        now_unix_secs: u64,
        max_entries: usize,
    ) -> Result<usize, SsrDraftSessionError>;
}

/// Environment variable naming the directory that holds file-backed draft
/// sessions. Unset or empty falls back to a private per-user state directory.
/// Operators should mount that directory on persistent storage for recovery
/// across host restarts; multi-instance deployments should use a shared KV store.
pub const DRAFT_SESSION_DIR_ENV: &str = "RUSTOK_DRAFT_SESSION_DIR";

/// Default retention for editor draft sessions. Expiration is measured from
/// the last successful write, not from the first open.
pub const DEFAULT_EDITOR_DRAFT_SESSION_TTL: Duration = Duration::from_secs(60 * 60 * 24 * 30);

/// Partition for sessions without an owner (hosts without a user identity).
const UNATTRIBUTED_PARTITION: &str = "_unattributed";
/// Prefix of per-tenant partitions; the encoded tenant id follows.
const TENANT_PARTITION_PREFIX: &str = "t-";
/// Directory of the per-session and per-owner OS file-lock files, shared by all partitions
/// because a token is unique across tenants.
const LOCKS_DIR: &str = "_locks";
/// Stable directory guard. Token lock files may only be opened or removed while
/// this file is exclusively locked; it is never removed itself.
#[cfg(not(target_arch = "wasm32"))]
const LOCKS_DIR_GUARD_FILE: &str = ".guard.lock";
/// Longest partition directory name accepted (file systems cap one path
/// component at 255 bytes).
const MAX_PARTITION_NAME_BYTES: usize = 200;
/// Upper bound on how much of the TTL a read may consume before the record is
/// rewritten to extend it.
const MAX_TTL_REFRESH_SLACK_SECS: u64 = 5 * 60;

/// Filesystem-backed draft session store.
///
/// Layout (audit §2.6): `<dir>/t-<tenant>/<token>.json` per tenant,
/// `<dir>/_unattributed/<token>.json` for sessions without an owner, and
/// `<dir>/_locks/<token>.lock` plus the stable `<dir>/_locks/.guard.lock`.
/// Session and per-owner capacity locks use OS file locks; `prune` safely
/// removes idle lock files.
/// On Unix every directory is created `0700` and
/// every file `0600`; a storage directory that is a symbolic link, or that the
/// process cannot restrict to its own user, is refused.
#[derive(Clone)]
pub struct FileSsrDraftSessionStore {
    dir: PathBuf,
    ttl: Duration,
    maximum_entries: usize,
    /// Why the storage directory could not be secured. A store in this state
    /// fails closed: every operation returns this as an I/O error instead of
    /// touching a directory it does not control.
    unavailable: Option<String>,
}

impl FileSsrDraftSessionStore {
    pub fn new(
        dir: impl Into<PathBuf>,
        ttl: Duration,
        maximum_entries: usize,
    ) -> Result<Self, SsrDraftSessionError> {
        let dir = dir.into();
        let unusable = |path: &Path, error: std::io::Error| {
            SsrDraftSessionError::Io(format!(
                "draft session directory `{}` is not usable: {error}",
                path.display()
            ))
        };
        ensure_private_dir(&dir)
            .and_then(|()| ensure_owned_by_process(&dir))
            .map_err(|error| unusable(&dir, error))?;
        let locks = dir.join(LOCKS_DIR);
        ensure_private_dir(&locks).map_err(|error| unusable(&locks, error))?;
        Ok(Self {
            dir,
            ttl: ttl.max(Duration::from_secs(30)),
            maximum_entries: maximum_entries.max(1),
            unavailable: None,
        })
    }

    /// Storage directory used by [`Self::editor_default`]: the value of
    /// [`DRAFT_SESSION_DIR_ENV`], or a persistent per-user state directory.
    ///
    /// Linux uses XDG_STATE_HOME or HOME/.local/state, macOS uses
    /// HOME/Library/Application Support, and Windows uses LOCALAPPDATA.
    pub fn default_dir() -> PathBuf {
        Self::resolve_dir(std::env::var_os(DRAFT_SESSION_DIR_ENV))
    }

    fn resolve_dir(configured: Option<std::ffi::OsString>) -> PathBuf {
        match configured.filter(|value| !value.is_empty()) {
            Some(value) => PathBuf::from(value),
            None => Self::resolve_default_dir(
                std::env::var_os("XDG_STATE_HOME"),
                std::env::var_os("LOCALAPPDATA"),
                std::env::var_os("HOME"),
                std::env::current_dir().ok(),
            ),
        }
    }

    fn resolve_default_dir(
        xdg_state_home: Option<std::ffi::OsString>,
        local_app_data: Option<std::ffi::OsString>,
        home: Option<std::ffi::OsString>,
        current_dir: Option<PathBuf>,
    ) -> PathBuf {
        if let Some(xdg_state_home) = xdg_state_home.filter(|value| !value.is_empty()) {
            return PathBuf::from(xdg_state_home)
                .join("rustok")
                .join("draft_sessions");
        }
        if cfg!(target_os = "windows")
            && let Some(local_app_data) = local_app_data.filter(|value| !value.is_empty())
        {
            return PathBuf::from(local_app_data)
                .join("RusTok")
                .join("draft_sessions");
        }
        if cfg!(target_os = "macos")
            && let Some(home) = home.as_ref().filter(|value| !value.is_empty())
        {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("RusTok")
                .join("draft_sessions");
        }
        if let Some(home) = home.filter(|value| !value.is_empty()) {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("rustok")
                .join("draft_sessions");
        }
        current_dir
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".rustok")
            .join("draft_sessions")
    }

    /// Store rooted at [`Self::default_dir`]. When that directory cannot be
    /// secured the returned store fails closed — every operation reports the
    /// reason — rather than falling back to an unprotected location.
    pub fn editor_default() -> Self {
        let dir = Self::default_dir();
        let ttl = DEFAULT_EDITOR_DRAFT_SESSION_TTL;
        let maximum_entries = 10_000;
        match Self::new(dir.clone(), ttl, maximum_entries) {
            Ok(store) => store,
            Err(error) => Self {
                dir,
                ttl,
                maximum_entries,
                unavailable: Some(match error {
                    SsrDraftSessionError::Io(reason) => reason,
                    other => other.to_string(),
                }),
            },
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn maximum_entries(&self) -> usize {
        self.maximum_entries
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    pub fn is_safe_token(token: &str) -> bool {
        !token.is_empty()
            && token.len() <= 64
            && token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }

    /// Whether `name` is a file the pre-partition layout kept directly in the
    /// storage root: `<token>.json`, `<token>.lock`, or a temporary file of
    /// either. Anything else in the root is not this store's to delete.
    fn is_legacy_flat_file(name: &str) -> bool {
        let Some((token, suffix)) = name.split_once('.') else {
            return false;
        };
        Self::is_safe_token(token)
            && (suffix == "json" || suffix == "lock" || suffix.starts_with("tmp."))
    }

    pub fn validate_token(token: &str) -> Result<(), SsrDraftSessionError> {
        if Self::is_safe_token(token) {
            Ok(())
        } else {
            Err(SsrDraftSessionError::InvalidToken(token.to_string()))
        }
    }

    fn ensure_available(&self) -> Result<(), SsrDraftSessionError> {
        match &self.unavailable {
            Some(reason) => Err(SsrDraftSessionError::Io(reason.clone())),
            None => Ok(()),
        }
    }

    fn with_lock<T>(
        &self,
        token: &str,
        action: impl FnOnce() -> Result<T, SsrDraftSessionError>,
    ) -> Result<T, SsrDraftSessionError> {
        self.ensure_available()?;
        with_token_lock(&self.dir.join(LOCKS_DIR), token, action)
    }

    /// Directory name of the partition holding `owner`'s sessions.
    ///
    /// The tenant id is encoded injectively into `[a-z0-9-_]`, so distinct
    /// tenants never share a directory — also on case-insensitive file
    /// systems — and no tenant id can escape the storage directory.
    fn partition_name(owner: Option<&DraftSessionOwner>) -> Result<String, SsrDraftSessionError> {
        let Some(owner) = owner else {
            return Ok(UNATTRIBUTED_PARTITION.to_string());
        };
        let mut name = String::from(TENANT_PARTITION_PREFIX);
        for byte in owner.tenant_id.bytes() {
            match byte {
                b'a'..=b'z' | b'0'..=b'9' | b'-' => name.push(char::from(byte)),
                _ => name.push_str(&format!("_{byte:02x}")),
            }
        }
        if name.len() > MAX_PARTITION_NAME_BYTES {
            return Err(SsrDraftSessionError::InvalidOwner(format!(
                "tenant id of {} bytes is too long for file-backed draft storage",
                owner.tenant_id.len()
            )));
        }
        Ok(name)
    }

    fn record_file_name(token: &str) -> String {
        format!("{token}.json")
    }

    /// Finds the record file for `token` as seen by `owner`.
    ///
    /// Looks in the caller's own partition only. An attributed caller that
    /// presents a token from the unattributed partition gets `OwnerMismatch`;
    /// the legacy record is never opened or silently claimed. A token that
    /// exists only under another tenant also yields `OwnerMismatch`, and
    /// that tenant's file is never opened.
    fn locate(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<PathBuf>, SsrDraftSessionError> {
        self.ensure_available()?;
        let file_name = Self::record_file_name(token);
        let own_partition = Self::partition_name(owner)?;
        let own = self.dir.join(&own_partition).join(&file_name);
        if own.is_file() {
            return Ok(Some(own));
        }
        if owner.is_some()
            && self
                .dir
                .join(UNATTRIBUTED_PARTITION)
                .join(&file_name)
                .is_file()
        {
            return Err(SsrDraftSessionError::OwnerMismatch);
        }
        let partitions = match fs::read_dir(&self.dir) {
            Ok(partitions) => partitions,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(SsrDraftSessionError::Io(err.to_string())),
        };
        for partition in partitions {
            let partition = match partition {
                Ok(partition) => partition,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let name = partition.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.starts_with(TENANT_PARTITION_PREFIX)
                && name != own_partition
                && partition.path().join(&file_name).is_file()
            {
                return Err(SsrDraftSessionError::OwnerMismatch);
            }
        }
        Ok(None)
    }

    /// Reads the live record for `token` together with the file it came from.
    ///
    /// A session that is over is reported as absent: a record past its
    /// expiry, and a record that cannot be parsed in a file nobody has
    /// written for a whole TTL. Records are replaced atomically, so an
    /// unparsable one is not a write in flight; it was written by a build
    /// with another record shape, or it is damaged. While it may still be a
    /// live session of that other build it is reported as an error, not
    /// discarded. Every write stamps a fresh TTL, so after a whole TTL
    /// without a write the session has expired whatever the file contains,
    /// and the editor that still holds the token starts a new session
    /// instead of failing on every request.
    ///
    /// The file of such a session is deleted under the token lock only. A
    /// reader without it may have read the file just before a commit
    /// replaced it and would delete the new record, so for
    /// [`TokenLock::NotHeld`] the lock is taken and the file looked at again
    /// ([`Self::remove_dead_record`]). When that look finds the record
    /// replaced, the read starts over and returns the record that is there.
    fn read_located(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
        lock: TokenLock,
    ) -> Result<Option<(PathBuf, PersistentDraftSessionRecord)>, SsrDraftSessionError> {
        let token = token.trim();
        if token.is_empty() || !Self::is_safe_token(token) {
            return Ok(None);
        }
        // The second pass is for a reader without the lock whose dead record
        // turned out, under the lock, to have been replaced by a commit: it
        // reads the file again and answers with what is there now.
        for _ in 0..2 {
            let Some(file_path) = self.locate(token, owner)? else {
                return Ok(None);
            };
            let file = match fs::File::open(&file_path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let record_result = match read_bounded_record(file) {
                Ok(content) => PersistentDraftSessionRecord::decode_str(&content),
                Err(error @ SsrDraftSessionError::RecordTooLarge { .. }) => Err(error),
                Err(error) => return Err(error),
            };
            let record = match record_result {
                Ok(record) => record,
                // A record of a newer format parses: a live deployment wrote it, so the file is
                // not damage and must not be aged out or deleted. The caller gets a typed error.
                Err(error @ SsrDraftSessionError::UnsupportedFormat { .. }) => {
                    return Err(error);
                }
                Err(error) => {
                    if !file_is_older_than(&file_path, self.ttl) {
                        return Err(SsrDraftSessionError::Serialization(error.to_string()));
                    }
                    tracing::warn!(
                        error = %error,
                        "unreadable draft session record outlived its TTL and is treated as expired"
                    );
                    match self.collect_dead_record(&file_path, token, lock)? {
                        DeadRecord::Replaced => continue,
                        DeadRecord::Removed | DeadRecord::Left => return Ok(None),
                    }
                }
            };

            record.validate_storage_key(token)?;
            if record.expires_at_unix_secs <= current_unix_secs() {
                match self.collect_dead_record(&file_path, token, lock)? {
                    DeadRecord::Replaced => continue,
                    DeadRecord::Removed | DeadRecord::Left => return Ok(None),
                }
            }
            return Ok(Some((file_path, record)));
        }
        Err(SsrDraftSessionError::Io(
            "draft session changed repeatedly while loading; retry the request".to_string(),
        ))
    }

    /// Deletes a record only if the exact generation and owner observed by a
    /// prune/capacity scan are still present under the token lock. A concurrent
    /// update makes the candidate stale and therefore ineligible for deletion.
    fn remove_record_if_unchanged(
        &self,
        path: &Path,
        token: &str,
        generation: u64,
        expected_age: RecordAge,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<bool, SsrDraftSessionError> {
        self.with_lock(token, || {
            let file = match fs::File::open(path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let content = match read_bounded_record(file) {
                Ok(content) => content,
                Err(SsrDraftSessionError::RecordTooLarge { .. }) => return Ok(false),
                Err(error) => return Err(error),
            };
            let current = match PersistentDraftSessionRecord::decode_str(&content) {
                Ok(record) => record,
                // Corrupt or newer-format records are not eviction candidates.
                Err(_) => return Ok(false),
            };
            let Some(current_age) = record_age(path, current.expires_at_unix_secs)? else {
                return Ok(false);
            };
            if current.token != token
                || current.generation != generation
                || current_age != expected_age
                || current.owner.as_ref() != owner
                || (current.expires_at_unix_secs > current_unix_secs()
                    && has_prepared_save(&current.operation_receipts))
            {
                return Ok(false);
            }
            match fs::remove_file(path) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(SsrDraftSessionError::Io(error.to_string())),
            }
        })
    }

    /// Deletes the file of a session [`Self::read_located`] found to be over.
    /// A leftover is retried by the next read of the token or by `prune`.
    fn collect_dead_record(
        &self,
        path: &Path,
        token: &str,
        lock: TokenLock,
    ) -> Result<DeadRecord, SsrDraftSessionError> {
        match lock {
            TokenLock::Held => Ok(if discard_file(path, "expired record") {
                DeadRecord::Removed
            } else {
                DeadRecord::Left
            }),
            TokenLock::NotHeld => self.remove_dead_record(path, token),
        }
    }

    /// Deletes the record file of `token` when the session in it is over
    /// (see [`Self::read_located`]) and reports what became of the file.
    ///
    /// For callers that read the file without the token lock (`prune`, a
    /// plain load): the file is looked at again under the lock, so a commit
    /// that replaced the record after it was read is not deleted.
    fn remove_dead_record(
        &self,
        path: &Path,
        token: &str,
    ) -> Result<DeadRecord, SsrDraftSessionError> {
        if !Self::is_safe_token(token) {
            // Not a record this store wrote.
            return Ok(DeadRecord::Left);
        }
        self.with_lock(token, || {
            let content = match fs::File::open(path) {
                Ok(file) => match read_bounded_record(file) {
                    Ok(content) => Some(content),
                    // An oversized stale record may be collected after its TTL, but an
                    // actual read failure is not evidence that the session is expired.
                    Err(SsrDraftSessionError::RecordTooLarge { .. }) => None,
                    Err(error) => return Err(error),
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(DeadRecord::Left);
                }
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let dead = match content {
                Some(content) => match PersistentDraftSessionRecord::decode_str(&content) {
                    Ok(record) => {
                        record.validate_storage_key(token)?;
                        let expected_partition = Self::partition_name(record.owner.as_ref())?;
                        let actual_partition = path
                            .parent()
                            .and_then(|parent| parent.file_name())
                            .and_then(|name| name.to_str());
                        if actual_partition != Some(expected_partition.as_str()) {
                            return Err(SsrDraftSessionError::Serialization(
                                "draft session record is stored in the wrong owner partition"
                                    .to_string(),
                            ));
                        }
                        record.expires_at_unix_secs <= current_unix_secs()
                    }
                    // Another build owns this record; only its own expiry can retire it.
                    Err(SsrDraftSessionError::UnsupportedFormat { .. }) => false,
                    Err(_) => file_is_older_than(path, self.ttl),
                },
                None => file_is_older_than(path, self.ttl),
            };
            Ok(if !dead {
                DeadRecord::Replaced
            } else if discard_file(path, "expired record") {
                DeadRecord::Removed
            } else {
                DeadRecord::Left
            })
        })
    }

    pub fn save_record(
        &self,
        record: &PersistentDraftSessionRecord,
    ) -> Result<(), SsrDraftSessionError> {
        self.with_lock(&record.token, || self.save_record_locked(record))
    }

    fn save_record_locked(
        &self,
        record: &PersistentDraftSessionRecord,
    ) -> Result<(), SsrDraftSessionError> {
        self.ensure_available()?;
        record.validate()?;
        let mut normalized_record = record.clone();
        normalized_record.format = DRAFT_SESSION_RECORD_FORMAT;
        let record = &normalized_record;
        Self::validate_token(&record.token)?;
        let json_bytes = serde_json::to_vec_pretty(record)
            .map_err(|e| SsrDraftSessionError::Serialization(e.to_string()))?;
        ensure_record_size(json_bytes.len())?;
        let partition = self.dir.join(Self::partition_name(record.owner.as_ref())?);
        ensure_private_dir(&partition).map_err(|e| SsrDraftSessionError::Io(e.to_string()))?;
        let file_name = Self::record_file_name(&record.token);
        let target_path = partition.join(&file_name);
        let is_new_record = !target_path.is_file();
        let write_record = || {
            if is_new_record && let Some(owner) = record.owner.as_ref() {
                // The owner lock covers the capacity scan, candidate
                // revalidation/eviction and this write as one operation.
                self.enforce_owner_cap_under_lock(&partition, owner, &record.token)?;
            }
            atomic_write_file(&target_path, &json_bytes)
                .map_err(|error| SsrDraftSessionError::Io(error.to_string()))?;
            if record.owner.is_some() {
                // Attributed records live only in the tenant partition.
                remove_file_if_present(&self.dir.join(UNATTRIBUTED_PARTITION).join(&file_name))
                    .map_err(|error| SsrDraftSessionError::Io(error.to_string()))?;
            }
            Ok(())
        };
        if is_new_record {
            if let Some(owner) = record.owner.as_ref() {
                let owner_lock_token = owner_cap_lock_token(owner);
                self.with_lock(&owner_lock_token, write_record)
            } else {
                write_record()
            }
        } else {
            write_record()
        }
    }

    /// Deletes the oldest same-owner records beyond
    /// [`MAX_DRAFT_SESSIONS_PER_OWNER`] (audit §2.5). The caller holds both
    /// the new session's token lock and the stable owner-key lock across this
    /// scan, any candidate evictions and the new record write. This prevents
    /// concurrent creates from observing the same free slot.
    fn enforce_owner_cap_under_lock(
        &self,
        partition: &Path,
        owner: &DraftSessionOwner,
        keep_token: &str,
    ) -> Result<(), SsrDraftSessionError> {
        let entries = match fs::read_dir(partition) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(SsrDraftSessionError::Io(err.to_string())),
        };
        let mut owned: Vec<(PathBuf, String, u64, RecordAge, bool)> = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(token) = file_name.strip_suffix(".json") else {
                continue;
            };
            if !Self::is_safe_token(token) {
                continue;
            }
            let file = match fs::File::open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let content = read_bounded_record(file)?;
            let record = PersistentDraftSessionRecord::decode_str(&content)?;
            record.validate_storage_key(token)?;
            let expected_partition = Self::partition_name(record.owner.as_ref())?;
            let actual_partition = partition.file_name().and_then(|name| name.to_str());
            if actual_partition != Some(expected_partition.as_str()) {
                return Err(SsrDraftSessionError::Serialization(
                    "draft session record is stored in the wrong owner partition".to_string(),
                ));
            }
            if record.owner.as_ref() == Some(owner) && record.token != keep_token {
                let Some(age) = record_age(&path, record.expires_at_unix_secs)? else {
                    continue;
                };
                let prepared = record.expires_at_unix_secs > current_unix_secs()
                    && has_prepared_save(&record.operation_receipts);
                owned.push((path, record.token, record.generation, age, prepared));
            }
        }
        if owned.len() >= MAX_DRAFT_SESSIONS_PER_OWNER {
            owned.sort_by_key(|(_, _, _, age, prepared)| (*prepared, *age));
            let excess = owned.len() + 1 - MAX_DRAFT_SESSIONS_PER_OWNER;
            if owned
                .iter()
                .filter(|(_, _, _, _, prepared)| !prepared)
                .count()
                < excess
            {
                return Err(SsrDraftSessionError::OperationReceiptPending);
            }
            let mut removed = 0;
            for (path, token, generation, age, _) in owned.into_iter().take(excess) {
                if self.remove_record_if_unchanged(&path, &token, generation, age, Some(owner))? {
                    removed += 1;
                }
            }
            // If another writer refreshed or moved a candidate after our scan,
            // do not silently exceed the per-owner cap. The caller can retry
            // against the new record set.
            if removed < excess {
                return Err(SsrDraftSessionError::Io(
                    "per-owner draft capacity changed concurrently; retry the save".to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn save_snapshot(
        &self,
        snapshot: &SsrDraftSessionSnapshot,
    ) -> Result<(), SsrDraftSessionError> {
        Self::validate_token(&snapshot.token)?;
        let record = PersistentDraftSessionRecord {
            format: DRAFT_SESSION_RECORD_FORMAT,
            token: snapshot.token.clone(),
            generation: snapshot.generation,
            controller: snapshot.controller.clone(),
            runtime_context: snapshot.runtime_context.clone(),
            owner: snapshot.owner.clone(),
            expires_at_unix_secs: current_unix_secs().saturating_add(self.ttl.as_secs()),
            operation_receipts: Vec::new(),
        };
        self.save_record(&record)
    }

    /// Extends the TTL of a record that was just read.
    ///
    /// A record whose TTL is still nearly full is left alone, so reads do not
    /// rewrite (and fsync) the whole record every time; the slack is a
    /// sixteenth of the TTL, at most [`MAX_TTL_REFRESH_SLACK_SECS`]. Otherwise
    /// the refresh is a compare-and-set, so it cannot regress a concurrent
    /// commit (audit §4.1) — losing that race is fine, the winning commit
    /// wrote a fresh TTL itself. A refresh that fails is reported
    /// (audit §6.7): swallowing it would let the session expire silently.
    fn refresh_ttl(
        &self,
        record: PersistentDraftSessionRecord,
    ) -> Result<(), SsrDraftSessionError> {
        let now = current_unix_secs();
        let ttl_secs = self.ttl.as_secs();
        let slack = (ttl_secs / 16).min(MAX_TTL_REFRESH_SLACK_SECS);
        let remaining = record.expires_at_unix_secs.saturating_sub(now);
        if remaining.saturating_add(slack) >= ttl_secs {
            return Ok(());
        }
        let mut refreshed = record;
        refreshed.expires_at_unix_secs = now.saturating_add(ttl_secs);
        self.compare_and_save_record(Some(&refreshed), &refreshed)
            .map(|_stored| ())
    }

    /// Commits an update to an existing record while holding the token lock,
    /// closing the read-check-write TOCTOU window between pods and processes
    /// sharing this directory (audit §4.1).
    ///
    /// `runtime_context: None` keeps the stored context (audit §6.5). The
    /// caller's inputs are bounced back in [`TokenLockCommit::Missing`] when
    /// the record is absent or expired, so a fresh session can be created
    /// from them afterwards.
    fn commit_existing_under_lock(
        &self,
        token: &str,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Option<Value>,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<TokenLockCommit, SsrDraftSessionError> {
        self.with_lock(token, move || {
            let Some((_, mut record)) = self.read_located(token, owner, TokenLock::Held)? else {
                return Ok(TokenLockCommit::Missing(controller, runtime_context));
            };
            ensure_same_draft_document(&record.controller, &controller)?;
            ensure_session_owner(record.owner.as_ref(), owner)?;
            ensure_no_prepared_save(&record.operation_receipts)?;
            if expected_generation.is_some_and(|expected| expected != record.generation) {
                return Err(SsrDraftSessionError::GenerationConflict {
                    expected: record.generation,
                    actual: expected_generation.unwrap_or_default(),
                });
            }
            record.generation = record
                .generation
                .checked_add(1)
                .ok_or(SsrDraftSessionError::GenerationExhausted)?;
            record.controller = controller;
            if let Some(runtime_context) = runtime_context {
                record.runtime_context = runtime_context;
            }
            if owner.is_some() {
                record.owner = owner.cloned();
            }
            record.expires_at_unix_secs = current_unix_secs().saturating_add(self.ttl.as_secs());
            let snapshot = SsrDraftSessionSnapshot {
                token: record.token.clone(),
                generation: record.generation,
                controller: record.controller.clone(),
                runtime_context: record.runtime_context.clone(),
                owner: record.owner.clone(),
            };
            self.save_record_locked(&record)?;
            Ok(TokenLockCommit::Committed(snapshot))
        })
    }

    /// Shared commit path; `runtime_context: None` keeps the stored context
    /// (an empty object for a new session), `Some` replaces it.
    fn commit_internal(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Option<Value>,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        let trimmed_token = token
            .map(str::trim)
            .filter(|t| !t.is_empty() && Self::is_safe_token(t));
        let (controller, runtime_context) = if let Some(token) = trimmed_token {
            match self.commit_existing_under_lock(
                token,
                expected_generation,
                controller,
                runtime_context,
                owner,
            )? {
                TokenLockCommit::Committed(snapshot) => return Ok(snapshot),
                // The record expired while we waited for the lock; create a
                // fresh session from the bounced-back inputs below.
                TokenLockCommit::Missing(controller, runtime_context) => {
                    (controller, runtime_context)
                }
            }
        } else {
            (controller, runtime_context)
        };

        let token = Uuid::new_v4().simple().to_string();
        let snapshot = SsrDraftSessionSnapshot {
            token,
            generation: 1,
            controller,
            runtime_context: runtime_context.unwrap_or_else(|| Value::Object(Map::new())),
            owner: owner.cloned(),
        };
        self.save_snapshot(&snapshot)?;
        Ok(snapshot)
    }

    /// Scans one partition for `prune`: deletes the records of sessions that
    /// are over and abandoned temporary files, and collects the live records.
    fn prune_partition(
        &self,
        partition: &Path,
        now: u64,
        surviving: &mut Vec<(
            PathBuf,
            String,
            u64,
            RecordAge,
            Option<DraftSessionOwner>,
            bool,
        )>,
    ) -> Result<usize, SsrDraftSessionError> {
        let entries = match fs::read_dir(partition) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
        };
        let mut pruned = 0;
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let path = entry.path();
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if file_name.contains(".tmp.") {
                let Some((token, _)) = file_name.split_once(".tmp.") else {
                    continue;
                };
                if !Self::is_safe_token(token) || !file_is_older_than(&path, TEMP_FILE_STALE_AFTER)
                {
                    continue;
                }
                // The age check is only a candidate filter. A slow writer
                // keeps the token lock, and the definitive age check plus
                // unlink happen under that same lock.
                match try_with_token_lock(&self.dir.join(LOCKS_DIR), token, || {
                    if !file_is_older_than(&path, TEMP_FILE_STALE_AFTER) {
                        return Ok(false);
                    }
                    match fs::remove_file(&path) {
                        Ok(()) => Ok(true),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                        Err(error) => Err(SsrDraftSessionError::Io(error.to_string())),
                    }
                }) {
                    Ok(Some(true)) => pruned += 1,
                    Ok(Some(false)) | Ok(None) => {}
                    Err(error) => return Err(error),
                }
                continue;
            }
            let Some(token) = file_name.strip_suffix(".json") else {
                continue;
            };
            let record = match fs::File::open(&path) {
                Ok(file) => match read_bounded_record(file) {
                    Ok(content) => match PersistentDraftSessionRecord::decode_str(&content) {
                        Ok(record) => Some(record),
                        Err(error) => {
                            tracing::warn!(
                                error = %error,
                                "draft session record could not be decoded during prune"
                            );
                            None
                        }
                    },
                    Err(error) => {
                        tracing::warn!(
                            error = %error,
                            "draft session record could not be read during prune"
                        );
                        None
                    }
                },
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        "draft session record could not be opened during prune"
                    );
                    None
                }
            };
            match record {
                Some(record) if record.expires_at_unix_secs > now => {
                    record.validate_storage_key(token)?;
                    let expected_partition = Self::partition_name(record.owner.as_ref())?;
                    let actual_partition = partition.file_name().and_then(|name| name.to_str());
                    if actual_partition != Some(expected_partition.as_str()) {
                        return Err(SsrDraftSessionError::Serialization(
                            "draft session record is stored in the wrong owner partition"
                                .to_string(),
                        ));
                    }
                    let Some(age) = record_age(&path, record.expires_at_unix_secs)? else {
                        continue;
                    };
                    let prepared = has_prepared_save(&record.operation_receipts);
                    surviving.push((
                        path,
                        record.token,
                        record.generation,
                        age,
                        record.owner,
                        prepared,
                    ));
                }
                // Expired or unreadable: decided again under the token lock.
                _ => match self.remove_dead_record(&path, token) {
                    Ok(DeadRecord::Removed) => pruned += 1,
                    Ok(DeadRecord::Replaced | DeadRecord::Left)
                    | Err(SsrDraftSessionError::LockTimeout(_)) => {}
                    Err(error) => return Err(error),
                },
            }
        }
        Ok(pruned)
    }
}

impl Default for FileSsrDraftSessionStore {
    fn default() -> Self {
        Self::editor_default()
    }
}

impl PersistentDraftSessionBackend for FileSsrDraftSessionStore {
    fn load_record(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<PersistentDraftSessionRecord>, SsrDraftSessionError> {
        Ok(self
            .read_located(token, owner, TokenLock::NotHeld)?
            .map(|(_, record)| record))
    }

    fn save_record(
        &self,
        record: &PersistentDraftSessionRecord,
    ) -> Result<(), SsrDraftSessionError> {
        self.save_record(record)
    }

    fn compare_and_save_record(
        &self,
        expected: Option<&PersistentDraftSessionRecord>,
        new_record: &PersistentDraftSessionRecord,
    ) -> Result<bool, SsrDraftSessionError> {
        Self::validate_token(&new_record.token)?;
        self.with_lock(&new_record.token, || {
            let current = self
                .read_located(
                    &new_record.token,
                    new_record.owner.as_ref(),
                    TokenLock::Held,
                )?
                .map(|(_, record)| record);
            let matches = match (expected, current) {
                (None, None) => true,
                (Some(expected), Some(current)) => {
                    expected.token == current.token
                        && expected.generation == current.generation
                        && expected.controller.page_id() == current.controller.page_id()
                        && expected.controller.document_locale()
                            == current.controller.document_locale()
                        && expected.owner == current.owner
                }
                _ => false,
            };
            if !matches {
                return Ok(false);
            }
            self.save_record_locked(new_record)?;
            Ok(true)
        })
    }

    fn delete_record(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<(), SsrDraftSessionError> {
        <Self as SsrDraftSessionStore>::remove(self, token, owner)
    }

    fn prune_records(
        &self,
        _now_unix_secs: u64,
        _max_entries: usize,
    ) -> Result<usize, SsrDraftSessionError> {
        self.prune()
    }
}

impl SsrDraftSessionStore for FileSsrDraftSessionStore {
    fn supports_operation_receipts(&self) -> bool {
        true
    }

    fn admit_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        expected_generation: u64,
        operation_id: &str,
        request_hash: &str,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        let record = self
            .load_record(token, owner)?
            .ok_or(SsrDraftSessionError::DraftUnavailable)?;
        if record.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: record.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(record.owner.as_ref(), owner)?;
        admit_operation_receipt(
            &record.operation_receipts,
            record.generation,
            expected_generation,
            operation_id,
            request_hash,
        )
    }

    fn lookup_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: Option<&str>,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        validate_operation_id(operation_id)?;
        let Some(record) = self.load_record(token, owner)? else {
            return Ok(None);
        };
        if record.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: record.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(record.owner.as_ref(), owner)?;
        match request_hash {
            Some(hash) => {
                check_operation_receipt_hash(&record.operation_receipts, operation_id, hash)
            }
            None => Ok(lookup_operation_receipt(
                &record.operation_receipts,
                operation_id,
            )),
        }
    }

    fn commit_with_operation_receipt(
        &self,
        token: &str,
        expected_generation: u64,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: &str,
        response: Value,
    ) -> Result<SsrDraftOperationCommit, SsrDraftSessionError> {
        validate_operation_receipt_input(operation_id, request_hash, &response)?;
        let token = token.trim();
        if !Self::is_safe_token(token) {
            return Err(SsrDraftSessionError::OperationReceiptRequiresSession);
        }
        self.with_lock(token, || {
            let Some((_, mut record)) = self.read_located(token, owner, TokenLock::Held)? else {
                return Err(SsrDraftSessionError::DraftUnavailable);
            };
            ensure_same_draft_document(&record.controller, &controller)?;
            ensure_session_owner(record.owner.as_ref(), owner)?;
            let completion = receipt_completion_index(
                &record.operation_receipts,
                record.generation,
                expected_generation,
                operation_id,
                request_hash,
                &response,
            )?;
            if completion.is_none()
                && let Some(replayed) = check_operation_receipt_hash(
                    &record.operation_receipts,
                    operation_id,
                    request_hash,
                )?
            {
                return Ok(SsrDraftOperationCommit::Replayed(replayed));
            }
            if record.generation != expected_generation {
                return Err(SsrDraftSessionError::GenerationConflict {
                    expected: record.generation,
                    actual: expected_generation,
                });
            }
            if completion.is_none()
                && record.operation_receipts.len() >= MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION
            {
                return Err(SsrDraftSessionError::OperationReceiptCapacity {
                    maximum: MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION,
                });
            }
            let generation = record
                .generation
                .checked_add(1)
                .ok_or(SsrDraftSessionError::GenerationExhausted)?;
            record.format = DRAFT_SESSION_RECORD_FORMAT;
            record.generation = generation;
            record.controller = controller;
            record.runtime_context = runtime_context;
            if owner.is_some() {
                record.owner = owner.cloned();
            }
            let receipt = SsrDraftOperationReceipt {
                operation_id: operation_id.to_string(),
                request_hash: request_hash.to_string(),
                generation,
                response,
            };
            if let Some(index) = completion {
                record.operation_receipts[index] = receipt;
            } else {
                record.operation_receipts.push(receipt);
            }
            record.expires_at_unix_secs = current_unix_secs().saturating_add(self.ttl.as_secs());
            let snapshot = SsrDraftSessionSnapshot {
                token: record.token.clone(),
                generation,
                controller: record.controller.clone(),
                runtime_context: record.runtime_context.clone(),
                owner: record.owner.clone(),
            };
            self.save_record_locked(&record)?;
            Ok(SsrDraftOperationCommit::Committed(snapshot))
        })
    }

    fn load(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<SsrDraftSessionSnapshot>, SsrDraftSessionError> {
        let Some(record) = self.load_record(token, owner)? else {
            return Ok(None);
        };
        if record.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: record.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(record.owner.as_ref(), owner)?;
        let snapshot = SsrDraftSessionSnapshot {
            token: record.token.clone(),
            generation: record.generation,
            controller: record.controller.clone(),
            runtime_context: record.runtime_context.clone(),
            owner: record.owner.clone(),
        };
        self.refresh_ttl(record)?;
        Ok(Some(snapshot))
    }

    fn commit(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        self.commit_internal(token, expected_generation, controller, None, owner)
    }

    fn commit_with_context(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        self.commit_internal(
            token,
            expected_generation,
            controller,
            Some(runtime_context),
            owner,
        )
    }

    fn remove(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<(), SsrDraftSessionError> {
        let token = token.trim();
        if !Self::is_safe_token(token) {
            return Ok(());
        }
        // Deleting under the token lock keeps a concurrent commit from
        // resurrecting the record (or this remove from deleting a freshly
        // committed one) mid-flight (audit §4.1).
        self.with_lock(token, || {
            if let Some((file_path, record)) = self.read_located(token, owner, TokenLock::Held)? {
                ensure_session_owner(record.owner.as_ref(), owner)?;
                ensure_no_prepared_save(&record.operation_receipts)?;
                remove_file_if_present(&file_path)
                    .map_err(|e| SsrDraftSessionError::Io(e.to_string()))?;
            }
            Ok(())
        })
    }

    fn prune(&self) -> Result<usize, SsrDraftSessionError> {
        self.ensure_available()?;
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(SsrDraftSessionError::Io(err.to_string())),
        };
        let mut pruned = 0;
        let now = current_unix_secs();
        let mut surviving: Vec<(
            PathBuf,
            String,
            u64,
            RecordAge,
            Option<DraftSessionOwner>,
            bool,
        )> = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let is_dir = match entry.file_type() {
                Ok(kind) => kind.is_dir(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
            };
            if !is_dir {
                if Self::is_legacy_flat_file(name) {
                    if let Some(token) = name.strip_suffix(".json") {
                        if matches!(
                            try_with_legacy_flat_token_lock(&self.dir, token, || {
                                if !file_is_older_than(&path, self.ttl) {
                                    return Ok(false);
                                }
                                match fs::remove_file(&path) {
                                    Ok(()) => Ok(true),
                                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                        Ok(false)
                                    }
                                    Err(error) => Err(SsrDraftSessionError::Io(error.to_string())),
                                }
                            })?,
                            Some(true)
                        ) {
                            pruned += 1;
                        }
                    } else if let Some((token, temporary_id)) = name.split_once(".tmp.")
                        && !temporary_id.is_empty()
                    {
                        // A stale temporary file may contain a draft. Remove
                        // it only while the old layout's token lock is held.
                        match try_with_legacy_flat_token_lock(&self.dir, token, || {
                            if !file_is_older_than(&path, TEMP_FILE_STALE_AFTER) {
                                return Ok(false);
                            }
                            match fs::remove_file(&path) {
                                Ok(()) => Ok(true),
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                    Ok(false)
                                }
                                Err(error) => Err(SsrDraftSessionError::Io(error.to_string())),
                            }
                        })? {
                            Some(_) | None => {}
                        }
                    }
                    // Legacy lock files are intentionally retained. Unlinking
                    // a locked inode can split old writers across two locks.
                }
                continue;
            }
            if name == LOCKS_DIR {
                continue;
            } else if name == UNATTRIBUTED_PARTITION || name.starts_with(TENANT_PARTITION_PREFIX) {
                pruned += self.prune_partition(&path, now, &mut surviving)?;
            }
        }

        // Global cap first (oldest evicted), then the per-owner cap on the
        // survivors (audit §2.5) — mirroring the KV backend.
        if surviving.len() > self.maximum_entries {
            surviving.sort_by_key(|(_, _, _, age, _, prepared)| (*prepared, *age));
            let excess = (surviving.len() - self.maximum_entries).min(
                surviving
                    .iter()
                    .filter(|(_, _, _, _, _, prepared)| !prepared)
                    .count(),
            );
            let evicted: Vec<(
                PathBuf,
                String,
                u64,
                RecordAge,
                Option<DraftSessionOwner>,
                bool,
            )> = surviving.drain(..excess).collect();
            for (path, token, generation, age, owner, _) in evicted {
                match self.remove_record_if_unchanged(
                    &path,
                    &token,
                    generation,
                    age,
                    owner.as_ref(),
                ) {
                    Ok(true) => pruned += 1,
                    Ok(false) | Err(SsrDraftSessionError::LockTimeout(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }

        let mut per_owner: HashMap<
            (String, String),
            Vec<(
                PathBuf,
                String,
                u64,
                RecordAge,
                Option<DraftSessionOwner>,
                bool,
            )>,
        > = HashMap::new();
        for (path, token, generation, age, owner, prepared) in &surviving {
            if let Some(owner) = owner {
                per_owner
                    .entry((owner.tenant_id.clone(), owner.user_id.clone()))
                    .or_default()
                    .push((
                        path.clone(),
                        token.clone(),
                        *generation,
                        *age,
                        Some(owner.clone()),
                        *prepared,
                    ));
            }
        }
        for (_, mut owned) in per_owner {
            if owned.len() > MAX_DRAFT_SESSIONS_PER_OWNER {
                owned.sort_by_key(|(_, _, _, age, _, prepared)| (*prepared, *age));
                let excess = (owned.len() - MAX_DRAFT_SESSIONS_PER_OWNER).min(
                    owned
                        .iter()
                        .filter(|(_, _, _, _, _, prepared)| !prepared)
                        .count(),
                );
                for (path, token, generation, age, owner, _) in owned.into_iter().take(excess) {
                    match self.remove_record_if_unchanged(
                        &path,
                        &token,
                        generation,
                        age,
                        owner.as_ref(),
                    ) {
                        Ok(true) => pruned += 1,
                        Ok(false) | Err(SsrDraftSessionError::LockTimeout(_)) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }

        // Lock files are stable inodes while a process owns them. Reap idle
        // session and per-owner lock files only after record pruning is
        // complete; active operations are left alone and waiters cannot race
        // the unlink.
        prune_token_lock_files(&self.dir.join(LOCKS_DIR))?;
        Ok(pruned)
    }
}

/// Driver interface for distributed Key-Value stores (Redis, Memcached, KV database table).
pub trait DraftSessionKvDriver: Send + Sync {
    /// Gets raw serialized bytes by key. Returns `None` if key does not exist.
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SsrDraftSessionError>;

    /// Stores raw serialized bytes with an explicit TTL in seconds.
    ///
    /// `cas` is the record's generation; it becomes the key's compare-and-set
    /// token, so a later [`Self::compare_and_set`] against the same generation
    /// succeeds.
    fn set(
        &self,
        key: &str,
        value: &[u8],
        cas: u64,
        ttl_secs: u64,
    ) -> Result<(), SsrDraftSessionError>;

    /// Atomically stores `value` (with CAS token `cas`) only while the key's
    /// current CAS token equals `expected_cas` (audit §4.1).
    ///
    /// `expected_cas: None` means the key must not exist (SETNX-style
    /// create). Returns `Ok(false)` — not an error — when the comparison
    /// fails: the caller lost the race. Redis-style drivers implement this
    /// with WATCH/MULTI or a Lua script; the token is the record generation,
    /// not part of the payload bytes.
    fn compare_and_set(
        &self,
        key: &str,
        expected_cas: Option<u64>,
        value: &[u8],
        cas: u64,
        ttl_secs: u64,
    ) -> Result<bool, SsrDraftSessionError>;

    /// Deletes a key.
    fn delete(&self, key: &str) -> Result<(), SsrDraftSessionError>;

    /// Atomically deletes the key only while its current CAS token equals
    /// `expected_cas`.
    ///
    /// Returns `Ok(false)` — not an error — when the key is absent or holds
    /// another token: the record was replaced or removed after the caller
    /// read it. This is how the backend drops a record it found expired
    /// without removing a commit that landed in between; an unconditional
    /// [`Self::delete`] would discard that commit after it was acknowledged.
    /// Redis-style drivers implement it the same way as
    /// [`Self::compare_and_set`].
    fn compare_and_delete(
        &self,
        key: &str,
        expected_cas: u64,
    ) -> Result<bool, SsrDraftSessionError>;

    /// Scans or lists all keys starting with the given prefix.
    fn scan_keys(&self, prefix: &str) -> Result<Vec<String>, SsrDraftSessionError>;
}

/// Distributed SSR draft session storage backend backed by a Key-Value driver (e.g. Redis or database KV).
#[derive(Clone)]
pub struct ExternalKvDraftSessionBackend {
    driver: Arc<dyn DraftSessionKvDriver>,
    prefix: String,
    ttl: Duration,
    maximum_entries: usize,
}

impl ExternalKvDraftSessionBackend {
    pub const DEFAULT_PREFIX: &'static str = "rustok:draft_sessions:";

    pub fn new(
        driver: Arc<dyn DraftSessionKvDriver>,
        ttl: Duration,
        maximum_entries: usize,
    ) -> Self {
        Self::with_prefix(driver, Self::DEFAULT_PREFIX, ttl, maximum_entries)
    }

    pub fn with_prefix(
        driver: Arc<dyn DraftSessionKvDriver>,
        prefix: impl Into<String>,
        ttl: Duration,
        maximum_entries: usize,
    ) -> Self {
        Self {
            driver,
            prefix: prefix.into(),
            ttl: ttl.max(Duration::from_secs(30)),
            maximum_entries: maximum_entries.max(1),
        }
    }

    pub fn driver(&self) -> &Arc<dyn DraftSessionKvDriver> {
        &self.driver
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    pub fn maximum_entries(&self) -> usize {
        self.maximum_entries
    }

    fn key_for_token(&self, token: &str) -> String {
        format!("{}{}", self.prefix, token.trim())
    }
}

impl PersistentDraftSessionBackend for ExternalKvDraftSessionBackend {
    fn load_record(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<PersistentDraftSessionRecord>, SsrDraftSessionError> {
        let token = token.trim();
        if token.is_empty() || !FileSsrDraftSessionStore::is_safe_token(token) {
            return Ok(None);
        }
        let key = self.key_for_token(token);
        // An expired record is deleted only while it is still the record
        // that was read. A commit can land between the read and the delete;
        // the key then holds a live record under a newer generation, and the
        // read looks once more instead of deleting it.
        for _ in 0..2 {
            let Some(bytes) = self.driver.get(&key)? else {
                return Ok(None);
            };
            // A record that cannot be parsed is reported, not deleted: the
            // driver removes it when the TTL it was stored with runs out.
            let record = PersistentDraftSessionRecord::decode(&bytes)?;
            record.validate_storage_key(token)?;
            ensure_session_owner(record.owner.as_ref(), owner)?;
            if record.expires_at_unix_secs > current_unix_secs() {
                return Ok(Some(record));
            }
            match self.driver.compare_and_delete(&key, record.generation) {
                Ok(true) => return Ok(None),
                Ok(false) => continue,
                // A failed conditional delete has an ambiguous outcome: a concurrent
                // commit may have replaced the expired generation. Do not report the
                // session as absent when the backend could not confirm the delete.
                Err(error) => return Err(error),
            }
        }
        Err(SsrDraftSessionError::Io(
            "draft session changed repeatedly while loading; retry the request".to_string(),
        ))
    }

    fn save_record(
        &self,
        record: &PersistentDraftSessionRecord,
    ) -> Result<(), SsrDraftSessionError> {
        record.validate()?;
        let mut normalized_record = record.clone();
        normalized_record.format = DRAFT_SESSION_RECORD_FORMAT;
        let record = &normalized_record;
        FileSsrDraftSessionStore::validate_token(&record.token)?;
        let key = self.key_for_token(&record.token);
        let json_bytes = serde_json::to_vec(record)
            .map_err(|e| SsrDraftSessionError::Serialization(e.to_string()))?;
        ensure_record_size(json_bytes.len())?;
        let now = current_unix_secs();
        let remaining_ttl = record.expires_at_unix_secs.saturating_sub(now).max(1);
        self.driver
            .set(&key, &json_bytes, record.generation, remaining_ttl)
    }

    fn compare_and_save_record(
        &self,
        expected: Option<&PersistentDraftSessionRecord>,
        new_record: &PersistentDraftSessionRecord,
    ) -> Result<bool, SsrDraftSessionError> {
        new_record.validate()?;
        let mut normalized_record = new_record.clone();
        normalized_record.format = DRAFT_SESSION_RECORD_FORMAT;
        let new_record = &normalized_record;
        FileSsrDraftSessionStore::validate_token(&new_record.token)?;
        let key = self.key_for_token(&new_record.token);
        let json_bytes = serde_json::to_vec(new_record)
            .map_err(|e| SsrDraftSessionError::Serialization(e.to_string()))?;
        ensure_record_size(json_bytes.len())?;
        let now = current_unix_secs();
        let remaining_ttl = new_record.expires_at_unix_secs.saturating_sub(now).max(1);
        self.driver.compare_and_set(
            &key,
            expected.map(|record| record.generation),
            &json_bytes,
            new_record.generation,
            remaining_ttl,
        )
    }

    fn delete_record(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<(), SsrDraftSessionError> {
        let token = token.trim();
        let Some(record) = self.load_record(token, owner)? else {
            return Ok(());
        };
        ensure_session_owner(record.owner.as_ref(), owner)?;
        ensure_no_prepared_save(&record.operation_receipts)?;
        let key = self.key_for_token(token);
        if self.driver.compare_and_delete(&key, record.generation)? {
            return Ok(());
        }
        // Never retry deletion against a newer generation: the other writer
        // may have just reserved a save or committed new work.
        if let Some(current) = self.load_record(token, owner)? {
            ensure_session_owner(current.owner.as_ref(), owner)?;
            return Err(SsrDraftSessionError::GenerationConflict {
                expected: current.generation,
                actual: record.generation,
            });
        }
        Ok(())
    }

    fn prune_records(
        &self,
        now_unix_secs: u64,
        max_entries: usize,
    ) -> Result<usize, SsrDraftSessionError> {
        let keys = self.driver.scan_keys(&self.prefix)?;
        let mut surviving = Vec::new();
        let mut per_owner: HashMap<(String, String), Vec<(String, u64, bool)>> = HashMap::new();
        let mut deletions: BTreeSet<String> = BTreeSet::new();
        // Generation each key held when it was scanned. A key is deleted
        // only while it still holds that generation, so a session committed
        // during the prune keeps its record.
        let mut scanned: HashMap<String, u64> = HashMap::new();

        for key in keys {
            let Some(bytes) = self.driver.get(&key)? else {
                continue;
            };
            let record = match PersistentDraftSessionRecord::decode(&bytes) {
                Ok(record) => record,
                Err(error) => {
                    tracing::warn!(
                        error = %error,
                        "unreadable draft session record was skipped during prune"
                    );
                    continue;
                }
            };
            let Some(token) = key.strip_prefix(&self.prefix) else {
                continue;
            };
            if let Err(error) = record.validate_storage_key(token) {
                tracing::warn!(
                    error = %error,
                    "draft session key did not match its record during prune"
                );
                continue;
            }
            scanned.insert(key.clone(), record.generation);
            if record.expires_at_unix_secs <= now_unix_secs {
                deletions.insert(key);
            } else {
                let prepared = has_prepared_save(&record.operation_receipts);
                if let Some(owner) = record.owner.as_ref() {
                    per_owner
                        .entry((owner.tenant_id.clone(), owner.user_id.clone()))
                        .or_default()
                        .push((key.clone(), record.expires_at_unix_secs, prepared));
                }
                surviving.push((key, record.expires_at_unix_secs, prepared));
            }
        }

        if surviving.len() > max_entries {
            surviving.sort_by_key(|(_, expires, prepared)| (*prepared, *expires));
            let excess = (surviving.len() - max_entries).min(
                surviving
                    .iter()
                    .filter(|(_, _, prepared)| !prepared)
                    .count(),
            );
            for (key, _, _) in surviving.into_iter().take(excess) {
                deletions.insert(key);
            }
        }

        // Per-owner session cap (audit §2.5): evict the same-owner sessions
        // expiring soonest beyond the cap. Keys already picked by the global
        // cap are deduped by `deletions`, so each prune is counted once.
        for (_, mut owned) in per_owner {
            if owned.len() > MAX_DRAFT_SESSIONS_PER_OWNER {
                owned.sort_by_key(|(_, expires, prepared)| (*prepared, *expires));
                let excess = (owned.len() - MAX_DRAFT_SESSIONS_PER_OWNER)
                    .min(owned.iter().filter(|(_, _, prepared)| !prepared).count());
                for (key, _, _) in owned.into_iter().take(excess) {
                    deletions.insert(key);
                }
            }
        }

        let mut pruned = 0;
        for key in &deletions {
            let Some(generation) = scanned.get(key).copied() else {
                continue;
            };
            match self.driver.compare_and_delete(key, generation) {
                Ok(true) => pruned += 1,
                // Committed or removed since the scan: not this prune's to
                // delete. The next prune judges the record that is there.
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "draft session record could not be pruned");
                }
            }
        }
        Ok(pruned)
    }
}

/// In-memory reference implementation of `DraftSessionKvDriver` for testing and simulations.
#[derive(Clone, Default)]
pub struct MemoryKvDriver {
    entries: Arc<RwLock<HashMap<String, (Vec<u8>, u64, u64)>>>,
}

impl MemoryKvDriver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.read().map(|e| e.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl DraftSessionKvDriver for MemoryKvDriver {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SsrDraftSessionError> {
        let entries = self
            .entries
            .read()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = current_unix_secs();
        if let Some((bytes, _, _)) = entries.get(key).filter(|(_, _, expires)| *expires > now) {
            return Ok(Some(bytes.clone()));
        }
        Ok(None)
    }

    fn set(
        &self,
        key: &str,
        value: &[u8],
        cas: u64,
        ttl_secs: u64,
    ) -> Result<(), SsrDraftSessionError> {
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let expires = current_unix_secs().saturating_add(ttl_secs);
        entries.insert(key.to_string(), (value.to_vec(), cas, expires));
        Ok(())
    }

    fn compare_and_set(
        &self,
        key: &str,
        expected_cas: Option<u64>,
        value: &[u8],
        cas: u64,
        ttl_secs: u64,
    ) -> Result<bool, SsrDraftSessionError> {
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = current_unix_secs();
        let current = entries
            .get(key)
            .filter(|(_, _, expires)| *expires > now)
            .map(|(_, current_cas, _)| *current_cas);
        if current != expected_cas {
            return Ok(false);
        }
        let expires = now.saturating_add(ttl_secs);
        entries.insert(key.to_string(), (value.to_vec(), cas, expires));
        Ok(true)
    }

    fn delete(&self, key: &str) -> Result<(), SsrDraftSessionError> {
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        entries.remove(key);
        Ok(())
    }

    fn compare_and_delete(
        &self,
        key: &str,
        expected_cas: u64,
    ) -> Result<bool, SsrDraftSessionError> {
        let mut entries = self
            .entries
            .write()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        let now = current_unix_secs();
        let matches = entries.get(key).is_some_and(|(_, current_cas, expires)| {
            *expires > now && *current_cas == expected_cas
        });
        if matches {
            entries.remove(key);
        }
        Ok(matches)
    }

    fn scan_keys(&self, prefix: &str) -> Result<Vec<String>, SsrDraftSessionError> {
        let entries = self
            .entries
            .read()
            .map_err(|_| SsrDraftSessionError::Poisoned)?;
        Ok(entries
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect())
    }
}

#[derive(Clone)]
pub struct DurableSsrDraftSessionStore {
    memory: InMemorySsrDraftSessionStore,
    backend: Arc<dyn PersistentDraftSessionBackend>,
    file: Option<FileSsrDraftSessionStore>,
}

impl DurableSsrDraftSessionStore {
    pub fn new(memory: InMemorySsrDraftSessionStore, file: FileSsrDraftSessionStore) -> Self {
        Self {
            memory,
            backend: Arc::new(file.clone()),
            file: Some(file),
        }
    }

    pub fn with_backend(
        memory: InMemorySsrDraftSessionStore,
        backend: Arc<dyn PersistentDraftSessionBackend>,
    ) -> Self {
        Self {
            memory,
            backend,
            file: None,
        }
    }

    pub fn distributed(
        memory: InMemorySsrDraftSessionStore,
        driver: Arc<dyn DraftSessionKvDriver>,
        ttl: Duration,
        maximum_entries: usize,
    ) -> Self {
        Self::with_backend(
            memory,
            Arc::new(ExternalKvDraftSessionBackend::new(
                driver,
                ttl,
                maximum_entries,
            )),
        )
    }

    pub fn editor_default() -> Self {
        Self::new(
            InMemorySsrDraftSessionStore::editor_default(),
            FileSsrDraftSessionStore::editor_default(),
        )
    }

    pub fn memory(&self) -> &InMemorySsrDraftSessionStore {
        &self.memory
    }

    pub fn backend(&self) -> &Arc<dyn PersistentDraftSessionBackend> {
        &self.backend
    }

    pub fn file(&self) -> Option<&FileSsrDraftSessionStore> {
        self.file.as_ref()
    }

    /// Shared commit path; `runtime_context: None` keeps the stored context
    /// (audit §6.5), `Some` replaces it.
    fn commit_internal(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Option<Value>,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        let token = token.map(str::trim).filter(|t| !t.is_empty());
        let persistent_record = if let Some(tok) = token {
            self.backend.load_record(tok, owner)?
        } else {
            None
        };
        if let (Some(tok), Some(persistent_record)) = (token, persistent_record.as_ref()) {
            persistent_record.validate()?;
            persistent_record.validate_storage_key(tok)?;
            ensure_same_draft_document(&persistent_record.controller, &controller)?;
            ensure_session_owner(persistent_record.owner.as_ref(), owner)?;
            ensure_no_prepared_save(&persistent_record.operation_receipts)?;
            if expected_generation.is_some_and(|expected| expected != persistent_record.generation)
            {
                return Err(SsrDraftSessionError::GenerationConflict {
                    expected: persistent_record.generation,
                    actual: expected_generation.unwrap_or_default(),
                });
            }
        }
        // Stage the candidate only in local variables. The persistent backend,
        // not the memory tier, owns the generation and runtime context.
        let generation = match persistent_record.as_ref() {
            Some(record) => record
                .generation
                .checked_add(1)
                .ok_or(SsrDraftSessionError::GenerationExhausted)?,
            None => 1,
        };
        let committed = SsrDraftSessionSnapshot {
            token: persistent_record
                .as_ref()
                .map(|record| record.token.clone())
                .unwrap_or_else(|| Uuid::new_v4().simple().to_string()),
            generation,
            controller,
            runtime_context: runtime_context
                .or_else(|| {
                    persistent_record
                        .as_ref()
                        .map(|record| record.runtime_context.clone())
                })
                .unwrap_or_else(InMemorySsrDraftSessionStore::empty_context),
            owner: owner.cloned().or_else(|| {
                persistent_record
                    .as_ref()
                    .and_then(|record| record.owner.clone())
            }),
        };
        let record = PersistentDraftSessionRecord {
            format: DRAFT_SESSION_RECORD_FORMAT,
            token: committed.token.clone(),
            generation: committed.generation,
            controller: committed.controller.clone(),
            runtime_context: committed.runtime_context.clone(),
            owner: committed.owner.clone(),
            expires_at_unix_secs: current_unix_secs().saturating_add(self.memory.ttl().as_secs()),
            operation_receipts: persistent_record
                .as_ref()
                .map(|record| record.operation_receipts.clone())
                .unwrap_or_default(),
        };
        record.validate()?;
        // Compare-and-set closes the TOCTOU window: another pod may have
        // committed the same generation between our load and this write
        // (audit §4.1). On a lost race, restore the authoritative record into
        // the memory cache and report the conflict instead of overwriting.
        let stored = match self
            .backend
            .compare_and_save_record(persistent_record.as_ref(), &record)
        {
            Ok(stored) => stored,
            Err(error) => {
                // An I/O error may itself have an ambiguous commit outcome.
                // Drop the cache entry so the next read observes the backend.
                self.forget_unpersisted(&committed.token);
                return Err(error);
            }
        };
        if !stored {
            let current = match self.backend.load_record(&committed.token, owner) {
                Ok(current) => current,
                Err(error) => {
                    self.forget_unpersisted(&committed.token);
                    return Err(error);
                }
            };
            if let Some(record) = current.as_ref() {
                record.validate()?;
                record.validate_storage_key(&committed.token)?;
            }
            let current_generation = current
                .as_ref()
                .map(|record| record.generation)
                .unwrap_or_default();
            match current {
                Some(current) => self.memory.insert_snapshot(SsrDraftSessionSnapshot {
                    token: current.token,
                    generation: current.generation,
                    controller: current.controller,
                    runtime_context: current.runtime_context,
                    owner: current.owner,
                })?,
                // The record disappeared between the two backend calls.
                None => self.forget_unpersisted(&committed.token),
            }
            return Err(SsrDraftSessionError::GenerationConflict {
                expected: current_generation,
                actual: expected_generation.unwrap_or_default(),
            });
        }
        self.memory.insert_snapshot(committed.clone())?;
        Ok(committed)
    }

    /// Drops a cache entry after an unconfirmed backend write. A
    /// failure here is logged, not returned: the caller is already reporting
    /// the backend error that caused it.
    fn forget_unpersisted(&self, token: &str) {
        if let Err(error) = self.memory.evict(token) {
            tracing::warn!(
                error = %error,
                "draft session that was not persisted stayed in the memory cache"
            );
        }
    }
}

impl Default for DurableSsrDraftSessionStore {
    fn default() -> Self {
        Self::editor_default()
    }
}

impl SsrDraftSessionStore for DurableSsrDraftSessionStore {
    fn supports_operation_receipts(&self) -> bool {
        true
    }

    fn admit_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        expected_generation: u64,
        operation_id: &str,
        request_hash: &str,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        let record = self
            .backend
            .load_record(token, owner)?
            .ok_or(SsrDraftSessionError::DraftUnavailable)?;
        record.validate()?;
        record.validate_storage_key(token)?;
        if record.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: record.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(record.owner.as_ref(), owner)?;
        admit_operation_receipt(
            &record.operation_receipts,
            record.generation,
            expected_generation,
            operation_id,
            request_hash,
        )
    }

    fn lookup_operation_receipt(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: Option<&str>,
    ) -> Result<Option<Value>, SsrDraftSessionError> {
        validate_operation_id(operation_id)?;
        let Some(record) = self.backend.load_record(token, owner)? else {
            return Ok(None);
        };
        record.validate()?;
        record.validate_storage_key(token)?;
        if record.controller.page_id() != page_id {
            return Err(SsrDraftSessionError::PageMismatch {
                expected: record.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(record.owner.as_ref(), owner)?;
        match request_hash {
            Some(hash) => {
                check_operation_receipt_hash(&record.operation_receipts, operation_id, hash)
            }
            None => Ok(lookup_operation_receipt(
                &record.operation_receipts,
                operation_id,
            )),
        }
    }

    fn commit_with_operation_receipt(
        &self,
        token: &str,
        expected_generation: u64,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
        operation_id: &str,
        request_hash: &str,
        response: Value,
    ) -> Result<SsrDraftOperationCommit, SsrDraftSessionError> {
        validate_operation_receipt_input(operation_id, request_hash, &response)?;
        let token = token.trim();
        if !FileSsrDraftSessionStore::is_safe_token(token) {
            return Err(SsrDraftSessionError::OperationReceiptRequiresSession);
        }
        let Some(expected_record) = self.backend.load_record(token, owner)? else {
            return Err(SsrDraftSessionError::DraftUnavailable);
        };
        expected_record.validate()?;
        expected_record.validate_storage_key(token)?;
        ensure_same_draft_document(&expected_record.controller, &controller)?;
        ensure_session_owner(expected_record.owner.as_ref(), owner)?;
        let completion = receipt_completion_index(
            &expected_record.operation_receipts,
            expected_record.generation,
            expected_generation,
            operation_id,
            request_hash,
            &response,
        )?;
        if completion.is_none()
            && let Some(replayed) = check_operation_receipt_hash(
                &expected_record.operation_receipts,
                operation_id,
                request_hash,
            )?
        {
            return Ok(SsrDraftOperationCommit::Replayed(replayed));
        }
        if expected_record.generation != expected_generation {
            return Err(SsrDraftSessionError::GenerationConflict {
                expected: expected_record.generation,
                actual: expected_generation,
            });
        }
        if completion.is_none()
            && expected_record.operation_receipts.len() >= MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION
        {
            return Err(SsrDraftSessionError::OperationReceiptCapacity {
                maximum: MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION,
            });
        }
        let controller_page_id = controller.page_id().to_string();
        let controller_locale = controller.document_locale().map(str::to_owned);
        let generation = expected_record
            .generation
            .checked_add(1)
            .ok_or(SsrDraftSessionError::GenerationExhausted)?;
        let mut new_record = expected_record.clone();
        new_record.format = DRAFT_SESSION_RECORD_FORMAT;
        new_record.generation = generation;
        new_record.controller = controller;
        new_record.runtime_context = runtime_context;
        if owner.is_some() {
            new_record.owner = owner.cloned();
        }
        let receipt = SsrDraftOperationReceipt {
            operation_id: operation_id.to_string(),
            request_hash: request_hash.to_string(),
            generation,
            response,
        };
        if let Some(index) = completion {
            new_record.operation_receipts[index] = receipt;
        } else {
            new_record.operation_receipts.push(receipt);
        }
        new_record.expires_at_unix_secs =
            current_unix_secs().saturating_add(self.memory.ttl().as_secs());
        new_record.validate()?;
        let snapshot = SsrDraftSessionSnapshot {
            token: new_record.token.clone(),
            generation,
            controller: new_record.controller.clone(),
            runtime_context: new_record.runtime_context.clone(),
            owner: new_record.owner.clone(),
        };
        match self
            .backend
            .compare_and_save_record(Some(&expected_record), &new_record)?
        {
            true => {
                self.memory.insert_snapshot(snapshot.clone())?;
                Ok(SsrDraftOperationCommit::Committed(snapshot))
            }
            false => {
                let Some(current) = self.backend.load_record(token, owner)? else {
                    self.memory.evict(token)?;
                    return Err(SsrDraftSessionError::DraftUnavailable);
                };
                current.validate()?;
                current.validate_storage_key(token)?;
                if current.controller.page_id() != controller_page_id {
                    return Err(SsrDraftSessionError::PageMismatch {
                        expected: current.controller.page_id().to_string(),
                        actual: controller_page_id,
                    });
                }
                ensure_session_owner(current.owner.as_ref(), owner)?;
                if current.controller.document_locale() != controller_locale.as_deref() {
                    return Err(SsrDraftSessionError::DocumentLocaleMismatch);
                }
                let current_snapshot = SsrDraftSessionSnapshot {
                    token: current.token.clone(),
                    generation: current.generation,
                    controller: current.controller.clone(),
                    runtime_context: current.runtime_context.clone(),
                    owner: current.owner.clone(),
                };
                self.memory.insert_snapshot(current_snapshot)?;
                if let Some(replayed) = check_operation_receipt_hash(
                    &current.operation_receipts,
                    operation_id,
                    request_hash,
                )? {
                    Ok(SsrDraftOperationCommit::Replayed(replayed))
                } else {
                    Err(SsrDraftSessionError::GenerationConflict {
                        expected: current.generation,
                        actual: expected_generation,
                    })
                }
            }
        }
    }

    fn load(
        &self,
        token: &str,
        page_id: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<Option<SsrDraftSessionSnapshot>, SsrDraftSessionError> {
        // Never return a cached snapshot merely because its generation is
        // greater than or equal to the backend. Concurrent CAS losers (or
        // delayed cache publications) may have a different document at that
        // generation. Ownership and the returned snapshot come from the
        // same authoritative read.
        let Some(record) = self.backend.load_record(token, owner)? else {
            self.memory.evict(token)?;
            return Ok(None);
        };
        record.validate()?;
        record.validate_storage_key(token)?;
        if record.controller.page_id() != page_id {
            self.memory.evict(token)?;
            return Err(SsrDraftSessionError::PageMismatch {
                expected: record.controller.page_id().to_string(),
                actual: page_id.to_string(),
            });
        }
        ensure_session_owner(record.owner.as_ref(), owner)?;
        let snapshot = SsrDraftSessionSnapshot {
            token: record.token,
            generation: record.generation,
            controller: record.controller,
            runtime_context: record.runtime_context,
            owner: record.owner,
        };
        self.memory.insert_snapshot(snapshot.clone())?;
        Ok(Some(snapshot))
    }

    fn commit(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        self.commit_internal(token, expected_generation, controller, None, owner)
    }

    fn commit_with_context(
        &self,
        token: Option<&str>,
        expected_generation: Option<u64>,
        controller: AdminCanvasController,
        runtime_context: Value,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<SsrDraftSessionSnapshot, SsrDraftSessionError> {
        self.commit_internal(
            token,
            expected_generation,
            controller,
            Some(runtime_context),
            owner,
        )
    }

    fn remove(
        &self,
        token: &str,
        owner: Option<&DraftSessionOwner>,
    ) -> Result<(), SsrDraftSessionError> {
        // The backend owns admission and deletion atomically. A stale cache
        // must neither authorize deletion nor veto an authorized removal.
        self.backend.delete_record(token, owner)?;
        self.memory.evict(token)?;
        Ok(())
    }

    /// Entries removed across both tiers (audit §6.6). The memory tier is a
    /// cache of the backend, so a session dropped from both counts twice:
    /// the number reports deleted entries, not distinct sessions.
    fn prune(&self) -> Result<usize, SsrDraftSessionError> {
        let mem = self.memory.prune()?;
        let persistent = self
            .backend
            .prune_records(current_unix_secs(), self.memory.maximum_entries())?;
        Ok(mem.saturating_add(persistent))
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Owner check shared by every store implementation (audit §2.5).
///
/// Attributed records require an exact caller match. An unattributed record
/// may only be used by an unattributed internal caller; an authenticated
/// caller cannot safely infer or claim the legacy record's original owner.
fn ensure_same_draft_document(
    previous: &AdminCanvasController,
    next: &AdminCanvasController,
) -> Result<(), SsrDraftSessionError> {
    if previous.page_id() != next.page_id() {
        return Err(SsrDraftSessionError::PageMismatch {
            expected: previous.page_id().to_string(),
            actual: next.page_id().to_string(),
        });
    }
    if previous.document_locale() != next.document_locale() {
        return Err(SsrDraftSessionError::DocumentLocaleMismatch);
    }
    Ok(())
}

fn ensure_session_owner(
    record_owner: Option<&DraftSessionOwner>,
    caller: Option<&DraftSessionOwner>,
) -> Result<(), SsrDraftSessionError> {
    match (record_owner, caller) {
        (Some(record), Some(caller)) if record == caller => Ok(()),
        (None, None) => Ok(()),
        _ => Err(SsrDraftSessionError::OwnerMismatch),
    }
}

/// Rejects oversized serialized records (audit §2.5). Callers pass the exact
/// byte length they are about to persist, so the limit matches what lands in
/// storage — the file backend writes pretty-printed JSON, the KV backend
/// compact JSON, and only those actual bytes are capped.
fn ensure_record_size(bytes: usize) -> Result<(), SsrDraftSessionError> {
    if bytes > MAX_DRAFT_SESSION_RECORD_BYTES {
        return Err(SsrDraftSessionError::RecordTooLarge {
            bytes,
            maximum: MAX_DRAFT_SESSION_RECORD_BYTES,
        });
    }
    Ok(())
}

/// Reads one record from an already-open file without allocating beyond the
/// persisted record limit. The file handle pins the inode across atomic rename.
fn read_bounded_record(file: fs::File) -> Result<String, SsrDraftSessionError> {
    let file_size = file
        .metadata()
        .map_err(|error| SsrDraftSessionError::Io(error.to_string()))?
        .len();
    ensure_record_size(usize::try_from(file_size).unwrap_or(usize::MAX))?;
    read_bounded_record_from(file, MAX_DRAFT_SESSION_RECORD_BYTES)
}

fn read_bounded_record_from(
    reader: impl Read,
    maximum: usize,
) -> Result<String, SsrDraftSessionError> {
    let mut content = String::new();
    reader
        .take(maximum.saturating_add(1) as u64)
        .read_to_string(&mut content)
        .map_err(|error| SsrDraftSessionError::Io(error.to_string()))?;
    if content.len() > maximum {
        return Err(SsrDraftSessionError::RecordTooLarge {
            bytes: content.len(),
            maximum,
        });
    }
    Ok(content)
}

/// How long an abandoned atomic-write temporary file must remain untouched
/// before a prune pass considers collecting it. The owning token lock is
/// still required before deletion, so a slow live writer is never mistaken
/// for an abandoned one.
const TEMP_FILE_STALE_AFTER: Duration = Duration::from_secs(30);

/// How long a waiter polls for an OS-level token lock before giving up.
#[cfg(not(target_arch = "wasm32"))]
const TOKEN_LOCK_WAIT: Duration = Duration::from_secs(2);

#[cfg(not(target_arch = "wasm32"))]
fn open_lock_file(path: &Path) -> Result<fs::File, std::io::Error> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

#[cfg(not(target_arch = "wasm32"))]
fn try_lock_file(file: &fs::File) -> Result<bool, std::io::Error> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// Acquires the stable lock-directory guard. A caller must hold it while
/// opening a token lock file, and while unlinking one during pruning. A waiter
/// never keeps a token descriptor open after a failed try-lock.
#[cfg(not(target_arch = "wasm32"))]
fn try_acquire_lock_directory_guard(dir: &Path) -> Result<Option<fs::File>, SsrDraftSessionError> {
    let path = dir.join(LOCKS_DIR_GUARD_FILE);
    let guard =
        open_lock_file(&path).map_err(|error| SsrDraftSessionError::Io(error.to_string()))?;
    match try_lock_file(&guard).map_err(|error| SsrDraftSessionError::Io(error.to_string()))? {
        true => Ok(Some(guard)),
        false => Ok(None),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn acquire_lock_directory_guard(
    dir: &Path,
    deadline: Instant,
    token: &str,
) -> Result<fs::File, SsrDraftSessionError> {
    loop {
        if let Some(guard) = try_acquire_lock_directory_guard(dir)? {
            return Ok(guard);
        }
        if Instant::now() >= deadline {
            return Err(SsrDraftSessionError::LockTimeout(token.to_string()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Runs `action` while holding the OS file lock for `token`.
///
/// The stable directory guard serializes opening token lock files with their
/// cleanup. A waiter that cannot acquire a token lock closes its descriptor
/// before releasing the directory guard; therefore pruning can never unlink
/// an inode that a waiter has already opened. The token descriptor itself
/// remains locked for the complete read-check-write action. The operating
/// system releases both locks when a process exits or crashes.
#[cfg(not(target_arch = "wasm32"))]
fn with_token_lock<T>(
    dir: &Path,
    token: &str,
    action: impl FnOnce() -> Result<T, SsrDraftSessionError>,
) -> Result<T, SsrDraftSessionError> {
    FileSsrDraftSessionStore::validate_token(token)?;
    let lock_path = dir.join(format!("{token}.lock"));
    let deadline = Instant::now() + TOKEN_LOCK_WAIT;
    loop {
        let directory_guard = acquire_lock_directory_guard(dir, deadline, token)?;
        let token_lock = open_lock_file(&lock_path)
            .map_err(|error| SsrDraftSessionError::Io(error.to_string()))?;
        match try_lock_file(&token_lock)
            .map_err(|error| SsrDraftSessionError::Io(error.to_string()))?
        {
            true => {
                drop(directory_guard);
                let result = action();
                drop(token_lock);
                return result;
            }
            false => {
                drop(token_lock);
                drop(directory_guard);
                if Instant::now() >= deadline {
                    return Err(SsrDraftSessionError::LockTimeout(token.to_string()));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Attempts a token operation without waiting. Pruning uses this form so
/// one busy editor cannot make a cleanup pass wait for every stale temporary
/// file in its partition.
#[cfg(not(target_arch = "wasm32"))]
fn try_with_token_lock<T>(
    dir: &Path,
    token: &str,
    action: impl FnOnce() -> Result<T, SsrDraftSessionError>,
) -> Result<Option<T>, SsrDraftSessionError> {
    FileSsrDraftSessionStore::validate_token(token)?;
    let Some(directory_guard) = try_acquire_lock_directory_guard(dir)? else {
        return Ok(None);
    };
    let lock_path = dir.join(format!("{token}.lock"));
    let token_lock =
        open_lock_file(&lock_path).map_err(|error| SsrDraftSessionError::Io(error.to_string()))?;
    match try_lock_file(&token_lock).map_err(|error| SsrDraftSessionError::Io(error.to_string()))? {
        true => {
            drop(directory_guard);
            let result = action();
            drop(token_lock);
            result.map(Some)
        }
        false => {
            drop(token_lock);
            drop(directory_guard);
            Ok(None)
        }
    }
}

/// Runs legacy flat-layout cleanup while holding its stable token lock inode.
/// The lock file is intentionally never unlinked, so waiters and old writers
/// continue to coordinate on the same inode.
#[cfg(not(target_arch = "wasm32"))]
fn try_with_legacy_flat_token_lock<T>(
    dir: &Path,
    token: &str,
    action: impl FnOnce() -> Result<T, SsrDraftSessionError>,
) -> Result<Option<T>, SsrDraftSessionError> {
    FileSsrDraftSessionStore::validate_token(token)?;
    let lock_path = dir.join(format!("{token}.lock"));
    let token_lock = match OpenOptions::new().read(true).write(true).open(&lock_path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
    };
    match try_lock_file(&token_lock).map_err(|error| SsrDraftSessionError::Io(error.to_string()))? {
        true => {
            let result = action();
            drop(token_lock);
            result.map(Some)
        }
        false => {
            drop(token_lock);
            Ok(None)
        }
    }
}

/// Removes idle session and per-owner lock files without racing waiters or active holders.
///
/// Every token-lock opener first takes the directory guard. While pruning
/// holds that guard, no new waiter can open a token file; a failed try-lock
/// therefore means a live operation owns it, and a successful try-lock means
/// it is safe to close and unlink the idle file before releasing the guard.
#[cfg(not(target_arch = "wasm32"))]
fn prune_token_lock_files(dir: &Path) -> Result<(), SsrDraftSessionError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
        };
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(token) = file_name.strip_suffix(".lock") else {
            continue;
        };
        if !FileSsrDraftSessionStore::is_safe_token(token) {
            continue;
        }

        let Some(directory_guard) = try_acquire_lock_directory_guard(dir)? else {
            continue;
        };
        let token_lock = match open_lock_file(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                drop(directory_guard);
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "draft session token lock could not be opened for pruning"
                );
                drop(directory_guard);
                continue;
            }
        };
        match try_lock_file(&token_lock) {
            Ok(true) => {
                // Close the unlocked handle before unlinking. The directory
                // guard prevents any other writer from opening this path in
                // the interval between close and remove.
                drop(token_lock);
                if let Err(error) = fs::remove_file(&path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(
                        error = %error,
                        kind = "idle token lock",
                        "draft session file could not be removed"
                    );
                }
            }
            Ok(false) => drop(token_lock),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "draft session token lock could not be checked during pruning"
                );
                drop(token_lock);
            }
        }
        drop(directory_guard);
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn try_with_legacy_flat_token_lock<T>(
    _dir: &Path,
    token: &str,
    _action: impl FnOnce() -> Result<T, SsrDraftSessionError>,
) -> Result<Option<T>, SsrDraftSessionError> {
    FileSsrDraftSessionStore::validate_token(token)?;
    Err(SsrDraftSessionError::Io(
        "file-backed draft session locking is unavailable on wasm32".to_string(),
    ))
}

#[cfg(target_arch = "wasm32")]
fn try_with_token_lock<T>(
    _dir: &Path,
    token: &str,
    _action: impl FnOnce() -> Result<T, SsrDraftSessionError>,
) -> Result<Option<T>, SsrDraftSessionError> {
    FileSsrDraftSessionStore::validate_token(token)?;
    Err(SsrDraftSessionError::Io(
        "file-backed draft session locking is unavailable on wasm32".to_string(),
    ))
}

#[cfg(target_arch = "wasm32")]
fn with_token_lock<T>(
    _dir: &Path,
    token: &str,
    _action: impl FnOnce() -> Result<T, SsrDraftSessionError>,
) -> Result<T, SsrDraftSessionError> {
    FileSsrDraftSessionStore::validate_token(token)?;
    Err(SsrDraftSessionError::Io(
        "file-backed draft session locking is unavailable on wasm32".to_string(),
    ))
}

#[cfg(target_arch = "wasm32")]
fn prune_token_lock_files(_dir: &Path) -> Result<(), SsrDraftSessionError> {
    Err(SsrDraftSessionError::Io(
        "file-backed draft session locking is unavailable on wasm32".to_string(),
    ))
}

/// Whether the caller of [`FileSsrDraftSessionStore::read_located`] holds the
/// lock of the token it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenLock {
    Held,
    NotHeld,
}

/// What became of a record file that looked dead to a reader without the
/// token lock, once it was looked at again under that lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeadRecord {
    /// The session in it was over and this call deleted the file.
    Removed,
    /// The file no longer holds a session that is over: a commit replaced
    /// the record after it was read.
    Replaced,
    /// The record was expired, but deletion failed or the file was already gone.
    Left,
}

/// Outcome of committing an existing session under its token lock: either the
/// commit landed, or the record was absent/expired and the caller's inputs are
/// handed back so a fresh session can be created from them.
enum TokenLockCommit {
    Committed(SsrDraftSessionSnapshot),
    Missing(AdminCanvasController, Option<Value>),
}

/// Eviction order of a file-backed record: expiry first, then the file's
/// modification time. Expiry has one-second resolution, so sessions written
/// within the same second are ordered by the nanosecond timestamp that
/// [`atomic_write_file`] stamps on every record.
type RecordAge = (u64, SystemTime);

/// Stable per-owner lock key used only to serialize the file store's
/// scan-and-evict capacity decision. FNV-1a is not a security primitive here:
/// collisions only serialize unrelated owners; it never authorizes access.
fn owner_cap_lock_token(owner: &DraftSessionOwner) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in owner
        .tenant_id
        .bytes()
        .chain(std::iter::once(0xff))
        .chain(owner.user_id.bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("owner-cap-{hash:016x}")
}

fn record_age(
    path: &Path,
    expires_at_unix_secs: u64,
) -> Result<Option<RecordAge>, SsrDraftSessionError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SsrDraftSessionError::Io(error.to_string())),
    };
    let modified = metadata
        .modified()
        .map_err(|error| SsrDraftSessionError::Io(error.to_string()))?;
    Ok(Some((expires_at_unix_secs, modified)))
}

fn file_is_older_than(path: &Path, age: Duration) -> bool {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed > age)
}

/// Removes a file that is no longer wanted, where a failure must not fail the
/// caller's operation; returns whether this call removed it. A leftover is
/// collected later by `prune`, and the failure is logged: storage that stops
/// accepting deletions fills up.
///
/// The path is deliberately not logged — record and lock file names are
/// session tokens.
fn discard_file(path: &Path, kind: &'static str) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => {
            tracing::warn!(error = %err, kind = %kind, "draft session file could not be removed");
            false
        }
    }
}

/// Deletes `path`, treating "already gone" as success.
fn remove_file_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Makes sure `path` is a directory only this process's user can enter
/// (audit §2.6): created `0700` when missing, tightened to `0700` when it
/// exists with wider permissions.
///
/// A symbolic link is refused — the storage root may live in a shared
/// location such as the OS temp dir, where another local user could plant
/// one. For an unprivileged process the mode is also an ownership check:
/// `chmod` fails for a directory owned by someone else, and a foreign
/// directory that already is `0700` cannot be entered. Neither holds for a
/// privileged process, so the storage root is additionally checked with
/// [`ensure_owned_by_process`].
fn ensure_private_dir(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => restrict_dir_to_owner(path, &meta),
        Ok(_) => Err(not_a_private_dir()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            create_private_dir(path)?;
            // Re-check: the mode is subject to the umask, and another
            // process may have created the path first.
            let meta = fs::symlink_metadata(path)?;
            if !meta.is_dir() {
                return Err(not_a_private_dir());
            }
            restrict_dir_to_owner(path, &meta)
        }
        Err(err) => Err(err),
    }
}

/// Refuses a storage root that belongs to another user (audit §2.6).
///
/// Mode bits do not prove ownership to a privileged process: root can enter
/// and `chmod` anyone's directory, so a directory another local user created
/// ahead of the server — and can therefore still rename, empty, or refill —
/// would pass [`ensure_private_dir`]. The standard library has no `geteuid`,
/// so the process's identity is read off a file it creates here: on the same
/// file system a new file and a directory this process owns carry one uid.
///
/// Only the root needs this. Partitions and the lock directory are created
/// inside it, where nobody else can create anything once it is `0700` and
/// owned by this process.
#[cfg(unix)]
fn ensure_owned_by_process(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    // Named like a temporary record so `prune` collects a probe left behind
    // by a crash between the two calls below.
    let probe = dir.join(format!("probe.tmp.{}", Uuid::new_v4().simple()));
    let probe_uid = private_file_options()
        .open(&probe)
        .and_then(|file| file.metadata())
        .map(|meta| meta.uid());
    // Removed before either result is inspected, so no outcome leaves the
    // probe behind. A root this process cannot delete from is not usable
    // storage either: the creation error, if any, is reported first.
    let removed = remove_file_if_present(&probe);
    let probe_uid = probe_uid?;
    removed?;
    let dir_uid = fs::symlink_metadata(dir)?.uid();
    if probe_uid == dir_uid {
        Ok(())
    } else {
        Err(std::io::Error::other("directory is owned by another user"))
    }
}

#[cfg(not(unix))]
fn ensure_owned_by_process(_dir: &Path) -> std::io::Result<()> {
    // No POSIX owner: access control is inherited from the parent directory,
    // which the operator configures.
    Ok(())
}

fn not_a_private_dir() -> std::io::Error {
    std::io::Error::other("path exists and is not a directory (symbolic links are refused)")
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)
}

#[cfg(unix)]
fn restrict_dir_to_owner(path: &Path, meta: &fs::Metadata) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if meta.permissions().mode() & 0o7777 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn restrict_dir_to_owner(_path: &Path, _meta: &fs::Metadata) -> std::io::Result<()> {
    // No POSIX mode bits: access control is inherited from the parent
    // directory, which the operator configures.
    Ok(())
}

/// Options for creating a new file readable and writable by its owner only.
fn private_file_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Replaces `target` with `content` atomically and durably (audit §2.6).
///
/// The content goes to a private (`0600`) temporary file in the same
/// directory, is flushed to disk, and is then renamed over the target, so a
/// crash leaves either the old record or the new one — never a partial or
/// missing file.
fn atomic_write_file(target: &Path, content: &[u8]) -> std::io::Result<()> {
    let tmp = target.with_extension(format!("tmp.{}", Uuid::new_v4().simple()));
    let written = write_private_file(&tmp, content).and_then(|()| replace_file(&tmp, target));
    if let Err(err) = written {
        // `prune` collects a temporary file that stays behind.
        discard_file(&tmp, "temporary record");
        return Err(err);
    }
    // The record is in place; flushing the directory entry only hardens the
    // rename against power loss. Some file systems cannot sync a directory,
    // and failing the commit now would misreport a write that did land.
    if let Err(err) = sync_parent_dir(target) {
        tracing::warn!(error = %err, "draft session directory entry could not be flushed");
    }
    Ok(())
}

fn write_private_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let mut file = private_file_options().open(path)?;
    file.write_all(content)?;
    // Nanosecond modification time for `RecordAge`: the kernel may stamp
    // writes with a coarse (tick-resolution) clock, which would tie records
    // written in quick succession. Best effort — ordering falls back to the
    // file system's own timestamp.
    if let Err(err) = file.set_modified(SystemTime::now()) {
        tracing::debug!(error = %err, "draft session record keeps the file system timestamp");
    }
    file.sync_all()
}

#[cfg(unix)]
fn replace_file(tmp: &Path, target: &Path) -> std::io::Result<()> {
    // `rename(2)` replaces the target atomically; removing it first would
    // open a window with no record at all.
    fs::rename(tmp, target)
}

#[cfg(not(unix))]
fn replace_file(tmp: &Path, target: &Path) -> std::io::Result<()> {
    if fs::rename(tmp, target).is_ok() {
        return Ok(());
    }
    // Platforms where rename does not replace an existing file.
    remove_file_if_present(target)?;
    fs::rename(tmp, target)
}

#[cfg(unix)]
fn sync_parent_dir(target: &Path) -> std::io::Result<()> {
    match target.parent() {
        Some(parent) => fs::File::open(parent)?.sync_all(),
        None => Ok(()),
    }
}

#[cfg(not(unix))]
fn sync_parent_dir(_target: &Path) -> std::io::Result<()> {
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum SsrDraftSessionError {
    #[error("The draft belongs to a different document locale")]
    DocumentLocaleMismatch,
    #[error("SSR draft session storage lock is poisoned")]
    Poisoned,
    #[error("SSR draft session belongs to page `{expected}`, not `{actual}`")]
    PageMismatch { expected: String, actual: String },
    /// A commit carried a generation that is not the one the session holds.
    ///
    /// The field names read as a validation pair, so read them with the message: `expected` is
    /// the generation the **stored record** holds (what the store expected the caller to send)
    /// and `actual` is the generation the **caller** sent. Every constructor in this crate and in
    /// its consumers uses that order; the values are diagnostics only (the browser receives
    /// `DRAFT_GENERATION_CONFLICT`), so a swap would not mis-behave, it would only mislead an
    /// operator reading the log line.
    #[error("SSR draft session generation conflict: stored `{expected}`, caller sent `{actual}`")]
    GenerationConflict { expected: u64, actual: u64 },
    #[error("SSR draft session token `{0}` is invalid")]
    InvalidToken(String),
    #[error("SSR draft session belongs to another owner")]
    OwnerMismatch,
    #[error("SSR draft session owner is invalid: {0}")]
    InvalidOwner(String),
    #[error("SSR draft session record is {bytes} bytes, above the {maximum} byte limit")]
    RecordTooLarge { bytes: usize, maximum: usize },
    #[error("SSR draft session storage lock for token `{0}` timed out")]
    LockTimeout(String),
    #[error("SSR draft session I/O error: {0}")]
    Io(String),
    #[error("SSR draft session serialization error: {0}")]
    Serialization(String),
    #[error("SSR draft operation id is invalid")]
    InvalidOperationId,
    #[error("SSR draft operation request hash is invalid")]
    InvalidOperationHash,
    #[error("SSR draft operation id was reused with a different request")]
    OperationReceiptConflict,
    #[error(
        "SSR draft has a prepared save; resolve or retry its original operation before editing"
    )]
    OperationReceiptPending,
    #[error("SSR draft operation receipt capacity of {maximum} has been reached")]
    OperationReceiptCapacity { maximum: usize },
    #[error("SSR draft operation receipt is {bytes} bytes, above the {maximum} byte limit")]
    OperationReceiptTooLarge { bytes: usize, maximum: usize },
    #[error("SSR draft store does not support durable operation receipts")]
    OperationReceiptsUnsupported,
    #[error("SSR draft operation receipts require an existing session")]
    OperationReceiptRequiresSession,
    #[error("SSR draft session generation is exhausted")]
    GenerationExhausted,
    #[error("SSR draft session is unavailable or expired")]
    DraftUnavailable,
    /// The stored record was written by a build with a newer record format. The record parses, so
    /// this is not damage: it is a deployment that has to be completed (or rolled back) before
    /// the session can be served.
    #[error(
        "SSR draft session record format {found} is newer than the supported format {supported}"
    )]
    UnsupportedFormat { found: u32, supported: u32 },
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use fly_ui::UiIntent;
    use serde_json::json;

    #[test]
    fn saved_draft_cannot_be_relabelled_or_overwritten_by_another_locale() {
        let store = InMemorySsrDraftSessionStore::editor_default();
        let created = store
            .commit(
                None,
                None,
                controller("home").with_document_locale("fr".into()),
                None,
            )
            .unwrap();
        let token = &created.token;
        let generation = Some(created.generation);
        assert!(matches!(
            store.commit(
                Some(token),
                generation,
                controller("home").with_document_locale("en".into()),
                None
            ),
            Err(SsrDraftSessionError::DocumentLocaleMismatch)
        ));
        assert!(matches!(
            store.commit(Some(token), generation, controller("home"), None),
            Err(SsrDraftSessionError::DocumentLocaleMismatch)
        ));
        let stored = store.load(token, "home", None).unwrap().unwrap();
        assert_eq!(stored.generation, created.generation);
        assert_eq!(stored.controller.document_locale(), Some("fr"));
    }

    fn controller(page_id: &str) -> AdminCanvasController {
        AdminCanvasController::new(
            page_id,
            "rev-1",
            json!({
                "pages": [{
                    "id": page_id,
                    "component": {
                        "id": "root",
                        "type": "wrapper",
                        "components": [{ "id": "hero", "type": "section" }]
                    }
                }]
            }),
        )
        .expect("controller")
    }

    #[test]
    fn session_preserves_editor_history_clipboard_and_runtime_context() {
        let store = InMemorySsrDraftSessionStore::default();
        let mut controller = controller("home");
        controller
            .dispatch(UiIntent::Select(Some("hero".to_string())))
            .unwrap();
        controller.dispatch(UiIntent::CopySelection).unwrap();
        let first = store
            .commit_with_context(
                None,
                None,
                controller,
                json!({ "customer": { "name": "Ada" } }),
                None,
            )
            .expect("create");
        assert!(first.controller.has_clipboard());

        let loaded = store
            .load(&first.token, "home", None)
            .expect("load")
            .expect("session");
        assert_eq!(loaded.generation, 1);
        assert!(loaded.controller.has_clipboard());
        assert_eq!(loaded.runtime_context["customer"]["name"], "Ada");
    }

    #[test]
    fn in_memory_operation_receipt_replays_before_generation_and_rejects_key_reuse() {
        let store = InMemorySsrDraftSessionStore::default();
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("create session");
        let request_hash = "a".repeat(64);
        let response = json!({
            "operation_status": "committed",
            "draft_generation": 2
        });

        let committed = store
            .commit_with_operation_receipt(
                &first.token,
                first.generation,
                first.controller.clone(),
                json!({ "context": "first" }),
                None,
                "operation-123",
                &request_hash,
                response.clone(),
            )
            .expect("commit operation and receipt");
        assert!(matches!(committed, SsrDraftOperationCommit::Committed(_)));

        // A retry with the original generation receives the original result,
        // even though the session has already advanced.
        let replay = store
            .commit_with_operation_receipt(
                &first.token,
                first.generation,
                controller("home"),
                json!({ "context": "ignored-on-replay" }),
                None,
                "operation-123",
                &request_hash,
                json!({ "different": "response" }),
            )
            .expect("replay receipt");
        assert_eq!(replay, SsrDraftOperationCommit::Replayed(response.clone()));
        assert_eq!(
            store
                .lookup_operation_receipt(
                    &first.token,
                    "home",
                    None,
                    "operation-123",
                    Some(&request_hash),
                )
                .expect("lookup"),
            Some(response),
        );
        assert!(matches!(
            store.commit_with_operation_receipt(
                &first.token,
                first.generation,
                controller("home"),
                json!({}),
                None,
                "operation-123",
                &"b".repeat(64),
                json!({}),
            ),
            Err(SsrDraftSessionError::OperationReceiptConflict)
        ));
        assert_eq!(
            store
                .load(&first.token, "home", None)
                .expect("load")
                .unwrap()
                .generation,
            2,
        );
    }

    fn assert_prepared_save_lifecycle(store: &dyn SsrDraftSessionStore) {
        let original = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let hash = "a".repeat(64);
        let marker = json!({"prepared_save": true});
        let prepared = store
            .commit_with_operation_receipt(
                &original.token,
                original.generation,
                original.controller.clone(),
                json!({}),
                None,
                "save-op",
                &hash,
                marker.clone(),
            )
            .expect("prepare");
        let SsrDraftOperationCommit::Committed(prepared) = prepared else {
            panic!("prepare");
        };
        assert_eq!(prepared.generation, original.generation + 1);
        assert_eq!(
            store
                .admit_operation_receipt(
                    &original.token,
                    "home",
                    None,
                    original.generation,
                    "save-op",
                    &hash,
                )
                .expect("retry"),
            Some(marker)
        );
        assert!(matches!(
            store.admit_operation_receipt(
                &original.token,
                "home",
                None,
                prepared.generation,
                "other-op",
                &"b".repeat(64),
            ),
            Err(SsrDraftSessionError::OperationReceiptPending)
        ));
        assert!(matches!(
            store.commit(
                Some(&original.token),
                Some(prepared.generation),
                prepared.controller.clone(),
                None,
            ),
            Err(SsrDraftSessionError::OperationReceiptPending)
        ));
        assert!(matches!(
            store.remove(&original.token, None),
            Err(SsrDraftSessionError::OperationReceiptPending)
        ));
        assert_eq!(
            store
                .lookup_operation_receipt(&original.token, "home", None, "save-op", Some(&hash))
                .expect("receipt preserved"),
            Some(json!({"prepared_save": true}))
        );
        let response = json!({"save_failure": null});
        let done = store
            .commit_with_operation_receipt(
                &original.token,
                prepared.generation,
                prepared.controller.clone(),
                json!({}),
                None,
                "save-op",
                &hash,
                response.clone(),
            )
            .expect("complete");
        let SsrDraftOperationCommit::Committed(done) = done else {
            panic!("complete");
        };
        assert_eq!(done.generation, prepared.generation + 1);
        assert_eq!(
            store
                .lookup_operation_receipt(&original.token, "home", None, "save-op", Some(&hash),)
                .expect("receipt"),
            Some(response)
        );
        assert_eq!(
            store
                .admit_operation_receipt(
                    &original.token,
                    "home",
                    None,
                    done.generation,
                    "other-op",
                    &"b".repeat(64),
                )
                .expect("unfenced"),
            None
        );
        store
            .remove(&original.token, None)
            .expect("remove completed draft");
        assert!(
            store
                .load(&original.token, "home", None)
                .expect("load")
                .is_none()
        );
    }

    #[test]
    fn prepared_save_is_not_evicted_to_make_room_for_another_session() {
        let store = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 1);
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let hash = "a".repeat(64);
        store
            .commit_with_operation_receipt(
                &first.token,
                first.generation,
                first.controller.clone(),
                json!({}),
                None,
                "save-op",
                &hash,
                json!({"prepared_save": true}),
            )
            .expect("prepare");
        assert!(matches!(
            store.commit(None, None, controller("other"), None),
            Err(SsrDraftSessionError::OperationReceiptPending)
        ));
        assert!(
            store
                .load(&first.token, "home", None)
                .expect("load")
                .is_some()
        );
    }

    fn assert_prepared_survives_capacity_prune(store: &dyn SsrDraftSessionStore) {
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let hash = "a".repeat(64);
        store
            .commit_with_operation_receipt(
                &first.token,
                first.generation,
                first.controller.clone(),
                json!({}),
                None,
                "save-op",
                &hash,
                json!({"prepared_save": true}),
            )
            .expect("prepare");
        let other = store
            .commit(None, None, controller("other"), None)
            .expect("other");
        store.prune().expect("prune");
        assert!(
            store
                .load(&first.token, "home", None)
                .expect("load")
                .is_some()
        );
        assert!(
            store
                .load(&other.token, "other", None)
                .expect("load")
                .is_none()
        );
    }

    #[test]
    fn prepared_save_survives_capacity_prune_in_file_and_kv_stores() {
        let dir = std::env::temp_dir().join(format!("fly-prepared-prune-{}", Uuid::new_v4()));
        let file = FileSsrDraftSessionStore::new(&dir, Duration::from_secs(3600), 1).expect("file");
        assert_prepared_survives_capacity_prune(&file);
        std::fs::remove_dir_all(dir).expect("cleanup");
        let durable = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 1),
            Arc::new(MemoryKvDriver::new()),
            Duration::from_secs(3600),
            1,
        );
        assert_prepared_survives_capacity_prune(&durable);
    }

    #[test]
    fn prepared_save_survives_cold_restart_and_concurrent_completion() {
        let driver = Arc::new(MemoryKvDriver::new());
        let make_store = || {
            DurableSsrDraftSessionStore::distributed(
                InMemorySsrDraftSessionStore::default(),
                driver.clone(),
                Duration::from_secs(3600),
                100,
            )
        };
        let store = make_store();
        let original = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let hash = "a".repeat(64);
        let prepared = store
            .commit_with_operation_receipt(
                &original.token,
                original.generation,
                original.controller.clone(),
                json!({"checkpoint": true}),
                None,
                "save-op",
                &hash,
                json!({"prepared_save": true}),
            )
            .expect("prepare");
        let SsrDraftOperationCommit::Committed(prepared) = prepared else {
            panic!("prepare");
        };
        drop(store);
        let left = make_store();
        let right = make_store();
        assert!(left.memory().is_empty().expect("cold cache"));
        assert_eq!(
            left.load(&original.token, "home", None).expect("load"),
            Some(prepared.clone())
        );
        assert_eq!(
            right
                .admit_operation_receipt(
                    &original.token,
                    "home",
                    None,
                    original.generation,
                    "save-op",
                    &hash,
                )
                .expect("admit"),
            Some(json!({"prepared_save": true}))
        );
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let response = json!({"save_failure": null});
        let complete = |store: DurableSsrDraftSessionStore, barrier: Arc<std::sync::Barrier>| {
            barrier.wait();
            store
                .commit_with_operation_receipt(
                    &prepared.token,
                    prepared.generation,
                    prepared.controller.clone(),
                    prepared.runtime_context.clone(),
                    None,
                    "save-op",
                    &hash,
                    response.clone(),
                )
                .expect("complete")
        };
        let results = std::thread::scope(|scope| {
            let left_barrier = barrier.clone();
            let right_barrier = barrier.clone();
            let a = scope.spawn(move || complete(left, left_barrier));
            let b = scope.spawn(move || complete(right, right_barrier));
            [a.join().expect("left"), b.join().expect("right")]
        });
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, SsrDraftOperationCommit::Committed(_)))
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(
                    |r| matches!(r, SsrDraftOperationCommit::Replayed(value) if value == &response)
                )
                .count(),
            1
        );
        let restarted = make_store();
        let final_state = restarted
            .load(&original.token, "home", None)
            .expect("load")
            .expect("session");
        assert_eq!(final_state.generation, prepared.generation + 1);
        assert_eq!(
            restarted
                .lookup_operation_receipt(&original.token, "home", None, "save-op", Some(&hash),)
                .expect("receipt"),
            Some(response)
        );
    }

    #[test]
    fn prepared_save_reserves_and_completes_the_same_receipt() {
        assert_prepared_save_lifecycle(&InMemorySsrDraftSessionStore::default());
        let dir = std::env::temp_dir().join(format!("fly-prepared-{}", Uuid::new_v4()));
        let file =
            FileSsrDraftSessionStore::new(&dir, Duration::from_secs(3600), 100).expect("file");
        assert_prepared_save_lifecycle(&file);
        let durable =
            DurableSsrDraftSessionStore::new(InMemorySsrDraftSessionStore::default(), file);
        assert_prepared_save_lifecycle(&durable);
        std::fs::remove_dir_all(dir).expect("cleanup");
        let distributed = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::default(),
            Arc::new(MemoryKvDriver::new()),
            Duration::from_secs(3600),
            100,
        );
        assert_prepared_save_lifecycle(&distributed);
    }

    #[test]
    fn operation_receipt_capacity_fails_closed_without_evicting_older_acknowledgements() {
        let store = InMemorySsrDraftSessionStore::default();
        assert!(store.supports_operation_receipts());
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let token = first.token.clone();

        for index in 0..MAX_DRAFT_OPERATION_RECEIPTS_PER_SESSION {
            let current = store
                .load(&token, "home", None)
                .expect("load")
                .expect("session");
            let operation_id = format!("operation-{index}");
            let request_hash = format!("{index:064x}");
            store
                .commit_with_operation_receipt(
                    &token,
                    current.generation,
                    current.controller,
                    current.runtime_context,
                    None,
                    &operation_id,
                    &request_hash,
                    json!({ "index": index }),
                )
                .expect("receipt commit");
        }

        let current = store
            .load(&token, "home", None)
            .expect("load")
            .expect("session");
        // Reject a new identity before its caller executes any external side effect.
        assert!(matches!(
            store.admit_operation_receipt(
                &token,
                "home",
                None,
                current.generation,
                "operation-overflow",
                &"f".repeat(64),
            ),
            Err(SsrDraftSessionError::OperationReceiptCapacity { .. })
        ));
        // The full ledger still admits an exact replay, even at a stale generation.
        assert_eq!(
            store
                .admit_operation_receipt(
                    &token,
                    "home",
                    None,
                    first.generation,
                    "operation-0",
                    &format!("{:064x}", 0),
                )
                .expect("replay admission"),
            Some(json!({ "index": 0 })),
        );
        let overflow = store.commit_with_operation_receipt(
            &token,
            current.generation,
            current.controller,
            current.runtime_context,
            None,
            "operation-overflow",
            &"f".repeat(64),
            json!({ "overflow": true }),
        );
        assert!(matches!(
            overflow,
            Err(SsrDraftSessionError::OperationReceiptCapacity { .. })
        ));
        assert_eq!(
            store
                .lookup_operation_receipt(&token, "home", None, "operation-0", None,)
                .expect("oldest receipt remains"),
            Some(json!({ "index": 0 })),
        );
    }

    #[test]
    fn durable_operation_receipt_survives_store_restart() {
        let temp_dir = std::env::temp_dir().join(format!(
            "rustok_draft_receipt_restart_{}",
            Uuid::new_v4().simple()
        ));
        let file = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("file store");
        let store = DurableSsrDraftSessionStore::new(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            file,
        );
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let request_hash = "c".repeat(64);
        let response = json!({ "result": { "revision_id": "rev-2" } });
        let committed = store
            .commit_with_operation_receipt(
                &first.token,
                first.generation,
                first.controller,
                json!({}),
                None,
                "operation-restart",
                &request_hash,
                response.clone(),
            )
            .expect("commit");
        assert!(matches!(committed, SsrDraftOperationCommit::Committed(_)));
        drop(store);

        let restarted = DurableSsrDraftSessionStore::new(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
                .expect("restarted file store"),
        );
        assert_eq!(
            restarted
                .lookup_operation_receipt(&first.token, "home", None, "operation-restart", None,)
                .expect("lookup after restart"),
            Some(response),
        );
        assert_eq!(
            restarted
                .load(&first.token, "home", None)
                .expect("load after restart")
                .expect("session")
                .generation,
            2,
        );
        drop(restarted);
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn independent_durable_stores_converge_on_one_concurrent_operation_receipt() {
        let temp_dir = std::env::temp_dir().join(format!(
            "rustok_draft_receipt_race_{}",
            Uuid::new_v4().simple()
        ));
        let make_store = || {
            DurableSsrDraftSessionStore::new(
                InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
                FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
                    .expect("file store"),
            )
        };
        let first_store = Arc::new(make_store());
        let second_store = Arc::new(make_store());
        let first = first_store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let request_hash = "d".repeat(64);
        let response = json!({ "operation_status": "committed" });
        let token = first.token.clone();
        let generation = first.generation;
        let left_store = first_store.clone();
        let right_store = second_store.clone();
        let left_token = token.clone();
        let right_token = token.clone();
        let left_hash = request_hash.clone();
        let right_hash = request_hash.clone();
        let left_response = response.clone();
        let right_response = response.clone();
        let left_controller = first.controller.clone();
        let right_controller = first.controller.clone();

        let left = std::thread::spawn(move || {
            left_store.commit_with_operation_receipt(
                &left_token,
                generation,
                left_controller,
                json!({}),
                None,
                "operation-race",
                &left_hash,
                left_response,
            )
        });
        let right = std::thread::spawn(move || {
            right_store.commit_with_operation_receipt(
                &right_token,
                generation,
                right_controller,
                json!({}),
                None,
                "operation-race",
                &right_hash,
                right_response,
            )
        });
        let outcomes = [
            left.join().expect("left thread"),
            right.join().expect("right thread"),
        ];
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Ok(SsrDraftOperationCommit::Committed(_))))
                .count(),
            1,
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, Ok(SsrDraftOperationCommit::Replayed(_))))
                .count(),
            1,
        );
        assert_eq!(
            second_store
                .lookup_operation_receipt(
                    &token,
                    "home",
                    None,
                    "operation-race",
                    Some(&request_hash),
                )
                .expect("durable receipt"),
            Some(response),
        );
        drop(first_store);
        drop(second_store);
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn ordinary_commit_preserves_existing_runtime_context() {
        let store = InMemorySsrDraftSessionStore::default();
        let first = store
            .commit_with_context(None, None, controller("home"), json!({ "value": 42 }), None)
            .expect("create");
        let second = store
            .commit(
                Some(&first.token),
                Some(first.generation),
                first.controller,
                None,
            )
            .expect("update controller");
        assert_eq!(second.runtime_context["value"], 42);
    }

    #[test]
    fn optimistic_generation_rejects_parallel_commit() {
        let store = InMemorySsrDraftSessionStore::default();
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let second = store
            .commit(
                Some(&first.token),
                Some(first.generation),
                first.controller.clone(),
                None,
            )
            .expect("update");
        assert_eq!(second.generation, 2);
        assert!(matches!(
            store.commit(
                Some(&first.token),
                Some(first.generation),
                first.controller,
                None,
            ),
            Err(SsrDraftSessionError::GenerationConflict { .. })
        ));
    }

    fn assert_exhausted_generation_is_immutable(store: &dyn SsrDraftSessionStore, token: &str) {
        let before = store
            .load(token, "home", None)
            .expect("load")
            .expect("session");
        assert_eq!(before.generation, u64::MAX);
        let mut edited = before.controller.clone();
        edited
            .dispatch(UiIntent::Select(Some("hero".to_string())))
            .expect("select");
        for expected in [Some(u64::MAX), None] {
            assert!(matches!(
                store.commit_with_context(
                    Some(token),
                    expected,
                    edited.clone(),
                    json!({"changed": true}),
                    None
                ),
                Err(SsrDraftSessionError::GenerationExhausted)
            ));
            let after = store
                .load(token, "home", None)
                .expect("load")
                .expect("session");
            assert_eq!(after.generation, before.generation);
            assert_eq!(after, before, "failed commit changed the stored session");
        }
    }

    #[test]
    fn ordinary_commits_fail_closed_at_exhausted_generation() {
        let memory = InMemorySsrDraftSessionStore::default();
        let first = memory
            .commit(None, None, controller("home"), None)
            .expect("create");
        memory
            .entries
            .write()
            .expect("entries")
            .get_mut(&first.token)
            .expect("entry")
            .generation = u64::MAX;
        assert_exhausted_generation_is_immutable(&memory, &first.token);

        let dir = temp_store_dir();
        let file = file_store(&dir);
        let first = file
            .commit(None, None, controller("home"), None)
            .expect("create");
        let mut record = file
            .load_record(&first.token, None)
            .expect("load")
            .expect("record");
        record.generation = u64::MAX;
        file.save_record(&record)
            .expect("seed exhausted generation");
        assert_exhausted_generation_is_immutable(&file, &first.token);
        let durable =
            DurableSsrDraftSessionStore::new(InMemorySsrDraftSessionStore::default(), file);
        assert_exhausted_generation_is_immutable(&durable, &first.token);
        fs::remove_dir_all(dir).expect("cleanup");
    }

    fn assert_receipt_generation_exhaustion_is_immutable(
        store: &dyn SsrDraftSessionStore,
        token: &str,
        generation: u64,
        operation_id: &str,
        response: Value,
    ) {
        let before = store
            .load(token, "home", None)
            .expect("load")
            .expect("session");
        assert_eq!(before.generation, generation);
        let request_hash = "a".repeat(64);
        assert!(matches!(
            store.commit_with_operation_receipt(
                token,
                generation,
                before.controller.clone(),
                before.runtime_context.clone(),
                before.owner.as_ref(),
                operation_id,
                &request_hash,
                response,
            ),
            Err(SsrDraftSessionError::GenerationExhausted)
        ));
        let after = store
            .load(token, "home", None)
            .expect("load")
            .expect("session");
        assert_eq!(
            after, before,
            "failed receipt commit changed the stored session"
        );
    }

    #[test]
    fn receipt_commits_fail_closed_at_generation_exhaustion() {
        let memory = InMemorySsrDraftSessionStore::default();
        let first = memory
            .commit(None, None, controller("home"), None)
            .expect("create");
        memory
            .entries
            .write()
            .expect("entries")
            .get_mut(&first.token)
            .expect("entry")
            .generation = u64::MAX;
        assert_receipt_generation_exhaustion_is_immutable(
            &memory,
            &first.token,
            u64::MAX,
            "overflow-final",
            json!({"saved": true}),
        );
        memory
            .entries
            .write()
            .expect("entries")
            .get_mut(&first.token)
            .expect("entry")
            .generation = u64::MAX - 1;
        assert_receipt_generation_exhaustion_is_immutable(
            &memory,
            &first.token,
            u64::MAX - 1,
            "overflow-prepared",
            json!({"prepared_save": true}),
        );

        let dir = temp_store_dir();
        let file = file_store(&dir);
        let first = file
            .commit(None, None, controller("home"), None)
            .expect("create");
        let mut record = file
            .load_record(&first.token, None)
            .expect("load")
            .expect("record");
        record.generation = u64::MAX;
        file.save_record(&record)
            .expect("seed exhausted generation");
        assert_receipt_generation_exhaustion_is_immutable(
            &file,
            &first.token,
            u64::MAX,
            "overflow-final",
            json!({"saved": true}),
        );
        record.generation = u64::MAX - 1;
        file.save_record(&record).expect("seed prepared exhaustion");
        assert_receipt_generation_exhaustion_is_immutable(
            &file,
            &first.token,
            u64::MAX - 1,
            "overflow-prepared",
            json!({"prepared_save": true}),
        );

        let durable =
            DurableSsrDraftSessionStore::new(InMemorySsrDraftSessionStore::default(), file);
        assert_receipt_generation_exhaustion_is_immutable(
            &durable,
            &first.token,
            u64::MAX - 1,
            "overflow-prepared-durable",
            json!({"prepared_save": true}),
        );
        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn session_token_cannot_cross_page_boundary() {
        let store = InMemorySsrDraftSessionStore::default();
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        assert!(matches!(
            store.load(&first.token, "about", None),
            Err(SsrDraftSessionError::PageMismatch { .. })
        ));
    }

    #[test]
    fn file_store_persists_across_restart_and_validates_page() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let store = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("store");
        let mut ctrl = controller("home");
        ctrl.dispatch(UiIntent::Select(Some("hero".to_string())))
            .unwrap();
        ctrl.dispatch(UiIntent::CopySelection).unwrap();

        let committed = store
            .commit_with_context(None, None, ctrl, json!({ "theme": "dark" }), None)
            .expect("commit");

        // Simulate server restart by dropping store and re-instantiating against same dir
        drop(store);
        let restarted_store =
            FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
                .expect("restarted store");
        let loaded = restarted_store
            .load(&committed.token, "home", None)
            .expect("load")
            .expect("snapshot exists");

        assert_eq!(loaded.generation, 1);
        assert!(loaded.controller.has_clipboard());
        assert_eq!(loaded.runtime_context["theme"], "dark");

        // Page mismatch on disk
        assert!(matches!(
            restarted_store.load(&committed.token, "other_page", None),
            Err(SsrDraftSessionError::PageMismatch { .. })
        ));

        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn file_store_rejects_unsafe_tokens() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let store = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("store");
        assert_eq!(store.load("../traversal", "home", None).unwrap(), None);
        assert_eq!(
            store.load("token with spaces!", "home", None).unwrap(),
            None
        );
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn file_store_optimistic_generation_conflict() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let store = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("store");
        let ctrl = controller("home");
        let first = store
            .commit(None, None, ctrl.clone(), None)
            .expect("commit 1");
        assert_eq!(first.generation, 1);

        let second = store
            .commit(
                Some(&first.token),
                Some(first.generation),
                ctrl.clone(),
                None,
            )
            .expect("commit 2");
        assert_eq!(second.generation, 2);

        // Conflict: expected generation 1 when generation is now 2
        assert!(matches!(
            store.commit(Some(&first.token), Some(1), ctrl, None),
            Err(SsrDraftSessionError::GenerationConflict {
                expected: 2,
                actual: 1
            })
        ));
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn durable_store_serves_from_memory_and_survives_cold_restart() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_durable_test_{}", Uuid::new_v4().simple()));
        let file_store = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("file store");
        let mem_store = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100);
        let durable = DurableSsrDraftSessionStore::new(mem_store, file_store);

        let mut ctrl = controller("landing");
        ctrl.dispatch(UiIntent::Select(Some("hero".to_string())))
            .unwrap();
        ctrl.dispatch(UiIntent::CopySelection).unwrap();

        let committed = durable
            .commit_with_context(None, None, ctrl, json!({ "user": "admin" }), None)
            .expect("commit");

        // Immediately available in memory
        assert!(
            durable
                .memory()
                .load(&committed.token, "landing", None)
                .unwrap()
                .is_some()
        );

        // Simulate server process restart: new empty memory store, re-attached to same disk dir
        let cold_memory = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100);
        let reattached_file =
            FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100).expect("file");
        let restarted_durable = DurableSsrDraftSessionStore::new(cold_memory, reattached_file);

        // Cold memory does not have the token initially
        assert!(
            restarted_durable
                .memory()
                .load(&committed.token, "landing", None)
                .unwrap()
                .is_none()
        );

        // Loading via durable store seamlessly retrieves from disk and warms memory
        let loaded = restarted_durable
            .load(&committed.token, "landing", None)
            .expect("load")
            .expect("session");
        assert_eq!(loaded.generation, 1);
        assert_eq!(loaded.runtime_context["user"], "admin");
        assert!(loaded.controller.has_clipboard());

        // Now memory is warmed!
        assert!(
            restarted_durable
                .memory()
                .load(&committed.token, "landing", None)
                .unwrap()
                .is_some()
        );

        // Further commit increments generation across both layers
        let updated = restarted_durable
            .commit(Some(&committed.token), Some(1), loaded.controller, None)
            .expect("second commit");
        assert_eq!(updated.generation, 2);

        // Remove cleans up both
        restarted_durable
            .remove(&committed.token, None)
            .expect("remove");
        assert!(
            restarted_durable
                .load(&committed.token, "landing", None)
                .unwrap()
                .is_none()
        );

        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn distributed_kv_store_multi_pod_simulation() {
        let shared_driver = Arc::new(MemoryKvDriver::new());

        // Pod 1 creates durable store
        let pod1_memory = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100);
        let pod1_store = DurableSsrDraftSessionStore::distributed(
            pod1_memory,
            shared_driver.clone(),
            Duration::from_secs(3600),
            100,
        );

        let mut ctrl = controller("home");
        ctrl.dispatch(UiIntent::Select(Some("hero".to_string())))
            .unwrap();
        ctrl.dispatch(UiIntent::CopySelection).unwrap();

        let committed = pod1_store
            .commit_with_context(None, None, ctrl, json!({ "pod": "pod-1" }), None)
            .expect("pod 1 commit");
        assert_eq!(committed.generation, 1);

        // Pod 2 (with separate in-memory cache) connects to the same shared KV driver
        let pod2_memory = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100);
        let pod2_store = DurableSsrDraftSessionStore::distributed(
            pod2_memory,
            shared_driver.clone(),
            Duration::from_secs(3600),
            100,
        );

        // Pod 2 loads session from distributed KV driver
        let pod2_loaded = pod2_store
            .load(&committed.token, "home", None)
            .expect("pod 2 load")
            .expect("session");
        assert_eq!(pod2_loaded.generation, 1);
        assert_eq!(pod2_loaded.runtime_context["pod"], "pod-1");
        assert!(pod2_loaded.controller.has_clipboard());

        // Pod 2 commits update (generation increments to 2)
        let pod2_updated = pod2_store
            .commit_with_context(
                Some(&committed.token),
                Some(1),
                pod2_loaded.controller,
                json!({ "pod": "pod-2" }),
                None,
            )
            .expect("pod 2 update");
        assert_eq!(pod2_updated.generation, 2);

        // Pod 1 attempts commit with stale generation 1 -> must fail with GenerationConflict!
        let stale_ctrl = controller("home");
        let conflict_result = pod1_store.commit(Some(&committed.token), Some(1), stale_ctrl, None);
        assert!(matches!(
            conflict_result,
            Err(SsrDraftSessionError::GenerationConflict { .. })
        ));

        // Pod 1 can delete the session across the cluster
        pod1_store
            .remove(&committed.token, None)
            .expect("cluster remove");
        assert!(
            pod2_store
                .load(&committed.token, "home", None)
                .unwrap()
                .is_none()
        );
        assert_eq!(shared_driver.len(), 0);
    }

    #[test]
    fn distributed_kv_store_page_isolation_and_pruning() {
        let shared_driver = Arc::new(MemoryKvDriver::new());
        let store = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 10),
            shared_driver.clone(),
            Duration::from_secs(3600),
            10,
        );

        let first = store
            .commit(None, None, controller("catalog"), None)
            .expect("commit");

        // Attempting to load for "checkout" page must yield PageMismatch
        let mismatch = store.load(&first.token, "checkout", None);
        assert!(matches!(
            mismatch,
            Err(SsrDraftSessionError::PageMismatch { expected, actual }) if expected == "catalog" && actual == "checkout"
        ));

        // Pruning works without errors
        let pruned = store.prune().expect("prune");
        assert_eq!(pruned, 0); // Not expired yet
    }

    fn owner(tenant: &str, user: &str) -> DraftSessionOwner {
        DraftSessionOwner {
            tenant_id: tenant.to_string(),
            user_id: user.to_string(),
        }
    }

    #[test]
    fn owner_binding_rejects_foreign_callers() {
        let store = InMemorySsrDraftSessionStore::default();
        let alice = owner("acme", "user-alice");
        let created = store
            .commit(None, None, controller("home"), Some(&alice))
            .expect("create as alice");
        assert_eq!(created.owner.as_ref(), Some(&alice));

        // A different user cannot load, commit, or remove the session —
        // even with the correct token, page, and generation.
        let bob = owner("acme", "user-bob");
        assert!(matches!(
            store.load(&created.token, "home", Some(&bob)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.commit(
                Some(&created.token),
                Some(created.generation),
                controller("home"),
                Some(&bob)
            ),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.remove(&created.token, Some(&bob)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));

        // Cross-tenant is equally rejected, while the owner succeeds.
        let mallory = owner("evil", "user-alice");
        assert!(matches!(
            store.load(&created.token, "home", Some(&mallory)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(
            store
                .load(&created.token, "home", Some(&alice))
                .expect("owner load")
                .is_some()
        );
    }

    #[test]
    fn owner_binding_rejects_authenticated_claims_on_legacy_records() {
        let store = InMemorySsrDraftSessionStore::default();
        let legacy = store
            .commit(None, None, controller("home"), None)
            .expect("legacy create");
        let alice = owner("acme", "user-alice");

        // Unattributed internal callers may still inspect their own legacy record.
        let loaded = store
            .load(&legacy.token, "home", None)
            .expect("unattributed load")
            .expect("legacy session");
        assert!(loaded.owner.is_none());

        // An authenticated caller cannot claim an ownerless record by presenting
        // its token, and cannot update or delete it through an attributed API.
        assert!(matches!(
            store.load(&legacy.token, "home", Some(&alice)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.commit(
                Some(&legacy.token),
                Some(loaded.generation),
                controller("home"),
                Some(&alice),
            ),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.remove(&legacy.token, Some(&alice)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(
            store.load(&legacy.token, "home", None).unwrap().is_some(),
            "a rejected claim must leave the legacy record intact"
        );
    }

    #[test]
    fn durable_store_enforces_owner_on_backend_record() {
        let shared_driver = Arc::new(MemoryKvDriver::new());
        let pod1 = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            shared_driver.clone(),
            Duration::from_secs(3600),
            100,
        );
        let alice = owner("acme", "user-alice");
        let created = pod1
            .commit(None, None, controller("home"), Some(&alice))
            .expect("create");

        // Pod 2 has an empty memory cache: the ownership check must come
        // from the backend record, not the local cache.
        let pod2 = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            shared_driver.clone(),
            Duration::from_secs(3600),
            100,
        );
        let bob = owner("acme", "user-bob");
        assert!(matches!(
            pod2.load(&created.token, "home", Some(&bob)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            pod2.remove(&created.token, Some(&bob)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(
            pod2.load(&created.token, "home", Some(&alice))
                .expect("owner load")
                .is_some()
        );
    }

    #[test]
    fn in_memory_store_caps_sessions_per_owner() {
        let store = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 10_000);
        let alice = owner("acme", "user-alice");
        let mut tokens = Vec::new();
        for _ in 0..(MAX_DRAFT_SESSIONS_PER_OWNER + 2) {
            let created = store
                .commit(None, None, controller("home"), Some(&alice))
                .expect("commit");
            tokens.push(created.token);
        }

        // The oldest sessions of this owner were evicted; only the newest
        // MAX_DRAFT_SESSIONS_PER_OWNER survive.
        let expired = &tokens[..tokens.len() - MAX_DRAFT_SESSIONS_PER_OWNER];
        assert!(!expired.is_empty());
        for token in expired {
            assert!(store.load(token, "home", Some(&alice)).unwrap().is_none());
        }
        for token in &tokens[tokens.len() - MAX_DRAFT_SESSIONS_PER_OWNER..] {
            assert!(store.load(token, "home", Some(&alice)).unwrap().is_some());
        }
    }

    #[test]
    fn file_store_caps_sessions_per_owner() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let store = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 10_000)
            .expect("store");
        let alice = owner("acme", "user-alice");
        let mut tokens = Vec::new();
        for _ in 0..(MAX_DRAFT_SESSIONS_PER_OWNER + 2) {
            let created = store
                .commit(None, None, controller("home"), Some(&alice))
                .expect("commit");
            tokens.push(created.token);
        }
        let expired = &tokens[..tokens.len() - MAX_DRAFT_SESSIONS_PER_OWNER];
        assert!(!expired.is_empty());
        for token in expired {
            assert!(store.load(token, "home", Some(&alice)).unwrap().is_none());
        }
        for token in &tokens[tokens.len() - MAX_DRAFT_SESSIONS_PER_OWNER..] {
            assert!(store.load(token, "home", Some(&alice)).unwrap().is_some());
        }
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn prune_keeps_colon_delimited_owner_pairs_separate_in_file_and_kv_stores() {
        let left = owner("tenant:one", "user");
        let right = owner("tenant", "one:user");

        let dir = std::env::temp_dir().join(format!(
            "rustok_draft_owner_key_{}",
            Uuid::new_v4().simple()
        ));
        let file_store = FileSsrDraftSessionStore::new(&dir, Duration::from_secs(3600), 100)
            .expect("file store");
        let mut file_tokens = Vec::new();
        for _ in 0..5 {
            let created = file_store
                .commit(None, None, controller("home"), Some(&left))
                .expect("left file session");
            file_tokens.push((created.token, left.clone()));
            let created = file_store
                .commit(None, None, controller("home"), Some(&right))
                .expect("right file session");
            file_tokens.push((created.token, right.clone()));
        }
        assert_eq!(file_store.prune().expect("file prune"), 0);
        for (token, owner) in file_tokens {
            assert!(
                file_store
                    .load(&token, "home", Some(&owner))
                    .expect("file load")
                    .is_some()
            );
        }
        drop(fs::remove_dir_all(&dir));

        let driver = Arc::new(MemoryKvDriver::new());
        let kv_store = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            driver,
            Duration::from_secs(3600),
            100,
        );
        let mut kv_tokens = Vec::new();
        for _ in 0..5 {
            let created = kv_store
                .commit(None, None, controller("home"), Some(&left))
                .expect("left kv session");
            kv_tokens.push((created.token, left.clone()));
            let created = kv_store
                .commit(None, None, controller("home"), Some(&right))
                .expect("right kv session");
            kv_tokens.push((created.token, right.clone()));
        }
        assert_eq!(kv_store.prune().expect("kv prune"), 0);
        for (token, owner) in kv_tokens {
            assert!(
                kv_store
                    .backend()
                    .load_record(&token, Some(&owner))
                    .expect("kv backend load")
                    .is_some()
            );
        }
    }

    #[test]
    fn bounded_record_reader_stops_at_the_configured_limit() {
        let content = b"12345";
        assert!(matches!(
            read_bounded_record_from(std::io::Cursor::new(content), 4),
            Err(SsrDraftSessionError::RecordTooLarge {
                bytes: 5,
                maximum: 4
            })
        ));
        assert_eq!(
            read_bounded_record_from(std::io::Cursor::new(b"1234"), 4).expect("record at limit"),
            "1234"
        );
    }

    #[test]
    fn file_store_rejects_oversized_records() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let store = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("store");
        // A runtime context far above MAX_DRAFT_SESSION_RECORD_BYTES must be
        // rejected before it reaches the disk (audit §2.5).
        let oversized = json!({ "blob": "x".repeat(MAX_DRAFT_SESSION_RECORD_BYTES + 1) });
        let created = store.commit_with_context(None, None, controller("home"), oversized, None);
        assert!(matches!(
            created,
            Err(SsrDraftSessionError::RecordTooLarge { .. })
        ));
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn kv_driver_compare_and_set_is_atomic() {
        let driver = MemoryKvDriver::new();
        driver.set("k", b"v1", 1, 3600).expect("set");

        // Matching CAS token wins and bumps the stored token.
        assert!(
            driver
                .compare_and_set("k", Some(1), b"v2", 2, 3600)
                .expect("cas")
        );
        assert_eq!(driver.get("k").unwrap().as_deref(), Some(b"v2".as_slice()));

        // A stale CAS token loses without overwriting.
        assert!(
            !driver
                .compare_and_set("k", Some(1), b"stale", 3, 3600)
                .expect("cas")
        );
        assert_eq!(driver.get("k").unwrap().as_deref(), Some(b"v2".as_slice()));

        // expected None requires the key to be absent (SETNX semantics).
        assert!(
            !driver
                .compare_and_set("k", None, b"create", 1, 3600)
                .expect("cas")
        );
        driver.delete("k").expect("delete");
        assert!(
            driver
                .compare_and_set("k", None, b"created", 1, 3600)
                .expect("cas")
        );
        assert_eq!(
            driver.get("k").unwrap().as_deref(),
            Some(b"created".as_slice())
        );
    }

    #[test]
    fn file_store_commit_race_one_winner() {
        // Two processes share one directory and race on the same token and
        // generation: exactly one commit survives, the loser gets a
        // conflict instead of silently clobbering the winner (audit §4.1).
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let pod1 = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("pod 1 store");
        let pod2 = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("pod 2 store");

        let created = pod1
            .commit(None, None, controller("home"), None)
            .expect("create");
        assert!(
            pod2.load(&created.token, "home", None)
                .expect("load")
                .is_some()
        );

        let first = pod1
            .commit(
                Some(&created.token),
                Some(created.generation),
                controller("home"),
                None,
            )
            .expect("pod 1 wins the race");
        assert_eq!(first.generation, 2);

        let second = pod2.commit(
            Some(&created.token),
            Some(created.generation),
            controller("home"),
            None,
        );
        assert!(matches!(
            second,
            Err(SsrDraftSessionError::GenerationConflict { expected, actual })
                if expected == 2 && actual == 1
        ));

        // The token lock files are cleaned up behind both pods.
        let lock_files = fs::read_dir(&temp_dir)
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(".lock"))
            })
            .count();
        assert_eq!(lock_files, 0);
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn distributed_kv_commit_race_one_winner() {
        // Two pods share one KV driver and race on the same token and
        // generation: the compare-and-set lets exactly one commit through
        // and the loser observes the winner's state (audit §4.1).
        let shared_driver = Arc::new(MemoryKvDriver::new());
        let pod1 = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            shared_driver.clone(),
            Duration::from_secs(3600),
            100,
        );
        let pod2 = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            shared_driver.clone(),
            Duration::from_secs(3600),
            100,
        );

        let created = pod1
            .commit(None, None, controller("home"), None)
            .expect("create");
        let loaded1 = pod1
            .load(&created.token, "home", None)
            .expect("pod 1 load")
            .expect("session");
        let loaded2 = pod2
            .load(&created.token, "home", None)
            .expect("pod 2 load")
            .expect("session");
        assert_eq!(loaded1.generation, loaded2.generation);

        // Both pods commit from the same observed generation. The first
        // compare-and-set wins; the second must fail with a conflict and
        // reseed its memory cache from the authoritative record.
        let winner = pod1
            .commit_with_context(
                Some(&created.token),
                Some(loaded1.generation),
                loaded1.controller,
                json!({ "pod": "pod-1" }),
                None,
            )
            .expect("pod 1 wins the race");
        assert_eq!(winner.generation, 2);

        let loser = pod2.commit_with_context(
            Some(&created.token),
            Some(loaded2.generation),
            loaded2.controller,
            json!({ "pod": "pod-2" }),
            None,
        );
        assert!(matches!(
            loser,
            Err(SsrDraftSessionError::GenerationConflict { expected, actual })
                if expected == 2 && actual == 1
        ));

        // The loser's cache now reflects the winner's committed state.
        let reseeded = pod2
            .load(&created.token, "home", None)
            .expect("pod 2 reload")
            .expect("session");
        assert_eq!(reseeded.generation, 2);
        assert_eq!(reseeded.runtime_context["pod"], "pod-1");
    }

    #[test]
    fn durable_commit_rolls_back_memory_when_backend_rejects() {
        // Even the losing pod's in-memory state must never advance past the
        // authoritative backend record.
        let shared_driver = Arc::new(MemoryKvDriver::new());
        let pod1 = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            shared_driver.clone(),
            Duration::from_secs(3600),
            100,
        );
        let pod2 = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            shared_driver,
            Duration::from_secs(3600),
            100,
        );

        let created = pod1
            .commit(None, None, controller("home"), None)
            .expect("create");
        let loaded2 = pod2
            .load(&created.token, "home", None)
            .expect("pod 2 load")
            .expect("session");

        // Pod 1 advances the backend to generation 2 behind pod 2's back.
        pod1.commit(Some(&created.token), Some(1), controller("home"), None)
            .expect("pod 1 commit");

        // Pod 2 commits from its stale view: the fail-fast check on the
        // reloaded backend record must reject before anything is persisted.
        let loser = pod2.commit(
            Some(&created.token),
            Some(loaded2.generation),
            loaded2.controller,
            None,
        );
        assert!(matches!(
            loser,
            Err(SsrDraftSessionError::GenerationConflict { expected, actual })
                if expected == 2 && actual == 1
        ));

        // Pod 2's next load reflects pod 1's authoritative state.
        let reloaded = pod2
            .load(&created.token, "home", None)
            .expect("pod 2 reload")
            .expect("session");
        assert_eq!(reloaded.generation, 2);
    }

    /// Backend whose writes can be switched off, standing in for a full
    /// disk, a lock timeout or an unreachable KV service.
    struct FlakyBackend {
        inner: ExternalKvDraftSessionBackend,
        fail_writes: std::sync::atomic::AtomicBool,
    }

    impl FlakyBackend {
        fn new() -> Self {
            Self {
                inner: ExternalKvDraftSessionBackend::new(
                    Arc::new(MemoryKvDriver::new()),
                    Duration::from_secs(3600),
                    100,
                ),
                fail_writes: std::sync::atomic::AtomicBool::new(false),
            }
        }

        fn fail_writes(&self, fail: bool) {
            self.fail_writes
                .store(fail, std::sync::atomic::Ordering::SeqCst);
        }

        fn write_gate(&self) -> Result<(), SsrDraftSessionError> {
            if self.fail_writes.load(std::sync::atomic::Ordering::SeqCst) {
                Err(SsrDraftSessionError::Io("backend unavailable".to_string()))
            } else {
                Ok(())
            }
        }
    }

    impl PersistentDraftSessionBackend for FlakyBackend {
        fn load_record(
            &self,
            token: &str,
            owner: Option<&DraftSessionOwner>,
        ) -> Result<Option<PersistentDraftSessionRecord>, SsrDraftSessionError> {
            self.inner.load_record(token, owner)
        }

        fn save_record(
            &self,
            record: &PersistentDraftSessionRecord,
        ) -> Result<(), SsrDraftSessionError> {
            self.write_gate()?;
            self.inner.save_record(record)
        }

        fn compare_and_save_record(
            &self,
            expected: Option<&PersistentDraftSessionRecord>,
            new_record: &PersistentDraftSessionRecord,
        ) -> Result<bool, SsrDraftSessionError> {
            self.write_gate()?;
            self.inner.compare_and_save_record(expected, new_record)
        }

        fn delete_record(
            &self,
            token: &str,
            owner: Option<&DraftSessionOwner>,
        ) -> Result<(), SsrDraftSessionError> {
            self.inner.delete_record(token, owner)
        }

        fn prune_records(
            &self,
            now_unix_secs: u64,
            max_entries: usize,
        ) -> Result<usize, SsrDraftSessionError> {
            self.inner.prune_records(now_unix_secs, max_entries)
        }
    }

    #[test]
    fn durable_load_never_adopts_ahead_or_divergent_cache_state() {
        let driver = Arc::new(MemoryKvDriver::new());
        let store = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 2),
            driver,
            Duration::from_secs(3600),
            2,
        );
        let first = store
            .commit_with_context(
                None,
                None,
                controller("home"),
                json!({"source": "backend"}),
                None,
            )
            .expect("create");
        let other = store
            .commit(None, None, controller("other"), None)
            .expect("other");
        for generation in [first.generation + 1, first.generation] {
            let mut divergent = first.clone();
            divergent.generation = generation;
            divergent.runtime_context = json!({"source": "uncommitted"});
            store
                .memory()
                .insert_snapshot(divergent)
                .expect("seed stale cache");
            let observed = store
                .load(&first.token, "home", None)
                .expect("load")
                .expect("session");
            assert_eq!(observed, first);
            assert_eq!(
                store.memory().generation(&other.token).expect("probe"),
                Some(1)
            );
        }
        let saved = store
            .commit(
                Some(&first.token),
                Some(first.generation),
                first.controller.clone(),
                None,
            )
            .expect("commit");
        assert_eq!(saved.generation, first.generation + 1);
        assert_eq!(saved.runtime_context, first.runtime_context);
    }

    #[test]
    fn durable_commit_that_fails_to_persist_leaves_the_session_usable() {
        // A commit whose backend write fails must not leave the memory tier
        // one generation ahead of the stored record: every later commit of
        // the session would then fail its generation check.
        let backend = Arc::new(FlakyBackend::new());
        let store = DurableSsrDraftSessionStore::with_backend(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            backend.clone(),
        );
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        assert_eq!(created.generation, 1);

        backend.fail_writes(true);
        let failed = store.commit_with_context(
            Some(&created.token),
            Some(1),
            controller("home"),
            json!({ "attempt": "lost" }),
            None,
        );
        assert!(matches!(failed, Err(SsrDraftSessionError::Io(_))));
        assert_eq!(
            store
                .memory()
                .generation(&created.token)
                .expect("memory probe"),
            None,
            "the unpersisted generation must not stay cached"
        );

        // The session is still the stored one, for a reader...
        backend.fail_writes(false);
        let reloaded = store
            .load(&created.token, "home", None)
            .expect("reload")
            .expect("session");
        assert_eq!(reloaded.generation, 1);
        assert!(reloaded.runtime_context.get("attempt").is_none());

        // ...and for the retry of the same commit.
        let retried = store
            .commit_with_context(
                Some(&created.token),
                Some(reloaded.generation),
                controller("home"),
                json!({ "attempt": "kept" }),
                None,
            )
            .expect("retry");
        assert_eq!(retried.generation, 2);
        let stored = store
            .load(&created.token, "home", None)
            .expect("load after retry")
            .expect("session");
        assert_eq!(stored.generation, 2);
        assert_eq!(stored.runtime_context["attempt"], "kept");
    }

    #[test]
    fn durable_create_that_fails_to_persist_leaves_no_session_behind() {
        let backend = Arc::new(FlakyBackend::new());
        let store = DurableSsrDraftSessionStore::with_backend(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            backend.clone(),
        );
        backend.fail_writes(true);
        let failed = store.commit(None, None, controller("home"), None);
        assert!(matches!(failed, Err(SsrDraftSessionError::Io(_))));
        assert!(store.memory().is_empty().expect("memory probe"));
    }

    #[test]
    fn durable_commit_cas_loss_reseeds_memory_from_winner() {
        // Deterministic two-pod write race (audit §4.1): a competing pod
        // commits between this pod's read and its compare-and-set. The CAS
        // must fail, the loser must surface GenerationConflict, and its
        // memory cache must be reseeded from the winner's record.
        use std::sync::atomic::{AtomicBool, Ordering};

        struct RacingKvDriver {
            inner: MemoryKvDriver,
            raced: AtomicBool,
        }

        impl DraftSessionKvDriver for RacingKvDriver {
            fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SsrDraftSessionError> {
                self.inner.get(key)
            }

            fn set(
                &self,
                key: &str,
                value: &[u8],
                cas: u64,
                ttl_secs: u64,
            ) -> Result<(), SsrDraftSessionError> {
                self.inner.set(key, value, cas, ttl_secs)
            }

            fn compare_and_set(
                &self,
                key: &str,
                expected_cas: Option<u64>,
                value: &[u8],
                cas: u64,
                ttl_secs: u64,
            ) -> Result<bool, SsrDraftSessionError> {
                // Right before the first update CAS lands, a competing pod
                // slips its own commit into the store: it commits the same
                // target generation from the same observed state.
                if expected_cas.is_some() && !self.raced.swap(true, Ordering::SeqCst) {
                    let mut record: PersistentDraftSessionRecord =
                        serde_json::from_slice(value).expect("loser record parses");
                    record.runtime_context = json!({ "pod": "pod-1" });
                    let winner_bytes = serde_json::to_vec(&record).expect("winner serializes");
                    self.inner
                        .set(key, &winner_bytes, record.generation, ttl_secs)?;
                }
                self.inner
                    .compare_and_set(key, expected_cas, value, cas, ttl_secs)
            }

            fn delete(&self, key: &str) -> Result<(), SsrDraftSessionError> {
                self.inner.delete(key)
            }

            fn compare_and_delete(
                &self,
                key: &str,
                expected_cas: u64,
            ) -> Result<bool, SsrDraftSessionError> {
                self.inner.compare_and_delete(key, expected_cas)
            }

            fn scan_keys(&self, prefix: &str) -> Result<Vec<String>, SsrDraftSessionError> {
                self.inner.scan_keys(prefix)
            }
        }

        let driver = Arc::new(RacingKvDriver {
            inner: MemoryKvDriver::new(),
            raced: AtomicBool::new(false),
        });
        let store = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            driver,
            Duration::from_secs(3600),
            100,
        );

        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");

        // The competing pod wins the race between our read and our CAS:
        // the store must report the conflict, not overwrite the winner.
        let loser = store.commit_with_context(
            Some(&created.token),
            Some(created.generation),
            controller("home"),
            json!({ "pod": "pod-2" }),
            None,
        );
        assert!(matches!(
            loser,
            Err(SsrDraftSessionError::GenerationConflict { expected, actual })
                if expected == 2 && actual == 1
        ));

        // The loser's memory cache was reseeded from the winner's record.
        let reseeded = store
            .load(&created.token, "home", None)
            .expect("reload")
            .expect("session");
        assert_eq!(reseeded.generation, 2);
        assert_eq!(reseeded.runtime_context["pod"], "pod-1");
    }

    fn record_json(token: &str, generation: u64, expires_at_unix_secs: u64) -> serde_json::Value {
        let record = PersistentDraftSessionRecord {
            format: DRAFT_SESSION_RECORD_FORMAT,
            token: token.to_string(),
            generation,
            controller: controller("home"),
            runtime_context: json!({}),
            owner: None,
            expires_at_unix_secs,
            operation_receipts: Vec::new(),
        };
        serde_json::to_value(&record).expect("json")
    }

    /// Records written before the format field existed must keep working: they are format `0`,
    /// read as-is, and rewritten with the current format by the next commit.
    #[test]
    fn a_record_without_a_format_is_read_as_the_legacy_shape() {
        let mut legacy = record_json("tokLegacy01", 3, 4_000_000_000);
        legacy
            .as_object_mut()
            .expect("object")
            .remove("format")
            .expect("the current shape carries a format");
        let record =
            PersistentDraftSessionRecord::decode(&serde_json::to_vec(&legacy).expect("json"))
                .expect("legacy record");
        assert_eq!(record.format, 0);
        assert_eq!(record.token, "tokLegacy01");
        assert_eq!(record.generation, 3);

        // A current record round-trips with its format.
        let current = PersistentDraftSessionRecord {
            format: DRAFT_SESSION_RECORD_FORMAT,
            token: "tokLegacy01".to_string(),
            generation: 4,
            controller: controller("home"),
            runtime_context: json!({}),
            owner: None,
            expires_at_unix_secs: 4_000_000_000,
            operation_receipts: Vec::new(),
        };
        let decoded =
            PersistentDraftSessionRecord::decode(&serde_json::to_vec(&current).expect("json"))
                .expect("current record");
        assert_eq!(decoded, current);
    }

    #[test]
    fn persisted_receipt_ledgers_reject_corrupt_operation_identities_and_generations() {
        let mut record = record_json("tokLedger01", 5, 4_000_000_000);
        let first = json!({
            "operation_id": "first", "request_hash": "a".repeat(64),
            "generation": 2, "response": {}
        });
        let prepared = json!({
            "operation_id": "second", "request_hash": "b".repeat(64),
            "generation": 5, "response": {"prepared_save": true}
        });
        record["operation_receipts"] = json!([first, prepared]);
        let decode = |value: &Value| {
            PersistentDraftSessionRecord::decode(&serde_json::to_vec(value).expect("json"))
        };
        assert!(decode(&record).is_ok());
        for (path, value) in [
            ("duplicate_id", json!("first")),
            ("future_generation", json!(6)),
            ("older_generation", json!(2)),
            ("invalid_hash", json!("not-a-hash")),
            (
                "oversized_response",
                json!("x".repeat(MAX_DRAFT_OPERATION_RECEIPT_BYTES)),
            ),
            ("old_format", json!(1)),
            ("zero_generation", json!(0)),
        ] {
            let mut corrupted = record.clone();
            match path {
                "duplicate_id" => corrupted["operation_receipts"][1]["operation_id"] = value,
                "future_generation" | "older_generation" => {
                    corrupted["operation_receipts"][1]["generation"] = value;
                }
                "invalid_hash" => corrupted["operation_receipts"][1]["request_hash"] = value,
                "oversized_response" => corrupted["operation_receipts"][1]["response"] = value,
                "old_format" => corrupted["format"] = value,
                "zero_generation" => {
                    corrupted["generation"] = value;
                    corrupted["operation_receipts"] = json!([]);
                }
                _ => unreachable!("all corruption cases are named"),
            }
            assert!(
                matches!(
                    decode(&corrupted),
                    Err(SsrDraftSessionError::Serialization(_))
                ),
                "{path}"
            );
        }
    }

    #[test]
    fn persisted_drafts_reject_inconsistent_document_and_revision_projections() {
        let record = record_json("tokRevision01", 1, 4_000_000_000);
        let decode = |value: &Value| {
            PersistentDraftSessionRecord::decode(&serde_json::to_vec(value).expect("json"))
        };
        assert!(decode(&record).is_ok());
        let mut wrong_hash = record.clone();
        let hash = wrong_hash["controller"]["editor"]["revision"]["project_hash"]
            .as_u64()
            .expect("project hash");
        wrong_hash["controller"]["editor"]["revision"]["project_hash"] = json!(hash ^ 1);
        wrong_hash["controller"]["ui"]["state"]["dirty"]["project_hash"] = json!(hash ^ 1);
        assert!(matches!(
            decode(&wrong_hash),
            Err(SsrDraftSessionError::Serialization(_))
        ));

        for (field, value) in [
            ("command_sequence", json!(1)),
            ("dirty", json!(true)),
            ("save_conflict", json!(true)),
            ("save_failed", json!(true)),
            ("last_acknowledged_revision", json!("different")),
        ] {
            let mut corrupted = record.clone();
            corrupted["controller"]["ui"]["state"]["dirty"][field] = value;
            assert!(
                matches!(
                    decode(&corrupted),
                    Err(SsrDraftSessionError::Serialization(_))
                ),
                "{field}"
            );
        }
        let mut invalid_conflict = record.clone();
        invalid_conflict["controller"]["editor"]["revision"]["save_conflict"] = json!(true);
        invalid_conflict["controller"]["ui"]["state"]["dirty"]["save_conflict"] = json!(true);
        assert!(matches!(
            decode(&invalid_conflict),
            Err(SsrDraftSessionError::Serialization(_))
        ));
    }

    #[test]
    fn prepared_save_receipt_marker_has_one_canonical_shape() {
        let hash = "a".repeat(64);
        assert!(
            validate_operation_receipt_input(
                "prepared-op",
                &hash,
                &json!({ "prepared_save": true }),
            )
            .is_ok()
        );
        for response in [
            json!({ "prepared_save": false }),
            json!({ "prepared_save": "true" }),
            json!({ "prepared_save": true, "extra": 1 }),
        ] {
            assert!(matches!(
                validate_operation_receipt_input("prepared-op", &hash, &response),
                Err(SsrDraftSessionError::Serialization(_))
            ));
        }
    }

    #[test]
    fn format_one_final_receipts_remain_readable_and_upgrade_on_write() {
        let mut legacy = record_json("tokFormatOne", 2, 4_000_000_000);
        legacy["format"] = json!(1);
        legacy["operation_receipts"] = json!([{
            "operation_id": "legacy-final",
            "request_hash": "b".repeat(64),
            "generation": 2,
            "response": { "result": "saved" }
        }]);
        let record =
            PersistentDraftSessionRecord::decode(&serde_json::to_vec(&legacy).expect("json"))
                .expect("format 1 record");
        assert_eq!(record.format, 1);

        let dir = temp_store_dir();
        let store = file_store(&dir);
        store.save_record(&record).expect("upgrade legacy record");
        let upgraded = store
            .load_record("tokFormatOne", None)
            .expect("load")
            .expect("record");
        assert_eq!(upgraded.format, DRAFT_SESSION_RECORD_FORMAT);
        assert_eq!(upgraded.operation_receipts, record.operation_receipts);
        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn legacy_format_cannot_smuggle_operation_receipts() {
        let mut legacy = record_json("tokLegacyReceipts", 2, 4_000_000_000);
        legacy.as_object_mut().expect("object").remove("format");
        legacy["operation_receipts"] = json!([{
            "operation_id": "legacy-op",
            "request_hash": "a".repeat(64),
            "generation": 2,
            "response": {}
        }]);
        assert!(matches!(
            PersistentDraftSessionRecord::decode(&serde_json::to_vec(&legacy).expect("json")),
            Err(SsrDraftSessionError::Serialization(_))
        ));
    }

    #[test]
    fn file_store_rejects_invalid_record_before_persisting_it() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let mut corrupted = record_json("tokWriteBad01", 1, 4_000_000_000);
        let hash = corrupted["controller"]["editor"]["revision"]["project_hash"]
            .as_u64()
            .expect("project hash");
        corrupted["controller"]["editor"]["revision"]["project_hash"] = json!(hash ^ 1);
        corrupted["controller"]["ui"]["state"]["dirty"]["project_hash"] = json!(hash ^ 1);
        // Deserialize the struct directly to simulate an invalid in-process caller;
        // the store's write path must enforce the same invariants as its read path.
        let record: PersistentDraftSessionRecord =
            serde_json::from_value(corrupted).expect("struct deserializes");
        assert!(matches!(
            store.save_record(&record),
            Err(SsrDraftSessionError::Serialization(_))
        ));
        assert!(
            !dir.join(UNATTRIBUTED_PARTITION)
                .join("tokWriteBad01.json")
                .exists()
        );
        fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn file_store_refuses_record_with_a_different_embedded_token() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let partition = dir.join(UNATTRIBUTED_PARTITION);
        fs::create_dir_all(&partition).expect("partition");
        let path = partition.join("tokExpected01.json");
        let bytes =
            serde_json::to_vec(&record_json("tokDifferent01", 1, 4_000_000_000)).expect("json");
        fs::write(&path, &bytes).expect("record");
        assert!(matches!(
            store.load("tokExpected01", "home", None),
            Err(SsrDraftSessionError::Serialization(_))
        ));
        assert_eq!(fs::read(path).expect("record preserved"), bytes);
        fs::remove_dir_all(dir).expect("cleanup");
    }

    /// A future format parses cleanly, so it must not be reported — or treated — as damage. The
    /// error names the versions, and the record stays in storage: the build that wrote it is
    /// still serving the same store.
    #[test]
    fn a_record_of_a_newer_format_is_refused_without_being_treated_as_damage() {
        let mut future = record_json("tokFuture01", 1, 4_000_000_000);
        future
            .as_object_mut()
            .expect("object")
            .insert("format".to_string(), json!(DRAFT_SESSION_RECORD_FORMAT + 1));
        let error =
            PersistentDraftSessionRecord::decode(&serde_json::to_vec(&future).expect("json"))
                .expect_err("a newer format is refused");
        assert!(matches!(
            error,
            SsrDraftSessionError::UnsupportedFormat { found, supported }
                if found == DRAFT_SESSION_RECORD_FORMAT + 1
                    && supported == DRAFT_SESSION_RECORD_FORMAT
        ));

        let truncated = PersistentDraftSessionRecord::decode(b"{ not json")
            .expect_err("damaged bytes are a serialization error");
        assert!(matches!(truncated, SsrDraftSessionError::Serialization(_)));
    }

    /// A newer record must survive a load attempt unchanged: the store may not delete what it
    /// cannot serve, and it must not age it out either.
    #[test]
    fn a_newer_record_is_neither_served_nor_collected() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let store = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("store");
        let mut future = record_json("tokFuture02", 1, 1);
        future
            .as_object_mut()
            .expect("object")
            .insert("format".to_string(), json!(DRAFT_SESSION_RECORD_FORMAT + 1));
        let partition = temp_dir.join(UNATTRIBUTED_PARTITION);
        fs::create_dir_all(&partition).expect("partition");
        let path = partition.join("tokFuture02.json");
        fs::write(&path, serde_json::to_vec(&future).expect("json")).expect("write");

        let error = store
            .load("tokFuture02", "home", None)
            .expect_err("a newer record cannot be served");
        assert!(matches!(
            error,
            SsrDraftSessionError::UnsupportedFormat { .. }
        ));
        assert!(
            path.exists(),
            "a record of a newer build must not be deleted by an older one"
        );

        // `prune` leaves it too, whatever its expiry says.
        let _ = store.prune().expect("prune");
        assert!(path.exists());
        drop(fs::remove_dir_all(&temp_dir));
    }

    #[test]
    fn kv_backend_enforces_owner_on_direct_record_load() {
        let driver = Arc::new(MemoryKvDriver::new());
        let backend = ExternalKvDraftSessionBackend::new(driver, Duration::from_secs(3600), 100);
        let alice = owner("acme", "user-alice");
        let bob = owner("acme", "user-bob");
        let record = PersistentDraftSessionRecord {
            format: DRAFT_SESSION_RECORD_FORMAT,
            token: "tokOWN01".to_string(),
            generation: 1,
            controller: controller("home"),
            runtime_context: json!({}),
            owner: Some(alice.clone()),
            expires_at_unix_secs: current_unix_secs() + 3600,
            operation_receipts: Vec::new(),
        };

        assert!(
            backend
                .compare_and_save_record(None, &record)
                .expect("seed owner-bound record")
        );
        assert!(matches!(
            backend.load_record("tokOWN01", Some(&bob)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert_eq!(
            backend
                .load_record("tokOWN01", Some(&alice))
                .expect("owner load")
                .expect("record")
                .owner,
            Some(alice)
        );
    }

    #[test]
    fn kv_backend_compare_and_save_record_enforces_expected() {
        let driver = Arc::new(MemoryKvDriver::new());
        let backend = ExternalKvDraftSessionBackend::new(driver, Duration::from_secs(3600), 100);
        let base = |generation: u64| PersistentDraftSessionRecord {
            format: DRAFT_SESSION_RECORD_FORMAT,
            token: "tokCAS01".to_string(),
            generation,
            controller: controller("home"),
            runtime_context: json!({ "generation": generation }),
            owner: None,
            expires_at_unix_secs: current_unix_secs() + 3600,
            operation_receipts: Vec::new(),
        };

        // Create: expected None against an absent key wins.
        assert!(
            backend
                .compare_and_save_record(None, &base(1))
                .expect("create cas")
        );
        // Create against an existing key loses.
        assert!(
            !backend
                .compare_and_save_record(None, &base(1))
                .expect("create cas loses")
        );
        // Update with the matching expected generation wins.
        assert!(
            backend
                .compare_and_save_record(Some(&base(1)), &base(2))
                .expect("update cas")
        );
        // Update with a stale expected generation loses.
        assert!(
            !backend
                .compare_and_save_record(Some(&base(1)), &base(3))
                .expect("stale cas loses")
        );
        // The stored record is the winner's.
        let stored = backend
            .load_record("tokCAS01", None)
            .expect("load")
            .expect("record");
        assert_eq!(stored.generation, 2);
    }

    #[test]
    fn file_backend_compare_and_save_record_enforces_expected() {
        let temp_dir =
            std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()));
        let backend = FileSsrDraftSessionStore::new(&temp_dir, Duration::from_secs(3600), 100)
            .expect("store");
        let base =
            |generation: u64, owner: Option<DraftSessionOwner>| PersistentDraftSessionRecord {
                format: DRAFT_SESSION_RECORD_FORMAT,
                token: "tokCAS01".to_string(),
                generation,
                controller: controller("home"),
                runtime_context: json!({ "generation": generation }),
                owner,
                expires_at_unix_secs: current_unix_secs() + 3600,
                operation_receipts: Vec::new(),
            };

        // Create: expected None against an absent record wins.
        assert!(
            backend
                .compare_and_save_record(None, &base(1, None))
                .expect("create cas")
        );
        // Create against an existing record loses.
        assert!(
            !backend
                .compare_and_save_record(None, &base(1, None))
                .expect("create cas loses")
        );
        // Update with the matching expected record wins.
        assert!(
            backend
                .compare_and_save_record(Some(&base(1, None)), &base(2, None))
                .expect("update cas")
        );
        // A stale expected generation loses.
        assert!(
            !backend
                .compare_and_save_record(Some(&base(1, None)), &base(3, None))
                .expect("stale cas loses")
        );
        // A different expected owner loses even with a fresh generation.
        let alice = owner("acme", "user-alice");
        assert!(
            !backend
                .compare_and_save_record(Some(&base(2, Some(alice.clone()))), &base(3, None))
                .expect("owner cas loses")
        );
        // The stored record is the winner's.
        let stored = backend
            .load_record("tokCAS01", None)
            .expect("load")
            .expect("record");
        assert_eq!(stored.generation, 2);
        assert!(stored.owner.is_none());
        drop(fs::remove_dir_all(&temp_dir));
    }

    fn temp_store_dir() -> PathBuf {
        std::env::temp_dir().join(format!("rustok_draft_test_{}", Uuid::new_v4().simple()))
    }

    fn file_store(dir: &Path) -> FileSsrDraftSessionStore {
        FileSsrDraftSessionStore::new(dir, Duration::from_secs(3600), 100).expect("store")
    }

    /// `commit` must keep the stored runtime context and only
    /// `commit_with_context` may replace it — on every store (audit §6.5).
    fn assert_commit_preserves_runtime_context(store: &dyn SsrDraftSessionStore) {
        let alice = owner("acme", "user-alice");
        let created = store
            .commit(None, None, controller("home"), Some(&alice))
            .expect("create");
        assert_eq!(created.runtime_context, json!({}));

        let with_context = store
            .commit_with_context(
                Some(&created.token),
                Some(created.generation),
                controller("home"),
                json!({ "customer": { "name": "Ada" } }),
                Some(&alice),
            )
            .expect("set context");
        let plain = store
            .commit(
                Some(&with_context.token),
                Some(with_context.generation),
                controller("home"),
                Some(&alice),
            )
            .expect("plain commit");
        assert_eq!(plain.generation, 3);
        assert_eq!(plain.runtime_context["customer"]["name"], "Ada");

        let loaded = store
            .load(&plain.token, "home", Some(&alice))
            .expect("load")
            .expect("session");
        assert_eq!(loaded.runtime_context["customer"]["name"], "Ada");

        let replaced = store
            .commit_with_context(
                Some(&plain.token),
                Some(plain.generation),
                controller("home"),
                json!({ "customer": null }),
                Some(&alice),
            )
            .expect("replace context");
        assert_eq!(replaced.runtime_context, json!({ "customer": null }));
    }

    #[test]
    fn commit_preserves_runtime_context_on_every_store() {
        assert_commit_preserves_runtime_context(&InMemorySsrDraftSessionStore::default());

        let file_dir = temp_store_dir();
        assert_commit_preserves_runtime_context(&file_store(&file_dir));
        drop(fs::remove_dir_all(&file_dir));

        let durable_dir = temp_store_dir();
        assert_commit_preserves_runtime_context(&DurableSsrDraftSessionStore::new(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            file_store(&durable_dir),
        ));
        drop(fs::remove_dir_all(&durable_dir));

        assert_commit_preserves_runtime_context(&DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            Arc::new(MemoryKvDriver::new()),
            Duration::from_secs(3600),
            100,
        ));
    }

    #[test]
    fn durable_commit_preserves_context_held_only_by_the_backend() {
        // Pod 2 has never seen the session: the context to preserve exists
        // only in the shared backend, not in its memory tier.
        let shared_driver = Arc::new(MemoryKvDriver::new());
        let pod = |driver: Arc<MemoryKvDriver>| {
            DurableSsrDraftSessionStore::distributed(
                InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
                driver,
                Duration::from_secs(3600),
                100,
            )
        };
        let pod1 = pod(shared_driver.clone());
        let pod2 = pod(shared_driver);
        let created = pod1
            .commit_with_context(None, None, controller("home"), json!({ "cart": 3 }), None)
            .expect("create");
        let committed = pod2
            .commit(
                Some(&created.token),
                Some(created.generation),
                controller("home"),
                None,
            )
            .expect("cold commit");
        assert_eq!(committed.generation, 2);
        assert_eq!(committed.runtime_context["cart"], 3);
    }

    #[test]
    fn in_memory_load_needs_only_the_shared_lock() {
        let store = InMemorySsrDraftSessionStore::default();
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        // While a reader holds the map, `load` — including its TTL refresh —
        // must still complete (audit §5.3). With an exclusive lock it blocks.
        let guard = store.entries.read().expect("read guard");
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker_store = store.clone();
        let token = created.token.clone();
        let worker = std::thread::spawn(move || {
            let loaded = worker_store.load(&token, "home", None);
            let _sent = sender.send(loaded.map(|snapshot| snapshot.map(|s| s.generation)));
        });
        let loaded = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("load must not wait for an exclusive lock");
        drop(guard);
        worker.join().expect("worker");
        assert_eq!(loaded.expect("load"), Some(1));
    }

    #[test]
    fn in_memory_load_extends_ttl_and_generation_probe_does_not() {
        let store = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let deadline = |store: &InMemorySsrDraftSessionStore| {
            store.entries.read().expect("entries")[&created.token]
                .expires_at
                .get()
        };
        let initial = deadline(&store);

        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(store.generation(&created.token).expect("probe"), Some(1));
        assert_eq!(
            deadline(&store),
            initial,
            "the probe must not touch the TTL"
        );
        assert_eq!(store.generation("unknown").expect("probe"), None);

        store
            .load(&created.token, "home", None)
            .expect("load")
            .expect("session");
        assert!(deadline(&store) > initial, "load must extend the TTL");
    }

    #[test]
    fn in_memory_expired_entries_are_invisible_and_reclaimed() {
        let store = InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        // Force the deadline into the past.
        store
            .entries
            .write()
            .expect("entries")
            .get_mut(&created.token)
            .expect("entry")
            .expires_at = EntryDeadline::new(0);
        assert_eq!(
            store.load(&created.token, "home", None).expect("load"),
            None
        );
        assert_eq!(store.generation(&created.token).expect("probe"), None);
        // `load` leaves the reclaim to the exclusive paths.
        assert_eq!(store.len().expect("len"), 1);
        assert_eq!(store.prune().expect("prune"), 1);
        assert!(store.is_empty().expect("empty"));
    }

    #[test]
    fn durable_prune_reports_entries_removed_from_both_tiers() {
        let driver = Arc::new(MemoryKvDriver::new());
        let store = DurableSsrDraftSessionStore::distributed(
            InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
            driver.clone(),
            Duration::from_secs(3600),
            100,
        );
        let first = store
            .commit(None, None, controller("home"), None)
            .expect("first");
        let second = store
            .commit(None, None, controller("home"), None)
            .expect("second");
        assert_eq!(store.prune().expect("nothing expired"), 0);

        // Expire both sessions in the memory tier and one of them in the
        // backend: three entries go, and the count must say so (audit §6.6).
        {
            let mut entries = store.memory().entries.write().expect("entries");
            for entry in entries.values_mut() {
                entry.expires_at = EntryDeadline::new(0);
            }
        }
        let backend = store.backend();
        let mut expired = backend
            .load_record(&first.token, None)
            .expect("load")
            .expect("record");
        expired.expires_at_unix_secs = current_unix_secs().saturating_sub(1);
        let key = format!(
            "{}{}",
            ExternalKvDraftSessionBackend::DEFAULT_PREFIX,
            first.token
        );
        driver
            .set(&key, &serde_json::to_vec(&expired).expect("json"), 1, 3600)
            .expect("overwrite");

        assert_eq!(store.prune().expect("prune"), 3);
        assert!(
            backend
                .load_record(&second.token, None)
                .expect("load")
                .is_some()
        );
    }

    #[test]
    fn file_store_partitions_records_by_tenant() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let alice = owner("acme", "user-alice");
        let carol = owner("Other/Tenant", "user-carol");
        let acme = store
            .commit(None, None, controller("home"), Some(&alice))
            .expect("acme session");
        let other = store
            .commit(None, None, controller("home"), Some(&carol))
            .expect("other session");
        let anonymous = store
            .commit(None, None, controller("home"), None)
            .expect("anonymous session");

        // One directory per tenant; ids are encoded, never used as paths.
        assert!(
            dir.join("t-acme")
                .join(format!("{}.json", acme.token))
                .is_file()
        );
        assert!(
            dir.join("t-_4fther_2f_54enant")
                .join(format!("{}.json", other.token))
                .is_file()
        );
        assert!(
            dir.join("_unattributed")
                .join(format!("{}.json", anonymous.token))
                .is_file()
        );
        // Nothing but directories at the top level: no record, lock, or
        // temporary file of one tenant sits next to another tenant's.
        for entry in fs::read_dir(&dir).expect("read dir").flatten() {
            assert!(
                entry.file_type().expect("file type").is_dir(),
                "{:?}",
                entry.path()
            );
        }

        // A token of another tenant is rejected exactly like in the other
        // stores, for every operation, and stays intact.
        assert!(matches!(
            store.load(&acme.token, "home", Some(&carol)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.commit(Some(&acme.token), Some(1), controller("home"), Some(&carol)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.remove(&acme.token, Some(&carol)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.load(&acme.token, "home", None),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        // Same tenant, different user: also rejected.
        assert!(matches!(
            store.load(&acme.token, "home", Some(&owner("acme", "user-bob"))),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        let loaded = store
            .load(&acme.token, "home", Some(&alice))
            .expect("owner load")
            .expect("session");
        assert_eq!(loaded.generation, 1);

        store
            .remove(&acme.token, Some(&alice))
            .expect("owner remove");
        assert_eq!(
            store.load(&acme.token, "home", Some(&alice)).expect("load"),
            None
        );
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_partition_names_are_injective_and_bounded() {
        let name =
            |tenant: &str| FileSsrDraftSessionStore::partition_name(Some(&owner(tenant, "user")));
        assert_eq!(name("acme-1").expect("slug"), "t-acme-1");
        // Case, separators and the escape character itself are all encoded,
        // so no two tenant ids can meet in one directory.
        let distinct = [
            "acme", "Acme", "ACME", "ac_6de", "ac/me", "../acme", "acme.", "",
        ];
        let names: BTreeSet<String> = distinct
            .iter()
            .map(|tenant| name(tenant).expect("name"))
            .collect();
        assert_eq!(names.len(), distinct.len());
        for encoded in &names {
            assert!(
                encoded.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || b == b'-'
                    || b == b'_')
            );
            assert_ne!(encoded, UNATTRIBUTED_PARTITION);
            assert_ne!(encoded, LOCKS_DIR);
        }
        assert!(matches!(
            name(&"x".repeat(MAX_PARTITION_NAME_BYTES)),
            Err(SsrDraftSessionError::InvalidOwner(_))
        ));
        assert_eq!(
            FileSsrDraftSessionStore::partition_name(None).expect("unattributed"),
            UNATTRIBUTED_PARTITION
        );
    }

    #[test]
    fn file_store_rejects_authenticated_claims_on_unattributed_records() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let legacy = store
            .commit_with_context(
                None,
                None,
                controller("home"),
                json!({ "kept": true }),
                None,
            )
            .expect("unattributed create");
        let file_name = format!("{}.json", legacy.token);
        let alice = owner("acme", "user-alice");

        assert!(matches!(
            store.load(&legacy.token, "home", Some(&alice)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.commit(
                Some(&legacy.token),
                Some(1),
                controller("home"),
                Some(&alice),
            ),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        assert!(matches!(
            store.remove(&legacy.token, Some(&alice)),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));

        // A rejected claim neither moves nor changes the original record.
        assert!(dir.join(UNATTRIBUTED_PARTITION).join(&file_name).is_file());
        assert!(!dir.join("t-acme").join(&file_name).exists());
        let retained = store
            .load(&legacy.token, "home", None)
            .expect("unattributed load")
            .expect("legacy session");
        assert_eq!(retained.runtime_context["kept"], true);
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn durable_file_store_routes_by_tenant_after_cold_restart() {
        let dir = temp_store_dir();
        let alice = owner("acme", "user-alice");
        let durable = |dir: &Path| {
            DurableSsrDraftSessionStore::new(
                InMemorySsrDraftSessionStore::new(Duration::from_secs(3600), 100),
                file_store(dir),
            )
        };
        let created = durable(&dir)
            .commit_with_context(
                None,
                None,
                controller("home"),
                json!({ "n": 1 }),
                Some(&alice),
            )
            .expect("create");

        // A fresh process: nothing in memory, everything from the partition.
        let restarted = durable(&dir);
        assert!(matches!(
            restarted.load(&created.token, "home", Some(&owner("evil", "user-alice"))),
            Err(SsrDraftSessionError::OwnerMismatch)
        ));
        let loaded = restarted
            .load(&created.token, "home", Some(&alice))
            .expect("load")
            .expect("session");
        assert_eq!(loaded.runtime_context["n"], 1);
        let committed = restarted
            .commit(
                Some(&created.token),
                Some(1),
                controller("home"),
                Some(&alice),
            )
            .expect("commit");
        assert_eq!(committed.generation, 2);
        restarted
            .remove(&created.token, Some(&alice))
            .expect("remove");
        assert!(
            !dir.join("t-acme")
                .join(format!("{}.json", created.token))
                .exists()
        );
        drop(fs::remove_dir_all(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn file_store_keeps_directories_and_files_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| {
            fs::symlink_metadata(path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o7777
        };

        // A pre-existing world-readable directory is tightened, not trusted.
        let dir = temp_store_dir();
        fs::create_dir_all(&dir).expect("precreate");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("chmod");
        let store = file_store(&dir);
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(LOCKS_DIR)), 0o700);

        let alice = owner("acme", "user-alice");
        let created = store
            .commit(None, None, controller("home"), Some(&alice))
            .expect("create");
        store
            .commit(
                Some(&created.token),
                Some(1),
                controller("home"),
                Some(&alice),
            )
            .expect("update");
        let partition = dir.join("t-acme");
        assert_eq!(mode(&partition), 0o700);
        assert_eq!(
            mode(&partition.join(format!("{}.json", created.token))),
            0o600
        );

        // Token and directory guard files are private and remain as stable
        // inodes until a later prune can safely reap them.
        with_token_lock(&dir.join(LOCKS_DIR), "tokLOCK01", || {
            assert_eq!(mode(&dir.join(LOCKS_DIR).join("tokLOCK01.lock")), 0o600);
            Ok(())
        })
        .expect("lock");
        assert_eq!(mode(&dir.join(LOCKS_DIR).join(LOCKS_DIR_GUARD_FILE)), 0o600);
        drop(fs::remove_dir_all(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn file_store_checks_the_storage_root_owner_and_leaves_no_probe() {
        // The refusal itself needs a directory owned by another user, which a
        // test cannot create without privileges; this covers the accepting
        // path and that the ownership probe does not stay in the root.
        let dir = temp_store_dir();
        let _store = file_store(&dir);
        ensure_owned_by_process(&dir).expect("own directory is accepted");
        let entries: Vec<String> = fs::read_dir(&dir)
            .expect("read root")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec![LOCKS_DIR.to_string()]);

        // A root the process cannot write to is not usable, hence refused.
        let missing = dir.join("absent");
        assert!(ensure_owned_by_process(&missing).is_err());
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn token_lock_rejects_a_non_file_lock_path() {
        // A directory at the token lock path cannot be opened as a regular
        // lock file, so the operation fails closed instead of running unlocked.
        let dir = temp_store_dir();
        let _store = file_store(&dir);
        let lock_dir = dir.join(LOCKS_DIR);
        let lock = lock_dir.join("tokSTALE01.lock");
        fs::create_dir(&lock).expect("lock path directory");

        let outcome: Result<(), SsrDraftSessionError> =
            with_token_lock(&lock_dir, "tokSTALE01", || {
                panic!("an invalid token lock must not run the action")
            });
        assert!(matches!(outcome, Err(SsrDraftSessionError::Io(_))));
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn token_lock_is_released_when_its_file_handle_is_dropped() {
        let dir = temp_store_dir();
        let _store = file_store(&dir);
        let path = dir.join(LOCKS_DIR).join("tokDROP01.lock");
        let holder = open_lock_file(&path).expect("holder");
        holder.lock().expect("acquire holder lock");
        let contender = open_lock_file(&path).expect("contender");

        assert!(matches!(
            contender.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(holder);
        contender.try_lock().expect("drop releases OS lock");
        drop(contender);
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn prune_never_unlinks_a_token_lock_with_a_waiting_writer() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let lock_dir = dir.join(LOCKS_DIR);
        let token = "tokWAIT01";
        let lock_path = lock_dir.join(format!("{token}.lock"));
        let holder = open_lock_file(&lock_path).expect("holder");
        holder.lock().expect("hold token lock");

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let waiter_lock_dir = lock_dir.clone();
        let waiter = std::thread::spawn(move || {
            started_tx.send(()).expect("started");
            with_token_lock(&waiter_lock_dir, token, || {
                finished_tx.send(()).expect("finished");
                Ok(())
            })
        });
        started_rx.recv().expect("waiter started");
        std::thread::sleep(Duration::from_millis(50));

        store.prune().expect("prune while writer waits");
        assert!(
            lock_path.is_file(),
            "prune must not unlink a lock held by an active writer"
        );

        drop(holder);
        finished_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("waiter acquires the same stable lock inode");
        waiter.join().expect("waiter thread").expect("waiter lock");
        store.prune().expect("reap idle token lock");
        assert!(!lock_path.exists(), "idle token lock is safely reaped");
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn token_lock_is_released_when_an_operation_unwinds() {
        let dir = temp_store_dir();
        let _store = file_store(&dir);
        let lock_dir = dir.join(LOCKS_DIR);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_token_lock(
                &lock_dir,
                "tokPANIC01",
                || -> Result<(), SsrDraftSessionError> {
                    panic!("simulate a process-local panic while the token lock is held");
                },
            )
        }));
        assert!(outcome.is_err());

        with_token_lock(&lock_dir, "tokPANIC01", || Ok(()))
            .expect("unwinding drops the lock descriptor");
        drop(fs::remove_dir_all(&dir));
    }

    #[cfg(unix)]
    #[test]
    fn file_store_refuses_a_symlinked_directory() {
        let real = temp_store_dir();
        fs::create_dir_all(&real).expect("real dir");
        let link = temp_store_dir();
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        assert!(matches!(
            FileSsrDraftSessionStore::new(&link, Duration::from_secs(3600), 100),
            Err(SsrDraftSessionError::Io(_))
        ));
        // Nothing was created behind the link.
        assert_eq!(fs::read_dir(&real).expect("read dir").count(), 0);

        // A planted symlink in place of a tenant partition is refused as well.
        let dir = temp_store_dir();
        let store = file_store(&dir);
        std::os::unix::fs::symlink(&real, dir.join("t-acme")).expect("partition symlink");
        assert!(matches!(
            store.commit(None, None, controller("home"), Some(&owner("acme", "user"))),
            Err(SsrDraftSessionError::Io(_))
        ));
        assert_eq!(fs::read_dir(&real).expect("read dir").count(), 0);

        drop(fs::remove_file(&link));
        drop(fs::remove_dir_all(&real));
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_unavailable_directory_fails_closed() {
        // What `editor_default` builds when the directory cannot be secured.
        let dir = temp_store_dir();
        let store = FileSsrDraftSessionStore {
            dir: dir.clone(),
            ttl: Duration::from_secs(3600),
            maximum_entries: 100,
            unavailable: Some("draft session directory is not usable".to_string()),
        };
        let unusable = |result: Result<(), SsrDraftSessionError>| matches!(result, Err(SsrDraftSessionError::Io(reason)) if reason.contains("not usable"));
        assert!(unusable(
            store
                .commit(None, None, controller("home"), None)
                .map(|_| ())
        ));
        assert!(unusable(store.load("tokA", "home", None).map(|_| ())));
        assert!(unusable(store.remove("tokA", None)));
        assert!(unusable(store.prune().map(|_| ())));
        assert!(
            !dir.exists(),
            "a store that failed closed must not write anything"
        );
    }

    #[test]
    fn file_store_directory_is_configurable_and_persistent_by_default() {
        let configured =
            FileSsrDraftSessionStore::resolve_dir(Some("/var/lib/rustok/drafts".into()));
        assert_eq!(configured, PathBuf::from("/var/lib/rustok/drafts"));

        let xdg = FileSsrDraftSessionStore::resolve_default_dir(
            Some("/state".into()),
            None,
            Some("/home/editor".into()),
            None,
        );
        assert_eq!(xdg, PathBuf::from("/state/rustok/draft_sessions"));

        let fallback = FileSsrDraftSessionStore::resolve_dir(None);
        assert!(
            fallback.ends_with(Path::new("rustok").join("draft_sessions"))
                || fallback.ends_with(Path::new(".rustok").join("draft_sessions"))
                || fallback.ends_with(Path::new("RusTok").join("draft_sessions"))
        );
        assert_ne!(
            fallback,
            std::env::temp_dir().join("rustok_draft_sessions"),
            "editor_default must not silently use ephemeral temp storage"
        );
        assert_eq!(
            FileSsrDraftSessionStore::resolve_dir(Some("".into())),
            fallback
        );
    }

    #[test]
    fn editor_default_draft_session_retention_is_thirty_days() {
        assert_eq!(
            DEFAULT_EDITOR_DRAFT_SESSION_TTL,
            Duration::from_secs(60 * 60 * 24 * 30)
        );
        assert_eq!(
            InMemorySsrDraftSessionStore::editor_default().ttl(),
            DEFAULT_EDITOR_DRAFT_SESSION_TTL
        );
    }

    #[test]
    fn atomic_write_replaces_in_place_and_leaves_no_temporary_file() {
        let dir = temp_store_dir();
        fs::create_dir_all(&dir).expect("dir");
        let target = dir.join("record.json");
        atomic_write_file(&target, b"first").expect("create");
        atomic_write_file(&target, b"second").expect("replace");
        assert_eq!(fs::read(&target).expect("read"), b"second");
        let names: Vec<String> = fs::read_dir(&dir)
            .expect("read dir")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["record.json".to_string()]);

        // A failed write (the target's directory is gone) reports the error.
        assert!(atomic_write_file(&dir.join("missing").join("record.json"), b"x").is_err());
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_load_skips_rewrite_while_ttl_is_fresh_and_extends_it_later() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let path = dir
            .join(UNATTRIBUTED_PARTITION)
            .join(format!("{}.json", created.token));
        let modified = |path: &Path| {
            fs::metadata(path)
                .expect("metadata")
                .modified()
                .expect("mtime")
        };
        let expires = |store: &FileSsrDraftSessionStore| {
            store
                .load_record(&created.token, None)
                .expect("load record")
                .expect("record")
                .expires_at_unix_secs
        };

        // A full TTL: reading must not rewrite the record.
        let written = modified(&path);
        store
            .load(&created.token, "home", None)
            .expect("load")
            .expect("session");
        assert_eq!(modified(&path), written);

        // Half of the TTL consumed: the read extends it, generation intact.
        let mut aged = store
            .load_record(&created.token, None)
            .expect("load")
            .expect("record");
        aged.expires_at_unix_secs = current_unix_secs() + 1800;
        store.save_record(&aged).expect("age record");
        let loaded = store
            .load(&created.token, "home", None)
            .expect("load")
            .expect("session");
        assert_eq!(loaded.generation, 1);
        assert!(expires(&store) >= current_unix_secs() + 3590);
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_load_reports_a_failed_ttl_refresh() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let mut aged = store
            .load_record(&created.token, None)
            .expect("load")
            .expect("record");
        aged.expires_at_unix_secs = current_unix_secs() + 1800;
        store.save_record(&aged).expect("age record");

        // Another process holds the token lock for longer than the wait
        // deadline, so the TTL cannot be extended. The caller must hear about
        // it instead of losing the draft silently later (audit §6.7).
        let lock_path = dir.join(LOCKS_DIR).join(format!("{}.lock", created.token));
        let held_lock = open_lock_file(&lock_path).expect("open held lock");
        held_lock.lock().expect("hold token lock");
        assert!(matches!(
            store.load(&created.token, "home", None),
            Err(SsrDraftSessionError::LockTimeout(_))
        ));

        // Closing the owning descriptor releases the OS lock; the same read
        // then succeeds and extends the record.
        drop(held_lock);
        store
            .load(&created.token, "home", None)
            .expect("load")
            .expect("session");
        let refreshed = store
            .load_record(&created.token, None)
            .expect("load")
            .expect("record");
        assert!(refreshed.expires_at_unix_secs >= current_unix_secs() + 3590);
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_prune_collects_expired_flat_records_and_temps_but_keeps_lock_inodes() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let legacy = [
            "tokOLD01.json",
            "tokOLD01.lock",
            "tokOLD02.tmp.0123456789abcdef",
            "tokOLD02.lock",
        ];
        let foreign = ["README.txt", "notes", "bad token.json", ".hidden.json"];
        for name in legacy.iter().chain(&foreign) {
            fs::write(dir.join(name), "{}").expect("write");
        }

        // Fresh files may belong to a process still on the old layout.
        assert_eq!(store.prune().expect("prune fresh"), 0);
        for name in legacy.iter().chain(&foreign) {
            assert!(dir.join(name).is_file(), "{name} must survive");
        }

        let expired_record = SystemTime::now() - store.ttl() - Duration::from_secs(5);
        let stale_temp = SystemTime::now() - TEMP_FILE_STALE_AFTER - Duration::from_secs(5);
        for name in legacy.iter().chain(&foreign) {
            let modified = if name.contains(".tmp.") {
                stale_temp
            } else {
                expired_record
            };
            fs::File::options()
                .write(true)
                .open(dir.join(name))
                .and_then(|file| file.set_modified(modified))
                .expect("backdate");
        }
        // Records and temp payloads are removed under their old token lock.
        // Lock inodes stay in place so a waiter cannot split onto a new inode.
        assert_eq!(store.prune().expect("prune expired"), 1);
        assert!(!dir.join("tokOLD01.json").exists());
        assert!(dir.join("tokOLD01.lock").is_file());
        assert!(!dir.join("tokOLD02.tmp.0123456789abcdef").exists());
        assert!(dir.join("tokOLD02.lock").is_file());
        for name in foreign {
            assert!(dir.join(name).is_file(), "{name} is not ours to delete");
        }
    }

    #[test]
    fn file_store_prune_does_not_remove_legacy_files_while_the_old_token_lock_is_held() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let token = "tokBUSY01";
        let record = dir.join(format!("{token}.json"));
        let temporary = dir.join(format!("{token}.tmp.0123456789abcdef"));
        let lock_path = dir.join(format!("{token}.lock"));
        fs::write(&record, "{}").expect("record");
        fs::write(&temporary, "{}").expect("temporary");
        let expired_record = SystemTime::now() - store.ttl() - Duration::from_secs(5);
        let stale_temp = SystemTime::now() - TEMP_FILE_STALE_AFTER - Duration::from_secs(5);
        fs::File::options()
            .write(true)
            .open(&record)
            .and_then(|file| file.set_modified(expired_record))
            .expect("backdate record");
        fs::File::options()
            .write(true)
            .open(&temporary)
            .and_then(|file| file.set_modified(stale_temp))
            .expect("backdate temporary");

        let held_lock = open_lock_file(&lock_path).expect("open legacy lock");
        held_lock.lock().expect("hold legacy lock");
        assert_eq!(store.prune().expect("prune while busy"), 0);
        assert!(record.is_file(), "active record must survive");
        assert!(temporary.is_file(), "active temporary payload must survive");

        drop(held_lock);
        assert_eq!(store.prune().expect("prune after release"), 1);
        assert!(!record.exists());
        assert!(!temporary.exists());
        assert!(lock_path.is_file(), "stable lock inode must be retained");
    }

    #[test]
    fn file_store_serializes_concurrent_creates_for_the_same_owner_cap() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let owner = owner("acme", "user-alice");
        for _ in 0..(MAX_DRAFT_SESSIONS_PER_OWNER - 1) {
            store
                .commit(None, None, controller("home"), Some(&owner))
                .expect("seed owner session");
        }

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let first_store = store.clone();
        let first_owner = owner.clone();
        let first_barrier = barrier.clone();
        let first = std::thread::spawn(move || {
            first_barrier.wait();
            first_store.commit(None, None, controller("first"), Some(&first_owner))
        });
        let second_store = store.clone();
        let second_owner = owner.clone();
        let second_barrier = barrier.clone();
        let second = std::thread::spawn(move || {
            second_barrier.wait();
            second_store.commit(None, None, controller("second"), Some(&second_owner))
        });

        barrier.wait();
        first.join().expect("first writer").expect("first create");
        second
            .join()
            .expect("second writer")
            .expect("second create");

        let owner_partition =
            dir.join(FileSsrDraftSessionStore::partition_name(Some(&owner)).expect("partition"));
        let live_records = fs::read_dir(owner_partition)
            .expect("owner partition")
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    == Some("json")
            })
            .count();
        assert_eq!(live_records, MAX_DRAFT_SESSIONS_PER_OWNER);
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn missing_record_file_has_no_eviction_age() {
        let dir = temp_store_dir();
        let missing = dir.join("missing.json");
        assert_eq!(
            record_age(&missing, current_unix_secs()).expect("age lookup"),
            None
        );
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_prune_candidate_does_not_delete_a_newer_generation() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let path = dir
            .join(UNATTRIBUTED_PARTITION)
            .join(format!("{}.json", created.token));
        let scanned = store
            .load_record(&created.token, None)
            .expect("load scanned record")
            .expect("record");
        let scanned_age = record_age(&path, scanned.expires_at_unix_secs)
            .expect("read record age")
            .expect("record file exists");

        let updated = store
            .commit(
                Some(&created.token),
                Some(scanned.generation),
                controller("home"),
                None,
            )
            .expect("concurrent update");
        assert_eq!(updated.generation, scanned.generation + 1);

        assert!(
            !store
                .remove_record_if_unchanged(
                    &path,
                    &created.token,
                    scanned.generation,
                    scanned_age,
                    None,
                )
                .expect("compare and delete")
        );
        assert_eq!(
            store
                .load_record(&created.token, None)
                .expect("load winner")
                .expect("record")
                .generation,
            updated.generation
        );
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_prune_spans_partitions_and_spares_writes_in_flight() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let alice = owner("acme", "user-alice");
        let live = store
            .commit(None, None, controller("home"), Some(&alice))
            .expect("live");
        let stale = store
            .commit(None, None, controller("home"), None)
            .expect("stale");
        let mut expired = store
            .load_record(&stale.token, None)
            .expect("load")
            .expect("record");
        expired.expires_at_unix_secs = current_unix_secs().saturating_sub(1);
        store.save_record(&expired).expect("expire record");

        // A temporary file that is already older than the cleanup threshold
        // still belongs to an in-flight operation while its token lock is held.
        let in_flight = dir.join("t-acme").join("tokNEW01.tmp.0123456789abcdef");
        fs::write(&in_flight, "partial").expect("tmp");
        backdate(&in_flight, TEMP_FILE_STALE_AFTER + Duration::from_secs(5));
        let lock = dir.join(LOCKS_DIR).join("tokNEW01.lock");
        let held_lock = open_lock_file(&lock).expect("open active lock");
        held_lock.lock().expect("hold active lock");

        assert_eq!(store.prune().expect("prune"), 1);
        assert!(in_flight.is_file());
        assert!(lock.is_file(), "an active OS lock must never be unlinked");
        assert_eq!(store.load(&stale.token, "home", None).expect("load"), None);
        assert!(
            store
                .load(&live.token, "home", Some(&alice))
                .expect("load")
                .is_some()
        );

        // Once the writer releases its token lock, the same stale temporary
        // file can be safely collected.
        drop(held_lock);
        assert_eq!(store.prune().expect("prune abandoned"), 1);
        assert!(!in_flight.exists());
        assert!(!lock.exists());
        drop(fs::remove_dir_all(&dir));
    }

    fn backdate(path: &Path, age: Duration) {
        fs::File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(SystemTime::now() - age))
            .expect("backdate");
    }

    #[test]
    fn file_store_deletes_an_expired_record_only_under_the_token_lock() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let mut expired = store
            .load_record(&created.token, None)
            .expect("load")
            .expect("record");
        expired.expires_at_unix_secs = current_unix_secs().saturating_sub(1);
        store.save_record(&expired).expect("expire record");
        let file = dir
            .join(UNATTRIBUTED_PARTITION)
            .join(format!("{}.json", created.token));

        // A plain read must not turn lock contention into a missing session:
        // a writer may be replacing this expired generation while the reader waits.
        let lock = dir.join(LOCKS_DIR).join(format!("{}.lock", created.token));
        let held_lock = open_lock_file(&lock).expect("open held lock");
        held_lock.lock().expect("hold token lock");
        assert!(matches!(
            store.load(&created.token, "home", None),
            Err(SsrDraftSessionError::LockTimeout(_))
        ));
        assert!(file.is_file());

        // With the OS lock released the same read collects the file.
        drop(held_lock);
        assert_eq!(
            store.load(&created.token, "home", None).expect("load"),
            None
        );
        assert!(!file.exists());

        // A commit that names the token starts a new session.
        let fresh = store
            .commit(Some(&created.token), Some(1), controller("home"), None)
            .expect("commit after expiry");
        assert_ne!(fresh.token, created.token);
        assert_eq!(fresh.generation, 1);
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_prune_does_not_delete_old_records_when_reading_fails() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let file = dir
            .join(UNATTRIBUTED_PARTITION)
            .join(format!("{}.json", created.token));
        fs::write(&file, [0xff]).expect("write invalid UTF-8");
        let old = SystemTime::now() - store.ttl() - Duration::from_secs(5);
        fs::File::options()
            .write(true)
            .open(&file)
            .and_then(|handle| handle.set_modified(old))
            .expect("backdate unreadable record");

        assert!(matches!(
            store.remove_dead_record(&file, &created.token),
            Err(SsrDraftSessionError::Io(_))
        ));
        assert!(file.is_file(), "a read failure must not delete the record");
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_read_returns_the_record_a_commit_wrote_while_the_read_waited() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let created = store
            .commit(None, None, controller("home"), None)
            .expect("create");
        let mut record = store
            .load_record(&created.token, None)
            .expect("load")
            .expect("record");
        record.expires_at_unix_secs = current_unix_secs().saturating_sub(1);
        store.save_record(&record).expect("expire record");
        let file = dir
            .join(UNATTRIBUTED_PARTITION)
            .join(format!("{}.json", created.token));

        // A commit holds the token lock. It read the record before the
        // deadline and writes generation 2 after the plain read below has
        // already seen generation 1 expired.
        let lock = dir.join(LOCKS_DIR).join(format!("{}.lock", created.token));
        let held_lock = open_lock_file(&lock).expect("open committing lock");
        held_lock.lock().expect("hold token lock");
        record.generation = 2;
        record.expires_at_unix_secs = current_unix_secs() + 3600;
        let committed = serde_json::to_vec(&record).expect("json");
        let commit = {
            let (file, held_lock) = (file.clone(), held_lock);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                fs::write(&file, committed).expect("commit");
                drop(held_lock);
            })
        };

        let loaded = store
            .load_record(&created.token, None)
            .expect("load")
            .expect("the record the commit wrote");
        commit.join().expect("commit thread");
        assert_eq!(loaded.generation, 2);
        assert!(file.is_file());
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_treats_an_unreadable_record_as_expired_after_one_ttl() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let alice = owner("acme", "user-alice");
        let created = store
            .commit(None, None, controller("home"), Some(&alice))
            .expect("create");
        let file = dir.join("t-acme").join(format!("{}.json", created.token));
        // A record of another build's shape, or a damaged one.
        fs::write(&file, "{ \"token\": 1 }").expect("damage");

        // Written within the TTL it may be another build's live session:
        // reported, never discarded.
        assert!(matches!(
            store.load(&created.token, "home", Some(&alice)),
            Err(SsrDraftSessionError::Serialization(_))
        ));
        assert!(matches!(
            store.commit(
                Some(&created.token),
                Some(1),
                controller("home"),
                Some(&alice)
            ),
            Err(SsrDraftSessionError::Serialization(_))
        ));
        assert_eq!(store.prune().expect("prune fresh"), 0);
        assert!(file.is_file());

        // A whole TTL without a write: the session has expired whatever the
        // file contains, and the token stops failing every request.
        backdate(&file, store.ttl() + Duration::from_secs(5));
        assert_eq!(
            store
                .load(&created.token, "home", Some(&alice))
                .expect("load after the TTL"),
            None
        );
        assert!(!file.exists());
        let fresh = store
            .commit(
                Some(&created.token),
                Some(1),
                controller("home"),
                Some(&alice),
            )
            .expect("commit after the TTL");
        assert_ne!(fresh.token, created.token);
        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn file_store_prune_collects_unreadable_records_after_one_ttl() {
        let dir = temp_store_dir();
        let store = file_store(&dir);
        let alice = owner("acme", "user-alice");
        let live = store
            .commit(None, None, controller("home"), Some(&alice))
            .expect("live");
        let damaged = dir.join("t-acme").join("tokDAMAGED01.json");
        fs::write(&damaged, "not a record").expect("damage");
        let foreign = dir.join("t-acme").join("bad token.json");
        fs::write(&foreign, "not a record").expect("foreign");

        assert_eq!(store.prune().expect("prune fresh"), 0);
        assert!(damaged.is_file());

        let long_ago = store.ttl() + Duration::from_secs(5);
        backdate(&damaged, long_ago);
        backdate(&foreign, long_ago);
        assert_eq!(store.prune().expect("prune after the TTL"), 1);
        assert!(!damaged.exists());
        assert!(foreign.is_file(), "not a file this store wrote");
        assert!(
            store
                .load(&live.token, "home", Some(&alice))
                .expect("load")
                .is_some()
        );
        drop(fs::remove_dir_all(&dir));
    }

    /// Key-value driver that simulates an ambiguous failure while deleting an
    /// expired generation. Reads must surface the backend error rather than
    /// treating the session as absent.
    struct FailingCompareAndDeleteDriver {
        inner: MemoryKvDriver,
    }

    impl DraftSessionKvDriver for FailingCompareAndDeleteDriver {
        fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SsrDraftSessionError> {
            self.inner.get(key)
        }

        fn set(
            &self,
            key: &str,
            value: &[u8],
            cas: u64,
            ttl_secs: u64,
        ) -> Result<(), SsrDraftSessionError> {
            self.inner.set(key, value, cas, ttl_secs)
        }

        fn compare_and_set(
            &self,
            key: &str,
            expected_cas: Option<u64>,
            value: &[u8],
            cas: u64,
            ttl_secs: u64,
        ) -> Result<bool, SsrDraftSessionError> {
            self.inner
                .compare_and_set(key, expected_cas, value, cas, ttl_secs)
        }

        fn delete(&self, key: &str) -> Result<(), SsrDraftSessionError> {
            self.inner.delete(key)
        }

        fn compare_and_delete(
            &self,
            _key: &str,
            _expected_cas: u64,
        ) -> Result<bool, SsrDraftSessionError> {
            Err(SsrDraftSessionError::Io(
                "injected compare-and-delete failure".to_string(),
            ))
        }

        fn scan_keys(&self, prefix: &str) -> Result<Vec<String>, SsrDraftSessionError> {
            self.inner.scan_keys(prefix)
        }
    }

    /// Key-value driver that runs a hook once, right before the first
    /// conditional delete reaches the store. That is where a commit of
    /// another pod can land after the backend has read an expired record.
    struct CommitBeforeDeleteDriver {
        inner: MemoryKvDriver,
        before_delete: std::sync::Mutex<Option<Box<dyn FnOnce(&MemoryKvDriver) + Send>>>,
    }

    impl CommitBeforeDeleteDriver {
        fn new(before_delete: impl FnOnce(&MemoryKvDriver) + Send + 'static) -> Self {
            let hook: Box<dyn FnOnce(&MemoryKvDriver) + Send> = Box::new(before_delete);
            Self {
                inner: MemoryKvDriver::new(),
                before_delete: std::sync::Mutex::new(Some(hook)),
            }
        }
    }

    impl DraftSessionKvDriver for CommitBeforeDeleteDriver {
        fn get(&self, key: &str) -> Result<Option<Vec<u8>>, SsrDraftSessionError> {
            self.inner.get(key)
        }

        fn set(
            &self,
            key: &str,
            value: &[u8],
            cas: u64,
            ttl_secs: u64,
        ) -> Result<(), SsrDraftSessionError> {
            self.inner.set(key, value, cas, ttl_secs)
        }

        fn compare_and_set(
            &self,
            key: &str,
            expected_cas: Option<u64>,
            value: &[u8],
            cas: u64,
            ttl_secs: u64,
        ) -> Result<bool, SsrDraftSessionError> {
            self.inner
                .compare_and_set(key, expected_cas, value, cas, ttl_secs)
        }

        fn delete(&self, key: &str) -> Result<(), SsrDraftSessionError> {
            self.inner.delete(key)
        }

        fn compare_and_delete(
            &self,
            key: &str,
            expected_cas: u64,
        ) -> Result<bool, SsrDraftSessionError> {
            let hook = self.before_delete.lock().expect("hook").take();
            if let Some(hook) = hook {
                hook(&self.inner);
            }
            self.inner.compare_and_delete(key, expected_cas)
        }

        fn scan_keys(&self, prefix: &str) -> Result<Vec<String>, SsrDraftSessionError> {
            self.inner.scan_keys(prefix)
        }
    }

    fn kv_key(token: &str) -> String {
        format!("{}{token}", ExternalKvDraftSessionBackend::DEFAULT_PREFIX)
    }

    /// Stores a record of `token` under a driver TTL of an hour, whatever
    /// its own expiry says: the state of a driver whose TTL has not fired
    /// yet for a record that is already past its deadline.
    fn kv_put(driver: &MemoryKvDriver, token: &str, generation: u64, expires_at_unix_secs: u64) {
        let record = PersistentDraftSessionRecord {
            format: DRAFT_SESSION_RECORD_FORMAT,
            token: token.to_string(),
            generation,
            controller: controller("home"),
            runtime_context: json!({ "generation": generation }),
            owner: None,
            expires_at_unix_secs,
            operation_receipts: Vec::new(),
        };
        driver
            .set(
                &kv_key(token),
                &serde_json::to_vec(&record).expect("json"),
                generation,
                3600,
            )
            .expect("set");
    }

    #[test]
    fn kv_driver_compare_and_delete_requires_the_stored_token() {
        let driver = MemoryKvDriver::new();
        driver.set("k", b"v1", 1, 3600).expect("set");

        // Another token leaves the key in place.
        assert!(!driver.compare_and_delete("k", 2).expect("stale token"));
        assert_eq!(driver.get("k").unwrap().as_deref(), Some(b"v1".as_slice()));

        // The stored token deletes it, once.
        assert!(driver.compare_and_delete("k", 1).expect("stored token"));
        assert!(driver.get("k").unwrap().is_none());
        assert!(!driver.compare_and_delete("k", 1).expect("absent key"));
    }

    #[test]
    fn kv_backend_drops_an_expired_record_on_read() {
        let driver = Arc::new(MemoryKvDriver::new());
        let backend =
            ExternalKvDraftSessionBackend::new(driver.clone(), Duration::from_secs(3600), 100);
        kv_put(
            &driver,
            "tokEXP01",
            4,
            current_unix_secs().saturating_sub(1),
        );

        assert!(
            backend
                .load_record("tokEXP01", None)
                .expect("load")
                .is_none()
        );
        assert!(driver.is_empty());
    }

    #[test]
    fn kv_backend_surfaces_ambiguous_expired_record_cleanup_failures() {
        let driver = Arc::new(FailingCompareAndDeleteDriver {
            inner: MemoryKvDriver::new(),
        });
        kv_put(
            &driver.inner,
            "tokEXP03",
            4,
            current_unix_secs().saturating_sub(1),
        );
        let backend =
            ExternalKvDraftSessionBackend::new(driver.clone(), Duration::from_secs(3600), 100);

        assert!(matches!(
            backend.load_record("tokEXP03", None),
            Err(SsrDraftSessionError::Io(message))
                if message == "injected compare-and-delete failure"
        ));
        assert!(
            driver
                .inner
                .get(&kv_key("tokEXP03"))
                .expect("record remains in the backend")
                .is_some()
        );
    }

    #[test]
    fn kv_backend_read_keeps_a_commit_that_replaced_an_expired_record() {
        // The read finds generation 4 expired. Before its delete reaches the
        // store, another pod commits generation 5 with a fresh deadline.
        let driver = Arc::new(CommitBeforeDeleteDriver::new(|store| {
            kv_put(store, "tokEXP02", 5, current_unix_secs() + 3600);
        }));
        kv_put(
            &driver.inner,
            "tokEXP02",
            4,
            current_unix_secs().saturating_sub(1),
        );
        let backend =
            ExternalKvDraftSessionBackend::new(driver.clone(), Duration::from_secs(3600), 100);

        let loaded = backend
            .load_record("tokEXP02", None)
            .expect("load")
            .expect("the commit that landed during the read");
        assert_eq!(loaded.generation, 5);
        assert!(
            driver
                .inner
                .get(&kv_key("tokEXP02"))
                .expect("get")
                .is_some()
        );
    }

    #[test]
    fn kv_explicit_remove_preserves_a_concurrent_commit() {
        let driver = Arc::new(CommitBeforeDeleteDriver::new(|store| {
            kv_put(store, "tokDEL01", 5, current_unix_secs() + 3600);
        }));
        kv_put(&driver.inner, "tokDEL01", 4, current_unix_secs() + 3600);
        let backend =
            ExternalKvDraftSessionBackend::new(driver.clone(), Duration::from_secs(3600), 100);
        assert!(matches!(
            backend.delete_record("tokDEL01", None),
            Err(SsrDraftSessionError::GenerationConflict {
                expected: 5,
                actual: 4
            })
        ));
        let current = backend
            .load_record("tokDEL01", None)
            .expect("load")
            .expect("newer draft");
        assert_eq!(current.generation, 5);
    }

    #[test]
    fn kv_backend_reports_an_unparsable_record_without_deleting_it() {
        let driver = Arc::new(MemoryKvDriver::new());
        let backend =
            ExternalKvDraftSessionBackend::new(driver.clone(), Duration::from_secs(3600), 100);
        driver
            .set(&kv_key("tokBAD01"), b"not a record", 1, 3600)
            .expect("set");

        assert!(matches!(
            backend.load_record("tokBAD01", None),
            Err(SsrDraftSessionError::Serialization(_))
        ));
        // Neither the read nor `prune` deletes it: the TTL the driver stored
        // it with does.
        assert_eq!(
            backend
                .prune_records(current_unix_secs(), 100)
                .expect("prune"),
            0
        );
        assert_eq!(driver.len(), 1);
    }

    #[test]
    fn kv_prune_keeps_a_session_committed_during_the_scan() {
        let driver = Arc::new(CommitBeforeDeleteDriver::new(|store| {
            kv_put(store, "tokEXP03", 5, current_unix_secs() + 3600);
        }));
        kv_put(
            &driver.inner,
            "tokEXP03",
            4,
            current_unix_secs().saturating_sub(1),
        );
        let backend =
            ExternalKvDraftSessionBackend::new(driver.clone(), Duration::from_secs(3600), 100);

        // The scan saw generation 4 expired; the record there now is not it.
        assert_eq!(
            backend
                .prune_records(current_unix_secs(), 100)
                .expect("prune"),
            0
        );
        let kept = backend
            .load_record("tokEXP03", None)
            .expect("load")
            .expect("committed session");
        assert_eq!(kept.generation, 5);

        // An expired record nobody touched is collected and counted.
        kv_put(
            &driver.inner,
            "tokEXP04",
            2,
            current_unix_secs().saturating_sub(1),
        );
        assert_eq!(
            backend
                .prune_records(current_unix_secs(), 100)
                .expect("prune"),
            1
        );
        assert!(
            driver
                .inner
                .get(&kv_key("tokEXP04"))
                .expect("get")
                .is_none()
        );
    }
}
