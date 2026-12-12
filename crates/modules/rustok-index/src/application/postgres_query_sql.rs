use crate::domain::{
    FieldPath, FilterExpr, IndexValue, IndexValueType, LinkCardinality, LinkName,
    ManyOrderAggregate, OrderDirection, Pagination,
};

use super::{
    aggregate_ordering::matching_child_predicates,
    cursor::IndexCursor,
    planner::{ExecutableQueryPlan, PlannedField, PlannedJoin, PlannedManyProjection},
    postgres_compiler::{
        CompiledManyRelationColumn, CompiledPostgresCount, CompiledPostgresQuery,
        CompiledQueryColumn, PostgresBindValue, PostgresQueryCompileError, quote_identifier,
    },
};

use super::postgres_value_sql::{
    Bindings, FieldSql, MAX_MANY_PROJECTION_BYTES, MAX_MANY_PROJECTION_ITEMS,
    bound_projected_value, contains_predicate, field_sql_for_alias, scalar_bind, schema_scope_sql,
};

pub(super) fn compile_postgres_plan(
    plan: &ExecutableQueryPlan,
    cursor: Option<&IndexCursor>,
) -> Result<CompiledPostgresQuery, PostgresQueryCompileError> {
    let mut bindings = Bindings::default();
    let mut base = compile_base(plan, &mut bindings, plan.outer_joins());
    let mut select = Vec::new();
    let mut columns = Vec::new();
    push_identity_column(
        &mut select,
        &mut columns,
        &plan.root_alias,
        &base.root_alias,
    );
    for join in plan.outer_joins() {
        let relation_alias = quote_identifier(&join.alias);
        let output_alias = format!("__{}_identity", join.alias);
        select.push(format!(
            "CASE WHEN {relation_alias}.entity_id IS NOT NULL THEN jsonb_build_array({relation_alias}.entity_id, {relation_alias}.locale_key) END AS {}",
            quote_identifier(&output_alias),
        ));
        columns.push(CompiledQueryColumn::RelationIdentity {
            output_alias,
            relation_alias: join.alias.clone(),
        });
    }

    for (index, field) in plan.projection.iter().enumerate() {
        if field.traverses_many {
            continue;
        }
        let field_sql = field_sql(field);
        let output_alias = format!("f{index}");
        select.push(format!(
            "{} AS {}",
            bound_projected_value(&field_sql.raw),
            quote_identifier(&output_alias),
        ));
        columns.push(CompiledQueryColumn::Field {
            output_alias,
            field: field.clone(),
        });
    }

    let many_relations = compile_many_projections(plan, &mut select, &mut bindings)?;

    let order_keys = compile_order_keys(plan, &mut base.from_sql, &mut bindings)?;
    for (index, (order, key)) in plan.order_by.iter().zip(&order_keys).enumerate() {
        let output_alias = format!("__order_{index}");
        select.push(format!(
            "{} AS {}",
            bound_projected_value(&key.raw),
            quote_identifier(&output_alias),
        ));
        columns.push(CompiledQueryColumn::OrderValue {
            output_alias,
            field: order.field.clone(),
        });
    }

    let mut predicates = base.predicates;
    if let Some(filter) = &plan.filter {
        predicates.push(compile_filter(plan, filter, &mut bindings)?);
    }
    if let Some(cursor) = cursor {
        predicates.push(compile_keyset(plan, &order_keys, cursor, &mut bindings)?);
    }

    let order = compile_order(plan, &order_keys);
    let pagination = compile_pagination(&plan.pagination, &mut bindings)?;
    let sql = format!(
        "SELECT {} {} WHERE {} {order} {pagination}",
        select.join(", "),
        base.from_sql,
        predicates.join(" AND "),
    );

    let exact_count = plan
        .include_exact_count
        .then(|| compile_exact_count(plan))
        .transpose()?;

    Ok(CompiledPostgresQuery {
        sql,
        binds: bindings.finish()?,
        columns,
        many_relations,
        exact_count,
        plan_fingerprint: plan.fingerprint()?,
    })
}

struct CompiledBase {
    root_alias: String,
    from_sql: String,
    predicates: Vec<String>,
}

fn compile_base<'a>(
    plan: &ExecutableQueryPlan,
    bindings: &mut Bindings,
    joins: impl Iterator<Item = &'a PlannedJoin>,
) -> CompiledBase {
    let root_alias = quote_identifier(&plan.root_alias);
    let scope = schema_scope_sql(
        &format!("{root_alias}."),
        plan.scope.tenant_id,
        &plan.root_schema,
        plan.root_fingerprint,
    );
    let locale = bindings.push(PostgresBindValue::Text(
        plan.scope
            .locale
            .as_ref()
            .map_or_else(String::new, |locale| locale.as_str().to_owned()),
    ));

    let mut from_sql = format!("FROM index_entities AS {root_alias}");
    for (index, join) in joins.enumerate() {
        let source_alias = quote_identifier(&join.source_alias);
        let target_alias = quote_identifier(&join.alias);
        let link_alias = quote_identifier(&format!("l{}", index + 1));
        let link_name = bindings.push(PostgresBindValue::Text(join.link.as_str().to_owned()));
        let target_scope = schema_scope_sql(
            &format!("{target_alias}."),
            plan.scope.tenant_id,
            &join.target_schema,
            join.target_fingerprint,
        );
        from_sql.push_str(&format!(
            " LEFT JOIN index_links AS {link_alias} ON {link_alias}.tenant_id = {source_alias}.tenant_id AND {link_alias}.source_module = {source_alias}.module_name AND {link_alias}.source_entity = {source_alias}.entity_name AND {link_alias}.source_schema_version = {source_alias}.schema_version AND {link_alias}.source_entity_id = {source_alias}.entity_id AND {link_alias}.source_locale_key = {source_alias}.locale_key AND {link_alias}.source_version = {source_alias}.source_version AND {link_alias}.link_name = {link_name} LEFT JOIN index_entities AS {target_alias} ON {target_alias}.tenant_id = {link_alias}.tenant_id AND {target_alias}.module_name = {link_alias}.target_module AND {target_alias}.entity_name = {link_alias}.target_entity AND {target_alias}.schema_version = {link_alias}.target_schema_version AND {target_alias}.entity_id = {link_alias}.target_entity_id AND {target_alias}.locale_key = {link_alias}.target_locale_key AND {target_scope}",
        ));
    }

    CompiledBase {
        root_alias: root_alias.clone(),
        from_sql,
        predicates: vec![format!("{scope} AND {root_alias}.locale_key = {locale}")],
    }
}

pub(super) fn compile_many_projections(
    plan: &ExecutableQueryPlan,
    select: &mut Vec<String>,
    bindings: &mut Bindings,
) -> Result<Vec<CompiledManyRelationColumn>, PostgresQueryCompileError> {
    let mut many_relations = Vec::with_capacity(plan.many_projections.len());
    for (index, projection) in plan.many_projections.iter().enumerate() {
        let output_alias = format!("__many_{index}");
        let aggregate = compile_many_projection(plan, projection, index, bindings)?;
        select.push(format!(
            "{aggregate} AS {}",
            quote_identifier(&output_alias),
        ));
        many_relations.push(CompiledManyRelationColumn {
            output_alias,
            projection: projection.clone(),
        });
    }
    Ok(many_relations)
}

fn compile_many_projection(
    plan: &ExecutableQueryPlan,
    projection: &PlannedManyProjection,
    projection_index: usize,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let mut source_alias = plan.root_alias.clone();
    let mut from_sql = String::new();
    let mut predicates = Vec::new();
    let mut identity_values = Vec::with_capacity(projection.identity_paths.len());
    let mut order_terms = Vec::with_capacity(projection.identity_paths.len() * 3);
    let mut terminal_alias = None;

    for (index, path) in projection.identity_paths.iter().enumerate() {
        let join = plan
            .join_for_path(path)
            .ok_or_else(|| PostgresQueryCompileError::MissingJoinPlan(path.clone()))?;
        let link_alias_name = format!("mp{projection_index}_l{}", index + 1);
        let target_alias_name = format!("mp{projection_index}_t{}", index + 1);
        let source_alias_q = quote_identifier(&source_alias);
        let link_alias = quote_identifier(&link_alias_name);
        let target_alias = quote_identifier(&target_alias_name);
        let link_name = bindings.push(PostgresBindValue::Text(join.link.as_str().to_owned()));
        let target_scope = schema_scope_sql(
            &format!("{target_alias}."),
            plan.scope.tenant_id,
            &join.target_schema,
            join.target_fingerprint,
        );
        let source_predicate = format!(
            "{link_alias}.tenant_id = {source_alias_q}.tenant_id AND {link_alias}.source_module = {source_alias_q}.module_name AND {link_alias}.source_entity = {source_alias_q}.entity_name AND {link_alias}.source_schema_version = {source_alias_q}.schema_version AND {link_alias}.source_entity_id = {source_alias_q}.entity_id AND {link_alias}.source_locale_key = {source_alias_q}.locale_key AND {link_alias}.source_version = {source_alias_q}.source_version AND {link_alias}.link_name = {link_name}"
        );
        let target_predicate = format!(
            "{target_alias}.tenant_id = {link_alias}.tenant_id AND {target_alias}.module_name = {link_alias}.target_module AND {target_alias}.entity_name = {link_alias}.target_entity AND {target_alias}.schema_version = {link_alias}.target_schema_version AND {target_alias}.entity_id = {link_alias}.target_entity_id AND {target_alias}.locale_key = {link_alias}.target_locale_key AND {target_scope}"
        );

        if index == 0 {
            from_sql.push_str(&format!(
                "FROM index_links AS {link_alias} JOIN index_entities AS {target_alias} ON {target_predicate}",
            ));
            predicates.push(source_predicate);
        } else {
            from_sql.push_str(&format!(
                " JOIN index_links AS {link_alias} ON {source_predicate} JOIN index_entities AS {target_alias} ON {target_predicate}",
            ));
        }

        identity_values.push(format!(
            "jsonb_build_array({target_alias}.entity_id, {target_alias}.locale_key)"
        ));
        order_terms.push(format!("{link_alias}.ordinal ASC"));
        order_terms.push(format!("{target_alias}.entity_id ASC"));
        order_terms.push(format!("{target_alias}.locale_key ASC"));
        source_alias = target_alias_name.clone();
        terminal_alias = Some(target_alias_name);
    }

    let terminal_alias =
        terminal_alias.ok_or(PostgresQueryCompileError::ManyProjectionPlanMismatch)?;
    let field_values = projection
        .fields
        .iter()
        .map(|field| field_sql_for_alias(field, &terminal_alias).raw)
        .collect::<Vec<_>>();
    // Estimate before building JSON so one oversized row cannot balloon the materialized CTE.
    // The aggregate below also checks the actual encoded size across all rows.
    let values_bytes = field_values
        .iter()
        .map(|raw| format!("COALESCE(octet_length(({raw})::text), 16)::bigint"))
        .collect::<Vec<_>>()
        .join(" + ");
    let encoded_fields = field_values
        .iter()
        .map(|raw| format!("COALESCE({raw}, jsonb_build_object('type', 'null'))"))
        .collect::<Vec<_>>()
        .join(", ");
    let item = format!(
        "CASE WHEN {values_bytes} > {MAX_MANY_PROJECTION_BYTES} THEN NULL ELSE \
         jsonb_build_object('identities', jsonb_build_array({}), 'values', jsonb_build_array({encoded_fields})) END",
        identity_values.join(", "),
    );
    let bounded_order = order_terms.join(", ");
    let (order_columns, aggregate_order): (Vec<_>, Vec<_>) = order_terms
        .iter()
        .enumerate()
        .map(|(index, term)| {
            let alias = format!("sort_{index}");
            (
                format!("{} AS {alias}", term.trim_end_matches(" ASC")),
                alias,
            )
        })
        .unzip();
    let item_limit = MAX_MANY_PROJECTION_ITEMS + 1;
    Ok(format!(
        "(WITH bounded_many AS MATERIALIZED (SELECT {item} AS item, {} {from_sql} WHERE {} ORDER BY {bounded_order} LIMIT {item_limit}) \
         SELECT CASE WHEN count(*) > {MAX_MANY_PROJECTION_ITEMS} OR count(*) <> count(item) OR sum(octet_length(item::text) + 2) + 2 > {MAX_MANY_PROJECTION_BYTES} THEN NULL \
         ELSE (SELECT COALESCE(jsonb_agg(item ORDER BY {}), '[]'::jsonb) FROM bounded_many) END FROM bounded_many)",
        order_columns.join(", "),
        predicates.join(" AND "),
        aggregate_order.join(", "),
    ))
}

pub(super) fn compile_filter(
    plan: &ExecutableQueryPlan,
    filter: &FilterExpr,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    compile_filter_in_scope(plan, filter, None, None, bindings)
}

fn compile_filter_in_scope(
    plan: &ExecutableQueryPlan,
    filter: &FilterExpr,
    scope: Option<(&[LinkName], &str)>,
    bound_terminal: Option<(&[LinkName], &str)>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let scoped_alias = scope.map(|(_, alias)| alias);
    if let Some((scope_path, _)) = scope
        && let Some(leaf) = filter.leaf_path()
        && leaf.links() != scope_path
    {
        let links = leaf.links();
        if !links.starts_with(scope_path)
            || (scope_path.len() + 1..=links.len()).any(|depth| {
                !plan
                    .join_for_path(&links[..depth])
                    .is_some_and(|join| join.cardinality == LinkCardinality::One)
            })
        {
            return Err(PostgresQueryCompileError::InvalidScopedFilter);
        }
        // Aggregate order has already joined this exact one-cardinality
        // suffix. Reuse its terminal instead of repeating its owner lookup.
        if let Some((bound_path, alias)) = bound_terminal
            && links == bound_path
        {
            return compile_filter_in_scope(plan, filter, Some((links, alias)), None, bindings);
        }
        // Start from the bound child, never from the root: its sibling's
        // singular target must not satisfy this predicate or affect ordering.
        let exists = compile_path_exists(plan, links, scope, bindings, |alias, bindings| {
            if matches!(filter, FilterExpr::IsNull(_, true)) {
                // A missing suffix is null for path predicates, just like a
                // missing unscoped link. Do not require a live target for it.
                compile_is_null(plan, leaf, false, Some(alias), bindings)
            } else {
                compile_filter_in_scope(plan, filter, Some((links, alias)), None, bindings)
            }
        })?;
        return if matches!(filter, FilterExpr::IsNull(_, true)) {
            Ok(format!("NOT ({exists})"))
        } else {
            Ok(exists)
        };
    }
    match filter {
        FilterExpr::AnyLinked { link, predicate } => {
            let mut path = scope.map_or_else(Vec::new, |(path, _)| path.to_vec());
            path.push(link.clone());
            if !plan
                .join_for_path(&path)
                .is_some_and(|join| join.cardinality == LinkCardinality::Many)
            {
                return Err(PostgresQueryCompileError::InvalidScopedFilter);
            }
            compile_path_exists(plan, &path, scope, bindings, |alias, bindings| {
                compile_filter_in_scope(plan, predicate, Some((&path, alias)), None, bindings)
            })
        }
        FilterExpr::And(children) => {
            compile_logical(plan, children, "AND", scope, bound_terminal, bindings)
        }
        FilterExpr::Or(children) => {
            compile_logical(plan, children, "OR", scope, bound_terminal, bindings)
        }
        FilterExpr::Not(child) => Ok(format!(
            "({}) IS NOT TRUE",
            compile_filter_in_scope(plan, child, scope, bound_terminal, bindings)?
        )),
        FilterExpr::Eq(path, value) => compile_eq(plan, path, value, scoped_alias, bindings),
        FilterExpr::Ne(path, value) => compile_ne(plan, path, value, scoped_alias, bindings),
        FilterExpr::In(path, values) => compile_in(plan, path, values, scoped_alias, bindings),
        FilterExpr::Gt(path, value) => {
            compile_range(plan, path, value, ">", scoped_alias, bindings)
        }
        FilterExpr::Gte(path, value) => {
            compile_range(plan, path, value, ">=", scoped_alias, bindings)
        }
        FilterExpr::Lt(path, value) => {
            compile_range(plan, path, value, "<", scoped_alias, bindings)
        }
        FilterExpr::Lte(path, value) => {
            compile_range(plan, path, value, "<=", scoped_alias, bindings)
        }
        FilterExpr::Contains(path, value) => {
            compile_contains(plan, path, value, scoped_alias, bindings)
        }
        FilterExpr::IsNull(path, expected_null) => {
            compile_is_null(plan, path, *expected_null, scoped_alias, bindings)
        }
        FilterExpr::TextLike(path, pattern) => {
            compile_text_like(plan, path, pattern, scoped_alias, bindings)
        }
    }
}

fn compile_eq(
    plan: &ExecutableQueryPlan,
    path: &FieldPath,
    value: &IndexValue,
    scoped_alias: Option<&str>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let field = planned_field(plan, path)?;
    if field.traverses_many && scoped_alias.is_none() {
        compile_many_exists(plan, field, bindings, |sql, bindings| {
            let value = bindings.push(scalar_bind(path, value)?);
            Ok(format!("{} = {value}", sql.scalar))
        })
    } else {
        let sql = field_sql_for_alias(field, scoped_alias.unwrap_or(&field.relation_alias));
        let value = bindings.push(scalar_bind(path, value)?);
        Ok(format!("{} = {value}", sql.scalar))
    }
}

fn compile_ne(
    plan: &ExecutableQueryPlan,
    path: &FieldPath,
    value: &IndexValue,
    scoped_alias: Option<&str>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let field = planned_field(plan, path)?;
    if field.traverses_many && scoped_alias.is_none() {
        let present = compile_many_exists(plan, field, bindings, |sql, _| {
            Ok(format!("{} IS NOT NULL", sql.raw))
        })?;
        let disqualifying = compile_many_exists(plan, field, bindings, |sql, bindings| {
            let value = bindings.push(scalar_bind(path, value)?);
            Ok(format!(
                "({} IS NOT NULL AND ({} IS NULL OR {} = 'null' OR {} = {value}))",
                sql.raw, sql.type_text, sql.type_text, sql.scalar,
            ))
        })?;
        Ok(format!("({present} AND NOT ({disqualifying}))"))
    } else {
        let sql = field_sql_for_alias(field, scoped_alias.unwrap_or(&field.relation_alias));
        let value = bindings.push(scalar_bind(path, value)?);
        Ok(format!(
            "({} IS NOT NULL AND {} <> {value})",
            sql.scalar, sql.scalar
        ))
    }
}

fn compile_in(
    plan: &ExecutableQueryPlan,
    path: &FieldPath,
    values: &[IndexValue],
    scoped_alias: Option<&str>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let field = planned_field(plan, path)?;
    if field.traverses_many && scoped_alias.is_none() {
        compile_many_exists(plan, field, bindings, |sql, bindings| {
            let values = values
                .iter()
                .map(|value| Ok(bindings.push(scalar_bind(path, value)?)))
                .collect::<Result<Vec<_>, PostgresQueryCompileError>>()?;
            Ok(format!("{} IN ({})", sql.scalar, values.join(", ")))
        })
    } else {
        let sql = field_sql_for_alias(field, scoped_alias.unwrap_or(&field.relation_alias));
        let values = values
            .iter()
            .map(|value| Ok(bindings.push(scalar_bind(path, value)?)))
            .collect::<Result<Vec<_>, PostgresQueryCompileError>>()?;
        Ok(format!("{} IN ({})", sql.scalar, values.join(", ")))
    }
}

fn compile_range(
    plan: &ExecutableQueryPlan,
    path: &FieldPath,
    value: &IndexValue,
    operator: &str,
    scoped_alias: Option<&str>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let field = planned_field(plan, path)?;
    if field.traverses_many && scoped_alias.is_none() {
        compile_many_exists(plan, field, bindings, |sql, bindings| {
            let value = bindings.push(scalar_bind(path, value)?);
            Ok(format!("{} {operator} {value}", sql.scalar))
        })
    } else {
        let sql = field_sql_for_alias(field, scoped_alias.unwrap_or(&field.relation_alias));
        let value = bindings.push(scalar_bind(path, value)?);
        Ok(format!("{} {operator} {value}", sql.scalar))
    }
}

fn compile_contains(
    plan: &ExecutableQueryPlan,
    path: &FieldPath,
    value: &IndexValue,
    scoped_alias: Option<&str>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let field = planned_field(plan, path)?;
    if field.traverses_many && scoped_alias.is_none() {
        compile_many_exists(plan, field, bindings, |sql, bindings| {
            contains_predicate(sql, value, bindings)
        })
    } else {
        contains_predicate(
            &field_sql_for_alias(field, scoped_alias.unwrap_or(&field.relation_alias)),
            value,
            bindings,
        )
    }
}

fn compile_is_null(
    plan: &ExecutableQueryPlan,
    path: &FieldPath,
    expected_null: bool,
    scoped_alias: Option<&str>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let field = planned_field(plan, path)?;
    if field.traverses_many && scoped_alias.is_none() {
        let non_null =
            compile_many_exists(plan, field, bindings, |sql, _| Ok(sql.non_null_predicate()))?;
        if expected_null {
            Ok(format!("NOT ({non_null})"))
        } else {
            Ok(non_null)
        }
    } else {
        let sql = field_sql_for_alias(field, scoped_alias.unwrap_or(&field.relation_alias));
        if expected_null {
            Ok(format!("({})", sql.null_predicate))
        } else {
            Ok(format!("NOT ({})", sql.null_predicate))
        }
    }
}

fn compile_text_like(
    plan: &ExecutableQueryPlan,
    path: &FieldPath,
    pattern: &str,
    scoped_alias: Option<&str>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let field = planned_field(plan, path)?;
    if field.traverses_many && scoped_alias.is_none() {
        compile_many_exists(plan, field, bindings, |sql, bindings| {
            let pattern = bindings.push(PostgresBindValue::Text(pattern.to_owned()));
            Ok(format!("{} LIKE {pattern} ESCAPE E'\\\\'", sql.scalar))
        })
    } else {
        let sql = field_sql_for_alias(field, scoped_alias.unwrap_or(&field.relation_alias));
        let pattern = bindings.push(PostgresBindValue::Text(pattern.to_owned()));
        Ok(format!("{} LIKE {pattern} ESCAPE E'\\\\'", sql.scalar))
    }
}

fn compile_logical(
    plan: &ExecutableQueryPlan,
    children: &[FilterExpr],
    operator: &str,
    scope: Option<(&[LinkName], &str)>,
    bound_terminal: Option<(&[LinkName], &str)>,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    if children.is_empty() {
        return Err(PostgresQueryCompileError::InvalidScopedFilter);
    }
    let children = children
        .iter()
        .map(|child| compile_filter_in_scope(plan, child, scope, bound_terminal, bindings))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(format!("({})", children.join(&format!(" {operator} "))))
}

fn compile_many_exists(
    plan: &ExecutableQueryPlan,
    field: &PlannedField,
    bindings: &mut Bindings,
    predicate: impl FnOnce(&FieldSql, &mut Bindings) -> Result<String, PostgresQueryCompileError>,
) -> Result<String, PostgresQueryCompileError> {
    compile_path_exists(
        plan,
        field.path.links(),
        None,
        bindings,
        |alias, bindings| predicate(&field_sql_for_alias(field, alias), bindings),
    )
}

fn compile_path_exists(
    plan: &ExecutableQueryPlan,
    links: &[LinkName],
    scope: Option<(&[LinkName], &str)>,
    bindings: &mut Bindings,
    predicate: impl FnOnce(&str, &mut Bindings) -> Result<String, PostgresQueryCompileError>,
) -> Result<String, PostgresQueryCompileError> {
    let (prefix, source) = scope.unwrap_or((&[], plan.root_alias.as_str()));
    let mut path = prefix.to_vec();
    let mut source_alias = source.to_owned();
    let mut wrappers = Vec::with_capacity(links.len() - prefix.len());

    // Depth-qualified aliases keep a nested EXISTS correlated to its parent.
    for (index, link_name) in links.iter().enumerate().skip(prefix.len()) {
        path.push(link_name.clone());
        let join = plan
            .join_for_path(&path)
            .ok_or_else(|| PostgresQueryCompileError::MissingJoinPlan(path.clone()))?;
        let link_alias_name = format!("mx_l{}", index + 1);
        let target_alias_name = format!("mx_t{}", index + 1);
        let source_alias_q = quote_identifier(&source_alias);
        let link_alias = quote_identifier(&link_alias_name);
        let target_alias = quote_identifier(&target_alias_name);
        let link_name = bindings.push(PostgresBindValue::Text(join.link.as_str().to_owned()));
        let target_scope = schema_scope_sql(
            &format!("{target_alias}."),
            plan.scope.tenant_id,
            &join.target_schema,
            join.target_fingerprint,
        );
        wrappers.push(format!(
            "SELECT 1 FROM index_links AS {link_alias} JOIN index_entities AS {target_alias} ON {target_alias}.tenant_id = {link_alias}.tenant_id AND {target_alias}.module_name = {link_alias}.target_module AND {target_alias}.entity_name = {link_alias}.target_entity AND {target_alias}.schema_version = {link_alias}.target_schema_version AND {target_alias}.entity_id = {link_alias}.target_entity_id AND {target_alias}.locale_key = {link_alias}.target_locale_key AND {target_scope} WHERE {link_alias}.tenant_id = {source_alias_q}.tenant_id AND {link_alias}.source_module = {source_alias_q}.module_name AND {link_alias}.source_entity = {source_alias_q}.entity_name AND {link_alias}.source_schema_version = {source_alias_q}.schema_version AND {link_alias}.source_entity_id = {source_alias_q}.entity_id AND {link_alias}.source_locale_key = {source_alias_q}.locale_key AND {link_alias}.source_version = {source_alias_q}.source_version AND {link_alias}.link_name = {link_name} AND ",
        ));
        source_alias = target_alias_name;
    }

    if wrappers.is_empty() {
        return Err(PostgresQueryCompileError::ManyTraversalMismatch(
            links.to_vec(),
        ));
    }

    let mut expression = predicate(&source_alias, bindings)?;
    for wrapper in wrappers.into_iter().rev() {
        expression = format!("EXISTS ({wrapper}{expression})");
    }
    Ok(expression)
}

pub(super) fn compile_order_keys(
    plan: &ExecutableQueryPlan,
    from_sql: &mut String,
    bindings: &mut Bindings,
) -> Result<Vec<FieldSql>, PostgresQueryCompileError> {
    plan.order_by
        .iter()
        .enumerate()
        .map(|(index, order)| {
            if let Some(aggregate) = order.direction.aggregate() {
                let alias = quote_identifier(&format!("oa{index}"));
                compile_many_order_aggregate(
                    plan,
                    &order.field,
                    aggregate,
                    from_sql,
                    &alias,
                    bindings,
                )
            } else {
                Ok(field_sql(&order.field))
            }
        })
        .collect()
}

fn compile_many_order_aggregate(
    plan: &ExecutableQueryPlan,
    field: &PlannedField,
    aggregate: ManyOrderAggregate,
    outer_from_sql: &mut String,
    aggregate_alias: &str,
    bindings: &mut Bindings,
) -> Result<FieldSql, PostgresQueryCompileError> {
    let mut path = Vec::new();
    let mut source_alias = plan.root_alias.clone();
    let mut from_sql = String::new();
    let mut predicates = Vec::new();
    let mut terminal_alias = None;
    let last_many_hop = plan
        .joins
        .iter()
        .filter(|join| {
            join.cardinality == LinkCardinality::Many && field.path.links().starts_with(&join.path)
        })
        .map(|join| join.path.len())
        .max()
        .ok_or_else(|| {
            PostgresQueryCompileError::ManyTraversalMismatch(field.path.links().to_vec())
        })?;
    let child_predicates =
        matching_child_predicates(plan.filter.as_ref(), &field.path, last_many_hop)
            .map_err(|_| PostgresQueryCompileError::InvalidScopedFilter)?;

    let bound_terminal = format!("mo_t{}", field.path.links().len());
    for (index, link_name) in field.path.links().iter().enumerate() {
        path.push(link_name.clone());
        let join = plan
            .join_for_path(&path)
            .ok_or_else(|| PostgresQueryCompileError::MissingJoinPlan(path.clone()))?;
        let link_alias_name = format!("mo_l{}", index + 1);
        let target_alias_name = format!("mo_t{}", index + 1);
        let source_alias_q = quote_identifier(&source_alias);
        let link_alias = quote_identifier(&link_alias_name);
        let target_alias = quote_identifier(&target_alias_name);
        let link_name = bindings.push(PostgresBindValue::Text(join.link.as_str().to_owned()));
        let target_scope = schema_scope_sql(
            &format!("{target_alias}."),
            plan.scope.tenant_id,
            &join.target_schema,
            join.target_fingerprint,
        );
        let source_predicate = format!(
            "{link_alias}.tenant_id = {source_alias_q}.tenant_id AND {link_alias}.source_module = {source_alias_q}.module_name AND {link_alias}.source_entity = {source_alias_q}.entity_name AND {link_alias}.source_schema_version = {source_alias_q}.schema_version AND {link_alias}.source_entity_id = {source_alias_q}.entity_id AND {link_alias}.source_locale_key = {source_alias_q}.locale_key AND {link_alias}.source_version = {source_alias_q}.source_version AND {link_alias}.link_name = {link_name}"
        );
        let target_predicate = format!(
            "{target_alias}.tenant_id = {link_alias}.tenant_id AND {target_alias}.module_name = {link_alias}.target_module AND {target_alias}.entity_name = {link_alias}.target_entity AND {target_alias}.schema_version = {link_alias}.target_schema_version AND {target_alias}.entity_id = {link_alias}.target_entity_id AND {target_alias}.locale_key = {link_alias}.target_locale_key AND {target_scope}"
        );

        if index == 0 {
            from_sql.push_str(&format!(
                "FROM index_links AS {link_alias} JOIN index_entities AS {target_alias} ON {target_predicate}",
            ));
            predicates.push(source_predicate);
        } else {
            from_sql.push_str(&format!(
                " JOIN index_links AS {link_alias} ON {source_predicate} JOIN index_entities AS {target_alias} ON {target_predicate}",
            ));
        }
        // Check this exact joined child, not merely another match reachable
        // from its ancestor. The parent's other conditions still apply there.
        if let Some(predicate) = child_predicates.get(index) {
            predicates.push(compile_filter_in_scope(
                plan,
                predicate,
                Some((&path, &target_alias_name)),
                Some((field.path.links(), &bound_terminal)),
                bindings,
            )?);
        }
        source_alias = target_alias_name.clone();
        terminal_alias = Some(target_alias_name);
    }

    let terminal_alias = terminal_alias.ok_or_else(|| {
        PostgresQueryCompileError::ManyTraversalMismatch(field.path.links().to_vec())
    })?;
    let terminal = field_sql_for_alias(field, &terminal_alias);
    let function = match aggregate {
        ManyOrderAggregate::Min => "MIN",
        ManyOrderAggregate::Max => "MAX",
    };
    // An ungrouped aggregate yields one row even for an empty chain.
    // Bind that key once per root and reuse it for wire output, ordering
    // and cursor comparison rather than rerunning owner checks.
    outer_from_sql.push_str(&format!(
        " CROSS JOIN LATERAL (SELECT {function}({}) AS sort_key {from_sql} WHERE {}) AS {aggregate_alias}",
        terminal.scalar,
        predicates.join(" AND ")
    ));
    let scalar = format!("{aggregate_alias}.sort_key");
    let wire_value = aggregate_order_wire_value(field.value_type, &scalar);
    let raw = format!(
        "CASE WHEN {scalar} IS NULL THEN NULL ELSE jsonb_build_object('type', '{}', 'value', {wire_value}) END",
        value_type_tag(field.value_type),
    );
    Ok(FieldSql {
        raw,
        scalar: scalar.clone(),
        list_values: "NULL::jsonb".to_owned(),
        type_text: "NULL::text".to_owned(),
        null_predicate: format!("{scalar} IS NULL"),
    })
}

fn aggregate_order_wire_value(value_type: IndexValueType, scalar: &str) -> String {
    match value_type {
        IndexValueType::Decimal => format!("to_jsonb(({scalar})::text)"),
        IndexValueType::Timestamp => format!("to_jsonb(({scalar}) || 'Z')"),
        _ => format!("to_jsonb({scalar})"),
    }
}

fn compile_keyset(
    plan: &ExecutableQueryPlan,
    order_keys: &[FieldSql],
    cursor: &IndexCursor,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    let mut equalities = Vec::new();
    let mut disjuncts = Vec::new();
    for ((order, key), cursor_value) in plan
        .order_by
        .iter()
        .zip(order_keys)
        .zip(&cursor.order_values)
    {
        let (equal, after) = cursor_field_predicates(
            &order.field.path,
            key,
            order.direction.base_direction(),
            cursor_value,
            bindings,
        )?;
        disjuncts.push(conjunction(&equalities, &after));
        equalities.push(equal);
    }

    let entity_id = bindings.push(PostgresBindValue::Uuid(cursor.entity_id));
    let root_after = format!(
        "{}.entity_id > {entity_id}",
        quote_identifier(&plan.root_alias)
    );
    disjuncts.push(conjunction(&equalities, &root_after));
    Ok(format!("({})", disjuncts.join(" OR ")))
}

pub(super) fn cursor_field_predicates(
    path: &FieldPath,
    sql: &FieldSql,
    direction: OrderDirection,
    cursor_value: &IndexValue,
    bindings: &mut Bindings,
) -> Result<(String, String), PostgresQueryCompileError> {
    let non_null = format!("NOT ({})", sql.null_predicate);
    if matches!(cursor_value, IndexValue::Null) {
        // INVARIANT: cursor predicates receive a normalized direction
        let after = match direction {
            OrderDirection::Asc => "FALSE".to_owned(),
            OrderDirection::Desc => non_null.clone(),
            _ => "FALSE".to_owned(),
        };
        return Ok((format!("({})", sql.null_predicate), after));
    }

    let value = bindings.push(scalar_bind(path, cursor_value)?);
    let equal = format!("({non_null} AND {} = {value})", sql.scalar);
    // INVARIANT: cursor predicates receive a normalized direction
    let after = match direction {
        OrderDirection::Asc => format!(
            "(({}) OR ({non_null} AND {} > {value}))",
            sql.null_predicate, sql.scalar
        ),
        OrderDirection::Desc => {
            format!("({non_null} AND {} < {value})", sql.scalar)
        }
        _ => format!(
            "(({}) OR ({non_null} AND {} > {value}))",
            sql.null_predicate, sql.scalar
        ),
    };
    Ok((equal, after))
}

pub(super) fn conjunction(prefix: &[String], final_predicate: &str) -> String {
    let mut predicates = prefix.to_vec();
    predicates.push(final_predicate.to_owned());
    format!("({})", predicates.join(" AND "))
}

pub(super) fn order_terms(plan: &ExecutableQueryPlan, order_keys: &[FieldSql]) -> Vec<String> {
    plan.order_by
        .iter()
        .zip(order_keys)
        .map(|(order, key)| {
            // INVARIANT: order SQL receives a normalized direction
            match order.direction.base_direction() {
                OrderDirection::Asc => format!("{} ASC NULLS LAST", key.scalar),
                OrderDirection::Desc => format!("{} DESC NULLS FIRST", key.scalar),
                _ => format!("{} ASC NULLS LAST", key.scalar),
            }
        })
        .collect()
}

fn compile_order(plan: &ExecutableQueryPlan, order_keys: &[FieldSql]) -> String {
    let mut terms = order_terms(plan, order_keys);
    terms.push(format!(
        "{}.entity_id ASC",
        quote_identifier(&plan.root_alias)
    ));
    format!("ORDER BY {}", terms.join(", "))
}

fn compile_pagination(
    pagination: &Pagination,
    bindings: &mut Bindings,
) -> Result<String, PostgresQueryCompileError> {
    match pagination {
        Pagination::Cursor { first, .. } => {
            let limit = bindings.push(PostgresBindValue::Integer(i64::from(*first)));
            Ok(format!("LIMIT {limit}"))
        }
        Pagination::Offset { limit, offset } => {
            let limit = bindings.push(PostgresBindValue::Integer(i64::from(*limit)));
            let offset_value = i64::try_from(*offset)
                .map_err(|_| PostgresQueryCompileError::OffsetOutOfRange(*offset))?;
            let offset = bindings.push(PostgresBindValue::Integer(offset_value));
            Ok(format!("LIMIT {limit} OFFSET {offset}"))
        }
    }
}

fn compile_exact_count(
    plan: &ExecutableQueryPlan,
) -> Result<CompiledPostgresCount, PostgresQueryCompileError> {
    let mut bindings = Bindings::default();
    let mut paths = Vec::new();
    if let Some(filter) = &plan.filter {
        filter.field_paths(&mut paths);
    }
    let filter_fields = paths
        .into_iter()
        .map(|path| planned_field(plan, path))
        .collect::<Result<Vec<_>, _>>()?;
    // Many-link filters compile their own EXISTS chains. Count needs only
    // the outer join prefixes used by filters that read a scalar join alias.
    let joins = plan.outer_joins().filter(|join| {
        filter_fields
            .iter()
            .any(|field| !field.traverses_many && field.path.links().starts_with(&join.path))
    });
    let base = compile_base(plan, &mut bindings, joins);
    let mut predicates = base.predicates;
    if let Some(filter) = &plan.filter {
        predicates.push(compile_filter(plan, filter, &mut bindings)?);
    }
    Ok(CompiledPostgresCount {
        sql: format!(
            "SELECT COUNT(*)::bigint AS \"__exact_count\" {} WHERE {}",
            base.from_sql,
            predicates.join(" AND "),
        ),
        binds: bindings.finish()?,
    })
}

fn planned_field<'a>(
    plan: &'a ExecutableQueryPlan,
    path: &FieldPath,
) -> Result<&'a PlannedField, PostgresQueryCompileError> {
    plan.field(path)
        .ok_or_else(|| PostgresQueryCompileError::MissingFieldPlan(path.clone()))
}

fn field_sql(field: &PlannedField) -> FieldSql {
    field_sql_for_alias(field, &field.relation_alias)
}

fn value_type_tag(value_type: IndexValueType) -> &'static str {
    match value_type {
        IndexValueType::Boolean => "boolean",
        IndexValueType::Integer => "integer",
        IndexValueType::Decimal => "decimal",
        IndexValueType::String => "string",
        IndexValueType::Uuid => "uuid",
        IndexValueType::Timestamp => "timestamp",
    }
}

fn push_identity_column(
    select: &mut Vec<String>,
    columns: &mut Vec<CompiledQueryColumn>,
    relation_alias: &str,
    relation_alias_q: &str,
) {
    let output_alias = format!("__{relation_alias}_entity_id");
    select.push(format!(
        "{relation_alias_q}.entity_id AS {}",
        quote_identifier(&output_alias)
    ));
    columns.push(CompiledQueryColumn::EntityId {
        output_alias,
        relation_alias: relation_alias.to_owned(),
    });
}
