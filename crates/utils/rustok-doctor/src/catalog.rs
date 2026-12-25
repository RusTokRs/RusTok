use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use crate::discovery::{Admission, SourceReader, Target};

const CATALOG: &str = "docs/standards/logic-hygiene-patterns.md";
const MAX_CATALOG_BYTES: u64 = 8 * 1024 * 1024;
// Bound retained inventory slots independently of input bytes.
const MAX_CATALOG_ENTRIES: usize = 100_000;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Coverage {
    Source,
    Compiler,
    OwnerReview,
}

// Evidence scope is distinct from where a rule is implemented and how
// confident a finding is. New rules must select a scope at registration.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RuleScope {
    CodeQuality,
    ContractReview,
}

/// Primary security family for deliberately classified executable rules.
/// Absence means not selected by the initial security review, not "safe".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityFamily {
    Authorization,
    Cryptography,
    MemorySafety,
    Ffi,
    Injection,
    NetworkFilesystem,
    ResourceSafety,
    ErrorSecurity,
    InformationExposure,
    DeploymentSecurity,
}

impl SecurityFamily {
    pub fn label(self) -> &'static str {
        match self {
            Self::Authorization => "authorization",
            Self::Cryptography => "cryptography",
            Self::MemorySafety => "memory_safety",
            Self::Ffi => "ffi",
            Self::Injection => "injection",
            Self::NetworkFilesystem => "network_filesystem",
            Self::ResourceSafety => "resource_safety",
            Self::ErrorSecurity => "error_security",
            Self::InformationExposure => "information_exposure",
            Self::DeploymentSecurity => "deployment_security",
        }
    }
}

/// Conservative rule-level evidence classification; never a vulnerability verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityEvidenceLevel {
    PotentialVulnerability,
    ReviewCandidate,
}

impl SecurityEvidenceLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::PotentialVulnerability => "potential_vulnerability",
            Self::ReviewCandidate => "review_candidate",
        }
    }
}

/// Source-independent security guidance for an explicitly classified rule.
/// The observation describes the supported pattern, not an individual proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct SecurityProfile {
    pub family: SecurityFamily,
    pub evidence_level: SecurityEvidenceLevel,
    pub observation: &'static str,
    pub review: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rule {
    id: &'static str,
    coverage: Coverage,
    scope: RuleScope,
    security: Option<&'static SecurityProfile>,
}

impl Rule {
    pub(crate) const fn id(self) -> &'static str {
        self.id
    }
}

pub(crate) mod rule {
    use super::{
        Coverage, Rule, RuleScope, SecurityEvidenceLevel, SecurityFamily, SecurityProfile,
    };

    macro_rules! security {
        () => {
            None
        };
        ($family:ident, $level:ident, $observation:literal, $review:literal) => {
            Some(&SecurityProfile {
                family: SecurityFamily::$family,
                evidence_level: SecurityEvidenceLevel::$level,
                observation: $observation,
                review: $review,
            })
        };
    }

    macro_rules! rules {
        ($( $name:ident = $id:literal => $coverage:ident, $scope:ident $(; $family:ident, $level:ident, $observation:literal, $review:literal)?, )+) => {
            $(
                pub(crate) const $name: Rule = Rule {
                    id: $id,
                    coverage: Coverage::$coverage,
                    scope: RuleScope::$scope,
                    security: security!($($family, $level, $observation, $review)?),
                };
            )+
            pub(super) const ACTIVE: &[Rule] = &[$($name),+];
        };
    }

    rules! {
        ANTI_SWALLOW = "P-ANTI-SWALLOW" => Source, CodeQuality,
        ARTIFACT_HTTP_DIRECT_CLIENT = "P-ARTIFACT-HTTP-DIRECT-CLIENT" => Source, ContractReview; NetworkFilesystem, PotentialVulnerability,
            "The recognized artifact HTTP broker client builder leaves proxies or redirects enabled, or explicitly overrides the restricted policy.",
            "Use the canonical restricted client policy for both shared and DNS-pinned destinations; disable process/system proxies and redirects before dispatch.",
        ATOMIC_BACKPRESSURE = "P-ATOMIC-BACKPRESSURE" => Source, CodeQuality,
        AUTH_CREDENTIAL_QUEUE_DEADLINE = "P-AUTH-CREDENTIAL-QUEUE-DEADLINE" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized Auth queue relies on a successful semaphore timeout result without rejecting acquisition observed at or beyond the original deadline.",
            "Use one monotonic deadline, timeout_at and a post-acquisition exclusive deadline check before dispatching blocking work.",
        AUTH_CREDENTIAL_WORK_ADMISSION = "P-AUTH-CREDENTIAL-WORK-ADMISSION" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized host credential wrapper bypasses bounded owner admission or the blocking worker does not retain the admitted running permit.",
            "Use the shared Auth async admission and move the running permit into the blocking job until it exits, including awaiting-request cancellation.",
        AUTH_PHC_REHASH_DIMENSIONS = "P-AUTH-PHC-REHASH-DIMENSIONS" => Source, ContractReview; Cryptography, PotentialVulnerability,
            "The recognized Auth password rehash decision checks Argon2 costs but omits one or both credential-strength dimensions.",
            "Verify decoded salt length and digest output length against issuance targets; preserve supported legacy verification and upgrade on successful login.",
        AUTH_REFRESH_RNG_FAILURE = "P-AUTH-REFRESH-RNG-FAILURE" => Source, ContractReview; Cryptography, PotentialVulnerability,
            "The recognized Auth refresh-token generator uses the panic-capable OS RNG fill rather than the fallible operation.",
            "Propagate a typed entropy-source failure before issuing a credential; preserve the nonzero 256-bit token and canonical wire format.",
        BATCH_QUERY = "P-BATCH-QUERY" => Source, CodeQuality,
        BLOCKING_IO_IN_ASYNC = "P-BLOCKING-IO-IN-ASYNC" => Source, CodeQuality,
        BOUNDED_OWNER_FACTS = "P-BOUNDED-OWNER-FACTS" => Source, ContractReview; InformationExposure, PotentialVulnerability,
            "A tracing event emits a raw owner field alongside bounded sibling facts.",
            "Check whether the field contains sensitive owner data; log bounded facts instead.",
        BYTE_SLICE_PANIC = "P-BYTE-SLICE-PANIC" => Source, CodeQuality,
        CHANNEL_AUTH_FACT_TENANT_BINDING = "P-CHANNEL-AUTH-FACT-TENANT-BINDING" => Source, ContractReview; Authorization, PotentialVulnerability,
            "The recognized host Channel OAuth fact projection lacks a visible admitted-tenant or principal-tenant mismatch guard.",
            "Reject foreign context or principal evidence before projecting routing facts; test mismatched tenant admission.",
        CHECK_THEN_UNWRAP = "P-CHECK-THEN-UNWRAP" => Source, CodeQuality,
        CLIENT_PER_REQUEST = "P-CLIENT-PER-REQUEST" => Source, CodeQuality,
        DEAD_TWIN = "P-DEAD-TWIN" => Source, CodeQuality,
        CREDENTIAL_BROKER_EXCHANGE_DEADLINE = "P-CREDENTIAL-BROKER-EXCHANGE-DEADLINE" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized credential broker bounds only child exit or joins the canonical pipe and exit futures without a whole-exchange deadline.",
            "Apply one timeout to both pipe I/O futures and child completion without detached readers; preserve typed failure and cancellation.",
        RUST_CREDENTIAL_FORM_REDIRECT = "P-RUST-CREDENTIAL-FORM-REDIRECT" => Source, ContractReview; InformationExposure, PotentialVulnerability,
            "A fixed provider form or the recognized SIEM JSON webhook carries sensitive data while its visible client configuration permits redirect replay.",
            "Reject redirects for credential-bearing forms and SIEM webhooks or verify an explicit destination-bound policy; preserve bounded failure handling and never replay sensitive data outside the approved authority.",
        RUST_MANAGED_CHILD_AMBIENT_ENVIRONMENT = "P-RUST-MANAGED-CHILD-AMBIENT-ENVIRONMENT" => Source, ContractReview; InformationExposure, ReviewCandidate,
            "A visibly configured child process receives an explicit environment map and owner credential but starts without clearing inherited environment variables.",
            "Review the child process's least-authority environment contract; explicitly select necessary deployment inputs and keep unrelated host credentials out of the child.",
        DEBUG_CONFIG_SECRET_REDACTION = "P-DEBUG-CONFIG-SECRET-REDACTION" => Source, ContractReview; InformationExposure, PotentialVulnerability,
            "A documented secret-bearing configuration, Auth transport or connector acknowledgement type derives Debug or directly exposes a recognized raw field in its formatter.",
            "Use a Debug field allowlist with configured-state facts or omission for secret-bearing fields; test compact and pretty formatting with synthetic sentinels.",
        DEV_DEP_PROD_LEAK = "P-DEV-DEP-PROD-LEAK" => Source, CodeQuality,
        DISTRIBUTED_LEASE_OWNER = "P-DISTRIBUTED-LEASE-OWNER" => Source, ContractReview,
        FAIL_CLOSED = "P-FAIL-CLOSED" => Source, ContractReview; Authorization, PotentialVulnerability,
            "A recognized absent permission scope branch has a success-shaped result.",
            "Inspect the caller decision contract and ensure missing authority denies access.",
        FILTER_DROPPED_ERROR = "P-FILTER-DROPPED-ERROR" => Source, CodeQuality,
        GRPC_DEADLINE_STATUS = "P-GRPC-DEADLINE-STATUS" => Source, ContractReview,
        HOTPATH_ALLOC = "P-HOTPATH-ALLOC" => Source, CodeQuality,
        ID_ENTROPY = "P-ID-ENTROPY" => Source, ContractReview,
        JSON_DECODE_DEFAULT = "P-JSON-DECODE-DEFAULT" => Source, ContractReview,
        LEPTOS_DEAD_SIGNAL = "P-LEPTOS-DEAD-SIGNAL" => Source, CodeQuality,
        LINT_SUPPRESSION = "P-LINT-SUPPRESSION" => Source, CodeQuality,
        LOG_RAW_PRINT = "P-LOG-RAW-PRINT" => Source, CodeQuality,
        LOOP_HELPER_AWAIT = "P-LOOP-HELPER-AWAIT" => Source, CodeQuality,
        LOSSY_JSON_NUMBER = "P-LOSSY-JSON-NUMBER" => Source, CodeQuality,
        MAP_ERR_STRING_CONVERSION_MISMATCH = "P-MAP-ERR-STRING-CONVERSION-MISMATCH" => Compiler, CodeQuality,
        MEDIA_MULTIPART_READ_DEADLINE = "P-MEDIA-MULTIPART-READ-DEADLINE" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized Media upload reads a multipart field or body without the original read deadline or resets the timeout per read.",
            "Use the same owner deadline for field, body and end-of-envelope reads; do not time out persistence using the read deadline.",
        MEDIA_IMAGE_RESPONSE_ADMISSION = "P-MEDIA-IMAGE-RESPONSE-ADMISSION" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized successful Media image response or its backing-owner helper returns bytes without retaining the image admission permit.",
            "Reserve before reading and attach the permit to the backing bytes owner until the final transport clone drops.",
        MOUNTED_SECRET_READ_BOUNDARY = "P-MOUNTED-SECRET-READ-BOUNDARY" => Source, ContractReview; NetworkFilesystem, PotentialVulnerability,
            "The recognized mounted-secret owner reopens a checked path by name or reads its descriptor without an effective reject-on-oversize byte boundary.",
            "Use the owner root-relative Unix descriptor open, verify an opened regular file, enforce a maximum-plus-one bounded read and reject oversize before returning a secret.",
        MIGRATION_PANIC = "P-MIGRATION-PANIC" => Source, CodeQuality,
        NIL_IDENTITY_FALLBACK = "P-NIL-IDENTITY-FALLBACK" => Source, ContractReview; Authorization, PotentialVulnerability,
            "A conventionally named identity has an absent-value default or nil fallback.",
            "Verify the identity type and optionality; fail closed for required identities.",
        NIL_UUID_COMPARE = "P-NIL-UUID-COMPARE" => Source, CodeQuality,
        OCI_REQUEST_PERMIT_REENTRY = "P-OCI-REQUEST-PERMIT-REENTRY" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized OCI HEAD not-found response retains its request permit while the same transport begins a second upload request.",
            "Release the HEAD response before starting the upload session; retain admission through consumption on paths that use the response.",
        OAUTH_REGISTERED_CALLBACK_POLICY = "P-OAUTH-REGISTERED-CALLBACK-POLICY" => Source, ContractReview; NetworkFilesystem, PotentialVulnerability,
            "The recognized OAuth admission rejects unregistered callbacks without reapplying the current app and manifest callback policy.",
            "Use the canonical registered_redirect_is_allowed predicate during authorization, locked issuance, exchange admission and settlement.",
        ORPHAN_SPAWN = "P-ORPHAN-SPAWN" => Source, CodeQuality,
        OUTBOX_DETACHED = "P-OUTBOX-DETACHED" => Source, ContractReview,
        PTR_ARG = "P-PTR-ARG" => Source, CodeQuality,
        RBAC_SCOPE_INVALIDITY_FALLBACK = "P-RBAC-SCOPE-INVALIDITY-FALLBACK" => Source, ContractReview; Authorization, PotentialVulnerability,
            "The canonical host gate uses a lossy request-scope lookup immediately before persisted authorization fallback.",
            "Propagate invalidated-snapshot errors; allow fallback only for explicit absence under the unscoped contract.",
        RAW_SQL_INTERP = "P-RAW-SQL-INTERP" => Source, CodeQuality; Injection, PotentialVulnerability,
            "Formatted values reach a recognized unprepared SQL call within the supported source pattern.",
            "Check the origin and allowlist guarantees of interpolated values; bind query data as parameters.",
        REMOTE_SECRET_URL_CONSTRUCTION = "P-REMOTE-SECRET-URL-CONSTRUCTION" => Source, ContractReview; NetworkFilesystem, PotentialVulnerability,
            "A recognized Vault or Kubernetes credential-bearing request directly interpolates raw path components into a URL.",
            "Validate the remote endpoint and owner path segments or DNS names, then append explicit URL path segments before dispatch.",
        RELEASE_SECURITY_MODE_DRIFT = "P-RELEASE-SECURITY-MODE-DRIFT" => Source, ContractReview; DeploymentSecurity, PotentialVulnerability,
            "A security or runtime gate uses build-mode branching outside the canonical owner.",
            "Use the canonical production security-mode resolver; verify release and development policies.",
        RUST_ALLOCATING_SORT_KEY = "P-RUST-ALLOCATING-SORT-KEY" => Source, CodeQuality,
        RUST_ALLOCATING_TELEMETRY_HOTPATH = "P-RUST-ALLOCATING-TELEMETRY-HOTPATH" => Source, CodeQuality,
        RUST_ARC_NONSEND_SYNC = "P-RUST-ARC-NONSEND-SYNC" => Compiler, CodeQuality,
        RUST_ASYNC_BUSY_WAIT = "P-RUST-ASYNC-BUSY-WAIT" => Source, CodeQuality,
        RUST_ASYNC_MUTEX_OVERUSE = "P-RUST-ASYNC-MUTEX-OVERUSE" => Source, CodeQuality,
        RUST_AWAIT_HOLDING_REFCELL = "P-RUST-AWAIT-HOLDING-REFCELL" => Compiler, CodeQuality,
        RUST_BLOCKING_TASK_CANCELLATION = "P-RUST-BLOCKING-TASK-CANCELLATION" => Source, CodeQuality,
        RUST_BLOCK_ON_IN_ASYNC = "P-RUST-BLOCK-ON-IN-ASYNC" => Source, CodeQuality,
        RUST_BOOLEAN_PARAMETER_TRAP = "P-RUST-BOOLEAN-PARAMETER-TRAP" => Source, CodeQuality,
        RUST_BOXED_ASYNC_IMMEDIATE_AWAIT = "P-RUST-BOXED-ASYNC-IMMEDIATE-AWAIT" => Source, CodeQuality,
        RUST_CLONE_BEFORE_FILTER = "P-RUST-CLONE-BEFORE-FILTER" => Source, CodeQuality,
        RUST_CLONE_BEFORE_SEARCH = "P-RUST-CLONE-BEFORE-SEARCH" => Source, CodeQuality,
        RUST_CONSTANT_ASYNC_FUNCTION = "P-RUST-CONSTANT-ASYNC-FUNCTION" => Source, CodeQuality,
        RUST_CONSTANT_VALIDATION = "P-RUST-CONSTANT-VALIDATION" => Source, ContractReview,
        RUST_SELF_COMPARISON = "P-RUST-SELF-COMPARISON" => Source, CodeQuality,
        RUST_REPEATED_CONDITION = "P-RUST-REPEATED-CONDITION" => Source, CodeQuality,
        RUST_CONTRADICTORY_CONDITION = "P-RUST-CONTRADICTORY-CONDITION" => Source, CodeQuality,
        RUST_IDENTICAL_VALUE_BRANCHES = "P-RUST-IDENTICAL-VALUE-BRANCHES" => Source, CodeQuality,
        RUST_INVERTED_RESULT_GUARD = "P-RUST-INVERTED-RESULT-GUARD" => Source, ContractReview,
        RUST_IGNORED_VALIDATION_RESULT = "P-RUST-IGNORED-VALIDATION-RESULT" => Source, ContractReview,
        RUST_DISCARDED_CALCULATION = "P-RUST-DISCARDED-CALCULATION" => Source, CodeQuality,
        RUST_CONFIG_SHADOWED_BY_LITERAL = "P-RUST-CONFIG-SHADOWED-BY-LITERAL" => Source, ContractReview,
        RUST_IMMEDIATE_STATE_OVERWRITE = "P-RUST-IMMEDIATE-STATE-OVERWRITE" => Source, CodeQuality,
        RUST_CALCULATION_OVERWRITTEN = "P-RUST-CALCULATION-OVERWRITTEN" => Source, CodeQuality,
        RUST_VALIDATION_BEFORE_SUCCESS = "P-RUST-VALIDATION-BEFORE-SUCCESS" => Source, ContractReview,
        RUST_MUTATION_BEFORE_SUCCESS = "P-RUST-MUTATION-BEFORE-SUCCESS" => Source, ContractReview,
        RUST_GUARD_TARGET_MISMATCH = "P-RUST-GUARD-TARGET-MISMATCH" => Source, ContractReview,
        RUST_MUTATION_BEFORE_VALIDATION = "P-RUST-MUTATION-BEFORE-VALIDATION" => Source, ContractReview,
        RUST_REPEATED_MUTATION = "P-RUST-REPEATED-MUTATION" => Source, ContractReview,
        RUST_VALIDATION_RESULT_REPLACED = "P-RUST-VALIDATION-RESULT-REPLACED" => Source, ContractReview,
        RUST_STALE_VALIDATION = "P-RUST-STALE-VALIDATION" => Source, ContractReview,
        RUST_PARTIAL_MUTATION_SEQUENCE = "P-RUST-PARTIAL-MUTATION-SEQUENCE" => Source, ContractReview,
        RUST_TRANSACTION_AFTER_FINALIZATION = "P-RUST-TRANSACTION-AFTER-FINALIZATION" => Source, CodeQuality,
        RUST_RETRY_UNCLASSIFIED_MUTATION = "P-RUST-RETRY-UNCLASSIFIED-MUTATION" => Source, ContractReview,
        RUST_SUCCESS_BEFORE_MUTATION = "P-RUST-SUCCESS-BEFORE-MUTATION" => Source, ContractReview,
        RUST_MATCH_ERROR_FALLBACK = "P-RUST-MATCH-ERROR-FALLBACK" => Source, ContractReview; ErrorSecurity, ReviewCandidate,
            "An unclassified Result error is replaced with a successful absence, literal/default value, or successful result.",
            "Distinguish actual absence and intentional recovery from operational failure; preserve typed failures or document and observe the allowed fallback.",
        RUST_RATE_LIMITER_ABSENCE_BYPASS = "P-RUST-RATE-LIMITER-ABSENCE-BYPASS" => Source, ContractReview; ErrorSecurity, PotentialVulnerability,
            "A recognized GraphQL execution extension delegates when its rate limiter is absent, bypassing its later rate-limit enforcement.",
            "Classify the operation and distinguish intentionally disabled policy from unavailable required enforcement; fail closed where the limiter is required.",
        RUST_CREDENTIAL_ERROR_AS_DENIAL = "P-RUST-CREDENTIAL-ERROR-AS-DENIAL" => Source, ContractReview; ErrorSecurity, ReviewCandidate,
            "A recognized fallible credential verifier replaces an operational failure with a negative credential decision or fixed credential-denial error.",
            "Preserve typed verification failures internally and classify retryable unavailability separately from a completed negative decision; keep public errors non-disclosing.",
        RUST_VALIDATION_FAIL_OPEN = "P-RUST-VALIDATION-FAIL-OPEN" => Source, ContractReview; ErrorSecurity, PotentialVulnerability,
            "A validation-shaped call defaults to acceptance when its decision is unavailable.",
            "Confirm its return type and admission policy; propagate errors or deny absent authority.",
        RUST_CONSTANT_QUANTIFIER = "P-RUST-CONSTANT-QUANTIFIER" => Source, CodeQuality,
        RUST_FILTER_MAP_ALWAYS_NONE = "P-RUST-FILTER-MAP-ALWAYS-NONE" => Source, CodeQuality,
        RUST_INDEX_UPPER_BOUND_GAP = "P-RUST-INDEX-UPPER-BOUND-GAP" => Source, CodeQuality,
        RUST_PRE_MUTATION_SNAPSHOT_RETURNED = "P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED" => Source, ContractReview,
        RUST_LOOP_FIRST_SUCCESS = "P-RUST-LOOP-FIRST-SUCCESS" => Source, ContractReview,
        RUST_REQUIRED_FIELDS_CONJUNCTION = "P-RUST-REQUIRED-FIELDS-CONJUNCTION" => Source, ContractReview,
        RUST_IMPOSSIBLE_RANGE_REJECTION = "P-RUST-IMPOSSIBLE-RANGE-REJECTION" => Source, CodeQuality,
        RUST_IDENTITY_FIELD_SELF_CHECK = "P-RUST-IDENTITY-FIELD-SELF-CHECK" => Source, ContractReview,
        RUST_IDENTITY_RESET_ON_UPDATE = "P-RUST-IDENTITY-RESET-ON-UPDATE" => Source, ContractReview,
        RUST_TENANT_FIELD_IDENTITY_MISMATCH = "P-RUST-TENANT-FIELD-IDENTITY-MISMATCH" => Source, ContractReview; Authorization, PotentialVulnerability,
            "A tenant field receives a differently named identity role in a visible mapping.",
            "Trace the original tenant authority and verify any intentional equivalence with the owner.",
        RUST_RECIPROCAL_FIELD_MAPPING = "P-RUST-RECIPROCAL-FIELD-MAPPING" => Source, ContractReview,
        RUST_INVERTED_EMPTY_GUARD = "P-RUST-INVERTED-EMPTY-GUARD" => Source, CodeQuality,
        RUST_MIXED_NAMED_UNITS = "P-RUST-MIXED-NAMED-UNITS" => Source, ContractReview,
        RUST_MONEY_MINOR_UNITS_FLOAT = "P-RUST-MONEY-MINOR-UNITS-FLOAT" => Source, ContractReview,
        RUST_PERCENT_DIVISION_BEFORE_FLOAT = "P-RUST-PERCENT-DIVISION-BEFORE-FLOAT" => Source, ContractReview,
        RUST_MONEY_ROUNDED_BEFORE_SCALING = "P-RUST-MONEY-ROUNDED-BEFORE-SCALING" => Source, ContractReview,
        RUST_PERCENT_SCALE_OMITTED = "P-RUST-PERCENT-SCALE-OMITTED" => Source, ContractReview,
        RUST_REMAINING_ADDS_CONSUMPTION = "P-RUST-REMAINING-ADDS-CONSUMPTION" => Source, ContractReview,
        RUST_PAGINATION_OFFSET_OPERATOR = "P-RUST-PAGINATION-OFFSET-OPERATOR" => Source, ContractReview,
        RUST_REVERSED_ELAPSED_SUBTRACTION = "P-RUST-REVERSED-ELAPSED-SUBTRACTION" => Source, ContractReview,
        RUST_CHECKED_ARITHMETIC_ZERO_FALLBACK = "P-RUST-CHECKED-ARITHMETIC-ZERO-FALLBACK" => Source, ContractReview,
        RUST_DISCARDED_ASYNC_BLOCK = "P-RUST-DISCARDED-ASYNC-BLOCK" => Source, CodeQuality,
        RUST_JOIN_INNER_RESULT_DISCARDED = "P-RUST-JOIN-INNER-RESULT-DISCARDED" => Source, CodeQuality,
        RUST_EVENT_BEFORE_MUTATION = "P-RUST-EVENT-BEFORE-MUTATION" => Source, ContractReview,
        RUST_REPEATED_EVENT_PUBLICATION = "P-RUST-REPEATED-EVENT-PUBLICATION" => Source, ContractReview,
        RUST_CACHE_INVALIDATION_BEFORE_MUTATION = "P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION" => Source, ContractReview,
        RUST_CACHED_PRE_MUTATION_RETURNED = "P-RUST-CACHED-PRE-MUTATION-RETURNED" => Source, ContractReview,
        RUST_RESOURCE_USED_AFTER_CLOSE = "P-RUST-RESOURCE-USED-AFTER-CLOSE" => Source, CodeQuality,
        RUST_COLLECTION_COUNTER_DIRECTION = "P-RUST-COLLECTION-COUNTER-DIRECTION" => Source, ContractReview,
        RUST_PATCH_ABSENCE_DEFAULT_OVERWRITE = "P-RUST-PATCH-ABSENCE-DEFAULT-OVERWRITE" => Source, ContractReview,
        RUST_DATA_FIELD_RESET_ON_UPDATE = "P-RUST-DATA-FIELD-RESET-ON-UPDATE" => Source, ContractReview,
        RUST_ZERO_AFFECTED_ROWS_SUCCESS = "P-RUST-ZERO-AFFECTED-ROWS-SUCCESS" => Source, ContractReview,
        RUST_AFFECTED_ROWS_DISCARDED = "P-RUST-AFFECTED-ROWS-DISCARDED" => Source, ContractReview,
        RUST_FILTERED_QUERY_NOT_EXECUTED = "P-RUST-FILTERED-QUERY-NOT-EXECUTED" => Source, ContractReview,
        RUST_JSON_STRING_DOUBLE_ENCODING = "P-RUST-JSON-STRING-DOUBLE-ENCODING" => Source, ContractReview,
        RUST_VERSION_CONFLICT_ON_EQUALITY = "P-RUST-VERSION-CONFLICT-ON-EQUALITY" => Source, ContractReview,
        RUST_CONSTANT_DEDUP_KEY = "P-RUST-CONSTANT-DEDUP-KEY" => Source, ContractReview,
        RUST_FORWARDING_AUTHORITY_OMITTED = "P-RUST-FORWARDING-AUTHORITY-OMITTED" => Source, ContractReview; Authorization, PotentialVulnerability,
            "Direct delegation does not visibly forward an authority-shaped parameter.",
            "Check whether the receiver already binds the authority; otherwise forward the admitted scope.",
        RUST_FORWARDING_QUERY_PARAMETER_OMITTED = "P-RUST-FORWARDING-QUERY-PARAMETER-OMITTED" => Source, ContractReview,
        RUST_FORWARDING_CONFIG_LITERAL = "P-RUST-FORWARDING-CONFIG-LITERAL" => Source, ContractReview,
        RUST_FORWARDING_INPUT_OMITTED = "P-RUST-FORWARDING-INPUT-OMITTED" => Source, ContractReview,
        RUST_FORWARDING_ARGUMENT_ORDER = "P-RUST-FORWARDING-ARGUMENT-ORDER" => Source, ContractReview,
        RUST_FORWARDING_DUPLICATE_ARGUMENT = "P-RUST-FORWARDING-DUPLICATE-ARGUMENT" => Source, ContractReview,
        RUST_AUTH_ERROR_AS_NOT_FOUND = "P-RUST-AUTH-ERROR-AS-NOT-FOUND" => Source, ContractReview; ErrorSecurity, ReviewCandidate,
            "An authentication or access-denial variant is translated into a missing-entity variant.",
            "Verify intentional public concealment and preserve internal denial observability.",
        RUST_OPERATION_ERROR_AS_NOT_FOUND = "P-RUST-OPERATION-ERROR-AS-NOT-FOUND" => Source, ContractReview; ErrorSecurity, ReviewCandidate,
            "An unclassified lookup, visibility or recognized I/O failure is translated into a missing-entity error.",
            "Classify actual absence, deliberate public concealment and operational failure separately; preserve internal observability without disclosing sensitive failure details.",
        RUST_GRAPHQL_INTERNAL_ERROR_DISCLOSURE = "P-RUST-GRAPHQL-INTERNAL-ERROR-DISCLOSURE" => Source, ContractReview; InformationExposure, PotentialVulnerability,
            "A recognized GraphQL public message constructor or explicit database error-code adapter forwards a raw internal failure or its string representation without a visible redaction boundary.",
            "Classify the owner failure and use a bounded non-disclosing public message; preserve safe internal diagnostics separately. Review the actual message policy and source.",
        RUST_HTTP_INTERNAL_ERROR_DISCLOSURE = "P-RUST-HTTP-INTERNAL-ERROR-DISCLOSURE" => Source, ContractReview; InformationExposure, PotentialVulnerability,
            "An identified HTTP 500 constructor, transparent wrapper, file-local carrier with a visible message projection or server-function error mapper forwards the raw failure or its directly formatted diagnostic into the public message.",
            "Preserve bounded public status, code and message; keep appropriate diagnostic details internal and review whether the owner error may expose sensitive information.",
        RUST_GRPC_ERROR_STATUS_MISMATCH = "P-RUST-GRPC-ERROR-STATUS-MISMATCH" => Source, ContractReview,
        RUST_COUNT_FOR_EXISTENCE = "P-RUST-COUNT-FOR-EXISTENCE" => Source, CodeQuality,
        RUST_REDUNDANT_WHITESPACE_ADAPTER = "P-RUST-REDUNDANT-WHITESPACE-ADAPTER" => Source, CodeQuality,
        RUST_CHAR_COUNT_FOR_LIMIT = "P-RUST-CHAR-COUNT-FOR-LIMIT" => Source, CodeQuality,
        RUST_DISCARDED_RAW_OWNER = "P-RUST-DISCARDED-RAW-OWNER" => Source, CodeQuality; MemorySafety, PotentialVulnerability,
            "A recognized raw ownership transfer discards its returned pointer.",
            "Verify ownership transfer and reclamation; retain the owner or use a matching release contract.",
        RUST_DROP_BLOCKING = "P-RUST-DROP-BLOCKING" => Source, CodeQuality,
        RUST_DROP_PANIC = "P-RUST-DROP-PANIC" => Source, CodeQuality,
        RUST_DURATION_UNIT_MISMATCH = "P-RUST-DURATION-UNIT-MISMATCH" => Source, CodeQuality,
        RUST_EAGER_FALLBACK_ALLOCATION = "P-RUST-EAGER-FALLBACK-ALLOCATION" => Compiler, CodeQuality,
        RUST_EMPTY_LOOKUP_CONTRACT = "P-RUST-EMPTY-LOOKUP-CONTRACT" => Source, ContractReview,
        RUST_ERROR_CAUSE_DISCARDED = "P-RUST-ERROR-CAUSE-DISCARDED" => Compiler, CodeQuality,
        RUST_ERROR_TYPE_ERASURE = "P-RUST-ERROR-TYPE-ERASURE" => Source, CodeQuality,
        RUST_FFI_UNWIND_BOUNDARY = "P-RUST-FFI-UNWIND-BOUNDARY" => Source, CodeQuality; Ffi, PotentialVulnerability,
            "A recognized non-unwinding foreign ABI body contains a panic-capable operation.",
            "Verify unwind policy and use explicit status propagation; check panic paths.",

        RUST_FILE_SYNC_IN_LOOP = "P-RUST-FILE-SYNC-IN-LOOP" => Source, CodeQuality,
        RUST_FLUSH_IN_LOOP = "P-RUST-FLUSH-IN-LOOP" => Source, CodeQuality,
        RUST_FORGOTTEN_FRESH_OWNER = "P-RUST-FORGOTTEN-FRESH-OWNER" => Source, CodeQuality; ResourceSafety, ReviewCandidate,
            "A fresh owning value is immediately forgotten.",
            "Verify that leaking ownership is intentional and bounded; otherwise use ordinary destruction.",
        RUST_FULL_STREAM_BUFFER = "P-RUST-FULL-STREAM-BUFFER" => Source, CodeQuality; ResourceSafety, PotentialVulnerability,
            "A recognized file, socket or object-store read can materialize the full body without a visible enforced read budget.",
            "Verify independent bounds or enforce a running byte limit and applicable deadline while reading.",
        RUST_HASHMAP_DOUBLE_LOOKUP = "P-RUST-HASHMAP-DOUBLE-LOOKUP" => Source, CodeQuality,
        RUST_HTTP_FULL_BODY_BUFFER = "P-RUST-HTTP-FULL-BODY-BUFFER" => Source, CodeQuality; ResourceSafety, PotentialVulnerability,
            "A recognized HTTP response is consumed by a whole-body read without an enforceable byte limit visible in that read, including header-only preflights.",
            "Enforce a byte budget on the consumed body, including missing or misleading length.",
        RUST_IDENTICAL_CONSTANT_BRANCHES = "P-RUST-IDENTICAL-CONSTANT-BRANCHES" => Source, CodeQuality,
        RUST_IDENTITY_CONVERSION = "P-RUST-IDENTITY-CONVERSION" => Source, CodeQuality,
        RUST_IGNORED_ARGUMENT_SUCCESS = "P-RUST-IGNORED-ARGUMENT-SUCCESS" => Source, ContractReview,
        RUST_IMMEDIATE_CONSTANT_ASYNC = "P-RUST-IMMEDIATE-CONSTANT-ASYNC" => Source, CodeQuality,
        RUST_INTEGER_DIVISION_BEFORE_FLOAT = "P-RUST-INTEGER-DIVISION-BEFORE-FLOAT" => Source, CodeQuality,
        RUST_INTERMEDIATE_COLLECT = "P-RUST-INTERMEDIATE-COLLECT" => Source, CodeQuality,
        RUST_INTERVAL_RECREATED_IN_LOOP = "P-RUST-INTERVAL-RECREATED-IN-LOOP" => Source, CodeQuality,
        RUST_IO_ERROR_DISCARDED = "P-RUST-IO-ERROR-DISCARDED" => Source, CodeQuality,
        RUST_JSON_CLONE_FOR_STATUS = "P-RUST-JSON-CLONE-FOR-STATUS" => Source, CodeQuality,
        RUST_JSON_ROUND_TRIP = "P-RUST-JSON-ROUND-TRIP" => Source, CodeQuality,
        RUST_LARGE_STACK_ALLOCATION = "P-RUST-LARGE-STACK-ALLOCATION" => Source, CodeQuality,
        RUST_LIFETIME_ESCAPE_HACK = "P-RUST-LIFETIME-ESCAPE-HACK" => Source, CodeQuality,
        RUST_LINEAR_DEDUP_LOOP = "P-RUST-LINEAR-DEDUP-LOOP" => Source, CodeQuality,
        RUST_LINEAR_MEMBERSHIP_FILTER = "P-RUST-LINEAR-MEMBERSHIP-FILTER" => Source, CodeQuality,
        RUST_LINKEDLIST_LOCALITY = "P-RUST-LINKEDLIST-LOCALITY" => Source, CodeQuality,
        RUST_LITERAL_OVERFLOW_POLICY = "P-RUST-LITERAL-OVERFLOW-POLICY" => Source, CodeQuality,
        RUST_LOCK_FOR_ATOMIC = "P-RUST-LOCK-FOR-ATOMIC" => Compiler, CodeQuality,
        RUST_MAYBEUNINIT_PROOF = "P-RUST-MAYBEUNINIT-PROOF" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "A recognized assume-initialized operation requires a target validity and initialization proof.",
            "Verify target validity and initialization on success, error and panic paths before reading or dropping.",
        RUST_NAN_COMPARISON = "P-RUST-NAN-COMPARISON" => Source, CodeQuality,
        RUST_OVERALIGNMENT = "P-RUST-OVERALIGNMENT" => Source, CodeQuality,
        RUST_OVERGENERALIZED_GENERICS = "P-RUST-OVERGENERALIZED-GENERICS" => Source, CodeQuality,
        RUST_OWNED_ARGUMENT_NOT_CONSUMED = "P-RUST-OWNED-ARGUMENT-NOT-CONSUMED" => Source, CodeQuality,
        RUST_PASSTHROUGH_FUNCTION = "P-RUST-PASSTHROUGH-FUNCTION" => Source, CodeQuality,
        RUST_PIN_UNSAFE_PROJECTION = "P-RUST-PIN-UNSAFE-PROJECTION" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "An unchecked pin construction or projection is present.",
            "Verify address stability, structural pinning, lifetimes and destruction; prefer reviewed safe projections.",
        RUST_PACKED_LAYOUT_MISUSE = "P-RUST-PACKED-LAYOUT-MISUSE" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "A packed struct or union layout can have unaligned fields.",
            "Verify the wire or ABI contract and avoid ordinary references to unaligned fields.",
        RUST_POISON_RECOVERY = "P-RUST-POISON-RECOVERY" => Source, CodeQuality,
        RUST_RAW_OWNER_ROUND_TRIP = "P-RUST-RAW-OWNER-ROUND-TRIP" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "A recognized raw ownership conversion is immediately reversed.",
            "Prefer retaining ownership where equivalent; preserve deliberate ABI or representation contracts.",
        RUST_REDUNDANT_COW = "P-RUST-REDUNDANT-COW" => Source, CodeQuality,
        RUST_REDUNDANT_MANUALLYDROP = "P-RUST-REDUNDANT-MANUALLYDROP" => Source, CodeQuality,
        RUST_REDUNDANT_PIN = "P-RUST-REDUNDANT-PIN" => Source, CodeQuality,
        RUST_REDUNDANT_REFCELL = "P-RUST-REDUNDANT-REFCELL" => Source, CodeQuality,
        RUST_REDUNDANT_UNSAFE_BLOCK = "P-RUST-REDUNDANT-UNSAFE-BLOCK" => Source, CodeQuality,
        RUST_REDUNDANT_ZERO_FILL = "P-RUST-REDUNDANT-ZERO-FILL" => Source, CodeQuality,
        RUST_REFERENCE_COUNTING_OVERUSE = "P-RUST-REFERENCE-COUNTING-OVERUSE" => Source, CodeQuality,
        RUST_REGEX_COMPILE_IN_LOOP = "P-RUST-REGEX-COMPILE-IN-LOOP" => Source, CodeQuality,
        RUST_REPEATED_FILE_READ = "P-RUST-REPEATED-FILE-READ" => Source, CodeQuality,
        RUST_REPEATED_SHRINK_TO_FIT = "P-RUST-REPEATED-SHRINK-TO-FIT" => Source, CodeQuality,
        RUST_REPEATED_LINEAR_LOOKUP = "P-RUST-REPEATED-LINEAR-LOOKUP" => Source, CodeQuality,
        RUST_REPEATED_FILTER_NORMALIZATION = "P-RUST-REPEATED-FILTER-NORMALIZATION" => Source, CodeQuality,
        RUST_REPEATED_SORT = "P-RUST-REPEATED-SORT" => Source, CodeQuality,
        RUST_RETRY_WITHOUT_BOUND = "P-RUST-RETRY-WITHOUT-BOUND" => Source, CodeQuality,
        RUST_REUSE_HOT_ALLOCATIONS = "P-RUST-REUSE-HOT-ALLOCATIONS" => Source, CodeQuality,
        RUST_REVERSED_LITERAL_RANGE = "P-RUST-REVERSED-LITERAL-RANGE" => Source, CodeQuality,
        RUST_RUNTIME_CREATION_IN_LOOP = "P-RUST-RUNTIME-CREATION-IN-LOOP" => Source, CodeQuality,
        RUST_SEQUENTIAL_HTTP_GET = "P-RUST-SEQUENTIAL-HTTP-GET" => Source, CodeQuality,
        RUST_SLICE_MEMBERSHIP_IN_LOOP = "P-RUST-SLICE-MEMBERSHIP-IN-LOOP" => Source, CodeQuality,
        RUST_SMALLVEC_OVERUSE = "P-RUST-SMALLVEC-OVERUSE" => Source, CodeQuality,
        RUST_SORT_FOR_EXTREMUM = "P-RUST-SORT-FOR-EXTREMUM" => Source, CodeQuality,
        RUST_STRINGLY_TYPED_API = "P-RUST-STRINGLY-TYPED-API" => Source, CodeQuality,
        RUST_STRING_FORMAT_ALLOCATION = "P-RUST-STRING-FORMAT-ALLOCATION" => Compiler, CodeQuality,
        RUST_STRING_REBUILD_IN_LOOP = "P-RUST-STRING-REBUILD-IN-LOOP" => Source, CodeQuality,
        RUST_LITERAL_REPLACE_CHAIN = "P-RUST-LITERAL-REPLACE-CHAIN" => Source, CodeQuality,
        RUST_THREAD_SPAWN_IN_LOOP = "P-RUST-THREAD-SPAWN-IN-LOOP" => Source, CodeQuality,
        RUST_TRANSMUTE_OVERUSE = "P-RUST-TRANSMUTE-OVERUSE" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "A recognized raw bit reinterpretation bypasses ordinary conversion checks.",
            "Verify layout, alignment, provenance, lifetimes and target validity; prefer checked conversions.",
        RUST_UNBOUNDED_CHANNEL = "P-RUST-UNBOUNDED-CHANNEL" => Source, CodeQuality; ResourceSafety, ReviewCandidate,
            "A qualified unbounded channel has no local capacity limit.",
            "Verify independent producer admission or use bounded capacity and a full-queue policy.",
        RUST_UNBOUNDED_TASK_FANOUT = "P-RUST-UNBOUNDED-TASK-FANOUT" => Source, CodeQuality; ResourceSafety, ReviewCandidate,
            "A loop accumulates spawned task handles without establishing a concurrency bound in that syntax.",
            "Verify bounded input or enforced concurrency admission; measure slow-consumer behavior.",
        RUST_UNBUFFERED_FILE_BYTES = "P-RUST-UNBUFFERED-FILE-BYTES" => Source, CodeQuality,
        RUST_UNCHECKED_ALLOCATION_SIZE = "P-RUST-UNCHECKED-ALLOCATION-SIZE" => Source, CodeQuality; ResourceSafety, PotentialVulnerability,
            "A dynamic count is multiplied by element size before allocation-layout validation.",
            "Use checked arithmetic or typed layout construction; verify the maximum admissible count.",
        RUST_UNNECESSARY_BOXING = "P-RUST-UNNECESSARY-BOXING" => Source, CodeQuality,
        RUST_UNNECESSARY_CLONE = "P-RUST-UNNECESSARY-CLONE" => Source, CodeQuality,
        RUST_UNNECESSARY_NESTED_INDIRECTION = "P-RUST-UNNECESSARY-NESTED-INDIRECTION" => Source, CodeQuality,
        RUST_UNNECESSARY_OWNED_CONVERSION = "P-RUST-UNNECESSARY-OWNED-CONVERSION" => Source, CodeQuality,
        RUST_UNNECESSARY_TASK_SPAWN = "P-RUST-UNNECESSARY-TASK-SPAWN" => Source, CodeQuality,
        RUST_UNPLANNED_COLLECTION_GROWTH = "P-RUST-UNPLANNED-COLLECTION-GROWTH" => Source, CodeQuality,
        RUST_UNSAFE_BLOCK_INVARIANT = "P-RUST-UNSAFE-BLOCK-INVARIANT" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "An unsafe block lacks a nearby recognized safety rationale.",
            "Verify every unsafe precondition and document the actual invariant; a comment alone is not proof.",
        RUST_VEC_FRONT_REMOVE = "P-RUST-VEC-FRONT-REMOVE" => Source, CodeQuality,
        RUST_ZERO_COPY_OPPORTUNITY = "P-RUST-ZERO-COPY-OPPORTUNITY" => Source, CodeQuality,
        RUST_ZEROED_INVALID_TYPE = "P-RUST-ZEROED-INVALID-TYPE" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "A zero-initialization operation is present without resolved target validity.",
            "Verify that the exact target type admits all-zero representation or use a valid constructor.",
        RUST_LET_UNDERSCORE_FUTURE = "P-RUST-LET-UNDERSCORE-FUTURE" => Compiler, CodeQuality,
        RUST_LET_UNDERSCORE_LOCK = "P-RUST-LET-UNDERSCORE-LOCK" => Compiler, CodeQuality,
        RUST_LOCK_ORDER_CYCLE = "P-RUST-LOCK-ORDER-CYCLE" => Source, CodeQuality,
        RUST_LOSSY_NUMERIC_CAST = "P-RUST-LOSSY-NUMERIC-CAST" => Compiler, CodeQuality,
        RUST_SELECT_CANCEL_UNSAFE = "P-RUST-SELECT-CANCEL-UNSAFE" => Source, CodeQuality,
        RUST_STATIC_MUT_REFERENCE = "P-RUST-STATIC-MUT-REFERENCE" => Compiler, CodeQuality; MemorySafety, ReviewCandidate,
            "The imported compiler diagnostic identifies a mutable-static reference.",
            "Verify aliasing over the reference lifetime; prefer immutable static storage with synchronization.",
        RUST_UNSAFE_SEND_SYNC_CONTRACT = "P-RUST-UNSAFE-SEND-SYNC-CONTRACT" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "A manual unsafe Send or Sync implementation overrides compiler-derived guarantees.",
            "Verify ownership, aliasing, synchronization and destruction for all reachable values.",
        RUST_UNUSED_IO_AMOUNT = "P-RUST-UNUSED-IO-AMOUNT" => Compiler, CodeQuality,
        SHADOW_MACRO_HIJACK = "P-SHADOW-MACRO-HIJACK" => Source, CodeQuality,
        SILENT_EVENT_DISCARD = "P-SILENT-EVENT-DISCARD" => Source, ContractReview,
        SLOP_COMMENT = "P-SLOP-COMMENT" => Source, CodeQuality,
        SPLIT_INHERENT_IMPL_HACK = "P-SPLIT-INHERENT-IMPL-HACK" => Source, CodeQuality,
        SQLITE_UNLOCKED_RACE = "P-SQLITE-UNLOCKED-RACE" => Source, ContractReview,
        SQLSTATE_DISCRIM = "P-SQLSTATE-DISCRIM" => Source, CodeQuality,
        STALE_ALLOW_LINT = "P-STALE-ALLOW-LINT" => Source, CodeQuality,
        STRUCTURED_TRACE = "P-STRUCTURED-TRACE" => Source, ContractReview,
        SYNC_LOCK_AWAIT = "P-SYNC-LOCK-AWAIT" => Source, CodeQuality,
        SYNC_SLEEP_AWAIT = "P-SYNC-SLEEP-AWAIT" => Source, CodeQuality,
        TENANT_CACHE_PAYLOAD_IDENTITY = "P-TENANT-CACHE-PAYLOAD-IDENTITY" => Source, ContractReview; Authorization, PotentialVulnerability,
            "The recognized canonical cache fill or return boundary lacks a visible tenant identity and active-state gate.",
            "Validate admitted identity and activity before caching or returning context; test hit and fill mismatch.",
        TENANT_FALLBACK_LEAK = "P-TENANT-FALLBACK-LEAK" => Source, ContractReview; Authorization, ReviewCandidate,
            "A default tenant selector or in-memory tenant identity check requires owner-context review.",
            "Verify missing tenant fails closed and that owner queries independently enforce admitted tenant scope.",
        TEST_SKIP_AS_PASS = "P-TEST-SKIP-AS-PASS" => Source, CodeQuality,
        THISERROR_SOURCE_FIELD_COLLISION = "P-THISERROR-SOURCE-FIELD-COLLISION" => Source, CodeQuality,
        SIEM_AUDIT_RETAINED_SENDER = "P-SIEM-AUDIT-RETAINED-SENDER" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized audit processor retains its own paired bounded channel sender while waiting for receiver EOF before final SIEM batch flush.",
            "Release the internal producer before draining, or explicitly close on an owned shutdown signal and finish admitted events before final flush.",
        STORAGE_PROBE_WAITER_CANCELLATION = "P-STORAGE-PROBE-WAITER-CANCELLATION" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized Storage probe runs directly under the awaiting caller or does not retain the staging-key guard in its bounded worker.",
            "Keep the stable staging-key guard with the bounded owned probe through write/read/cleanup and drain it after admission closes.",
        STORAGE_PROBE_CLEANUP_VERIFICATION = "P-STORAGE-PROBE-CLEANUP-VERIFICATION" => Source, ContractReview; ResourceSafety, PotentialVulnerability,
            "The recognized Storage probe accepts deletion without verifying absence or treats an existing object as successful cleanup.",
            "Verify absence using the owner head result inside the cleanup deadline; accept only NotFound as verified absence.",
        TLS_DANGER_BYPASS = "P-TLS-DANGER-BYPASS" => Source, CodeQuality; NetworkFilesystem, PotentialVulnerability,
            "A recognized TLS certificate or signature verification bypass is present.",
            "Verify actual client configuration and enforce certificate and signature validation with trusted roots.",
        TRIGGER_ROW_CHANGE = "P-TRIGGER-ROW-CHANGE" => Source, ContractReview,
        TRY_FROM_LEN_PANIC = "P-TRY-FROM-LEN-PANIC" => Source, CodeQuality,
        TXN_ROLLBACK_SWALLOW = "P-TXN-ROLLBACK-SWALLOW" => Source, CodeQuality,
        TYPED_DOMAIN_ERROR = "P-TYPED-DOMAIN-ERROR" => Source, ContractReview,
        UNBOUNDED_ALLOC_OOM = "P-UNBOUNDED-ALLOC-OOM" => Source, CodeQuality; ResourceSafety, PotentialVulnerability,
            "A recognized network length or SIEM batch size reaches allocation without a visible upper-bound guard.",
            "Enforce a maximum before allocating; verify malformed and oversized input handling.",
        UNFINISHED_CODE = "P-UNFINISHED-CODE" => Source, CodeQuality,
        UNSAFE_VEC_SETLEN = "P-UNSAFE-VEC-SETLEN" => Source, CodeQuality; MemorySafety, ReviewCandidate,
            "A direct vector length mutation requires capacity and initialization invariants.",
            "Prefer safe resize or extension; verify capacity, initialized elements and panic safety for manual mutation.",
        ZERO_INCLUDE = "P-ZERO-INCLUDE" => Source, CodeQuality,
        ZERO_PANIC_PROD = "P-ZERO-PANIC-PROD" => Source, CodeQuality,
    }
}

pub(crate) fn executable_rule(id: &str) -> bool {
    rule::ACTIVE.iter().any(|rule| rule.id == id)
}

pub(crate) fn compiler_rule(id: &str) -> bool {
    rule::ACTIVE
        .iter()
        .any(|rule| rule.id == id && rule.coverage == Coverage::Compiler)
}

pub(crate) fn code_quality_rule(id: &str) -> bool {
    static CODE_QUALITY_IDS: LazyLock<BTreeSet<&'static str>> = LazyLock::new(|| {
        rule::ACTIVE
            .iter()
            .filter(|rule| rule.scope == RuleScope::CodeQuality)
            .map(|rule| rule.id)
            .collect()
    });
    CODE_QUALITY_IDS.contains(id)
}

/// Classify a finding ID using the executable catalog, independently of its
/// confidence, severity, producer and report scope.
pub fn security_family(id: &str) -> Option<SecurityFamily> {
    security_profile(id).map(|profile| profile.family)
}

/// Return the reviewed, static security profile without accessing source data.
pub fn security_profile(id: &str) -> Option<SecurityProfile> {
    static SECURITY_IDS: LazyLock<BTreeMap<&'static str, SecurityProfile>> = LazyLock::new(|| {
        rule::ACTIVE
            .iter()
            .filter_map(|rule| rule.security.map(|profile| (rule.id, *profile)))
            .collect()
    });
    SECURITY_IDS.get(id).copied()
}

#[derive(Serialize)]
struct CatalogReport<'a> {
    catalog: &'static str,
    source_rules: usize,
    compiler_rules: usize,
    owner_review: usize,
    patterns: BTreeMap<&'a str, Coverage>,
    contract_review_rules: BTreeSet<&'a str>,
}

// The inventory recognizes top-level headings and first-column table
// entries, not examples within Markdown fenced code blocks.
fn fence_marker(line: &str) -> Option<(u8, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let marker = *trimmed.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let width = trimmed.bytes().take_while(|&byte| byte == marker).count();
    (width >= 3).then(|| (marker, width, &trimmed[width..]))
}

// The repository's catalog tables use explicit outer pipes and a
// contiguous header/delimiter pair. Do not interpret general Markdown.
fn catalog_table_row(line: &str) -> Option<&str> {
    line.strip_prefix('|')?
        .trim_end_matches([' ', '\t'])
        .strip_suffix('|')
}

fn catalog_table_delimiter(header: &str, line: &str) -> bool {
    let Some(row) = catalog_table_row(line) else {
        return false;
    };
    let mut cells = row.split('|');
    cells.clone().count() == header.split('|').count()
        && cells.all(|cell| {
            let cell = cell.trim_matches([' ', '\t']);
            let cell = cell.strip_prefix(':').unwrap_or(cell);
            let cell = cell.strip_suffix(':').unwrap_or(cell);
            !cell.is_empty() && cell.bytes().all(|byte| byte == b'-')
        })
}

fn retain_documented_id<'a>(
    documented: &mut BTreeSet<&'a str>,
    id: &'a str,
    limit: usize,
) -> Result<(), String> {
    if documented.len() >= limit && !documented.contains(id) {
        return Err(format!(
            "{CATALOG}: catalog exceeds {limit} distinct pattern ID limit"
        ));
    }
    documented.insert(id);
    Ok(())
}

fn documented_ids(markdown: &str, limit: usize) -> Result<BTreeSet<&str>, String> {
    static HEADING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^#{1,6}[ \t]+").expect("valid catalog heading regex"));
    static HEADING_ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^\w-])(P-[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+)(?:[^\w-]|$)")
            .expect("valid catalog heading ID regex")
    });
    static EXACT_ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^P-[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+$").expect("valid catalog ID regex")
    });
    let mut documented = BTreeSet::new();
    let mut fence = None;
    let mut table = false;
    let mut lines = markdown.lines().peekable();
    while let Some(line) = lines.next() {
        let candidate = fence_marker(line);
        if let Some((marker, width)) = fence {
            if let Some((closing, length, tail)) = candidate
                && closing == marker
                && length >= width
                && tail.trim_matches([' ', '\t']).is_empty()
            {
                fence = None;
            }
            continue;
        }
        if let Some((marker, width, tail)) = candidate
            && (marker != b'`' || !tail.contains('`'))
        {
            fence = Some((marker, width));
            table = false;
            continue;
        }
        if let Some(heading) = HEADING.find(line) {
            table = false;
            if let Some(entry) = HEADING_ID.captures(&line[heading.end()..])
                && let Some(id) = entry.get(1)
            {
                retain_documented_id(&mut documented, id.as_str(), limit)?;
            }
        } else if let Some(row) = catalog_table_row(line) {
            if !table {
                if lines
                    .peek()
                    .is_some_and(|next| catalog_table_delimiter(row, next))
                {
                    table = true;
                    let _ = lines.next(); // Consume the delimiter, not a catalog entry.
                }
                continue;
            }
            let cell = row
                .split('|')
                .next()
                .unwrap_or("")
                .trim_matches([' ', '\t']);
            // Permit bare IDs or one balanced pair of inline-code
            // delimiters, not an unmatched backtick or a partial ID.
            let id = cell
                .strip_prefix('`')
                .and_then(|code| code.strip_suffix('`'))
                .unwrap_or(cell);
            if EXACT_ID.is_match(id) {
                retain_documented_id(&mut documented, id, limit)?;
            }
        } else {
            table = false;
        }
    }
    Ok(documented)
}

struct CatalogInventory<'a> {
    documented: BTreeSet<&'a str>,
    active: BTreeMap<&'static str, Coverage>,
}

impl CatalogInventory<'_> {
    fn counts(&self) -> (usize, usize, usize) {
        // Validation guarantees every distinct active ID is documented.
        // Owner review contains the remaining IDs, including any active
        // registry entry that is explicitly classified as owner review.
        let source = self
            .active
            .values()
            .filter(|&&coverage| coverage == Coverage::Source)
            .count();
        let compiler = self
            .active
            .values()
            .filter(|&&coverage| coverage == Coverage::Compiler)
            .count();
        (source, compiler, self.documented.len() - source - compiler)
    }
}

fn validated_inventory(markdown: &str) -> Result<CatalogInventory<'_>, String> {
    let documented = documented_ids(markdown, MAX_CATALOG_ENTRIES)?;
    let active: BTreeMap<_, _> = rule::ACTIVE
        .iter()
        .map(|rule| (rule.id, rule.coverage))
        .collect();
    if active.len() != rule::ACTIVE.len() {
        return Err("Duplicate diagnostic ID in the Doctor rule registry".to_owned());
    }
    let missing: Vec<_> = active
        .keys()
        .copied()
        .filter(|id| !documented.contains(id))
        .collect();
    if !missing.is_empty() {
        return Err(format!("Missing from {CATALOG}: {}", missing.join(", ")));
    }

    Ok(CatalogInventory { documented, active })
}

fn coverage(markdown: &str) -> Result<CatalogReport<'_>, String> {
    let inventory = validated_inventory(markdown)?;
    let (source_rules, compiler_rules, owner_review) = inventory.counts();
    let mut report = CatalogReport {
        catalog: CATALOG,
        source_rules,
        compiler_rules,
        owner_review,
        patterns: BTreeMap::new(),
        contract_review_rules: rule::ACTIVE
            .iter()
            .filter(|rule| rule.scope == RuleScope::ContractReview)
            .map(|rule| rule.id)
            .collect(),
    };
    for id in inventory.documented {
        let coverage = inventory
            .active
            .get(id)
            .copied()
            .unwrap_or(Coverage::OwnerReview);
        report.patterns.insert(id, coverage);
    }
    Ok(report)
}

// The catalog is a growing repository document; share the regular-file
// and bounded UTF-8 admission path with other Doctor working-tree inputs.
fn read_catalog(root: &Path) -> Result<String, String> {
    let target = Target {
        path: CATALOG.into(),
        blob: None,
    };
    match SourceReader::new(root).read_bounded_text(&target, MAX_CATALOG_BYTES)? {
        Admission::Admitted(markdown) => Ok(markdown),
        Admission::Skipped(reason) => Err(format!("{CATALOG}: {reason}")),
    }
}

pub(crate) fn run(root: &Path, json: bool, stdout: &mut impl Write) -> Result<i32, String> {
    let markdown = read_catalog(root)?;
    let report = coverage(&markdown)?;
    if json {
        serde_json::to_writer_pretty(&mut *stdout, &report).map_err(crate::report::output_error)?;
        writeln!(stdout).map_err(crate::report::output_error)?;
    } else {
        writeln!(
            stdout,
            "{} source rules, {} compiler rules, {} patterns for owner review",
            report.source_rules, report.compiler_rules, report.owner_review
        )
        .map_err(crate::report::output_error)?;
        for (id, coverage) in report.patterns {
            let label = match coverage {
                Coverage::Source => "source",
                Coverage::Compiler => "compiler",
                Coverage::OwnerReview => "owner review",
            };
            let scope = if report.contract_review_rules.contains(id) {
                " (contract review only)"
            } else {
                ""
            };
            writeln!(stdout, "{id}  {label}{scope}").map_err(crate::report::output_error)?;
        }
    }
    Ok(0)
}

#[derive(Serialize)]
struct SecurityRuleEntry {
    #[serde(flatten)]
    profile: SecurityProfile,
    coverage: Coverage,
    contract_review: bool,
}

#[derive(Default, Serialize)]
struct SecurityFamilyCounts {
    source_rules: usize,
    compiler_rules: usize,
    contract_review_rules: usize,
    potential_vulnerability_rules: usize,
    review_candidate_rules: usize,
}

#[derive(Serialize)]
struct SecurityCatalogReport {
    catalog: &'static str,
    scope: &'static str,
    source_rules: usize,
    compiler_rules: usize,
    contract_review_rules: usize,
    unclassified_owner_review_patterns: usize,
    unclassified_source_rules: usize,
    unclassified_compiler_rules: usize,
    families: BTreeMap<&'static str, SecurityFamilyCounts>,
    patterns: BTreeMap<&'static str, SecurityRuleEntry>,
}

pub(crate) fn run_security(
    root: &Path,
    json: bool,
    stdout: &mut impl Write,
) -> Result<i32, String> {
    let markdown = read_catalog(root)?;
    let (all_source, all_compiler, all_owner_review) = validated_inventory(&markdown)?.counts();
    drop(markdown);
    let mut report = SecurityCatalogReport {
        catalog: CATALOG,
        scope: "security_review",
        source_rules: 0,
        compiler_rules: 0,
        contract_review_rules: 0,
        unclassified_owner_review_patterns: all_owner_review,
        unclassified_source_rules: 0,
        unclassified_compiler_rules: 0,
        families: BTreeMap::new(),
        patterns: BTreeMap::new(),
    };
    for rule in rule::ACTIVE {
        let Some(profile) = rule.security else {
            continue;
        };
        let family = report.families.entry(profile.family.label()).or_default();
        match rule.coverage {
            Coverage::Source => {
                report.source_rules += 1;
                family.source_rules += 1;
            }
            Coverage::Compiler => {
                report.compiler_rules += 1;
                family.compiler_rules += 1;
            }
            Coverage::OwnerReview => {
                return Err("Non-executable security rule in the active registry".to_owned());
            }
        }
        let contract_review = rule.scope == RuleScope::ContractReview;
        report.contract_review_rules += usize::from(contract_review);
        family.contract_review_rules += usize::from(contract_review);
        match profile.evidence_level {
            SecurityEvidenceLevel::PotentialVulnerability => {
                family.potential_vulnerability_rules += 1
            }
            SecurityEvidenceLevel::ReviewCandidate => family.review_candidate_rules += 1,
        }
        report.patterns.insert(
            rule.id,
            SecurityRuleEntry {
                profile: *profile,
                coverage: rule.coverage,
                contract_review,
            },
        );
    }
    report.unclassified_source_rules = all_source - report.source_rules;
    report.unclassified_compiler_rules = all_compiler - report.compiler_rules;
    if json {
        serde_json::to_writer_pretty(&mut *stdout, &report).map_err(crate::report::output_error)?;
        writeln!(stdout).map_err(crate::report::output_error)?;
    } else {
        writeln!(
            stdout,
            "Security review: {} source rules, {} compiler rules, {} contract-review advisories",
            report.source_rules, report.compiler_rules, report.contract_review_rules
        )
        .map_err(crate::report::output_error)?;
        writeln!(
            stdout,
            "Outside this security projection: {} source rules, {} compiler rules, {} owner-review catalog patterns (not assessed for security by this selection).",
            report.unclassified_source_rules,
            report.unclassified_compiler_rules,
            report.unclassified_owner_review_patterns
        )
        .map_err(crate::report::output_error)?;
        for (name, counts) in report.families {
            writeln!(
                stdout,
                "{name}: {} source, {} compiler, {} contract review; {} potential vulnerability, {} review candidate (rule counts)",
                counts.source_rules,
                counts.compiler_rules,
                counts.contract_review_rules,
                counts.potential_vulnerability_rules,
                counts.review_candidate_rules
            )
            .map_err(crate::report::output_error)?;
        }
        for (id, entry) in report.patterns {
            let label = if entry.coverage == Coverage::Compiler {
                "compiler"
            } else {
                "source"
            };
            let scope = if entry.contract_review {
                " (contract review only)"
            } else {
                ""
            };
            writeln!(
                stdout,
                "{id}  {}  {}  {label}{scope}\n  Observed pattern: {}\n  Review: {}",
                entry.profile.family.label(),
                entry.profile.evidence_level.label(),
                entry.profile.observation,
                entry.profile.review
            )
            .map_err(crate::report::output_error)?;
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::{MAX_CATALOG_ENTRIES, documented_ids};
    use std::collections::BTreeSet;

    #[test]
    fn validated_inventory_counts_match_ordinary_report_and_reject_missing_rules() {
        use super::{Coverage, coverage, rule, validated_inventory};
        use std::fmt::Write;

        let mut markdown = String::new();
        for rule in rule::ACTIVE {
            writeln!(markdown, "### {}", rule.id).unwrap();
        }
        markdown.push_str("### P-FIXTURE-OWNER-ONLY\n### P-FIXTURE-OWNER-ONLY\n");
        let inventory = validated_inventory(&markdown).unwrap();
        let report = coverage(&markdown).unwrap();
        assert_eq!(
            inventory.counts(),
            (
                report.source_rules,
                report.compiler_rules,
                report.owner_review
            )
        );
        assert_eq!(report.patterns.len(), inventory.documented.len());
        assert!(report.patterns["P-FIXTURE-OWNER-ONLY"] == Coverage::OwnerReview);
        assert_eq!(
            inventory.counts().2,
            inventory.documented.len() - report.source_rules - report.compiler_rules
        );
        let error = validated_inventory("### P-FIXTURE-OWNER-ONLY")
            .err()
            .unwrap();
        assert!(error.contains("Missing from"));
    }

    #[test]
    fn catalog_inventory_limit_counts_only_distinct_accepted_entries() {
        let markdown = concat!(
            "### P-FIRST-RULE\n",
            "### P-FIRST-RULE\n",
            "| Pattern | Description |\n",
            "| --- | --- |\n",
            "| P-SECOND-RULE | Entry |\n",
            "| P-FIRST-RULE | Duplicate |\n",
            "```markdown\n### P-FENCED-EXAMPLE\n```\n",
        );
        assert_eq!(
            documented_ids(markdown, 2).unwrap(),
            BTreeSet::from(["P-FIRST-RULE", "P-SECOND-RULE"])
        );
        let extra = format!("{markdown}### P-THIRD-RULE\n");
        let error = documented_ids(&extra, 2).unwrap_err();
        assert!(error.contains("2 distinct pattern ID limit"));
        assert!(documented_ids("", 0).unwrap().is_empty());
        assert!(documented_ids("### P-FIRST-RULE", 0).is_err());
    }

    #[test]
    fn catalog_entries_require_complete_pattern_ids() {
        let markdown = r#"### P-ACTUAL-HEADING — Description
#### Description (`P-ACTUAL-TOKEN`)
### P-NOT-A-DECLARATION-invalid
### prefix-P-NOT-AN-ID
### P-NOT-TRAILING-DASH-
| Pattern | Description |
| --- | --- |
| `P-ACTUAL-TABLE` | Rule |
| P-ACTUAL-BARE | Rule |
| `P-UNMATCHED-OPEN | Not a rule |
| P-UNMATCHED-CLOSE` | Not a rule |
| P-PARTIAL-ID-invalid | Not a rule |
| prose P-PROSE-REFERENCE | Not a rule |
"#;
        assert_eq!(
            documented_ids(markdown, MAX_CATALOG_ENTRIES).unwrap(),
            BTreeSet::from([
                "P-ACTUAL-BARE",
                "P-ACTUAL-HEADING",
                "P-ACTUAL-TABLE",
                "P-ACTUAL-TOKEN"
            ])
        );
    }

    #[test]
    fn catalog_table_entries_require_contiguous_header_and_delimiter() {
        let markdown = r#"| `P-ORPHAN-BEFORE` | Not a table |
| Pattern | Description |
| :--- | ---: |
| `P-VALID-TABLE` | Rule |
| P-VALID-NEXT | Rule |

| P-ORPHAN-AFTER | Not a table |
| Pattern | Description |
| --- |
| P-WRONG-COLUMNS | Not a table |

### P-VALID-HEADING

| Pattern | Description |
| --- | --- |
| P-VALID-SECOND | Rule |
prose
| P-ORPHAN-PROSE | Not a table |
"#;
        assert_eq!(
            documented_ids(markdown, MAX_CATALOG_ENTRIES).unwrap(),
            BTreeSet::from([
                "P-VALID-HEADING",
                "P-VALID-NEXT",
                "P-VALID-SECOND",
                "P-VALID-TABLE"
            ])
        );
    }

    #[test]
    fn catalog_entries_ignore_fenced_examples() {
        let markdown = r#"### P-ACTUAL-HEADING
````markdown
### P-EXAMPLE-HEADING
```
| `P-EXAMPLE-TABLE` | Example |
~~~~
### P-MISMATCHED-FENCE
````
   ~~~markdown
### P-TILDE-EXAMPLE
~~~ not a closing fence
| P-EXAMPLE-AFTER-INVALID-CLOSE | Example |
   ~~~~
| Pattern | Description |
| --- | --- |
| `P-ACTUAL-TABLE` | Rule |
```rust
### P-UNCLOSED-EXAMPLE
"#;
        assert_eq!(
            documented_ids(markdown, MAX_CATALOG_ENTRIES).unwrap(),
            BTreeSet::from(["P-ACTUAL-HEADING", "P-ACTUAL-TABLE"])
        );
        let invalid_fence = "```bad`info\n### P-ACTUAL-HEADING\n";
        assert_eq!(
            documented_ids(invalid_fence, MAX_CATALOG_ENTRIES).unwrap(),
            BTreeSet::from(["P-ACTUAL-HEADING"])
        );
    }
}
