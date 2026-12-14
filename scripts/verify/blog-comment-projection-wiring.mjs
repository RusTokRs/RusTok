import { maskRustNonCode } from './native-module-layout.mjs';

function normalizeRust(source) {
  return maskRustNonCode(source).replace(/\s+/g, ' ').replace(/\s*(::|[.=(),;])\s*/g, '$1');
}

function outboxBusFor(connection) {
  return String.raw`\blet (?<bus>[A-Za-z_]\w*)=TransactionalEventBus::new\(Arc::new\(OutboxTransport::new\(${connection}\)\)\);`;
}

function commentsPortArgument() {
  return String.raw`(?:None|Some\([A-Za-z_]\w*(?:\.clone\(\))?\))`;
}

function restartHandlerWiring(connection, handler, prefix = '') {
  const construction = String.raw`BlogCommentProjectionHandler::new\(${connection},\k<bus>(?:\.clone\(\))?,${commentsPortArgument()},?\);`;
  return new RegExp(`${prefix}${outboxBusFor(connection)}[\\s\\S]*?let ${handler}=${construction}`);
}

const moduleConnection = String.raw`ctx\.db\.clone\(\)`;
const listenerRegistration = new RegExp([
  String.raw`\bfn register_event_listeners\([^)]*\)\s*\{[^{}]*?`,
  String.raw`let Some\((?<bus>[A-Za-z_]\w*)\)=ctx\.extensions\.get::<TransactionalEventBus>\(\)\.cloned\(\)else\s*\{[^{}]*\};\s*`,
  String.raw`let (?<comments>[A-Za-z_]\w*)=ctx\.extensions\.get::<std::sync::Arc<dyn rustok_comments::CommentsThreadPort>>\(\)\.cloned\(\);\s*`,
  String.raw`\bregistry\.register\(services::BlogCommentProjectionHandler::new\(${moduleConnection},\k<bus>\.clone\(\),\k<comments>,?\),?\);`,
].join(''));
const firstHandler = restartHandlerWiring(String.raw`test_db\.db\.clone\(\)`, 'first_handler');
const restartedHandler = restartHandlerWiring(
  String.raw`restarted_db\.clone\(\)`,
  'restarted_handler',
  String.raw`\blet restarted_db=test_db\.restarted_connection\(\)\.await\?;\s*`,
);
const replayHandler = new RegExp([
  outboxBusFor(String.raw`replay_db\.clone\(\)`),
  String.raw`\s*BlogCommentProjectionHandler::new\(replay_db,\k<bus>(?:\.clone\(\))?,${commentsPortArgument()},?\)\.handle\(&envelope\)`,
].join(''));

export function hasBlogProjectionRegistration(source) {
  return listenerRegistration.test(normalizeRust(source));
}

export function hasBlogProjectionReplay(source) {
  return replayHandler.test(normalizeRust(source));
}

export function blogProjectionRestartWiringFailures(source) {
  const code = normalizeRust(source);
  const failures = [];
  if (!firstHandler.test(code)) {
    failures.push('first handler must receive an outbox bus built from the initial database connection');
  }
  if (!restartedHandler.test(code)) {
    failures.push('restarted handler must receive a fresh outbox bus built from the restarted database connection');
  }
  return failures;
}

export function hasBlogProjectionRevisionIncrement(source) {
  return /\bpost\.comment_projection_revision\.checked_add\(1\)/.test(normalizeRust(source));
}

export function hasBlogProjectionRevisionWrite(source) {
  return /\.col_expr\(blog_post::Column::CommentProjectionRevision,Expr::value\(next\),?\)/.test(normalizeRust(source));
}

export function blogProjectionProductionCode(source) {
  const code = maskRustNonCode(source);
  const tests = /#\[cfg\(test\)\]\s*mod tests\s*\{/.exec(code);
  if (!tests) return code;
  let depth = 1;
  for (let i = tests.index + tests[0].length; i < code.length; i += 1) {
    if (code[i] === '{') depth += 1;
    if (code[i] === '}' && --depth === 0) return code.slice(0, tests.index) + code.slice(i + 1);
  }
  throw new Error('unterminated Blog comment projection tests module');
}
