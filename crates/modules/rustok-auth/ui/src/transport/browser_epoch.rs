//! One non-secret, origin-wide client transition epoch. It fences local
//! projections; only the backend decides credential validity or authorization.

use crate::model::AuthError;

pub const AUTH_SCOPE_CHANGE_EVENT: &str = "rustok:auth:scope-change";
pub const AUTH_SCOPE_CHANGE_STORAGE_KEY: &str = "rustok-auth-scope-change";

pub(crate) type Epoch = Option<String>;

// A chain is an opaque browser coordination nonce, not a user/session ID.
// Refresh continuity is usable only after a successful lineage-bound
// completion. Logout retains it solely to correlate presentation hints.
#[cfg(any(test, target_arch = "wasm32"))]
fn epoch_parts(epoch: &Epoch) -> Option<(&str, &str)> {
    let mut parts = epoch.as_deref()?.split(':');
    let source = parts.next()?;
    let nonce = parts.next()?;
    let chain = parts.next()?;
    let phase = parts.next()?;
    let valid_nonce = |value: &str| {
        value.len() == 32
            && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    if source.is_empty() || !valid_nonce(nonce) || !valid_nonce(chain)
        || parts.next().is_some()
        || !matches!(phase, "pending" | "ready" | "blocked" | "logout-pending" | "logout-blocked" | "signed-out")
    {
        return None;
    }
    Some((chain, phase))
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn same_refresh_chain(previous: &Epoch, observed: &Epoch) -> bool {
    matches!(
        (epoch_parts(previous), epoch_parts(observed)),
        (Some((old, "ready")), Some((new, "pending" | "ready"))) if old == new
    )
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn is_settled(epoch: &Epoch) -> bool {
    matches!(epoch_parts(epoch), Some((_, "ready")))
}

// A logout notification is a presentation hint for a previously observed
// lineage, never a guest credential or permission to adopt the cookie.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn same_logout_chain(previous: &Epoch, observed: &Epoch) -> bool {
    matches!(
        (epoch_parts(previous), epoch_parts(observed)),
        (Some((old, "ready")), Some((new, "logout-pending" | "logout-blocked" | "signed-out"))) if old == new
    )
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn is_signed_out(epoch: &Epoch) -> bool {
    matches!(epoch_parts(epoch), Some((_, "signed-out")))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read() -> Result<Epoch, AuthError> {
    let window = web_sys::window().ok_or(AuthError::Network)?;
    let storage = window
        .local_storage()
        .map_err(|_| AuthError::Network)?
        .ok_or(AuthError::Network)?;
    storage
        .get_item(AUTH_SCOPE_CHANGE_STORAGE_KEY)
        .map_err(|_| AuthError::Network)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read() -> Result<Epoch, AuthError> {
    Ok(None)
}

pub(crate) fn matches(expected: &Epoch) -> bool {
    epoch_matches(read(), expected)
}

fn epoch_matches(observed: Result<Epoch, AuthError>, expected: &Epoch) -> bool {
    observed.is_ok_and(|current| &current == expected)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn publish(source: &str, identity_change: bool) -> Result<Epoch, AuthError> {
    // Low-level mutations and abandoned operations cannot assert continuity.
    publish_stamp(source, identity_change, None, "blocked", true)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn begin(
    source: &str,
    identity_change: bool,
    preserve: Option<&Epoch>,
    logout: bool,
) -> Result<Epoch, AuthError> {
    let previous = read()?;
    let chain = if preserve == Some(&previous) && (logout || !identity_change) {
        epoch_parts(&previous).and_then(|(chain, phase)| {
            (phase == "ready" || (logout && phase == "logout-blocked")).then_some(chain)
        })
    } else {
        None
    };
    let phase = if logout { "logout-pending" } else { "pending" };
    publish_stamp(source, identity_change, chain, phase, true)
}

#[cfg(any(test, target_arch = "wasm32"))]
fn completion_phase(
    started: &Epoch,
    verified_identity: bool,
    verified_guest: bool,
) -> Result<(Option<&str>, &'static str), AuthError> {
    let (chain, phase) = epoch_parts(started).ok_or(AuthError::Http(409))?;
    match (phase, verified_identity, verified_guest) {
        ("pending", true, false) => Ok((Some(chain), "ready")),
        ("logout-pending", false, true) => Ok((Some(chain), "signed-out")),
        ("logout-pending", false, false) => Ok((Some(chain), "logout-blocked")),
        ("pending", false, _) => Ok((None, "blocked")),
        _ => Err(AuthError::Http(409)),
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn finish(
    source: &str,
    identity_change: bool,
    started: &Epoch,
    verified_identity: bool,
    verified_guest: bool,
) -> Result<Epoch, AuthError> {
    if !matches(started) {
        return Err(AuthError::Http(409));
    }
    let (chain, phase) = completion_phase(started, verified_identity, verified_guest)?;
    // Cross-tab listeners acquire the origin lock before reconciliation.
    // Same-document callbacks are dispatched only after local publication.
    publish_stamp(source, identity_change, chain, phase, false)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn begin(
    _source: &str,
    _identity_change: bool,
    _preserve: Option<&Epoch>,
    _logout: bool,
) -> Result<Epoch, AuthError> {
    Ok(None)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn finish(
    _source: &str,
    _identity_change: bool,
    _started: &Epoch,
    _verified_identity: bool,
    _verified_guest: bool,
) -> Result<Epoch, AuthError> {
    Ok(None)
}

#[cfg(target_arch = "wasm32")]
fn publish_stamp(
    source: &str,
    identity_change: bool,
    chain: Option<&str>,
    phase: &str,
    notify_now: bool,
) -> Result<Epoch, AuthError> {
    let window = web_sys::window().ok_or(AuthError::Network)?;
    let storage = window
        .local_storage()
        .map_err(|_| AuthError::Network)?
        .ok_or(AuthError::Network)?;
    let mut nonce = [0u8; 16];
    window
        .crypto()
        .map_err(|_| AuthError::Network)?
        .get_random_values_with_u8_array(&mut nonce)
        .map_err(|_| AuthError::Network)?;
    let nonce = nonce
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    let chain = chain.unwrap_or(&nonce);
    let stamp = format!("{source}:{nonce}:{chain}:{phase}");
    storage
        .set_item(AUTH_SCOPE_CHANGE_STORAGE_KEY, &stamp)
        .map_err(|_| AuthError::Network)?;
    let expected = Some(stamp);
    if !matches(&expected) {
        return Err(AuthError::Http(409));
    }
    if notify_now {
        notify(source, identity_change, &expected)?;
    }
    Ok(expected)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn notify(source: &str, identity_change: bool, expected: &Epoch) -> Result<(), AuthError> {
    use leptos::wasm_bindgen::JsValue;
    if !matches(expected) {
        return Err(AuthError::Http(409));
    }
    let window = web_sys::window().ok_or(AuthError::Network)?;
    // Preserve the existing same-document notification contract for Cart/Fly.
    let detail = format!(
        "{source}:{}",
        if identity_change {
            "identity"
        } else {
            "refresh"
        }
    );
    let init = web_sys::CustomEventInit::new();
    init.set_detail(&JsValue::from_str(&detail));
    let event = web_sys::CustomEvent::new_with_event_init_dict(AUTH_SCOPE_CHANGE_EVENT, &init)
        .map_err(|_| AuthError::Network)?;
    window
        .dispatch_event(&event)
        .map_err(|_| AuthError::Network)?;
    if !matches(expected) {
        return Err(AuthError::Http(409));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn notify(_source: &str, _identity_change: bool, _expected: &Epoch) -> Result<(), AuthError> {
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn publish(_source: &str, _identity_change: bool) -> Result<Epoch, AuthError> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_verified_chain_can_reconcile_a_foreign_refresh() {
        let chain = "a".repeat(32);
        let next_chain = "b".repeat(32);
        let stamp = |nonce: &str, chain: &str, phase: &str| {
            Some(format!("tab:{nonce}:{chain}:{phase}"))
        };
        let old = stamp(&chain, &chain, "ready");
        let pending = stamp(&next_chain, &chain, "pending");
        let ready = stamp(&next_chain, &chain, "ready");
        assert!(same_refresh_chain(&old, &pending));
        assert!(!is_settled(&pending));
        assert!(same_refresh_chain(&old, &ready));
        assert!(is_settled(&ready));
        assert!(!same_refresh_chain(&old, &stamp(&next_chain, &next_chain, "ready")));
        assert!(!same_refresh_chain(&old, &stamp(&next_chain, &chain, "blocked")));
        assert!(!same_refresh_chain(&pending, &ready));
        assert!(!same_refresh_chain(&old, &Some("legacy:nonce".into())));
        assert!(!same_refresh_chain(&old, &None));
        assert!(!same_refresh_chain(&old, &stamp("bad", &chain, "ready")));
    }

    #[test]
    fn only_confirmed_explicit_logout_publishes_signed_out() {
        let chain = "a".repeat(32);
        let nonce = "b".repeat(32);
        let stamp = |phase: &str| Some(format!("tab:{nonce}:{chain}:{phase}"));
        let logout = stamp("logout-pending");
        assert_eq!(completion_phase(&logout, false, true), Ok((Some(chain.as_str()), "signed-out")));
        assert_eq!(completion_phase(&logout, false, false), Ok((Some(chain.as_str()), "logout-blocked")));
        assert!(completion_phase(&logout, true, false).is_err());
        assert!(completion_phase(&logout, true, true).is_err());
        let pending = stamp("pending");
        assert_eq!(completion_phase(&pending, false, true), Ok((None, "blocked")));
        assert_eq!(completion_phase(&pending, false, false), Ok((None, "blocked")));
        assert_eq!(completion_phase(&pending, true, false), Ok((Some(chain.as_str()), "ready")));
        assert!(completion_phase(&stamp("ready"), false, true).is_err());
        assert!(completion_phase(&None, false, true).is_err());
    }

    #[test]
    fn logout_hint_is_lineage_scoped_and_never_a_refresh() {
        let chain = "a".repeat(32);
        let nonce = "b".repeat(32);
        let other = "c".repeat(32);
        let stamp = |chain: &str, phase: &str| Some(format!("tab:{nonce}:{chain}:{phase}"));
        let old = stamp(&chain, "ready");
        for phase in ["logout-pending", "logout-blocked", "signed-out"] {
            let event = stamp(&chain, phase);
            assert!(same_logout_chain(&old, &event));
            assert!(!same_refresh_chain(&old, &event));
            assert_eq!(is_signed_out(&event), phase == "signed-out");
            assert!(!same_logout_chain(&old, &stamp(&other, phase)));
        }
        assert!(!same_logout_chain(&old, &stamp(&chain, "blocked")));
        assert!(!same_logout_chain(&old, &stamp(&chain, "ready")));
        assert!(!same_logout_chain(&None, &stamp(&chain, "signed-out")));
    }

    #[test]
    fn changed_removed_or_unreadable_epoch_refuses_queued_intent() {
        let expected = Some("source:original".to_owned());
        assert!(epoch_matches(Ok(expected.clone()), &expected));
        assert!(!epoch_matches(Ok(Some("other:next".to_owned())), &expected));
        assert!(!epoch_matches(Ok(None), &expected));
        assert!(!epoch_matches(Err(AuthError::Network), &expected));
        assert!(epoch_matches(Ok(None), &None));
        assert!(!epoch_matches(Err(AuthError::Network), &None));
    }
}
