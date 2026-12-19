//! Browser-only build progress hints. The owner read remains the source of truth;
//! neither connection_ack nor a broadcast event proves a complete build snapshot.
use super::BuildProgressEvent;

const SUBSCRIPTION_ID: &str = "modules-build-progress";

/// A busy reader retains the hint until a later tick can actually publish.
pub(crate) fn build_poll_due(active: bool, hinted: bool, idle_tick: bool, pending: bool) -> bool {
    !pending && (active || hinted || idle_tick)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Connecting,
    AwaitingAck,
    Subscribed,
    Retry,
    Stop,
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Message {
    ConnectionAck,
    Next { id: String, payload: Payload },
    Error {},
    Complete {},
    Ping { payload: Option<serde_json::Value> },
    Pong,
}

#[derive(serde::Deserialize)]
struct Payload {
    data: Option<Data>,
    errors: Option<Vec<serde_json::Value>>,
}

#[derive(serde::Deserialize)]
struct Data {
    #[serde(rename = "buildProgress")]
    build_progress: Option<BuildProgressEvent>,
}

#[derive(Debug, PartialEq, Eq)]
enum Action {
    Subscribe,
    Refresh,
    Pong(Option<serde_json::Value>),
    Stop,
    Ignore,
}

fn action(state: State, text: &str) -> Action {
    if matches!(state, State::Retry | State::Stop) {
        return Action::Ignore;
    }
    match serde_json::from_str::<Message>(text) {
        Ok(Message::ConnectionAck) if state == State::AwaitingAck => Action::Subscribe,
        Ok(Message::Next { id, payload })
            if state == State::Subscribed
                && id == SUBSCRIPTION_ID
                && payload.errors.as_ref().is_none_or(Vec::is_empty)
                && payload
                    .data
                    .as_ref()
                    .and_then(|data| data.build_progress.as_ref())
                    .is_some_and(|event| !event.build_id.trim().is_empty()) =>
        {
            Action::Refresh
        }
        Ok(Message::Ping { payload }) => Action::Pong(payload),
        Ok(Message::Pong) => Action::Ignore,
        // An operation error, completion, or invalid frame is terminal for this
        // mount/scope. Polling still reauthorizes each read; do not retry denials.
        _ => Action::Stop,
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::{Action, SUBSCRIPTION_ID, State, action};
    use std::{cell::Cell, rc::Rc};
    use wasm_bindgen::{JsCast, closure::Closure};
    use web_sys::{CloseEvent, ErrorEvent, Event, MessageEvent, WebSocket};

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum SocketMaintenance {
        Keep,
        Retry,
        Stop,
    }

    fn close(ws: &WebSocket) {
        if ws.ready_state() < WebSocket::CLOSING && ws.close().is_err() {
            tracing::debug!("unable to close build progress socket");
        }
    }

    fn end(ws: &WebSocket, state: &Cell<State>, next: State) {
        if state.get() != State::Stop {
            state.set(next);
        }
        close(ws);
    }

    pub(crate) struct BuildProgressSocket {
        ws: WebSocket,
        state: Rc<Cell<State>>,
        handshake_ticks: u8,
        // The browser retains JS references; Rust owns the closures until
        // handlers have been detached in Drop.
        _open: Closure<dyn FnMut(Event)>,
        _message: Closure<dyn FnMut(MessageEvent)>,
        _error: Closure<dyn FnMut(ErrorEvent)>,
        _close: Closure<dyn FnMut(CloseEvent)>,
    }

    impl BuildProgressSocket {
        pub(crate) fn connect(
            token: &str,
            tenant: &str,
            locale: &str,
            is_current: impl Fn() -> bool + 'static,
            on_hint: impl Fn() + 'static,
        ) -> Option<Self> {
            if !is_current() {
                return None;
            }
            let ws = WebSocket::new_with_str(
                &crate::shared::api::get_graphql_ws_url(),
                "graphql-transport-ws",
            )
            .ok()?;
            let state = Rc::new(Cell::new(State::Connecting));
            let is_current = Rc::new(is_current);
            let init = serde_json::json!({
                "type": "connection_init",
                "payload": { "token": token, "tenantSlug": tenant, "locale": locale }
            })
            .to_string();
            let subscribe = serde_json::json!({
                "id": SUBSCRIPTION_ID,
                "type": "subscribe",
                "payload": { "query": super::super::BUILD_PROGRESS_SUBSCRIPTION }
            })
            .to_string();

            let open_ws = ws.clone();
            let open_state = state.clone();
            let open_current = is_current.clone();
            let on_open = Closure::<dyn FnMut(Event)>::new(move |_| {
                if !open_current() {
                    end(&open_ws, &open_state, State::Stop);
                } else if open_state.get() == State::Connecting {
                    if open_ws.send_with_str(&init).is_ok() {
                        open_state.set(State::AwaitingAck);
                    } else {
                        end(&open_ws, &open_state, State::Retry);
                    }
                }
            });

            let message_ws = ws.clone();
            let message_state = state.clone();
            let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
                if !is_current() {
                    end(&message_ws, &message_state, State::Stop);
                    return;
                }
                let Some(text) = event.data().as_string() else {
                    end(&message_ws, &message_state, State::Stop);
                    return;
                };
                match action(message_state.get(), &text) {
                    Action::Subscribe => {
                        if message_ws.send_with_str(&subscribe).is_ok() {
                            message_state.set(State::Subscribed);
                        } else {
                            end(&message_ws, &message_state, State::Retry);
                        }
                    }
                    Action::Refresh => on_hint(),
                    Action::Pong(payload) => {
                        let pong = serde_json::json!({ "type": "pong", "payload": payload });
                        if message_ws.send_with_str(&pong.to_string()).is_err() {
                            end(&message_ws, &message_state, State::Retry);
                        }
                    }
                    Action::Stop => end(&message_ws, &message_state, State::Stop),
                    Action::Ignore => {}
                }
            });

            let error_ws = ws.clone();
            let error_state = state.clone();
            let on_error = Closure::<dyn FnMut(ErrorEvent)>::new(move |_| {
                end(&error_ws, &error_state, State::Retry);
            });
            let close_state = state.clone();
            let on_close = Closure::<dyn FnMut(CloseEvent)>::new(move |event: CloseEvent| {
                if close_state.get() != State::Stop {
                    // Explicit protocol/auth denials must not create a reconnect storm.
                    close_state.set(
                        if matches!(event.code(), 4400 | 4401 | 4403 | 4406 | 4409 | 4429) {
                            State::Stop
                        } else {
                            State::Retry
                        },
                    );
                }
            });
            ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));
            ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            ws.set_onerror(Some(on_error.as_ref().unchecked_ref()));
            ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
            Some(Self {
                ws,
                state,
                handshake_ticks: 0,
                _open: on_open,
                _message: on_message,
                _error: on_error,
                _close: on_close,
            })
        }

        /// Called by the existing five-second polling timer. An unacknowledged
        /// connection cannot keep a socket alive indefinitely.
        pub(crate) fn maintenance(&mut self) -> SocketMaintenance {
            match self.state.get() {
                State::Stop => SocketMaintenance::Stop,
                State::Retry => SocketMaintenance::Retry,
                State::Subscribed if self.ws.ready_state() != WebSocket::OPEN => {
                    SocketMaintenance::Retry
                }
                State::Subscribed => SocketMaintenance::Keep,
                State::Connecting | State::AwaitingAck => {
                    self.handshake_ticks = self.handshake_ticks.saturating_add(1);
                    if self.handshake_ticks >= 3 {
                        SocketMaintenance::Retry
                    } else {
                        SocketMaintenance::Keep
                    }
                }
            }
        }
    }

    impl Drop for BuildProgressSocket {
        fn drop(&mut self) {
            self.state.set(State::Stop);
            self.ws.set_onopen(None);
            self.ws.set_onmessage(None);
            self.ws.set_onerror(None);
            self.ws.set_onclose(None);
            close(&self.ws);
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) use browser::{BuildProgressSocket, SocketMaintenance};

#[cfg(test)]
mod tests {
    use super::*;

    const NEXT: &str = r#"{"type":"next","id":"modules-build-progress","payload":{"data":{"buildProgress":{"buildId":"build","status":"RUNNING","stage":"BUILD","progress":30,"errorMessage":null}}}}"#;

    #[test]
    fn build_polling_never_depends_on_socket_ack_and_coalesces_busy_reads() {
        assert!(build_poll_due(true, false, false, false));
        assert!(build_poll_due(false, true, false, false));
        assert!(build_poll_due(false, false, true, false));
        assert!(!build_poll_due(false, false, false, false));
        assert!(!build_poll_due(true, true, true, true));
        // A pending hint becomes eligible once the current read completes.
        assert!(build_poll_due(false, true, false, false));
    }

    #[test]
    fn build_socket_requires_ack_and_its_own_operation() {
        assert_eq!(action(State::Connecting, NEXT), Action::Stop);
        assert_eq!(action(State::AwaitingAck, NEXT), Action::Stop);
        assert_eq!(
            action(State::AwaitingAck, r#"{"type":"connection_ack"}"#),
            Action::Subscribe
        );
        assert_eq!(
            action(State::Subscribed, r#"{"type":"connection_ack"}"#),
            Action::Stop
        );
        assert_eq!(action(State::Subscribed, NEXT), Action::Refresh);
        assert_eq!(
            action(State::Subscribed, &NEXT.replace(SUBSCRIPTION_ID, "other")),
            Action::Stop
        );
    }

    #[test]
    fn build_socket_stops_on_completion_errors_or_invalid_frames() {
        for frame in [
            r#"{"type":"complete","id":"modules-build-progress"}"#,
            r#"{"type":"error","id":"modules-build-progress","payload":[]}"#,
            r#"{"type":"next","id":"modules-build-progress","payload":{"errors":[{"message":"denied"}]}}"#,
            r#"{"type":"next","id":"modules-build-progress","payload":{"data":null}}"#,
            "malformed",
        ] {
            assert_eq!(action(State::Subscribed, frame), Action::Stop);
        }
        assert_eq!(action(State::Stop, NEXT), Action::Ignore);
        assert_eq!(action(State::Retry, NEXT), Action::Ignore);
        assert_eq!(
            action(
                State::Subscribed,
                r#"{"type":"ping","payload":{"probe":1}}"#
            ),
            Action::Pong(Some(serde_json::json!({"probe":1})))
        );
    }
}
