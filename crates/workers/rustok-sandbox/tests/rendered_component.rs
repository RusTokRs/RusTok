#![cfg(feature = "wasm-component")]

use std::{fs, path::PathBuf};

use rustok_sandbox::{
    ExecutionPhase, LocalSandboxExpectation, LocalSandboxHarness, LocalSandboxScenario,
    LocalSandboxScenarioOutcome, LocalSandboxScenarioResult, SandboxContext, SandboxError,
    SandboxExecutorKind, SandboxPayload, SandboxRequest, SandboxSubject,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the exact rendered WASI P2 component from the CI fixture"]
async fn rendered_component_executes_scenario_and_denies_ungranted_capability() {
    assert_eq!(
        std::env::var("RUSTOK_RENDERED_COMPONENT_CI")
            .ok()
            .as_deref(),
        Some("1")
    );
    let root = PathBuf::from(std::env::var_os("RUNNER_TEMP").expect("CI temp directory"))
        .canonicalize()
        .unwrap();
    let source = root.join("rendered-module-component");
    let component =
        root.join("rendered-module-component-target/wasm32-wasip2/release/contract_module.wasm");
    let metadata = fs::symlink_metadata(&component).unwrap();
    assert!(metadata.is_file() && metadata.len() <= 64 * 1024 * 1024);
    let bytes = fs::read(component).unwrap();
    let component_sha256 = hex::encode(Sha256::digest(&bytes));
    let digest = format!("sha256:{component_sha256}");
    let manifest: Value =
        serde_json::from_slice(&fs::read(source.join("module-artifact.json")).unwrap()).unwrap();
    let scenario =
        LocalSandboxScenario::parse(&fs::read(source.join("tests/sandbox-scenario.json")).unwrap())
            .expect("read exact rendered scenario");
    let scenario_digest = scenario.canonical_digest().unwrap();

    let harness = LocalSandboxHarness::wasm_component().expect("real Wasmtime executor");
    scenario.configure(&harness.fixtures()).unwrap();

    let installation = Uuid::new_v4();
    let request_for = |selected: &LocalSandboxScenario| SandboxRequest {
        subject: SandboxSubject::ModuleArtifact {
            installation_id: installation,
            slug: manifest["slug"].as_str().unwrap().to_owned(),
            version: manifest["version"].as_str().unwrap().to_owned(),
            digest: digest.clone(),
        },
        context: SandboxContext::new(ExecutionPhase::Test),
        payload: SandboxPayload {
            executor: SandboxExecutorKind::WasmComponent,
            media_type: "application/vnd.rustok.wasm.component.v1+wasm".to_owned(),
            digest: digest.clone(),
            runtime_abi: manifest["runtime_abi"].as_str().unwrap().to_owned(),
            entrypoint: manifest["entrypoint"].as_str().unwrap().to_owned(),
            bytes: bytes.clone(),
        },
        input: selected.input.clone(),
        rhai_scope: None,
        policy: selected.policy.clone(),
    };

    // Execute the authored scenario twice through the same harness, which
    // reuses the compiled component but creates request-private stores.
    let mut fuel = Vec::new();
    let mut memory = Vec::new();
    let mut calls = Vec::new();
    for _ in 0..2 {
        let request = request_for(&scenario);
        let execution = request.context.execution_id;
        let evaluated = scenario.evaluate(harness.execute(request).await).unwrap();
        let comparison = scenario.comparison(&evaluated).unwrap();
        assert_eq!(comparison.scenario_digest, scenario_digest);
        assert_eq!(comparison.result, LocalSandboxScenarioResult::Success);
        let LocalSandboxScenarioOutcome::Success(outcome) = evaluated else {
            panic!("expected the rendered scenario to succeed");
        };
        assert_eq!(outcome.execution_id, execution);
        assert_eq!(outcome.metrics.capability_calls, 1);
        fuel.push(outcome.metrics.instructions_consumed.unwrap());
        memory.push(outcome.metrics.peak_memory_bytes.unwrap());
        calls.push(outcome.metrics.capability_calls);
    }

    // A configured fixture response cannot grant a capability by itself.
    let mut refused = request_for(&scenario);
    refused.policy.grants.clear();
    let error = harness.execute(refused).await.unwrap_err();
    assert!(
        matches!(error, SandboxError::Trap(ref message) if message.starts_with("CAPABILITY_DENIED:")),
        "expected the guest to propagate the broker grant refusal"
    );

    // A grant for another topic cannot authorize this guest's actual event.
    let mut refused = request_for(&scenario);
    assert_eq!(refused.policy.grants.len(), 1);
    refused.policy.grants[0].constraints = json!({
        "topics": ["module.other.executed"],
        "operations": ["publish"]
    });
    let error = harness.execute(refused).await.unwrap_err();
    assert!(
        matches!(error, SandboxError::Trap(ref message) if message.starts_with("CAPABILITY_CONSTRAINT_DENIED:") && message.contains("event topic is not allowed")),
        "expected the guest to propagate the broker topic refusal"
    );

    // A derived synthetic UTF-8 payload exercises multiple linear-memory
    // allocations and growth after the denied executions. Stay under the
    // original broker byte ceiling; do not change the source or its grant.
    let mut larger = scenario.clone();
    larger.input = json!({ "message": "guest-\u{1f30d}".repeat(4096) });
    larger.expectation = LocalSandboxExpectation::Success {
        output: larger.input.clone(),
    };
    larger.validate().unwrap();
    let request = request_for(&larger);
    let execution = request.context.execution_id;
    let evaluated = larger.evaluate(harness.execute(request).await).unwrap();
    let comparison = larger.comparison(&evaluated).unwrap();
    assert_eq!(comparison.result, LocalSandboxScenarioResult::Success);
    assert_ne!(comparison.scenario_digest, scenario_digest);
    let LocalSandboxScenarioOutcome::Success(outcome) = evaluated else {
        panic!("expected the larger scenario to succeed");
    };
    assert_eq!(outcome.execution_id, execution);
    assert_eq!(outcome.metrics.capability_calls, 1);
    fuel.push(outcome.metrics.instructions_consumed.unwrap());
    memory.push(outcome.metrics.peak_memory_bytes.unwrap());
    calls.push(outcome.metrics.capability_calls);
    assert!(
        memory[2] > memory[0].max(memory[1]),
        "the larger round trip must exercise actual linear-memory growth"
    );
    assert!(
        fuel.iter()
            .all(|&count| count > 0 && count <= scenario.policy.limits.instruction_budget)
    );
    assert!(
        memory
            .iter()
            .all(|&count| count <= scenario.policy.limits.max_memory_bytes)
    );

    println!(
        "rendered-sandbox: {}",
        json!({
            "component_sha256": component_sha256,
            "scenario_digest": scenario_digest,
            "larger_scenario_digest": comparison.scenario_digest,
            "exact_successes": 2,
            "larger_successes": 1,
            "denials": ["CAPABILITY_DENIED", "CAPABILITY_CONSTRAINT_DENIED"],
            "capability_calls": calls,
            "instructions_consumed": fuel,
            "peak_memory_bytes": memory,
        })
    );
}
