const FLY_PROTOCOL = "fly_iframe";
const ADAPTER_VERSION = "fly_browser";
const ADAPTER_KEY = Symbol.for("fly.browser.adapter");
// A replacement adapter can reuse the same iframe document and its inbound sequence fence.
const canvasRequestSequences = new WeakMap();
const ROOT_SELECTOR = "[data-fly-browser-root]";
const IFRAME_SELECTOR = "iframe[data-fly-iframe-canvas]";
const DRAFT_PREFIX = "fly:ssr-draft:";
const SAVE_FAILURE_PREFIX = "fly:ssr-save-failure:";
const PENDING_OPERATION_PREFIX = "fly:ssr-pending-operation:";
const SAVE_FAILURE_MAX_AGE_MS = 10 * 60 * 1000;
const SAVE_FAILURE_MAX_ERROR_LENGTH = 1024;
const DEFAULT_MAX_MESSAGE_BYTES = 1024 * 1024;
const DEFAULT_MAX_GEOMETRY_COMPONENTS = 4096;
const DEFAULT_MAX_PENDING_INTENT_REQUESTS = 8;
const DEFAULT_INTENT_REQUEST_TIMEOUT_MS = 30_000;
const PENDING_INTENT_LIMIT_CODE = "PENDING_INTENT_LIMIT";
const UNSENT_INTENTS_CODE = "INTENT_QUEUE_DISCARDED";
const PEER_WRITE_CONFLICT_CODE = "FLY_PEER_WRITE_CONFLICT";
const PEER_WRITE_CHANNEL_NAME = "fly:page-authoring-writes:v1";
// Match fly-web/src/peer_write.rs: bounds are UTF-8 bytes, not UTF-16 units.
const MAX_PEER_WRITE_FIELD_BYTES = 256;
const MAX_PEER_WRITE_MESSAGE_BYTES = 1024;
const SELECTION_HINT_FREE_INTENTS = new Set([
  "select",
  "focus_requested",
  "activate_page",
  "create_page",
  "resolve_operation",
]);
const INTENT_REQUEST_TIMEOUT_CODE = "INTENT_REQUEST_TIMEOUT";
const INTENT_REQUEST_ABORTED_CODE = "INTENT_REQUEST_ABORTED";
const NETWORK_ERROR_CODE = "NETWORK_ERROR";
const SAVE_FAILED_CODE = "SAVE_FAILED";
const UNSAFE_NAVIGATION_CODE = "UNSAFE_NAVIGATION_TARGET";
const UNSAFE_INTENT_ENDPOINT_CODE = "UNSAFE_INTENT_ENDPOINT";
const EXPECTED_ORIGIN_REQUIRED_CODE = "EXPECTED_ORIGIN_REQUIRED";
// These intents may change presentation or selection, but cannot publish a
// document mutation. They must not eclipse the acknowledgement of an in-flight
// document command merely because they were issued a moment later.
const READ_ONLY_INTENTS = new Set([
  "select", "focus_requested", "hover", "hover_requested",
  "activate_page", "cancel_drag", "cancel_drag_requested",
  "begin_palette_drag", "begin_selected_move", "drag_moved", "copy",
  "render_server_preview", "resolve_operation",
]);
const INTENT_ABORT_KIND = Object.freeze({
  EXTERNAL: "external",
  TIMEOUT: "timeout",
  ADAPTER_STOP: "adapter_stop",
});
const ADAPTER_LIFECYCLE = Object.freeze({
  CREATED: "created",
  STARTED: "started",
  STOPPED: "stopped",
});
const ADAPTER_STOPPED_CODE = "ADAPTER_STOPPED";
const RESOURCE_STATUS_SELECTOR = '[data-fly-browser-status="resource-limit"]';
const PROBLEM_STATUS_SELECTOR = '[data-fly-browser-status="problem"]';
const VISUALLY_HIDDEN_STYLE =
  "position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0";

/**
 * @typedef {"external" | "timeout" | "adapter_stop"} IntentAbortKind
 * @typedef {{
 *   code?: string,
 *   kind?: IntentAbortKind,
 *   error?: string,
 * }} IntentAbortMetadata
 * @typedef {{
 *   signal?: AbortSignal,
 * }} IntentTransportOptions
 */

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

// In strict SSR even view-state gestures commit the draft generation.
function isAuthoritativeIntent(intent, requiresOperationReceipts) {
  return Boolean(intent) && (!READ_ONLY_INTENTS.has(intent) ||
    (requiresOperationReceipts && intent !== "resolve_operation"));
}

function isAbortSignal(value) {
  return typeof AbortSignal === "function" && value instanceof AbortSignal;
}

function normalizedTransportOptions(value) {
  const transport = isObject(value) ? value : {};
  return {
    signal: isAbortSignal(transport.signal) ? transport.signal : undefined,
  };
}

function nonEmptyString(value) {
  return typeof value === "string" && value.trim() ? value : null;
}

// JavaScript stores UTF-16 code units while Rust String stores Unicode scalar values.
// Reject lone surrogates, but keep valid pairs as ordinary non-BMP Unicode.
function hasUnpairedSurrogate(value) {
  for (var index = 0; index < value.length; index += 1) {
    var code = value.charCodeAt(index);
    if (code >= 0xd800 && code <= 0xdbff) {
      var next = value.charCodeAt(index + 1);
      if (index + 1 >= value.length || next < 0xdc00 || next > 0xdfff) {
        return true;
      }
      index += 1;
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      return true;
    }
  }
  return false;
}

function validPeerWriteField(value) {
  return typeof value === "string" &&
    value.length <= MAX_PEER_WRITE_FIELD_BYTES &&
    !/^\p{White_Space}*$/u.test(value) &&
    !hasUnpairedSurrogate(value) &&
    utf8ByteLength(value) <= MAX_PEER_WRITE_FIELD_BYTES;
}

function validPeerWriteMessage(message) {
  if (!isObject(message) || message.kind !== "confirmed-write" ||
      ![message.pageId, message.revision, message.hash, message.senderId]
        .every(validPeerWriteField)) return false;
  try {
    const serialized = JSON.stringify(message);
    return typeof serialized === "string" &&
      utf8ByteLength(serialized) <= MAX_PEER_WRITE_MESSAGE_BYTES;
  } catch (_) {
    return false;
  }
}

function getPeerWriteDocumentId() {
  const existing = nonEmptyString(globalThis.__flyPeerWriteDocumentId);
  if (existing) return existing;
  const cryptoApi = globalThis.crypto;
  const generated = typeof cryptoApi?.randomUUID === "function"
    ? cryptoApi.randomUUID()
    : `fly-document-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
  try {
    globalThis.__flyPeerWriteDocumentId = generated;
  } catch (_) {
    // The browser's server-side revision CAS remains authoritative if globals are frozen.
  }
  return nonEmptyString(globalThis.__flyPeerWriteDocumentId) || generated;
}

function getPeerWriteSenderId(root) {
  if (!root?.dataset) return getPeerWriteDocumentId();
  const documentId = getPeerWriteDocumentId();
  let scopeId = nonEmptyString(root.dataset.flyPeerWriteScopeId);
  if (!scopeId) {
    const cryptoApi = globalThis.crypto;
    scopeId = typeof cryptoApi?.randomUUID === "function"
      ? cryptoApi.randomUUID()
      : `fly-root-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
    root.dataset.flyPeerWriteScopeId = scopeId;
  }
  // Leptos receives this same SSR scope ID and uses new_scoped(), so its
  // channel and the classic JS adapter represent one logical editor root.
  const senderId = `${documentId}:${scopeId}`;
  root.dataset.flyPeerWriteSenderId = senderId;
  return senderId;
}

/**
 * Resolve `value` against the current document, returning it only when it stays on this origin.
 *
 * Two call sites need this and neither can trust its input:
 *  - the intent endpoint comes from a DOM data attribute and is requested with
 *    `credentials: "same-origin"`, so a foreign URL there would send the operator's session
 *    cookie off-origin;
 *  - the post-intent navigation target comes from a server response body, so a `javascript:` or
 *    `data:` URL there is script execution and an absolute URL is an open redirect.
 *
 * Returns `null` for anything that is not a same-origin http(s) URL, including protocol-relative
 * URLs, which look relative but resolve to a foreign host.
 *
 * @param {unknown} value
 * @returns {string | null}
 */
function sameOriginUrl(value) {
  const candidate = nonEmptyString(value);
  if (!candidate) return null;
  const trimmed = candidate.trim();
  // Browsers normalize backslashes into path separators for special
  // URL schemes. Without an HTTP base (srcdoc/about:blank), accepting
  // "/\\host" as root-relative would silently enable an authority switch.
  if (trimmed.startsWith("//") || trimmed.includes("\\") ||
      /[\x00-\x20\x7f]/.test(trimmed)) return null;

  let base = null;
  try {
    const href = globalThis.location?.href || null;
    if (href && (href.startsWith("http://") || href.startsWith("https://"))) {
      base = href;
    }
  } catch (_) {
    base = null;
  }
  if (!base) {
    // No http(s) document to resolve against: accept only unambiguous root-relative paths.
    return trimmed.startsWith("/") ? trimmed : null;
  }

  try {
    const resolved = new URL(trimmed, base);
    if (resolved.protocol !== "http:" && resolved.protocol !== "https:") return null;
    if (resolved.origin !== new URL(base).origin) return null;
    return trimmed.startsWith("/") ? trimmed : resolved.href;
  } catch (_) {
    return null;
  }
}

function abortError(abort, signal, error) {
  const configured = nonEmptyString(abort.error);
  if (configured) return configured;
  if (signal?.reason !== undefined) return String(signal.reason);
  return String(error);
}

function intentAbortDetail(
  adapter,
  abort,
  signal,
  request,
  requestGeneration,
  current,
  error,
) {
  return {
    code: nonEmptyString(abort.code) || INTENT_REQUEST_ABORTED_CODE,
    kind: nonEmptyString(abort.kind) || "external",
    error: abortError(abort, signal, error),
    intent: request.intent || null,
    request,
    requestGeneration,
    current,
    instanceId: adapter.instanceId,
    pageId: adapter.pageId,
  };
}

function lifecycleError(code, message) {
  const error = new Error(message);
  error.name = "FlyBrowserLifecycleError";
  error.code = code;
  return error;
}

function boundedPositiveInteger(value, fallback) {
  const parsed = Number(value);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : fallback;
}

function limitFor(adapter, optionName, dataName, fallback) {
  return boundedPositiveInteger(
    adapter.options?.[optionName] ?? adapter.root.dataset[dataName],
    fallback,
  );
}

function utf8ByteLength(value) {
  if (typeof TextEncoder === "function") {
    return new TextEncoder().encode(value).byteLength;
  }
  return typeof Blob === "function" ? new Blob([value]).size : value.length;
}

function ensureStatus(adapter, selector, kind, role, live) {
  let status = adapter.root.querySelector(selector);
  if (status) return status;
  status = document.createElement("p");
  status.dataset.flyBrowserStatus = kind;
  status.setAttribute("role", role);
  status.setAttribute("aria-live", live);
  status.setAttribute("aria-atomic", "true");
  status.style.cssText = VISUALLY_HIDDEN_STYLE;
  adapter.root.appendChild(status);
  return status;
}

function ensureResourceStatus(adapter) {
  return ensureStatus(
    adapter,
    RESOURCE_STATUS_SELECTOR,
    "resource-limit",
    "status",
    "polite",
  );
}

function ensureProblemStatus(adapter) {
  return ensureStatus(
    adapter,
    PROBLEM_STATUS_SELECTOR,
    "problem",
    "alert",
    "assertive",
  );
}

function normalizedStringList(value) {
  return Array.isArray(value)
    ? [...new Set(value.filter((item) => typeof item === "string" && item))]
    : [];
}

function normalizedProblem(adapter, detail, fallbackCode) {
  const result = isObject(detail?.result) ? detail.result : {};
  const request = isObject(detail?.request) ? detail.request : {};
  const status = Number.isSafeInteger(detail?.status) ? detail.status : 0;
  const code =
    nonEmptyString(result.code) ||
    fallbackCode ||
    (status > 0 ? `HTTP_${status}` : "BROWSER_REQUEST_FAILED");
  const error =
    nonEmptyString(result.error) ||
    nonEmptyString(detail?.error) ||
    (status > 0
      ? `Editor action failed with status ${status}.`
      : "Editor action failed.");
  return {
    status,
    code,
    error,
    intent: nonEmptyString(result.intent) || nonEmptyString(request.intent),
    capability: nonEmptyString(result.capability),
    required: normalizedStringList(result.required),
    missing: normalizedStringList(result.missing),
    instanceId: adapter.instanceId,
    pageId: adapter.pageId,
  };
}

function clearBrowserProblem(adapter) {
  delete adapter.root.dataset.flyBrowserProblem;
  delete adapter.root.dataset.flySaveFailed;
  adapter.root.querySelector(PROBLEM_STATUS_SELECTOR)?.remove();
}

function reportBrowserProblem(adapter, detail, fallbackCode) {
  const problem = normalizedProblem(adapter, detail, fallbackCode);
  adapter.root.dataset.flyBrowserProblem = problem.code;
  // Any newly reported problem replaces a displayed save failure; `reportSaveFailure` sets the
  // marker again for its own report.
  delete adapter.root.dataset.flySaveFailed;
  adapter.root.dispatchEvent(
    new CustomEvent("fly:browser-problem", {
      bubbles: true,
      detail: problem,
    }),
  );
  if (adapter.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return;
  const status = ensureProblemStatus(adapter);
  status.textContent = "";
  queueMicrotask(() => {
    if (adapter.lifecycleState !== ADAPTER_LIFECYCLE.STOPPED) {
      status.textContent = problem.error;
    }
  });
}

function normalizedLimit(detail, fallbackKind) {
  return {
    kind: nonEmptyString(detail?.kind) || fallbackKind,
    limit: boundedPositiveInteger(detail?.limit, 1),
    observed: Math.max(0, Number(detail?.observed) || 0),
  };
}

function reportResourceLimit(adapter, detail, fallbackKind) {
  const resourceLimit = normalizedLimit(detail, fallbackKind);
  adapter.root.dataset.flyResourceLimited = resourceLimit.kind;
  adapter.root.dispatchEvent(
    new CustomEvent("fly:browser-resource-limit", {
      bubbles: true,
      detail: {
        ...resourceLimit,
        instanceId: adapter.instanceId,
        pageId: adapter.pageId,
      },
    }),
  );
  const message =
    nonEmptyString(adapter.options?.resourceLimitMessage) ||
    nonEmptyString(adapter.root.dataset.flyResourceLimitMessage) ||
    "Editor canvas resource limit reached.";
  const status = ensureResourceStatus(adapter);
  status.textContent = "";
  queueMicrotask(() => {
    status.textContent = `${message} ${resourceLimit.kind}: ${resourceLimit.observed}/${resourceLimit.limit}.`;
  });
}

function newAbortMetadata() {
  return {
    code: INTENT_REQUEST_ABORTED_CODE,
    kind: INTENT_ABORT_KIND.EXTERNAL,
    error: "Editor action cancelled.",
  };
}

function forwardedAbortError(signal) {
  return signal.reason === undefined
    ? "Editor action cancelled."
    : String(signal.reason);
}

function forwardAbortSignal(signal, controller, abort) {
  if (!signal) return null;
  const forward = () => {
    abort.code = INTENT_REQUEST_ABORTED_CODE;
    abort.kind = INTENT_ABORT_KIND.EXTERNAL;
    abort.error = forwardedAbortError(signal);
    controller.abort(signal.reason);
  };
  if (signal.aborted) {
    forward();
    return null;
  }
  signal.addEventListener("abort", forward, { once: true });
  return () => signal.removeEventListener("abort", forward);
}

// Bound both the response headers and the body read to the caller's signal.
// Fetch normally cooperates with abort, but the adapter must release its
// writer/receipt slot even if a host transport ignores the signal.
async function fetchIntentResult(endpoint, options) {
  const { signal } = options;
  if (signal.aborted) throw signal.reason;
  let onAbort;
  const cancelled = new Promise((_, reject) => {
    onAbort = () => reject(signal.reason);
    signal.addEventListener("abort", onAbort, { once: true });
  });
  try {
    const receive = async () => {
      const response = await fetch(endpoint, options);
      if (signal.aborted) throw signal.reason;
      const result = response.headers.get("content-type")?.includes("application/json")
        ? await response.json()
        : await response.text();
      return { response, result };
    };
    return await Promise.race([cancelled, receive()]);
  } finally {
    signal.removeEventListener("abort", onAbort);
  }
}

/**
 * Normalize a configured expected origin, or return `null` when there is none.
 *
 * Fail closed: an empty value, a whitespace-only value and the `*` wildcard all resolve to
 * `null`, and the adapter refuses to start rather than comparing incoming messages against a
 * meaningless origin. The wildcard is rejected explicitly because accepting it would turn the
 * iframe bridge into a cross-origin hole — the same rule `fly_web::normalize_expected_origin`
 * applies on the Rust side.
 *
 * @param {unknown} value
 * @returns {string | null}
 */
function normalizeExpectedOrigin(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed === "null") return trimmed;
  // Match Fly Web's explicit HTTP(S) origin grammar before the URL parser
  // repairs malformed authority delimiters or collapses a non-origin path.
  const match = /^https?:\/\/([^/?#\\@]+)\/?$/i.exec(trimmed);
  if (!match || /[\s\u0000-\u001f\u007f-\u009f]/u.test(match[1])) return null;
  try {
    const parsed = new URL(trimmed);
    if (!parsed.hostname || parsed.username || parsed.password ||
        parsed.pathname !== "/" || parsed.search || parsed.hash) return null;
    return parsed.origin;
  } catch (_) {
    return null;
  }
}

function draftStorageKey(pageId) {
  return `${DRAFT_PREFIX}${pageId || "unbound"}`;
}

function readDraftSession(pageId, renderedBinding = null) {
  // The server-rendered identity is authoritative for strict hosts. Never
  // replace it with a stale token left by another render in sessionStorage.
  // Storage remains a compatibility path for legacy hosts only.
  if (isObject(renderedBinding) &&
      (renderedBinding.authoritative === true || renderedBinding.required === true)) {
    const token = nonEmptyString(renderedBinding.token);
    if (!token) return null;
    const rawGeneration = renderedBinding.generation;
    const parsedGeneration = typeof rawGeneration === "string" &&
      /^[1-9]\d*$/.test(rawGeneration)
      ? Number(rawGeneration)
      : null;
    return {
      token,
      generation: Number.isSafeInteger(parsedGeneration) ? parsedGeneration : null,
    };
  }
  try {
    const raw = globalThis.sessionStorage?.getItem(draftStorageKey(pageId));
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    if (!isObject(parsed) || !nonEmptyString(parsed.token)) return null;
    return {
      token: parsed.token,
      generation: Number.isSafeInteger(parsed.generation) && parsed.generation >= 1
        ? parsed.generation
        : null,
    };
  } catch (_) {
    return null;
  }
}

function writeDraftSession(pageId, token, generation) {
  if (!nonEmptyString(token) || !Number.isSafeInteger(generation) || generation < 1) return;
  try {
    globalThis.sessionStorage?.setItem(
      draftStorageKey(pageId),
      JSON.stringify({ token, generation }),
    );
  } catch (_) {
    // Private browsing/storage denial must not break server-side authoring.
  }
}

function pendingOperationStorageKey(pageId) {
  return PENDING_OPERATION_PREFIX + (pageId || "unbound");
}

function readPendingOperation(pageId) {
  try {
    const raw = globalThis.sessionStorage?.getItem(pendingOperationStorageKey(pageId));
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    if (
      !isObject(parsed) ||
      !isObject(parsed.request) ||
      typeof parsed.request.operation_id !== "string" ||
      !parsed.request.operation_id ||
      typeof parsed.request.intent !== "string" ||
      !parsed.request.intent
    ) return { invalid: true };
    return {
      at: Number.isSafeInteger(parsed.at) ? parsed.at : 0,
      request: parsed.request,
    };
  } catch (_) {
    return { invalid: true };
  }
}

function samePendingRequest(left, right) {
  return isObject(left) && isObject(right) &&
    JSON.stringify(left) === JSON.stringify(right);
}

function writePendingOperation(pageId, request, retryPending) {
  try {
    const storage = globalThis.sessionStorage;
    if (!storage || typeof storage.setItem !== "function") return false;
    const existing = readPendingOperation(pageId);
    // The slot is shared by every root of this page in the tab. A new
    // operation cannot overwrite it; an explicit retry must own the exact
    // original envelope, even if another mount already resolved it.
    if (retryPending ? !samePendingRequest(existing?.request, request) : existing !== null) {
      return false;
    }
    storage.setItem(
      pendingOperationStorageKey(pageId),
      JSON.stringify({ at: Date.now(), request }),
    );
    return true;
  } catch (_) {
    // An editable strict-draft host fails closed if the operation identity cannot survive reload.
    return false;
  }
}

function clearPendingOperationStorage(pageId, request) {
  try {
    if (samePendingRequest(readPendingOperation(pageId)?.request, request)) {
      globalThis.sessionStorage?.removeItem(pendingOperationStorageKey(pageId));
    }
  } catch (_) {
    // A later mount will surface the still-pending operation rather than inventing a new identity.
  }
}

// A matching ID alone is insufficient: a receipt must describe a committed
// generation in the original draft namespace and carry a usable editor state.
function isCommittedOperationReceipt(result, request) {
  if (!isObject(result) || !isObject(request)) return false;
  const state = isObject(result.result) ? result.result : result;
  return result.operation_status === "committed" &&
    result.operation_id === request.operation_id &&
    nonEmptyString(request.page_id) !== null &&
    state.page_id === request.page_id &&
    result.draft_token === request.draft_token &&
    Number.isSafeInteger(result.draft_generation) &&
    Number.isSafeInteger(request.draft_generation) &&
    result.draft_generation > request.draft_generation &&
    nonEmptyString(state.revision_id) !== null &&
    nonEmptyString(state.project_hash) !== null &&
    typeof state.dirty === "boolean";
}

function createOperationId() {
  const crypto = globalThis.crypto;
  if (typeof crypto?.randomUUID === "function") return crypto.randomUUID();
  if (typeof crypto?.getRandomValues === "function") {
    const bytes = new Uint8Array(16);
    crypto.getRandomValues(bytes);
    return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
  }
  return null;
}

function clearPendingOperationNotice(adapter) {
  adapter.root.querySelector("[data-fly-pending-operation-notice]")?.remove();
}

function showPendingOperationNotice(adapter, state = "unknown") {
  const root = adapter.root;
  let notice = root.querySelector("[data-fly-pending-operation-notice]");
  if (!notice) {
    notice = document.createElement("section");
    notice.dataset.flyPendingOperationNotice = "true";
    notice.className = "fly-browser-pending-operation rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive";
    notice.setAttribute("role", "alert");
    const message = document.createElement("p");
    message.dataset.flyPendingOperationMessage = "true";
    const check = document.createElement("button");
    check.type = "button";
    check.dataset.flyPendingOperationCheck = "true";
    check.className = "mr-2 rounded-md border px-3 py-1";
    check.textContent = "Check status";
    check.addEventListener("click", () => void adapter.resolvePendingOperation());
    const retry = document.createElement("button");
    retry.type = "button";
    retry.dataset.flyPendingOperationRetry = "true";
    retry.className = "rounded-md border px-3 py-1";
    retry.textContent = "Retry the same operation";
    retry.addEventListener("click", () => void adapter.retryPendingOperation());
    notice.append(message, check, retry);
    root.prepend(notice);
  }
  const message = notice.querySelector("[data-fly-pending-operation-message]");
  const check = notice.querySelector("[data-fly-pending-operation-check]");
  const retry = notice.querySelector("[data-fly-pending-operation-retry]");
  if (message) {
    message.textContent = state === "checking"
      ? "Checking whether the server committed the pending editor operation…"
      : state === "invalid"
        ? "The saved pending operation could not be read. Editing is paused; do not create a replacement operation."
        : state === "unavailable"
          ? "The draft session could not confirm this operation. Preserve this tab and recover the draft before continuing."
          : "The server has not confirmed this operation yet. Editing is paused. Check again or retry the exact same request with its original identity.";
  }
  if (check) check.disabled = state === "checking" || state === "invalid";
  if (retry) retry.disabled = state === "checking" || state === "invalid" || state === "unavailable";
}

function saveFailureStorageKey(pageId) {
  return SAVE_FAILURE_PREFIX + (pageId || "unbound");
}

// A response with `save_failure` is a *successful* intent whose edit reached the draft session
// but not the server document. Such a response also asks for a reload, which would discard a
// problem that only lives in the DOM, so the failure is parked in `sessionStorage` and reported
// again by the adapter that mounts after the reload. It stays there until a response reports a
// saved working copy (see `settleSaveFailure`) or it ages out, which also keeps it across a
// remount of the adapter.
function writeSaveFailure(pageId, failure) {
  try {
    globalThis.sessionStorage?.setItem(
      saveFailureStorageKey(pageId),
      JSON.stringify({
        at: Date.now(),
        status: Number.isSafeInteger(failure.status) ? failure.status : 0,
        code: nonEmptyString(failure.code) || SAVE_FAILED_CODE,
        error: (nonEmptyString(failure.error) || "").slice(
          0,
          SAVE_FAILURE_MAX_ERROR_LENGTH,
        ),
        intent: nonEmptyString(failure.intent) || "save",
        expected_revision: nonEmptyString(failure.expected_revision),
      }),
    );
  } catch (_) {
    // Storage denial only loses the message across the reload; the server-rendered toolbar
    // still shows the unsaved state.
  }
}

function clearSaveFailure(pageId) {
  try {
    globalThis.sessionStorage?.removeItem(saveFailureStorageKey(pageId));
  } catch (_) {
    // See `writeSaveFailure`.
  }
}

function readSaveFailure(pageId) {
  try {
    const raw = globalThis.sessionStorage?.getItem(
      saveFailureStorageKey(pageId),
    );
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    const age = isObject(parsed) ? Date.now() - Number(parsed.at) : NaN;
    if (!(age >= 0 && age <= SAVE_FAILURE_MAX_AGE_MS)) {
      clearSaveFailure(pageId);
      return null;
    }
    return parsed;
  } catch (_) {
    return null;
  }
}

function fencePeerWriteConflict(adapter, details = {}) {
  if (adapter.peerWriteConflict) return;
  const revision = nonEmptyString(details.revision);
  const hash = nonEmptyString(details.hash);
  const source = details.source === "server" ? "server" : "peer";
  adapter.peerWriteConflict = { revision, hash, source };
  adapter.root.dataset.flyPeerWriteConflict = "true";
  adapter.root.dispatchEvent(new CustomEvent("fly:browser-peer-write", {
    bubbles: true,
    detail: {
      code: PEER_WRITE_CONFLICT_CODE,
      pageId: adapter.pageId,
      instanceId: adapter.instanceId,
      revision,
      projectHash: hash,
      source,
    },
  }));
  if (adapter.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return;
  adapter.reportPeerWriteConflict();
  adapter.discardQueuedAuthoritativeIntents(
    details.reason ||
      (source === "server"
        ? "because the server rejected a stale revision"
        : "because another editor saved this page"),
  );
  if (adapter.lifecycleState !== ADAPTER_LIFECYCLE.STOPPED) {
    updateNetworkIndicator(adapter.root, "error", PEER_WRITE_CONFLICT_CODE);
  }
}

function reportSaveFailure(adapter, failure, request) {
  const code = nonEmptyString(failure.code);
  if (code === "REVISION_CONFLICT" || code === "PAGE_DOCUMENT_REVISION_CONFLICT") {
    const expectedRevision = nonEmptyString(failure.expected_revision);
    const currentRevision = nonEmptyString(adapter.root.dataset.flyRevision);
    if (expectedRevision && currentRevision && expectedRevision !== currentRevision) {
      // A reload has already rendered the newer server revision. Retire the
      // parked conflict instead of trapping the freshly loaded editor read-only.
      clearSaveFailure(adapter.documentScope);
      delete adapter.root.dataset.flySaveFailed;
      clearBrowserProblem(adapter);
      return;
    }
    fencePeerWriteConflict(adapter, {
      source: "server",
      reason: "because the server rejected a stale revision",
    });
    // reportPeerWriteConflict replaces the visible problem and clears this marker.
    // Restore it so the host still knows the working copy contains a rejected save.
    adapter.root.dataset.flySaveFailed = "true";
    return;
  }
  reportBrowserProblem(
    adapter,
    {
      status: Number.isSafeInteger(failure.status) ? failure.status : 0,
      result: failure,
      request,
    },
    SAVE_FAILED_CODE,
  );
  adapter.root.dataset.flySaveFailed = "true";
}

// Settles the problem region after a successful intent response.
//
// A successful response resolves the problem of an earlier request. A save failure is not a
// problem of one request: it describes the working copy. A host does not have to repeat the
// save of a document that has not changed since the save was rejected, so an intent that leaves
// the document alone (a key stroke, a toolbar toggle) is answered without `save_failure` while
// `dirty` is still `true`. Treating that answer as "resolved" would erase the explanation at
// the first key press after the reload. The parked failure therefore stands until a response
// reports a working copy that is no longer dirty.
function settleSaveFailure(adapter, result, request) {
  // A missing receipt is not proof that the operation failed or succeeded.
  if (request?.intent === "resolve_operation" && result?.operation_status === "unknown") return;
  // A clean reply from an older request cannot clear a newer peer-write fence.
  if (adapter.peerWriteConflict) return;
  if (!isObject(result)) {
    // A successful plain-text/empty response does not establish that the draft
    // was saved. Keep a previously parked failure until an explicit clean state.
    const standing = readSaveFailure(adapter.documentScope);
    if (standing) {
      if (adapter.root.dataset.flySaveFailed !== "true") {
        reportSaveFailure(adapter, standing, request);
      }
    } else {
      clearBrowserProblem(adapter);
    }
    return;
  }
  if (isObject(result.save_failure)) {
    const failure = { ...result.save_failure };
    const code = nonEmptyString(failure.code);
    if (
      (code === "REVISION_CONFLICT" || code === "PAGE_DOCUMENT_REVISION_CONFLICT") &&
      !nonEmptyString(failure.expected_revision)
    ) {
      failure.expected_revision = nonEmptyString(adapter.root.dataset.flyRevision);
    }
    writeSaveFailure(adapter.documentScope, failure);
    reportSaveFailure(adapter, failure, request);
    return;
  }
  const state = isObject(result.result) ? result.result : result;
  // Missing "dirty" is not proof that a draft was saved. Only an explicit
  // clean working-copy observation can retire a parked lost-save warning.
  const standing =
    state.dirty === false ? null : readSaveFailure(adapter.documentScope);
  if (!standing) {
    clearSaveFailure(adapter.documentScope);
    clearBrowserProblem(adapter);
    return;
  }
  // Still on screen from an earlier report: leave it alone, so that the alert is not announced
  // again for every intent. It is reported again only when another problem has replaced it.
  if (adapter.root.dataset.flySaveFailed !== "true") {
    reportSaveFailure(adapter, standing, request);
  }
}

function parseEnvelope(raw) {
  if (typeof raw !== "string") return null;
  try {
    const envelope = JSON.parse(raw);
    if (!isObject(envelope)) return null;
    if (envelope.protocol !== FLY_PROTOCOL) return null;
    if (typeof envelope.instance_id !== "string") return null;
    if (!Number.isSafeInteger(envelope.sequence) || envelope.sequence < 0)
      return null;
    if (
      !isObject(envelope.message) ||
      typeof envelope.message.type !== "string"
    )
      return null;
    return envelope;
  } catch (_) {
    return null;
  }
}

function instanceIdFor(iframe) {
  const explicit = iframe.dataset.flyInstanceId;
  if (explicit) return explicit;
  return iframe.id.endsWith("-frame") ? iframe.id.slice(0, -6) : iframe.id;
}

function ensureOverlay(frameHost, kind) {
  let overlay = frameHost.querySelector(`[data-fly-browser-overlay="${kind}"]`);
  if (overlay) return overlay;
  overlay = document.createElement("div");
  overlay.dataset.flyBrowserOverlay = kind;
  overlay.setAttribute("aria-hidden", "true");
  overlay.style.cssText =
    "display:none;position:absolute;pointer-events:none;z-index:30;box-sizing:border-box";
  if (kind === "hovered") overlay.style.border = "1px dashed rgb(96 165 250)";
  if (kind === "selected") overlay.style.border = "2px solid rgb(37 99 235)";
  if (kind === "insertion") {
    overlay.style.border = "3px solid rgb(22 163 74)";
    overlay.style.background = "rgb(22 163 74 / 0.10)";
  }
  frameHost.appendChild(overlay);
  return overlay;
}

function applyRect(overlay, rect, zoom) {
  if (!rect) {
    overlay.style.display = "none";
    return;
  }
  const scale = Number.isFinite(zoom) && zoom > 0 ? zoom : 1;
  overlay.style.display = "block";
  overlay.style.left = `${Number(rect.left || 0) * scale}px`;
  overlay.style.top = `${Number(rect.top || 0) * scale}px`;
  overlay.style.width = `${Number(rect.width || 0) * scale}px`;
  overlay.style.height = `${Number(rect.height || 0) * scale}px`;
}

function normalizedIntent(adapter, input) {
  input = isObject(input) ? input : {};
  const message = isObject(input.message) ? input.message : null;
  const intent = String(input.intent || input.type || message?.type || "")
    .trim()
    .toLowerCase();
  const payload = isObject(input.payload)
    ? { ...input.payload }
    : message
      ? { ...message }
      : {};
  delete payload.type;
  const commandSequence = Number(adapter.root.dataset.flyCommandSequence);
  if (SELECTION_HINT_FREE_INTENTS.has(intent)) {
    delete payload.selected_component_id;
  } else if (adapter.selectedId && !payload.selected_component_id) {
    payload.selected_component_id = adapter.selectedId;
  }
  return {
    protocol: FLY_PROTOCOL,
    instance_id: adapter.instanceId,
    intent,
    payload,
    sequence: Number.isSafeInteger(input.sequence) ? input.sequence : null,
    command_sequence:
      Number.isSafeInteger(commandSequence) && commandSequence >= 0 ? commandSequence : null,
    page_id: adapter.pageId,
    revision: adapter.root.dataset.flyRevision || null,
    project_hash: adapter.root.dataset.flyProjectHash || null,
    draft_token: adapter.draftSession?.token || null,
    draft_generation: Number.isSafeInteger(adapter.draftSession?.generation)
      ? adapter.draftSession.generation
      : null,
    operation_id: nonEmptyString(input.operation_id),
  };
}

function containsPoint(rect, point) {
  const left = Number(rect?.left || 0);
  const top = Number(rect?.top || 0);
  const width = Number(rect?.width || 0);
  const height = Number(rect?.height || 0);
  return (
    width >= 0 &&
    height >= 0 &&
    point.x >= left &&
    point.y >= top &&
    point.x <= left + width &&
    point.y <= top + height
  );
}

function dropPosition(rect, point, axis = "vertical", reverse = false) {
  const horizontal = axis === "horizontal";
  const origin = Number(horizontal ? rect.left || 0 : rect.top || 0);
  const extent = Math.max(
    Number(horizontal ? rect.width || 0 : rect.height || 0),
    1,
  );
  const coordinate = horizontal ? point.x : point.y;
  const ratio = (coordinate - origin) / extent;
  if (ratio <= 0.25) return reverse ? "after" : "before";
  if (ratio >= 0.75) return reverse ? "before" : "after";
  return "inside";
}

function dropOverlayRect(rect, position, axis = "vertical", reverse = false) {
  if (!rect || position === "inside") return rect;
  const line = 4;
  const beforeAtStart = !reverse;
  const atStart = position === "before" ? beforeAtStart : !beforeAtStart;
  if (axis === "horizontal") {
    const left = Number(rect.left || 0);
    return {
      left: atStart
        ? left - line / 2
        : left + Number(rect.width || 0) - line / 2,
      top: Number(rect.top || 0),
      width: line,
      height: Number(rect.height || 0),
    };
  }
  const top = Number(rect.top || 0);
  return {
    left: Number(rect.left || 0),
    top: atStart
      ? top - line / 2
      : top + Number(rect.height || 0) - line / 2,
    width: Number(rect.width || 0),
    height: line,
  };
}

function renderNetworkIndicator(root, status) {
  if (root.dataset) {
    if (status === null) delete root.dataset.flyNetworkStatus;
    else root.dataset.flyNetworkStatus = status;
  }
  const indicator = root.querySelector?.("[data-fly-network-indicator]");
  if (!indicator) return;
  let label = "";
  switch (status) {
    case "saving":
      label = indicator.dataset.flyLabelSaving ?? "Saving...";
      break;
    case "checking":
      label = indicator.dataset.flyLabelChecking ?? "Checking save status...";
      break;
    case "working":
      label = indicator.dataset.flyLabelWorking ?? "Processing editor action...";
      break;
    case "saved":
      label = indicator.dataset.flyLabelSaved ?? "Saved";
      break;
    case "error":
      label = indicator.dataset.flyLabelError ?? "Could not confirm the editor action";
      break;
  }
  if (status === null) delete indicator.dataset.flyStatus;
  else indicator.dataset.flyStatus = status;
  if (indicator.textContent !== label) indicator.textContent = label;
  const documentStatus = indicator.parentElement?.querySelector("[data-fly-document-status]");
  if (documentStatus) documentStatus.hidden = label !== "";
}

export function updateNetworkIndicator(root, status, detail = null) {
  if (!root || !root.dispatchEvent) return;
  renderNetworkIndicator(root, status);
  // Commit the full DOM state before notifying listeners, which may stop this
  // adapter or start another request synchronously.
  root.dispatchEvent(
    new CustomEvent("fly:network-status", {
      bubbles: true,
      detail: { status, detail },
    }),
  );
}

export class FlyBrowserAdapter {
  constructor(root, options = {}) {
    if (!(root instanceof Element)) {
      throw new TypeError("Fly browser root must be an Element");
    }
    this.root = root;
    this.options = options;
    this.iframe = root.querySelector(options.iframeSelector || IFRAME_SELECTOR);
    if (!(this.iframe instanceof HTMLIFrameElement)) {
      throw new Error(
        "Fly iframe canvas was not found inside the browser root",
      );
    }
    this.instanceId = instanceIdFor(this.iframe);
    this.pageId = root.dataset.flyPageId || null;
    this.documentLocale = root.dataset.flyDocumentLocale || null;
    this.documentScope = this.documentLocale
      ? JSON.stringify([this.pageId, this.documentLocale])
      : this.pageId;
    // Resolved here, enforced by `start()`: there is no default. An unset origin used to fall
    // back to the opaque-origin literal `"null"`, so a host that forgot to configure one still
    // accepted messages from the sandboxed canvas instead of refusing to mount. The dataset
    // attribute remains a fallback for hosts that do not emit `__FLY_BROWSER_CONFIG__`, and
    // `"null"` is still a valid value when the canvas really is a sandboxed `srcdoc` iframe.
    this.expectedOrigin =
      normalizeExpectedOrigin(options.expectedOrigin) ||
      normalizeExpectedOrigin(root.dataset.flyExpectedOrigin);
    // Validated before any credential is attached: this URL is read from the DOM.
    this.intentEndpoint = sameOriginUrl(
      options.intentEndpoint || root.dataset.flyIntentEndpoint || null,
    );
    this.rejectedIntentEndpoint =
      !this.intentEndpoint &&
      Boolean(options.intentEndpoint || root.dataset.flyIntentEndpoint);
    this.csrfToken = options.csrfToken || root.dataset.flyCsrfToken || null;
    // No credential is read from `localStorage`. The same-origin session cookie is sent by
    // `credentials: "same-origin"` on the intent request, so a token copy in script-readable
    // storage would only widen the XSS surface without authenticating anything new.
    this.requiresOperationReceipts = root.dataset.flyDraftContract === "rendered";
    this.draftSession = readDraftSession(this.documentScope, {
      authoritative: root.dataset.flyDraftBinding === "rendered",
      required: this.requiresOperationReceipts,
      token: root.dataset.flyRenderedDraftToken,
      generation: root.dataset.flyRenderedDraftGeneration,
    });
    this.pendingOperation = this.requiresOperationReceipts
      ? readPendingOperation(this.documentScope)
      : null;
    this.pendingOperationUnresolved = Boolean(this.pendingOperation);
    this.pendingResolutionInFlight = false;
    this.drawOverlays = options.drawOverlays !== false;
    this.postIntents = options.postIntents !== false;
    this.intentRequestGeneration = 0;
    this.latestIntentRequestGeneration = 0;
    this.latestAuthoritativeRequestGeneration = 0;
    this.pendingIntentRequests = new Map();
    // Keep document-mutating requests strictly ordered within one editor instance.
    // The next request is rebased onto the revision/draft token returned by the
    // preceding request, not onto the stale revision captured when it was clicked.
    this.authoritativeInFlight = false;
    this.queuedAuthoritativeIntents = [];
    this.peerWriteConflict = null;
    this.peerWriteSenderId = getPeerWriteSenderId(this.root);
    this.peerWriteChannel = null;
    this.lastSequence = null;
    this.geometry = new Map();
    this.dropAxes = new Map();
    this.geometryRejected = false;
    this.selectedId = null;
    this.hoveredId = null;
    this.activeDrag = null;
    this.activeDrop = null;
    this.iframePointerInside = false;
    this.zoom = 1;
    this.lifecycleState = ADAPTER_LIFECYCLE.CREATED;
    this.abortController = new AbortController();
    this.frameHost = this.iframe.parentElement || root;
    this.overlays = this.drawOverlays
      ? {
          hovered: ensureOverlay(this.frameHost, "hovered"),
          selected: ensureOverlay(this.frameHost, "selected"),
          insertion: ensureOverlay(this.frameHost, "insertion"),
        }
      : null;
  }

  start() {
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STARTED) return this;
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) {
      throw lifecycleError(
        ADAPTER_STOPPED_CODE,
        "Fly browser adapter cannot start after it has stopped.",
      );
    }
    if (!this.expectedOrigin) {
      // Fail closed. Without an origin the inbound filter would compare against `undefined` and
      // drop everything (silently broken) or have to accept everything (cross-origin hole);
      // neither is acceptable, so the mount itself is refused.
      throw lifecycleError(
        EXPECTED_ORIGIN_REQUIRED_CODE,
        "Fly browser adapter requires an explicit expected origin: set `expectedOrigin` or the `data-fly-expected-origin` attribute (use \"null\" for a sandboxed srcdoc canvas).",
      );
    }
    this.lifecycleState = ADAPTER_LIFECYCLE.STARTED;
    // Same-origin tab coordination is advisory. Only the Pages CAS is authoritative.
    // No document, CSRF/session token or draft contents travel across tabs.
    if (this.pageId && this.intentEndpoint && typeof globalThis.BroadcastChannel === "function") {
      try {
        this.peerWriteChannel = new globalThis.BroadcastChannel(PEER_WRITE_CHANNEL_NAME);
        this.peerWriteChannel.onmessage = (event) => this.onPeerWrite(event.data);
      } catch (_) {
        // Browser isolation settings may deny BroadcastChannel. Server CAS still applies.
        this.peerWriteChannel = null;
      }
    }
    // A save that failed right before the reload that produced this page: say so, because the
    // canvas now shows the server's state of the draft and nothing else explains why.
    const pendingSaveFailure = readSaveFailure(this.documentScope);
    if (pendingSaveFailure) reportSaveFailure(this, pendingSaveFailure, null);
    if (this.rejectedIntentEndpoint) {
      // Surfaced rather than silently ignored: an operator who misconfigured the endpoint needs
      // to know that intents are disabled, and a cross-origin value is worth investigating.
      reportBrowserProblem(
        this,
        {
          status: 0,
          result: {
            code: UNSAFE_INTENT_ENDPOINT_CODE,
            error:
              "Editor actions are disabled: the configured intent endpoint is not a same-origin URL.",
          },
        },
        UNSAFE_INTENT_ENDPOINT_CODE,
      );
    }
    const { signal } = this.abortController;
    window.addEventListener("message", (event) => this.onMessage(event), {
      signal,
    });
    this.root.addEventListener(
      "fly:select",
      (event) => {
        this.selectedId = event.detail?.componentId || null;
        this.drawSelection();
      },
      { signal },
    );
    this.root.addEventListener(
      "fly:hover",
      (event) => {
        this.hoveredId = event.detail?.componentId || null;
        this.drawSelection();
      },
      { signal },
    );
    this.root.addEventListener(
      "fly:insertion-overlay",
      (event) => {
        if (this.overlays) {
          applyRect(
            this.overlays.insertion,
            event.detail?.rect || null,
            this.zoom,
          );
        }
      },
      { signal },
    );
    this.root.addEventListener(
      "fly:browser-intent-response",
      (event) => {
        if (event.detail?.current === false || this.peerWriteConflict) return;
        if (event.detail?.ok === true) {
          settleSaveFailure(this, event.detail.result, event.detail.request);
        } else {
          const failure = event.detail?.result;
          if (isObject(failure) &&
              ["REVISION_CONFLICT", "PAGE_DOCUMENT_REVISION_CONFLICT"].includes(failure.code)) {
            const parked = { ...failure,
              expected_revision: nonEmptyString(event.detail?.request?.revision) ||
                nonEmptyString(this.root.dataset.flyRevision) };
            writeSaveFailure(this.documentScope, parked);
            reportSaveFailure(this, parked, event.detail.request);
          } else {
            reportBrowserProblem(this, event.detail, null);
          }
        }
      },
      { signal },
    );
    this.root.addEventListener(
      "fly:browser-intent-aborted",
      (event) => {
        if (
          event.detail?.current === false ||
          event.detail?.kind !== INTENT_ABORT_KIND.TIMEOUT
        ) {
          return;
        }
        reportBrowserProblem(
          this,
          {
            status: 0,
            result: {
              code: event.detail.code,
              error: event.detail.error,
              intent: event.detail.intent,
            },
            request: event.detail.request,
          },
          INTENT_REQUEST_TIMEOUT_CODE,
        );
      },
      { signal },
    );
    this.root.addEventListener(
      "fly:browser-error",
      (event) => {
        if (event.detail?.current === false) return;
        reportBrowserProblem(
          this,
          {
            status: 0,
            error: event.detail?.error,
            request: event.detail?.request,
          },
          NETWORK_ERROR_CODE,
        );
      },
      { signal },
    );
    this.bindSsrControls(signal);
    this.requestCanvasSnapshot();
    this.root.dataset.flyBrowserMounted = "true";
    if (this.pendingOperation) {
      showPendingOperationNotice(this, this.pendingOperation.invalid ? "invalid" : "unknown");
      if (!this.pendingOperation.invalid) {
        queueMicrotask(() => void this.resolvePendingOperation());
      }
    }
    this.root.dispatchEvent(
      new CustomEvent("fly:browser-ready", {
        bubbles: true,
        detail: { instanceId: this.instanceId, adapter: this },
      }),
    );
    return this;
  }

  stop() {
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return this;
    this.lifecycleState = ADAPTER_LIFECYCLE.STOPPED;
    this.latestIntentRequestGeneration = ++this.intentRequestGeneration;
    this.latestAuthoritativeRequestGeneration = this.latestIntentRequestGeneration;
    for (const record of this.pendingIntentRequests.values()) {
      if (record.timeoutId !== null) {
        globalThis.clearTimeout(record.timeoutId);
      }
      if (!record.controller.signal.aborted) {
        record.abort.code = INTENT_REQUEST_ABORTED_CODE;
        record.abort.kind = INTENT_ABORT_KIND.ADAPTER_STOP;
        record.abort.error =
          "Editor action cancelled because the adapter stopped.";
        record.controller.abort(record.abort.error);
      }
    }
    this.pendingIntentRequests.clear();
    for (const queued of this.queuedAuthoritativeIntents.splice(0)) {
      queued.resolve(null);
    }
    this.abortController.abort();
    this.peerWriteChannel?.close();
    this.peerWriteChannel = null;
    this.peerWriteConflict = null;
    delete this.root.dataset.flyPeerWriteConflict;
    this.root.dataset.flyBrowserMounted = "false";
    this.root.dataset.flyCanvasConnected = "false";
    delete this.root.dataset.flyResourceLimited;
    delete this.root.dataset.flyQueuedIntentsDiscarded;
    this.root.querySelector(RESOURCE_STATUS_SELECTOR)?.remove();
    clearBrowserProblem(this);
    clearPendingOperationNotice(this);
    renderNetworkIndicator(this.root, null);
    this.lastSequence = null;
    this.geometry.clear();
    this.dropAxes.clear();
    this.selectedId = null;
    this.hoveredId = null;
    this.zoom = 1;
    this.cancelDrag();
    this.drawSelection();
    for (const overlay of Object.values(this.overlays || {})) overlay.remove();
    if (this.root[ADAPTER_KEY] === this) delete this.root[ADAPTER_KEY];
    return this;
  }

  // The one place where the adapter changes the selection. A selection that changes is
  // announced with `fly:select`, whatever caused it: the host bootstrap retargets the
  // server-rendered forms on that event, so a change without it leaves the forms on the
  // previous component. Selecting the selected component again announces nothing.
  select(componentId, source, sourceElement = null) {
    const next = componentId || null;
    const changed = next !== this.selectedId;
    this.selectedId = next;
    this.drawSelection();
    if (!changed) return;
    this.root.dispatchEvent(
      new CustomEvent("fly:select", {
        bubbles: true,
        detail: { componentId: next, source },
      }),
    );
    // A hydrated control island owns only selections originating inside that island.
    // Raw canvas markup can remain classic-JS-owned beside hydrated Dioxus controls.
    const wasmOwnsSelection =
      source === "ssr-control" &&
      sourceElement instanceof Element &&
      sourceElement.closest("[data-fly-wasm-hydrated='true']") !== null;
    if (
      this.postIntents &&
      this.intentEndpoint &&
      !wasmOwnsSelection &&
      source !== "server"
    ) {
      void this.emitIntent("select", { component_id: next });
    }
  }

  requestCanvasSnapshot() {
    const target = this.iframe.contentWindow;
    if (!target || this.lifecycleState !== ADAPTER_LIFECYCLE.STARTED) return;
    const sequence = (canvasRequestSequences.get(this.iframe) ?? 0) + 1;
    if (!Number.isSafeInteger(sequence)) return;
    // Opaque srcdoc origins cannot be addressed literally. This control message carries
    // no draft, credential or document content; the frame checks source and instance.
    const targetOrigin = this.expectedOrigin === "null" ? "*" : this.expectedOrigin;
    target.postMessage(JSON.stringify({
      protocol: FLY_PROTOCOL,
      instance_id: this.instanceId,
      sequence,
      message: { type: "request_snapshot" },
    }), targetOrigin);
    canvasRequestSequences.set(this.iframe, sequence);
  }

  onMessage(event) {
    if (event.source !== this.iframe.contentWindow) return;
    if (event.origin !== this.expectedOrigin) return;
    if (typeof event.data === "string") {
      const limit = limitFor(
        this,
        "maxMessageBytes",
        "flyMaxMessageBytes",
        DEFAULT_MAX_MESSAGE_BYTES,
      );
      const observed = utf8ByteLength(event.data);
      if (observed > limit) {
        reportResourceLimit(
          this,
          { kind: "message_bytes", limit, observed },
          "message_bytes",
        );
        return;
      }
    }
    const envelope = parseEnvelope(event.data);
    if (!envelope || envelope.instance_id !== this.instanceId) return;
    if (this.lastSequence !== null && envelope.sequence <= this.lastSequence)
      return;
    this.lastSequence = envelope.sequence;
    if (envelope.message?.type === "pointer_moved") {
      this.iframePointerInside = true;
    }
    this.applyBrowserMessage(envelope.message);
    const detail = {
      protocol: envelope.protocol,
      instanceId: envelope.instance_id,
      sequence: envelope.sequence,
      message: envelope.message,
      iframeId: this.iframe.id,
      pageId: this.pageId,
      revision: this.root.dataset.flyRevision || null,
      projectHash: this.root.dataset.flyProjectHash || null,
    };
    this.root.dispatchEvent(
      new CustomEvent("fly:canvas-message", { bubbles: true, detail }),
    );
    if (this.postIntents && this.shouldPost(envelope.message.type)) {
      void this.postIntent(detail);
    }
  }

  applyBrowserMessage(message) {
    if (message?.type === "geometry_snapshot") {
      if (isObject(message.resource_limit)) {
        this.geometryRejected = true;
        this.invalidateCanvasGeometry();
        reportResourceLimit(this, message.resource_limit, "geometry_components");
        return;
      }
      const components = Array.isArray(message.components)
        ? message.components
        : [];
      const limit = limitFor(
        this,
        "maxGeometryComponents",
        "flyMaxGeometryComponents",
        DEFAULT_MAX_GEOMETRY_COMPONENTS,
      );
      if (components.length > limit) {
        this.geometryRejected = true;
        this.invalidateCanvasGeometry();
        reportResourceLimit(
          this,
          { kind: "geometry_components", limit, observed: components.length },
          "geometry_components",
        );
        return;
      }
      if (this.root.dataset.flyResourceLimited === "geometry_components") {
        delete this.root.dataset.flyResourceLimited;
        this.root.querySelector(RESOURCE_STATUS_SELECTOR)?.remove();
      }
    }
    switch (message.type) {
      case "ready":
        this.root.dataset.flyCanvasConnected = "true";
        break;
      case "viewport_changed":
        this.zoom =
          Number.isFinite(message.zoom) && message.zoom > 0
            ? message.zoom
            : this.zoom;
        this.drawSelection();
        this.drawDrop();
        break;
      case "geometry_snapshot":
        this.geometry.clear();
        this.dropAxes.clear();
        this.activeDrop = null;
        for (const component of message.components || []) {
          if (component?.component_id && component?.rect) {
            this.geometry.set(component.component_id, component.rect);
            this.dropAxes.set(component.component_id, {
              axis: component.drop_axis === "horizontal" ? "horizontal" : "vertical",
              reverse: component.drop_reverse === true,
            });
          }
        }
        this.geometryRejected = this.geometry.size === 0;
        if (this.geometryRejected) this.cancelDrag();
        this.drawSelection();
        this.drawDrop();
        break;
      case "focus_requested":
        this.select(message.component_id, "iframe");
        break;
      case "hover_requested":
        this.hoveredId = message.component_id || null;
        this.drawSelection();
        break;
      case "drag_moved":
        this.updateDropCandidate(message.position);
        break;
      case "drop_requested":
        void this.commitDrop(message.position);
        break;
      case "cancel_drag_requested":
        this.cancelDrag();
        break;
      case "teardown":
        this.root.dataset.flyCanvasConnected = "false";
        this.iframePointerInside = false;
        // Not a selection: the canvas went away, and the forms that the server rendered still
        // name the component that the server holds. They keep it, so nothing is announced.
        this.selectedId = null;
        this.hoveredId = null;
        this.invalidateCanvasGeometry();
        break;
      default:
        break;
    }
  }

  bindSsrControls(signal) {
    for (const element of this.root.querySelectorAll("[data-fly-block-id]")) {
      // The server renders `data-fly-can-drag="false"` when the drag-and-drop capability is
      // denied. The endpoint refuses the drop either way; this only keeps the palette from
      // offering a gesture that can end in nothing but a refusal.
      if (element.dataset.flyCanDrag === "false") continue;
      element.setAttribute("draggable", "true");
      element.addEventListener(
        "dragstart",
        (event) => {
          const blockId = element.dataset.flyBlockId;
          if (!blockId) return;
          if (element.closest("[data-fly-wasm-hydrated='true']")) {
            const nativeDragHandle =
              event.target instanceof Element &&
              event.target.closest(
                "[data-fly-action='begin-block-drag'][draggable='true']",
              );
            if (!nativeDragHandle) event.preventDefault();
            return;
          }
          if (!this.beginDrag({ kind: "block", block_id: blockId })) {
            event.preventDefault();
            return;
          }
          event.dataTransfer?.setData("application/x-fly-block", blockId);
          event.dataTransfer?.setData("text/plain", blockId);
        },
        { signal },
      );
      element.addEventListener("dragend", () => this.cancelDrag(), { signal });
    }
    for (const element of this.root.querySelectorAll(
      "[data-fly-component-id]",
    )) {
      element.setAttribute("draggable", "true");
    }
    // Component markup is a nested tree. Per-element click/drag listeners bubble
    // through every ancestor component and used to leave the outermost ancestor
    // selected or dragged. Delegate once and resolve the nearest component instead.
    this.root.addEventListener(
      "click",
      (event) => {
        const componentElement =
          event.target instanceof Element
            ? event.target.closest("[data-fly-canvas] [data-fly-component-id]")
            : null;
        if (
          !(componentElement instanceof Element) ||
          !this.root.contains(componentElement)
        ) {
          return;
        }
        const componentId = componentElement.dataset.flyComponentId;
        if (!componentId) return;
        // Preview links and form controls must not navigate or submit while the
        // author is selecting a component in the canvas.
        event.preventDefault();
        this.select(componentId, "ssr-control", componentElement);
      },
      { signal },
    );
    this.root.addEventListener(
      "dragstart",
      (event) => {
        const componentElement =
          event.target instanceof Element
            ? event.target.closest("[data-fly-component-id]")
            : null;
        if (
          !(componentElement instanceof Element) ||
          !this.root.contains(componentElement)
        ) {
          return;
        }
        const componentId = componentElement.dataset.flyComponentId;
        if (!componentId) return;
        if (componentElement.closest("[data-fly-wasm-hydrated='true']")) {
          this.select(componentId, "ssr-control", componentElement);
          event.preventDefault();
          return;
        }
        if (!this.beginDrag({ kind: "component", component_id: componentId })) {
          event.preventDefault();
          return;
        }
        event.dataTransfer?.setData("application/x-fly-component", componentId);
        event.dataTransfer?.setData("text/plain", componentId);
        this.select(componentId, "ssr-control", componentElement);
      },
      { signal },
    );
    this.root.addEventListener(
      "dragend",
      () => this.cancelDrag(),
      { signal },
    );
    this.root.addEventListener(
      "click",
      (event) => {
        const actionElement =
          event.target instanceof Element
            ? event.target.closest("[data-fly-action]")
            : null;
        if (!(actionElement instanceof Element)) return;
        const action = actionElement.dataset.flyAction;
        if (!action) return;
        if (
          action !== "select-component" &&
          actionElement.closest("[data-fly-wasm-hydrated='true']")
        ) {
          return;
        }
        switch (action) {
          case "insert-block": {
            event.preventDefault();
            const blockId = actionElement.closest("[data-fly-block-id]")
              ?.dataset.flyBlockId;
            if (blockId)
              void this.emitIntent("insert_block", { block_id: blockId });
            break;
          }
          case "begin-block-drag": {
            event.preventDefault();
            const blockId = actionElement.closest("[data-fly-block-id]")
              ?.dataset.flyBlockId;
            if (blockId) this.beginDrag({ kind: "block", block_id: blockId });
            break;
          }
          case "select-component":
            this.select(actionElement.dataset.flyComponentId, "ssr-control", actionElement);
            break;
          default: {
            if (!action.startsWith("intent:")) break;
            event.preventDefault();
            const intent = action.slice(7);
            if (intent === "begin_selected_move") {
              if (this.selectedId) {
                this.beginDrag({ kind: "component", component_id: this.selectedId });
              }
            } else if (intent === "cancel_drag") {
              this.cancelDrag();
            } else {
              void this.emitIntent(intent, {});
            }
          }
        }
      },
      { signal },
    );
    // A control whose value is the payload (`<select>`) acts on `change`, not on `click`.
    this.root.addEventListener(
      "change",
      (event) => {
        const actionElement =
          event.target instanceof Element
            ? event.target.closest("[data-fly-action]")
            : null;
        if (!(actionElement instanceof HTMLSelectElement)) return;
        const action = actionElement.dataset.flyAction;
        switch (action) {
          case "set-viewport":
            this.navigateRouteQuery(
              actionElement.dataset.flyRouteQuery,
              actionElement.value,
            );
            break;
        }
      },
      { signal },
    );
    this.iframe.addEventListener(
      "pointerenter",
      () => {
        this.iframePointerInside = true;
      },
      { signal },
    );
    this.iframe.addEventListener(
      "mouseenter",
      () => {
        this.iframePointerInside = true;
      },
      { signal },
    );
    const leaveIframe = () => {
      this.iframePointerInside = false;
      if (this.activeDrag) this.cancelDrag();
    };
    this.iframe.addEventListener("pointerleave", leaveIframe, { signal });
    this.iframe.addEventListener("mouseleave", leaveIframe, { signal });
    // Pointer events originating in the iframe do not bubble into the host document. When the
    // pointer returns to the host after crossing the frame boundary, use its viewport geometry
    // as a fallback for browsers that suppress pointerleave while a drag is active.
    this.root.ownerDocument.addEventListener(
      "pointermove",
      (event) => {
        if (!this.activeDrag || !this.iframePointerInside) return;
        const bounds = this.iframe.getBoundingClientRect();
        if (
          event.clientX < bounds.left ||
          event.clientX > bounds.right ||
          event.clientY < bounds.top ||
          event.clientY > bounds.bottom
        ) {
          leaveIframe();
        }
      },
      { signal, passive: true },
    );
    this.iframe.addEventListener(
      "load",
      () => {
        this.lastSequence = null;
        this.iframePointerInside = false;
        this.root.dataset.flyCanvasConnected = "false";
        this.invalidateCanvasGeometry();
        this.requestCanvasSnapshot();
      },
      { signal },
    );
  }

  // View state the server renders from the request — the previewed viewport — travels in the
  // route, next to the draft token. It needs no draft session, so it also works for a read-only
  // caller, and it survives the reload that follows every mutating intent. The server ignores
  // a value it does not know, so a stale or hand-edited route renders the default.
  //
  // The empty value states "no route value": it removes the key, which is how a control leaves
  // a value it wrote. Nothing is navigated when the route already says what was chosen.
  navigateRouteQuery(key, value) {
    if (typeof key !== "string" || !key) return false;
    if (typeof value !== "string") return false;
    let url;
    try {
      url = new URL(globalThis.location.href);
    } catch (_) {
      return false;
    }
    if (value) {
      if (url.searchParams.get(key) === value) return false;
      url.searchParams.set(key, value);
    } else {
      if (!url.searchParams.has(key)) return false;
      url.searchParams.delete(key);
    }
    globalThis.location.assign(url.toString());
    return true;
  }

  updateDropCandidate(point) {
    if (!this.activeDrag || !isObject(point)) {
      this.activeDrop = null;
      this.drawDrop();
      return null;
    }
    const candidates = [];
    for (const [componentId, rect] of this.geometry.entries()) {
      if (
        this.activeDrag.kind === "component" &&
        this.activeDrag.component_id === componentId
      ) {
        continue;
      }
      if (!containsPoint(rect, point)) continue;
      candidates.push({
        componentId,
        rect,
        dropAxis: this.dropAxes.get(componentId) || {
          axis: "vertical",
          reverse: false,
        },
        area:
          Math.max(Number(rect.width || 0), 0) *
          Math.max(Number(rect.height || 0), 0),
      });
    }
    candidates.sort((left, right) => left.area - right.area);
    const target = candidates[0] || null;
    this.activeDrop = target
      ? {
          target_component_id: target.componentId,
          position: dropPosition(
            target.rect,
            point,
            target.dropAxis.axis,
            target.dropAxis.reverse,
          ),
          rect: target.rect,
          axis: target.dropAxis.axis,
          reverse: target.dropAxis.reverse,
        }
      : null;
    this.drawDrop();
    return this.activeDrop;
  }

  async commitDrop(point) {
    const candidate = this.updateDropCandidate(point);
    if (!candidate || !this.activeDrag) {
      this.cancelDrag();
      return null;
    }
    const payload = {
      source: { ...this.activeDrag },
      target_component_id: candidate.target_component_id,
      position: candidate.position,
    };
    this.cancelDrag();
    return this.emitIntent("drop", payload);
  }

  invalidateCanvasGeometry() {
    this.geometry.clear();
    this.dropAxes.clear();
    this.cancelDrag();
    this.drawSelection();
  }

  beginDrag(source) {
    // The canvas explicitly reported that its target map is unusable.
    if (this.geometryRejected) return false;
    this.activeDrag = source;
    this.activeDrop = null;
    this.root.dataset.flyDragging = source.kind;
    this.drawDrop();
    return true;
  }

  cancelDrag() {
    this.activeDrag = null;
    this.activeDrop = null;
    delete this.root.dataset.flyDragging;
    this.drawDrop();
  }

  emitIntent(intent, payload = {}) {
    // DOM handlers can retain a reference after unmount. Never emit or send a
    // mutating intent from an adapter whose lifecycle has ended.
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) {
      return Promise.resolve(null);
    }
    const request = normalizedIntent(this, { intent, payload });
    const authoritative = isAuthoritativeIntent(request.intent, this.requiresOperationReceipts);
    if (authoritative && this.requiresOperationReceipts &&
        this.refreshPendingOperationFence()) {
      return Promise.resolve(this.rejectPendingOperation(request));
    }
    // Fence before DOM listeners can consume an edit intent; POST-only gating
    // would let another host apply a gesture from a stale document locally.
    if (authoritative && this.peerWriteConflict) {
      this.rejectPeerWriteIntent(request);
      return Promise.resolve(null);
    }
    this.root.dispatchEvent(
      new CustomEvent("fly:browser-intent", {
        bubbles: true,
        detail: request,
      }),
    );
    if (this.postIntents) return this.postIntent(request);
    return Promise.resolve(null);
  }

  refreshPendingOperationFence() {
    // A different root can have reserved the shared slot after this adapter
    // mounted. Keep our own in-flight queue semantics, but never emit a new
    // intent from an idle root over another unresolved operation.
    if (!this.pendingOperation && !this.authoritativeInFlight &&
        !this.pendingResolutionInFlight) {
      const pending = readPendingOperation(this.documentScope);
      if (pending) {
        this.pendingOperation = pending;
        this.pendingOperationUnresolved = true;
      }
    }
    return this.pendingOperationUnresolved;
  }

  clearPendingOperation() {
    clearPendingOperationStorage(this.documentScope, this.pendingOperation?.request);
    this.pendingOperation = null;
    this.pendingOperationUnresolved = false;
    clearPendingOperationNotice(this);
  }

  rejectPendingOperation(request) {
    this.root.dispatchEvent(new CustomEvent("fly:browser-intent-rejected", {
      bubbles: true,
      detail: {
        code: "PENDING_OPERATION_UNRESOLVED",
        intent: request?.intent || null,
        pageId: this.pageId,
        operationId: this.pendingOperation?.request?.operation_id || null,
      },
    }));
    showPendingOperationNotice(this,
      this.pendingResolutionInFlight || this.authoritativeInFlight ? "checking" :
        this.pendingOperation?.invalid ? "invalid" :
          this.pendingOperation?.request?.draft_token !== this.draftSession?.token ? "unavailable" : "unknown");
    return null;
  }

  async resolvePendingOperation() {
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED ||
        !this.requiresOperationReceipts || !this.pendingOperation ||
        this.authoritativeInFlight || this.pendingResolutionInFlight) return null;
    if (this.pendingOperation.invalid) {
      this.pendingOperationUnresolved = true;
      showPendingOperationNotice(this, "invalid");
      return null;
    }
    const pendingRequest = this.pendingOperation.request;
    const operationId = pendingRequest?.operation_id;
    if (typeof operationId !== "string" || !operationId) {
      this.pendingOperationUnresolved = true;
      showPendingOperationNotice(this, "invalid");
      return null;
    }
    this.pendingOperationUnresolved = true;
    // Never resolve an old envelope against a different draft's receipt namespace.
    if (!nonEmptyString(this.pageId) ||
        !nonEmptyString(pendingRequest.page_id) ||
        pendingRequest.page_id !== this.pageId ||
        pendingRequest.draft_token !== this.draftSession?.token ||
        !samePendingRequest(readPendingOperation(this.documentScope)?.request, pendingRequest)) {
      showPendingOperationNotice(this, "unavailable");
      return null;
    }
    return this.postIntent({
      intent: "resolve_operation",
      payload: {},
      operation_id: operationId,
    }, { resolvingPending: true });
  }

  async retryPendingOperation() {
    const pending = this.pendingOperation;
    if (!this.requiresOperationReceipts || !pending || pending.invalid || !isObject(pending.request)) {
      showPendingOperationNotice(this, "invalid");
      return null;
    }
    const request = pending.request;
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED ||
        this.authoritativeInFlight || this.pendingResolutionInFlight) return null;
    if (
      !nonEmptyString(this.pageId) ||
      !nonEmptyString(request.page_id) ||
      request.page_id !== this.pageId ||
      !nonEmptyString(request.draft_token) ||
      request.draft_token !== this.draftSession?.token ||
      typeof request.operation_id !== "string" ||
      !Number.isSafeInteger(request.draft_generation) ||
      request.draft_generation < 1
    ) {
      showPendingOperationNotice(this, "unavailable");
      return null;
    }
    if (!samePendingRequest(readPendingOperation(this.documentScope)?.request, request)) {
      showPendingOperationNotice(this, "unavailable");
      return null;
    }
    return this.postIntent(request, {
      preserveOriginalRequest: true,
      retryPending: true,
    });
  }

  shouldPost(type) {
    return ["key_stroke"].includes(type);
  }

  // BroadcastChannel delivers messages only to other channel instances.
  // An event received for the same page invalidates this adapter's observed
  // write base. Reject subsequent mutations rather than replaying local edits
  // onto a different editor's revision without user review.
  rejectPeerWriteIntent(request) {
    this.root.dispatchEvent(new CustomEvent("fly:browser-intent-rejected", {
      bubbles: true,
      detail: {
        code: PEER_WRITE_CONFLICT_CODE,
        intent: request.intent,
        instanceId: this.instanceId,
        pageId: this.pageId,
      },
    }));
    this.reportPeerWriteConflict();
    return null;
  }

  onPeerWrite(message) {
    if (
      this.lifecycleState !== ADAPTER_LIFECYCLE.STARTED ||
      !this.pageId ||
      this.peerWriteConflict ||
      !validPeerWriteMessage(message) ||
      message.pageId !== this.documentScope
    ) return;

    const { revision, hash, senderId } = message;
    if (senderId === this.peerWriteSenderId) {
      // The Leptos/Rust and classic JS adapters may each own a channel in this
      // document. Their own confirmed writes advance the shared baseline.
      this.root.dataset.flyRevision = revision;
      this.root.dataset.flyProjectHash = hash;
      return;
    }
    if (
      revision === this.root.dataset.flyRevision &&
      hash === this.root.dataset.flyProjectHash
    ) return;

    fencePeerWriteConflict(this, {
      revision,
      hash,
      source: "peer",
      reason: "because another editor saved this page",
    });
  }

  reportPeerWriteConflict() {
    const serverConflict = this.peerWriteConflict?.source === "server";
    reportBrowserProblem(this, {
      result: {
        code: PEER_WRITE_CONFLICT_CODE,
        error: serverConflict
          ? "The server rejected this save because the page changed in another session. Preserve your unsaved changes, then reload the latest document before editing again."
          : "Another editor saved this page. Preserve any unsaved changes, then reload the latest document before making further edits.",
      },
    }, PEER_WRITE_CONFLICT_CODE);
  }

  discardQueuedAuthoritativeIntents(reason) {
    const discarded = this.queuedAuthoritativeIntents.splice(0);
    for (const queued of discarded) queued.resolve(null);
    if (discarded.length === 0 || this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return;
    this.root.dataset.flyQueuedIntentsDiscarded = String(discarded.length);
    const message = discarded.length === 1
      ? `One queued editor change was not sent ${reason}.`
      : `${discarded.length} queued editor changes were not sent ${reason}.`;
    this.root.dispatchEvent(new CustomEvent("fly:browser-intents-discarded", {
      bubbles: true,
      detail: {
        code: UNSENT_INTENTS_CODE,
        count: discarded.length,
        intents: discarded.map(({ input }) => input.intent),
        error: message,
        instanceId: this.instanceId,
        pageId: this.pageId,
      },
    }));
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return;
    const status = ensureProblemStatus(this);
    queueMicrotask(() => {
      if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return;
      if (!this.root.dataset.flyBrowserProblem) {
        this.root.dataset.flyBrowserProblem = UNSENT_INTENTS_CODE;
      }
      status.textContent = [status.textContent, message].filter(Boolean).join(" ");
    });
  }

  rejectPendingIntent(request, limit, observed) {
    const message =
      nonEmptyString(this.options?.pendingIntentLimitMessage) ||
      nonEmptyString(this.root.dataset.flyPendingIntentLimitMessage) ||
      "Editor action limit reached.";
    const error = `${message} ${observed}/${limit}.`;
    const detail = {
      code: PENDING_INTENT_LIMIT_CODE,
      error,
      intent: request.intent || null,
      limit,
      observed,
      instanceId: this.instanceId,
      pageId: this.pageId,
    };
    this.root.dispatchEvent(
      new CustomEvent("fly:browser-intent-rejected", {
        bubbles: true,
        detail,
      }),
    );
    reportBrowserProblem(
      this,
      {
        status: 0,
        result: {
          code: detail.code,
          error: detail.error,
          intent: detail.intent,
        },
        request,
      },
      PENDING_INTENT_LIMIT_CODE,
    );
    return null;
  }

  isCurrentIntentRequest(record) {
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED || this.peerWriteConflict) {
      return false;
    }
    if (record.resolvesOperation) {
      return this.pendingOperation?.request?.operation_id === record.operationId;
    }
    if (record.authoritative) {
      return record.requestGeneration === this.latestAuthoritativeRequestGeneration;
    }
    return !record.readStartedDuringWrite &&
      record.requestGeneration === this.latestIntentRequestGeneration &&
      record.requestGeneration > this.latestAuthoritativeRequestGeneration;
  }

  reportIntentTimeout(record) {
    const message =
      nonEmptyString(this.options?.intentRequestTimeoutMessage) ||
      nonEmptyString(this.root.dataset.flyIntentRequestTimeoutMessage) ||
      "Editor action timed out";
    record.abort.code = INTENT_REQUEST_TIMEOUT_CODE;
    record.abort.kind = INTENT_ABORT_KIND.TIMEOUT;
    record.abort.error = `${message} after ${record.timeoutMs} ms.`;
    const current = this.isCurrentIntentRequest(record);
    const detail = {
      code: record.abort.code,
      error: record.abort.error,
      intent: record.intent,
      timeoutMs: record.timeoutMs,
      requestGeneration: record.requestGeneration,
      current,
      instanceId: this.instanceId,
      pageId: this.pageId,
    };
    this.root.dispatchEvent(
      new CustomEvent("fly:browser-intent-timeout", {
        bubbles: true,
        detail,
      }),
    );
    // The deadline, not Fetch's rejection, owns this transition. A custom
    // transport may ignore AbortSignal or finish reporting its abort later.
    // Timeout listeners can stop this mount or supersede the request inline.
    if (current && !record.controller.signal.aborted && this.isCurrentIntentRequest(record)) {
      updateNetworkIndicator(this.root, "error", INTENT_REQUEST_TIMEOUT_CODE);
    }
  }

  /**
   * @param {unknown} input
   * @param {IntentTransportOptions} requestOptions
   */
  async postIntent(input, requestOptions = {}) {
    if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return null;
    if (!this.intentEndpoint) return null;
    const preserveOriginalRequest = isObject(requestOptions) && requestOptions.preserveOriginalRequest === true;
    const retryPending = isObject(requestOptions) && requestOptions.retryPending === true;
    let request = preserveOriginalRequest && isObject(input)
      ? { ...input, payload: isObject(input.payload) ? { ...input.payload } : {} }
      : normalizedIntent(this, input);
    if (!request.intent) return null;
    const resolvesOperation = request.intent === "resolve_operation";
    // A receipt lookup and a retry of that same operation are mutually exclusive.
    // A lookup is authoritative for recovery, independent of selection/hover generations.
    if (resolvesOperation && (
      !this.requiresOperationReceipts ||
      !this.pendingOperation?.request ||
      !nonEmptyString(request.page_id) ||
      request.operation_id !== this.pendingOperation.request.operation_id ||
      request.page_id !== this.pendingOperation.request.page_id ||
      request.draft_token !== this.pendingOperation.request.draft_token ||
      !samePendingRequest(readPendingOperation(this.documentScope)?.request, this.pendingOperation.request) ||
      this.pendingResolutionInFlight || this.authoritativeInFlight
    )) return null;

    const limit = limitFor(
      this,
      "maxPendingIntentRequests",
      "flyMaxPendingIntentRequests",
      DEFAULT_MAX_PENDING_INTENT_REQUESTS,
    );
    const observed =
      this.pendingIntentRequests.size + this.queuedAuthoritativeIntents.length + 1;
    if (observed > limit) {
      return this.rejectPendingIntent(request, limit, observed);
    }

    // The strict Pages host commits draft context and generation even for
    // selection/hover requests. Serialize and receipt those requests as well;
    // only resolve_operation is a pure lookup that cannot advance the draft.
    const authoritative = isAuthoritativeIntent(request.intent, this.requiresOperationReceipts);
    if (authoritative && this.peerWriteConflict) {
      return this.rejectPeerWriteIntent(request);
    }
    if (
      authoritative &&
      this.requiresOperationReceipts &&
      !retryPending &&
      this.refreshPendingOperationFence()
    ) {
      return this.rejectPendingOperation(request);
    }
    const queuedSignal = normalizedTransportOptions(requestOptions).signal;
    if (queuedSignal?.aborted) return null;
    if (authoritative && this.pendingResolutionInFlight) {
      return this.rejectPendingOperation(request);
    }
    if (retryPending && this.authoritativeInFlight) return null;
    if (authoritative && this.authoritativeInFlight) {
      // A second write must not race the first with the same observed draft
      // generation/revision. Preserve the clicked target and payload while
      // refreshing transport metadata when the first write finishes.
      return new Promise((resolve) => {
        this.queuedAuthoritativeIntents.push({
          input: {
            intent: request.intent,
            payload: request.payload,
            sequence: request.sequence,
          },
          requestOptions,
          resolve,
        });
      });
    }
    if (authoritative && this.requiresOperationReceipts) {
      if (!request.operation_id) request.operation_id = createOperationId();
      if (
        !request.operation_id ||
        !nonEmptyString(request.page_id) ||
        !nonEmptyString(request.draft_token) ||
        !Number.isSafeInteger(request.draft_generation) ||
        request.draft_generation < 1
      ) {
        reportBrowserProblem(this, {
          result: {
            code: "PENDING_OPERATION_IDENTITY_UNAVAILABLE",
            error: "The editor could not establish a durable operation identity, page binding, and draft generation. No request was sent.",
          },
          request,
        }, "PENDING_OPERATION_IDENTITY_UNAVAILABLE");
        return null;
      }
      if (!writePendingOperation(this.documentScope, request, retryPending)) {
        // A competing root may have reserved the slot during a synchronous
        // DOM listener. Never replace that envelope with the outgoing one.
        if (this.refreshPendingOperationFence()) {
          return this.rejectPendingOperation(request);
        }
        reportBrowserProblem(this, {
          result: {
            code: "PENDING_OPERATION_STORAGE_UNAVAILABLE",
            error: "The pending operation could not be stored in this browser tab. No request was sent; enable session storage or use a supported browser.",
          },
          request,
        }, "PENDING_OPERATION_STORAGE_UNAVAILABLE");
        return null;
      }
      this.pendingOperation = {
        at: Date.now(),
        request: JSON.parse(JSON.stringify(request)),
      };
      if (!retryPending) this.pendingOperationUnresolved = false;
      else showPendingOperationNotice(this, "checking");
    }
    if (authoritative) this.authoritativeInFlight = true;
    if (resolvesOperation) {
      this.pendingResolutionInFlight = true;
      showPendingOperationNotice(this, "checking");
    }
    // A failed, redirected, unconfirmed or navigation-producing write does not
    // establish the revision the next queued mutation must use.
    let acknowledgedAuthoritativeResult = false;
    let operationCommitted = false;
    let shouldResolvePendingAfterRequest = false;

    const transport = normalizedTransportOptions(requestOptions);
    const abort = newAbortMetadata();
    const controller = new AbortController();
    const releaseForwardedAbort = forwardAbortSignal(
      transport.signal,
      controller,
      abort,
    );
    const requestKey = Symbol("fly.browser.intent.request");
    const requestGeneration = ++this.intentRequestGeneration;
    // A read-only selection/preview must not make a preceding edit's successful
    // acknowledgement stale. Conversely, an old read must not overwrite state
    // after a newer edit was submitted.
    const readStartedDuringWrite = !authoritative &&
      (this.authoritativeInFlight || this.pendingResolutionInFlight ||
        this.queuedAuthoritativeIntents.length > 0);
    this.latestIntentRequestGeneration = requestGeneration;
    if (authoritative) this.latestAuthoritativeRequestGeneration = requestGeneration;
    const record = {
      abort,
      controller,
      authoritative,
      resolvesOperation,
      readStartedDuringWrite,
      intent: request.intent,
      operationId: request.operation_id,
      requestGeneration,
      timeoutId: null,
      timeoutMs: limitFor(
        this,
        "intentRequestTimeoutMs",
        "flyIntentRequestTimeoutMs",
        DEFAULT_INTENT_REQUEST_TIMEOUT_MS,
      ),
    };
    this.pendingIntentRequests.set(requestKey, record);
    // A view request started alongside a writer must not replace its visible
    // progress. Receipt lookups never submit a new save.
    if (this.isCurrentIntentRequest(record)) {
      const status = resolvesOperation ? "checking"
        : request.intent === "save" ? "saving"
        : READ_ONLY_INTENTS.has(request.intent) ? "reading" : "working";
      updateNetworkIndicator(this.root, status);
    }

    const headers = {
      "content-type": "application/json",
      "x-fly-browser": ADAPTER_VERSION,
    };
    if (this.csrfToken) headers["x-csrf-token"] = this.csrfToken;

    if (!controller.signal.aborted) {
      record.timeoutId = globalThis.setTimeout(() => {
        if (
          !this.pendingIntentRequests.has(requestKey) ||
          controller.signal.aborted
        ) {
          return;
        }
        this.reportIntentTimeout(record);
        controller.abort(record.abort.error);
      }, record.timeoutMs);
    }

    try {
      const { response, result } = await fetchIntentResult(this.intentEndpoint, {
        method: "POST",
        credentials: "same-origin",
        // The initially validated same-origin URL may respond with a redirect.
        // Never follow a redirected mutation or forward its CSRF header.
        redirect: "error",
        headers,
        body: JSON.stringify(request),
        signal: controller.signal,
      });
      // Cancellation may win after the transport settled but before this
      // continuation resumes. It must still prevent response side effects.
      if (controller.signal.aborted) throw controller.signal.reason;
      // A different root may have resolved this operation and reserved a
      // successor while the HTTP response was in flight. Ownership of the
      // shared slot fences *all* response side effects, not just removal.
      // Keep this stale mount read-only until a fresh server-bound reload.
      if (this.requiresOperationReceipts && (authoritative || resolvesOperation) &&
          !samePendingRequest(readPendingOperation(this.documentScope)?.request, this.pendingOperation?.request)) {
        this.pendingOperationUnresolved = true;
        showPendingOperationNotice(this, "unavailable");
        if (this.lifecycleState !== ADAPTER_LIFECYCLE.STOPPED) {
          updateNetworkIndicator(this.root, "error", "OPERATION_OUTCOME_UNKNOWN");
        }
        return null;
      }
      const responseState = isObject(result)
        ? (isObject(result.result) ? result.result : result)
        : null;
      const operationReceiptCommitted = this.requiresOperationReceipts &&
        authoritative &&
        response.ok &&
        isCommittedOperationReceipt(result, request);
      if (operationReceiptCommitted) {
        operationCommitted = true;
        this.clearPendingOperation();
      }
      const matchesPendingLookup = resolvesOperation &&
        this.pendingOperation?.request?.operation_id === request.operation_id;
      const matchingReceipt = matchesPendingLookup && response.ok &&
        isObject(result) && result.operation_id === request.operation_id;
      const resolvedPendingReceipt = matchingReceipt &&
        isCommittedOperationReceipt(result, this.pendingOperation.request);
      if (resolvedPendingReceipt) {
        this.clearPendingOperation();
      } else if (matchesPendingLookup) {
        this.pendingOperationUnresolved = true;
        showPendingOperationNotice(this,
          matchingReceipt && result.operation_status === "unknown" ? "unknown" : "unavailable");
      }
      if (authoritative && this.requiresOperationReceipts && !operationReceiptCommitted) {
        if (response.ok) {
          this.pendingOperationUnresolved = true;
          shouldResolvePendingAfterRequest = true;
          showPendingOperationNotice(this, "checking");
        } else if (!retryPending && [400, 401, 403, 404, 413, 422].includes(response.status)) {
          // Initial deterministic pre-commit rejection. A retry may have a
          // durable preparation already; authorization or validation changes
          // must not erase its original identity.
          this.clearPendingOperation();
        } else {
          this.pendingOperationUnresolved = true;
          shouldResolvePendingAfterRequest = true;
        }
      }
      acknowledgedAuthoritativeResult = authoritative &&
        response.ok &&
        responseState !== null &&
        nonEmptyString(responseState.revision_id) !== null &&
        nonEmptyString(responseState.project_hash) !== null &&
        !isObject(result.save_failure) &&
        result.reload !== true &&
        typeof result.location !== "string" &&
        (!this.requiresOperationReceipts || operationReceiptCommitted);
      // A 2xx response is not an acknowledgement under the strict contract.
      // Do not publish it as current to host listeners (including save warnings),
      // adopt its metadata, or follow its navigation before receipt correlation.
      const unconfirmedStrictSuccess = this.requiresOperationReceipts &&
        authoritative && response.ok && !operationReceiptCommitted;
      const current = !this.peerWriteConflict && !unconfirmedStrictSuccess && (resolvesOperation
        ? matchesPendingLookup && (resolvedPendingReceipt ||
          (matchingReceipt && result.operation_status === "unknown"))
        : authoritative
          ? requestGeneration === this.latestAuthoritativeRequestGeneration
          : !readStartedDuringWrite &&
            requestGeneration === this.latestIntentRequestGeneration &&
            requestGeneration > this.latestAuthoritativeRequestGeneration);
      this.root.dispatchEvent(
        new CustomEvent("fly:browser-intent-response", {
          bubbles: true,
          detail: {
            ok: response.ok,
            status: response.status,
            result,
            request,
            requestGeneration,
            current,
          },
        }),
      );
      const reloadAfterServerConflict =
        current &&
        response.ok &&
        isObject(result) &&
        result.reload === true &&
        this.peerWriteConflict?.source === "server";
      // A response listener can synchronously dispose or replace this mount.
      // Do not let the old continuation rebase its root or trigger navigation.
      if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return null;
      if (reloadAfterServerConflict) {
        // The server conflict invalidated this editor's revision. Reload the
        // authoritative server snapshot without adopting stale response data.
        globalThis.location.reload();
        return result;
      }
      if (!this.peerWriteConflict && (unconfirmedStrictSuccess ||
          (matchesPendingLookup && !resolvedPendingReceipt && !current))) {
        updateNetworkIndicator(this.root, "error", "OPERATION_OUTCOME_UNKNOWN");
      } else if (current) {
        if (resolvesOperation && result?.operation_status === "unknown") {
          updateNetworkIndicator(this.root, "error", "OPERATION_OUTCOME_UNKNOWN");
        } else if (this.peerWriteConflict) {
          updateNetworkIndicator(this.root, "error", PEER_WRITE_CONFLICT_CODE);
        } else if (response.ok && (!authoritative || acknowledgedAuthoritativeResult)) {
          updateNetworkIndicator(this.root, "saved");
        } else if (!response.ok) {
          updateNetworkIndicator(this.root, "error", response.status);
        } else if (isObject(result?.save_failure)) {
          updateNetworkIndicator(this.root, "error", result.save_failure.code || "SAVE_FAILED");
        } else {
          updateNetworkIndicator(this.root, "error", "WRITE_UNCONFIRMED");
        }
      }
      if (this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED) return null;
      if (current && acknowledgedAuthoritativeResult && !this.peerWriteConflict) {
        delete this.root.dataset.flyQueuedIntentsDiscarded;
      }
      // A response to an earlier read/intent cannot rebase this stale canvas.
      // Only a fresh server-bound mount can clear the peer-write fence.
      if (current && response.ok && isObject(result) && !this.peerWriteConflict &&
          (!resolvesOperation || resolvedPendingReceipt)) {
        const state = isObject(result.result) ? result.result : result;
        if (typeof state.revision_id === "string") {
          this.root.dataset.flyRevision = state.revision_id;
        }
        if (typeof state.project_hash === "string") {
          this.root.dataset.flyProjectHash = state.project_hash;
        }
        if (Number.isSafeInteger(state.command_sequence) && state.command_sequence >= 0) {
          this.root.dataset.flyCommandSequence = String(state.command_sequence);
        }
        // The server is authoritative for selection after navigation and other
        // controller transitions. In particular, ActivatePage clears the old
        // page's selection; retaining it here would attach a stale component ID
        // to the next mutation on the newly active page.
        if (
          Object.prototype.hasOwnProperty.call(state, "selected_component_id") &&
          (state.selected_component_id === null ||
            typeof state.selected_component_id === "string")
        ) {
          this.select(nonEmptyString(state.selected_component_id), "server");
        }
        // A confirmed write makes other same-origin editors of this page stale.
        // The server remains the source of truth; this is a UX safety fence.
        // A persisted save can require SSR reload; that prevents queue replay,
        // not notification of peers. Dirty draft-only mutations are not confirmed writes.
        const confirmedWrite = (authoritative || resolvedPendingReceipt) &&
          (!this.requiresOperationReceipts || operationReceiptCommitted || resolvedPendingReceipt) &&
          state.dirty === false &&
          nonEmptyString(state.revision_id) &&
          nonEmptyString(state.project_hash) &&
          state.revision_id !== request.revision &&
          !isObject(result.save_failure);
        if (confirmedWrite && this.pageId) {
          try {
            const message = {
              kind: "confirmed-write",
              pageId: this.documentScope,
              revision: state.revision_id,
              hash: state.project_hash,
              senderId: this.peerWriteSenderId,
            };
            if (validPeerWriteMessage(message)) {
              this.peerWriteChannel?.postMessage(message);
            }
          } catch (_) {
            // Optional peer notification failure never changes save outcome.
          }
        }
        if (typeof result.draft_token === "string") {
          this.draftSession = {
            token: result.draft_token,
            generation: Number.isSafeInteger(result.draft_generation)
              ? result.draft_generation
              : null,
          };
          writeDraftSession(
            this.documentScope,
            this.draftSession.token,
            this.draftSession.generation,
          );
          if (this.requiresOperationReceipts &&
              nonEmptyString(this.draftSession.token) &&
              Number.isSafeInteger(this.draftSession.generation) &&
              this.draftSession.generation >= 1) {
            // Keep the DOM binding current if this root is remounted without
            // a full document navigation.
            this.root.dataset.flyRenderedDraftToken = this.draftSession.token;
            this.root.dataset.flyRenderedDraftGeneration = String(this.draftSession.generation);
          }
        }
        // A save failure of this response was reported and parked by the response listener
        // (`settleSaveFailure`) before the reload below.
        if (result.reload === true) {
          globalThis.location.reload();
        } else if (typeof result.location === "string") {
          const target = sameOriginUrl(result.location);
          if (target) {
            globalThis.location.assign(target);
          } else {
            reportBrowserProblem(
              this,
              {
                status: response.status,
                result: {
                  code: UNSAFE_NAVIGATION_CODE,
                  error:
                    "Refused to follow an editor navigation target that is not a same-origin http(s) URL.",
                },
                request,
              },
              UNSAFE_NAVIGATION_CODE,
            );
          }
        }
      }
      return unconfirmedStrictSuccess || (resolvesOperation && !resolvedPendingReceipt)
        ? null
        : result;
    } catch (error) {
      // A timeout already updated the live indicator at its deadline.
      // All cancellations, including disposal, settle through this path
      // without depending on the underlying transport to reject.
      const stopped = this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED;
      const current = this.isCurrentIntentRequest(record);
      if (controller.signal.aborted) {
        if (!stopped && authoritative && this.requiresOperationReceipts && this.pendingOperation) {
          this.pendingOperationUnresolved = true;
          shouldResolvePendingAfterRequest = true;
          showPendingOperationNotice(this, "checking");
        }
        if (!stopped && resolvesOperation &&
            this.pendingOperation?.request?.operation_id === request.operation_id) {
          this.pendingOperationUnresolved = true;
          // A cancelled lookup supplies no evidence about the write or its
          // session. Offer an explicit retry only while we own the exact slot.
          const ownsSlot = samePendingRequest(
            readPendingOperation(this.documentScope)?.request,
            this.pendingOperation.request,
          );
          showPendingOperationNotice(this, ownsSlot ? "unknown" : "unavailable");
        }
        if (current && abort.kind === INTENT_ABORT_KIND.EXTERNAL) {
          updateNetworkIndicator(this.root, "error", INTENT_REQUEST_ABORTED_CODE);
        }
        this.root.dispatchEvent(
          new CustomEvent("fly:browser-intent-aborted", {
            bubbles: true,
            detail: intentAbortDetail(
              this,
              abort,
              controller.signal,
              request,
              requestGeneration,
              current && this.isCurrentIntentRequest(record),
              error,
            ),
          }),
        );
        return null;
      }
      // A late non-abort rejection after disposal must not repaint the stopped root.
      if (stopped) return null;
      if (current) {
        updateNetworkIndicator(this.root, "error", error);
      }
      if (authoritative && this.requiresOperationReceipts && this.pendingOperation) {
        this.pendingOperationUnresolved = true;
        shouldResolvePendingAfterRequest = true;
        showPendingOperationNotice(this, "checking");
      }
      if (resolvesOperation &&
          this.pendingOperation?.request?.operation_id === request.operation_id) {
        this.pendingOperationUnresolved = true;
        showPendingOperationNotice(this, "unavailable");
      }
      this.root.dispatchEvent(
        new CustomEvent("fly:browser-error", {
          bubbles: true,
          detail: {
            error: String(error),
            request,
            requestGeneration,
            current,
          },
        }),
      );
      return null;
    } finally {
      if (record.timeoutId !== null) {
        globalThis.clearTimeout(record.timeoutId);
      }
      releaseForwardedAbort?.();
      this.pendingIntentRequests.delete(requestKey);
      if (resolvesOperation) this.pendingResolutionInFlight = false;
      if (authoritative) {
        this.authoritativeInFlight = false;
        if (
          this.requiresOperationReceipts &&
          this.pendingOperation &&
          !operationCommitted
        ) {
          this.pendingOperationUnresolved = true;
        }
        if (
          !acknowledgedAuthoritativeResult ||
          this.peerWriteConflict ||
          this.lifecycleState === ADAPTER_LIFECYCLE.STOPPED
        ) {
          // Retry requires a fresh user decision and a known server snapshot:
          // never replay writes that were clicked against an uncertain base.
          this.discardQueuedAuthoritativeIntents(
            this.peerWriteConflict
              ? "because another editor saved this page"
              : "because the preceding request was not confirmed",
          );
        } else {
          while (this.queuedAuthoritativeIntents.length > 0) {
            const next = this.queuedAuthoritativeIntents.shift();
            if (normalizedTransportOptions(next.requestOptions).signal?.aborted) {
              next.resolve(null);
              continue;
            }
            // postIntent refreshes revision, hash and draft generation from
            // the preceding response. Its synchronous setup restores the
            // in-flight guard before another DOM callback can enqueue a write.
            const dispatched = this.postIntent(next.input, next.requestOptions);
            // Admission can reject the next write before it acquires the
            // in-flight guard (limits, receipt storage, conflict, etc.).
            // No request will then reach finally to drain the remaining queue.
            if (!this.authoritativeInFlight) {
              this.discardQueuedAuthoritativeIntents(
                "because the next queued request could not be sent",
              );
            }
            void dispatched.then(next.resolve, () => next.resolve(null));
            break;
          }
        }
      }
      if (shouldResolvePendingAfterRequest && this.lifecycleState !== ADAPTER_LIFECYCLE.STOPPED) {
        queueMicrotask(() => void this.resolvePendingOperation());
      }
    }
  }

  drawSelection() {
    if (!this.overlays) return;
    applyRect(
      this.overlays.selected,
      this.selectedId && this.geometry.get(this.selectedId),
      this.zoom,
    );
    applyRect(
      this.overlays.hovered,
      this.hoveredId && this.geometry.get(this.hoveredId),
      this.zoom,
    );
  }

  drawDrop() {
    if (!this.overlays) return;
    const rect = this.activeDrop
      ? dropOverlayRect(
          this.activeDrop.rect,
          this.activeDrop.position,
          this.activeDrop.axis,
          this.activeDrop.reverse,
        )
      : null;
    applyRect(this.overlays.insertion, rect, this.zoom);
  }
}

export function mountFlyBrowser(root, options = {}) {
  if (!(root instanceof Element)) return null;
  if (root[ADAPTER_KEY]) return root[ADAPTER_KEY];
  const adapter = new FlyBrowserAdapter(root, options).start();
  root[ADAPTER_KEY] = adapter;
  return adapter;
}

export function mountAllFlyBrowsers(options = {}) {
  const selector = options.rootSelector || ROOT_SELECTOR;
  return Array.from(document.querySelectorAll(selector))
    .map((root) => mountFlyBrowser(root, options))
    .filter(Boolean);
}

export function bootstrapFlyBrowsers(options = {}) {
  if (options.autoMount === false) return [];
  return mountAllFlyBrowsers(options);
}

export function unmountAllFlyBrowsers(selector = ROOT_SELECTOR) {
  for (const root of document.querySelectorAll(selector))
    root[ADAPTER_KEY]?.stop();
}

const api = {
  protocol: FLY_PROTOCOL,
  version: ADAPTER_VERSION,
  FlyBrowserAdapter,
  mount: mountFlyBrowser,
  mountAll: mountAllFlyBrowsers,
  bootstrap: bootstrapFlyBrowsers,
  unmountAll: unmountAllFlyBrowsers,
};

globalThis.FlyBrowser = Object.assign(globalThis.FlyBrowser || {}, api);

const bootstrapConfig = globalThis.__FLY_BROWSER_CONFIG__ || {};
if (bootstrapConfig.autoMount !== false) {
  if (document.readyState === "loading") {
    document.addEventListener(
      "DOMContentLoaded",
      () => bootstrapFlyBrowsers(bootstrapConfig),
      { once: true },
    );
  } else {
    bootstrapFlyBrowsers(bootstrapConfig);
  }
}
