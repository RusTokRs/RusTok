use rustok_index::{
    FieldPath, FilterExpr, IndexQuery, IndexQueryExecutionError, IndexQueryPort, IndexQueryScope,
    OrderDirection, OrderExpr, Pagination,
};
use rustok_index_ports::{FieldName, IndexValue, SchemaRef};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadError {
    #[error("offer query is not granted")]
    Denied,
    #[error("offer query is outside its input bounds")]
    Bounds,
    #[error(transparent)]
    Index(#[from] IndexQueryExecutionError),
}

#[derive(Debug)]
pub(crate) struct OfferPage {
    pub(crate) offers: Vec<(Uuid, i64)>,
    pub(crate) total: u64,
    pub(crate) next: Option<String>,
}

// Only the trusted host supplies the tenant grant and schema. This fixture
// publishes neither an arbitrary query nor a new production endpoint.
pub(crate) async fn dispatchable_offers(
    port: &dyn IndexQueryPort,
    grant: Option<Uuid>,
    schema: &SchemaRef,
    within_minutes: i64,
    first: u32,
    after: Option<String>,
) -> Result<OfferPage, ReadError> {
    let tenant_id = grant
        .filter(|tenant| !tenant.is_nil())
        .ok_or(ReadError::Denied)?;
    if !(0..=10_080).contains(&within_minutes)
        || !(1..=50).contains(&first)
        || after
            .as_ref()
            .is_some_and(|cursor| cursor.len() > 64 * 1024)
    {
        return Err(ReadError::Bounds);
    }
    let minutes = FieldPath::new(FieldName::new("dispatch_minutes").unwrap());
    let page = port
        .execute_query(IndexQuery {
            scope: IndexQueryScope {
                tenant_id,
                locale: None,
            },
            schema: schema.clone(),
            fields: vec![minutes.clone()],
            filter: Some(FilterExpr::Lte(
                minutes.clone(),
                IndexValue::Integer(within_minutes),
            )),
            order_by: vec![OrderExpr {
                field: minutes,
                direction: OrderDirection::Asc,
            }],
            pagination: Pagination::Cursor { first, after },
            include_exact_count: true,
        })
        .await?;
    Ok(OfferPage {
        offers: page
            .items
            .into_iter()
            .map(|item| {
                let [field] = item.fields.as_slice() else {
                    panic!("exactly one projected offer field")
                };
                let IndexValue::Integer(minutes) = field.value else {
                    panic!("integer dispatch minutes")
                };
                (item.entity_id, minutes)
            })
            .collect(),
        total: page.exact_count.expect("requested exact count"),
        next: page.next_cursor,
    })
}
