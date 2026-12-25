mod m20260726_000001_enforce_tenant_locale_policy;
mod m20261102_000002_tenant_identity_keys;
mod m20261103_000003_tenant_identity_index;
mod m20261127_000015_preserve_tenant_uuid;
mod m20261211_000010_index_active_tenant_uuid_cursor;

mod m20261225_000010_root_tenant;

use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260726_000001_enforce_tenant_locale_policy::Migration),
        Box::new(m20261102_000002_tenant_identity_keys::Migration),
        Box::new(m20261103_000003_tenant_identity_index::Migration),
        Box::new(m20261127_000015_preserve_tenant_uuid::Migration),
        Box::new(m20261211_000010_index_active_tenant_uuid_cursor::Migration),
        Box::new(m20261225_000010_root_tenant::Migration),
    ]
}
