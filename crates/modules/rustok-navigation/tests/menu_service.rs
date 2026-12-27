use std::sync::Arc;

use rustok_api::{PortActorKind, PortContext, PortError, RequestContext};
use rustok_channel_ports::{CHANNEL_ACTIVE_IDENTITY_READ_CLAIM, ChannelActiveIdentityReadPort};
use rustok_core::{MigrationSource, SecurityContext, error::RichError};
use rustok_navigation::NavigationModule;
use rustok_navigation::dto::{
    CreateMenuInput, MenuItemInput, MenuItemTranslationInput, MenuLocation, MenuTranslationInput,
};
use rustok_navigation::services::{MENU_LOCALE_NOT_FOUND_ERROR_CODE, MenuService};
use rustok_test_utils::db::setup_test_db;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup() -> (DatabaseConnection, MenuService, Uuid) {
    let db = setup_test_db().await;
    let schema = SchemaManager::new(&db);
    for migration in NavigationModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("failed to apply navigation migrations");
    }
    let service = MenuService::new(db.clone());
    (db, service, Uuid::new_v4())
}

fn menu_translation(locale: &str, name: &str) -> MenuTranslationInput {
    MenuTranslationInput {
        locale: locale.to_string(),
        name: name.to_string(),
    }
}

fn item_translation(locale: &str, title: &str) -> MenuItemTranslationInput {
    MenuItemTranslationInput {
        locale: locale.to_string(),
        title: title.to_string(),
    }
}

fn localized_item(en: &str, ru: &str, url: &str, position: i32) -> MenuItemInput {
    MenuItemInput {
        translations: vec![item_translation("en", en), item_translation("ru", ru)],
        url: Some(url.to_string()),
        icon: None,
        position,
        children: None,
    }
}

fn localized_menu() -> CreateMenuInput {
    CreateMenuInput {
        translations: vec![
            menu_translation("en", "Main"),
            menu_translation("ru", "Главное"),
        ],
        location: MenuLocation::Header,
        items: vec![
            localized_item("Home", "Главная", "/", 0),
            MenuItemInput {
                translations: vec![
                    item_translation("en", "Catalog"),
                    item_translation("ru", "Каталог"),
                ],
                url: Some("/catalog".to_string()),
                icon: Some("grid".to_string()),
                position: 1,
                children: Some(vec![localized_item(
                    "Sale",
                    "Распродажа",
                    "/catalog/sale",
                    0,
                )]),
            },
        ],
    }
}

#[tokio::test]
async fn menu_existence_is_scoped_to_tenant_and_exact_location() {
    let (_db, service, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let other = rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap();
    assert!(
        !service
            .has_menu_for_location(storage, &SecurityContext::system(), MenuLocation::Header)
            .await
            .unwrap()
    );
    service
        .create(storage, SecurityContext::system(), "en", localized_menu())
        .await
        .unwrap();
    assert!(
        service
            .has_menu_for_location(storage, &SecurityContext::system(), MenuLocation::Header)
            .await
            .unwrap()
    );
    assert!(
        !service
            .has_menu_for_location(storage, &SecurityContext::system(), MenuLocation::Footer)
            .await
            .unwrap()
    );
    assert!(
        !service
            .has_menu_for_location(other, &SecurityContext::system(), MenuLocation::Header)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn menu_round_trip_uses_exact_host_selected_locale() {
    let (_db, service, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let russian = service
        .create(storage, SecurityContext::system(), "ru", localized_menu())
        .await
        .expect("localized menu should be created");

    assert_eq!(russian.effective_locale, "ru");
    assert_eq!(russian.available_locales, vec!["en", "ru"]);
    assert_eq!(russian.name, "Главное");
    assert_eq!(russian.items[0].title, "Главная");
    assert_eq!(russian.items[1].title, "Каталог");
    assert_eq!(russian.items[1].children[0].title, "Распродажа");

    let english = service
        .get(storage, SecurityContext::system(), russian.id, "en")
        .await
        .expect("English locale should resolve exactly");
    assert_eq!(english.effective_locale, "en");
    assert_eq!(english.name, "Main");
    assert_eq!(english.items[0].title, "Home");
    assert_eq!(english.items[1].title, "Catalog");
}

#[tokio::test]
async fn missing_effective_locale_never_falls_back_to_english() {
    let (_db, service, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let menu = service
        .create(storage, SecurityContext::system(), "ru", localized_menu())
        .await
        .expect("localized menu should be created");

    let error = service
        .get(storage, SecurityContext::system(), menu.id, "de")
        .await
        .expect_err("missing effective locale must fail closed");
    let rich: RichError = error.into();
    assert_eq!(
        rich.error_code.as_deref(),
        Some(MENU_LOCALE_NOT_FOUND_ERROR_CODE)
    );
}

#[tokio::test]
async fn menu_item_locale_set_must_match_menu_locale_set() {
    let (_db, service, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let error = service
        .create(
            storage,
            SecurityContext::system(),
            "en",
            CreateMenuInput {
                translations: vec![
                    menu_translation("en", "Main"),
                    menu_translation("ru", "Главное"),
                ],
                location: MenuLocation::Header,
                items: vec![MenuItemInput {
                    translations: vec![item_translation("en", "Home")],
                    url: Some("/".to_string()),
                    icon: None,
                    position: 0,
                    children: None,
                }],
            },
        )
        .await
        .expect_err("partial item translation set must fail");
    assert!(error.to_string().contains("must exactly match"));
}

#[tokio::test]
async fn sqlite_rejects_cross_tenant_menu_item_translation() {
    let (db, service, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let menu = service
        .create(storage, SecurityContext::system(), "en", localized_menu())
        .await
        .expect("localized menu should be created");
    let item_id = menu.items[0].id;

    let result = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO menu_item_translations (id, menu_item_id, locale, title, tenant_id, menu_id) VALUES (?, ?, ?, ?, ?, ?)",
            [
                Uuid::new_v4().into(),
                item_id.into(),
                "en".into(),
                "Start".into(),
                Uuid::new_v4().into(),
                menu.id.into(),
            ],
        ))
        .await;
    assert!(
        result.is_err(),
        "DB trigger must reject cross-tenant menu item copy"
    );
}

#[tokio::test]
async fn test_navigation_nil_uuid_and_bounds_guards() {
    let (db, service, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let binding_service = rustok_navigation::MenuBindingService::new(db);

    assert!(rustok_api::StorageScope::try_from(Uuid::nil()).is_err());

    // Nil menu ID in get
    let err = service
        .get(storage, SecurityContext::system(), Uuid::nil(), "en")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Menu ID must not be nil"));

    // Negative position
    let mut menu_input = localized_menu();
    menu_input.items[0].position = -1;
    let err = service
        .create(storage, SecurityContext::system(), "en", menu_input)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("position cannot be negative"));

    let request = |channel_id| RequestContext {
        tenant_id,
        channel_id: Some(channel_id),
        user_id: None,
        channel_slug: None,
        channel_resolution_source: None,
        locale: "en".into(),
        correlation_id: "navigation-bind".into(),
    };

    let err = binding_service
        .bind(
            storage,
            SecurityContext::system(),
            &request(Uuid::nil()),
            MenuLocation::Header,
            Uuid::new_v4(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Channel ID must not be nil"));

    let err = binding_service
        .bind(
            storage,
            SecurityContext::system(),
            &request(Uuid::new_v4()),
            MenuLocation::Header,
            Uuid::nil(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Menu ID must not be nil"));
}

struct ActiveChannel {
    tenant_id: Uuid,
    channel_id: Uuid,
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl ChannelActiveIdentityReadPort for ActiveChannel {
    async fn is_channel_active(
        &self,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<bool, PortError> {
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(context.tenant_id, self.tenant_id.to_string());
        assert_eq!(context.actor.kind, PortActorKind::Service);
        assert_eq!(context.actor.id, "navigation");
        assert_eq!(context.locale, "en");
        assert_eq!(context.correlation_id, "admin-menu-bind");
        assert_eq!(context.deadline_ms, Some(2000));
        assert!(
            context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_ACTIVE_IDENTITY_READ_CLAIM)
        );
        Ok(channel_id == self.channel_id)
    }
}

#[tokio::test]
async fn administrative_binding_uses_only_exact_active_channel_capability() {
    use rustok_navigation::{MenuBindingService, NavigationError};

    let (db, service, tenant_id) = setup().await;
    let storage = rustok_api::StorageScope::try_from(tenant_id).unwrap();
    let channel_id = Uuid::new_v4();
    // The existing embedded FK remains. A minimal fixture deliberately has no
    // Channel implementation schema or storefront policy to fall back to.
    db.execute_unprepared("CREATE TABLE channels (id BLOB PRIMARY KEY NOT NULL)")
        .await
        .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO channels (id) VALUES (?)",
        [channel_id.into()],
    ))
    .await
    .unwrap();
    let menu = service
        .create(storage, SecurityContext::system(), "en", localized_menu())
        .await
        .unwrap();
    let location = menu.location;
    let request = RequestContext {
        tenant_id,
        user_id: None,
        channel_id: Some(channel_id),
        channel_slug: None,
        channel_resolution_source: None,
        locale: "en".into(),
        correlation_id: "admin-menu-bind".into(),
    };
    let missing = MenuBindingService::new(db.clone());
    assert!(matches!(
        missing
            .bind(
                storage,
                SecurityContext::system(),
                &request,
                location,
                menu.id
            )
            .await,
        Err(NavigationError::ChannelUnavailable)
    ));
    let channels = Arc::new(ActiveChannel {
        tenant_id,
        channel_id,
        calls: 0.into(),
    });
    let binding =
        MenuBindingService::new(db.clone()).with_active_channel_reader(Some(channels.clone()));
    assert!(matches!(
        binding
            .bind(
                storage,
                SecurityContext::public_read(),
                &request,
                location,
                menu.id
            )
            .await,
        Err(NavigationError::Forbidden(_))
    ));
    let mismatch = RequestContext {
        tenant_id: Uuid::new_v4(),
        ..request.clone()
    };
    assert!(matches!(
        binding
            .bind(
                storage,
                SecurityContext::system(),
                &mismatch,
                location,
                menu.id
            )
            .await,
        Err(NavigationError::Forbidden(_))
    ));
    assert_eq!(channels.calls.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert!(
        missing
            .get_binding(storage, SecurityContext::system(), channel_id, location)
            .await
            .unwrap()
            .is_none()
    );
    let inactive = RequestContext {
        channel_id: Some(Uuid::new_v4()),
        ..request.clone()
    };
    assert!(matches!(
        binding
            .bind(
                storage,
                SecurityContext::system(),
                &inactive,
                location,
                menu.id
            )
            .await,
        Err(NavigationError::Validation(_))
    ));
    let saved = binding
        .bind(
            storage,
            SecurityContext::system(),
            &request,
            location,
            menu.id,
        )
        .await
        .unwrap();
    let read = missing
        .get_binding(storage, SecurityContext::system(), channel_id, location)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((read.id, read.menu_id), (saved.id, menu.id));

    let second_id = Uuid::new_v4();
    let second = rustok_api::StorageScope::try_from(second_id).unwrap();
    let second_request = RequestContext {
        tenant_id: second_id,
        ..request.clone()
    };
    let second_menu = service
        .create(second, SecurityContext::system(), "en", localized_menu())
        .await
        .unwrap();
    let second_binding =
        MenuBindingService::new(db).with_active_channel_reader(Some(Arc::new(ActiveChannel {
            tenant_id: second_id,
            channel_id,
            calls: 0.into(),
        })));
    assert!(matches!(
        second_binding
            .bind(
                second,
                SecurityContext::system(),
                &second_request,
                location,
                menu.id
            )
            .await,
        Err(NavigationError::MenuNotFound(_))
    ));
    let second_saved = second_binding
        .bind(
            second,
            SecurityContext::system(),
            &second_request,
            location,
            second_menu.id,
        )
        .await
        .unwrap();
    assert_ne!(second_saved.id, saved.id);
    let replaced = service
        .create(storage, SecurityContext::system(), "en", localized_menu())
        .await
        .unwrap();
    let first_changed = binding
        .bind(
            storage,
            SecurityContext::system(),
            &request,
            location,
            replaced.id,
        )
        .await
        .unwrap();
    assert_eq!(
        (first_changed.id, first_changed.menu_id),
        (saved.id, replaced.id)
    );
    let other_active = second_binding
        .get_active(
            second,
            SecurityContext::public_read(),
            channel_id,
            location,
            "en",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(other_active.id, second_menu.id);
}
