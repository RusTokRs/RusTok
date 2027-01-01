use rustok_core::{SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, ForumCategoryVisibility, ForumCategoryVisibilityPolicyService, ForumError,
    SetForumCategoryVisibilityPolicyInput, UpdateCategoryTopicPolicyInput,
    entities::{forum_category, forum_category_policy, forum_topic},
    state_machine::TopicStatus,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, DatabaseConnection, EntityTrait, IntoActiveModel,
    TransactionTrait,
};
use uuid::Uuid;

use super::{TestResult, test_error};

pub async fn exercise_category_topic_policy(db: &DatabaseConnection) -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    let foreign_tenant_id = Uuid::new_v4();

    let service = CategoryService::new(db.clone());
    let security = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let category_id = seed_category(db, tenant_id).await?;

    let default_policy = service
        .topic_policy(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category_id,
            security.clone(),
        )
        .await?;
    assert!(default_policy.allows_topics);

    let disabled = service
        .set_topic_policy(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category_id,
            security.clone(),
            UpdateCategoryTopicPolicyInput {
                allows_topics: false,
            },
        )
        .await?;
    assert!(!disabled.allows_topics);

    let blocked = insert_topic(db, tenant_id, category_id).await;
    let error = blocked.expect_err("disabled category accepted a topic insert");
    let error_message = format!("{error:?}");
    if !error_message.contains("does not allow topic creation")
        && !error.to_string().contains("does not allow topic creation")
    {
        return Err(test_error(format!(
            "unexpected category topic policy error: {error_message}"
        )));
    }

    match service
        .set_topic_policy(
            rustok_api::StorageScope::try_from(foreign_tenant_id).expect("fixture storage"),
            category_id,
            security.clone(),
            UpdateCategoryTopicPolicyInput {
                allows_topics: true,
            },
        )
        .await
    {
        Err(ForumError::CategoryNotFound(id)) if id == category_id => {}
        Err(error) => {
            return Err(test_error(format!(
                "expected tenant-scoped category not found, got {error}"
            )));
        }
        Ok(_) => return Err(test_error("foreign tenant updated category topic policy")),
    }

    service
        .set_topic_policy(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category_id,
            security,
            UpdateCategoryTopicPolicyInput {
                allows_topics: true,
            },
        )
        .await?;
    insert_topic(db, tenant_id, category_id).await?;
    exercise_visibility_replay(db).await?;

    Ok(())
}

pub async fn seed_category(db: &DatabaseConnection, tenant_id: Uuid) -> TestResult<Uuid> {
    // This policy is entirely Forum-owned; exercise its table and triggers
    // without requiring a Taxonomy adapter or Search publisher.
    let id = Uuid::new_v4();
    let now = chrono::Utc::now().fixed_offset();
    let category_tx = db.begin().await?;
    rustok_api::StorageScope::try_from(tenant_id)?
        .insert_on::<forum_category::Entity>(
            &category_tx,
            [forum_category::Model {
                id: id,
                moderated: false,
                topic_count: 0,
                reply_count: 0,
                created_at: now,
                updated_at: now,
            }],
        )
        .await?;
    category_tx.commit().await?;
    Ok(id)
}

async fn insert_topic(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    category_id: Uuid,
) -> Result<forum_topic::Model, sea_orm::DbErr> {
    let now = chrono::Utc::now().fixed_offset();
    forum_topic::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        category_id: Set(category_id),
        author_id: Set(None),
        status: Set(TopicStatus::Open),
        metadata: Set(serde_json::json!({})),
        is_pinned: Set(false),
        is_locked: Set(false),
        reply_count: Set(0),
        created_at: Set(now),
        updated_at: Set(now),
        last_reply_at: Set(None),
    }
    .insert(db)
    .await
}

async fn exercise_visibility_replay(db: &DatabaseConnection) -> TestResult<()> {
    let tenant = Uuid::new_v4();
    let category = seed_category(db, tenant).await?;
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
    // A real visibility change on PostgreSQL requires an event publisher.
    // An exact replay must not attempt publication.
    let visibility = ForumCategoryVisibilityPolicyService::new(db.clone());
    let public = SetForumCategoryVisibilityPolicyInput {
        visibility: ForumCategoryVisibility::Public,
    };
    let implicit = visibility
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category,
            admin.clone(),
            public.clone(),
        )
        .await?;
    assert_eq!(implicit.configured_visibility, None);
    assert!(
        forum_category_policy::Entity::find_by_id(category)
            .one(db)
            .await?
            .is_none()
    );

    CategoryService::new(db.clone())
        .set_topic_policy(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category,
            admin.clone(),
            UpdateCategoryTopicPolicyInput {
                allows_topics: false,
            },
        )
        .await?;
    let original = forum_category_policy::Entity::find_by_id(category)
        .one(db)
        .await?
        .ok_or_else(|| test_error("missing topic policy"))?;
    let replay = visibility
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category,
            admin.clone(),
            public,
        )
        .await?;
    assert_eq!(replay, implicit);
    assert_eq!(
        forum_category_policy::Entity::find_by_id(category)
            .one(db)
            .await?,
        Some(original.clone())
    );

    let mut active = original.into_active_model();
    active.visibility_override = Set(Some(ForumCategoryVisibility::Authenticated));
    let explicit = active.update(db).await?;
    let replay = visibility
        .set(
            rustok_api::StorageScope::try_from(tenant).expect("fixture storage"),
            category,
            admin,
            SetForumCategoryVisibilityPolicyInput {
                visibility: ForumCategoryVisibility::Authenticated,
            },
        )
        .await?;
    assert_eq!(
        replay.configured_visibility,
        Some(ForumCategoryVisibility::Authenticated)
    );
    assert_eq!(
        forum_category_policy::Entity::find_by_id(category)
            .one(db)
            .await?,
        Some(explicit)
    );
    Ok(())
}
