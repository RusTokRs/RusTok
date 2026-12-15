use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

const CATALOG: &str = "docs/standards/logic-hygiene-patterns.md";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Coverage {
    Source,
    Compiler,
    OwnerReview,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rule {
    id: &'static str,
    coverage: Coverage,
}

impl Rule {
    pub(crate) const fn id(self) -> &'static str {
        self.id
    }
}

pub(crate) mod rule {
    use super::{Coverage, Rule};

    macro_rules! rules {
        ($( $name:ident = $id:literal => $coverage:ident, )+) => {
            $(
                pub(crate) const $name: Rule = Rule {
                    id: $id,
                    coverage: Coverage::$coverage,
                };
            )+
            pub(super) const ACTIVE: &[Rule] = &[$($name),+];
        };
    }

    rules! {
        ANTI_SWALLOW = "P-ANTI-SWALLOW" => Source,
        ATOMIC_BACKPRESSURE = "P-ATOMIC-BACKPRESSURE" => Source,
        BATCH_QUERY = "P-BATCH-QUERY" => Source,
        BLOCKING_IO_IN_ASYNC = "P-BLOCKING-IO-IN-ASYNC" => Source,
        BOUNDED_OWNER_FACTS = "P-BOUNDED-OWNER-FACTS" => Source,
        BYTE_SLICE_PANIC = "P-BYTE-SLICE-PANIC" => Source,
        CHECK_THEN_UNWRAP = "P-CHECK-THEN-UNWRAP" => Source,
        CLIENT_PER_REQUEST = "P-CLIENT-PER-REQUEST" => Source,
        DEAD_TWIN = "P-DEAD-TWIN" => Source,
        DEV_DEP_PROD_LEAK = "P-DEV-DEP-PROD-LEAK" => Source,
        DISTRIBUTED_LEASE_OWNER = "P-DISTRIBUTED-LEASE-OWNER" => Source,
        FAIL_CLOSED = "P-FAIL-CLOSED" => Source,
        FILTER_DROPPED_ERROR = "P-FILTER-DROPPED-ERROR" => Source,
        GRPC_DEADLINE_STATUS = "P-GRPC-DEADLINE-STATUS" => Source,
        HOTPATH_ALLOC = "P-HOTPATH-ALLOC" => Source,
        ID_ENTROPY = "P-ID-ENTROPY" => Source,
        JSON_DECODE_DEFAULT = "P-JSON-DECODE-DEFAULT" => Source,
        LEPTOS_DEAD_SIGNAL = "P-LEPTOS-DEAD-SIGNAL" => Source,
        LINT_SUPPRESSION = "P-LINT-SUPPRESSION" => Source,
        LOG_RAW_PRINT = "P-LOG-RAW-PRINT" => Source,
        LOOP_HELPER_AWAIT = "P-LOOP-HELPER-AWAIT" => Source,
        LOSSY_JSON_NUMBER = "P-LOSSY-JSON-NUMBER" => Source,
        MAP_ERR_STRING_CONVERSION_MISMATCH = "P-MAP-ERR-STRING-CONVERSION-MISMATCH" => Source,
        MIGRATION_PANIC = "P-MIGRATION-PANIC" => Source,
        NIL_IDENTITY_FALLBACK = "P-NIL-IDENTITY-FALLBACK" => Source,
        NIL_UUID_COMPARE = "P-NIL-UUID-COMPARE" => Source,
        ORPHAN_SPAWN = "P-ORPHAN-SPAWN" => Source,
        OUTBOX_DETACHED = "P-OUTBOX-DETACHED" => Source,
        PTR_ARG = "P-PTR-ARG" => Source,
        RAW_SQL_INTERP = "P-RAW-SQL-INTERP" => Source,
        RELEASE_SECURITY_MODE_DRIFT = "P-RELEASE-SECURITY-MODE-DRIFT" => Source,
        RUST_ALLOCATING_SORT_KEY = "P-RUST-ALLOCATING-SORT-KEY" => Source,
        RUST_ALLOCATING_TELEMETRY_HOTPATH = "P-RUST-ALLOCATING-TELEMETRY-HOTPATH" => Source,
        RUST_ARC_NONSEND_SYNC = "P-RUST-ARC-NONSEND-SYNC" => Compiler,
        RUST_ASYNC_BUSY_WAIT = "P-RUST-ASYNC-BUSY-WAIT" => Source,
        RUST_ASYNC_MUTEX_OVERUSE = "P-RUST-ASYNC-MUTEX-OVERUSE" => Source,
        RUST_AWAIT_HOLDING_REFCELL = "P-RUST-AWAIT-HOLDING-REFCELL" => Compiler,
        RUST_BLOCKING_TASK_CANCELLATION = "P-RUST-BLOCKING-TASK-CANCELLATION" => Source,
        RUST_BLOCK_ON_IN_ASYNC = "P-RUST-BLOCK-ON-IN-ASYNC" => Source,
        RUST_BOOLEAN_PARAMETER_TRAP = "P-RUST-BOOLEAN-PARAMETER-TRAP" => Source,
        RUST_BOXED_ASYNC_IMMEDIATE_AWAIT = "P-RUST-BOXED-ASYNC-IMMEDIATE-AWAIT" => Source,
        RUST_CLONE_BEFORE_FILTER = "P-RUST-CLONE-BEFORE-FILTER" => Source,
        RUST_CLONE_BEFORE_SEARCH = "P-RUST-CLONE-BEFORE-SEARCH" => Source,
        RUST_CONSTANT_ASYNC_FUNCTION = "P-RUST-CONSTANT-ASYNC-FUNCTION" => Source,
        RUST_CONSTANT_VALIDATION = "P-RUST-CONSTANT-VALIDATION" => Source,
        RUST_SELF_COMPARISON = "P-RUST-SELF-COMPARISON" => Source,
        RUST_REPEATED_CONDITION = "P-RUST-REPEATED-CONDITION" => Source,
        RUST_CONTRADICTORY_CONDITION = "P-RUST-CONTRADICTORY-CONDITION" => Source,
        RUST_IDENTICAL_VALUE_BRANCHES = "P-RUST-IDENTICAL-VALUE-BRANCHES" => Source,
        RUST_INVERTED_RESULT_GUARD = "P-RUST-INVERTED-RESULT-GUARD" => Source,
        RUST_IGNORED_VALIDATION_RESULT = "P-RUST-IGNORED-VALIDATION-RESULT" => Source,
        RUST_DISCARDED_CALCULATION = "P-RUST-DISCARDED-CALCULATION" => Source,
        RUST_CONFIG_SHADOWED_BY_LITERAL = "P-RUST-CONFIG-SHADOWED-BY-LITERAL" => Source,
        RUST_IMMEDIATE_STATE_OVERWRITE = "P-RUST-IMMEDIATE-STATE-OVERWRITE" => Source,
        RUST_CALCULATION_OVERWRITTEN = "P-RUST-CALCULATION-OVERWRITTEN" => Source,
        RUST_VALIDATION_BEFORE_SUCCESS = "P-RUST-VALIDATION-BEFORE-SUCCESS" => Source,
        RUST_MUTATION_BEFORE_SUCCESS = "P-RUST-MUTATION-BEFORE-SUCCESS" => Source,
        RUST_GUARD_TARGET_MISMATCH = "P-RUST-GUARD-TARGET-MISMATCH" => Source,
        RUST_MUTATION_BEFORE_VALIDATION = "P-RUST-MUTATION-BEFORE-VALIDATION" => Source,
        RUST_REPEATED_MUTATION = "P-RUST-REPEATED-MUTATION" => Source,
        RUST_VALIDATION_RESULT_REPLACED = "P-RUST-VALIDATION-RESULT-REPLACED" => Source,
        RUST_STALE_VALIDATION = "P-RUST-STALE-VALIDATION" => Source,
        RUST_PARTIAL_MUTATION_SEQUENCE = "P-RUST-PARTIAL-MUTATION-SEQUENCE" => Source,
        RUST_TRANSACTION_AFTER_FINALIZATION = "P-RUST-TRANSACTION-AFTER-FINALIZATION" => Source,
        RUST_RETRY_UNCLASSIFIED_MUTATION = "P-RUST-RETRY-UNCLASSIFIED-MUTATION" => Source,
        RUST_SUCCESS_BEFORE_MUTATION = "P-RUST-SUCCESS-BEFORE-MUTATION" => Source,
        RUST_MATCH_ERROR_FALLBACK = "P-RUST-MATCH-ERROR-FALLBACK" => Source,
        RUST_VALIDATION_FAIL_OPEN = "P-RUST-VALIDATION-FAIL-OPEN" => Source,
        RUST_CONSTANT_QUANTIFIER = "P-RUST-CONSTANT-QUANTIFIER" => Source,
        RUST_FILTER_MAP_ALWAYS_NONE = "P-RUST-FILTER-MAP-ALWAYS-NONE" => Source,
        RUST_INDEX_UPPER_BOUND_GAP = "P-RUST-INDEX-UPPER-BOUND-GAP" => Source,
        RUST_PRE_MUTATION_SNAPSHOT_RETURNED = "P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED" => Source,
        RUST_LOOP_FIRST_SUCCESS = "P-RUST-LOOP-FIRST-SUCCESS" => Source,
        RUST_REQUIRED_FIELDS_CONJUNCTION = "P-RUST-REQUIRED-FIELDS-CONJUNCTION" => Source,
        RUST_IMPOSSIBLE_RANGE_REJECTION = "P-RUST-IMPOSSIBLE-RANGE-REJECTION" => Source,
        RUST_IDENTITY_FIELD_SELF_CHECK = "P-RUST-IDENTITY-FIELD-SELF-CHECK" => Source,
        RUST_IDENTITY_RESET_ON_UPDATE = "P-RUST-IDENTITY-RESET-ON-UPDATE" => Source,
        RUST_TENANT_FIELD_IDENTITY_MISMATCH = "P-RUST-TENANT-FIELD-IDENTITY-MISMATCH" => Source,
        RUST_RECIPROCAL_FIELD_MAPPING = "P-RUST-RECIPROCAL-FIELD-MAPPING" => Source,
        RUST_INVERTED_EMPTY_GUARD = "P-RUST-INVERTED-EMPTY-GUARD" => Source,
        RUST_MIXED_NAMED_UNITS = "P-RUST-MIXED-NAMED-UNITS" => Source,
        RUST_MONEY_MINOR_UNITS_FLOAT = "P-RUST-MONEY-MINOR-UNITS-FLOAT" => Source,
        RUST_PERCENT_DIVISION_BEFORE_FLOAT = "P-RUST-PERCENT-DIVISION-BEFORE-FLOAT" => Source,
        RUST_MONEY_ROUNDED_BEFORE_SCALING = "P-RUST-MONEY-ROUNDED-BEFORE-SCALING" => Source,
        RUST_PERCENT_SCALE_OMITTED = "P-RUST-PERCENT-SCALE-OMITTED" => Source,
        RUST_REMAINING_ADDS_CONSUMPTION = "P-RUST-REMAINING-ADDS-CONSUMPTION" => Source,
        RUST_PAGINATION_OFFSET_OPERATOR = "P-RUST-PAGINATION-OFFSET-OPERATOR" => Source,
        RUST_REVERSED_ELAPSED_SUBTRACTION = "P-RUST-REVERSED-ELAPSED-SUBTRACTION" => Source,
        RUST_CHECKED_ARITHMETIC_ZERO_FALLBACK = "P-RUST-CHECKED-ARITHMETIC-ZERO-FALLBACK" => Source,
        RUST_DISCARDED_ASYNC_BLOCK = "P-RUST-DISCARDED-ASYNC-BLOCK" => Source,
        RUST_JOIN_INNER_RESULT_DISCARDED = "P-RUST-JOIN-INNER-RESULT-DISCARDED" => Source,
        RUST_EVENT_BEFORE_MUTATION = "P-RUST-EVENT-BEFORE-MUTATION" => Source,
        RUST_REPEATED_EVENT_PUBLICATION = "P-RUST-REPEATED-EVENT-PUBLICATION" => Source,
        RUST_CACHE_INVALIDATION_BEFORE_MUTATION = "P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION" => Source,
        RUST_CACHED_PRE_MUTATION_RETURNED = "P-RUST-CACHED-PRE-MUTATION-RETURNED" => Source,
        RUST_RESOURCE_USED_AFTER_CLOSE = "P-RUST-RESOURCE-USED-AFTER-CLOSE" => Source,
        RUST_COLLECTION_COUNTER_DIRECTION = "P-RUST-COLLECTION-COUNTER-DIRECTION" => Source,
        RUST_PATCH_ABSENCE_DEFAULT_OVERWRITE = "P-RUST-PATCH-ABSENCE-DEFAULT-OVERWRITE" => Source,
        RUST_DATA_FIELD_RESET_ON_UPDATE = "P-RUST-DATA-FIELD-RESET-ON-UPDATE" => Source,
        RUST_ZERO_AFFECTED_ROWS_SUCCESS = "P-RUST-ZERO-AFFECTED-ROWS-SUCCESS" => Source,
        RUST_AFFECTED_ROWS_DISCARDED = "P-RUST-AFFECTED-ROWS-DISCARDED" => Source,
        RUST_FILTERED_QUERY_NOT_EXECUTED = "P-RUST-FILTERED-QUERY-NOT-EXECUTED" => Source,
        RUST_JSON_STRING_DOUBLE_ENCODING = "P-RUST-JSON-STRING-DOUBLE-ENCODING" => Source,
        RUST_VERSION_CONFLICT_ON_EQUALITY = "P-RUST-VERSION-CONFLICT-ON-EQUALITY" => Source,
        RUST_CONSTANT_DEDUP_KEY = "P-RUST-CONSTANT-DEDUP-KEY" => Source,
        RUST_FORWARDING_AUTHORITY_OMITTED = "P-RUST-FORWARDING-AUTHORITY-OMITTED" => Source,
        RUST_FORWARDING_QUERY_PARAMETER_OMITTED = "P-RUST-FORWARDING-QUERY-PARAMETER-OMITTED" => Source,
        RUST_FORWARDING_CONFIG_LITERAL = "P-RUST-FORWARDING-CONFIG-LITERAL" => Source,
        RUST_FORWARDING_INPUT_OMITTED = "P-RUST-FORWARDING-INPUT-OMITTED" => Source,
        RUST_FORWARDING_ARGUMENT_ORDER = "P-RUST-FORWARDING-ARGUMENT-ORDER" => Source,
        RUST_FORWARDING_DUPLICATE_ARGUMENT = "P-RUST-FORWARDING-DUPLICATE-ARGUMENT" => Source,
        RUST_AUTH_ERROR_AS_NOT_FOUND = "P-RUST-AUTH-ERROR-AS-NOT-FOUND" => Source,
        RUST_GRPC_ERROR_STATUS_MISMATCH = "P-RUST-GRPC-ERROR-STATUS-MISMATCH" => Source,
        RUST_COUNT_FOR_EXISTENCE = "P-RUST-COUNT-FOR-EXISTENCE" => Source,
        RUST_DISCARDED_RAW_OWNER = "P-RUST-DISCARDED-RAW-OWNER" => Source,
        RUST_DROP_BLOCKING = "P-RUST-DROP-BLOCKING" => Source,
        RUST_DROP_PANIC = "P-RUST-DROP-PANIC" => Source,
        RUST_DURATION_UNIT_MISMATCH = "P-RUST-DURATION-UNIT-MISMATCH" => Source,
        RUST_EAGER_FALLBACK_ALLOCATION = "P-RUST-EAGER-FALLBACK-ALLOCATION" => Source,
        RUST_EMPTY_LOOKUP_CONTRACT = "P-RUST-EMPTY-LOOKUP-CONTRACT" => Source,
        RUST_ERROR_CAUSE_DISCARDED = "P-RUST-ERROR-CAUSE-DISCARDED" => Source,
        RUST_ERROR_TYPE_ERASURE = "P-RUST-ERROR-TYPE-ERASURE" => Source,
        RUST_FFI_UNWIND_BOUNDARY = "P-RUST-FFI-UNWIND-BOUNDARY" => Source,

        RUST_FILE_SYNC_IN_LOOP = "P-RUST-FILE-SYNC-IN-LOOP" => Source,
        RUST_FLUSH_IN_LOOP = "P-RUST-FLUSH-IN-LOOP" => Source,
        RUST_FORGOTTEN_FRESH_OWNER = "P-RUST-FORGOTTEN-FRESH-OWNER" => Source,
        RUST_FULL_STREAM_BUFFER = "P-RUST-FULL-STREAM-BUFFER" => Source,
        RUST_HASHMAP_DOUBLE_LOOKUP = "P-RUST-HASHMAP-DOUBLE-LOOKUP" => Source,
        RUST_HTTP_FULL_BODY_BUFFER = "P-RUST-HTTP-FULL-BODY-BUFFER" => Source,
        RUST_IDENTICAL_CONSTANT_BRANCHES = "P-RUST-IDENTICAL-CONSTANT-BRANCHES" => Source,
        RUST_IDENTITY_CONVERSION = "P-RUST-IDENTITY-CONVERSION" => Source,
        RUST_IGNORED_ARGUMENT_SUCCESS = "P-RUST-IGNORED-ARGUMENT-SUCCESS" => Source,
        RUST_IMMEDIATE_CONSTANT_ASYNC = "P-RUST-IMMEDIATE-CONSTANT-ASYNC" => Source,
        RUST_INTEGER_DIVISION_BEFORE_FLOAT = "P-RUST-INTEGER-DIVISION-BEFORE-FLOAT" => Source,
        RUST_INTERMEDIATE_COLLECT = "P-RUST-INTERMEDIATE-COLLECT" => Source,
        RUST_INTERVAL_RECREATED_IN_LOOP = "P-RUST-INTERVAL-RECREATED-IN-LOOP" => Source,
        RUST_IO_ERROR_DISCARDED = "P-RUST-IO-ERROR-DISCARDED" => Source,
        RUST_JSON_ROUND_TRIP = "P-RUST-JSON-ROUND-TRIP" => Source,
        RUST_LARGE_STACK_ALLOCATION = "P-RUST-LARGE-STACK-ALLOCATION" => Source,
        RUST_LIFETIME_ESCAPE_HACK = "P-RUST-LIFETIME-ESCAPE-HACK" => Source,
        RUST_LINEAR_DEDUP_LOOP = "P-RUST-LINEAR-DEDUP-LOOP" => Source,
        RUST_LINEAR_MEMBERSHIP_FILTER = "P-RUST-LINEAR-MEMBERSHIP-FILTER" => Source,
        RUST_LINKEDLIST_LOCALITY = "P-RUST-LINKEDLIST-LOCALITY" => Source,
        RUST_LITERAL_OVERFLOW_POLICY = "P-RUST-LITERAL-OVERFLOW-POLICY" => Source,
        RUST_LOCK_FOR_ATOMIC = "P-RUST-LOCK-FOR-ATOMIC" => Source,
        RUST_MAYBEUNINIT_PROOF = "P-RUST-MAYBEUNINIT-PROOF" => Source,
        RUST_NAN_COMPARISON = "P-RUST-NAN-COMPARISON" => Source,
        RUST_OVERALIGNMENT = "P-RUST-OVERALIGNMENT" => Source,
        RUST_OVERGENERALIZED_GENERICS = "P-RUST-OVERGENERALIZED-GENERICS" => Source,
        RUST_OWNED_ARGUMENT_NOT_CONSUMED = "P-RUST-OWNED-ARGUMENT-NOT-CONSUMED" => Source,
        RUST_PASSTHROUGH_FUNCTION = "P-RUST-PASSTHROUGH-FUNCTION" => Source,
        RUST_PIN_UNSAFE_PROJECTION = "P-RUST-PIN-UNSAFE-PROJECTION" => Source,
        RUST_PACKED_LAYOUT_MISUSE = "P-RUST-PACKED-LAYOUT-MISUSE" => Source,
        RUST_POISON_RECOVERY = "P-RUST-POISON-RECOVERY" => Source,
        RUST_RAW_OWNER_ROUND_TRIP = "P-RUST-RAW-OWNER-ROUND-TRIP" => Source,
        RUST_REDUNDANT_COW = "P-RUST-REDUNDANT-COW" => Source,
        RUST_REDUNDANT_MANUALLYDROP = "P-RUST-REDUNDANT-MANUALLYDROP" => Source,
        RUST_REDUNDANT_PIN = "P-RUST-REDUNDANT-PIN" => Source,
        RUST_REDUNDANT_REFCELL = "P-RUST-REDUNDANT-REFCELL" => Source,
        RUST_REDUNDANT_UNSAFE_BLOCK = "P-RUST-REDUNDANT-UNSAFE-BLOCK" => Source,
        RUST_REDUNDANT_ZERO_FILL = "P-RUST-REDUNDANT-ZERO-FILL" => Source,
        RUST_REFERENCE_COUNTING_OVERUSE = "P-RUST-REFERENCE-COUNTING-OVERUSE" => Source,
        RUST_REGEX_COMPILE_IN_LOOP = "P-RUST-REGEX-COMPILE-IN-LOOP" => Source,
        RUST_REPEATED_FILE_READ = "P-RUST-REPEATED-FILE-READ" => Source,
        RUST_REPEATED_SHRINK_TO_FIT = "P-RUST-REPEATED-SHRINK-TO-FIT" => Source,
        RUST_REPEATED_SORT = "P-RUST-REPEATED-SORT" => Source,
        RUST_RETRY_WITHOUT_BOUND = "P-RUST-RETRY-WITHOUT-BOUND" => Source,
        RUST_REUSE_HOT_ALLOCATIONS = "P-RUST-REUSE-HOT-ALLOCATIONS" => Source,
        RUST_REVERSED_LITERAL_RANGE = "P-RUST-REVERSED-LITERAL-RANGE" => Source,
        RUST_RUNTIME_CREATION_IN_LOOP = "P-RUST-RUNTIME-CREATION-IN-LOOP" => Source,
        RUST_SEQUENTIAL_HTTP_GET = "P-RUST-SEQUENTIAL-HTTP-GET" => Source,
        RUST_SLICE_MEMBERSHIP_IN_LOOP = "P-RUST-SLICE-MEMBERSHIP-IN-LOOP" => Source,
        RUST_SMALLVEC_OVERUSE = "P-RUST-SMALLVEC-OVERUSE" => Source,
        RUST_SORT_FOR_EXTREMUM = "P-RUST-SORT-FOR-EXTREMUM" => Source,
        RUST_STRINGLY_TYPED_API = "P-RUST-STRINGLY-TYPED-API" => Source,
        RUST_STRING_FORMAT_ALLOCATION = "P-RUST-STRING-FORMAT-ALLOCATION" => Source,
        RUST_STRING_REBUILD_IN_LOOP = "P-RUST-STRING-REBUILD-IN-LOOP" => Source,
        RUST_THREAD_SPAWN_IN_LOOP = "P-RUST-THREAD-SPAWN-IN-LOOP" => Source,
        RUST_TRANSMUTE_OVERUSE = "P-RUST-TRANSMUTE-OVERUSE" => Source,
        RUST_UNBOUNDED_CHANNEL = "P-RUST-UNBOUNDED-CHANNEL" => Source,
        RUST_UNBOUNDED_TASK_FANOUT = "P-RUST-UNBOUNDED-TASK-FANOUT" => Source,
        RUST_UNBUFFERED_FILE_BYTES = "P-RUST-UNBUFFERED-FILE-BYTES" => Source,
        RUST_UNCHECKED_ALLOCATION_SIZE = "P-RUST-UNCHECKED-ALLOCATION-SIZE" => Source,
        RUST_UNNECESSARY_BOXING = "P-RUST-UNNECESSARY-BOXING" => Source,
        RUST_UNNECESSARY_CLONE = "P-RUST-UNNECESSARY-CLONE" => Source,
        RUST_UNNECESSARY_NESTED_INDIRECTION = "P-RUST-UNNECESSARY-NESTED-INDIRECTION" => Source,
        RUST_UNNECESSARY_OWNED_CONVERSION = "P-RUST-UNNECESSARY-OWNED-CONVERSION" => Source,
        RUST_UNNECESSARY_TASK_SPAWN = "P-RUST-UNNECESSARY-TASK-SPAWN" => Source,
        RUST_UNPLANNED_COLLECTION_GROWTH = "P-RUST-UNPLANNED-COLLECTION-GROWTH" => Source,
        RUST_UNSAFE_BLOCK_INVARIANT = "P-RUST-UNSAFE-BLOCK-INVARIANT" => Source,
        RUST_VEC_FRONT_REMOVE = "P-RUST-VEC-FRONT-REMOVE" => Source,
        RUST_ZERO_COPY_OPPORTUNITY = "P-RUST-ZERO-COPY-OPPORTUNITY" => Source,
        RUST_ZEROED_INVALID_TYPE = "P-RUST-ZEROED-INVALID-TYPE" => Source,
        RUST_LET_UNDERSCORE_FUTURE = "P-RUST-LET-UNDERSCORE-FUTURE" => Compiler,
        RUST_LET_UNDERSCORE_LOCK = "P-RUST-LET-UNDERSCORE-LOCK" => Compiler,
        RUST_LOCK_ORDER_CYCLE = "P-RUST-LOCK-ORDER-CYCLE" => Source,
        RUST_LOSSY_NUMERIC_CAST = "P-RUST-LOSSY-NUMERIC-CAST" => Compiler,
        RUST_SELECT_CANCEL_UNSAFE = "P-RUST-SELECT-CANCEL-UNSAFE" => Source,
        RUST_STATIC_MUT_REFERENCE = "P-RUST-STATIC-MUT-REFERENCE" => Compiler,
        RUST_UNSAFE_SEND_SYNC_CONTRACT = "P-RUST-UNSAFE-SEND-SYNC-CONTRACT" => Source,
        RUST_UNUSED_IO_AMOUNT = "P-RUST-UNUSED-IO-AMOUNT" => Compiler,
        SHADOW_MACRO_HIJACK = "P-SHADOW-MACRO-HIJACK" => Source,
        SILENT_EVENT_DISCARD = "P-SILENT-EVENT-DISCARD" => Source,
        SLOP_COMMENT = "P-SLOP-COMMENT" => Source,
        SPLIT_INHERENT_IMPL_HACK = "P-SPLIT-INHERENT-IMPL-HACK" => Source,
        SQLITE_UNLOCKED_RACE = "P-SQLITE-UNLOCKED-RACE" => Source,
        SQLSTATE_DISCRIM = "P-SQLSTATE-DISCRIM" => Source,
        STALE_ALLOW_LINT = "P-STALE-ALLOW-LINT" => Source,
        STRUCTURED_TRACE = "P-STRUCTURED-TRACE" => Source,
        SYNC_LOCK_AWAIT = "P-SYNC-LOCK-AWAIT" => Source,
        SYNC_SLEEP_AWAIT = "P-SYNC-SLEEP-AWAIT" => Source,
        TENANT_FALLBACK_LEAK = "P-TENANT-FALLBACK-LEAK" => Source,
        TEST_SKIP_AS_PASS = "P-TEST-SKIP-AS-PASS" => Source,
        THISERROR_SOURCE_FIELD_COLLISION = "P-THISERROR-SOURCE-FIELD-COLLISION" => Source,
        TLS_DANGER_BYPASS = "P-TLS-DANGER-BYPASS" => Source,
        TRIGGER_ROW_CHANGE = "P-TRIGGER-ROW-CHANGE" => Source,
        TRY_FROM_LEN_PANIC = "P-TRY-FROM-LEN-PANIC" => Source,
        TXN_ROLLBACK_SWALLOW = "P-TXN-ROLLBACK-SWALLOW" => Source,
        TYPED_DOMAIN_ERROR = "P-TYPED-DOMAIN-ERROR" => Source,
        UNBOUNDED_ALLOC_OOM = "P-UNBOUNDED-ALLOC-OOM" => Source,
        UNFINISHED_CODE = "P-UNFINISHED-CODE" => Source,
        UNSAFE_VEC_SETLEN = "P-UNSAFE-VEC-SETLEN" => Source,
        ZERO_INCLUDE = "P-ZERO-INCLUDE" => Source,
        ZERO_PANIC_PROD = "P-ZERO-PANIC-PROD" => Source,
    }
}

#[derive(Serialize)]
struct CatalogReport<'a> {
    catalog: &'static str,
    source_rules: usize,
    compiler_rules: usize,
    owner_review: usize,
    patterns: BTreeMap<&'a str, Coverage>,
}

fn coverage(markdown: &str) -> Result<CatalogReport<'_>, String> {
    static IDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^(?:#{1,6}[ \t]+[^\r\n]*?\b(P-[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+)\b|\|[ \t]*`?(P-[A-Z][A-Z0-9]*(?:-[A-Z0-9]+)+)`?[ \t]*\|)")
            .expect("valid catalog entry regex")
    });
    let documented: BTreeSet<_> = IDS
        .captures_iter(markdown)
        .filter_map(|entry| entry.get(1).or_else(|| entry.get(2)))
        .map(|id| id.as_str())
        .collect();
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

    let mut report = CatalogReport {
        catalog: CATALOG,
        source_rules: 0,
        compiler_rules: 0,
        owner_review: 0,
        patterns: BTreeMap::new(),
    };
    for id in documented {
        let coverage = active.get(id).copied().unwrap_or(Coverage::OwnerReview);
        match coverage {
            Coverage::Source => report.source_rules += 1,
            Coverage::Compiler => report.compiler_rules += 1,
            Coverage::OwnerReview => report.owner_review += 1,
        }
        report.patterns.insert(id, coverage);
    }
    Ok(report)
}

pub(crate) fn run(root: &Path, json: bool, stdout: &mut impl Write) -> Result<i32, String> {
    let path = root.join(CATALOG);
    let markdown =
        fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let report = coverage(&markdown)?;
    if json {
        writeln!(
            stdout,
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        )
        .map_err(crate::report::output_error)?;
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
            writeln!(stdout, "{id}  {label}").map_err(crate::report::output_error)?;
        }
    }
    Ok(0)
}
