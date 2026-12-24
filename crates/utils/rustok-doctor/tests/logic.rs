use std::path::Path;

use rustok_doctor::{Confidence, scan_source};

#[test]
fn reports_narrow_logic_candidates() {
    let source = r#"
fn logic(a: bool, b: bool, x: i32, y: i32) {
    let _ = a && a;
    let _ = a || !a;
    let _ = (x == y) && (x != y);
    let _ = x == x;
    if a { first(); } else if a { second(); }
    let _ = if a { x } else { x };
    validate_input(x);
    let _ = auth.can_access(x);
    x + y;
    let limit = config.limit;
    let limit = 42;
    state = 1;
    state = 2;
}
fn failure(result: Result<(), Error>) -> Result<(), Error> {
    if result.is_err() { return Ok(()); }
    if result.is_ok() { return Err(Error); }
    result
}
async fn admission() {
    let _ = validate_input(1).await;
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-REPEATED-CONDITION", &[3, 7][..]),
        ("P-RUST-CONTRADICTORY-CONDITION", &[4, 5][..]),
        ("P-RUST-SELF-COMPARISON", &[6][..]),
        ("P-RUST-IDENTICAL-VALUE-BRANCHES", &[8][..]),
        ("P-RUST-IGNORED-VALIDATION-RESULT", &[9, 10, 23][..]),
        ("P-RUST-DISCARDED-CALCULATION", &[11][..]),
        ("P-RUST-CONFIG-SHADOWED-BY-LITERAL", &[13][..]),
        ("P-RUST-IMMEDIATE-STATE-OVERWRITE", &[15][..]),
        ("P-RUST-INVERTED-RESULT-GUARD", &[18, 19][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn preserves_distinct_effectful_and_handled_expressions() {
    let source = r#"
fn logic(a: bool, b: bool, x: i32, y: i32) {
    let _ = a && b;
    let _ = check() && check();
    let _ = check() == check();
    let _ = x == y;
    if a { first(); } else if b { second(); }
    if check() { first(); } else if check() { second(); }
    let _ = if a { x } else { y };
    let _ = if a { mutate(); x } else { x };
    validate_input(x)?;
    if auth.can_access(x) { execute(); }
    let _valid = validate_input(x);
    let value = x + y;
    state = 1;
    observe(state);
    state = 2;
    let limit = config.limit;
    observe(limit);
    let limit = 42;
}
fn failure(result: Result<(), Error>) -> Result<(), Error> {
    if result.is_err() { return Err(Error); }
    if result.is_ok() { return Ok(()); }
    result
}
#[cfg(test)]
mod tests {
    fn example(a: bool) { let _ = a && a; validate_input(1); }
}
"#;
    let ids = [
        "P-RUST-REPEATED-CONDITION",
        "P-RUST-CONTRADICTORY-CONDITION",
        "P-RUST-SELF-COMPARISON",
        "P-RUST-IDENTICAL-VALUE-BRANCHES",
        "P-RUST-IGNORED-VALIDATION-RESULT",
        "P-RUST-DISCARDED-CALCULATION",
        "P-RUST-CONFIG-SHADOWED-BY-LITERAL",
        "P-RUST-IMMEDIATE-STATE-OVERWRITE",
        "P-RUST-INVERTED-RESULT-GUARD",
    ];
    for path in ["src/service.rs", "tests/logic.rs"] {
        assert!(
            scan_source(Path::new(path), source)
                .iter()
                .all(|f| !ids.contains(&f.pattern_id))
        );
    }
    assert!(
        scan_source(
            Path::new("tests/logic.rs"),
            "fn sample(a: bool) { let _ = a && a; }"
        )
        .iter()
        .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn reports_local_data_flow_and_ordering_candidates() {
    let source = r#"
fn arithmetic(x: i32, y: i32) {
    let mut total: i32 = x + y;
    total = 0;
    let count = x * y;
    let count = 10;
    amount = x - y;
    amount = 0;
}
fn validation(input: Input) -> Result<(), Error> {
    let valid = validate(input);
    Ok(())
}
async fn ignored(input: Input) -> Result<(), Error> {
    let _ = repo.save(input).await;
    Ok(())
}
fn mismatch(a: Id, b: Id) -> Result<(), Error> {
    if !auth.can_access(a) { return Err(Error); }
    repo.update(b)?;
    if first.is_none() { return Err(Error); }
    let value = second.unwrap();
    Ok(())
}
fn ordered(input: Input) -> Result<(), Error> {
    repo.save(input)?;
    if !validate(input) { return Err(Error); }
    repo.insert(input)?;
    repo.insert(input)?;
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-CALCULATION-OVERWRITTEN", &[4, 6, 8][..]),
        ("P-RUST-VALIDATION-BEFORE-SUCCESS", &[12][..]),
        ("P-RUST-MUTATION-BEFORE-SUCCESS", &[16][..]),
        ("P-RUST-GUARD-TARGET-MISMATCH", &[20, 22][..]),
        ("P-RUST-MUTATION-BEFORE-VALIDATION", &[27][..]),
        ("P-RUST-REPEATED-MUTATION", &[29][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn local_flow_rules_preserve_consumers_and_explicit_propagation() {
    let source = r#"
fn arithmetic(x: i32, y: i32) {
    let mut total: i32 = x + y;
    consume(total);
    total = 0;
    let count = x * y;
    let count = count + 1;
    amount = x - y;
    amount = amount + 1;
}
fn validation(input: Input) -> Result<(), Error> {
    let valid = validate(input);
    if !valid { return Err(Error); }
    Ok(())
}
async fn checked(input: Input) -> Result<(), Error> {
    let _ = repo.save(input).await?;
    Ok(())
}
fn ordered(a: Id, b: Id) -> Result<(), Error> {
    if !auth.can_access(a) { return Err(Error); }
    repo.update(a)?;
    if first.is_none() { return Err(Error); }
    let value = first.unwrap();
    if !validate(b) { return Err(Error); }
    repo.insert(b)?;
    repo.insert(a)?;
    other.insert(a)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    fn sample(input: Input) -> Result<(), Error> {
        let valid = validate(input);
        Ok(())
    }
}
"#;
    let ids = [
        "P-RUST-CALCULATION-OVERWRITTEN",
        "P-RUST-VALIDATION-BEFORE-SUCCESS",
        "P-RUST-MUTATION-BEFORE-SUCCESS",
        "P-RUST-GUARD-TARGET-MISMATCH",
        "P-RUST-MUTATION-BEFORE-VALIDATION",
        "P-RUST-REPEATED-MUTATION",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    assert!(findings.iter().all(|f| !ids.contains(&f.pattern_id)));
    let test_source = "fn sample(x: i32) { let n = x + 1; let n = 0; }";
    assert!(
        scan_source(Path::new("tests/flow.rs"), test_source)
            .iter()
            .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn typed_config_shadowing_is_detected() {
    let source = "fn sample() {\n let limit: u32 = config.limit;\n let limit: u32 = 5;\n}";
    let findings = scan_source(Path::new("src/service.rs"), source);
    assert!(
        findings
            .iter()
            .any(|f| f.pattern_id == "P-RUST-CONFIG-SHADOWED-BY-LITERAL" && f.line == 3)
    );
}

#[test]
fn local_flow_distinguishes_await_and_propagation_shapes() {
    let source = r#"
async fn distinct(input: Input) -> Result<(), Error> {
    repo.save(input).await?;
    repo.save(input)?;
    let saved = repo.insert(input).await?;
    Ok(())
}
fn named(input: Input) -> Result<(), Error> {
    let outcome = repo.save(input);
    return Ok(());
}
fn explicit(input: Input) -> Result<(), Error> {
    let valid = validate(input);
    return Ok(());
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    assert!(
        findings
            .iter()
            .all(|f| f.pattern_id != "P-RUST-REPEATED-MUTATION")
    );
    for (id, expected) in [
        ("P-RUST-MUTATION-BEFORE-SUCCESS", 10),
        ("P-RUST-VALIDATION-BEFORE-SUCCESS", 14),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == id)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, [expected], "{id}");
    }
}

#[test]
fn detects_bounded_flow_and_effect_lifecycle_candidates() {
    let source = r#"
fn lost(input: Input, x: i32) -> Result<(), Error> {
    let total = x + 1;
    let label = "total";
    let total = 0;
    let valid = validate(input);
    let marker = 1;
    let mode = false;
    Ok(())
}
fn dropped(input: Input) -> Result<(), Error> {
    let saved = repo.save(input);
    let marker = 1;
    Ok(())
}
fn replaced(input: Input) {
    let valid = validate(input);
    let valid = true;
}
fn stale(mut input: Input, other: Input) -> Result<(), Error> {
    if !validate(input) { return Err(Error); }
    input = other;
    repo.save(input)?;
    let valid = validate(input);
    input = other;
    if !valid { return Err(Error); }
    repo.update(input)?;
    Ok(())
}
fn partial(input: Input) -> Result<(), Error> {
    repo.save(input)?;
    index.update(input)?;
    tx.commit()?;
    tx.insert(input)?;
    txn.rollback()?;
    txn.commit()?;
    Ok(())
}
async fn retry(input: Input) -> Result<(), Error> {
    let saved = repo.save(input).await;
    if saved.is_err() { repo.save(input).await?; }
    state.completed = true;
    repo.update(input).await?;
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-CALCULATION-OVERWRITTEN", &[5][..]),
        ("P-RUST-VALIDATION-BEFORE-SUCCESS", &[9][..]),
        ("P-RUST-MUTATION-BEFORE-SUCCESS", &[14][..]),
        ("P-RUST-VALIDATION-RESULT-REPLACED", &[18][..]),
        ("P-RUST-STALE-VALIDATION", &[23, 27][..]),
        ("P-RUST-PARTIAL-MUTATION-SEQUENCE", &[32][..]),
        ("P-RUST-TRANSACTION-AFTER-FINALIZATION", &[34, 36][..]),
        ("P-RUST-RETRY-UNCLASSIFIED-MUTATION", &[41][..]),
        ("P-RUST-SUCCESS-BEFORE-MUTATION", &[43][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn bounded_flow_stops_at_uses_unknown_effects_and_new_validation() {
    let source = r#"
fn lost(input: Input, x: i32) -> Result<(), Error> {
    let total = x + 1;
    let label = "total";
    consume(total);
    let total = 0;
    let valid = validate(input);
    let marker = 1;
    if !valid { return Err(Error); }
    Ok(())
}
fn long_gap(input: Input) -> Result<(), Error> {
    let saved = repo.save(input);
    let a = 1;
    let b = 2;
    let c = 3;
    let d = 4;
    Ok(())
}
fn stale(mut input: Input, other: Input) -> Result<(), Error> {
    if !validate(input) { return Err(Error); }
    input = other;
    if !validate(input) { return Err(Error); }
    repo.save(input)?;
    let valid = validate(input);
    input = other;
    let valid = validate(input);
    if !valid { return Err(Error); }
    repo.update(input)?;
    Ok(())
}
fn partial(input: Input, other: Input) -> Result<(), Error> {
    repo.save(input)?;
    index.update(other)?;
    tx.save(input)?;
    tx.update(input)?;
    tx.commit()?;
    repo.save(input)?;
    Ok(())
}
async fn retry(input: Input) -> Result<(), Error> {
    let saved = repo.save(input).await;
    if saved.is_err() { classify(); repo.save(input).await?; }
    state.completed = false;
    repo.update(input).await?;
    state.completed = true;
    state.update(input).await?;
    Ok(())
}
"#;
    let ids = [
        "P-RUST-CALCULATION-OVERWRITTEN",
        "P-RUST-VALIDATION-BEFORE-SUCCESS",
        "P-RUST-MUTATION-BEFORE-SUCCESS",
        "P-RUST-VALIDATION-RESULT-REPLACED",
        "P-RUST-STALE-VALIDATION",
        "P-RUST-PARTIAL-MUTATION-SEQUENCE",
        "P-RUST-TRANSACTION-AFTER-FINALIZATION",
        "P-RUST-RETRY-UNCLASSIFIED-MUTATION",
        "P-RUST-SUCCESS-BEFORE-MUTATION",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    let matches: Vec<_> = findings
        .iter()
        .filter(|f| ids.contains(&f.pattern_id))
        .collect();
    assert!(matches.is_empty(), "{matches:?}");
    let test_source = "fn sample() { tx.commit()?; tx.rollback()?; }";
    assert!(
        scan_source(Path::new("tests/flow.rs"), test_source)
            .iter()
            .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn detects_local_branch_and_invariant_candidates() {
    let source = r#"
fn fallback() {
    let count = match load() {
        Ok(value) => value,
        Err(_) => 0,
    };
    let result = match write() {
        Ok(()) => Ok(()),
        Err(_) => Ok(Default::default()),
    };
    let permitted = authorize(user).unwrap_or(true);
    let valid = items.iter().all(|_| true);
    let exists = items.iter().any(|_| { false });
    let empty = items.iter().filter_map(|_| None);
}
fn bounds(index: usize, items: Vec<i32>) -> Result<(), Error> {
    if index > items.len() { return Err(Error); }
    let item = &items[index];
    Ok(())
}
fn stale(input: Input) -> Result<State, Error> {
    let previous = state.clone();
    state.update(input)?;
    Ok(previous)
}
fn first(items: Vec<Input>) -> Result<(), Error> {
    for item in items {
        repo.save(item)?;
        return Ok(());
    }
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-MATCH-ERROR-FALLBACK", &[5, 9][..]),
        ("P-RUST-VALIDATION-FAIL-OPEN", &[11][..]),
        ("P-RUST-CONSTANT-QUANTIFIER", &[12, 13][..]),
        ("P-RUST-FILTER-MAP-ALWAYS-NONE", &[14][..]),
        ("P-RUST-INDEX-UPPER-BOUND-GAP", &[18][..]),
        ("P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED", &[24][..]),
        ("P-RUST-LOOP-FIRST-SUCCESS", &[29][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn branch_and_invariant_rules_preserve_distinct_behaviors() {
    let source = r#"
fn fallback() {
    let count = match load() {
        Ok(value) => value,
        Err(error) => return Err(error),
    };
    let count = match load() {
        Ok(value) => value,
        Err(_) => { record_failure(); 0 },
    };
    let count = match load() {
        Ok(value) => value,
        Err(_) if allow_default() => 0,
    };
    let permitted = authorize(user).unwrap_or(false);
    let ready = optional.unwrap_or(true);
    let valid = items.iter().all(|item| validate(item));
    let exists = items.iter().any(|_| ready);
    let selected = items.iter().filter_map(|item| Some(item));
}
fn bounds(index: usize, items: Vec<i32>) -> Result<(), Error> {
    if index >= items.len() { return Err(Error); }
    let item = &items[index];
    if index > items.len() { return Err(Error); }
    let other = items.get(index);
    Ok(())
}
fn fresh(input: Input) -> Result<State, Error> {
    let previous = state.clone();
    state.update(input)?;
    Ok(state)
}
fn all(items: Vec<Input>) -> Result<(), Error> {
    for item in items {
        repo.save(item)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    fn example() { let _ = items.iter().all(|_| true); }
}
"#;
    let ids = [
        "P-RUST-MATCH-ERROR-FALLBACK",
        "P-RUST-VALIDATION-FAIL-OPEN",
        "P-RUST-CONSTANT-QUANTIFIER",
        "P-RUST-FILTER-MAP-ALWAYS-NONE",
        "P-RUST-INDEX-UPPER-BOUND-GAP",
        "P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED",
        "P-RUST-LOOP-FIRST-SUCCESS",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    let matches: Vec<_> = findings
        .iter()
        .filter(|f| ids.contains(&f.pattern_id))
        .collect();
    assert!(matches.is_empty(), "{matches:?}");
    assert!(
        scan_source(
            Path::new("tests/branches.rs"),
            "fn example() { let _ = items.iter().all(|_| true); }"
        )
        .iter()
        .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn detects_unit_success_replacing_match_error() {
    let source = r#"
fn save() -> Result<(), Error> {
    match write() {
        Ok(()) => Ok(()),
        Err(_) => Ok(()),
    }
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-MATCH-ERROR-FALLBACK")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [5]);
}

#[test]
fn detects_local_domain_invariant_candidates() {
    let source = r#"
fn validate(request: Request, count: u32) -> Result<(), Error> {
    if request.email.is_empty() && request.name.is_empty() { return Err(Error); }
    if count < 1u32 && count > 100u32 { return Err(Error); }
    if count > 100 && count < 1 { return Err(Error); }
    if request.tenant_id != request.tenant_id { return Err(Error); }
    Ok(())
}
fn map(source: Source, previous: Entity) {
    let swapped = Target {
        minimum: source.maximum,
        maximum: source.minimum,
    };
    let updated = Entity {
        owner_id: Default::default(),
        tenant_id: Uuid::nil(),
        ..previous
    };
    let scoped = Scope {
        tenant_id: source.user_id,
    };
}
fn first(items: Vec<Input>) -> Result<(), Error> {
    if !items.is_empty() { return Err(Error); }
    let first = &items[0];
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-REQUIRED-FIELDS-CONJUNCTION", &[3][..]),
        ("P-RUST-IMPOSSIBLE-RANGE-REJECTION", &[4, 5][..]),
        ("P-RUST-IDENTITY-FIELD-SELF-CHECK", &[6][..]),
        ("P-RUST-RECIPROCAL-FIELD-MAPPING", &[11][..]),
        ("P-RUST-IDENTITY-RESET-ON-UPDATE", &[15, 16][..]),
        ("P-RUST-TENANT-FIELD-IDENTITY-MISMATCH", &[20][..]),
        ("P-RUST-INVERTED-EMPTY-GUARD", &[25][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn domain_invariant_rules_preserve_independent_checks_and_mappings() {
    let source = r#"
fn validate(request: Request, count: u32) -> Result<(), Error> {
    if request.email.is_empty() || request.name.is_empty() { return Err(Error); }
    if request.email.is_empty() && other.name.is_empty() { return Err(Error); }
    if count < 1 || count > 100 { return Err(Error); }
    if count < 100 && count > 1 { return Err(Error); }
    if request.tenant_id != context.tenant_id { return Err(Error); }
    Ok(())
}
fn map(source: Source, other: Source, previous: Entity) {
    let direct = Target {
        minimum: source.minimum,
        maximum: source.maximum,
    };
    let distinct = Target {
        minimum: source.maximum,
        maximum: other.minimum,
    };
    let updated = Entity {
        owner_id: source.owner_id,
        tenant_id: source.tenant_id,
        count: Default::default(),
        ..previous
    };
    let fresh = Entity { owner_id: Default::default() };
}
fn first(items: Vec<Input>) -> Result<(), Error> {
    if items.is_empty() { return Err(Error); }
    let first = &items[0];
    if !items.is_empty() { return Err(Error); }
    let another = &other[0];
    Ok(())
}
#[cfg(test)]
mod tests {
    fn example(source: Source) { let x = Scope { tenant_id: source.user_id }; }
}
"#;
    let ids = [
        "P-RUST-REQUIRED-FIELDS-CONJUNCTION",
        "P-RUST-IMPOSSIBLE-RANGE-REJECTION",
        "P-RUST-IDENTITY-FIELD-SELF-CHECK",
        "P-RUST-RECIPROCAL-FIELD-MAPPING",
        "P-RUST-IDENTITY-RESET-ON-UPDATE",
        "P-RUST-TENANT-FIELD-IDENTITY-MISMATCH",
        "P-RUST-INVERTED-EMPTY-GUARD",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    let matches: Vec<_> = findings
        .iter()
        .filter(|f| ids.contains(&f.pattern_id))
        .collect();
    assert!(matches.is_empty(), "{matches:?}");
    let test_source = "fn sample(source: Source) { let x = Scope { tenant_id: source.user_id }; }";
    assert!(
        scan_source(Path::new("tests/domain.rs"), test_source)
            .iter()
            .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn reciprocal_field_index_preserves_occurrence_order_and_scope() {
    let mut source = String::from("fn map(src: Source, other: Source) { let mapped = Target {\n");
    for index in 0..1_024 {
        source.push_str(&format!("dest_{index}: src.source_{index},\n"));
    }
    source.push_str(
        r#"
        a: src.b, // expected
        a: src.b, // expected
        b: src.a, // expected
        a: src.b,
        c: src.d,
        d: other.c,
        e: src.f,
        #[cfg(feature = "optional")]
        f: src.e,
        g: src.h,
        h: src.h,
        r#type: src.r#match, // expected
        r#match: src.r#type,
        inner: src.nested.outer,
        outer: src.inner,
    }; }
"#,
    );
    let expected: Vec<_> = source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("// expected"))
        .map(|(index, _)| index + 1)
        .collect();
    let actual: Vec<_> = scan_source(Path::new("src/service.rs"), &source)
        .into_iter()
        .filter(|finding| finding.pattern_id == "P-RUST-RECIPROCAL-FIELD-MAPPING")
        .map(|finding| finding.line)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn domain_rules_distinguish_bounds_and_conventional_identity_roles() {
    let source = r#"
fn limits(value: i32) -> Result<(), Error> {
    if value < 5 && value > 5 { return Err(Error); }
    if value > 1 && value < 5 { return Err(Error); }
    if value < 1 && other > 10 { return Err(Error); }
    Ok(())
}
fn mapping(source: Source, existing: Entity) {
    let scope = Scope { tenant_id: source.tenant_id };
    let mapped = Scope { tenant_id: source.external_key };
    let copy = Entity { tenant_id: uuid::Uuid::nil(), ..existing };
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, expected) in [
        ("P-RUST-IMPOSSIBLE-RANGE-REJECTION", &[3][..]),
        ("P-RUST-IDENTITY-RESET-ON-UPDATE", &[11][..]),
        ("P-RUST-TENANT-FIELD-IDENTITY-MISMATCH", &[][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == id)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{id}");
    }
}

#[test]
fn detects_local_numeric_business_candidates() {
    let source = r#"
fn arithmetic() {
    let total_time = timeout_ms + delay_seconds;
    let exceeds = size_mib > limit_bytes;
    let display = price_cents as f64;
    let fraction = (discount_percent / 100) as f64;
    let price_cents = (price.round() * 100.0) as i64;
    let tax_amount = subtotal * tax_percent;
    let remaining = stock + reserved;
    let offset = page / page_size;
    let page_offset = (page - 1) + per_page;
    let elapsed_ms = start_ms - end_ms;
    let amount = total.checked_mul(quantity).unwrap_or(0);
    let result = total.checked_sub(used).unwrap_or_default();
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-MIXED-NAMED-UNITS", &[3, 4][..]),
        ("P-RUST-MONEY-MINOR-UNITS-FLOAT", &[5][..]),
        ("P-RUST-PERCENT-DIVISION-BEFORE-FLOAT", &[6][..]),
        ("P-RUST-MONEY-ROUNDED-BEFORE-SCALING", &[7][..]),
        ("P-RUST-PERCENT-SCALE-OMITTED", &[8][..]),
        ("P-RUST-REMAINING-ADDS-CONSUMPTION", &[9][..]),
        ("P-RUST-PAGINATION-OFFSET-OPERATOR", &[10, 11][..]),
        ("P-RUST-REVERSED-ELAPSED-SUBTRACTION", &[12][..]),
        ("P-RUST-CHECKED-ARITHMETIC-ZERO-FALLBACK", &[13, 14][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn numeric_business_rules_preserve_explicit_conversions_and_error_handling() {
    let source = r#"
fn arithmetic() {
    let total_time = timeout_ms + delay_seconds * 1000;
    let same_units = timeout_secs + delay_seconds;
    let distinct = size_mib * duration_ms;
    let display = unrelated as f64;
    let fraction = discount_percent as f64 / 100.0;
    let already_float = (discount_percent / 100.0) as f64;
    let typed_float = (discount_percent / 100f32) as f64;
    let price_cents = (price * 100.0).round() as i64;
    let tax_amount = subtotal * tax_rate;
    let remaining = stock - reserved;
    let offset = page * page_size;
    let page_offset = (page - 1) * per_page;
    let elapsed_ms = end_ms - start_ms;
    let amount = total.checked_mul(quantity).ok_or(Error)?;
    let default = total.checked_sub(used).unwrap_or(1);
    let unrelated = optional.unwrap_or_default();
}
#[cfg(test)]
mod tests {
    fn arithmetic() { let offset = page / page_size; }
}
"#;
    let ids = [
        "P-RUST-MIXED-NAMED-UNITS",
        "P-RUST-MONEY-MINOR-UNITS-FLOAT",
        "P-RUST-PERCENT-DIVISION-BEFORE-FLOAT",
        "P-RUST-MONEY-ROUNDED-BEFORE-SCALING",
        "P-RUST-PERCENT-SCALE-OMITTED",
        "P-RUST-REMAINING-ADDS-CONSUMPTION",
        "P-RUST-PAGINATION-OFFSET-OPERATOR",
        "P-RUST-REVERSED-ELAPSED-SUBTRACTION",
        "P-RUST-CHECKED-ARITHMETIC-ZERO-FALLBACK",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    let matches: Vec<_> = findings
        .iter()
        .filter(|f| ids.contains(&f.pattern_id))
        .collect();
    assert!(matches.is_empty(), "{matches:?}");
    assert!(
        scan_source(
            Path::new("tests/numeric.rs"),
            "fn sample() { let offset = page / page_size; }"
        )
        .iter()
        .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn detects_local_async_and_state_consistency_candidates() {
    let source = r#"
async fn work(key: Key, event: Event) -> Result<(), Error> {
    let _ = async { repo.save(key).await?; Ok(()) };
    let handle = tokio::spawn(async { Ok(()) });
    handle.await?;
    events.publish(event).await?;
    repo.save(event).await?;
    events.publish(event).await?;
    events.publish(event).await?;
    cache.invalidate(key).await?;
    repo.update(key).await?;
    conn.close().await?;
    conn.write(key).await?;
    items.push(key);
    item_count -= 1;
    entries.remove(index);
    entry_count += 1;
    Ok(())
}
async fn stale(key: Key) -> Result<Value, Error> {
    let cached = cache.get(key).await?;
    repo.update(key).await?;
    Ok(cached)
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-DISCARDED-ASYNC-BLOCK", &[3][..]),
        ("P-RUST-JOIN-INNER-RESULT-DISCARDED", &[5][..]),
        ("P-RUST-EVENT-BEFORE-MUTATION", &[7][..]),
        ("P-RUST-REPEATED-EVENT-PUBLICATION", &[9][..]),
        ("P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION", &[11][..]),
        ("P-RUST-RESOURCE-USED-AFTER-CLOSE", &[13][..]),
        ("P-RUST-COLLECTION-COUNTER-DIRECTION", &[15, 17][..]),
        ("P-RUST-CACHED-PRE-MUTATION-RETURNED", &[23][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn async_state_rules_preserve_propagation_order_and_distinct_effects() {
    let source = r#"
async fn work(key: Key, event: Event, other: Event) -> Result<(), Error> {
    let pending = async { repo.save(key).await?; Ok(()) };
    pending.await?;
    async { repo.save(key).await?; Ok(()) }.await?;
    let handle = tokio::spawn(async { Ok(()) });
    handle.await??;
    let handle = tokio::spawn(async { 42 });
    handle.await?;
    repo.save(event).await?;
    events.publish(event).await?;
    events.publish(other).await?;
    outbox.publish(key).await?;
    repo.update(key).await?;
    cache.invalidate(key).await?;
    repo.update(other).await?;
    conn.close().await?;
    other_conn.write(key).await?;
    items.push(key);
    item_count += 1;
    entries.remove(index);
    entry_count -= 1;
    Ok(())
}
async fn fresh(key: Key) -> Result<Value, Error> {
    let cached = cache.get(key).await?;
    repo.update(key).await?;
    Ok(fresh)
}
#[cfg(test)]
mod tests {
    fn example() { let _ = async { work().await }; }
}
"#;
    let ids = [
        "P-RUST-DISCARDED-ASYNC-BLOCK",
        "P-RUST-JOIN-INNER-RESULT-DISCARDED",
        "P-RUST-EVENT-BEFORE-MUTATION",
        "P-RUST-REPEATED-EVENT-PUBLICATION",
        "P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION",
        "P-RUST-RESOURCE-USED-AFTER-CLOSE",
        "P-RUST-COLLECTION-COUNTER-DIRECTION",
        "P-RUST-CACHED-PRE-MUTATION-RETURNED",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    let matches: Vec<_> = findings
        .iter()
        .filter(|f| ids.contains(&f.pattern_id))
        .collect();
    assert!(matches.is_empty(), "{matches:?}");
    assert!(
        scan_source(
            Path::new("tests/effects.rs"),
            "fn sample() { let _ = async { work().await }; }"
        )
        .iter()
        .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn detects_local_data_integrity_candidates() {
    let source = r#"
fn patch() {
    existing.name = patch.name.unwrap_or_default();
    let updated = Entity {
        description: None,
        name: String::new(),
        ..existing
    };
}
async fn rows(input: Input) -> Result<(), Error> {
    let result = repo.update(input).await?;
    if result.rows_affected == 0 { return Ok(()); }
    let affected = result.rows_affected;
    Ok(())
}
async fn query() -> Result<(), Error> {
    let filtered = query.clone().filter(predicate);
    let records = query.all(db).await?;
    Ok(())
}
fn encoding() -> Result<(), Error> {
    let encoded = serde_json::to_string(&input)?;
    let wire = serde_json::to_string(&encoded)?;
    Ok(())
}
fn concurrency() -> Result<(), Error> {
    if entity.version == expected_version { return Err(Error::Conflict); }
    if expected_revision == current_revision { return Err(Error::RevisionConflict); }
    records.dedup_by_key(|_| 0);
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-PATCH-ABSENCE-DEFAULT-OVERWRITE", &[3][..]),
        ("P-RUST-DATA-FIELD-RESET-ON-UPDATE", &[5, 6][..]),
        ("P-RUST-ZERO-AFFECTED-ROWS-SUCCESS", &[12][..]),
        ("P-RUST-AFFECTED-ROWS-DISCARDED", &[14][..]),
        ("P-RUST-FILTERED-QUERY-NOT-EXECUTED", &[18][..]),
        ("P-RUST-JSON-STRING-DOUBLE-ENCODING", &[23][..]),
        ("P-RUST-VERSION-CONFLICT-ON-EQUALITY", &[27, 28][..]),
        ("P-RUST-CONSTANT-DEDUP-KEY", &[29][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn data_integrity_rules_preserve_explicit_update_and_boundary_contracts() {
    let source = r#"
fn patch() {
    if let Some(name) = patch.name { existing.name = name; }
    existing.description = patch.description.unwrap_or(existing.description);
    let updated = Entity { name: input.name, ..existing };
    let new = Entity { name: String::new(), ..template };
}
async fn rows(input: Input) -> Result<(), Error> {
    let result = repo.update(input).await?;
    if result.rows_affected == 0 { return Err(Error::Conflict); }
    let affected = result.rows_affected;
    if affected != 1 { return Err(Error::Conflict); }
    Ok(())
}
async fn query() -> Result<(), Error> {
    let filtered = query.clone().filter(predicate);
    let records = filtered.all(db).await?;
    let separate = query.clone().filter(other);
    observe(separate);
    let records = query.all(db).await?;
    Ok(())
}
fn encoding() -> Result<(), Error> {
    let encoded = serde_json::to_string(&input)?;
    let wire = serde_json::to_string(&other)?;
    let decoded = serde_json::from_str(&encoded)?;
    Ok(())
}
fn concurrency() -> Result<(), Error> {
    if entity.version != expected_version { return Err(Error::Conflict); }
    if expected_version == current_revision { return Err(Error::Conflict); }
    if entity.version == expected_version { return Err(Error::Other); }
    records.dedup_by_key(|record| record.id);
    Ok(())
}
#[cfg(test)]
mod tests {
    fn example() { records.dedup_by_key(|_| 0); }
}
"#;
    let ids = [
        "P-RUST-PATCH-ABSENCE-DEFAULT-OVERWRITE",
        "P-RUST-DATA-FIELD-RESET-ON-UPDATE",
        "P-RUST-ZERO-AFFECTED-ROWS-SUCCESS",
        "P-RUST-AFFECTED-ROWS-DISCARDED",
        "P-RUST-FILTERED-QUERY-NOT-EXECUTED",
        "P-RUST-JSON-STRING-DOUBLE-ENCODING",
        "P-RUST-VERSION-CONFLICT-ON-EQUALITY",
        "P-RUST-CONSTANT-DEDUP-KEY",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    let matches: Vec<_> = findings
        .iter()
        .filter(|f| ids.contains(&f.pattern_id))
        .collect();
    assert!(matches.is_empty(), "{matches:?}");
    assert!(
        scan_source(
            Path::new("tests/integrity.rs"),
            "fn sample() { records.dedup_by_key(|_| 0); }"
        )
        .iter()
        .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn detects_direct_delegation_and_error_boundary_candidates() {
    let source = r#"
fn load(tenant_id: Id, id: Id) -> Result<Value, Error> { backend::load(id) }
fn list(filter: Filter, sort: Sort, page: Page) -> Result<Value, Error> { backend::list(page) }
fn connect(timeout_ms: u64, id: Id) -> Result<Value, Error> { backend::connect(100, id) }
fn save(input: Input, extra: Extra) -> Result<(), Error> { backend::save(input) }
fn transfer(source: Id, target: Id) -> Result<(), Error> { backend::transfer(target, source) }
fn copy(source: Id, target: Id) -> Result<(), Error> { backend::copy(source, source) }
impl Adapter {
    async fn load(&self, actor: Actor, id: Id) -> Result<Value, Error> {
        self.inner.load(id).await
    }
}
fn convert(error: Error) -> Result<(), ApiError> {
    match error {
        Error::Forbidden => Err(ApiError::NotFound),
        Error::NotFound => Err(tonic::Status::already_exists("missing")),
        Error::Unavailable => Err(tonic::Status::invalid_argument("temporary")),
        _ => Err(ApiError::Internal),
    }
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-FORWARDING-AUTHORITY-OMITTED", &[2, 9][..]),
        ("P-RUST-FORWARDING-QUERY-PARAMETER-OMITTED", &[3][..]),
        ("P-RUST-FORWARDING-CONFIG-LITERAL", &[4][..]),
        ("P-RUST-FORWARDING-INPUT-OMITTED", &[5][..]),
        ("P-RUST-FORWARDING-ARGUMENT-ORDER", &[6][..]),
        ("P-RUST-FORWARDING-DUPLICATE-ARGUMENT", &[7][..]),
        ("P-RUST-AUTH-ERROR-AS-NOT-FOUND", &[15][..]),
        ("P-RUST-GRPC-ERROR-STATUS-MISMATCH", &[16, 17][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(
            matching.iter().map(|f| f.line).collect::<Vec<_>>(),
            lines,
            "{id}"
        );
        assert!(
            matching
                .iter()
                .all(|f| f.confidence == Confidence::Heuristic),
            "{id}"
        );
    }
}

#[test]
fn component_rules_preserve_distinct_calls_and_explicit_error_contracts() {
    let source = r#"
fn load(tenant_id: Id, id: Id) -> Result<Value, Error> { backend::load(tenant_id, id) }
fn list(filter: Filter, sort: Sort, page: Page) -> Result<Value, Error> { backend::list(filter, sort, page) }
fn connect(timeout_ms: u64, id: Id) -> Result<Value, Error> { backend::connect(timeout_ms, id) }
fn save(input: Input, extra: Extra) -> Result<(), Error> { backend::save_with_extra(input, extra) }
fn copy(source: Id, target: Id) -> Result<(), Error> { backend::copy(source, transform(target)) }
fn load_scoped(tenant_id: Id, id: Id) -> Result<Value, Error> {
    authorize(tenant_id)?;
    backend::load_scoped(id)
}
fn convert(error: Error) -> Result<(), ApiError> {
    match error {
        Error::Forbidden => Err(ApiError::Forbidden),
        Error::NotFound => Err(tonic::Status::not_found("missing")),
        Error::Unavailable => Err(tonic::Status::unavailable("temporary")),
        Error::Forbidden if conceal => Err(ApiError::NotFound),
        _ => Err(ApiError::Internal),
    }
}
#[cfg(test)]
mod tests {
    fn load(tenant_id: Id, id: Id) -> Result<Value, Error> { backend::load(id) }
}
"#;
    let ids = [
        "P-RUST-FORWARDING-AUTHORITY-OMITTED",
        "P-RUST-FORWARDING-QUERY-PARAMETER-OMITTED",
        "P-RUST-FORWARDING-CONFIG-LITERAL",
        "P-RUST-FORWARDING-INPUT-OMITTED",
        "P-RUST-FORWARDING-ARGUMENT-ORDER",
        "P-RUST-FORWARDING-DUPLICATE-ARGUMENT",
        "P-RUST-AUTH-ERROR-AS-NOT-FOUND",
        "P-RUST-GRPC-ERROR-STATUS-MISMATCH",
    ];
    let findings = scan_source(Path::new("src/service.rs"), source);
    let matches: Vec<_> = findings
        .iter()
        .filter(|f| ids.contains(&f.pattern_id))
        .collect();
    assert!(matches.is_empty(), "{matches:?}");
    assert!(
        scan_source(
            Path::new("tests/contracts.rs"),
            "fn load(tenant_id: Id, id: Id) -> Result<Value, Error> { backend::load(id) }"
        )
        .iter()
        .all(|f| !ids.contains(&f.pattern_id))
    );
}

#[test]
fn forwarding_does_not_report_a_parameter_used_as_the_receiver() {
    let source = r#"
fn load(backend: Backend, id: Id) -> Result<Value, Error> {
    backend.load(id)
}
async fn update(repo: Repo, tenant_id: Id, input: Input) -> Result<(), Error> {
    repo.update(tenant_id, input).await
}
fn missing(backend: Backend, tenant_id: Id, id: Id) -> Result<Value, Error> {
    backend.missing(id)
}
fn transfer(backend: Backend, source: Id, target: Id) -> Result<(), Error> {
    backend.transfer(target, source)
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, expected) in [
        ("P-RUST-FORWARDING-INPUT-OMITTED", &[][..]),
        ("P-RUST-FORWARDING-AUTHORITY-OMITTED", &[8][..]),
        ("P-RUST-FORWARDING-ARGUMENT-ORDER", &[11][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == id)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{id}");
    }
}

#[test]
fn conditional_statements_are_local_sequence_barriers() {
    let source = r#"
fn sample(input: Input) -> Result<(), Error> {
    #[cfg(test)]
    repo.save(input)?;
    repo.save(input)?;
    #[cfg(feature = "alternate")]
    repo.save(input)?;
    if !validate(input) { return Err(Error); }
    #[cfg(feature = "replace")]
    input = other;
    repo.update(input)?;
    let valid = validate(input);
    #[cfg(feature = "marker")]
    let marker = 1;
    Ok(())
}
fn snapshot(input: Input) -> Result<State, Error> {
    let previous = state.clone();
    state.update(input)?;
    #[cfg(feature = "legacy")]
    return Ok(previous);
    Ok(state)
}
fn ordinary(input: Input) -> Result<(), Error> {
    repo.save(input)?;
    repo.save(input)?;
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, expected) in [
        ("P-RUST-REPEATED-MUTATION", &[26][..]),
        ("P-RUST-STALE-VALIDATION", &[][..]),
        ("P-RUST-VALIDATION-BEFORE-SUCCESS", &[][..]),
        ("P-RUST-PRE-MUTATION-SNAPSHOT-RETURNED", &[][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == id)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{id}");
    }
}

#[test]
fn test_only_expressions_are_not_visited_but_optional_production_is() {
    let source = r#"
fn sample(a: bool, b: bool) {
    #[cfg(test)]
    { let _ = a && a; }
    #[cfg(all(test, feature = "extra"))]
    { let _ = b || !b; }
    #[cfg(any(test, feature = "extra"))]
    { let _ = a && a; }
    let _ = match a {
        #[cfg(test)]
        true => { let _ = b || !b; 1 }
        _ => 0,
    };
    let _ = b || !b;
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, expected) in [
        ("P-RUST-REPEATED-CONDITION", &[8][..]),
        ("P-RUST-CONTRADICTORY-CONDITION", &[14][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == id)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{id}");
    }
}

#[test]
fn guarded_error_patterns_do_not_claim_unconditional_translation() {
    let source = r#"
fn convert(error: Error) -> Result<(), ApiError> {
    match error {
        Error::Forbidden if conceal => Err(ApiError::NotFound),
        Error::Unauthorized => Err(ApiError::NotFound),
        _ => Err(ApiError::Internal),
    }
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    let lines: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-AUTH-ERROR-AS-NOT-FOUND")
        .map(|f| f.line)
        .collect();
    assert_eq!(lines, [5]);
}

#[test]
fn nested_conditional_returns_do_not_establish_unconditional_guards() {
    let source = r#"
fn update(input: Input) -> Result<(), Error> {
    if !validate(input) {
        #[cfg(feature = "strict")]
        return Err(Error);
    }
    input = other;
    repo.update(input)?;
    Ok(())
}
fn first(items: Vec<Input>) -> Result<(), Error> {
    for item in items {
        repo.save(item)?;
        #[cfg(feature = "first_only")]
        return Ok(());
    }
    Ok(())
}
fn ordinary(items: Vec<Input>) -> Result<(), Error> {
    for item in items {
        repo.save(item)?;
        return Ok(());
    }
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, expected) in [
        ("P-RUST-STALE-VALIDATION", &[][..]),
        ("P-RUST-LOOP-FIRST-SUCCESS", &[22][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == id)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{id}");
    }
}

#[test]
fn specific_cache_order_candidate_does_not_duplicate_generic_partial_mutation() {
    let source = r#"
async fn update(key: Key) -> Result<(), Error> {
    cache.remove(key).await?;
    repo.update(key).await?;
    first_repo.save(key).await?;
    second_repo.save(key).await?;
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, expected) in [
        ("P-RUST-CACHE-INVALIDATION-BEFORE-MUTATION", &[4][..]),
        ("P-RUST-PARTIAL-MUTATION-SEQUENCE", &[5, 6][..]),
    ] {
        let lines: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == id)
            .map(|f| f.line)
            .collect();
        assert_eq!(lines, expected, "{id}");
    }
}

#[test]
fn nested_conditional_evidence_is_not_an_unconditional_flow() {
    let source = r#"async fn conditional(input: Input) -> Result<(), Error> {
    let saved = repo.save(input).await;
    if saved.is_err() {
        #[cfg(feature = "retry")]
        repo.save(input).await?;
    }
    let handle = tokio::spawn(async {
        #[cfg(feature = "result")]
        (Ok(()))
    });
    handle.await?;
    let _ = items.all(async |_| true);
    let _ = items.filter_map(async |_| None);
    let _ = items.dedup_by_key(async |_| 1);
    Ok(())
}
async fn unconditional(input: Input) -> Result<(), Error> {
    let saved = repo.save(input).await;
    if saved.is_err() { repo.save(input).await?; }
    let handle = tokio::spawn(async { Ok(()) });
    handle.await?;
    let _ = items.all(|_| true);
    let _ = items.filter_map(|_| None);
    let _ = items.dedup_by_key(|_| 1);
    Ok(())
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (rule, expected) in [
        ("P-RUST-RETRY-UNCLASSIFIED-MUTATION", &[19][..]),
        ("P-RUST-JOIN-INNER-RESULT-DISCARDED", &[21][..]),
        ("P-RUST-CONSTANT-QUANTIFIER", &[22][..]),
        ("P-RUST-FILTER-MAP-ALWAYS-NONE", &[23][..]),
        ("P-RUST-CONSTANT-DEDUP-KEY", &[24][..]),
    ] {
        let actual: Vec<_> = findings
            .iter()
            .filter(|f| f.pattern_id == rule)
            .map(|f| f.line)
            .collect();
        assert_eq!(actual, expected, "{rule}");
    }
}

#[test]
fn forwarding_duplicate_arguments_distinguish_literals_from_repeated_names() {
    let source = r#"fn duplicate(source: Id, target: Id, timeout_ms: u64) -> Result<(), Error> {
    backend::duplicate(source, source, 100)
}
fn literal_only(source: Id, target: Id, timeout_ms: u64) -> Result<(), Error> {
    backend::literal_only(source, target, 100)
}
fn two_literals(source: Id, target: Id, timeout_ms: u64) -> Result<(), Error> {
    backend::two_literals(source, 100, 100)
}
fn none_defaults(source: Id, target: Id, timeout_ms: u64) -> Result<(), Error> {
    backend::none_defaults(source, None, None)
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    let duplicates: Vec<_> = findings
        .iter()
        .filter(|f| f.pattern_id == "P-RUST-FORWARDING-DUPLICATE-ARGUMENT")
        .map(|f| f.line)
        .collect();
    assert_eq!(duplicates, [1]);
}

#[test]
fn match_error_fallback_distinguishes_successful_absence_from_failure() {
    let source = r#"async fn load() -> Result<Option<Record>, Error> {
    let first = match repository.get(id).await {
        Ok(record) => Ok(Some(record.into())),
        Err(_) => Ok(None),
    };
    let second = match repository.find(name).await {
        Err(_error) => { return Ok(None); }
        Ok(record) => { return Ok(Some(record)); }
    };
    let classified = match repository.get(id).await {
        Ok(record) => Ok(Some(record)),
        Err(Error::NotFound) => Ok(None),
        Err(error) => Err(error),
    };
    let guarded = match repository.get(id).await {
        Ok(record) => Ok(Some(record)),
        Err(_) if allow_absence() => Ok(None),
    };
    let observed = match repository.get(id).await {
        Ok(record) => Ok(Some(record)),
        Err(_) => { record_failure(); Ok(None) },
    };
    let unknown = match repository.get(id).await {
        Ok(record) => convert(record),
        Err(_) => Ok(None),
    };
    let bare = match parse(id) {
        Ok(value) => Some(value),
        Err(_) => None,
    };
    let typed = match repository.get(id).await {
        Ok(record) => Ok(Some(record)),
        Err(Error::NotFound) => Ok(None),
    };
    let timeout = match received {
        Ok(result) => result?,
        Err(_) => return Ok(None),
    };
    Ok(None)
}
#[cfg(test)]
fn test_only() { match get() { Ok(value) => Ok(Some(value)), Err(_) => Ok(None) }; }
"#;
    for path in ["src/graphql.rs", "crates/another/src/service.rs"] {
        let findings = scan_source(Path::new(path), source);
        let hits: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-MATCH-ERROR-FALLBACK")
            .collect();
        assert_eq!(
            hits.iter().map(|finding| finding.line).collect::<Vec<_>>(),
            [4, 7],
            "{hits:?}"
        );
        assert!(
            hits.iter()
                .all(|finding| finding.confidence == Confidence::Heuristic)
        );
        assert!(hits.iter().all(|finding| finding.rule_name == "Lookup Error Replaced With Successful Absence"));
    }
}

#[test]
fn match_error_fallback_covers_direct_and_adjacent_lookup_ok_absence() {
    let source = r#"async fn lookup() -> Result<Option<Record>, Error> {
    let product = service.get_product(id, locale).await.ok();
    let Some(product) = product else { return Ok(None); };
    let Some(record) = repo.find(id).await.ok() else { return Ok(None); };
    let wrapped = Ok(load_record(id).ok());
    let mut candidate = repo.fetch_record(id).await.ok();
    let Some(candidate) = candidate else { return Ok(None); };
    let deliberate = Uuid::parse_str(id).ok();
    let Some(parsed) = deliberate else { return Ok(None); };
    let Some(env) = env::var(name).ok() else { return Ok(None); };
    let Some(classified) = repo.find_optional(id).await? else { return Ok(None); };
    let mut unrelated = repo.get(id).await.ok();
    unrelated = override_value;
    let Some(unrelated) = unrelated else { return Ok(None); };
    let observed = repo.get(id).await.ok();
    let Some(observed) = observed else { record_failure(); return Ok(None); };
    let first = repo.get(id).await.ok();
    let Some(other) = independent else { return Ok(None); };
    let Some(nonlookup) = repo.get_or_create(id).await.ok() else { return Ok(None); };
    let Some(transformed) = repo.get(id).await.ok().filter(valid) else { return Ok(None); };
    #[cfg(feature = "extra")]
    let Some(conditional) = repo.get(id).await.ok() else { return Ok(None); };
    let nested = repo.get(id).await.ok();
    let Some(Some(inner)) = nested else { return Ok(None); };
    let bare = repo.get(id).await.ok();
    let Some(checked) = bare else { return Err(Error); };
    let wrapped_parse = Ok(Uuid::parse_str(id).ok());
    let wrapped_optional = Ok(unknown.ok());
    Ok(Some(product))
}
async fn best_effort() -> Option<Record> { repo.get(id).await.ok() }
#[cfg(test)]
fn test_only() { let Some(record) = lookup(id).ok() else { return Ok(None); }; }
"#;
    for path in ["src/seo_targets.rs", "crates/other/src/reader.rs"] {
        let findings = scan_source(Path::new(path), source);
        let hits: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-MATCH-ERROR-FALLBACK")
            .collect();
        // Block-pair diagnostics precede expression visitation in scan_source;
        // assert the occurrence set rather than depending on traversal order.
        let mut lines = hits.iter().map(|finding| finding.line).collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(lines, [3, 4, 5, 7], "{hits:?}");
        assert!(
            hits.iter()
                .all(|finding| finding.confidence == Confidence::Heuristic)
        );
    }
}

#[test]
fn operation_error_as_not_found_distinguishes_failure_from_concealment() {
    let source = r#"async fn check(id: Id) -> Result<(), Error> {
    if disabled || service.ensure_public_record_visible(id).await.is_err() {
        return Err(Error::record_not_found(id));
    }
    if repository.get(id).await.is_err() { return Err(Error::NotFound); }
    let record = repository.find(id).await.map_err(|_| Error::RecordNotFound(id))?;
    let visible = service.require_access(id).await.map_err(|_| { Error::not_found(id) })?;
    let path = path.canonicalize().map_err(|_| Error::NotFound { id })?;
    let variable = std::env::var(key).map(Value::from).map_err(|_| Error::NotFound { id })?;
    let file = std::fs::canonicalize(path).map_err(|_| Error::NotFound)?;
    let _ = repository.get(id).await.map_err(|error| classify(error))?;
    let _ = repository.get(id).await.map_err(|_cause| Error::NotFound(_cause))?;
    let _ = release.validate().map_err(|_| Error::ReleaseNotFound)?;
    let _ = owned_blob_path(blob, asset).map_err(|_| Error::NotFound)?;
    let _ = Uuid::parse_str(id).map_err(|_| Error::NotFound)?;
    let _ = repository.get(id).await.map_err(|_| { observe_failure(); Error::NotFound })?;
    if disabled && repository.get(id).await.is_err() { return Err(Error::NotFound); }
    if repository.get(id).await.is_err() { record_failure(); return Err(Error::NotFound); }
    if repository.get(id).await.is_err() { return Err(Error::Unavailable); }
    if owned_blob_path(blob, asset).is_err() { return Err(Error::NotFound); }
    if repository.get(id).await.is_err() { return Err(not_found()); }
    if let Err(Error::Forbidden) = authorize(id).await { return Err(Error::NotFound); }
    match service.ensure_public_record_visible(id).await {
        Ok(()) => {},
        Err(Error::NotFound) => return Err(Error::NotFound),
        Err(error) => return Err(error),
    }
    Ok(())
}
#[cfg(test)]
fn fixture() { let _ = get(id).map_err(|_| Error::NotFound); }
"#;
    for path in ["src/service.rs", "crates/other/src/resolver.rs"] {
        let findings = scan_source(Path::new(path), source);
        let hits: Vec<_> = findings
            .iter()
            .filter(|finding| finding.pattern_id == "P-RUST-OPERATION-ERROR-AS-NOT-FOUND")
            .collect();
        let mut lines = hits.iter().map(|finding| finding.line).collect::<Vec<_>>();
        lines.sort_unstable();
        assert_eq!(lines, [2, 5, 6, 7, 8, 9, 10], "{hits:?}");
        assert!(
            hits.iter()
                .all(|finding| finding.confidence == Confidence::Heuristic)
        );
    }
}

#[test]
fn operational_not_found_preserves_original_access_denial_advisory() {
    let source = r#"fn classify(error: Error) -> Result<(), Error> {
    match error {
        Error::Forbidden => Err(Error::NotFound),
        other => Err(other),
    }
}"#;
    let hits = scan_source(Path::new("src/service.rs"), source);
    assert_eq!(
        hits.iter()
            .filter(|finding| finding.pattern_id == "P-RUST-AUTH-ERROR-AS-NOT-FOUND")
            .count(),
        1
    );
    assert!(
        hits.iter()
            .all(|finding| finding.pattern_id != "P-RUST-OPERATION-ERROR-AS-NOT-FOUND")
    );
}
