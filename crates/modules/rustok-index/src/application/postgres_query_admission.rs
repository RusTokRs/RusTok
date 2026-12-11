use std::collections::BTreeMap;

use thiserror::Error;

use super::{CompiledPostgresQuery, postgres_compiler::quote_identifier};

const ENTITY_ALIAS_TOKEN: &str = "{{entity}}";
const MAX_ENTITY_ADMISSION_BYTES: usize = 32 * 1024;
const INDEX_ENTITY_ALIAS_MARKER: &str = "index_entities AS \"";

/// Trusted PostgreSQL predicate applied to every compiler-owned `index_entities` relation before
/// filtering, ordering, pagination, nested projection, and exact-count evaluation.
///
/// Module-owned admission rules are source code, not user input. They intentionally accept no bind
/// placeholders: tenant/entity/locale correlation must flow through the controlled entity alias.
/// This keeps query bind numbering, plan fingerprints, and cursor contracts independent of runtime
/// admission state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostgresQueryEntityAdmission {
    template: String,
}

impl PostgresQueryEntityAdmission {
    pub fn new(template: impl Into<String>) -> Result<Self, PostgresQueryEntityAdmissionError> {
        let template = template.into();
        validate_template(&template)?;
        Ok(Self { template })
    }

    pub fn template(&self) -> &str {
        &self.template
    }

    /// Applies the trusted predicate to every materialized entity relation in the page query and
    /// optional exact-count query without changing binds, selected columns, plan fingerprint, or
    /// cursor semantics.
    ///
    /// Relation aliases are discovered only from compiler-owned `index_entities AS "..."` clauses
    /// and must match one of the canonical compiler alias families. For each alias, the number
    /// of canonical `is_deleted = FALSE` anchors must match the number of relation declarations,
    /// including repeated aliases in independent subqueries.
    pub fn apply(
        &self,
        compiled: &mut CompiledPostgresQuery,
    ) -> Result<(), PostgresQueryEntityAdmissionApplyError> {
        compiled.rewrite_sql_atomically(|sql| apply_to_sql(sql, self, None))
    }

    /// Rewrite one statement alongside a trusted predicate for its validated root anchor.
    pub(crate) fn apply_to_statement_with_root_predicate(
        &self,
        sql: &mut String,
        root_predicate: &str,
    ) -> Result<(), PostgresQueryEntityAdmissionApplyError> {
        apply_to_sql(sql, self, Some(root_predicate))
    }

    pub fn render(&self, entity_alias: &str) -> String {
        self.template
            .replace(ENTITY_ALIAS_TOKEN, &quote_identifier(entity_alias))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PostgresQueryEntityAdmissionError {
    #[error("PostgreSQL entity query admission predicate is empty")]
    Empty,
    #[error("PostgreSQL entity query admission predicate is too large")]
    TooLarge,
    #[error(
        "PostgreSQL entity query admission predicate must reference the controlled entity alias"
    )]
    MissingEntityAlias,
    #[error("PostgreSQL entity query admission predicate contains a forbidden SQL boundary")]
    ForbiddenSqlBoundary,
    #[error("PostgreSQL entity query admission predicate contains a bind placeholder")]
    BindPlaceholderForbidden,
    #[error("PostgreSQL entity query admission predicate contains a control character")]
    ControlCharacter,
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PostgresQueryEntityAdmissionApplyError {
    #[error("compiled PostgreSQL query contains no materialized entity relation")]
    MissingEntityRelation,
    #[error("compiled PostgreSQL query contains an invalid materialized entity alias: {0}")]
    InvalidEntityAlias(String),
    #[error("compiled PostgreSQL query has no canonical admission anchor for entity alias {0}")]
    EntityAnchorMissing(String),
    #[error(
        "compiled PostgreSQL query has {actual} admission anchors for entity alias {alias}, expected {expected}"
    )]
    EntityAnchorCountMismatch {
        alias: String,
        expected: usize,
        actual: usize,
    },
}

fn validate_template(template: &str) -> Result<(), PostgresQueryEntityAdmissionError> {
    if template.trim().is_empty() {
        return Err(PostgresQueryEntityAdmissionError::Empty);
    }
    if template.len() > MAX_ENTITY_ADMISSION_BYTES {
        return Err(PostgresQueryEntityAdmissionError::TooLarge);
    }
    if !template.contains(ENTITY_ALIAS_TOKEN) {
        return Err(PostgresQueryEntityAdmissionError::MissingEntityAlias);
    }
    if template.contains(';')
        || template.contains("--")
        || template.contains("/*")
        || template.contains("*/")
    {
        return Err(PostgresQueryEntityAdmissionError::ForbiddenSqlBoundary);
    }
    if template.contains('$') {
        return Err(PostgresQueryEntityAdmissionError::BindPlaceholderForbidden);
    }
    if template
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return Err(PostgresQueryEntityAdmissionError::ControlCharacter);
    }
    Ok(())
}

fn entity_aliases(
    sql: &str,
) -> Result<BTreeMap<&str, usize>, PostgresQueryEntityAdmissionApplyError> {
    let mut aliases = BTreeMap::new();
    let mut remainder = sql;
    while let Some(offset) = remainder.find(INDEX_ENTITY_ALIAS_MARKER) {
        let after_marker = &remainder[offset + INDEX_ENTITY_ALIAS_MARKER.len()..];
        let Some(end) = after_marker.find('"') else {
            return Err(PostgresQueryEntityAdmissionApplyError::InvalidEntityAlias(
                after_marker.to_owned(),
            ));
        };
        let alias = &after_marker[..end];
        validate_relation_alias(alias)?;
        *aliases.entry(alias).or_default() += 1;
        remainder = &after_marker[end + 1..];
    }
    if aliases.is_empty() {
        return Err(PostgresQueryEntityAdmissionApplyError::MissingEntityRelation);
    }
    Ok(aliases)
}

fn validate_relation_alias(alias: &str) -> Result<(), PostgresQueryEntityAdmissionApplyError> {
    let plain = numeric_suffix(alias, "t");
    let many_projection = alias.strip_prefix("mp").is_some_and(|remainder| {
        let Some((projection, target)) = remainder.split_once("_t") else {
            return false;
        };
        numeric_component(projection) && numeric_component(target)
    });
    let many_filter = alias.strip_prefix("mx_t").is_some_and(numeric_component);
    let many_order = alias.strip_prefix("mo_t").is_some_and(numeric_component);
    if plain || many_projection || many_filter || many_order {
        Ok(())
    } else {
        Err(PostgresQueryEntityAdmissionApplyError::InvalidEntityAlias(
            alias.to_owned(),
        ))
    }
}

fn numeric_suffix(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(numeric_component)
}

fn numeric_component(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn apply_to_sql(
    sql: &mut String,
    admission: &PostgresQueryEntityAdmission,
    root_predicate: Option<&str>,
) -> Result<(), PostgresQueryEntityAdmissionApplyError> {
    let aliases = entity_aliases(sql)?;
    let mut predicates = Vec::with_capacity(aliases.len());
    let mut insertions = Vec::new();
    for (alias, expected) in aliases {
        let alias_q = quote_identifier(alias);
        let anchor = format!("{alias_q}.is_deleted = FALSE");
        let previous = insertions.len();
        insertions.extend(
            sql.match_indices(&anchor)
                .map(|(start, matched)| (start + matched.len(), predicates.len())),
        );
        let actual = insertions.len() - previous;
        if actual == 0 {
            return Err(PostgresQueryEntityAdmissionApplyError::EntityAnchorMissing(
                alias.to_owned(),
            ));
        }
        if actual != expected {
            return Err(
                PostgresQueryEntityAdmissionApplyError::EntityAnchorCountMismatch {
                    alias: alias.to_owned(),
                    expected,
                    actual,
                },
            );
        }
        let rendered = admission.render(alias);
        predicates.push(match (alias, root_predicate) {
            ("t0", Some(predicate)) => format!(" AND ({predicate}) AND ({rendered})"),
            _ => format!(" AND ({rendered})"),
        });
    }

    // Locate every insertion in the original compiler SQL, never in the SQL
    // supplied by owners or the availability predicate.
    insertions.sort_unstable_by_key(|&(end, _)| end);
    let mut rewritten = String::with_capacity(sql.len());
    let mut copied = 0;
    for (end, predicate) in insertions {
        rewritten.push_str(&sql[copied..end]);
        rewritten.push_str(&predicates[predicate]);
        copied = end;
    }
    rewritten.push_str(&sql[copied..]);
    *sql = rewritten;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_requires_controlled_alias_without_sql_boundaries_or_binds() {
        assert!(PostgresQueryEntityAdmission::new("{{entity}}.source_version > 0").is_ok());
        for invalid in [
            "",
            "TRUE",
            "{{entity}}.source_version = $1",
            "{{entity}}.source_version > 0; SELECT 1",
            "{{entity}}.source_version > 0 -- bypass",
        ] {
            assert!(
                PostgresQueryEntityAdmission::new(invalid).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn admission_renders_template_with_quoted_identifier() {
        let admission = PostgresQueryEntityAdmission::new("{{entity}}.source_version > 0").unwrap();
        assert_eq!(admission.render("t1"), "\"t1\".source_version > 0");
    }

    #[test]
    fn admission_renders_only_the_compiler_owned_entity_alias() {
        let admission = PostgresQueryEntityAdmission::new(
            "EXISTS (SELECT 1 WHERE {{entity}}.source_version > 0 AND {{entity}}.is_deleted = FALSE)",
        )
        .unwrap();
        let rendered = admission.render("mx_t1");
        assert!(rendered.contains("\"mx_t1\".source_version"));
        assert!(!rendered.contains(ENTITY_ALIAS_TOKEN));
    }

    #[test]
    fn admission_covers_root_outer_many_projection_filter_and_aggregate_aliases() {
        let mut sql = concat!(
            "SELECT 1 FROM index_entities AS \"t0\" ",
            "LEFT JOIN index_entities AS \"t1\" ON \"t1\".is_deleted = FALSE ",
            "WHERE \"t0\".is_deleted = FALSE ",
            "AND EXISTS (SELECT 1 FROM index_entities AS \"mp0_t1\" WHERE \"mp0_t1\".is_deleted = FALSE) ",
            "AND EXISTS (SELECT 1 FROM index_entities AS \"mx_t1\" WHERE \"mx_t1\".is_deleted = FALSE) ",
            "AND EXISTS (SELECT 1 FROM index_entities AS \"mo_t1\" WHERE \"mo_t1\".is_deleted = FALSE)"
        )
        .to_owned();
        let admission = PostgresQueryEntityAdmission::new("{{entity}}.source_version > 0").unwrap();
        apply_to_sql(&mut sql, &admission, None).unwrap();
        for alias in ["t0", "t1", "mp0_t1", "mx_t1", "mo_t1"] {
            let marker =
                format!("\"{alias}\".is_deleted = FALSE AND (\"{alias}\".source_version > 0)");
            assert!(sql.contains(&marker), "missing {marker}");
        }
    }

    #[test]
    fn repeated_entity_alias_requires_one_anchor_per_relation() {
        let statement = concat!(
            r#"SELECT 1 FROM index_entities AS "t0" WHERE "t0".is_deleted = FALSE "#,
            r#"AND EXISTS (SELECT 1 FROM index_entities AS "mx_t1" WHERE "mx_t1".is_deleted = FALSE) "#,
            r#"AND EXISTS (SELECT 1 FROM index_entities AS "mx_t1" WHERE "mx_t1".is_deleted = FALSE)"#,
        );
        let anchor = r#""mx_t1".is_deleted = FALSE"#;
        let admission = PostgresQueryEntityAdmission::new("{{entity}}.source_version > 0").unwrap();

        let mut valid = statement.to_owned();
        apply_to_sql(&mut valid, &admission, None).unwrap();
        assert_eq!(valid.matches(r#""mx_t1".source_version > 0"#).count(), 2);

        for (substitute, actual) in [
            ("TRUE".to_owned(), 1),
            (format!("{anchor} AND {anchor}"), 3),
        ] {
            let original = statement.replacen(anchor, &substitute, 1);
            let mut sql = original.clone();
            assert_eq!(
                apply_to_sql(&mut sql, &admission, None),
                Err(
                    PostgresQueryEntityAdmissionApplyError::EntityAnchorCountMismatch {
                        alias: "mx_t1".to_owned(),
                        expected: 2,
                        actual,
                    }
                ),
            );
            assert_eq!(sql, original);
        }
    }

    #[test]
    fn failed_owner_admission_preserves_compiled_sql() {
        let mut compiled = CompiledPostgresQuery {
            sql: r#"SELECT 1 FROM index_entities AS "t0" WHERE "t0".is_deleted = FALSE"#.to_owned(),
            binds: Vec::new(),
            columns: Vec::new(),
            many_relations: Vec::new(),
            exact_count: Some(crate::CompiledPostgresCount {
                sql: r#"SELECT COUNT(*) FROM index_entities AS "t0""#.to_owned(),
                binds: Vec::new(),
            }),
            plan_fingerprint: serde_json::from_value(serde_json::to_value([0_u8; 32]).unwrap())
                .unwrap(),
        };
        let original = compiled.clone();
        let admission = PostgresQueryEntityAdmission::new("{{entity}}.source_version > 0").unwrap();
        assert_eq!(
            admission.apply(&mut compiled),
            Err(PostgresQueryEntityAdmissionApplyError::EntityAnchorMissing(
                "t0".to_owned()
            )),
        );
        assert_eq!(compiled, original);
    }

    #[test]
    fn compiler_alias_or_anchor_drift_fails_closed() {
        assert_eq!(
            entity_aliases("SELECT 1 FROM index_entities AS \"future_alias\""),
            Err(PostgresQueryEntityAdmissionApplyError::InvalidEntityAlias(
                "future_alias".to_owned()
            ))
        );
        let mut sql = "SELECT 1 FROM index_entities AS \"t0\"".to_owned();
        let admission = PostgresQueryEntityAdmission::new("{{entity}}.source_version > 0").unwrap();
        assert_eq!(
            apply_to_sql(&mut sql, &admission, None),
            Err(PostgresQueryEntityAdmissionApplyError::EntityAnchorMissing(
                "t0".to_owned()
            ))
        );
    }
}
