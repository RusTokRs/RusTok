use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use rustok_index_ports::{
    FieldName, FieldPath, FilterExpr, IndexQuery, IndexQueryItem, IndexQueryReadError,
    IndexQueryScope, IndexStructuredQueryReadPort, IndexValue, Pagination,
};
use uuid::Uuid;

use crate::index::social_graph_relation_index_schema;
use crate::ports::{parse_tenant_id, validate_source_actor};
use crate::{
    SocialGraphFollowBatchRequest, SocialGraphFollowBatchResult, SocialGraphPairRequest,
    SocialGraphPrivacyReadPort, SocialRelationKind,
};

const SOURCE_USER_ID_FIELD: &str = "source_user_id";
const TARGET_USER_ID_FIELD: &str = "target_user_id";
const RELATION_KIND_FIELD: &str = "relation_kind";

#[derive(Clone)]
pub struct IndexSocialGraphPrivacyReadPort {
    port: Arc<dyn IndexStructuredQueryReadPort>,
}

impl IndexSocialGraphPrivacyReadPort {
    pub fn new(port: Arc<dyn IndexStructuredQueryReadPort>) -> Self {
        Self { port }
    }

    async fn relation_exists(
        &self,
        tenant_id: Uuid,
        request: SocialGraphPairRequest,
        kind: SocialRelationKind,
    ) -> Result<bool, PortError> {
        let contract = relation_contract()?;
        let symmetric = kind == SocialRelationKind::Block;
        let pair_filter = |source, target| {
            vec![
                FilterExpr::Eq(contract.source.clone(), IndexValue::Uuid(source)),
                FilterExpr::Eq(contract.target.clone(), IndexValue::Uuid(target)),
            ]
        };
        let kind_filter = FilterExpr::Eq(
            contract.kind.clone(),
            IndexValue::String(kind.as_str().to_owned()),
        );
        let filter = if symmetric {
            FilterExpr::And(vec![
                kind_filter,
                FilterExpr::Or(vec![
                    FilterExpr::And(pair_filter(request.source_user_id, request.target_user_id)),
                    FilterExpr::And(pair_filter(request.target_user_id, request.source_user_id)),
                ]),
            ])
        } else {
            let mut filters = pair_filter(request.source_user_id, request.target_user_id);
            filters.push(kind_filter);
            FilterExpr::And(filters)
        };
        let page = self
            .port
            .execute_structured_query(IndexQuery {
                scope: IndexQueryScope {
                    tenant_id,
                    locale: None,
                },
                schema: contract.schema.clone(),
                fields: contract.fields(),
                filter: Some(filter),
                order_by: Vec::new(),
                pagination: Pagination::Offset {
                    limit: 1,
                    offset: 0,
                },
                include_exact_count: false,
            })
            .await
            .map_err(map_index_error)?;
        if page.items.len() > 1
            || page.exact_count.is_some()
            || page.next_cursor.is_some()
            || (page.has_more && (!symmetric || page.items.is_empty()))
        {
            return Err(contract_invariant());
        }
        let Some(item) = page.items.first() else {
            return Ok(false);
        };
        let (source, target, actual_kind) = contract.decode(item)?;
        let exact_pair = source == request.source_user_id && target == request.target_user_id;
        let reverse_pair =
            symmetric && source == request.target_user_id && target == request.source_user_id;
        if (!exact_pair && !reverse_pair) || actual_kind != kind.as_str() {
            return Err(contract_invariant());
        }
        Ok(true)
    }

    async fn followed_targets(
        &self,
        tenant_id: Uuid,
        source_user_id: Uuid,
        target_user_ids: BTreeSet<Uuid>,
    ) -> Result<Vec<Uuid>, PortError> {
        if target_user_ids.is_empty() {
            return Ok(Vec::new());
        }
        let contract = relation_contract()?;
        let target_values = target_user_ids
            .iter()
            .copied()
            .map(IndexValue::Uuid)
            .collect::<Vec<_>>();
        let page = self
            .port
            .execute_structured_query(IndexQuery {
                scope: IndexQueryScope {
                    tenant_id,
                    locale: None,
                },
                schema: contract.schema.clone(),
                fields: contract.fields(),
                filter: Some(FilterExpr::And(vec![
                    FilterExpr::Eq(contract.source.clone(), IndexValue::Uuid(source_user_id)),
                    FilterExpr::In(contract.target.clone(), target_values),
                    FilterExpr::Eq(
                        contract.kind.clone(),
                        IndexValue::String(SocialRelationKind::Follow.as_str().to_owned()),
                    ),
                ])),
                order_by: Vec::new(),
                pagination: Pagination::Offset {
                    limit: u32::try_from(target_user_ids.len())
                        .map_err(|_| contract_invariant())?,
                    offset: 0,
                },
                include_exact_count: false,
            })
            .await
            .map_err(map_index_error)?;
        if page.has_more
            || page.exact_count.is_some()
            || page.next_cursor.is_some()
            || page.items.len() > target_user_ids.len()
        {
            return Err(contract_invariant());
        }

        let mut followed = BTreeSet::new();
        for item in page.items {
            let (source, target, kind) = contract.decode(&item)?;
            if source != source_user_id
                || kind != SocialRelationKind::Follow.as_str()
                || !target_user_ids.contains(&target)
                || !followed.insert(target)
            {
                return Err(contract_invariant());
            }
        }
        Ok(followed.into_iter().collect())
    }
}

#[async_trait]
impl SocialGraphPrivacyReadPort for IndexSocialGraphPrivacyReadPort {
    async fn blocks_between(
        &self,
        context: PortContext,
        request: SocialGraphPairRequest,
    ) -> Result<bool, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        request.validate()?;
        let tenant_id = parse_tenant_id(&context)?;
        self.relation_exists(tenant_id, request, SocialRelationKind::Block)
            .await
    }

    async fn source_mutes_target(
        &self,
        context: PortContext,
        request: SocialGraphPairRequest,
    ) -> Result<bool, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        request.validate()?;
        let tenant_id = parse_tenant_id(&context)?;
        self.relation_exists(tenant_id, request, SocialRelationKind::Mute)
            .await
    }

    async fn source_follows_target(
        &self,
        context: PortContext,
        request: SocialGraphPairRequest,
    ) -> Result<bool, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        request.validate()?;
        validate_source_actor(&context, request.source_user_id)?;
        let tenant_id = parse_tenant_id(&context)?;
        self.relation_exists(tenant_id, request, SocialRelationKind::Follow)
            .await
    }

    async fn source_follows_targets(
        &self,
        context: PortContext,
        request: SocialGraphFollowBatchRequest,
    ) -> Result<SocialGraphFollowBatchResult, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        request.validate()?;
        validate_source_actor(&context, request.source_user_id)?;
        let tenant_id = parse_tenant_id(&context)?;
        let target_user_ids = request.target_user_ids.into_iter().collect::<BTreeSet<_>>();

        Ok(SocialGraphFollowBatchResult {
            followed_target_user_ids: self
                .followed_targets(tenant_id, request.source_user_id, target_user_ids)
                .await?,
        })
    }
}

struct RelationQueryContract {
    schema: rustok_index_ports::SchemaRef,
    source: FieldPath,
    target: FieldPath,
    kind: FieldPath,
}

impl RelationQueryContract {
    fn fields(&self) -> Vec<FieldPath> {
        vec![self.source.clone(), self.target.clone(), self.kind.clone()]
    }

    fn decode<'a>(&self, item: &'a IndexQueryItem) -> Result<(Uuid, Uuid, &'a str), PortError> {
        if item.entity_id.is_nil()
            || item.fields.len() != 3
            || !item.relations.is_empty()
            || !item.nested_relations.is_empty()
        {
            return Err(contract_invariant());
        }
        let field = |path: &FieldPath| {
            let mut matches = item.fields.iter().filter(|value| &value.path == path);
            let value = matches.next().ok_or_else(contract_invariant)?;
            if matches.next().is_some() {
                return Err(contract_invariant());
            }
            Ok(&value.value)
        };
        let (IndexValue::Uuid(source), IndexValue::Uuid(target), IndexValue::String(kind)) = (
            field(&self.source)?,
            field(&self.target)?,
            field(&self.kind)?,
        ) else {
            return Err(contract_invariant());
        };
        if source.is_nil() || target.is_nil() {
            return Err(contract_invariant());
        }
        Ok((*source, *target, kind.as_str()))
    }
}

fn relation_contract() -> Result<RelationQueryContract, PortError> {
    let schema = social_graph_relation_index_schema()
        .map_err(|_| contract_invariant())?
        .reference;
    Ok(RelationQueryContract {
        schema,
        source: field_path(SOURCE_USER_ID_FIELD)?,
        target: field_path(TARGET_USER_ID_FIELD)?,
        kind: field_path(RELATION_KIND_FIELD)?,
    })
}

fn field_path(name: &str) -> Result<FieldPath, PortError> {
    FieldName::new(name)
        .map(FieldPath::new)
        .map_err(|_| contract_invariant())
}

fn map_index_error(error: IndexQueryReadError) -> PortError {
    match error {
        IndexQueryReadError::SchemaNotReady
        | IndexQueryReadError::StorageUnavailable
        | IndexQueryReadError::BudgetExceeded => PortError::unavailable(
            "social_graph.index_privacy_unavailable",
            "social graph Index privacy state is temporarily unavailable",
        ),
        IndexQueryReadError::ContractInvalid => contract_invariant(),
    }
}

fn contract_invariant() -> PortError {
    PortError::invariant_violation(
        "social_graph.index_privacy_contract_invalid",
        "social graph Index privacy contract is invalid",
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use async_trait::async_trait;
    use rustok_api::{PortActor, PortErrorKind};
    use rustok_index_ports::{IndexProjectedValue, IndexQueryPage};

    use super::*;

    struct FakeIndexPort {
        query: Mutex<Option<IndexQuery>>,
        response: Mutex<Option<Result<IndexQueryPage, IndexQueryReadError>>>,
    }

    impl FakeIndexPort {
        fn new(response: Result<IndexQueryPage, IndexQueryReadError>) -> Arc<Self> {
            Arc::new(Self {
                query: Mutex::new(None),
                response: Mutex::new(Some(response)),
            })
        }

        fn query(&self) -> IndexQuery {
            self.query
                .lock()
                .expect("query lock")
                .clone()
                .expect("query should be captured")
        }
    }

    #[async_trait]
    impl IndexStructuredQueryReadPort for FakeIndexPort {
        async fn execute_structured_query(
            &self,
            query: IndexQuery,
        ) -> Result<IndexQueryPage, IndexQueryReadError> {
            *self.query.lock().expect("query lock") = Some(query);
            self.response
                .lock()
                .expect("response lock")
                .take()
                .expect("one response should be configured")
        }
    }

    fn context(tenant_id: Uuid) -> PortContext {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::service("privacy-test"),
            "und",
            "privacy-test-correlation",
        )
        .with_deadline(Duration::from_secs(1))
    }

    fn empty_page() -> IndexQueryPage {
        IndexQueryPage {
            items: Vec::new(),
            exact_count: None,
            has_more: false,
            next_cursor: None,
        }
    }

    fn relation_item(source: Uuid, target: Uuid, kind: SocialRelationKind) -> IndexQueryItem {
        let contract = relation_contract().unwrap();
        IndexQueryItem {
            entity_id: Uuid::new_v4(),
            relations: Vec::new(),
            fields: vec![
                IndexProjectedValue {
                    path: contract.source,
                    value: IndexValue::Uuid(source),
                },
                IndexProjectedValue {
                    path: contract.target,
                    value: IndexValue::Uuid(target),
                },
                IndexProjectedValue {
                    path: contract.kind,
                    value: IndexValue::String(kind.as_str().into()),
                },
            ],
            nested_relations: Vec::new(),
        }
    }

    #[tokio::test]
    async fn block_query_preserves_either_direction_semantics() {
        let fake = FakeIndexPort::new(Ok(empty_page()));
        let port = IndexSocialGraphPrivacyReadPort::new(fake.clone());
        let tenant_id = Uuid::from_u128(1);
        let left = Uuid::from_u128(2);
        let right = Uuid::from_u128(3);

        assert!(
            !port
                .blocks_between(
                    context(tenant_id),
                    SocialGraphPairRequest {
                        source_user_id: left,
                        target_user_id: right,
                    },
                )
                .await
                .unwrap()
        );

        let query = fake.query();
        let contract = relation_contract().unwrap();
        assert_eq!(query.scope.tenant_id, tenant_id);
        assert_eq!(query.schema, contract.schema);
        assert_eq!(query.fields, contract.fields());
        assert_eq!(
            query.filter,
            Some(FilterExpr::And(vec![
                FilterExpr::Eq(contract.kind, IndexValue::String("block".to_owned()),),
                FilterExpr::Or(vec![
                    FilterExpr::And(vec![
                        FilterExpr::Eq(contract.source.clone(), IndexValue::Uuid(left)),
                        FilterExpr::Eq(contract.target.clone(), IndexValue::Uuid(right)),
                    ]),
                    FilterExpr::And(vec![
                        FilterExpr::Eq(contract.source, IndexValue::Uuid(right)),
                        FilterExpr::Eq(contract.target, IndexValue::Uuid(left)),
                    ]),
                ]),
            ]))
        );
    }

    #[tokio::test]
    async fn follow_batch_deduplicates_and_sorts_projected_targets() {
        let first = Uuid::from_u128(11);
        let second = Uuid::from_u128(12);
        let source = Uuid::from_u128(10);
        let fake = FakeIndexPort::new(Ok(IndexQueryPage {
            items: vec![
                relation_item(source, second, SocialRelationKind::Follow),
                relation_item(source, first, SocialRelationKind::Follow),
            ],
            exact_count: None,
            has_more: false,
            next_cursor: None,
        }));
        let port = IndexSocialGraphPrivacyReadPort::new(fake.clone());

        let result = port
            .source_follows_targets(
                context(Uuid::from_u128(1)),
                SocialGraphFollowBatchRequest {
                    source_user_id: source,
                    target_user_ids: vec![second, first, second],
                },
            )
            .await
            .unwrap();

        assert_eq!(result.followed_target_user_ids, vec![first, second]);
        assert_eq!(
            fake.query().pagination,
            Pagination::Offset {
                limit: 2,
                offset: 0
            }
        );
    }

    #[tokio::test]
    async fn malformed_or_foreign_projected_relations_fail_closed() {
        let source = Uuid::from_u128(2);
        let target = Uuid::from_u128(3);
        let mut duplicate_field = relation_item(source, target, SocialRelationKind::Follow);
        duplicate_field.fields[2] = duplicate_field.fields[1].clone();
        for item in [
            relation_item(Uuid::from_u128(4), target, SocialRelationKind::Follow),
            relation_item(source, target, SocialRelationKind::Mute),
            duplicate_field,
        ] {
            let fake = FakeIndexPort::new(Ok(IndexQueryPage {
                items: vec![item],
                ..empty_page()
            }));
            let error = IndexSocialGraphPrivacyReadPort::new(fake)
                .source_follows_target(
                    context(Uuid::from_u128(1)),
                    SocialGraphPairRequest {
                        source_user_id: source,
                        target_user_id: target,
                    },
                )
                .await
                .unwrap_err();
            assert_eq!(error.kind, PortErrorKind::InvariantViolation);
        }

        let fake = FakeIndexPort::new(Ok(IndexQueryPage {
            items: vec![relation_item(target, source, SocialRelationKind::Block)],
            ..empty_page()
        }));
        assert!(
            IndexSocialGraphPrivacyReadPort::new(fake)
                .blocks_between(
                    context(Uuid::from_u128(1)),
                    SocialGraphPairRequest {
                        source_user_id: source,
                        target_user_id: target
                    }
                )
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn duplicate_batch_results_cannot_authorize() {
        let source = Uuid::from_u128(2);
        let target = Uuid::from_u128(3);
        let item = relation_item(source, target, SocialRelationKind::Follow);
        let fake = FakeIndexPort::new(Ok(IndexQueryPage {
            items: vec![item.clone(), item],
            ..empty_page()
        }));
        let error = IndexSocialGraphPrivacyReadPort::new(fake)
            .source_follows_targets(
                context(Uuid::from_u128(1)),
                SocialGraphFollowBatchRequest {
                    source_user_id: source,
                    target_user_ids: vec![target, Uuid::from_u128(4)],
                },
            )
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::InvariantViolation);
    }

    #[tokio::test]
    async fn missing_tenant_schema_is_retryable_and_does_not_authorize() {
        let fake = FakeIndexPort::new(Err(IndexQueryReadError::SchemaNotReady));
        let port = IndexSocialGraphPrivacyReadPort::new(fake);

        let error = port
            .source_mutes_target(
                context(Uuid::from_u128(1)),
                SocialGraphPairRequest {
                    source_user_id: Uuid::from_u128(2),
                    target_user_id: Uuid::from_u128(3),
                },
            )
            .await
            .expect_err("missing schema must fail closed");

        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert_eq!(error.code, "social_graph.index_privacy_unavailable");
        assert!(error.retryable);
    }

    #[tokio::test]
    async fn user_follow_reads_preserve_source_actor_authorization() {
        let fake = FakeIndexPort::new(Ok(empty_page()));
        let port = IndexSocialGraphPrivacyReadPort::new(fake);
        let tenant_id = Uuid::from_u128(1);
        let context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(Uuid::from_u128(9).to_string()),
            "und",
            "privacy-test-correlation",
        )
        .with_deadline(Duration::from_secs(1));

        let error = port
            .source_follows_target(
                context,
                SocialGraphPairRequest {
                    source_user_id: Uuid::from_u128(2),
                    target_user_id: Uuid::from_u128(3),
                },
            )
            .await
            .expect_err("user actor mismatch must remain forbidden");

        assert_eq!(error.kind, PortErrorKind::Forbidden);
        assert_eq!(error.code, "social_graph.source_actor_mismatch");
    }

    #[tokio::test]
    async fn nil_identifiers_and_invalid_actor_ids_fail_closed() {
        let fake = FakeIndexPort::new(Ok(empty_page()));
        let port = IndexSocialGraphPrivacyReadPort::new(fake);
        let valid_tenant = Uuid::from_u128(1);
        let valid_user = Uuid::from_u128(2);
        let other_user = Uuid::from_u128(3);

        let nil_tenant_error = port
            .blocks_between(
                context(Uuid::nil()),
                SocialGraphPairRequest {
                    source_user_id: valid_user,
                    target_user_id: other_user,
                },
            )
            .await
            .expect_err("nil tenant_id must fail validation");
        assert_eq!(nil_tenant_error.code, "social_graph.tenant_id_invalid");

        let nil_target_error = port
            .source_mutes_target(
                context(valid_tenant),
                SocialGraphPairRequest {
                    source_user_id: valid_user,
                    target_user_id: Uuid::nil(),
                },
            )
            .await
            .expect_err("nil target_user_id must fail validation");
        assert_eq!(nil_target_error.code, "social_graph.target_user_id_invalid");

        let invalid_actor_context = PortContext::new(
            valid_tenant.to_string(),
            PortActor::user("not-a-uuid"),
            "und",
            "privacy-test-correlation",
        )
        .with_deadline(Duration::from_secs(1));
        let invalid_actor_error = port
            .source_follows_target(
                invalid_actor_context,
                SocialGraphPairRequest {
                    source_user_id: valid_user,
                    target_user_id: other_user,
                },
            )
            .await
            .expect_err("invalid actor UUID must fail validation");
        assert_eq!(invalid_actor_error.code, "social_graph.actor_id_invalid");
    }
}
