pub const PAGE_BUILDER_BROWSER_ADAPTER: &str = "fly_browser";
pub const PAGE_BUILDER_BROWSER_SCRIPT_TYPE: &str = "module";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageBuilderBrowserModuleOptions {
    pub nonce: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageBuilderBrowserModuleDescriptor {
    pub script_type: &'static str,
    pub adapter: &'static str,
    pub nonce: Option<String>,
    pub source: String,
}

pub const PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS: &str = r#"
const __flyDraftQueryKey = "fly_draft";
const __flyObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const __flyFormPayload = (form, submitter) => {
  const payload = {};
  for (const [name, value] of new FormData(form).entries()) {
    if (Object.hasOwn(payload, name)) {
      payload[name] = Array.isArray(payload[name])
        ? [...payload[name], value]
        : [payload[name], value];
    } else {
      payload[name] = value;
    }
  }
  const checkboxGroups = new Map();
  for (const checkbox of form.querySelectorAll('input[type="checkbox"][name]')) {
    const group = checkboxGroups.get(checkbox.name) || [];
    group.push(checkbox);
    checkboxGroups.set(checkbox.name, group);
  }
  for (const [name, checkboxes] of checkboxGroups) {
    payload[name] = checkboxes.length === 1
      ? checkboxes[0].checked
      : checkboxes.filter((checkbox) => checkbox.checked).map((checkbox) => checkbox.value);
  }
  const numberGroups = new Map();
  for (const number of form.querySelectorAll('input[type="number"][name]')) {
    const group = numberGroups.get(number.name) || [];
    group.push(number);
    numberGroups.set(number.name, group);
  }
  for (const [name, numbers] of numberGroups) {
    const values = numbers
      .filter((number) => number.value !== "" && Number.isFinite(Number(number.value)))
      .map((number) => Number(number.value));
    if (numbers.length === 1) {
      if (values.length === 1) payload[name] = values[0];
      else delete payload[name];
    } else if (values.length > 0) {
      payload[name] = values;
    } else {
      delete payload[name];
    }
  }
  const isSubmitterInput = submitter instanceof HTMLInputElement && submitter.type === "submit";
  if ((submitter instanceof HTMLButtonElement || isSubmitterInput) && submitter.name) {
    payload[submitter.name] = submitter.value === "true" ? true : submitter.value;
  }
  return payload;
};
const __flyDraftFromRoute = () => {
  try {
    return new URL(globalThis.location.href).searchParams.get(__flyDraftQueryKey);
  } catch (_) {
    return null;
  }
};
const __flyDraftUrl = (adapter, token) => {
  try {
    const url = new URL(globalThis.location.href);
    if (typeof token === "string" && token) url.searchParams.set(__flyDraftQueryKey, token);
    const localeKey = adapter.root.dataset.flyDocumentLocaleQueryKey;
    if (localeKey && adapter.documentLocale) url.searchParams.set(localeKey, adapter.documentLocale);
    return url;
  } catch (_) {
    return null;
  }
};
const __flyWriteDraftRoute = (adapter, token) => {
  if (typeof token !== "string" || !token) return false;
  try {
    const url = __flyDraftUrl(adapter, token);
    if (!url) return false;
    if (url.href !== globalThis.location.href) {
      globalThis.history.replaceState(globalThis.history.state, "", url);
    }
    return __flyDraftFromRoute() === token;
  } catch (_) {
    return false;
  }
};
const __flyRememberDraft = (adapter, token, generation) => {
  if (typeof token !== "string" || !token.trim()) return;
  const nextGeneration = Number.isSafeInteger(generation) && generation >= 1
    ? generation
    : null;
  adapter.draftSession = { token, generation: nextGeneration };
  try {
    globalThis.sessionStorage?.setItem(
      `fly:ssr-draft:${adapter.documentScope || adapter.pageId || "unbound"}`,
      JSON.stringify({ token, generation: nextGeneration }),
    );
  } catch (_) {
    // The route recovery link remains available when browser storage is denied.
  }
};
// Never let a canvas post into a session different from the one rendered by
// the server. Keep the cached token intact and offer a same-origin recovery
// link; the server still checks session owner and page on the next render.
const __flyStopForDraftRecovery = (adapter, token, showNotice = true) => {
  adapter.postIntents = false;
  adapter.intentEndpoint = null;
  adapter.stop();
  const root = adapter.root;
  root.inert = true;
  if (!showNotice) return;
  if (root.previousElementSibling?.hasAttribute("data-fly-draft-recovery")) return;
  const notice = document.createElement("div");
  notice.setAttribute("data-fly-draft-recovery", "true");
  notice.setAttribute("role", "alert");
  notice.setAttribute("class", "rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive");
  const message = document.createElement("p");
  message.textContent = root.dataset.flyDraftRecoveryMessage ||
    "The editor does not match its draft session. Editing is stopped. Restore the draft before continuing; it may expire.";
  notice.append(message);
  const url = __flyDraftUrl(adapter, token);
  if (url) {
    const link = document.createElement("a");
    link.href = url.toString();
    link.rel = "external";
    link.textContent = root.dataset.flyDraftRecoveryLink || "Restore draft or reload this address";
    link.setAttribute("class", "mt-2 inline-block font-medium underline");
    notice.append(link);
  }
  root.parentNode?.insertBefore(notice, root);
};
const __flyBrowserConfig = globalThis.__FLY_BROWSER_CONFIG__ || {};
const __flySsrControlStateKey = Symbol.for("fly.browser.ssr.controls");
const __flySsrControlState = globalThis[__flySsrControlStateKey] || {
  adapters: new WeakSet(),
  bind: null,
  listening: false,
};
globalThis[__flySsrControlStateKey] = __flySsrControlState;
const __flyBindSsrAdapter = (adapter) => {
  if (!adapter || __flySsrControlState.adapters.has(adapter)) return adapter;
  if (!(adapter.root instanceof Element)) return null;
  const __flyLifecycleSignal = adapter.abortController?.signal;
  if (!(__flyLifecycleSignal instanceof AbortSignal) || __flyLifecycleSignal.aborted) {
    return null;
  }
  const __flyLifecycleOptions = { signal: __flyLifecycleSignal };
  const routeDraft = __flyDraftFromRoute();
  const strictDraft = adapter.root.dataset.flyDraftContract === "rendered";
  // Bind responses to the page and route that owned this canvas. A request may
  // finish after client-side navigation even if it is the newest request for
  // this adapter. Never write its token into a different page's route.
  let boundUrl;
  try { boundUrl = new URL(globalThis.location.href); } catch (_) { boundUrl = null; }
  let boundDraft = routeDraft;
  if (strictDraft) {
    const rendered = adapter.root.dataset.flyRenderedDraftToken || null;
    const rawGeneration = adapter.root.dataset.flyRenderedDraftGeneration;
    const generation = typeof rawGeneration === "string" && /^[1-9][0-9]*$/.test(rawGeneration)
      ? Number(rawGeneration) : NaN;
    const pendingRequest = adapter.pendingOperation?.request;
    const pendingToken = pendingRequest?.page_id === adapter.pageId
      ? pendingRequest.draft_token
      : null;
    const cachedDraftToken = (() => {
      try {
        const raw = globalThis.sessionStorage?.getItem(
          `fly:ssr-draft:${adapter.documentScope || adapter.pageId || "unbound"}`,
        );
        const cached = raw ? JSON.parse(raw) : null;
        return __flyObject(cached) &&
          typeof cached.token === "string" &&
          cached.token.trim()
          ? cached.token
          : null;
      } catch (_) {
        return null;
      }
    })();
    const recoveryToken = adapter.draftSession?.token || pendingToken || cachedDraftToken;
    if (
      rendered &&
      routeDraft === null &&
      pendingRequest?.page_id === adapter.pageId &&
      typeof pendingToken === "string" &&
      pendingToken &&
      pendingToken !== rendered
    ) {
      // The route token may have been removed after an uncertain write. Restore
      // the exact owner-bound session from the persisted request before probing;
      // querying the newly-created empty session would falsely report "unknown".
      if (!__flyWriteDraftRoute(adapter, pendingToken)) {
        __flyStopForDraftRecovery(adapter, pendingToken);
        return adapter;
      }
      globalThis.location.reload();
      return adapter;
    }
    if (rendered) {
      if (routeDraft === null && cachedDraftToken && cachedDraftToken !== rendered) {
        // Returning to this document scope must not overwrite its cached draft
        // just because SSR created a new empty session before seeing tab storage.
        __flyStopForDraftRecovery(adapter, cachedDraftToken);
        return adapter;
      }
      if (!Number.isSafeInteger(generation)) {
        __flyStopForDraftRecovery(adapter, rendered);
        return adapter;
      }
      // The first editable SSR render already owns a durable draft session.
      // Bind it into the route before checking ownership so a lost first
      // mutation response can still be reconciled after a reload.
      if (routeDraft === null || routeDraft === rendered) {
        if (!__flyWriteDraftRoute(adapter, rendered)) {
          __flyStopForDraftRecovery(adapter, rendered);
          return adapter;
        }
        boundDraft = rendered;
        boundUrl = __flyDraftUrl(adapter, rendered);
      } else {
        __flyStopForDraftRecovery(adapter, rendered);
        return adapter;
      }
      // The generation belongs to the SSR snapshot, not to independently cached state.
      __flyRememberDraft(adapter, rendered, generation);
    } else if (routeDraft !== null || rawGeneration !== undefined) {
      __flyStopForDraftRecovery(adapter, routeDraft || recoveryToken);
      return adapter;
    } else if (recoveryToken) {
      // The server rendered the saved page, but this tab retains a draft or an
      // unresolved operation. Keep it as a recovery pointer, never as authority.
      __flyStopForDraftRecovery(adapter, recoveryToken);
      return adapter;
    } else {
      adapter.draftSession = null;
    }
  } else if (routeDraft && adapter.draftSession?.token !== routeDraft) {
    adapter.draftSession = { token: routeDraft, generation: null };
  }
  const __flyRouteOwnership = () => {
    let currentUrl;
    try { currentUrl = new URL(globalThis.location.href); } catch (_) { currentUrl = null; }
    const localeKey = adapter.root.dataset.flyDocumentLocaleQueryKey;
    const samePage = !!(boundUrl && currentUrl &&
      boundUrl.origin === currentUrl.origin && boundUrl.pathname === currentUrl.pathname &&
      boundUrl.searchParams.get("page_id") === currentUrl.searchParams.get("page_id") &&
      (!localeKey || boundUrl.searchParams.get(localeKey) === currentUrl.searchParams.get(localeKey)));
    const connected = adapter.root.isConnected !== false;
    return { samePage, connected, valid: samePage && connected && __flyDraftFromRoute() === boundDraft };
  };
  if (strictDraft) {
    const __flyGuardRoute = (dispatch) => function (...args) {
      const ownership = __flyRouteOwnership();
      if (!ownership.valid) {
        __flyStopForDraftRecovery(adapter, adapter.draftSession?.token,
          ownership.samePage && ownership.connected);
        return Promise.resolve(null);
      }
      return dispatch.apply(adapter, args);
    };
    // Guard before the DOM event and again at transport admission. Keyboard
    // messages, queued writes and receipt recovery can call postIntent directly.
    adapter.emitIntent = __flyGuardRoute(adapter.emitIntent);
    adapter.postIntent = __flyGuardRoute(adapter.postIntent);
  }
  // The server renders every `[data-fly-selected-component-input]` with the component its form
  // was rendered for, and the picker with the option that names it. That is the target until
  // something is selected in the browser, and the target an emptied selection returns to: the
  // adapter starts with no selection, so writing its selection unconditionally would erase the
  // rendered component id and leave the forms with no component to act on. The rendered value
  // is remembered here because assigning `value` to a hidden input rewrites its attribute.
  const __flyRenderedTargets = new WeakMap();
  const __flyRenderedTarget = (control) => {
    if (!__flyRenderedTargets.has(control)) __flyRenderedTargets.set(control, control.value);
    return __flyRenderedTargets.get(control);
  };
  const syncSelectionControls = () => {
    const selected = adapter.selectedId || "";
    for (const input of adapter.root.querySelectorAll('[data-fly-selected-component-input]')) {
      const rendered = __flyRenderedTarget(input);
      input.value = selected || rendered;
    }
    for (const picker of adapter.root.querySelectorAll('[data-fly-component-picker]')) {
      if (!(picker instanceof HTMLSelectElement)) continue;
      const target = selected || __flyRenderedTarget(picker);
      // A component the picker does not list keeps the option that is shown.
      if (Array.from(picker.options).some((option) => option.value === target)) {
        picker.value = target;
      }
    }
  };
  syncSelectionControls();
  adapter.root.addEventListener(
    "fly:select",
    () => queueMicrotask(syncSelectionControls),
    __flyLifecycleOptions,
  );
  adapter.root.addEventListener("change", (event) => {
    const picker = event.target instanceof Element
      ? event.target.closest("[data-fly-component-picker]")
      : null;
    if (!(picker instanceof HTMLSelectElement)) return;
    adapter.select(picker.value || null, "ssr-inspector");
  }, __flyLifecycleOptions);
  adapter.root.addEventListener("submit", (event) => {
    const form = event.target instanceof Element
      ? event.target.closest("form[data-fly-intent-form]")
      : null;
    if (!(form instanceof HTMLFormElement)) return;
    // Hydrated Fly controls submit through typed Leptos callbacks. The browser
    // form transport is the SSR fallback and must not duplicate those mutations.
    if (form.closest("[data-fly-wasm-hydrated='true']")) return;
    event.preventDefault();
    const intent = form.dataset.flyIntentForm;
    if (!intent) return;
    const payload = __flyFormPayload(form, event.submitter);
    if (!payload.component_id && adapter.selectedId) payload.component_id = adapter.selectedId;
    void adapter.emitIntent(intent, payload);
  }, __flyLifecycleOptions);
  // A preview answer carries the document the server rendered. The panel's frame shows it as its
  // own document: `srcdoc` is a separate browsing context, but it is not a separate policy — it
  // inherits this document's, which is why the panel labels the result. A host that serves the
  // preview as its own response points the frame at it instead, and this binding does nothing.
  const __flyApplyPreview = (adapter, detail) => {
    if (detail.current === false) return;
    const persistence = detail.result?.persistence;
    if (!__flyObject(persistence) || persistence.capability !== "preview") return;
    const html = persistence.result?.html;
    if (typeof html !== "string" || !html) return;
    const frame = adapter.root.querySelector("[data-page-builder-server-preview-frame]");
    if (!(frame instanceof HTMLIFrameElement)) return;
    // A frame that already names a document by address must not be given one here: `srcdoc`
    // takes precedence over `src`, so writing it would replace the host's own document with an
    // inherited one — the exact defect the address exists to avoid. The panel reveals itself as
    // soon as the address answered, so there is nothing left to do.
    const served = frame.hasAttribute("src");
    if (!served) frame.srcdoc = html;
    frame.hidden = false;
  };
  adapter.root.addEventListener("fly:browser-intent-response", (event) => {
    const detail = event.detail;
    if (!detail?.ok || detail.current === false || !__flyObject(detail.result)) return;
    const token = detail.result.draft_token;
    if (strictDraft) {
      const ownership = __flyRouteOwnership();
      if (!ownership.valid) {
        __flyRememberDraft(adapter, token, detail.result.draft_generation);
        detail.result.reload = false;
        delete detail.result.location;
        // Do not put a recovery link for the old page on a different route.
        __flyStopForDraftRecovery(adapter, token, ownership.samePage && ownership.connected);
        return;
      }
    }
    if (typeof token === "string" && token && !__flyWriteDraftRoute(adapter, token)) {
      // The adapter would otherwise reload a URL that cannot restore this
      // response's session. Keep the response and expose a recovery link.
      __flyRememberDraft(adapter, token, detail.result.draft_generation);
      detail.result.reload = false;
      // A response may also carry a navigation target; suppress it as well
      // until the user can restore the draft whose route could not be written.
      delete detail.result.location;
      __flyStopForDraftRecovery(adapter, token);
    } else if (typeof token === "string" && token) {
      __flyRememberDraft(adapter, token, detail.result.draft_generation);
      boundDraft = token;
    }
  }, __flyLifecycleOptions);
  adapter.root.addEventListener(
    "fly:browser-intent-response",
    (event) => __flyApplyPreview(adapter, event.detail ?? {}),
    __flyLifecycleOptions,
  );
  __flySsrControlState.adapters.add(adapter);
  if (adapter.pendingOperation) {
    queueMicrotask(() => void adapter.resolvePendingOperation());
  }
  return adapter;
};
__flySsrControlState.bind = __flyBindSsrAdapter;
if (!__flySsrControlState.listening) {
  document.addEventListener("fly:browser-ready", (event) => {
    __flySsrControlState.bind?.(event.detail?.adapter);
  });
  __flySsrControlState.listening = true;
}
const __flyAdapters = globalThis.FlyBrowser?.bootstrap?.(__flyBrowserConfig) || [];
for (const adapter of __flyAdapters) __flyBindSsrAdapter(adapter);
"#;

pub fn page_builder_browser_module(
    config_json: &str,
    adapter_js: &str,
    options: PageBuilderBrowserModuleOptions,
) -> PageBuilderBrowserModuleDescriptor {
    let config = escape_browser_config_for_inline_script(config_json);
    let source = [
        format!("globalThis.__FLY_BROWSER_CONFIG__ = Object.freeze({config});"),
        adapter_js.to_string(),
        PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.to_string(),
    ]
    .join("\n");

    PageBuilderBrowserModuleDescriptor {
        script_type: PAGE_BUILDER_BROWSER_SCRIPT_TYPE,
        adapter: PAGE_BUILDER_BROWSER_ADAPTER,
        nonce: normalize_script_nonce(options.nonce),
        source,
    }
}

fn normalize_script_nonce(nonce: Option<String>) -> Option<String> {
    nonce.and_then(|value| {
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}

pub fn escape_browser_config_for_inline_script(json: &str) -> String {
    json.replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_descriptor_orders_config_adapter_and_host_contract() {
        let module = page_builder_browser_module(
            r#"{"autoMount":false}"#,
            "export class FlyBrowserAdapter {}",
            PageBuilderBrowserModuleOptions {
                nonce: Some("  csp-nonce  ".to_string()),
            },
        );
        let config = module
            .source
            .find("globalThis.__FLY_BROWSER_CONFIG__")
            .expect("config source");
        let adapter = module
            .source
            .find("export class FlyBrowserAdapter")
            .expect("adapter source");
        let host = module
            .source
            .find("const __flyDraftQueryKey")
            .expect("host source");
        assert!(config < adapter);
        assert!(adapter < host);
        assert_eq!(module.script_type, "module");
        assert_eq!(module.adapter, "fly_browser");
        assert_eq!(module.nonce.as_deref(), Some("csp-nonce"));
    }

    #[test]
    fn the_bootstrap_never_overwrites_a_document_the_frame_loads_by_address() {
        // `srcdoc` takes precedence over `src`, so a bootstrap that writes it unconditionally
        // would replace a host-served preview — the page's own document under the page's own
        // policy — with a document inheriting the console's. That is the defect the address
        // exists to avoid, so the guard is part of the contract, not an optimisation.
        let source = PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS;
        let start = source
            .find("const __flyApplyPreview")
            .expect("preview binding");
        let end = start
            + source[start..]
                .find("adapter.root.addEventListener")
                .expect("binding end");
        let binding = &source[start..end];
        assert!(
            binding.contains("frame.hasAttribute(\"src\")"),
            "the preview binding does not check the address before writing `srcdoc`: {binding}"
        );
        let guard = binding.find("if (!served)").expect("guarded write");
        let write = binding.find("frame.srcdoc = html").expect("write");
        assert!(guard < write, "{binding}");
        assert!(binding.contains("frame.hidden = false"), "{binding}");
    }

    #[test]
    fn initial_ssr_draft_token_is_bound_to_route_before_pending_operation_recovery() {
        let source = PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS;
        assert!(source.contains("if (routeDraft === null || routeDraft === rendered)"));
        assert!(source.contains("__flyWriteDraftRoute(adapter, rendered)"));
        assert!(source.contains("boundDraft = rendered"));
        assert!(source.contains("url.searchParams.set(localeKey, adapter.documentLocale)"));
        assert!(source.contains(
            "boundUrl.searchParams.get(localeKey) === currentUrl.searchParams.get(localeKey)"
        ));
        assert!(source.contains("adapter.pendingOperation?.request?.page_id === adapter.pageId"));
        assert!(source.contains("__flyWriteDraftRoute(adapter, pendingToken)"));
        assert!(source.contains("if (adapter.pendingOperation)"));
        assert!(source.contains("adapter.resolvePendingOperation()"));
    }

    #[test]
    fn blank_script_nonce_is_omitted() {
        let module = page_builder_browser_module(
            "{}",
            "export class FlyBrowserAdapter {}",
            PageBuilderBrowserModuleOptions {
                nonce: Some("   ".to_string()),
            },
        );
        assert_eq!(module.nonce, None);
    }

    #[test]
    fn config_cannot_close_the_inline_script() {
        let escaped = escape_browser_config_for_inline_script(
            r#"{"endpoint":"</script><script>alert(1)</script>","token":"a&b"}"#,
        );
        assert!(!escaped.contains("</script>"));
        assert!(!escaped.contains('&'));
        assert!(escaped.contains("\\u003c/script\\u003e"));
    }

    #[test]
    fn late_manual_mount_contract_is_framework_neutral() {
        assert!(
            PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS
                .contains("Symbol.for(\"fly.browser.ssr.controls\")")
        );
        assert!(PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.contains("adapters: new WeakSet()"));
        assert!(PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.contains("fly:browser-ready"));
        assert!(
            PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS
                .contains("FlyBrowser?.bootstrap?.(__flyBrowserConfig)")
        );
        assert!(PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.contains("adapter.abortController?.signal"));
        assert!(
            !PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.contains(&format!("autoMount {} false", "==="))
        );
        assert!(!PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.contains("leptos"));
        assert!(!PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.contains("dioxus"));
    }
}

#[cfg(test)]
mod selection_contract_tests {
    use super::PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS;

    #[test]
    fn inspector_picker_uses_the_adapter_selection_path() {
        assert!(
            PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS
                .contains("adapter.select(picker.value || null, \"ssr-inspector\");")
        );
        assert!(
            !PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS
                .contains("adapter.selectedId = picker.value || null;")
        );
    }

    #[test]
    fn hydrated_workspace_forms_are_left_to_leptos() {
        assert!(
            PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS
                .contains("form.closest(\"[data-fly-wasm-hydrated='true']\")")
        );
    }

    #[test]
    fn submitter_name_and_boolean_value_are_included_in_form_payload() {
        assert!(
            PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS
                .contains("__flyFormPayload(form, event.submitter)")
        );
        assert!(PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS.contains(
            "payload[submitter.name] = submitter.value === \"true\" ? true : submitter.value"
        ));
    }
    #[test]
    fn repeated_checkbox_names_preserve_selected_values_as_a_group() {
        let source = PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS;
        assert!(source.contains("const checkboxGroups = new Map()"));
        assert!(source.contains(
            "checkboxes.filter((checkbox) => checkbox.checked).map((checkbox) => checkbox.value)"
        ));
        assert!(!source.contains("payload[checkbox.name] = checkbox.checked"));
    }

    #[test]
    fn repeated_number_names_preserve_numeric_values_as_a_group() {
        let source = PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS;
        assert!(source.contains("const numberGroups = new Map()"));
        assert!(source.contains("payload[name] = values"));
    }

    #[test]
    fn native_input_submitters_are_included_in_form_payload() {
        assert!(
            PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS
                .contains("submitter instanceof HTMLInputElement && submitter.type === \"submit\"")
        );
    }
}
