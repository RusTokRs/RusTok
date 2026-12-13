use rustok_translation_targets::{
    FieldKey, TranslationDataClassification, TranslationFieldDescriptor, TranslationFieldSnapshot,
    TranslationStrategy, TranslationValueProfile, provider_support::field_hash,
};

use super::*;

pub(super) type BaselinePage = (Vec<(NameId, i64)>, Option<OpaqueCursor>);

impl ChannelTranslationTargetProvider {
    pub(super) async fn baseline(
        &self,
        db: &impl ConnectionTrait,
        tenant: Uuid,
        request: &ListTranslationResourcesRequest,
        source: Option<&TenantLocale>,
    ) -> Result<BaselinePage, PortError> {
        let after = request
            .cursor
            .as_ref()
            .map(|cursor| NameId::parse(cursor.as_str()))
            .transpose()?;
        let (after_kind, after_id) = after.map_or((0, Uuid::nil()), |id| (id.0 as i32, id.1));
        let mut entries = Vec::new();
        let limit = usize::from(request.limit);
        for kind in NameKind::ALL
            .into_iter()
            .filter(|kind| *kind as i32 >= after_kind)
        {
            let (owner, translations, fk) = kind.table();
            let sql = format!(
                "SELECT p.id, COALESCE((SELECT MAX(c.position) + 1
                   FROM channel_translation_changes c
                   WHERE c.tenant_id = p.tenant_id AND c.kind = $2 AND c.resource_id = p.id), 1) AS revision
                 FROM {owner} p
                 WHERE p.tenant_id = $1 AND ($2 > $3 OR p.id > $4)
                   AND (CAST($5 AS VARCHAR(32)) IS NULL OR EXISTS(
                      SELECT 1 FROM {translations} n WHERE n.tenant_id = p.tenant_id AND n.{fk} = p.id AND n.locale = $5
                   ))
                 ORDER BY p.id LIMIT $6"
            );
            let rows = db
                .query_all_raw(statement(
                    db,
                    &sql,
                    [
                        tenant.into(),
                        (kind as i32).into(),
                        after_kind.into(),
                        after_id.into(),
                        source.map(|locale| locale.as_str().to_owned()).into(),
                        ((limit + 1 - entries.len()) as i64).into(),
                    ],
                ))
                .await
                .map_err(database)?;
            for row in rows {
                entries.push((
                    NameId(kind, row.try_get("", "id").map_err(database)?),
                    row.try_get("", "revision").map_err(database)?,
                ));
            }
            if entries.len() > limit {
                break;
            }
        }
        let next = if entries.len() > limit {
            entries.pop();
            entries
                .last()
                .map(|(id, _)| OpaqueCursor::new(id.key()).map_err(invalid_contract))
                .transpose()?
        } else {
            None
        };
        Ok((entries, next))
    }

    pub(super) async fn snapshot(
        &self,
        db: &impl ConnectionTrait,
        tenant: Uuid,
        id: NameId,
        source: &TenantLocale,
        target: &TenantLocale,
    ) -> Result<TranslationResourceSnapshot, PortError> {
        let (owner, translations, fk) = id.0.table();
        let rows = db.query_all_raw(statement(db, &format!(
            "SELECT n.locale, n.name,
                COALESCE((SELECT MAX(position) + 1 FROM channel_translation_changes c
                    WHERE c.tenant_id = p.tenant_id AND c.kind = $3 AND c.resource_id = p.id), 1) AS resource_rev,
                COALESCE((SELECT MAX(position) + 1 FROM channel_translation_changes c
                    WHERE c.tenant_id = p.tenant_id AND c.kind = $3 AND c.resource_id = p.id AND c.locale = n.locale), 1) AS locale_rev
             FROM {owner} p JOIN {translations} n ON n.tenant_id = p.tenant_id AND n.{fk} = p.id
             WHERE p.tenant_id = $1 AND p.id = $2 AND n.locale <> 'und' ORDER BY n.locale"),
            [tenant.into(), id.1.into(), (id.0 as i32).into()],
        )).await.map_err(database)?;
        let mut exact_locales = Vec::with_capacity(rows.len());
        let mut src = None;
        let mut dst = None;
        for row in rows {
            let locale = row.try_get::<String>("", "locale").map_err(database)?;
            let locale = TenantLocale::new(locale).map_err(invalid_contract)?;
            if &locale == source {
                src = Some((
                    row.try_get::<String>("", "name").map_err(database)?,
                    row.try_get("", "locale_rev").map_err(database)?,
                    row.try_get("", "resource_rev").map_err(database)?,
                ));
            } else if &locale == target {
                dst = Some((
                    row.try_get::<String>("", "name").map_err(database)?,
                    row.try_get("", "locale_rev").map_err(database)?,
                ));
            }
            exact_locales.push(locale);
        }
        let (source_value, source_rev, resource_rev) = src.ok_or_else(no_source)?;
        let snapshot = TranslationResourceSnapshot {
            summary: TranslationResourceSummary {
                identity: id.identity()?,
                display_label: source_value.clone(),
                lifecycle: TranslationResourceLifecycle::Active,
                resource_revision: revision(resource_rev)?,
                exact_locales,
            },
            source_locale: source.clone(),
            target_locale: target.clone(),
            rendered_fallback_locale: None,
            source_revision: revision(source_rev)?,
            target_revision: dst.as_ref().map(|(_, rev)| revision(*rev)).transpose()?,
            fields: vec![TranslationFieldSnapshot {
                descriptor: TranslationFieldDescriptor {
                    key: FieldKey::new("name").map_err(invalid_contract)?,
                    profile: TranslationValueProfile::PlainText,
                    strategy: TranslationStrategy::ManualOnly,
                    classification: TranslationDataClassification::TenantPrivate,
                    required: true,
                    ai_export_allowed: false,
                    max_characters: Some(CHANNEL_NAME_MAX_CHARS as u32),
                    preserves_whitespace: false,
                },
                source_hash: field_hash(&source_value),
                source_value,
                exact_target_value: dst.map(|(value, _)| value),
                protected_tokens: vec![],
            }],
        };
        snapshot.validate().map_err(invalid_contract)?;
        Ok(snapshot)
    }
}
