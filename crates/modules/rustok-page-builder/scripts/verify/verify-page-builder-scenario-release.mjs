import { readFile } from 'node:fs/promises';
import process from 'node:process';

const root = process.cwd();
const read = (path) => readFile(`${root}/${path}`, 'utf8');

const [
  domainFacade,
  releaseCore,
  releaseContract,
  scenarioApi,
  pageBuilderLib,
  releaseApi,
  flyService,
  adminHost,
  adminCanvas,
  regressionPanel,
  serviceTests,
] = await Promise.all([
  read('crates/modules/rustok-page-builder/src/domain.rs'),
  read('crates/modules/rustok-page-builder/src/domain/runtime_scenario_release.rs'),
  read('crates/modules/rustok-page-builder/ports/src/scenario/release.rs'),
  read('crates/modules/rustok-page-builder/ports/src/scenario/api.rs'),
  read('crates/modules/rustok-page-builder/src/lib.rs'),
  read('crates/modules/rustok-page-builder/src/runtime_scenario_release.rs'),
  read('crates/modules/rustok-page-builder/src/adapters/fly_service.rs'),
  read('crates/modules/rustok-page-builder/admin/src/ui/leptos.rs'),
  read('crates/modules/rustok-page-builder/admin/src/editor/modular_canvas.rs'),
  read('crates/modules/rustok-page-builder/admin/src/editor/runtime_scenario_regression.rs'),
  read('crates/modules/rustok-page-builder/tests/runtime_scenario_release.rs'),
]);

const required = [
  [domainFacade, 'mod runtime_scenario_release;', 'release module is not registered in the Page Builder domain'],
  [domainFacade, 'pub use runtime_scenario_release::{', 'domain release API is not exported'],
  [releaseContract, 'FLY_RUNTIME_SCENARIO_RELEASE_BASELINE', 'release baseline format marker is missing'],
  [releaseCore, 'pub fn evaluate_runtime_scenario_release', 'native release evaluator is missing'],
  [releaseCore, 'evaluate_runtime_scenario_release_with(baseline, policy', 'native evaluator must select the shared policy'],
  [releaseContract, 'pub fn evaluate_runtime_scenario_release_with', 'portable policy evaluator is missing'],
  [releaseContract, 'snapshot_has_valid_hash', 'snapshot integrity validation is missing'],
  [releaseContract, 'RuntimeScenarioReleaseMode::BlockBroken', 'broken regression policy is missing'],
  [pageBuilderLib, 'pub mod runtime_scenario_release;', 'consumer release API is not exported'],
  [scenarioApi, 'pub trait PageBuilderRuntimeScenarioReleasePort', 'portable scenario evaluator contract is missing'],
  [releaseApi, 'impl PageBuilderRuntimeScenarioReleasePort for PageBuilderRuntimeScenarioReleaseInspector', 'native inspector entry point is missing'],
  [releaseApi, 'evaluate_runtime_scenario_release(', 'native inspector does not invoke the real evaluator'],
  [scenarioApi, 'pub trait PageBuilderScenarioBaselineStore', 'baseline persistence port is missing'],
  [scenarioApi, 'SCENARIO_REGRESSION_BLOCKED', 'stable release error code is missing'],
  [flyService, 'with_scenario_release_gate', 'Fly service release gate builder is missing'],
  [flyService, '.load_scenario_baseline(context, &input.page_id)', 'publish does not load the persisted baseline'],
  [flyService, 'if !evaluation.allowed', 'publish does not reject failed release evaluation'],
  [adminHost, 'with_runtime_scenario_baseline', 'admin host cannot receive a persisted baseline'],
  [adminHost, 'on_runtime_scenario_baseline', 'admin host cannot persist baseline changes'],
  [adminCanvas, 'initial_baseline=runtime_scenario_baseline', 'admin baseline is not mounted'],
  [regressionPanel, 'capture_runtime_scenario_baseline', 'admin does not capture release baselines'],
  [regressionPanel, 'callback.run(PageBuilderScenarioBaselineChange::save', 'admin does not emit baseline persistence changes'],
  [serviceTests, 'broken_regression_blocks_before_project_write', 'blocked-write regression test is missing'],
  [serviceTests, 'assert_eq!(writes.load(Ordering::SeqCst), 0)', 'blocked publish does not assert zero writes'],
];

const failures = required
  .filter(([source, marker]) => !source.includes(marker))
  .map(([, , message]) => message);

const gateIndex = flyService.indexOf('evaluate_runtime_scenario_release');
const saveIndex = flyService.indexOf('.save_project(');
if (gateIndex < 0 || saveIndex < 0 || gateIndex > saveIndex) {
  failures.push('scenario release gate must run before project persistence');
}

if ([releaseCore, releaseContract].some((source) => source.includes('eval(') || source.includes('Function('))) {
  failures.push('scenario release evaluation must not execute scripts');
}

if (failures.length > 0) {
  console.error('Page Builder scenario release verification failed:');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log('Page Builder scenario release wiring verified.');
