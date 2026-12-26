use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "profile_translations")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub profile_user_id: Uuid,
    pub locale: String,
    pub display_name: String,
    pub bio: Option<String>,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::profile::Entity",
        from = "Column::ProfileUserId",
        to = "super::profile::Column::UserId",
        on_update = "Cascade",
        on_delete = "Cascade"
    )]
    Profile,
}

impl Related<super::profile::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Profile.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}

/// Conflict updates preserve the stored identity, parent, language and creation time.
pub(crate) const EDITABLE: &[Column] = &[Column::DisplayName, Column::Bio, Column::UpdatedAt];

pub(crate) fn copy_changes(
    locale: String,
    display_name: String,
    bio: Option<String>,
    now: DateTimeWithTimeZone,
) -> ActiveModel {
    use sea_orm::Set;
    ActiveModel {
        id: Set(Uuid::new_v4()),
        locale: Set(locale),
        display_name: Set(display_name),
        bio: Set(bio),
        created_at: Set(now),
        updated_at: Set(now),
        ..Default::default()
    }
}
