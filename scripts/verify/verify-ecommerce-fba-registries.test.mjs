import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import test from 'node:test';

import {
  EcommerceFbaRegistryVerificationError,
  verifyEcommerceFbaRegistries,
} from './verify-ecommerce-fba-registries.mjs';

const moduleSlug = 'pricing';

const createFixtureRoot = ({
  mutateRegistry, mutateCommerceRegistry, apiDependency = 'rustok-api.workspace = true',
} = {}) => {
  const rootPath = mkdtempSync(join(tmpdir(), 'rustok-ecommerce-fba-'));
  const write = (relativePath, content) => {
    const fullPath = join(rootPath, ...relativePath.split('/'));
    mkdirSync(fullPath.slice(0, fullPath.lastIndexOf(sep)), { recursive: true });
    writeFileSync(fullPath, content);
  };

  const registry = {
    schema_version: 1,
    module: moduleSlug,
    role: 'provider',
    status: 'boundary_ready',
    contract_id: 'pricing.read_projection',
    ports: [
      {
        name: 'PricingReadPort',
        owner: moduleSlug,
        operations: ['resolve_product_price'],
        context: 'rustok_api::ports::PortContext',
        error: 'rustok_api::ports::PortError',
        idempotency_required: false,
        deadline_required: true,
      },
    ],
    consumers: [
      {
        module: 'commerce',
        profile: 'checkout_pricing_projection',
        degraded_modes: ['use_cart_price_snapshot'],
        fallback_profiles: ['embedded_native', 'graphql_checkout_compat'],
      },
    ],
    evidence: {
      local_plan: 'crates/modules/rustok-pricing/docs/implementation-plan.md',
      central_board: 'docs/modules/registry.md',
      verifier: 'scripts/verify/verify-ecommerce-fba-registries.mjs',
    },
    in_process_provider_impl: {
      service: 'PricingService',
      source: 'crates/modules/rustok-pricing/src/ports.rs',
      status: 'implemented',
    },
    contract_tests: {
      status: 'planned_cases_locked',
      source: 'crates/modules/rustok-pricing/contracts/pricing-fba-registry.json',
      runner: 'scripts/verify/verify-ecommerce-fba-registries.mjs',
      profiles: ['in_process', 'remote_adapter_placeholder'],
      cases: [
        {
          operation: 'resolve_product_price',
          profiles: ['in_process', 'remote_adapter_placeholder'],
          assertions: ['typed_port_error_mapping', 'context_deadline_preserved'],
        },
      ],
      fallback_smoke: {
        status: 'planned',
        profiles: ['embedded_native', 'graphql_checkout_compat'],
        degraded_modes: ['use_cart_price_snapshot'],
      },
    },
  };

  mutateRegistry?.(registry);

  const commerceRegistry = {
    schema_version: 1,
    module: 'commerce',
    role: 'orchestrator_consumer',
    status: 'in_progress',
    contract_id: 'commerce.checkout_orchestration',
    providers: [
      {
        module: moduleSlug,
        contract_id: registry.contract_id,
        registry: 'crates/modules/rustok-pricing/contracts/pricing-fba-registry.json',
        ports: ['PricingReadPort'],
        profiles: ['checkout_pricing_projection'],
        fallback_profiles: ['embedded_native', 'graphql_checkout_compat'],
        degraded_modes: ['use_cart_price_snapshot'],
        ...(registry.provider_spi
          ? {
              provider_spi: {
                required: true,
                default_provider_id: registry.provider_spi.default_provider_id,
                lifecycle_owner_service: registry.provider_spi.lifecycle_owner_service,
              },
            }
          : {}),
      },
    ],
    evidence: {
      local_plan: 'crates/modules/rustok-commerce/docs/implementation-plan.md',
      central_board: 'docs/modules/registry.md',
      verifier: 'scripts/verify/verify-ecommerce-fba-registries.mjs',
    },
  };

  mutateCommerceRegistry?.(commerceRegistry);

  write('docs/modules/registry.md', '| `pricing` | admin + storefront | `in_progress` | `in_progress` | `core_transport_ui` | `crates/modules/rustok-pricing/docs/implementation-plan.md` (`crates/modules/rustok-pricing/contracts/pricing-fba-registry.json`) |\n| `commerce` | admin + storefront | `in_progress` | `in_progress` | `core_transport_ui` | `crates/modules/rustok-commerce/docs/implementation-plan.md` (`crates/modules/rustok-commerce/contracts/commerce-fba-registry.json`) |\n');
  write('crates/modules/rustok-pricing/contracts/pricing-fba-registry.json', `${JSON.stringify(registry, null, 2)}\n`);
  write('crates/modules/rustok-pricing/docs/implementation-plan.md', '# Plan\n- FBA status: `boundary_ready`\n`pricing-fba-registry.json`\n');
  write('crates/modules/rustok-pricing/rustok-module.toml', '[fba.provider]\nregistry = "contracts/pricing-fba-registry.json"\ncontract_id = "pricing.read_projection"\ncontext = "rustok_api::ports::PortContext"\nerror = "rustok_api::ports::PortError"\n');
  write('crates/modules/rustok-pricing/Cargo.toml', `[dependencies]\n${apiDependency}\n`);
  write('crates/modules/rustok-pricing/src/lib.rs', 'pub mod ports;\npub use ports::*;\n');
  write('crates/modules/rustok-pricing/src/ports.rs', 'use rustok_api::{PortCallPolicy, PortContext, PortError};\ntrait PricingReadPort {\n  fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError>;\n}\nimpl PricingReadPort for crate::PricingService { fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError> { context.require_policy(PortCallPolicy::read())?; Ok(()) } }\n');
  write('crates/modules/rustok-commerce/contracts/commerce-fba-registry.json', `${JSON.stringify(commerceRegistry, null, 2)}\n`);
  write('crates/modules/rustok-commerce/rustok-module.toml', '[fba.consumer]\nregistry = "contracts/commerce-fba-registry.json"\ncontract_id = "commerce.checkout_orchestration"\n');
  write('crates/modules/rustok-commerce/docs/implementation-plan.md', '# Plan\ncommerce-fba-registry.json\ncrates/modules/rustok-pricing/contracts/pricing-fba-registry.json\n');
  write('crates/modules/rustok-commerce/src/lib.rs', 'pub mod fba;\n');
  write('crates/modules/rustok-commerce/src/fba.rs', 'pub const COMMERCE_FBA_REGISTRY_JSON: &str = include_str!("../contracts/commerce-fba-registry.json");\n');

  return pathToFileURL(`${rootPath}/`);
};

test('verifyEcommerceFbaRegistries accepts locked contract-test metadata', () => {
  assert.doesNotThrow(() => {
    verifyEcommerceFbaRegistries({
      root: createFixtureRoot(),
      modules: [moduleSlug],
    });
  });
});

const createPublishedPortsFixture = ({ publishTrait = true, enforcePolicy = true } = {}) => {
  const root = createFixtureRoot({
    mutateRegistry(registry) {
      registry.in_process_provider_impl.source = 'crates/modules/rustok-pricing/src/catalog.rs';
    },
  });
  const owner = new URL('crates/modules/rustok-pricing/', root);
  mkdirSync(new URL('ports/src/', owner), { recursive: true });
  writeFileSync(new URL('ports/Cargo.toml', owner), '[package]\nname = "rustok-pricing-ports"\n');
  writeFileSync(new URL('ports/src/lib.rs', owner), 'pub mod ports;\npub use ports::*;\n');
  writeFileSync(new URL('ports/src/ports.rs', owner), 'use rustok_api::{PortContext, PortError};\n' +
    (publishTrait ? 'pub trait PricingReadPort {\n  fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError>;\n}\n' : ''));
  writeFileSync(new URL('src/lib.rs', owner), 'mod catalog;\n');
  writeFileSync(new URL('src/catalog.rs', owner), 'impl PricingReadPort for crate::PricingService {\n' +
    '  fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError> { ' +
    (enforcePolicy ? 'context.require_policy(PortCallPolicy::read())?; ' : '') + 'Ok(()) }\n}\n');
  return root;
};

test('registry verification accepts an optional workspace API but not a dev-only dependency', () => {
  const verify = (apiDependency) => verifyEcommerceFbaRegistries({
    root: createFixtureRoot({ apiDependency }), modules: [moduleSlug],
  });
  assert.doesNotThrow(() => verify('rustok-api = { workspace = true, optional = true }'));
  assert.throws(() => verify('[dev-dependencies]\nrustok-api.workspace = true'), {
    message: /lacks rustok-api dependency/,
  });
});

test('an unrelated published capability does not replace owner-local registry ports', () => {
  const root = createFixtureRoot();
  const owner = new URL('crates/modules/rustok-pricing/', root);
  mkdirSync(new URL('ports/src/', owner), { recursive: true });
  writeFileSync(new URL('ports/Cargo.toml', owner), '[package]\nname = "rustok-pricing-ports"\n');
  writeFileSync(new URL('ports/src/lib.rs', owner), 'pub trait StorefrontCardPriceReadPort {}\n');
  assert.doesNotThrow(() => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }));
});

test('verifyEcommerceFbaRegistries reads a published contract and its owner implementation separately', () => {
  assert.doesNotThrow(() => verifyEcommerceFbaRegistries({ root: createPublishedPortsFixture(), modules: [moduleSlug] }));
  // The legacy fixture still carries both markers; neither may substitute for the canonical sources.
  assert.throws(() => verifyEcommerceFbaRegistries({
    root: createPublishedPortsFixture({ publishTrait: false }), modules: [moduleSlug],
  }), { message: /ports\/src lacks trait PricingReadPort/ });
  assert.throws(() => verifyEcommerceFbaRegistries({
    root: createPublishedPortsFixture({ enforcePolicy: false }), modules: [moduleSlug],
  }), { message: /must enforce PortCallPolicy::read\(\)/ });
});

test('published portable split modules export their actual defining traits', () => {
  const root = createPublishedPortsFixture();
  const owner = new URL('crates/modules/rustok-pricing/ports/src/', root);
  const source = readFileSync(new URL('ports.rs', owner), 'utf8');
  writeFileSync(new URL('collection.rs', owner), source);
  writeFileSync(new URL('lib.rs', owner), 'mod collection;\npub use collection::*;\n');
  assert.doesNotThrow(() => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }));
  writeFileSync(new URL('lib.rs', owner), 'mod collection;\n');
  assert.throws(() => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    { message: /ports\/src lacks trait PricingReadPort/ });
});
test('verifyEcommerceFbaRegistries rejects fallback-smoke drift', () => {
  const root = createFixtureRoot({
    mutateRegistry(registry) {
      registry.contract_tests.fallback_smoke.profiles = ['embedded_native'];
    },
  });

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'pricing fallback smoke missing graphql_checkout_compat',
    },
  );
});

test('verifyEcommerceFbaRegistries rejects evidence drift', () => {
  const root = createFixtureRoot({
    mutateRegistry(registry) {
      registry.evidence.local_plan = 'crates/modules/rustok-pricing/docs/old-plan.md';
    },
  });

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'pricing registry local_plan evidence drift',
    },
  );
});



test('verifyEcommerceFbaRegistries rejects commerce local provider evidence drift', () => {
  const root = createFixtureRoot();
  const rootPath = fileURLToPath(root);
  writeFileSync(
    join(rootPath, 'crates/modules/rustok-commerce/docs/implementation-plan.md'),
    '# Plan\ncommerce-fba-registry.json\n',
  );

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'commerce local plan lacks provider registry evidence for pricing',
    },
  );
});

test('verifyEcommerceFbaRegistries rejects write-idempotency assertions on read-only operations', () => {
  const root = createFixtureRoot({
    mutateRegistry(registry) {
      registry.contract_tests.cases[0].assertions.push('write_idempotency_required');
    },
  });

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'pricing.resolve_product_price read-only contract test case must not require write idempotency',
    },
  );
});

test('verifyEcommerceFbaRegistries rejects missing read policy enforcement', () => {
  const root = createFixtureRoot();
  const rootPath = fileURLToPath(root);
  writeFileSync(
    join(rootPath, 'crates/modules/rustok-pricing/src/ports.rs'),
    'use rustok_api::{PortContext, PortError};\ntrait PricingReadPort {\n  fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError>;\n}\nimpl PricingReadPort for crate::PricingService { fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError> { Ok(()) } }\n',
  );

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'pricing.resolve_product_price read operation must enforce PortCallPolicy::read()',
    },
  );
});

test('verifyEcommerceFbaRegistries rejects read operations that require write semantics', () => {
  const root = createFixtureRoot();
  const rootPath = fileURLToPath(root);
  writeFileSync(
    join(rootPath, 'crates/modules/rustok-pricing/src/ports.rs'),
    'use rustok_api::{PortContext, PortError};\ntrait PricingReadPort {\n  fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError>;\n}\nimpl PricingReadPort for crate::PricingService { fn resolve_product_price(&self, context: PortContext) -> Result<(), PortError> { context.require_write_semantics()?; Ok(()) } }\n',
  );

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'pricing.resolve_product_price read operation must not require write idempotency semantics',
    },
  );
});

test('verifyEcommerceFbaRegistries rejects write operations without write semantics', () => {
  const root = createFixtureRoot({
    mutateRegistry(registry) {
      registry.ports[0].idempotency_required = true;
      registry.ports[0].operations = ['create_or_reuse_collection'];
      registry.ports[0].name = 'PaymentCollectionPort';
      registry.in_process_provider_impl.service = 'PaymentService';
      registry.contract_tests.cases = [
        {
          operation: 'create_or_reuse_collection',
          profiles: ['in_process', 'remote_adapter_placeholder'],
          assertions: ['typed_port_error_mapping', 'context_deadline_preserved', 'write_idempotency_required'],
        },
      ];
    },
  });
  const rootPath = fileURLToPath(root);
  writeFileSync(
    join(rootPath, 'crates/modules/rustok-pricing/src/ports.rs'),
    'use rustok_api::{PortContext, PortError};\ntrait PaymentCollectionPort {\n  fn create_or_reuse_collection(&self, context: PortContext) -> Result<(), PortError>;\n}\nimpl PaymentCollectionPort for crate::PaymentService { fn create_or_reuse_collection(&self, context: PortContext) -> Result<(), PortError> { context.require_policy(PortCallPolicy::read())?; Ok(()) } }\n',
  );

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'pricing.create_or_reuse_collection write operation must enforce write idempotency/deadline semantics',
    },
  );
});

test('Pricing rejects stale IDs and duplicate version fields in the provider or consumer', () => {
  const cases = [
    { mutateRegistry(entry) { entry.contract_id += '.v1'; } },
    { mutateRegistry(entry) { entry.contract_version = `${entry.contract_id}.v1`; } },
    { mutateCommerceRegistry(registry) { registry.providers[0].contract_id += '.v1'; } },
    { mutateCommerceRegistry(registry) {
      const entry = registry.providers[0];
      entry.contract_version = `${entry.contract_id}.v1`;
    } },
  ];
  for (const fixture of cases) {
    const root = createFixtureRoot(fixture);
    assert.throws(() => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }), {
      name: EcommerceFbaRegistryVerificationError.name,
      message: /pricing.*contract identity drift/,
    });
  }
});


const providerSpiMetadata = (overrides = {}) => ({
  status: 'manual_baseline_locked',
  source: 'crates/modules/rustok-pricing/src/providers.rs',
  default_provider_id: 'manual',
  lifecycle_owner_service: 'PricingService',
  operations: ['authorize'],
  capabilities: ['authorize'],
  side_effect_boundary: 'provider adapters execute external effects; PricingService owns persisted lifecycle transitions',
  webhook_ingress: {
    status: 'planned',
    idempotency_required: true,
    replay_required: true,
  },
  ...overrides,
});

const createProviderSpiFixtureRoot = ({ providerSpi = providerSpiMetadata(), mutateCommerceRegistry } = {}) =>
  createFixtureRoot({
    mutateRegistry(registry) {
      registry.provider_spi = providerSpi;
    },
    mutateCommerceRegistry,
  });

const compliantProviderSource = 'pub const MANUAL_PROVIDER_ID: &str = "manual";\npub struct PricingProviderCapabilities { pub authorize: bool }\npub struct PricingProviderOperationRequest { pub idempotency_key: Option<String> }\npub trait PricingProvider: Send + Sync { fn descriptor(&self); async fn authorize(&self, request: PricingProviderOperationRequest); }\n';

const writeProviderSpiFixtureFiles = (root, providerSource = compliantProviderSource) => {
  const rootPath = fileURLToPath(root);
  writeFileSync(
    join(rootPath, 'crates/modules/rustok-pricing/src/lib.rs'),
    'pub mod ports;\npub use ports::*;\npub mod providers;\npub use providers::*;\n',
  );
  writeFileSync(
    join(rootPath, 'crates/modules/rustok-pricing/rustok-module.toml'),
    '[fba.provider]\nregistry = "contracts/pricing-fba-registry.json"\ncontract_id = "pricing.read_projection"\ncontext = "rustok_api::ports::PortContext"\nerror = "rustok_api::ports::PortError"\n',
  );
  writeFileSync(join(rootPath, 'crates/modules/rustok-pricing/src/providers.rs'), providerSource);
};

const expectProviderSpiFailure = ({ providerSpi = providerSpiMetadata(), providerSource = compliantProviderSource, message }) => {
  const root = createProviderSpiFixtureRoot({ providerSpi });
  writeProviderSpiFixtureFiles(root, providerSource);

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message,
    },
  );
};

test('verifyEcommerceFbaRegistries verifies provider SPI source markers when registry declares provider_spi', () => {
  const root = createProviderSpiFixtureRoot();
  writeProviderSpiFixtureFiles(root);

  assert.doesNotThrow(() => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }));
});

test('verifyEcommerceFbaRegistries rejects provider SPI operations missing from source', () => {
  expectProviderSpiFailure({
    providerSource: 'pub const MANUAL_PROVIDER_ID: &str = "manual";\npub struct PricingProviderCapabilities { pub authorize: bool }\npub struct PricingProviderOperationRequest { pub idempotency_key: Option<String> }\npub trait PricingProvider: Send + Sync { fn descriptor(&self); }\n',
    message: 'pricing provider SPI source lacks operation authorize',
  });
});

test('verifyEcommerceFbaRegistries rejects provider SPI sources outside owner module before reading them', () => {
  const root = createProviderSpiFixtureRoot({
    providerSpi: providerSpiMetadata({ source: 'apps/server/src/payment_providers.rs' }),
  });
  const rootPath = fileURLToPath(root);
  writeFileSync(
    join(rootPath, 'crates/modules/rustok-pricing/rustok-module.toml'),
    '[fba.provider]\nregistry = "contracts/pricing-fba-registry.json"\ncontract_id = "pricing.read_projection"\ncontext = "rustok_api::ports::PortContext"\nerror = "rustok_api::ports::PortError"\n',
  );

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'pricing provider SPI source must stay module-owned',
    },
  );
});

test('verifyEcommerceFbaRegistries rejects provider SPI lifecycle ownership drift', () => {
  expectProviderSpiFailure({
    providerSpi: providerSpiMetadata({
      lifecycle_owner_service: 'CommerceService',
      side_effect_boundary: 'provider adapters execute external effects; CommerceService owns persisted lifecycle transitions',
    }),
    message: 'pricing provider SPI lifecycle_owner_service must be PricingService',
  });
});

test('verifyEcommerceFbaRegistries rejects commerce provider SPI consumer metadata drift', () => {
  const root = createProviderSpiFixtureRoot({
    providerSpi: providerSpiMetadata(),
    mutateCommerceRegistry(commerceRegistry) {
      commerceRegistry.providers[0].provider_spi.lifecycle_owner_service = 'CommerceService';
    },
  });
  writeProviderSpiFixtureFiles(root);

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'commerce provider pricing provider SPI lifecycle owner drift',
    },
  );
});

test('provider default follows an exact imported portable owner constant', () => {
  const root = createProviderSpiFixtureRoot();
  const owner = new URL('crates/modules/rustok-pricing/ports/src/', root);
  mkdirSync(owner, { recursive: true });
  writeFileSync(new URL('lib.rs', owner), 'mod constants;\npub use constants::*;\n');
  const constants = new URL('constants.rs', owner);
  writeFileSync(constants, 'pub const MANUAL_PRICING_PROVIDER_ID: &str = "manual";\n');
  const imported = compliantProviderSource.replace(
    'pub const MANUAL_PROVIDER_ID: &str = "manual";',
    'pub use rustok_pricing_ports::MANUAL_PRICING_PROVIDER_ID;\nfn default_id() -> String { MANUAL_PRICING_PROVIDER_ID.to_string() }',
  );
  writeProviderSpiFixtureFiles(root, imported);
  const verify = () => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] });
  assert.doesNotThrow(verify);
  writeFileSync(constants, 'pub const MANUAL_PRICING_PROVIDER_ID: &str = "wrong";\n');
  assert.throws(verify, { message: /provider SPI source lacks default provider id manual/ });
});
test('verifyEcommerceFbaRegistries rejects provider SPI default provider id drift', () => {
  expectProviderSpiFailure({
    providerSource: 'pub const STRIPE_PROVIDER_ID: &str = "stripe";\npub struct PricingProviderCapabilities { pub authorize: bool }\npub struct PricingProviderOperationRequest { pub idempotency_key: Option<String> }\npub trait PricingProvider: Send + Sync { fn descriptor(&self); async fn authorize(&self, request: PricingProviderOperationRequest); }\n',
    message: 'pricing provider SPI source lacks default provider id manual',
  });
});

test('verifyEcommerceFbaRegistries rejects provider SPI capability fields missing from source', () => {
  expectProviderSpiFailure({
    providerSource: 'pub const MANUAL_PROVIDER_ID: &str = "manual";\npub struct PricingProviderCapabilities { pub capture: bool }\npub struct PricingProviderOperationRequest { pub idempotency_key: Option<String> }\npub trait PricingProvider: Send + Sync { fn descriptor(&self); async fn authorize(&self, request: PricingProviderOperationRequest); }\n',
    message: 'pricing provider SPI source lacks bool capability field authorize',
  });
});

const createOrderFixtureRoot = ({ withImplMetadata = false, withOwnerImpl = false, runtimeVerified = false } = {}) => {
  const rootPath = mkdtempSync(join(tmpdir(), 'rustok-order-fba-'));
  const write = (relativePath, content) => {
    const fullPath = join(rootPath, ...relativePath.split('/'));
    mkdirSync(fullPath.slice(0, fullPath.lastIndexOf(sep)), { recursive: true });
    writeFileSync(fullPath, content);
  };

  const registry = {
    schema_version: 1,
    module: 'order',
    role: 'provider',
    status: 'in_progress',
    contract_id: 'order.checkout_completion',
    ports: [
      {
        name: 'CheckoutCompletionPort',
        owner: 'order',
        operations: ['complete_checkout', 'read_checkout_result', 'read_order_status'],
        context: 'rustok_api::ports::PortContext',
        error: 'rustok_api::ports::PortError',
        idempotency_required: true,
        deadline_required: true,
        read_operations: ['read_checkout_result', 'read_order_status'],
        write_operations: ['complete_checkout'],
      },
    ],
    consumers: [
      {
        module: 'commerce',
        profile: 'checkout_completion_orchestration',
        degraded_modes: ['show_completion_retry'],
        fallback_profiles: ['embedded_native'],
      },
    ],
    evidence: {
      local_plan: 'crates/modules/rustok-order/docs/implementation-plan.md',
      central_board: 'docs/modules/registry.md',
      verifier: 'scripts/verify/verify-ecommerce-fba-registries.mjs',
    },
    contract_tests: {
      status: 'planned_cases_locked',
      source: 'crates/modules/rustok-order/contracts/order-fba-registry.json',
      runner: 'scripts/verify/verify-ecommerce-fba-registries.mjs',
      profiles: ['in_process', 'remote_adapter_placeholder'],
      cases: [
        { operation: 'complete_checkout', profiles: ['in_process', 'remote_adapter_placeholder'], assertions: ['typed_port_error_mapping', 'context_deadline_preserved', 'write_idempotency_required'] },
        { operation: 'read_checkout_result', profiles: ['in_process', 'remote_adapter_placeholder'], assertions: ['typed_port_error_mapping', 'context_deadline_preserved'] },
        { operation: 'read_order_status', profiles: ['in_process', 'remote_adapter_placeholder'], assertions: ['typed_port_error_mapping', 'context_deadline_preserved'] },
      ],
      fallback_smoke: {
        status: 'planned',
        profiles: ['embedded_native'],
        degraded_modes: ['show_completion_retry'],
      },
    },
  };

  if (withImplMetadata) {
    registry.in_process_provider_impl = {
      service: 'OrderService',
      source: 'crates/modules/rustok-order/src/ports.rs',
      status: 'implemented',
    };
  }
  if (runtimeVerified) {
    registry.runtime_evidence = {
      checkout_completion_owner_path: { status: 'runtime_verified' },
    };
  }

  const implSource = withOwnerImpl
    ? '\nimpl CheckoutCompletionPort for crate::OrderService {\n  fn complete_checkout(&self, context: PortContext) -> Result<(), PortError> { context.require_write_semantics()?; Ok(()) }\n  fn read_checkout_result(&self, context: PortContext) -> Result<(), PortError> { context.require_policy(PortCallPolicy::read())?; Ok(()) }\n  fn read_order_status(&self, context: PortContext) -> Result<(), PortError> { context.require_policy(PortCallPolicy::read())?; Ok(()) }\n}\n'
    : '';

  write('docs/modules/registry.md', '| `order` | admin + storefront | `in_progress` | `in_progress` | `core_transport_ui` | `crates/modules/rustok-order/docs/implementation-plan.md` (`crates/modules/rustok-order/contracts/order-fba-registry.json`) |\n| `commerce` | admin + storefront | `in_progress` | `in_progress` | `core_transport_ui` | `crates/modules/rustok-commerce/docs/implementation-plan.md` (`crates/modules/rustok-commerce/contracts/commerce-fba-registry.json`) |\n');
  write('crates/modules/rustok-order/contracts/order-fba-registry.json', `${JSON.stringify(registry, null, 2)}\n`);
  write('crates/modules/rustok-order/docs/implementation-plan.md', '# Plan\n- FBA status: `in_progress`\n`order-fba-registry.json`\n');
  write('crates/modules/rustok-order/rustok-module.toml', '[fba.provider]\nregistry = "contracts/order-fba-registry.json"\ncontract_id = "order.checkout_completion"\ncontext = "rustok_api::ports::PortContext"\nerror = "rustok_api::ports::PortError"\n');
  write('crates/modules/rustok-order/Cargo.toml', '[dependencies]\nrustok-api.workspace = true\n');
  write('crates/modules/rustok-order/src/lib.rs', 'pub mod ports;\npub use ports::*;\n');
  write('crates/modules/rustok-order/src/ports.rs', `use rustok_api::{PortContext, PortError};\ntrait CheckoutCompletionPort {\n  fn complete_checkout(&self, context: PortContext) -> Result<(), PortError>;\n  fn read_checkout_result(&self, context: PortContext) -> Result<(), PortError>;\n  fn read_order_status(&self, context: PortContext) -> Result<(), PortError>;\n}\n${implSource}`);

  const commerceRegistry = {
    schema_version: 1,
    module: 'commerce',
    role: 'orchestrator_consumer',
    status: 'in_progress',
    contract_id: 'commerce.checkout_orchestration',
    providers: [
      {
        module: 'order',
        contract_id: registry.contract_id,
        registry: 'crates/modules/rustok-order/contracts/order-fba-registry.json',
        ports: ['CheckoutCompletionPort'],
        profiles: ['checkout_completion_orchestration'],
        fallback_profiles: ['embedded_native'],
        degraded_modes: ['show_completion_retry'],
      },
    ],
    evidence: {
      local_plan: 'crates/modules/rustok-commerce/docs/implementation-plan.md',
      central_board: 'docs/modules/registry.md',
      verifier: 'scripts/verify/verify-ecommerce-fba-registries.mjs',
    },
  };
  write('crates/modules/rustok-commerce/contracts/commerce-fba-registry.json', `${JSON.stringify(commerceRegistry, null, 2)}\n`);
  write('crates/modules/rustok-commerce/rustok-module.toml', '[fba.consumer]\nregistry = "contracts/commerce-fba-registry.json"\ncontract_id = "commerce.checkout_orchestration"\n');
  write('crates/modules/rustok-commerce/docs/implementation-plan.md', '# Plan\ncommerce-fba-registry.json\ncrates/modules/rustok-order/contracts/order-fba-registry.json\n');
  write('crates/modules/rustok-commerce/src/lib.rs', 'pub mod fba;\n');
  write('crates/modules/rustok-commerce/src/fba.rs', 'pub const COMMERCE_FBA_REGISTRY_JSON: &str = include_str!("../contracts/commerce-fba-registry.json");\n');

  return pathToFileURL(`${rootPath}/`);
};

test('verifyEcommerceFbaRegistries rejects premature order in-process metadata without runtime evidence', () => {
  const root = createOrderFixtureRoot({ withImplMetadata: true, withOwnerImpl: true });

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: ['order'] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'order CheckoutCompletionPort in-process implementation requires runtime_verified checkout_completion_owner_path evidence',
    },
  );
});

test('verifyEcommerceFbaRegistries rejects premature order source impl without registry metadata', () => {
  const root = createOrderFixtureRoot({ withOwnerImpl: true });

  assert.throws(
    () => verifyEcommerceFbaRegistries({ root, modules: ['order'] }),
    {
      name: EcommerceFbaRegistryVerificationError.name,
      message: 'order CheckoutCompletionPort in-process implementation requires runtime_verified checkout_completion_owner_path evidence',
    },
  );
});

test('Order checkout completion uses one current owner and consumer ID', () => {
  const root = createOrderFixtureRoot();
  try {
    const verify = () => verifyEcommerceFbaRegistries({ root, modules: ['order'] });
    assert.doesNotThrow(verify);
    const consumerPath = new URL('crates/modules/rustok-commerce/contracts/commerce-fba-registry.json', root);
    const commerce = JSON.parse(readFileSync(consumerPath, 'utf8'));
    const provider = commerce.providers.find((entry) => entry.module === 'order');
    const current = provider.contract_id;
    provider.contract_id = `${current}.v1`;
    writeFileSync(consumerPath, JSON.stringify(commerce));
    assert.throws(verify, /commerce provider order contract identity drift/);
    provider.contract_id = current;
    provider.contract_version = `${current}.v1`;
    writeFileSync(consumerPath, JSON.stringify(commerce));
    assert.throws(verify, /commerce provider order contract identity drift/);
  } finally {
    rmSync(fileURLToPath(root), { recursive: true, force: true });
  }
});

test('Commerce uses one current checkout orchestration ID', () => {
  for (const mutateCommerceRegistry of [
    (entry) => { entry.contract_id += '.fba.v1'; },
    (entry) => { entry.contract_version = entry.contract_id; },
  ]) {
    const root = createFixtureRoot({ mutateCommerceRegistry });
    try {
      assert.throws(() => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
        /commerce consumer registry contract identity drift/);
    } finally {
      rmSync(fileURLToPath(root), { recursive: true, force: true });
    }
  }
  const root = createFixtureRoot();
  try {
    const manifestPath = new URL('crates/modules/rustok-commerce/rustok-module.toml', root);
    const manifest = readFileSync(manifestPath, 'utf8');
    for (const broken of [
      manifest.replace('contract_id', 'contract_version'),
      manifest + 'contract_version = "commerce.checkout_orchestration"\n',
    ]) {
      writeFileSync(manifestPath, broken);
      assert.throws(() => verifyEcommerceFbaRegistries({ root, modules: [moduleSlug] }),
        /commerce manifest consumer contract identity drift/);
    }
  } finally {
    rmSync(fileURLToPath(root), { recursive: true, force: true });
  }
});
