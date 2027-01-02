use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo,
    selected_fba_public_projection_api as public, selected_next_admin_api as node,
    selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};
use toml::Value;
const CASE: &str = "postgres_selected_next_storefront_graphql_client";
const NEXT: &str = "apps/next-frontend";
const TRANSPORT: &str = "packages/scaffold-matrix-fba-projection-api/src/transport.ts";
const SOURCE: &str = include_str!("selected_next_storefront_fixture.rs.in");
const BRIDGE: &str = include_str!("selected_next_storefront_bridge.rs.in");
const SCRIPT: &str = include_str!("selected_next_storefront_client.mjs.in");
const FAILURE: &str = "generated Next storefront owner title";
const WRONG: &str = "wrong generated storefront title";
const LOCALE_FAILURE: &str = "generated Next storefront Channel locale admission";
const LOCALE_MARKER: &str = r#"let locale = SiteLocaleAdmission::resolve(
        Some(admission),
        locale,
        Some(&request.locale),
        admission.default_locale(),
    );"#;

fn args(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        "next_storefront",
        CASE,
        "--",
        "--exact",
        "--ignored",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool) -> serde_json::Value {
    let manifest = "<disposable>/selected-next-storefront/Cargo.toml";
    let command = preview_cargo(offline, "test", &args(manifest));
    let mut npm = vec![
        "npm",
        "ci",
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
        "--omit=optional",
        "--cache",
        "<matrix-target>/next-npm-cache",
    ];
    if offline {
        npm.push("--offline");
    }
    serde_json::json!({
        "profile":"generated-selected-next-storefront-api-tests-only",
        "fixture":public::FIXTURE,"requires_postgres":true,"postgres_selected":postgres,
        "external_services":[format!("two disposable PostgreSQL databases with pg_trgm via {GENERATED_POSTGRES_URL}"),"supervised generated remote owner; fixture loopback GraphQL bridge; Node 24+ and npm"],
        "node_install":{"command":npm,"roots":node::ROOT_DEPS,"lock":"mandatory closure from apps/next-frontend/package-lock.json"},
        "providers":["actual emitted Next transport and route model, actual storefront Apollo executor and Web binding helpers","selected Distribution Remote localized Index binding, real Index/Search, acknowledged Outbox, Channel and DB settings","explicit fixture effective policy, exact Channel language projection and loopback Web context mapping"],
        "lock_resolution_graph":preview_cargo(offline,"tree",&port_api::external_graph(manifest)[1..]),
        "feature_graph":preview_cargo(offline,"tree",&shared::features_args(manifest)),
        "positive":command,"negative":{"command":command,"mutation":"replace decoded Next storefront result titles","expected_failure":FAILURE},
        "locale_negative":{"command":command,"mutation":"bypass Channel locale selection before actual remote Index/Search dispatch","expected_failure":LOCALE_FAILURE}
    })
}

impl Matrix {
    pub(super) fn generated_selected_next_storefront_api_tests(
        &self,
        scratch: &Path,
    ) -> Result<()> {
        self.generate_with_matching_previews(public::FIXTURE)?;
        self.install_next_client_deps(scratch, NEXT, SCRIPT)?;
        let harness = scratch.join("selected-next-storefront");
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::create_dir(harness.join("src"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        fs::write(harness.join("tests/next_storefront.rs"), SOURCE)?;
        for (file, contents) in [
            ("projection.rs", public::SUPPORT),
            ("delivery.rs", public::DELIVERY),
            ("wire.rs", shared::WIRE),
            ("control.rs", shared::CONTROL),
            ("bridge.rs", BRIDGE),
            ("server.rs", node::SERVER),
        ] {
            fs::write(harness.join("tests/support").join(file), contents)?;
        }
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        fs::write(
            harness.join("Cargo.toml"),
            shared::harness_manifest(&workspace, public::OWNER, public::SLUG, true)?,
        )?;
        fs::copy(self.source.join("Cargo.lock"), harness.join("Cargo.lock"))?;
        let manifest = harness.join("Cargo.toml");
        let manifest = manifest.to_str().context("Harness manifest is not UTF-8")?;
        self.assert_selected_fba_public_graph(manifest)?;
        let run = || -> Result<(bool, String)> {
            let mut command = self.cargo_process("test");
            command.args(args(manifest));
            public::select_remote(&mut command)?;
            let out = command.output()?;
            Ok((
                out.status.success(),
                format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ),
            ))
        };
        let (ok, log) = run()?;
        ensure!(
            ok && log.contains(&format!("test {CASE} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Next storefront actual owner contract failed:\n{log}"
        );
        println!("Generated API contract {CASE}: 1 passed, 0 failed.");
        let path = self.source.join(NEXT).join(TRANSPORT);
        let original = fs::read_to_string(&path)?;
        let marker = "return { kind: 'list', page: result };";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected unique Next list response mapping"
        );
        fs::write(&path,original.replace(marker,&format!("return {{ kind: 'list', page: {{ ...result, items: result.items.map(row => ({{ ...row, title: '{WRONG}' }})) }} }};")))?;
        let result = run();
        fs::write(path, original)?;
        let (ok, log) = result?;
        ensure!(
            !ok && log.contains(&format!("test {CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(FAILURE)
                && log.contains(WRONG),
            "Expected exact Next storefront response regression:\n{log}"
        );
        println!("Generated Next storefront response regression rejected.");

        let path = self
            .source
            .join("crates/modules")
            .join(public::OWNER)
            .join("src/services/record/public_list.rs");
        let original = fs::read_to_string(&path)?;
        ensure!(
            original.matches(LOCALE_MARKER).count() == 1,
            "Expected unique FBA Channel locale selector"
        );
        fs::write(
            &path,
            original.replace(
                LOCALE_MARKER,
                "let locale = locale.unwrap_or(admission.default_locale()).to_owned();",
            ),
        )?;
        let result = run();
        fs::write(path, original)?;
        let (ok, log) = result?;
        ensure!(
            !ok && log.contains(&format!("test {CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(LOCALE_FAILURE),
            "Expected exact Next storefront locale admission regression:\n{log}"
        );
        println!("Generated Next storefront locale bypass rejected at actual client assertion.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn next_storefront_preview_and_locked_client_closure() {
        let lock: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../apps/next-frontend/package-lock.json"
        ))
        .unwrap();
        let (package, reduced) = node::focused_lock(&lock).unwrap();
        assert_eq!(package["dependencies"].as_object().unwrap().len(), 3);
        assert!(
            reduced["packages"]
                .get("node_modules/@apollo/client")
                .is_some()
        );
        assert!(reduced["packages"].get("node_modules/next").is_none());
        assert!(reduced["packages"].get("node_modules/react").is_none());
        let plan = preview(false, false);
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        assert_eq!(plan["positive"], plan["locale_negative"]["command"]);
        assert_eq!(plan["locale_negative"]["expected_failure"], LOCALE_FAILURE);
        assert!(include_str!("../fba/storefront_reader.rs.in").contains(LOCALE_MARKER));
        assert!(SCRIPT.contains(LOCALE_FAILURE));
        syn::parse_file(SOURCE).unwrap();
        syn::parse_file(BRIDGE).unwrap();
    }
}
