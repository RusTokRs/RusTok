import fs from 'node:fs';
import { readComposedRustSource } from './lib/rust-facade-source.mjs';
import { flattenWhitespace } from './lib/verify-text.mjs';

const evidencePath = 'crates/modules/rustok-blog/contracts/evidence/blog-comments-host-provider-selection.json';
const planPath = 'crates/modules/rustok-blog/contracts/evidence/history/implementation-plan-slice-70.md';
const selectorPath = 'apps/server/src/services/comments_provider_runtime_base.rs';
const servicesPath = 'apps/server/src/services/mod.rs';
const distributionPath = 'crates/modules/rustok-distribution/Cargo.toml';
const graphqlConsumerPath = 'crates/modules/rustok-blog/src/graphql/runtime_data.rs';
const httpConsumerPath = 'crates/modules/rustok-blog/src/controllers/mod.rs';
const graphqlHostPath = 'apps/server/src/services/graphql_schema.rs';
const nativeHostPath = 'apps/server/src/services/app_router.rs';
const sharedHostPath = 'apps/server/src/services/host_runtime.rs';

function read(path) {
  return fs.readFileSync(path, 'utf8');
}

function fail(message) {
  console.error(`[verify-blog-comments-host-provider-selection] ${message}`);
  process.exit(1);
}

function hasAll(text, snippets, label) {
  for (const snippet of snippets) {
    if (!text.includes(snippet)) fail(`${label} missing ${snippet}`);
  }
}

function hasAllProse(text, snippets, label) {
  // See scripts/verify/lib/verify-text.mjs: prose markers are wording contracts, so they
  // are compared against a whitespace-flattened view of the source.
  const flattened = flattenWhitespace(text);
  for (const snippet of snippets) {
    if (!flattened.includes(flattenWhitespace(snippet))) fail(`${label} missing ${snippet}`);
  }
}

function hasNone(text, snippets, label) {
  for (const snippet of snippets) {
    if (text.includes(snippet)) fail(`${label} contains forbidden ${snippet}`);
  }
}

for (const path of [
  evidencePath,
  planPath,
  selectorPath,
  servicesPath,
  distributionPath,
  graphqlConsumerPath,
  httpConsumerPath,
  graphqlHostPath,
  nativeHostPath,
  sharedHostPath,
]) {
  if (!fs.existsSync(path)) fail(`missing source artifact ${path}`);
}

const evidence = JSON.parse(read(evidencePath));
const plan = read(planPath);
const selector = readComposedRustSource(read, selectorPath);
const services = read(servicesPath);
const distribution = read(distributionPath);
const graphqlConsumer = read(graphqlConsumerPath);
const httpConsumer = read(httpConsumerPath);
const graphqlHost = read(graphqlHostPath);
const nativeHost = read(nativeHostPath);
const sharedHost = read(sharedHostPath);

if (evidence.schema_version !== 1) fail('evidence schema_version drift');
if (
  evidence.module !== 'blog'
  || evidence.provider !== 'comments'
  || evidence.surface !== 'comments_host_provider_selection'
) fail('evidence identity drift');
if (
  evidence.status !== 'source_verified_no_compile'
  || evidence.compile_policy !== 'not_run_by_request'
  || evidence.runtime_status !== 'not_run'
) fail('evidence execution status drift');
if (evidence.generated_from !== planPath) fail('evidence plan path drift');

if (
  evidence.configuration?.mode_environment !== 'RUSTOK_COMMENTS_PROVIDER_MODE'
  || evidence.configuration?.endpoint_environment !== 'RUSTOK_COMMENTS_TCP_ENDPOINT'
  || evidence.configuration?.default_mode !== 'in_process'
  || evidence.configuration?.tcp_loopback_required !== true
  || evidence.configuration?.silent_tcp_fallback !== false
) fail('configuration evidence drift');

if (
  evidence.publication?.selected_value !== 'Arc<dyn rustok_comments::CommentsThreadPort>'
  || evidence.publication?.graphql !== true
  || evidence.publication?.axum_http !== true
  || evidence.publication?.server_functions !== true
  || evidence.publication?.separate_transport_specific_consumer_wiring !== false
) fail('publication evidence drift');

hasAll(
  selector,
  [
    'pub const COMMENTS_PROVIDER_MODE_ENV: &str = "RUSTOK_COMMENTS_PROVIDER_MODE";',
    'pub const COMMENTS_TCP_ENDPOINT_ENV: &str = "RUSTOK_COMMENTS_TCP_ENDPOINT";',
    'pub enum CommentsProviderProfile',
    'InProcess',
    'Preconfigured',
    'TcpLoopback',
    'TcpProtectedLoopback',
    'pub struct SharedCommentsTcpClientChannelConnector(',
    'use rustok_comments::CommentsThreadPort;',
    'extensions.contains::<Arc<dyn CommentsThreadPort>>()',
    '"in_process"',
    '"tcp"',
    'raw_endpoint.trim().parse::<SocketAddr>()',
    '.get::<SharedCommentsTcpClientChannelConnector>()',
    '.unwrap_or_else(plaintext_client_channel_connector)',
    'let channel_protection = channel_connector.protection();',
    'require_loopback_endpoint(endpoint, channel_protection)?;',
    'comments_tcp_bearer_token_from_environment()?;',
    'TcpJsonCommentsTransport::with_channel_connector_and_bearer_token(',
    'TcpJsonCommentsTransport::with_channel_connector_bearer_and_delegation(',
    'CommentsTcpChannelProtection::PlaintextLoopback',
    'CommentsTcpChannelProtection::AuthenticatedEncrypted',
    'remote_comments_thread_port(transport)',
    // The publication is a chained call: rustfmt splits the chain, so the
    // marker covers the call itself instead of the line break.
    '.insert::<Arc<dyn CommentsThreadPort>>',
    // The message interpolates the constant, not the literal environment name.
    '{COMMENTS_PROVIDER_MODE_ENV} must be one of: in_process, tcp',
  ],
  'server Comments selector',
);

hasNone(
  selector,
  [
    'TcpStream::connect',
    'ToSocketAddrs',
    'lookup_host',
    'unwrap_or_else(|_| "tcp"',
    '0.0.0.0:',
    'retry(',
    'println!(',
    'struct AllowAllCommentsTcpAuthority',
  ],
  'selector non-claims',
);

hasAll(
  services,
  [
    '#[cfg(feature = "mod-comments")]',
    'pub mod comments_provider_runtime;',
    'register_comments_provider_runtime(&mut extensions)',
    '.map_err(|err| Error::BadRequest(err.to_string()))?;',
    'registry.contains("comments")',
    'CommentsProviderProfile::InProcess',
    'rustok_comments::CommentsThreadPort',
    'rustok_comments::in_process_comments_thread_port(',
    'transactional_event_bus_from_context(',
    'extensions.insert(provider);',
    'Ok(Arc::new(extensions))',
  ],
  'host extension composition',
);

hasAll(
  distribution,
  [
    'mod-comments = ["dep:rustok-comments", "rustok-comments/tcp-transport"]',
  ],
  'distribution feature wiring',
);

hasAll(
  graphqlConsumer,
  [
    'inputs.shared_get::<Arc<dyn CommentsThreadPort>>()',
    'CommentService::from_runtime_capabilities(',
  ],
  'Blog GraphQL consumer',
);

hasAll(
  httpConsumer,
  [
    'runtime.shared_get::<Arc<dyn CommentsThreadPort>>()',
    'CommentService::from_runtime_capabilities(',
  ],
  'Blog HTTP consumer',
);

hasAll(
  graphqlHost,
  [
    'host_runtime_context_from_context(ctx)?',
    'GraphqlRuntimeInputs::new(host_runtime)',
  ],
  'GraphQL host snapshot',
);

hasAll(
  nativeHost,
  [
    'host_runtime_context_from_context(&middleware_runtime_ctx)?',
    'append_optional_module_axum_routers(router, &server_fn_runtime_ctx)',
    'provide_context(runtime_ctx.clone())',
  ],
  'native and HTTP host snapshot',
);

hasAll(
  sharedHost,
  ['.apply_to_host_runtime(host)', '.with_shared_value(extensions.clone())'],
  'shared host provider publication',
);

hasAllProse(
  plan,
  [
    '# rustok-blog implementation plan — slice 70 continuation',
    'RUSTOK_COMMENTS_PROVIDER_MODE',
    'RUSTOK_COMMENTS_TCP_ENDPOINT',
    'loopback endpoint',
    'consumers therefore retain their current database/event-bus fallback',
    'source_verified_no_compile',
    'not_run_by_request',
  ],
  'slice 70 plan',
);

console.log('[verify-blog-comments-host-provider-selection] retained source contract verified');
