use std::{collections::HashMap, fs, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::value::RawValue;

use super::{
    PlannedFile, options::ScaffoldOptions, transaction::require_vacant_directory, ui::ADMIN_PAGES,
};

pub(super) const PACKAGES: &str = "apps/next-admin/packages";
pub(super) const DASHBOARD: &str = "apps/next-admin/src/app/dashboard";
pub(super) const HOST_CONFIG: &str = "apps/next-admin/tsconfig.json";
pub(super) const HOST_REGISTRY: &str = "apps/next-admin/src/modules/index.ts";
pub(super) const CATALOGS: [&str; 2] = [
    "apps/next-admin/messages/en.ftl",
    "apps/next-admin/messages/ru.ftl",
];

pub(super) fn render(
    root: &Path,
    module_dir: &Path,
    opts: &ScaffoldOptions,
    stem: &str,
    owner_files: &[PlannedFile],
) -> Result<Vec<PlannedFile>> {
    let route = opts.kebab_name();
    let field = super::options::graphql_field_prefix(stem);
    let package_root = root.join(PACKAGES).join(&route);
    require_vacant_directory(&package_root)?;
    let source = |relative: &str| -> Result<&str> {
        let path = module_dir.join(relative);
        owner_files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.content.as_str())
            .with_context(|| format!("Missing generated admin source {}", path.display()))
    };
    let fragment = source("contracts/graphql/admin_record_fields.graphql")?;
    let mut documents = String::from("// Built from the owner's GraphQL operation documents.\n");
    for (name, filename) in [
        ("LIST", "admin_records"),
        ("GET", "admin_record"),
        ("CREATE", "create_admin_record"),
        ("SAVE", "save_admin_record_title"),
        ("PUBLISH", "set_admin_record_publication"),
    ] {
        let document = source(&format!("contracts/graphql/{filename}.graphql"))?;
        let value = serde_json::to_string(&format!("{document}\n{fragment}"))?;
        documents.push_str(&format!("export const {name} = {value};\n"));
    }
    for (name, filename) in [
        ("SETTINGS", "tenant_module_settings"),
        ("SAVE_SETTINGS", "update_module_settings"),
    ] {
        let document = source(&format!("admin/contracts/graphql/{filename}.graphql"))?;
        documents.push_str(&format!(
            "export const {name} = {};\n",
            serde_json::to_string(document)?
        ));
    }

    let mut files = [
        ("package.json", include_str!("next_admin/package.json.in")),
        ("README.md", include_str!("next_admin/README.md.in")),
        ("src/index.ts", include_str!("next_admin/index.ts.in")),
        ("src/model.ts", include_str!("next_admin/model.ts.in")),
        (
            "src/transport.ts",
            include_str!("next_admin/transport.ts.in"),
        ),
        (
            "src/pages/records.tsx",
            include_str!("next_admin/records.tsx.in"),
        ),
        (
            "src/components/record-editor.tsx",
            include_str!("next_admin/editor.tsx.in"),
        ),
        (
            "src/components/record-table.tsx",
            include_str!("next_admin/table.tsx.in"),
        ),
        (
            "src/pages/settings.tsx",
            include_str!("next_admin/settings.tsx.in"),
        ),
        (
            "src/components/settings-form.tsx",
            include_str!("next_admin/settings_form.tsx.in"),
        ),
    ]
    .into_iter()
    .map(|(path, content)| PlannedFile {
        path: package_root.join(path),
        original: None,
        content: render_record_journal(content, opts.has_fba_admin())
            .replace(
                "__ADMIN_KEY_JSON__",
                if opts.has_fba_admin() {
                    ", idempotencyKey"
                } else {
                    ""
                },
            )
            .replace(
                "__ADMIN_KEY_PARAM__",
                if opts.has_fba_admin() {
                    ", idempotencyKey: string = crypto.randomUUID()"
                } else {
                    ""
                },
            )
            .replace(
                "__ADMIN_WRITE_REQUEST__",
                if opts.has_fba_admin() {
                    "write"
                } else {
                    "request"
                },
            )
            .replace(
                "__ADMIN_GATEWAY_ERROR_IMPORT__",
                if opts.has_fba_admin() {
                    "  AdminGraphqlGatewayError,\n"
                } else {
                    ""
                },
            )
            .replace(
                "__ADMIN_RETRY__",
                if opts.has_fba_admin() {
                    include_str!("next_admin/retry.ts.in")
                } else {
                    ""
                },
            )
            .replace("__SLUG__", &opts.slug)
            .replace("__ROUTE__", &route)
            .replace("__MODULE_FIELD__", &field)
            .replace(
                "__DEFAULT_PAGE_SIZE__",
                &super::persistence::DEFAULT_PAGE_SIZE.to_string(),
            )
            .replace(
                "__MAX_PAGE_SIZE__",
                &super::persistence::MAX_PAGE_SIZE.to_string(),
            )
            .replace(
                "__MAX_TITLE_CHARS__",
                &super::persistence::MAX_TITLE_CHARS.to_string(),
            )
            .replace("__PAGE_SIZE_KEY__", super::persistence::PAGE_SIZE_KEY)
            .replace(
                "__PUBLIC_DISCOVERY_KEY__",
                super::persistence::PUBLIC_DISCOVERY_KEY,
            ),
    })
    .collect::<Vec<_>>();

    if opts.has_fba_admin() {
        files.push(PlannedFile {
            path: package_root.join("src/journal.ts"),
            original: None,
            content: include_str!("next_admin/journal.ts.in").replace("__SLUG__", &opts.slug),
        });
    }
    files.push(PlannedFile {
        path: package_root.join("src/operations.ts"),
        original: None,
        content: documents,
    });
    let next_catalog = |locale: &str| -> Result<String> {
        let mut catalog = source(&format!("admin/locales/{locale}.ftl"))?.to_owned();
        if opts.has_fba_admin() {
            catalog.push_str(match locale {
                "en" => "\nrecord-journal-failed = The pending write could not be safely retained. Reload this page before writing.\nrecord-pending-write = An earlier write is unresolved. Retry only the retained operation.\nrecord-retry-write = Retry pending write\n",
                "ru" => "\nrecord-journal-failed = Не удалось безопасно сохранить ожидающую операцию. Перезагрузите страницу перед записью.\nrecord-pending-write = Результат предыдущей записи не подтверждён. Повторите только сохранённую операцию.\nrecord-retry-write = Повторить ожидающую запись\n",
                _ => unreachable!(),
            });
        }
        Ok(catalog)
    };
    let english_catalog = next_catalog("en")?;
    let keys = |catalog: &str| -> Vec<String> {
        catalog
            .lines()
            .filter_map(|line| line.split_once(" = "))
            .map(|(key, _)| key.to_owned())
            .collect()
    };
    let english_keys = keys(&english_catalog);
    let message_keys = english_keys
        .iter()
        .map(|key| format!("  | {key:?}"))
        .collect::<Vec<_>>()
        .join("\n");
    files.push(PlannedFile {
        path: package_root.join("src/messages.ts"),
        original: None,
        content: format!("export type MessageKey =\n{message_keys};\n\nexport type MessageArgs = Record<MessageKey, Record<string, never>>;\n"),
    });

    for (locale, target) in ["en", "ru"].into_iter().zip(CATALOGS) {
        let catalog = next_catalog(locale)?;
        ensure!(
            keys(&catalog) == english_keys,
            "Generated admin catalog {locale} keys differ from English"
        );
        files.push(edit_host_file(root, target, |original| {
            let mut messages = format!("\n# {route}\n");
            for line in catalog.lines() {
                if let Some((key, _)) = line.split_once(" = ") {
                    let id = format!("{route}-{key}");
                    check_new_message(original, locale, &id)?;
                    messages.push_str(&format!("{route}-{line}\n"));
                } else {
                    messages.push_str(line);
                    messages.push('\n');
                }
            }
            if opts.mounts_record_admin() {
                for (_, _, key) in ADMIN_PAGES {
                    let id = format!("app-nav-{route}-{key}");
                    check_new_message(original, locale, &id)?;
                    messages.push_str(&format!("{id} = {{ {route}-{key} }}\n"));
                }
            }
            Ok(format!(
                "{original}{}",
                match_line_endings(original, &messages)
            ))
        })?);
    }
    if opts.mounts_record_admin() {
        files.extend(render_mount(root, &package_root, opts, &route)?);
    }
    Ok(files)
}

// Keep native generation free of the FBA journal and explicit replays.
fn render_record_journal(content: &str, enabled: bool) -> String {
    let mut result = content.to_owned();
    for (marker, fba, native) in [
        ("__JOURNAL_EFFECT__", "useEffect, ", ""),
        ("__JOURNAL_CREATE_IMPORT__", "", "  createDraft,\n"),
        (
            "__JOURNAL_WRITE_IMPORT__",
            "",
            "  saveTitle,\n  setPublication\n",
        ),
        (
            "__JOURNAL_IMPORT__",
            "import { RecordJournalError, RecordWriteJournal } from '../journal';",
            "",
        ),
        (
            "__JOURNAL_STATE__",
            r#"  const journalTarget = record?.id ?? 'new';
  const actorId = requestScope?.actorId;
  const tenantId = requestScope?.tenantId;
  const [journal, setJournal] = useState<RecordWriteJournal>();
  const [retained, setRetained] = useState(false);
  const [journalFailed, setJournalFailed] = useState(false);
  const journalReady = journal?.target === journalTarget && !journalFailed;
  const journalBlocked = !journalReady || retained;

  useEffect(() => {
    if (!actorId || !tenantId) return;
    setJournalFailed(false);
    try {
      const opened = new RecordWriteJournal(window.sessionStorage, actorId, tenantId, journalTarget);
      setJournal(opened);
      const intent = opened.pending;
      setRetained(Boolean(intent));
      if (intent) {
        setIssue('record-uncertain');
        setReloadRequired(true);
        if (intent.kind !== 'publication') {
          setLanguage(intent.input.locale);
          setTitle(intent.input.title);
        }
      }
    } catch {
      setJournal(undefined);
      setJournalFailed(true);
    }
  }, [actorId, tenantId, journalTarget]);"#,
            "",
        ),
        ("__JOURNAL_RETRY_KIND__", " | 'retry'", ""),
        (
            "__JOURNAL_GUARD__",
            "    if (!journalReady || !journal || (retained !== (kind === 'retry'))) return;",
            "",
        ),
        ("__JOURNAL_RETRY_WRITE__", " || kind === 'retry'", ""),
        (
            "__JOURNAL_RETRY_CASE__",
            r#"        case 'retry':
          next = await journal.resume(opts);
          break;"#,
            "",
        ),
        (
            "__JOURNAL_PUBLICATION__",
            r#"          next = await journal.submit({
            kind: 'publication', id: record.id, revision: record.revision,
            locale: record.requestedLocale, published: !record.published
          }, opts);"#,
            "          next = await setPublication(record, opts);",
        ),
        (
            "__JOURNAL_SAVE__",
            r#"          next = await journal.submit(record
            ? { kind: 'save', id: record.id, revision: record.revision, input: copy }
            : { kind: 'create', input: copy }, opts);"#,
            r#"          next = record
            ? await saveTitle(record, copy, opts)
            : await createDraft(copy, opts);"#,
        ),
        (
            "__JOURNAL_ERROR__",
            r#"      if (error instanceof RecordJournalError || (write && !journal.pending && !errorCode(error))) {
        setJournalFailed(true);
        return;
      }"#,
            "",
        ),
        (
            "__JOURNAL_SETTLED__",
            "      setRetained(Boolean(journal.pending));",
            "",
        ),
        ("__JOURNAL_DISABLED__", " || journalBlocked", ""),
        (
            "__JOURNAL_STATUS__",
            r#"      {journalFailed && (
        <Alert variant='destructive'><AlertDescription>{t('record-journal-failed')}</AlertDescription></Alert>
      )}
      {retained && journalReady && (
        <div className='space-y-2'>
          <p role='status'>{t('record-pending-write')}</p>
          <Button type='button' variant='outline' disabled={busy}
            onClick={() => void perform('retry')}>{t('record-retry-write')}</Button>
        </div>
      )}"#,
            "",
        ),
        (
            "__JOURNAL_README__",
            r#"The FBA record editor retains the exact create/title/publication intent and
UUID in same-tab session storage before dispatch, scoped to module, tenant,
actor and record. Return to the same record or new-draft route after reload
or reauthentication to explicitly retry the original operation. Replays use
current authorization; denial after an uncertain attempt never clears the
journal. A successful owner response clears it. Missing/unusable storage
blocks a new write. This is not a cross-tab or permanent offline journal."#,
            "",
        ),
    ] {
        result = result.replace(marker, if enabled { fba } else { native });
    }
    result
}

fn check_new_message(original: &str, locale: &str, id: &str) -> Result<()> {
    ensure!(
        !original.lines().any(|line| line
            .split_once('=')
            .is_some_and(|(key, _)| key.trim_end() == id)),
        "Next Admin locale {locale} already contains {id}"
    );
    Ok(())
}

pub(super) fn edit_host_file(
    root: &Path,
    relative: &str,
    edit: impl FnOnce(&str) -> Result<String>,
) -> Result<PlannedFile> {
    let path = root.join(relative);
    super::ensure_no_symlink_ancestors(root, &path)?;
    let original = fs::read_to_string(&path)
        .with_context(|| format!("Cannot read Next host registration {}", path.display()))?;
    let content = edit(&original)?;
    Ok(PlannedFile {
        path,
        content,
        original: Some(original.into_bytes()),
    })
}

pub(super) fn match_line_endings(original: &str, addition: &str) -> String {
    if original.contains("\r\n") {
        addition.replace('\n', "\r\n")
    } else {
        addition.to_owned()
    }
}

fn render_mount(
    root: &Path,
    package_root: &Path,
    opts: &ScaffoldOptions,
    route: &str,
) -> Result<Vec<PlannedFile>> {
    let package = format!("@rustok/{route}-admin");
    let package_register = format!("{package}/register");
    let routes = root.join(DASHBOARD).join(route);
    require_vacant_directory(&routes)?;
    let title = serde_json::to_string(&opts.title)?;
    let nav_items = ADMIN_PAGES
        .iter()
        .map(|(subpath, label, key)| {
            format!(
                "{{ title: {label:?}, i18nKey: '{route}-{key}', url: '/dashboard/{route}/{subpath}' }}"
            )
        })
        .collect::<Vec<_>>()
        .join(",\n        ");
    let mut files = [
        (
            package_root.join("src/register.ts"),
            include_str!("next_admin/register.ts.in"),
        ),
        (
            routes.join("layout.tsx"),
            include_str!("next_admin/layout.tsx.in"),
        ),
        (
            routes.join("page.tsx"),
            include_str!("next_admin/record_route.tsx.in"),
        ),
        (
            routes.join("records/page.tsx"),
            "export { default } from '../page';\n",
        ),
        (
            routes.join("settings/page.tsx"),
            include_str!("next_admin/settings_route.tsx.in"),
        ),
        (
            routes.join("settings/records/page.tsx"),
            include_str!("next_admin/settings_route.tsx.in"),
        ),
    ]
    .into_iter()
    .map(|(path, template)| {
        let show_records = path.ends_with("settings/records/page.tsx");
        PlannedFile {
            path,
            original: None,
            content: template
                .replace("__SLUG__", &opts.slug)
                .replace("__ROUTE__", route)
                .replace(
                    "__SHOW_RECORD_SETTINGS__",
                    if show_records { "true" } else { "false" },
                )
                .replace("// __NAV_ITEMS__", &nav_items)
                .replace("__TITLE__", &title),
        }
    })
    .collect::<Vec<_>>();

    files.push(edit_host_file(root, HOST_REGISTRY, |original| {
        let import = format!("import '{package_register}';");
        let import_double_quotes = format!("import \"{package_register}\";");
        ensure!(
            !original.lines().any(|line| {
                let line = line.trim();
                line == import || line == import_double_quotes
            }),
            "Next Admin package is already registered: {package}"
        );
        let anchor = "\n\nexport type {";
        let anchor = match_line_endings(original, anchor);
        let (before, after) = original
            .split_once(&anchor)
            .context("Next Admin module registry export block is missing")?;
        Ok(format!(
            "{before}{}{anchor}{after}",
            match_line_endings(original, &format!("\n{import}"))
        ))
    })?);
    files.push(edit_host_file(root, HOST_CONFIG, |original| {
        register_aliases(original, route, &package, &package_register)
    })?);
    Ok(files)
}

pub(super) fn register_aliases(
    source: &str,
    route: &str,
    package: &str,
    register: &str,
) -> Result<String> {
    #[derive(Deserialize)]
    struct Config<'a> {
        #[serde(rename = "compilerOptions", borrow)]
        compiler_options: &'a RawValue,
    }

    #[derive(Deserialize)]
    struct CompilerOptions<'a> {
        #[serde(borrow)]
        paths: &'a RawValue,
    }

    ensure!(
        source.trim_start().starts_with('{'),
        "Next host TypeScript configuration must be a JSON object"
    );
    let config: Config<'_> =
        serde_json::from_str(source).context("Invalid Next host TypeScript configuration")?;
    let options = config.compiler_options.get();
    ensure!(
        options.starts_with('{'),
        "Next host compilerOptions must be a JSON object"
    );
    let options: CompilerOptions<'_> =
        serde_json::from_str(options).context("Invalid Next host compilerOptions.paths")?;
    let paths = options.paths.get();
    let existing: HashMap<String, Vec<String>> =
        serde_json::from_str(paths).context("Invalid Next host compilerOptions.paths")?;
    ensure!(
        !existing.contains_key(package) && !existing.contains_key(register),
        "Next host TypeScript aliases already exist: {package}"
    );

    // RawValue borrows the exact JSON value from the input, including its layout.
    let offset = paths
        .as_ptr()
        .addr()
        .checked_sub(source.as_ptr().addr())
        .context("Next host compilerOptions.paths has no source offset")?;
    let (before, after) = source
        .split_at_checked(offset + 1)
        .context("Invalid Next host compilerOptions.paths source span")?;
    let [index, registration] = [(package, "index.ts"), (register, "register.ts")]
        .map(|(alias, file)| format!("\"{alias}\": [\"./packages/{route}/src/{file}\"]"));
    let separator = if existing.is_empty() { "" } else { "," };
    let aliases = if paths.contains('\n') {
        format!("\n      {index},\n      {registration}{separator}")
    } else {
        format!("{index}, {registration}{separator}")
    };
    Ok(format!(
        "{before}{}{after}",
        match_line_endings(paths, &aliases)
    ))
}
