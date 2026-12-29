import {
  currentEcommerceContractId, ecommerceProviderContractId, matchesEcommerceProviderContract,
} from './lib/ecommerce-fba-contract.mjs';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { reExportedNames, requirePortSurface } from './lib/rust-public-surface.mjs';

export const ecommerceFbaModules = ['payment', 'fulfillment', 'order', 'pricing', 'inventory', 'product', 'customer', 'cart'];
const boundaryReadyProviderSpiModules = new Set(['payment', 'fulfillment']);

const expectedEcommerceFbaStatus = ({ module, registry }) => {
  // Temporary 2026-07-13 policy records static owner/consumer readiness
  // without requiring a local compiled runtime proof.
  if (registry.status === 'boundary_ready') return 'boundary_ready';
  if (boundaryReadyProviderSpiModules.has(module)) return 'boundary_ready';
  if (
    module === 'product' &&
    registry.evidence?.runtime_fallback_smoke ===
      'crates/modules/rustok-product/contracts/evidence/product-runtime-fallback-smoke.json'
  ) {
    return 'boundary_ready';
  }
  if (module === 'order' && registry.runtime_evidence?.checkout_completion_owner_path?.status === 'runtime_verified') {
    return 'boundary_ready';
  }
  if (module === 'cart' && registry.runtime_evidence?.checkout_provider_consumer_paths?.status === 'runtime_verified') {
    return 'boundary_ready';
  }
  return 'in_progress';
};

export class EcommerceFbaRegistryVerificationError extends Error {
  constructor(message) {
    super(message);
    this.name = 'EcommerceFbaRegistryVerificationError';
  }
}

const defaultRoot = new URL('../../', import.meta.url);

const createReader = (root) => (path) => readFileSync(new URL(path, root), 'utf8');
const readPortModule = (root, sourceDir) => {
  const filePath = `${sourceDir}/ports.rs`;
  if (existsSync(new URL(filePath, root))) return readFileSync(new URL(filePath, root), 'utf8');
  const dirPath = `${sourceDir}/ports`;
  if (existsSync(new URL(dirPath, root))) {
    const dirUrl = new URL(dirPath, root);
    return readdirSync(dirUrl)
      .filter((file) => file.endsWith('.rs'))
      .map((file) => readFileSync(new URL(`${dirPath}/${file}`, root), 'utf8'))
      .join('\n');
  }
  return null;
};

// Portable packages may define their contracts at the root or in private
// modules re-exported at the root. Do not require a redundant ports.rs
// facade, and do not accept a trait in an unexported source file.
const readPublishedPortSurface = (root, sourceDir, registry) => {
  const lib = readFileSync(new URL(`${sourceDir}/lib.rs`, root), 'utf8');
  const sources = [lib];
  const exported = new Set();
  const declared = (source, name) =>
    new RegExp(`\\bpub\\s+trait\\s+${escapeRegExp(name)}\\b`).test(source);
  const required = registry.ports?.map(port => port.name) ?? [];
  for (const name of required) if (declared(lib, name)) exported.add(name);
  for (const match of lib.matchAll(/^\s*(?:pub\s+)?mod\s+(\w+)\s*;/gm)) {
    const module = match[1];
    const { glob, names } = reExportedNames(lib, module);
    if (!glob && names.length === 0) continue;
    const moduleUrl = new URL(`${sourceDir}/${module}.rs`, root);
    const source = existsSync(moduleUrl) ? readFileSync(moduleUrl, 'utf8')
      : module === 'ports' ? readPortModule(root, sourceDir) : null;
    if (!source) continue;
    sources.push(source);
    for (const name of required) {
      if (declared(source, name) && (glob || names.includes(name))) exported.add(name);
    }
  }
  return { source: sources.join('\n'), missing: required.filter(name => !exported.has(name)) };
};

const readOwnerImplementation = (read, module, path) => {
  const prefix = `crates/modules/rustok-${module}/src/`;
  if (typeof path !== 'string' || !path.startsWith(prefix) ||
      !/^(?:[\w-]+\/)*[\w-]+\.rs$/.test(path.slice(prefix.length))) {
    fail(`${module} implementation source must stay owner-local`);
  }
  return read(path);
};

const fail = (message) => {
  throw new EcommerceFbaRegistryVerificationError(message);
};

const readOnlyOperationPrefixes = ['read_', 'list_', 'check_', 'resolve_', 'get_'];
const isReadOnlyOperation = (operation) =>
  readOnlyOperationPrefixes.some((prefix) => operation.startsWith(prefix));

const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

const containsBoolField = (source, fieldName) =>
  new RegExp(`(?:pub\\s+)?${escapeRegExp(fieldName)}\\s*:\\s*bool\\b`).test(source);

const containsStringLiteral = (source, value) =>
  source.includes(`"${value}"`) || source.includes(`'${value}'`);

const containsAsyncFunction = (source, functionName) =>
  new RegExp(`async\\s+fn\\s+${escapeRegExp(functionName)}\\s*\\(`).test(source);

const hasWorkspaceApiDependency = (cargo) => {
  const dependencies = cargo.split(/^\[dependencies\][^\S\r\n]*\r?\n/m)[1]?.split(/^\[/m)[0] ?? '';
  return /^\s*rustok-api(?:\.workspace\s*=\s*true\b|\s*=\s*\{[^}\n]*?\bworkspace\s*=\s*true\b[^}\n]*\})/m.test(dependencies);
};

const findFunctionBody = (source, functionName) => {
  const signature = new RegExp(`(?:async\\s+)?fn\\s+${escapeRegExp(functionName)}\\s*\\(`, 'gm');
  let match;
  while ((match = signature.exec(source)) !== null) {
    const nextSemicolon = source.indexOf(';', match.index);
    const openBrace = source.indexOf('{', match.index);
    if (openBrace === -1) return null;
    if (nextSemicolon !== -1 && nextSemicolon < openBrace) continue;
    let depth = 0;
    for (let index = openBrace; index < source.length; index += 1) {
      if (source[index] === '{') depth += 1;
      if (source[index] === '}') {
        depth -= 1;
        if (depth === 0) return source.slice(openBrace + 1, index);
      }
    }
  }
  return null;
};

const assertOperationContextSemantics = ({ module, operation, port, portSource }) => {
  const body = findFunctionBody(portSource, operation);
  if (!body) fail(`${module}.${operation} source body not found`);
  const readOperation =
    isReadOnlyOperation(operation) || (port.read_operations ?? []).includes(operation);
  const normalized = body.replace(/\s+/g, '');
  const helperBody = port.context_policy_helper ? findFunctionBody(portSource, port.context_policy_helper) : null;
  const helperExpression = helperBody?.replace(/\s+/g, '') ?? '';
  const policy = readOperation ? 'read' : 'write';
  const helperAdmission = Boolean(port.context_policy_helper && helperBody
    && helperExpression.startsWith('context.require_policy(policy).map_err(')
    && !helperBody.includes(';')
    && normalized.includes(`${port.context_policy_helper}(&context,owner_operation,PortCallPolicy::${policy}())?`));
  if (!readOperation) {
    if (port.idempotency_required === true) {
      // Idempotent write: the shared policy helper is canonical and already
      // expands to write semantics (idempotency key + deadline). An adapter may
      // call require_write_semantics directly as an equivalent explicit gate.
      if (
        !body.includes('require_write_semantics()?') &&
        !body.includes('require_policy(PortCallPolicy::write())?') &&
        !helperAdmission
      ) {
        fail(`${module}.${operation} write operation must enforce write idempotency/deadline semantics`);
      }
    } else if (!body.includes('require_policy(PortCallPolicy::write())?') && !helperAdmission) {
      // Non-idempotent write: must still be admitted under a write policy.
      fail(`${module}.${operation} write operation must enforce PortCallPolicy::write()`);
    }
    return;
  }
  if (body.includes('require_write_semantics()?')) {
    fail(`${module}.${operation} read operation must not require write idempotency semantics`);
  }
  if (!body.includes('require_policy(PortCallPolicy::read())?') && !helperAdmission) {
    fail(`${module}.${operation} read operation must enforce PortCallPolicy::read()`);
  }
};

const assertOrderCheckoutCompletionNotPrematurelyImplemented = ({ registry, portSource }) => {
  if (registry.module !== 'order') return;
  const hasImplMetadata = Boolean(registry.in_process_provider_impl);
  const hasOwnerImpl = portSource.includes('impl CheckoutCompletionPort for crate::OrderService');
  if (!hasImplMetadata && !hasOwnerImpl) return;
  const runtimeEvidenceStatus = registry.runtime_evidence?.checkout_completion_owner_path?.status;
  if (runtimeEvidenceStatus !== 'runtime_verified') {
    fail('order CheckoutCompletionPort in-process implementation requires runtime_verified checkout_completion_owner_path evidence');
  }
};

// The provider default can be owned by the portable package. Prove the exact
// imported public constant and its value, not merely a "manual" string in
// an unrelated module.
const usesPublishedProviderDefault = ({ root, module, providerSource, defaultId }) => {
  const crate = `rustok_${module.replace(/-/g, '_')}_ports`;
  const name = `MANUAL_${module.toUpperCase().replace(/-/g, '_')}_PROVIDER_ID`;
  if (!new RegExp(`\\bpub\\s+use\\s+${crate}::${name}\\s*;`).test(providerSource)
      || !providerSource.includes(`${name}.to_string()`)) return false;
  const sourceDir = `crates/modules/rustok-${module}/ports/src`;
  const library = new URL(`${sourceDir}/lib.rs`, root);
  if (!existsSync(library)) return false;
  const lib = readFileSync(library, 'utf8');
  const declaration = new RegExp(`\\bpub\\s+const\\s+${name}\\s*:\\s*&str\\s*=\\s*"${escapeRegExp(defaultId)}"\\s*;`);
  if (declaration.test(lib)) return true;
  return [...lib.matchAll(/^\s*(?:pub\s+)?mod\s+(\w+)\s*;/gm)].some(match => {
    const submodule = match[1];
    const { glob, names } = reExportedNames(lib, submodule);
    if (!glob && !names.includes(name)) return false;
    const file = new URL(`${sourceDir}/${submodule}.rs`, root);
    return existsSync(file) && declaration.test(readFileSync(file, 'utf8'));
  });
};

const assertProviderSpiSource = ({ root, module, providerSpi, providerSource, libSource, ownerService }) => {
  if (providerSpi.status !== 'manual_baseline_locked') fail(`${module} provider SPI status drift`);
  if (!providerSpi.source || !providerSpi.source.startsWith(`crates/modules/rustok-${module}/src/`)) {
    fail(`${module} provider SPI source must stay module-owned`);
  }
  if (!providerSpi.default_provider_id) fail(`${module} provider SPI lacks default_provider_id`);
  if (!Array.isArray(providerSpi.operations) || providerSpi.operations.length === 0) {
    fail(`${module} provider SPI lacks operations`);
  }
  if (!Array.isArray(providerSpi.capabilities) || providerSpi.capabilities.length === 0) {
    fail(`${module} provider SPI lacks capabilities`);
  }
  if (providerSpi.lifecycle_owner_service !== ownerService) {
    fail(`${module} provider SPI lifecycle_owner_service must be ${ownerService}`);
  }
  if (!providerSpi.side_effect_boundary || !providerSpi.side_effect_boundary.includes(`${ownerService} owns persisted lifecycle transitions`)) {
    fail(`${module} provider SPI side_effect_boundary must reference ${ownerService}`);
  }
  if (!providerSpi.webhook_ingress || providerSpi.webhook_ingress.status !== 'planned') {
    fail(`${module} provider SPI webhook ingress must remain planned until evidence lands`);
  }
  if (providerSpi.webhook_ingress.idempotency_required !== true || providerSpi.webhook_ingress.replay_required !== true) {
    fail(`${module} provider SPI webhook ingress must declare idempotency and replay requirements`);
  }
  for (const operation of providerSpi.operations) {
    if (!containsAsyncFunction(providerSource, operation)) {
      fail(`${module} provider SPI source lacks operation ${operation}`);
    }
  }
  if (!containsStringLiteral(providerSource, providerSpi.default_provider_id)
      && !usesPublishedProviderDefault({ root, module, providerSource, defaultId: providerSpi.default_provider_id })) {
    fail(`${module} provider SPI source lacks default provider id ${providerSpi.default_provider_id}`);
  }
  for (const capability of providerSpi.capabilities) {
    if (!containsBoolField(providerSource, capability)) {
      fail(`${module} provider SPI source lacks bool capability field ${capability}`);
    }
  }
  if (!providerSource.includes('trait ') || !providerSource.includes('Provider: Send + Sync')) {
    fail(`${module} provider SPI source must expose a Send + Sync provider trait`);
  }
  if (!providerSource.includes('descriptor(&self)')) fail(`${module} provider SPI source lacks descriptor contract`);
  if (!providerSource.includes('idempotency_key: Option<String>')) {
    fail(`${module} provider SPI operation request must carry idempotency_key`);
  }
  // "The provider SPI is reachable from the crate root" — not "the crate root uses a wildcard".
  // The owner crates list their re-exports explicitly, and other guards in this corpus forbid the
  // wildcard form; requiring it here reported a correct crate as broken.
  const providers = reExportedNames(libSource, 'providers');
  if (!libSource.includes('pub mod providers;') || (!providers.glob && providers.names.length === 0)) {
    fail(`${module} lib.rs must export provider SPI`);
  }
};

export function verifyEcommerceFbaRegistries({
  root = defaultRoot,
  modules = ecommerceFbaModules,
} = {}) {
  const read = createReader(root);
  const central = read('docs/modules/registry.md');
  const providerRegistries = new Map();

  for (const module of modules) {
    const registryPath = `crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`;
    const registry = JSON.parse(read(registryPath));
    const plan = read(`crates/modules/rustok-${module}/docs/implementation-plan.md`);
    const manifest = read(`crates/modules/rustok-${module}/rustok-module.toml`);
    const cargo = read(`crates/modules/rustok-${module}/Cargo.toml`);
    const ownerDir = `crates/modules/rustok-${module}`;
    const ownerPortSource = readPortModule(root, `${ownerDir}/src`);
    // Some companion crates publish a different capability, not the registry's ports.
    const ownerDeclaresRegistry = ownerPortSource && registry.ports?.length > 0
      && registry.ports.every(({ name }) => new RegExp(`\\btrait\\s+${escapeRegExp(name)}\\b`).test(ownerPortSource));
    const ownerExportsRegistry = ownerDeclaresRegistry && requirePortSurface(
      read(`${ownerDir}/src/lib.rs`), registry,
    ).ok;
    const publishedPorts = !ownerExportsRegistry && existsSync(new URL(`${ownerDir}/ports/Cargo.toml`, root));
    const portDir = `${ownerDir}/${publishedPorts ? 'ports/' : ''}src`;
    const publishedSurface = publishedPorts ? readPublishedPortSurface(root, portDir, registry) : null;
    const portSource = publishedSurface ? publishedSurface.source : ownerPortSource;
    if (!portSource) fail(`${module} ports source not found in ${portDir}`);
    const libSource = read(`${ownerDir}/src/lib.rs`);

    if (registry.schema_version !== 1) fail(`${registryPath} schema_version must be 1`);
    if (registry.module !== module) fail(`${registryPath} has module=${registry.module}`);
    if (registry.role !== 'provider') fail(`${module} registry role must be provider`);
    const expectedFbaStatus = expectedEcommerceFbaStatus({ module, registry });
    if (registry.status !== expectedFbaStatus) fail(`${module} registry status must be ${expectedFbaStatus}`);
    if (!Array.isArray(registry.ports) || registry.ports.length === 0) fail(`${module} has no ports`);
    if (!Array.isArray(registry.consumers) || registry.consumers.length === 0) fail(`${module} has no consumers`);
    if (!registry.contract_tests || registry.contract_tests.status !== 'planned_cases_locked') {
      fail(`${module} must lock planned contract test cases before boundary_ready`);
    }
    if (registry.contract_tests.runner !== 'scripts/verify/verify-ecommerce-fba-registries.mjs') {
      fail(`${module} contract test runner drift`);
    }
    if (registry.contract_tests.source !== registryPath) {
      fail(`${module} contract test source drift`);
    }
    if (!Array.isArray(registry.contract_tests.profiles) || !registry.contract_tests.profiles.includes('in_process') || !registry.contract_tests.profiles.includes('remote_adapter_placeholder')) {
      fail(`${module} contract tests must cover in_process and remote_adapter_placeholder profiles`);
    }

    for (const port of registry.ports) {
      if (port.owner !== module) fail(`${module}.${port.name} owner must be ${module}`);
      if (port.context !== 'rustok_api::ports::PortContext') fail(`${module}.${port.name} must use PortContext`);
      if (port.error !== 'rustok_api::ports::PortError') fail(`${module}.${port.name} must use PortError`);
      if (!Array.isArray(port.operations) || port.operations.length === 0) fail(`${module}.${port.name} has no operations`);
      if (port.deadline_required !== true) fail(`${module}.${port.name} must declare deadline_required=true`);
      if (!portSource.includes(`trait ${port.name}`)) fail(`${module} ${portDir} lacks trait ${port.name}`);
      for (const operation of port.operations) {
        if (!portSource.includes(`${operation}(`)) fail(`${module}.${port.name} lacks operation ${operation}`);
        const testCase = registry.contract_tests.cases.find((entry) => entry.operation === operation);
        if (!testCase) fail(`${module}.${port.name} lacks contract test case for ${operation}`);
        if (!testCase.profiles.includes('in_process') || !testCase.profiles.includes('remote_adapter_placeholder')) {
          fail(`${module}.${operation} contract test case lacks both execution profiles`);
        }
        if (!testCase.assertions.includes('typed_port_error_mapping') || !testCase.assertions.includes('context_deadline_preserved')) {
          fail(`${module}.${operation} contract test case lacks baseline assertions`);
        }
        if (isReadOnlyOperation(operation) && testCase.assertions.includes('write_idempotency_required')) {
          fail(`${module}.${operation} read-only contract test case must not require write idempotency`);
        }
        // A mixed port may keep idempotency_required=true for its write
        // operations as long as the read-only operation is explicitly declared
        // in port.read_operations (source-level read semantics are verified by
        // assertOperationContextSemantics above).
        if (
          isReadOnlyOperation(operation) &&
          port.idempotency_required === true &&
          !(port.read_operations ?? []).includes(operation)
        ) {
          fail(`${module}.${operation} read-only operation must not declare write idempotency requirement`);
        }

        if (!isReadOnlyOperation(operation) && port.idempotency_required === true && !testCase.assertions.includes('write_idempotency_required')) {
          fail(`${module}.${operation} write contract test case lacks write idempotency assertion`);
        }
      }
    }

    const fallbackSmoke = registry.contract_tests.fallback_smoke;
    const expectedFallbackSmokeStatus =
      module === 'product' && expectedFbaStatus === 'boundary_ready' ? 'planned_runtime_pending' : 'planned';
    if (!fallbackSmoke || fallbackSmoke.status !== expectedFallbackSmokeStatus) {
      fail(`${module} fallback smoke status must be ${expectedFallbackSmokeStatus}`);
    }
    const consumerFallbacks = registry.consumers.flatMap((consumer) => consumer.fallback_profiles || []);
    for (const profile of consumerFallbacks) {
      if (!fallbackSmoke.profiles.includes(profile)) fail(`${module} fallback smoke missing ${profile}`);
    }

    if (!manifest.includes('[fba.provider]')) fail(`${module} manifest lacks [fba.provider]`);
    if (!manifest.includes(`registry = "contracts/${module}-fba-registry.json"`)) fail(`${module} manifest registry path drift`);
    const currentId = currentEcommerceContractId(module);
    if (currentId !== undefined) {
      if (!matchesEcommerceProviderContract(module, registry) ||
          !manifest.includes(`contract_id = "${currentId}"`) ||
          /^[ \t]*contract_version\s*=/m.test(manifest)) fail(`${module} manifest/provider contract identity drift`);
    } else if (!manifest.includes(`contract_version = "${registry.contract_version}"`)) {
      fail(`${module} manifest contract version drift`);
    }
    if (!manifest.includes('context = "rustok_api::ports::PortContext"')) fail(`${module} manifest context drift`);
    if (!manifest.includes('error = "rustok_api::ports::PortError"')) fail(`${module} manifest error drift`);
    if (!hasWorkspaceApiDependency(cargo)) fail(`${module} Cargo.toml lacks rustok-api dependency`);
    const contractLibSource = publishedPorts ? read(`${portDir}/lib.rs`) : libSource;
    if (publishedSurface) {
      if (publishedSurface.missing.length) {
        fail(`${portDir}/lib.rs must re-export every registry port: missing ${publishedSurface.missing.join(', ')}`);
      }
    } else {
      const ownerSurface = requirePortSurface(contractLibSource, registry, { label: `${portDir}/lib.rs` });
      if (!ownerSurface.ok) fail(ownerSurface.message);
    }
    if (!portSource.includes('PortContext') || !portSource.includes('PortError')) fail(`${portDir} must use neutral port primitives`);
    const ownerImpl = registry.in_process_provider_impl;
    let defaultImplSource = portSource;
    if (publishedPorts) {
      defaultImplSource = ownerImpl
        ? readOwnerImplementation(read, module, ownerImpl.source)
        : (readPortModule(root, `${ownerDir}/src`) ?? '');
    }
    assertOrderCheckoutCompletionNotPrematurelyImplemented({ registry, portSource: defaultImplSource });

    if (registry.provider_spi) {
      if (!registry.in_process_provider_impl?.service) {
        fail(`${module} provider SPI must declare in_process_provider_impl.service as lifecycle owner`);
      }
      if (!registry.provider_spi.source || !registry.provider_spi.source.startsWith(`crates/modules/rustok-${module}/src/`)) {
        fail(`${module} provider SPI source must stay module-owned`);
      }
      const providerSource = read(registry.provider_spi.source);
      assertProviderSpiSource({
        root,
        module,
        providerSpi: registry.provider_spi,
        providerSource,
        libSource,
        ownerService: registry.in_process_provider_impl.service,
      });
    }

    if (ownerImpl) {
      const primary = registry.ports[0];
      const primarySource = primary.implementation_source
        ? readOwnerImplementation(read, module, primary.implementation_source)
        : defaultImplSource;
      const primaryService = primary.implementation_service ?? `crate::${ownerImpl.service}`;
      const implDeclaration = `impl ${primary.name} for ${primaryService}`;
      if (!primarySource.includes(implDeclaration)) fail(`${module} lacks in-process provider impl ${implDeclaration}`);
      for (const port of registry.ports) {
        let implementationSource = defaultImplSource;
        if (port.implementation_source) {
          implementationSource = readOwnerImplementation(read, module, port.implementation_source);
          if (!port.implementation_service || !implementationSource.includes(`impl ${port.name} for ${port.implementation_service}`)) fail(`${module}.${port.name} declared implementation is missing`);
        }
        for (const operation of port.operations) {
          assertOperationContextSemantics({ module, operation, port, portSource: implementationSource });
        }
      }
    }

    if (!plan.includes(`- FBA status: \`${expectedFbaStatus}\``)) fail(`${module} local plan FBA status drift`);
    if (!plan.includes(`${module}-fba-registry.json`)) fail(`${module} local plan lacks registry evidence`);
    if (registry.evidence?.local_plan !== `crates/modules/rustok-${module}/docs/implementation-plan.md`) {
      fail(`${module} registry local_plan evidence drift`);
    }
    if (registry.evidence?.central_board !== 'docs/modules/registry.md') {
      fail(`${module} registry central_board evidence drift`);
    }
    if (registry.evidence?.verifier !== 'scripts/verify/verify-ecommerce-fba-registries.mjs') {
      fail(`${module} registry verifier evidence drift`);
    }
    if (!central.includes(`| \`${module}\` |`) || !central.includes(`crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`)) {
      fail(`${module} central readiness board lacks registry evidence`);
    }
    if (registry.evidence?.runtime_contract_smoke) {
      if (registry.evidence.runtime_contract_smoke_runner !== 'scripts/verify/verify-commerce-domain-fba-runtime-smoke.mjs') {
        fail(`${module} runtime contract smoke runner evidence drift`);
      }
      if (!plan.includes(registry.evidence.runtime_contract_smoke)) {
        fail(`${module} local plan lacks runtime contract smoke evidence`);
      }
      if (!central.includes(registry.evidence.runtime_contract_smoke)) {
        fail(`${module} central readiness board lacks runtime contract smoke evidence`);
      }
    }
    if (module === 'product' && registry.evidence?.runtime_fallback_smoke) {
      if (registry.evidence.runtime_fallback_smoke_runner !== 'scripts/verify/verify-product-runtime-fallback-smoke.mjs') {
        fail(`${module} runtime fallback smoke runner evidence drift`);
      }
      if (!plan.includes(registry.evidence.runtime_fallback_smoke)) {
        fail(`${module} local plan lacks runtime fallback smoke evidence`);
      }
      if (!central.includes(registry.evidence.runtime_fallback_smoke)) {
        fail(`${module} central readiness board lacks runtime fallback smoke evidence`);
      }
    }

    providerRegistries.set(module, registry);
  }

  const commerceRegistryPath = 'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json';
  const commerceRegistry = JSON.parse(read(commerceRegistryPath));
  const commerceManifest = read('crates/modules/rustok-commerce/rustok-module.toml');
  const commercePlan = read('crates/modules/rustok-commerce/docs/implementation-plan.md');
  const commerceLib = read('crates/modules/rustok-commerce/src/lib.rs');
  const commerceFbaSource = read('crates/modules/rustok-commerce/src/fba.rs');

  if (commerceRegistry.schema_version !== 1) fail(`${commerceRegistryPath} schema_version must be 1`);
  if (commerceRegistry.module !== 'commerce') fail('commerce FBA registry module must be commerce');
  if (commerceRegistry.role !== 'orchestrator_consumer') fail('commerce FBA registry role must be orchestrator_consumer');
  if (!['in_progress', 'boundary_ready'].includes(commerceRegistry.status)) fail('commerce FBA registry status must be boundary_ready');
  if (!Array.isArray(commerceRegistry.providers) || commerceRegistry.providers.length !== modules.length) {
    fail('commerce FBA registry must list every ecommerce provider');
  }
  if (!commerceManifest.includes('[fba.consumer]')) fail('commerce manifest lacks [fba.consumer]');
  const consumerId = 'commerce.checkout_orchestration';
  if (commerceRegistry.contract_id !== consumerId || Object.hasOwn(commerceRegistry, 'contract_version')) {
    fail('commerce consumer registry contract identity drift');
  }
  const consumerManifest = commerceManifest.split('[fba.consumer]')[1]?.split(/^\[/m)[0] ?? '';
  const consumerIds = [...consumerManifest.matchAll(/^[ \t]*contract_id\s*=\s*"([^"]+)"[ \t]*(?:#[^\n]*)?$/gm)];
  if (consumerIds.length !== 1 || consumerIds[0][1] !== consumerId ||
      /^[ \t]*contract_version\s*=/m.test(consumerManifest)) {
    fail('commerce manifest consumer contract identity drift');
  }
  if (!commerceManifest.includes('registry = "contracts/commerce-fba-registry.json"')) {
    fail('commerce manifest consumer registry path drift');
  }
  if (!commercePlan.includes('commerce-fba-registry.json')) fail('commerce local plan lacks consumer registry evidence');
  if (!central.includes('crates/modules/rustok-commerce/contracts/commerce-fba-registry.json')) {
    fail('commerce central readiness board lacks consumer registry evidence');
  }
  if (!commerceLib.includes('pub mod fba;')) fail('commerce lib.rs must export fba registry module');
  if (!commerceFbaSource.includes('include_str!("../contracts/commerce-fba-registry.json")')) {
    fail('commerce fba.rs must embed commerce FBA registry');
  }

  for (const module of modules) {
    const provider = providerRegistries.get(module);
    const consumer = commerceRegistry.providers.find((entry) => entry.module === module);
    if (!consumer) fail(`commerce FBA registry lacks provider ${module}`);
    const contractId = ecommerceProviderContractId(module, provider);
    if (consumer.contract_id !== contractId || Object.hasOwn(consumer, 'contract_version')) {
      fail(`commerce provider ${module} contract identity drift`);
    }
    if (consumer.registry !== `crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`) {
      fail(`commerce provider ${module} registry path drift`);
    }
    if (!commercePlan.includes(consumer.registry)) {
      fail(`commerce local plan lacks provider registry evidence for ${module}`);
    }
    for (const port of provider.ports) {
      if (!consumer.ports.includes(port.name)) {
        fail(`commerce provider ${module} port drift`);
      }
    }
    if (provider.provider_spi) {
      if (!consumer.provider_spi?.required) fail(`commerce provider ${module} provider SPI requirement drift`);
      if (consumer.provider_spi.default_provider_id !== provider.provider_spi.default_provider_id) {
        fail(`commerce provider ${module} provider SPI default provider drift`);
      }
      if (consumer.provider_spi.lifecycle_owner_service !== provider.provider_spi.lifecycle_owner_service) {
        fail(`commerce provider ${module} provider SPI lifecycle owner drift`);
      }
    }
    const commerceConsumer = provider.consumers.find((entry) => entry.module === 'commerce');
    if (!commerceConsumer) fail(`${module} provider registry lacks commerce consumer`);
    if (!consumer.profiles.includes(commerceConsumer.profile)) {
      fail(`commerce provider ${module} consumer profile drift`);
    }
    for (const profile of commerceConsumer.fallback_profiles || []) {
      if (!consumer.fallback_profiles.includes(profile)) {
        fail(`commerce provider ${module} fallback profile drift`);
      }
    }
    for (const mode of commerceConsumer.degraded_modes || []) {
      if (!consumer.degraded_modes.includes(mode)) {
        fail(`commerce provider ${module} degraded mode drift`);
      }
    }
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    verifyEcommerceFbaRegistries();
    console.log('ecommerce FBA registries verified: payment, fulfillment, order, pricing, inventory, product, customer, cart');
  } catch (error) {
    if (error instanceof EcommerceFbaRegistryVerificationError) {
      console.error(`ecommerce FBA registry verification failed: ${error.message}`);
      process.exit(1);
    }
    throw error;
  }
}
