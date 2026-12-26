use std::path::PathBuf;

use super::ScaffoldOptions;

pub(super) fn render(opts: &ScaffoldOptions, module_stem: &str) -> Vec<(PathBuf, String)> {
    let package = opts.crate_name();
    let owner = package.replace('-', "_");
    let route = opts.kebab_name();
    let entity = crate::manifest_validation::to_pascal_case(
        opts.entity
            .as_deref()
            .expect("validated admin record entity"),
    );
    let field = super::super::options::graphql_field_prefix(module_stem);
    let resource = opts
        .admin_resource
        .as_deref()
        .expect("validated admin resource");
    let mut sources = vec![
        ("Cargo.toml", include_str!("admin/Cargo.toml.in")),
        ("README.md", include_str!("admin/README.md.in")),
        ("CRATE_API.md", include_str!("admin/CRATE_API.md.in")),
        ("locales/en.ftl", include_str!("admin/locales/en.ftl.in")),
        ("locales/ru.ftl", include_str!("admin/locales/ru.ftl.in")),
        ("src/lib.rs", include_str!("admin/src/lib.rs.in")),
        ("src/core/mod.rs", include_str!("admin/src/core/mod.rs.in")),
        (
            "src/core/list.rs",
            include_str!("admin/src/core/list.rs.in"),
        ),
        (
            "src/core/editor.rs",
            include_str!("admin/src/core/editor.rs.in"),
        ),
        ("src/model.rs", include_str!("admin/src/model.rs.in")),
        (
            "src/core/settings.rs",
            include_str!("admin/src/core/settings.rs.in"),
        ),
        (
            "src/transport/settings.rs",
            include_str!("admin/src/transport/settings.rs.in"),
        ),
        (
            "src/transport/form.rs",
            include_str!("admin/src/transport/form.rs.in"),
        ),
        (
            "src/ui/leptos/settings.rs",
            include_str!("admin/src/ui/leptos/settings.rs.in"),
        ),
        (
            "contracts/graphql/tenant_module_settings.graphql",
            include_str!("admin/contracts/graphql/tenant_module_settings.graphql.in"),
        ),
        (
            "contracts/graphql/update_module_settings.graphql",
            include_str!("admin/contracts/graphql/update_module_settings.graphql.in"),
        ),
        ("src/i18n.rs", "rustok_ui_i18n::declare_module_i18n!();\n"),
        (
            "src/transport/mod.rs",
            include_str!("admin/src/transport/mod.rs.in"),
        ),
        (
            "src/transport/graphql_adapter.rs",
            include_str!("admin/src/transport/graphql_adapter.rs.in"),
        ),
        (
            "src/transport/native_server_adapter.rs",
            if opts.has_fba_admin() {
                include_str!("admin/src/transport/fba_server_adapter.rs.in")
            } else {
                include_str!("admin/src/transport/native_server_adapter.rs.in")
            },
        ),
        (
            "src/transport/native_server_adapter/runtime.rs",
            if opts.has_fba_admin() {
                include_str!("admin/src/transport/native_server_adapter/fba_runtime.rs.in")
            } else {
                include_str!("admin/src/transport/native_server_adapter/runtime.rs.in")
            },
        ),
        (
            "src/ui/mod.rs",
            "mod leptos;\npub use leptos::__MODULE_STEM__Admin;\n",
        ),
        (
            "src/ui/leptos/mod.rs",
            include_str!("admin/src/ui/leptos/mod.rs.in"),
        ),
        (
            "src/ui/leptos/records.rs",
            include_str!("admin/src/ui/leptos/records.rs.in"),
        ),
        (
            "src/ui/leptos/table.rs",
            include_str!("admin/src/ui/leptos/table.rs.in"),
        ),
        (
            "src/ui/leptos/editor.rs",
            include_str!("admin/src/ui/leptos/editor.rs.in"),
        ),
        (
            "src/ui/leptos/standalone.rs",
            include_str!("admin/src/ui/leptos/standalone.rs.in"),
        ),
        (
            "src/ui/leptos/list_filters.rs",
            include_str!("admin/src/ui/leptos/list_filters.rs.in"),
        ),
        (
            "src/tests/mod.rs",
            "mod contract;\n\n#[cfg(feature = \"ssr\")]\nmod native;\n",
        ),
        (
            "src/tests/contract.rs",
            include_str!("admin/src/tests/contract.rs.in"),
        ),
        (
            "src/tests/native.rs",
            include_str!("admin/src/tests/native.rs.in"),
        ),
        (
            "src/tests/native/mounted.rs",
            include_str!("admin/src/tests/native/mounted.rs.in"),
        ),
    ];
    if opts.has_fba_admin() {
        sources.extend([
            (
                "src/transport/journal.rs",
                include_str!("admin/src/transport/journal.rs.in"),
            ),
            (
                "src/ui/leptos/journal.rs",
                include_str!("admin/src/ui/leptos/journal.rs.in"),
            ),
            (
                "src/transport/journal/tests.rs",
                include_str!("admin/src/transport/journal/tests.rs.in"),
            ),
        ]);
    }
    sources.into_iter()
    .map(|(path, source)| {
        (
            PathBuf::from("admin").join(path),
            render_journal(source, opts.has_fba_admin())
                .replace("__ADMIN_KEY_PARAM__", if opts.has_fba_admin() { ", idempotency_key: Uuid" } else { "" })
                .replace("__ADMIN_EXEC_PARAM__", if opts.has_fba_admin() { ", idempotency_key: Uuid" } else { "" })
                .replace("__ADMIN_KEY_VALUE__", if opts.has_fba_admin() { ", idempotency_key" } else { "" })
                .replace("__ADMIN_NEW_KEY__", if opts.has_fba_admin() { ", Uuid::new_v4()" } else { "" })
                .replace("__ADMIN_KEY_JSON__", if opts.has_fba_admin() { ", \"idempotencyKey\": idempotency_key" } else { "" })
                .replace("__ADMIN_FORM_TEST_KEY__", if opts.has_fba_admin() {
                    r#"fields.append_pair("idempotency_key", &Uuid::new_v4().to_string());"#
                } else { "" })
                .replace("__ADMIN_FORM_KEY__", if opts.has_fba_admin() {
                    r#"<input type="hidden" name="idempotency_key" value=Uuid::new_v4().to_string() />"#
                } else { "" })
                .replace("__ADMIN_RETRY__", if opts.has_fba_admin() {
                    "if operation.is_write() {\n            return match self.execute_once(operation.clone(), idempotency_key).await {\n                Err(RequestFailure::Transport(first)) => preserve_uncertain_write(first, self.execute_once(operation, idempotency_key).await),\n                result => result,\n            };\n        }"
                } else { "" })
                .replace("__ADMIN_RETRY_HELPER__", if opts.has_fba_admin() { include_str!("admin/src/transport/fba_retry.rs.in") } else { "" })
                .replace("__ADMIN_FBA_POSTGRES_README__", if opts.has_fba_admin() {
                    "For the separate FBA reauthorization and receipt replay contract, use the same URL and run `cargo test -p __CRATE__-admin --no-default-features --features ssr --lib tests::native::postgres_native_admin_reauthorizes_the_same_write_before_receipt_replay -- --exact --ignored`."
                } else { "" })
                .replace("__ADMIN_MOUNTED_FBA_TEST__", if opts.has_fba_admin() {
                    include_str!("admin/src/tests/native/fba_mounted.rs.in")
                } else { "" })
                .replace("__ADMIN_TEST_AUTHORITY__", if opts.has_fba_admin() {
                    include_str!("admin/src/tests/fba_authority.rs.in")
                } else { "" })
                .replace("__ADMIN_TEST_DEV_DEPS__", if opts.has_fba_admin() {
                    "rustok-core = { workspace = true, features = [\"server\"] }"
                } else { "" })
                .replace("__ADMIN_TEST_BINDING__", if opts.has_fba_admin() {
                    r#"let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
        rustok_core::RusToKModule::register_runtime_extensions(&__MODULE_STEM__Module, &mut extensions).unwrap();
        let host = extensions.apply_to_host_runtime(host).with_shared_value(
            rustok_api::admin_delegation::AdminDelegation(Arc::new(FixtureAuthority(db.clone()))),
        );"#
                } else {
                    r#"let host = host.with_shared_value(rustok_core::events::TransactionalEventBus::new(
            std::sync::Arc::new(rustok_outbox_storage::OutboxTransport::new(db.clone())),
        ));"#
                })
                .replace("__ADMIN_TEST_INPUT__", if opts.has_fba_admin() {
                    r#"let mut input = _input;
    if matches!(_operation, "create-record" | "save-record-title" | "set-record-publication")
        && input.get("idempotency_key").is_none()
    {
        input["idempotency_key"] = json!(Uuid::new_v4());
    }
    input"#
                } else { "_input" })
                .replace("__CRATE__", &package)
                .replace("__OWNER__", &owner)
                .replace("__SLUG__", &opts.slug)
                .replace("__ROUTE__", &route)
                .replace("__ENTITY__", &entity)
                .replace("__MODULE_STEM__", module_stem)
                .replace("__MODULE_FIELD__", &field)
                .replace("__RESOURCE__", resource)
                .replace(
                    "__PUBLIC_DISCOVERY_KEY__",
                    super::super::persistence::PUBLIC_DISCOVERY_KEY,
                )
                .replace(
                    "__PAGE_SIZE_KEY__",
                    super::super::persistence::PAGE_SIZE_KEY,
                )
                .replace(
                    "__DEFAULT_PAGE_SIZE__",
                    &super::super::persistence::DEFAULT_PAGE_SIZE.to_string(),
                )
                .replace(
                    "__MAX_PAGE_SIZE__",
                    &super::super::persistence::MAX_PAGE_SIZE.to_string(),
                )
                .replace(
                    "__MAX_TITLE_CHARS__",
                    &super::super::persistence::MAX_TITLE_CHARS.to_string(),
                ),
        )
    })
    .collect()
}

fn render_journal(source: &str, fba: bool) -> String {
    let mut result = source.to_owned();
    for (marker, enabled, disabled) in [
        (
            "__ADMIN_JOURNAL_MESSAGES_EN__",
            "record-journal-failed = The pending write could not be safely retained. Reload this page before writing.\nrecord-pending-write = An earlier write is unresolved. Retry only the retained operation.\nrecord-retry-write = Retry pending write",
            "",
        ),
        (
            "__ADMIN_JOURNAL_MESSAGES_RU__",
            "record-journal-failed = Не удалось безопасно сохранить ожидающую операцию. Перезагрузите страницу перед записью.\nrecord-pending-write = Результат предыдущей записи не подтверждён. Повторите только сохранённую операцию.\nrecord-retry-write = Повторить ожидающую запись",
            "",
        ),
        (
            "__ADMIN_JOURNAL_DERIVE__",
            "#[derive(serde::Serialize, serde::Deserialize)]\n#[serde(deny_unknown_fields)]",
            "",
        ),
        ("__ADMIN_JOURNAL_MOD__", "pub(crate) mod journal;", ""),
        (
            "__ADMIN_JOURNAL_FIELD__",
            "    retained_scope: Option<journal::WriteScope>,",
            "",
        ),
        ("__ADMIN_JOURNAL_INIT__", ", retained_scope: None", ""),
        ("__ADMIN_JOURNAL_ARG__", ", self.retained_scope", ""),
        (
            "__ADMIN_JOURNAL_BIND__",
            r#"    pub(crate) fn with_retained_scope(mut self, scope: journal::WriteScope) -> Self {
        self.retained_scope = Some(scope);
        self
    }
"#,
            "",
        ),
        (
            "__ADMIN_JOURNAL_STORAGE_DEP__",
            "[target.'cfg(target_arch = \"wasm32\")'.dependencies]\nweb-sys = { version = \"0.3\", features = [\"Window\", \"Storage\"] }\n",
            "",
        ),
        ("__ADMIN_JOURNAL_UI_MOD__", "mod journal;", ""),
        (
            "__ADMIN_JOURNAL_UI_IMPORT__",
            "use super::journal::{Dispatch, JournalUi, pending_description};",
            "",
        ),
        (
            "__ADMIN_JOURNAL_UI_STATE__",
            "    let journal = JournalUi::new(id, editor);",
            "",
        ),
        ("__ADMIN_JOURNAL_BLOCK__", " || journal.blocked()", ""),
        (
            "__ADMIN_JOURNAL_ACTION__",
            r#"    let action = Action::new(move |request: &Dispatch| {
        let request = request.clone();
        let client = AdminClient::new(token.get_untracked(), tenant.get_untracked());
        let current = journal.current(&request);
        async move {
            let result = if !current {
                Err(RequestFailure::Rejected(Rejection::Access))
            } else if let Some(pending) = &request.pending {
                client.with_retained_scope(pending.scope)
                    .execute(request.operation.clone(), pending.key).await
            } else {
                client.execute(request.operation.clone(), Uuid::new_v4()).await
            };
            (request, result)
        }
    });
    let journal_error = move || form.set(FormState::with_form_error(copy(
        "record-journal-failed", "The pending write could not be safely retained. Reload this page before writing."
    )));
    let dispatch = Callback::new(move |operation: Operation| {
        if !busy.get_untracked() {
            match journal.dispatch(operation) {
                Ok(request) => {
                    form.set(FormState::submitting());
                    action.dispatch(request);
                }
                Err(_) => journal_error(),
            }
        }
    });
    let retry = move || {
        if !busy.get_untracked() {
            match journal.resume() {
                Ok(request) => {
                    form.set(FormState::submitting());
                    action.dispatch(request);
                }
                Err(_) => journal_error(),
            }
        }
    };
"#,
            r#"    let action = Action::new(move |operation: &Operation| {
        let operation = operation.clone();
        let client = AdminClient::new(token.get_untracked(), tenant.get_untracked());
        async move {
            let result = client.execute(operation.clone()).await;
            (operation, result)
        }
    });
    let dispatch = Callback::new(move |operation: Operation| {
        if !busy.get_untracked() {
            form.set(FormState::submitting());
            action.dispatch(operation);
        }
    });
"#,
        ),
        (
            "__ADMIN_JOURNAL_RESULT__",
            r#"        let Some((request, result)) = action.value().get() else {
            return;
        };
        if !journal.current(&request) {
            form.set(FormState::idle());
            return;
        }
        if journal.settle(&request, &result).is_err() {
            editor.update(Editor::require_reload);
            journal_error();
            return;
        }
        let operation = request.operation;"#,
            r#"        let Some((operation, result)) = action.value().get() else {
            return;
        };"#,
        ),
        (
            "__ADMIN_JOURNAL_NOTICE__",
            r#"            <Show when=move || !journal.available()>
                <Alert><p>{copy("record-journal-failed", "The pending write could not be safely retained. Reload this page before writing.")}</p></Alert>
            </Show>
            <Show when=move || journal.pending().is_some()>
                <Alert>
                    <p>{copy("record-pending-write", "An earlier write is unresolved. Retry only the retained operation.")}</p>
                    <p>{move || journal.pending().as_ref().map(pending_description).unwrap_or_default()}</p>
                    {move || journal.pending().and_then(|pending| match pending.operation {
                        Operation::Publication { published, .. } => Some(if published {
                            copy("record-publish", "Publish")
                        } else { copy("record-withdraw", "Withdraw publication") }),
                        _ => None,
                    })}
                </Alert>
                <Button disabled=busy on_click=Box::new(retry)>{copy("record-retry-write", "Retry pending write")}</Button>
            </Show>"#,
            "",
        ),
    ] {
        result = result.replace(marker, if fba { enabled } else { disabled });
    }
    result
}
