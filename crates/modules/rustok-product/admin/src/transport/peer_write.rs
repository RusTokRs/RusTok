/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

//! Advisory same-origin peer-write fencing shared with the Next.js Product admin.
//! Product owner revision checks remain authoritative across tabs, devices and clients.

#[cfg(any(target_arch = "wasm32", test))]
use crate::core::write_journal::valid_uuid;
#[cfg(any(target_arch = "wasm32", test))]
use serde::{Deserialize, Serialize};

#[cfg(target_arch = "wasm32")]
const CHANNEL: &str = "rustok:product-writes:v1";
#[cfg(target_arch = "wasm32")]
const TAB_ID_PROPERTY: &str = "__rustokProductWriteTabId";
#[cfg(target_arch = "wasm32")]
const MAX_MESSAGE_BYTES: usize = 1024;

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PeerWriteMessage {
    kind: String,
    tenant_id: String,
    actor_id: String,
    product_id: String,
    sender_id: String,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct PeerWriteBase {
    tenant_id: String,
    actor_id: String,
    product_id: String,
    sender_id: String,
    conflicted: bool,
}

#[cfg(any(target_arch = "wasm32", test))]
impl PeerWriteBase {
    fn new(
        tenant_id: String,
        actor_id: String,
        product_id: String,
        sender_id: String,
    ) -> Option<Self> {
        if !valid_uuid(&tenant_id)
            || !valid_uuid(&actor_id)
            || !valid_uuid(&product_id)
            || !valid_uuid(&sender_id)
        {
            return None;
        }
        Some(Self {
            tenant_id,
            actor_id,
            product_id,
            sender_id,
            conflicted: false,
        })
    }

    fn observe(&mut self, message: PeerWriteMessage) -> bool {
        if self.conflicted
            || message.kind != "confirmed-write"
            || !valid_uuid(&message.tenant_id)
            || !valid_uuid(&message.actor_id)
            || !valid_uuid(&message.product_id)
            || !valid_uuid(&message.sender_id)
            || message.tenant_id != self.tenant_id
            || message.actor_id != self.actor_id
            || message.product_id != self.product_id
            || message.sender_id == self.sender_id
        {
            return false;
        }
        self.conflicted = true;
        true
    }
}

pub(crate) struct ProductPeerWriteChannel {
    #[cfg(target_arch = "wasm32")]
    _inner: Option<browser::BrowserProductPeerWriteChannel>,
}

impl ProductPeerWriteChannel {
    pub(crate) fn new(
        tenant_id: impl Into<String>,
        actor_id: impl Into<String>,
        product_id: impl Into<String>,
        on_conflict: impl FnMut() + 'static,
    ) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self {
                _inner: browser::BrowserProductPeerWriteChannel::new(
                    tenant_id.into(),
                    actor_id.into(),
                    product_id.into(),
                    on_conflict,
                )
                .ok(),
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (
                tenant_id.into(),
                actor_id.into(),
                product_id.into(),
                on_conflict,
            );
            Self {}
        }
    }
}

#[allow(dead_code)]
pub(crate) fn publish_confirmed_write(tenant_id: &str, actor_id: &str, product_id: &str) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        browser::publish_confirmed_write(tenant_id, actor_id, product_id)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (tenant_id, actor_id, product_id);
        false
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use web_sys::wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use web_sys::{BroadcastChannel, MessageEvent, js_sys};

    fn tab_id() -> Option<String> {
        let global = js_sys::global();
        let key = JsValue::from_str(TAB_ID_PROPERTY);
        if let Ok(existing) = js_sys::Reflect::get(&global, &key)
            && !existing.is_undefined()
            && !existing.is_null()
        {
            let existing = existing.as_string()?;
            return valid_uuid(&existing).then_some(existing);
        }
        let generated = uuid::Uuid::new_v4().to_string();
        let stored = js_sys::Reflect::set(&global, &key, &JsValue::from_str(&generated)).ok()?;
        if !stored {
            return None;
        }
        let confirmed = js_sys::Reflect::get(&global, &key).ok()?.as_string()?;
        (confirmed == generated && valid_uuid(&confirmed)).then_some(confirmed)
    }

    pub(super) fn publish_confirmed_write(
        tenant_id: &str,
        actor_id: &str,
        product_id: &str,
    ) -> bool {
        if !valid_uuid(tenant_id) || !valid_uuid(actor_id) || !valid_uuid(product_id) {
            return false;
        }
        let Some(sender_id) = tab_id() else {
            return false;
        };
        let message = PeerWriteMessage {
            kind: "confirmed-write".into(),
            tenant_id: tenant_id.into(),
            actor_id: actor_id.into(),
            product_id: product_id.into(),
            sender_id,
        };
        let Ok(serialized) = serde_json::to_string(&message) else {
            return false;
        };
        if serialized.len() > MAX_MESSAGE_BYTES {
            return false;
        }
        let Ok(value) = js_sys::JSON::parse(&serialized) else {
            return false;
        };
        let Ok(channel) = BroadcastChannel::new(CHANNEL) else {
            return false;
        };
        let posted = channel.post_message(&value).is_ok();
        channel.close();
        posted
    }

    pub(super) struct BrowserProductPeerWriteChannel {
        channel: BroadcastChannel,
        _callback: Closure<dyn FnMut(MessageEvent)>,
        _base: Rc<RefCell<PeerWriteBase>>,
    }

    impl BrowserProductPeerWriteChannel {
        pub(super) fn new(
            tenant_id: String,
            actor_id: String,
            product_id: String,
            mut on_conflict: impl FnMut() + 'static,
        ) -> Result<Self, String> {
            let sender_id =
                tab_id().ok_or_else(|| "Product peer identity is unavailable".to_string())?;
            let base = Rc::new(RefCell::new(
                PeerWriteBase::new(tenant_id, actor_id, product_id, sender_id)
                    .ok_or_else(|| "Product peer scope is invalid".to_string())?,
            ));
            let channel = BroadcastChannel::new(CHANNEL)
                .map_err(|_| "Product peer-write channel is unavailable".to_string())?;
            let callback_base = Rc::clone(&base);
            let callback = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
                let data = event.data();
                if !data.is_object() || js_sys::Array::is_array(&data) {
                    return;
                }
                let Some(serialized) = js_sys::JSON::stringify(&data)
                    .ok()
                    .and_then(|value| value.as_string())
                else {
                    return;
                };
                if serialized.len() > MAX_MESSAGE_BYTES {
                    return;
                }
                let Ok(message) = serde_json::from_str::<PeerWriteMessage>(&serialized) else {
                    return;
                };
                if callback_base.borrow_mut().observe(message) {
                    on_conflict();
                }
            });
            channel.set_onmessage(Some(callback.as_ref().unchecked_ref()));
            Ok(Self {
                channel,
                _callback: callback,
                _base: base,
            })
        }
    }

    impl Drop for BrowserProductPeerWriteChannel {
        fn drop(&mut self) {
            self.channel.set_onmessage(None);
            self.channel.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(sender_id: &str) -> PeerWriteMessage {
        PeerWriteMessage {
            kind: "confirmed-write".into(),
            tenant_id: "11111111-1111-1111-1111-111111111111".into(),
            actor_id: "22222222-2222-2222-2222-222222222222".into(),
            product_id: "33333333-3333-3333-3333-333333333333".into(),
            sender_id: sender_id.into(),
        }
    }

    #[test]
    fn peer_write_fences_only_a_matching_other_tab_and_only_once() {
        let mut base = PeerWriteBase::new(
            "11111111-1111-1111-1111-111111111111".into(),
            "22222222-2222-2222-2222-222222222222".into(),
            "33333333-3333-3333-3333-333333333333".into(),
            "44444444-4444-4444-4444-444444444444".into(),
        )
        .unwrap();
        assert!(!base.observe(message("44444444-4444-4444-4444-444444444444")));
        let mut foreign = message("55555555-5555-4555-8555-555555555555");
        foreign.tenant_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into();
        assert!(!base.observe(foreign));
        assert!(base.observe(message("55555555-5555-4555-8555-555555555555")));
        assert!(!base.observe(message("66666666-6666-4666-8666-666666666666")));
        assert!(base.conflicted);
    }
}
