use rustok_graphql::{GraphqlRequest, execute_without_redirects_metadata, graphql_url};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::model::{Field, FieldDefinition, FieldValues, JournalPage, StockJournalBatch};

#[derive(Clone)]
pub struct Scope {
    pub token: String,
    pub tenant: String,
    pub locale: String,
}

impl Scope {
    async fn execute<T: serde::de::DeserializeOwned>(
        self,
        query: &str,
        variables: Value,
    ) -> Result<T, String> {
        execute_without_redirects_metadata(
            &graphql_url(),
            GraphqlRequest::new(query, Some(variables)),
            Some(self.token),
            Some(self.tenant),
            Some(self.locale),
        )
        .await
        .map_err(|error| error.to_string())
    }
}

pub async fn journal(
    scope: Scope,
    before: Option<String>,
    number: Option<String>,
    document_id: Option<String>,
) -> Result<JournalPage, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        accounting_journal: JournalPage,
    }
    let data: Data = scope.execute(
        "query DigitalKeyJournal($before:UUID,$number:String,$documentId:UUID) {
            accountingJournal(documentType:\"digital_key\", documentId:$documentId, beforeId:$before, transactionNumber:$number, limit:25) {
                entries { id transactionNumber documentId postedAt isStorno initiatedByUserId } nextBeforeId
            }
        }",
        json!({"before":before,"number":number,"documentId":document_id}),
    ).await?;
    Ok(data.accounting_journal)
}

pub async fn stock_journal_links(
    scope: Scope,
    receive_ids: Vec<String>,
    issue_ids: Vec<String>,
) -> Result<StockJournalBatch, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        accounting_digital_key_links: StockJournalBatch,
    }
    let data: Data = scope
        .execute(
            "query DigitalKeyStockJournalLinks($receiveIds:[UUID!]!,$issueIds:[UUID!]!) {
            accountingDigitalKeyLinks(receiveIds:$receiveIds,issueIds:$issueIds) {
                receives { documentId incomplete entries { id transactionNumber isStorno } }
                issues { documentId incomplete entries { id transactionNumber isStorno } }
            }
        }",
            json!({"receiveIds":receive_ids, "issueIds":issue_ids}),
        )
        .await?;
    Ok(data.accounting_digital_key_links)
}

pub async fn actor_name(scope: Scope, id: &str) -> Result<Option<String>, String> {
    #[derive(Deserialize)]
    struct User {
        id: String,
        name: Option<String>,
    }
    #[derive(Deserialize)]
    struct Data {
        user: Option<User>,
    }
    let data: Data = scope
        .execute(
            "query DigitalKeyActor($id: UUID!) { user(id: $id) { id name } }",
            json!({"id": id}),
        )
        .await?;
    Ok(data
        .user
        .filter(|user| user.id == id)
        .and_then(|user| user.name)
        .and_then(|name| rustok_ui_core::normalize_ui_text(&name)))
}

pub async fn fields(scope: Scope) -> Result<Vec<Field>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        field_definitions: Vec<Field>,
    }
    let mut fields = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let data: Data = scope.clone().execute(
            r#"query DigitalKeyFields($offset:Int!) {
                fieldDefinitions(entityType:"accounting.document", pagination:{limit:100, offset:$offset}) {
                    fieldKey fieldType label isActive isLocalized isRequired
                }
            }"#,
            json!({"offset":fields.len()}),
        ).await?;
        let complete = data.field_definitions.len() < 100;
        for field in data.field_definitions {
            if !seen.insert(field.field_key.clone()) {
                return Err("Inconsistent Flex page".into());
            }
            fields.push(field);
        }
        if complete {
            return Ok(fields);
        }
    }
}

pub async fn values(scope: Scope, id: &str) -> Result<(FieldValues, Option<String>), String> {
    #[derive(Deserialize)]
    struct Values {
        values: Option<FieldValues>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        attached_values: Values,
        accounting_document_annotation_editor: Option<String>,
    }
    let vars = json!({"id":id, "locale":scope.locale});
    let data: Data = scope.execute(
        "query DigitalKeyValues($id:UUID!,$locale:String!) {
            attachedValues(entityType:\"accounting.document\", entityId:$id, preferredLocale:$locale) { values }
            accountingDocumentAnnotationEditor(journalId:$id)
        }", vars,
    ).await?;
    Ok((
        data.attached_values.values.unwrap_or_default(),
        data.accounting_document_annotation_editor,
    ))
}

pub async fn add_field(scope: Scope, definition: FieldDefinition) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Created {
        id: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        create_field_definition: Created,
    }
    let label = json!({scope.locale.clone(): definition.label});
    let data: Data = scope
        .execute(
            "mutation DigitalKeyFieldCreate($input:CreateFieldDefinitionInput!) {
            createFieldDefinition(input:$input) { id }
        }",
            json!({"input":{
                "entityType":"accounting.document",
                "idempotencyKey":format!("flex.definition.create:accounting.document:{}", definition.key.trim()),
                "fieldKey":definition.key.trim(),
                "fieldType":definition.kind, "isLocalized":definition.localized, "label":label,"isRequired":definition.required
            }}),
        )
        .await?;
    if data.create_field_definition.id.is_empty() {
        return Err("Missing Flex field confirmation".into());
    }
    Ok(())
}

pub async fn write_values(
    scope: Scope,
    id: &str,
    patch: FieldValues,
) -> Result<FieldValues, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Values {
        entity_id: String,
        values: Option<FieldValues>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Data {
        update_attached_values: Values,
    }
    let input = json!({"entityType":"accounting.document","entityId":id,"locale":scope.locale, "values":patch});
    let data: Data = scope
        .execute(
            "mutation DigitalKeyValuesUpdate($input:UpdateAttachedValuesInput!) {
            updateAttachedValues(input:$input) { entityId values }
        }",
            json!({"input":input}),
        )
        .await?;
    if data.update_attached_values.entity_id != id {
        return Err("Wrong Accounting document in the Flex response".into());
    }
    Ok(data.update_attached_values.values.unwrap_or_default())
}
