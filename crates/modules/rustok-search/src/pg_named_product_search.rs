//! Internal named Product ranking. Never used by ordinary Search serving.
use super::*;
use crate::{
    SearchProjectionDocument,
    product_channel_projection::{
        MAX_PRODUCT_CHANNEL_REFRESH_BATCH, ProductChannelPageFuture, ProductChannelProjectionScope,
        read_managed_slug, validate_scope,
    },
};
use serde::{
    Deserializer,
    de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Number, Value as Json};
use std::borrow::Cow;
use uuid::Uuid;

/// Independent caps for the entire internal request, not pagination cutoffs.
/// The individual owner and quote reads retain their smaller limits.
pub const MAX_NAMED_PRODUCT_SEARCH_CANDIDATES: usize = 512;
const MAX_EXTENDED_NAMED_PRODUCT_SEARCH_CANDIDATES: usize = 1024;
pub const MAX_NAMED_PRODUCT_SEARCH_VARIANTS: usize = 4096;

/// Why the internal exact query did not produce a complete result. Transport
/// adapters must not translate these failures into empty pages or facets.
#[derive(Debug)]
pub enum NamedProductSearchError {
    ProductBudgetExceeded,
    SkuBudgetExceeded,
    DeadlineExceeded,
    ProjectionNotCurrent,
    Other(Error),
}

impl From<Error> for NamedProductSearchError {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}

impl std::fmt::Display for NamedProductSearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ProductBudgetExceeded => {
                f.write_str("Named Product Search complete scope exceeds the read budget")
            }
            Self::SkuBudgetExceeded => {
                f.write_str("Named Product Search exceeds the SKU read budget")
            }
            Self::DeadlineExceeded => f.write_str("Named Product Search read deadline exceeded"),
            Self::ProjectionNotCurrent => {
                f.write_str("Named Product Search projection needs a current rebuild or refresh")
            }
            Self::Other(error) => std::fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for NamedProductSearchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error),
            _ => None,
        }
    }
}

type NamedResult<T> = std::result::Result<T, NamedProductSearchError>;

pub struct NamedProductSearchInput {
    pub query: SearchQuery,
    pub candidates: NamedProductSearchCandidates,
    pub axis_pairs: Vec<(Uuid, Uuid)>,
    pub facet_axes: Vec<Uuid>,
}

pub enum NamedProductSearchCandidates {
    /// Exact only for these host-admitted IDs; never a catalog total.
    Cohort(Vec<Uuid>),
    /// Requires the host to authorize this entire Channel/locale scope. Owner
    /// pages must enumerate only Products currently visible in that scope.
    CompleteScope,
    /// Larger exact scope selected explicitly by trusted internal composition.
    /// Keeps the same authorization, freshness, SKU budget and deadline.
    ExtendedCompleteScope,
}

pub struct NamedProductSearchAdmission {
    pub axes: ProductAxisReadAdmission,
    /// Exact current documents from the owners in this read snapshot. The
    /// index must agree, including prices and stock independent of Product revisions.
    pub documents: BTreeMap<Uuid, SearchProjectionDocument>,
    /// None means no SKU commerce filter. Some (including empty) is an
    /// exhaustive predicate result for the admitted Products.
    pub eligible_skus: Option<BTreeMap<Uuid, BTreeSet<Uuid>>>,
}

impl PgSearchEngine {
    pub async fn search_admitted_named_products<F, P>(
        &self,
        scope: &ProductChannelProjectionScope,
        mut input: NamedProductSearchInput,
        mut page: P,
        mut admit: F,
    ) -> NamedResult<SearchResult>
    where
        P: for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx>,
        F: for<'tx> FnMut(
            &'tx DatabaseTransaction,
            &'tx ProductAxisReadScope,
        ) -> Pin<
            Box<dyn Future<Output = NamedResult<NamedProductSearchAdmission>> + Send + 'tx>,
        >,
    {
        validate_scope(&self.db, scope)?;
        let mut axes = ProductAxisFilter::new(&input.axis_pairs)?;
        if input.query.tenant_id != Some(scope.tenant_id)
            || input.query.locale.as_deref() != Some(scope.locale.as_str())
            || input.query.channel_id != Some(scope.channel_id)
            || !input.query.published_only
            || input.query.query.trim().is_empty()
            || input.facet_axes.len() > MAX_PRODUCT_AXIS_FACETS
            || input.facet_axes.iter().any(Uuid::is_nil)
        {
            return Err(Error::Validation("Invalid named Product ranked query".into()).into());
        }
        if let NamedProductSearchCandidates::Cohort(products) = &mut input.candidates {
            if products.len() > MAX_PRODUCT_CHANNEL_REFRESH_BATCH
                || products.iter().any(Uuid::is_nil)
            {
                return Err(Error::Validation("Invalid named Product cohort".into()).into());
            }
            products.sort_unstable();
            if products.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(Error::Validation("Repeated named Product identity".into()).into());
            }
        }
        let started_at = std::time::Instant::now();
        let profile = tracing::enabled!(target: "rustok_search::named_product_profile", tracing::Level::DEBUG);
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
            .map_err(Error::Database)?;
        let complete_scope = !matches!(&input.candidates, NamedProductSearchCandidates::Cohort(_));
        let products = match input.candidates {
            NamedProductSearchCandidates::Cohort(products) => products,
            NamedProductSearchCandidates::CompleteScope => {
                complete_owner_candidates(&tx, &mut page, MAX_NAMED_PRODUCT_SEARCH_CANDIDATES)
                    .await?
            }
            NamedProductSearchCandidates::ExtendedCompleteScope => {
                complete_owner_candidates(
                    &tx,
                    &mut page,
                    MAX_EXTENDED_NAMED_PRODUCT_SEARCH_CANDIDATES,
                )
                .await?
            }
        };
        let enumerate_us = profile.then(|| started_at.elapsed().as_micros() as u64);
        let mut owner_us = 0;
        let mut freshness_us = 0;
        let mut copy_profile = CopyVerificationProfile::default();
        let mut read_scope = ProductAxisReadScope {
            tenant_id: scope.tenant_id,
            locale: scope.locale.clone(),
            products: Vec::new(),
        };
        let mut all_axes: Option<ProductAxisReadAdmission> = None;
        let mut all_skus = None;
        let mut variants = 0;
        // An empty corpus still checks Channel, enrollment, dictionary and quote scope.
        let batches = products
            .chunks(MAX_PRODUCT_AXIS_READ_PRODUCTS)
            .chain(products.is_empty().then_some(products.as_slice()));
        for batch in batches {
            read_scope.products.clear();
            read_scope.products.extend_from_slice(batch);
            let owner_started = profile.then(std::time::Instant::now);
            let NamedProductSearchAdmission {
                axes: batch_axes,
                documents,
                eligible_skus,
            } = admit(&tx, &read_scope).await?;
            if let Some(started) = owner_started {
                owner_us += started.elapsed().as_micros() as u64;
            }
            let freshness_started = profile.then(std::time::Instant::now);
            validate_batch(
                batch,
                &batch_axes,
                &documents,
                eligible_skus.as_ref(),
                complete_scope,
            )?;
            if all_axes.is_none()
                && read_managed_slug(&tx, scope).await?.as_deref()
                    != Some(scope.channel_slug.as_str())
            {
                return Err(stale_named_products());
            }
            variants += batch_axes
                .products
                .values()
                .map(|entry| entry.variants.len())
                .sum::<usize>();
            if variants > MAX_NAMED_PRODUCT_SEARCH_VARIANTS {
                return Err(NamedProductSearchError::SkuBudgetExceeded);
            }
            ensure_current(&tx, scope, documents, profile.then_some(&mut copy_profile)).await?;
            if let Some(started) = freshness_started {
                freshness_us += started.elapsed().as_micros() as u64;
            }
            // Keep only eligibility and policy for ranking, not a second full document corpus.
            if let Some(current) = &mut all_axes {
                merge_admission(current, batch_axes, &mut all_skus, eligible_skus)?;
            } else {
                all_axes = Some(batch_axes);
                all_skus = eligible_skus;
            }
        }
        let admission = all_axes.ok_or_else(invalid_batch)?;
        let ids: Vec<_> = admission.products.keys().copied().collect();
        let mut named = serde_json::json!({
            "channel_id": scope.channel_id,
            "slug": scope.channel_slug,
            "products": ids,
        });
        if let Some(skus) = all_skus {
            named["skus"] =
                serde_json::to_value(skus).map_err(|err| Error::Internal(err.to_string()))?;
        }
        axes.set_admission(input.facet_axes.into_iter().collect(), admission)?;
        // Admission checked live publication; the private copies must not use
        // the neutral table's is_public flag as their authority.
        input.query.published_only = false;
        let request = RankedSearchRequest {
            tenant_id: scope.tenant_id,
            locale: &scope.locale,
            trimmed_query: input.query.query.trim(),
            query: &input.query,
            storefront_channel: None,
            audience_scope: None,
            product_axes: Some(&axes),
            named: Some(&named),
            offset: i64::try_from(input.query.offset).map_err(|_| {
                Error::Validation("Search offset exceeds the supported range".into())
            })?,
            limit: input.query.limit.clamp(1, 50) as i64,
        };
        let ranked_started = profile.then(std::time::Instant::now);
        let mut result = run_fts_search(&tx, &request).await?;
        if result.total == 0
            && !result
                .facets
                .iter()
                .any(|group| group.name.starts_with("axis:"))
            && should_run_typo_fallback(request.trimmed_query)
        {
            result = run_typo_tolerant_search(&tx, &request).await?;
        }
        let ranked_us = ranked_started.map(|started| started.elapsed().as_micros() as u64);
        tx.commit().await.map_err(Error::Database)?;
        let elapsed = started_at.elapsed();
        result.took_ms = elapsed.as_millis() as u64;
        if let (Some(enumerate_us), Some(ranked_us)) = (enumerate_us, ranked_us) {
            tracing::debug!(target: "rustok_search::named_product_profile",
                enumerate_us, owner_us, freshness_us, ranked_us,
                copy_fetch_us = copy_profile.fetch_us,
                copy_compare_us = copy_profile.compare_us,
                copy_decode_us = copy_profile.decode_us,
                copy_current_json_us = copy_profile.current_json_us,
                copy_equality_us = copy_profile.equality_us,
                copy_drop_us = copy_profile.drop_us,
                copy_full_decodes = copy_profile.full_decodes,
                search_total_us = elapsed.as_micros() as u64,
                "Named Product Search request");
        }
        Ok(result)
    }
}

type SkuEligibility = BTreeMap<Uuid, BTreeSet<Uuid>>;

fn invalid_batch() -> Error {
    Error::Internal("Invalid named Product ranked admission".into())
}

fn validate_batch(
    batch: &[Uuid],
    axes: &ProductAxisReadAdmission,
    documents: &BTreeMap<Uuid, SearchProjectionDocument>,
    eligible: Option<&SkuEligibility>,
    complete_scope: bool,
) -> Result<()> {
    // A complete page is already visibility-filtered by Product. Losing an
    // owner witness here would silently lose counts. Cohorts may still include
    // requested IDs the owner does not admit.
    let covers_batch = if complete_scope {
        documents.keys().eq(batch)
    } else {
        documents.keys().all(|id| batch.binary_search(id).is_ok())
    };
    if !covers_batch
        || !axes.products.keys().eq(documents.keys())
        || eligible.is_some_and(|eligible| {
            !eligible.keys().eq(axes.products.keys())
                || eligible.iter().any(|(id, skus)| {
                    !skus
                        .iter()
                        .all(|sku| axes.products[id].variants.contains_key(sku))
                })
        })
    {
        return Err(invalid_batch());
    }
    Ok(())
}

fn merge_admission(
    current: &mut ProductAxisReadAdmission,
    mut batch: ProductAxisReadAdmission,
    all_skus: &mut Option<SkuEligibility>,
    batch_skus: Option<SkuEligibility>,
) -> Result<()> {
    // Category and option policy applies to the request, not the page. Each
    // owner read must prove the same policy in the shared snapshot.
    if current.categories != batch.categories
        || !current
            .facets
            .iter()
            .map(|(id, facts)| (id, &facts.categories, &facts.options))
            .eq(batch
                .facets
                .iter()
                .map(|(id, facts)| (id, &facts.categories, &facts.options)))
    {
        return Err(invalid_batch());
    }
    current.products.append(&mut batch.products);
    match (all_skus, batch_skus) {
        (Some(all), Some(mut page)) => all.append(&mut page),
        (None, None) => {}
        _ => return Err(invalid_batch()),
    }
    Ok(())
}

/// Enumerate exact visible candidates from Product, not the Search copies,
/// so that other channels do not spend this scope's budget and missing
/// copies cannot shrink the corpus. Ranking still runs once over the union.
async fn complete_owner_candidates<P>(
    tx: &DatabaseTransaction,
    page: &mut P,
    candidate_limit: usize,
) -> NamedResult<Vec<Uuid>>
where
    P: for<'tx> FnMut(&'tx DatabaseTransaction, Option<Uuid>) -> ProductChannelPageFuture<'tx>,
{
    let mut products = Vec::new();
    loop {
        let after = products.last().copied();
        let ids = page(tx, after).await?;
        if ids.is_empty() {
            return Ok(products);
        }
        if ids.len() > MAX_PRODUCT_AXIS_READ_PRODUCTS
            || ids.iter().any(Uuid::is_nil)
            || ids.windows(2).any(|pair| pair[0] >= pair[1])
            || after.is_some_and(|cursor| cursor >= ids[0])
        {
            return Err(
                Error::External("Named Product Search owner page did not advance".into()).into(),
            );
        }
        if products.len() + ids.len() > candidate_limit {
            return Err(NamedProductSearchError::ProductBudgetExceeded);
        }
        products.extend(ids);
    }
}

fn stale_named_products() -> NamedProductSearchError {
    NamedProductSearchError::ProjectionNotCurrent
}

#[derive(Default)]
struct CopyVerificationProfile {
    fetch_us: u64,
    compare_us: u64,
    decode_us: u64,
    current_json_us: u64,
    equality_us: u64,
    drop_us: u64,
    full_decodes: u64,
}

// Do not read the clock (or emit anything) unless this request is profiled.
fn measure_copy_stage<T>(elapsed: Option<&mut u64>, stage: impl FnOnce() -> T) -> T {
    match elapsed {
        Some(elapsed) => {
            let started = std::time::Instant::now();
            let result = stage();
            *elapsed += started.elapsed().as_micros() as u64;
            result
        }
        None => stage(),
    }
}

async fn ensure_current(
    tx: &DatabaseTransaction,
    scope: &ProductChannelProjectionScope,
    mut docs: BTreeMap<Uuid, SearchProjectionDocument>,
    mut profile: Option<&mut CopyVerificationProfile>,
) -> NamedResult<()> {
    let fetch_started = profile.is_some().then(std::time::Instant::now);
    let ids: Vec<_> = docs.keys().copied().collect();
    let rows = tx
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT product_id, document::text AS document_text FROM search_product_channel_documents
         WHERE tenant_id = $1 AND channel_id = $2 AND locale = $3 AND channel_slug = $4
           AND product_id IN (SELECT value::uuid FROM jsonb_array_elements_text($5::jsonb))",
            [
                scope.tenant_id.into(),
                scope.channel_id.into(),
                scope.locale.clone().into(),
                scope.channel_slug.clone().into(),
                serde_json::json!(ids).into(),
            ],
        ))
        .await
        .map_err(Error::Database)?;
    let fetch_us = fetch_started.map(|started| started.elapsed().as_micros() as u64);
    let compare_started = profile.is_some().then(std::time::Instant::now);
    if rows.len() != docs.len() {
        return Err(stale_named_products());
    }
    for row in rows {
        let id: Uuid = row.try_get("", "product_id").map_err(Error::Database)?;
        let current = docs.remove(&id).ok_or_else(stale_named_products)?;
        if current.is_public
            || current.document_id != id
            || current.tenant_id != scope.tenant_id
            || current.locale != scope.locale
            || current.document_key
                != rustok_search_ports::product_channel_document_key(
                    scope.tenant_id,
                    id,
                    scope.channel_id,
                    &scope.locale,
                )
        {
            return Err(stale_named_products());
        }
        let text: String =
            measure_copy_stage(profile.as_deref_mut().map(|p| &mut p.decode_us), || {
                row.try_get("", "document_text").map_err(Error::Database)
            })?;
        let current = measure_copy_stage(
            profile.as_deref_mut().map(|p| &mut p.current_json_us),
            || into_copy_json(current),
        )?;
        let (matches, used_full_decode) =
            measure_copy_stage(profile.as_deref_mut().map(|p| &mut p.equality_us), || {
                if proves_copy_equality(&text, &current) {
                    return Ok((true, false));
                }
                // Use the original Value semantics for anything the streaming
                // check cannot prove, including uncommon serde representations.
                let indexed: Json = serde_json::from_str(&text).map_err(|_| {
                    Error::Database(sea_orm::DbErr::Json(
                        "Invalid stored named Product Search JSON".into(),
                    ))
                })?;
                Ok::<_, Error>((indexed == current, true))
            })?;
        measure_copy_stage(profile.as_deref_mut().map(|p| &mut p.drop_us), || {
            drop((text, current));
        });
        if let Some(profile) = profile.as_deref_mut() {
            profile.full_decodes += u64::from(used_full_decode);
        }
        if !matches {
            return Err(stale_named_products());
        }
    }
    if let (Some(profile), Some(fetch_us), Some(started)) = (profile, fetch_us, compare_started) {
        profile.fetch_us += fetch_us;
        profile.compare_us += started.elapsed().as_micros() as u64;
    }
    Ok(())
}

// Prove equality while walking the PostgreSQL JSONB text, without materializing
// a second tree. False means unproven, not necessarily unequal.
fn proves_copy_equality(text: &str, current: &Json) -> bool {
    let mut parser = serde_json::Deserializer::from_str(text);
    CopyProof(current).deserialize(&mut parser).is_ok() && parser.end().is_ok()
}

struct CopyProof<'a>(&'a Json);

impl<'de> DeserializeSeed<'de> for CopyProof<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, parser: D) -> std::result::Result<(), D::Error> {
        parser.deserialize_any(self)
    }
}

#[derive(serde::Deserialize)]
struct CopyKey<'a>(#[serde(borrow)] Cow<'a, str>);

fn require_copy_match<E: de::Error>(matches: bool) -> std::result::Result<(), E> {
    if matches {
        Ok(())
    } else {
        Err(E::custom("Named Product JSON equality not proved"))
    }
}

impl<'de> Visitor<'de> for CopyProof<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the current named Product document value")
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<(), E> {
        require_copy_match(self.0.is_null())
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> std::result::Result<(), E> {
        require_copy_match(self.0.as_bool() == Some(value))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<(), E> {
        require_copy_match(self.0.as_str() == Some(value))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<(), E> {
        require_copy_match(self.0.as_number() == Some(&Number::from(value)))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<(), E> {
        require_copy_match(self.0.as_number() == Some(&Number::from(value)))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> std::result::Result<(), E> {
        require_copy_match(
            Number::from_f64(value)
                .as_ref()
                .is_some_and(|n| self.0.as_number() == Some(n)),
        )
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
        let Some(expected) = self.0.as_array() else {
            return require_copy_match(false);
        };
        for value in expected {
            require_copy_match(seq.next_element_seed(CopyProof(value))?.is_some())?;
        }
        require_copy_match(seq.next_element::<de::IgnoredAny>()?.is_none())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
        let Some(expected) = self.0.as_object() else {
            return require_copy_match(false);
        };
        let mut previous: Option<Cow<'de, str>> = None;
        let mut count = 0;
        while let Some(CopyKey(key)) = map.next_key()? {
            // PostgreSQL JSONB emits keys ordered by byte length then bytes.
            // Check the order, rather than trusting it, to prove uniqueness
            // without allocating a set. If ordering changes, use the Value path.
            require_copy_match(
                !key.starts_with("$serde_json::private::")
                    && previous.as_ref().is_none_or(|prev| {
                        (prev.len(), prev.as_bytes()) < (key.len(), key.as_bytes())
                    }),
            )?;
            let value = expected
                .get(key.as_ref())
                .ok_or_else(|| de::Error::custom("Named Product JSON equality not proved"))?;
            map.next_value_seed(CopyProof(value))?;
            previous = Some(key);
            count += 1;
        }
        require_copy_match(count == expected.len())
    }
}

fn into_copy_json(mut doc: SearchProjectionDocument) -> Result<serde_json::Value> {
    // Both trees are already JSON. Move rather than reserialize their nodes;
    // the canonical serializer still produces every other field of the copy.
    let payload = doc.payload.take();
    let facets = doc.facets.take();
    let mut value = serde_json::to_value(doc).map_err(|err| Error::Internal(err.to_string()))?;
    value["payload"] = payload;
    value["facets"] = facets;
    Ok(value)
}

pub(super) fn with_named_source(ranked: &str) -> String {
    // The existing text and paging engine consumes the same row shape. Only
    // this bounded private source builds its vector at read time.
    const SOURCE: &str = r#"WITH scoped_documents AS (
        SELECT copy.tenant_id, copy.product_id AS document_id, copy.locale, facts.*,
            setweight(to_tsvector('simple', COALESCE(facts.title, '')), 'A') ||
            setweight(to_tsvector('simple', COALESCE(facts.subtitle, '')), 'B') ||
            setweight(to_tsvector('simple', COALESCE(facts.keywords_text, '')), 'B') ||
            setweight(to_tsvector('simple', COALESCE(facts.body, '')), 'C') AS search_vector
        FROM search_product_channel_documents copy
        CROSS JOIN LATERAL jsonb_to_record(copy.document) AS facts(
            document_key text, entity_type text, source_module text, status text,
            title text, subtitle text, slug text, handle text, body text, keywords_text text,
            is_public boolean, payload jsonb, facets jsonb, published_at timestamptz, updated_at timestamptz
        )
        WHERE copy.tenant_id = $1 AND copy.locale = $2
          AND copy.channel_id = ($4::jsonb ->> 'channel_id')::uuid
          AND copy.channel_slug = $4::jsonb ->> 'slug'
          AND copy.product_id IN (
              SELECT value::uuid FROM jsonb_array_elements_text($4::jsonb -> 'products')
          )
    ),"#;
    ranked
        .replace("search_documents", "scoped_documents")
        .replacen("WITH", SOURCE, 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn complete_scope_cannot_lose_an_enumerated_owner_witness() {
        let batch = [Uuid::from_u128(1)];
        let axes = ProductAxisReadAdmission::default();
        let documents = BTreeMap::new();
        assert!(validate_batch(&batch, &axes, &documents, None, true).is_err());
        assert!(validate_batch(&batch, &axes, &documents, None, false).is_ok());
        assert!(validate_batch(&[], &axes, &documents, None, true).is_ok());
    }

    #[test]
    fn streaming_copy_proof_checks_every_node_without_loose_numeric_equality() {
        let text =
            r#"{"z":null,"aa":[true,-2,18446744073709551615,"été\n"],"nested":{"a":0,"b":false}}"#;
        let expected: Json = serde_json::from_str(text).unwrap();
        assert!(proves_copy_equality(text, &expected));
        for wrong in [
            text.replace("null", "false"),
            text.replace("-2", "-2.0"),
            text.replace("18446744073709551615", "18446744073709551614"),
            text.replace("été", "ete"),
            text.replace("true,-2", "-2,true"),
            text.replace("true,-2", "true"),
            text.replace("true,-2", "false,true,-2"),
            text.replace(r#","b":false"#, ""),
            text.replace(r#""b":false"#, r#""a":0"#),
            text.replace(r#""b":false"#, r#""c":false"#),
            format!("{text} null"),
        ] {
            assert!(!proves_copy_equality(&wrong, &expected), "{wrong}");
        }
    }

    #[test]
    fn streaming_proof_defers_ambiguous_objects_to_canonical_value_parsing() {
        let text = r#"{"bb":2,"a":1}"#;
        let expected = json!({"a":1, "bb":2});
        assert!(!proves_copy_equality(text, &expected));
        assert_eq!(serde_json::from_str::<Json>(text).unwrap(), expected);

        // serde_json interprets these reserved keys specially in some builds.
        for key in [
            "$serde_json::private::Number",
            "$serde_json::private::RawValue",
        ] {
            let expected = json!({(key): "123"});
            assert!(!proves_copy_equality(&expected.to_string(), &expected));
        }
    }

    #[test]
    fn moving_json_trees_preserves_the_full_projection_wire_value() {
        let template = json!({
            "document_key": "test", "tenant_id": Uuid::nil(), "document_id": Uuid::nil(),
            "source_module": "commerce", "entity_type": "product", "locale": "fr",
            "status": "active", "is_public": false, "title": "Été", "subtitle": null,
            "slug": "ete", "handle": null, "body": "", "keywords_text": "",
            "payload": null, "facets": null, "published_at": null,
            "created_at": "2026-12-16T00:00:00Z", "updated_at": "2026-12-16T01:00:00Z"
        });
        let mut doc: SearchProjectionDocument = serde_json::from_value(template).unwrap();
        for (payload, facets) in [
            (json!(null), json!({})),
            (
                json!({"variants": [{"amount": "3.50", "stock": u64::MAX}], "number": 1.0}),
                json!({"attribute": [{"count": 1, "label": "Été"}, null]}),
            ),
        ] {
            doc.payload = payload;
            doc.facets = facets;
            assert_eq!(
                into_copy_json(doc.clone()).unwrap(),
                serde_json::to_value(&doc).unwrap()
            );
        }
    }
}
