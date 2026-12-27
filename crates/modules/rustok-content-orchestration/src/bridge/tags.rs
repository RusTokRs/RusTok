use std::collections::HashMap;

use rustok_api::StorageScope;
use rustok_content::ContentResult;
use rustok_forum::TopicService;
use rustok_taxonomy::{TaxonomyOwnerReader, TaxonomyService, TaxonomyTermKind};
use sea_orm::DatabaseTransaction;
use uuid::Uuid;

use crate::bridge::helpers::{normalize_locale, taxonomy_error_to_content_error};
use crate::errors::forum_error_to_content_error;

pub(crate) async fn load_forum_tag_names_for_topic_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
    locale: &str,
    fallback_locale: Option<&str>,
) -> ContentResult<Vec<String>> {
    let term_ids = TopicService::load_conversion_tag_terms_in_tx(txn, storage, topic_id)
        .await
        .map_err(forum_error_to_content_error)?;
    if term_ids.is_empty() {
        return Ok(Vec::new());
    }

    let terms = TaxonomyOwnerReader::load_terms_by_ids_in_tx(
        txn,
        storage.for_adapter(),
        TaxonomyTermKind::Tag,
        &term_ids,
        locale,
        fallback_locale,
    )
    .await
    .map_err(taxonomy_error_to_content_error)?;
    let terms_by_id = terms
        .into_iter()
        .map(|term| (term.id, term))
        .collect::<HashMap<_, _>>();

    Ok(term_ids
        .into_iter()
        .filter_map(|term_id| terms_by_id.get(&term_id).map(|term| term.name.clone()))
        .collect())
}

pub(crate) async fn sync_forum_tags_for_topic_in_tx(
    taxonomy: &TaxonomyService,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    topic_id: Uuid,
    tag_names: &[String],
    locale: &str,
) -> ContentResult<()> {
    let locale = normalize_locale(locale)?;
    let mut names = tag_names
        .iter()
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();

    let term_ids = taxonomy
        .ensure_terms_for_module_in_tx(
            txn,
            storage.for_adapter(),
            TaxonomyTermKind::Tag,
            "forum",
            &locale,
            &names,
        )
        .await
        .map_err(taxonomy_error_to_content_error)?;

    TopicService::initialize_conversion_tag_terms_in_tx(txn, storage, topic_id, term_ids)
        .await
        .map_err(forum_error_to_content_error)
}
