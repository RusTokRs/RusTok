//! The native control writer belongs to an independently scheduled
//! task. Lease expiry or supervisor cancellation drops the sole writer,
//! requesting ordinary host shutdown even if the supervisor is awaiting IO.
//! Only an acknowledged, still-authorized explicit EOF can contribute to a
//! clean drain receipt; watchdog EOF is failure cleanup.

use crate::native_process::{NATIVE_DRAIN_GRACE, NativeEofEscalation, NativeStopHandle};

use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout_at},
};

enum Command {
    Frame(Vec<u8>, oneshot::Sender<Result<(), String>>),
    Eof {
        stop_deadline: Option<Instant>,
        acknowledgement: oneshot::Sender<Result<(), String>>,
    },
}

pub(super) struct ControlPipe {
    deadline: watch::Sender<Option<Instant>>,
    commands: mpsc::Sender<Command>,
    task: Option<JoinHandle<()>>,
    close_failed: bool,
}

fn live(window: Option<Instant>) -> bool {
    window.is_some_and(|until| Instant::now() < until)
}

async fn expired(window: &mut watch::Receiver<Option<Instant>>) {
    loop {
        let Some(until) = *window.borrow_and_update() else {
            return;
        };
        if Instant::now() >= until {
            return;
        }
        tokio::select! {
            biased;
            changed = window.changed() => {
                if changed.is_err() { return; }
            }
            _ = sleep_until(until) => {}
        }
    }
}

impl ControlPipe {
    #[cfg(test)]
    pub(super) fn start<W: AsyncWrite + Unpin + Send + 'static>(
        writer: W,
        until: Instant,
    ) -> Result<Self, String> {
        Self::start_inner(writer, until, None)
    }

    pub(super) fn start_owned<W: AsyncWrite + Unpin + Send + 'static>(
        writer: W,
        until: Instant,
        stop: NativeStopHandle,
    ) -> Result<Self, String> {
        Self::start_inner(writer, until, Some(stop.watchdog(NATIVE_DRAIN_GRACE)))
    }

    fn start_inner<W: AsyncWrite + Unpin + Send + 'static>(
        writer: W,
        until: Instant,
        escalation: Option<NativeEofEscalation>,
    ) -> Result<Self, String> {
        if Instant::now() >= until {
            return Err("native control lease expired before supervision".into());
        }
        let (deadline, mut window) = watch::channel(Some(until));
        let (commands, mut incoming) = mpsc::channel(1);
        let terminal = deadline.clone();
        let task = tokio::spawn(async move {
            // Keep this sender alive until the sole writer is dropped;
            // dropping it starts the separately scheduled grace timer.
            let eof_escalation = escalation;
            let mut writer = writer;
            loop {
                let command = tokio::select! {
                    biased;
                    _ = expired(&mut window) => break,
                    command = incoming.recv() => match command {
                        Some(command) => command,
                        None => break,
                    }
                };
                match command {
                    Command::Frame(frame, mut acknowledgement) => {
                        // If the dispatch waiter vanished, never deliver a
                        // new or partial admission to an unowned process.
                        if acknowledgement.is_closed() || !live(*window.borrow()) {
                            break;
                        }
                        let result = tokio::select! {
                            biased;
                            _ = expired(&mut window) => Err("native control lease expired during admission".into()),
                            _ = acknowledgement.closed() => Err("native control admission waiter cancelled".into()),
                            result = async {
                                writer.write_all(&frame).await?;
                                writer.flush().await
                            } => result.map_err(|_| "native control pipe admission write failed".to_string()),
                        };
                        if result.is_err() || !live(*window.borrow()) {
                            // Even a partially delivered frame cannot be
                            // replayed. EOF is the fail-closed transition.
                            drop(writer);
                            drop(eof_escalation);
                            terminal.send_replace(None);
                            let result = result
                                .and(Err("native control lease expired during admission".into()));
                            if acknowledgement.send(result).is_err() {
                                tracing::debug!("native control admission waiter ended");
                            }
                            return;
                        }
                        if acknowledgement.send(Ok(())).is_err() {
                            break;
                        }
                    }
                    Command::Eof {
                        stop_deadline,
                        acknowledgement,
                    } => {
                        let authorized = live(*window.borrow())
                            && stop_deadline.is_none_or(|until| Instant::now() < until)
                            && !acknowledgement.is_closed();
                        // The writer must be gone before acknowledging EOF.
                        // Missing authority still withdraws, but is not a
                        // requested clean drain.
                        drop(writer);
                        drop(eof_escalation);
                        terminal.send_replace(None);
                        let result = if authorized {
                            Ok(())
                        } else {
                            Err("native control or planned stop deadline expired before EOF".into())
                        };
                        if acknowledgement.send(result).is_err() {
                            tracing::debug!("native control EOF waiter ended");
                        }
                        return;
                    }
                }
            }
            drop(writer);
            drop(eof_escalation);
            terminal.send_replace(None);
        });
        Ok(Self {
            deadline,
            commands,
            task: Some(task),
            close_failed: false,
        })
    }

    pub(super) fn live_deadline(&self) -> Result<Instant, String> {
        if self.task.as_ref().is_none_or(JoinHandle::is_finished) {
            return Err("native control watcher has stopped".into());
        }
        (*self.deadline.borrow())
            .filter(|until| *until > Instant::now())
            .ok_or_else(|| "native control lease is no longer live".into())
    }

    /// Update only the previously live window. A heartbeat accepted after
    /// watchdog EOF cannot revive a worker process.
    pub(super) fn replace_live_deadline(&self, next: Instant) -> Result<(), String> {
        self.live_deadline()?;
        if self.deadline.send_if_modified(|window| {
            if !live(*window) || Instant::now() >= next {
                return false;
            }
            *window = Some(next);
            true
        }) {
            Ok(())
        } else {
            Err("native control lease is no longer live".into())
        }
    }

    pub(super) fn withdraw(&self) {
        self.deadline.send_replace(None);
    }

    pub(super) async fn send_byte(&self, byte: u8) -> Result<(), String> {
        self.send_frame(vec![byte]).await
    }

    pub(super) async fn send_frame(&self, frame: Vec<u8>) -> Result<(), String> {
        let until = self.live_deadline()?;
        let (acknowledgement, done) = oneshot::channel();
        let result = timeout_at(until, async {
            self.commands
                .send(Command::Frame(frame, acknowledgement))
                .await
                .map_err(|_| "native control watcher stopped before admission".to_string())?;
            done.await
                .map_err(|_| "native control admission outcome unconfirmed".to_string())?
        })
        .await
        .map_err(|_| "native control admission outcome timed out".to_string())
        .and_then(|result| result);
        if result.is_err() {
            self.withdraw();
        }
        result
    }

    /// Guard a full frame exchange, including the independent host reply.
    /// Cancellation or an invalid reply after flush is an uncertain admission.
    pub(super) fn pending_exchange(&self) -> PendingExchange<'_> {
        PendingExchange {
            control: self,
            confirmed: false,
        }
    }

    /// Request the exact EOF while both the live control lease and optional
    /// stop dispatch are still valid. Await ownership termination, not merely
    /// queuing of the request. An already-expired actor cannot acknowledge it.
    pub(super) async fn request_eof(
        &mut self,
        stop_deadline: Option<Instant>,
    ) -> Result<(), String> {
        let until = self.live_deadline()?;
        let until = stop_deadline.map_or(until, |stop| until.min(stop));
        if until <= Instant::now() {
            self.withdraw();
            return Err("native control or planned stop deadline expired before EOF".into());
        }
        let (acknowledgement, done) = oneshot::channel();
        let result = timeout_at(until, async {
            self.commands
                .send(Command::Eof {
                    stop_deadline,
                    acknowledgement,
                })
                .await
                .map_err(|_| "native control watcher stopped before EOF".to_string())?;
            done.await
                .map_err(|_| "native control EOF outcome unconfirmed".to_string())?
        })
        .await
        .map_err(|_| "native control EOF outcome timed out".to_string())
        .and_then(|result| result);
        if let Err(error) = result {
            self.withdraw();
            return Err(error);
        }
        self.join_task().await
    }

    /// Failure cleanup can withdraw and join the sole writer without
    /// authoring an intentional EOF receipt.
    pub(super) async fn withdraw_and_join(&mut self) -> Result<(), String> {
        self.withdraw();
        self.join_task().await
    }

    async fn join_task(&mut self) -> Result<(), String> {
        if let Some(task) = self.task.as_mut() {
            let completed = task.await;
            self.task = None;
            self.close_failed = completed.is_err();
        }
        if self.close_failed {
            Err("native control watcher termination unconfirmed".into())
        } else {
            Ok(())
        }
    }
}

pub(super) struct PendingExchange<'a> {
    control: &'a ControlPipe,
    confirmed: bool,
}

impl PendingExchange<'_> {
    pub(super) fn confirm(mut self) {
        self.confirmed = true;
    }
}

impl Drop for PendingExchange<'_> {
    fn drop(&mut self) {
        if !self.confirmed {
            self.control.withdraw();
        }
    }
}

impl Drop for ControlPipe {
    fn drop(&mut self) {
        // Drop is non-blocking; the actor cancels a stuck write and closes
        // the sole writer without another supervisor poll.
        self.withdraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, duplex};

    #[tokio::test]
    async fn independently_expires_even_when_supervisor_never_polls_again() {
        let (writer, mut reader) = duplex(8);
        let mut pipe =
            ControlPipe::start(writer, Instant::now() + Duration::from_millis(100)).unwrap();
        pipe.send_byte(b'W').await.unwrap();
        assert_eq!(reader.read_u8().await.unwrap(), b'W');
        let mut byte = [0];
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), reader.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert!(
            pipe.replace_live_deadline(Instant::now() + Duration::from_secs(1))
                .is_err()
        );
        assert!(pipe.request_eof(None).await.is_err());
        pipe.withdraw_and_join().await.unwrap();
    }

    #[tokio::test]
    async fn renewal_preserves_only_live_pipe_and_explicit_eof_is_acknowledged() {
        let (writer, mut reader) = duplex(8);
        let original = Instant::now() + Duration::from_millis(150);
        let mut pipe = ControlPipe::start(writer, original).unwrap();
        pipe.send_byte(b'W').await.unwrap();
        assert_eq!(reader.read_u8().await.unwrap(), b'W');
        pipe.replace_live_deadline(original + Duration::from_secs(1))
            .unwrap();
        sleep_until(original + Duration::from_millis(20)).await;
        pipe.send_byte(b'T').await.unwrap();
        assert_eq!(reader.read_u8().await.unwrap(), b'T');
        pipe.request_eof(Some(Instant::now() + Duration::from_millis(500)))
            .await
            .unwrap();
        let mut byte = [0];
        assert_eq!(reader.read(&mut byte).await.unwrap(), 0);
        assert!(pipe.request_eof(None).await.is_err());
    }

    #[tokio::test]
    async fn stalled_admission_write_is_cancelled_and_eof_is_terminal() {
        let (writer, mut reader) = duplex(1);
        let pipe = ControlPipe::start(writer, Instant::now() + Duration::from_millis(100)).unwrap();
        pipe.send_byte(b'W').await.unwrap();
        // Buffer is full; the second write cannot complete before expiry.
        assert!(pipe.send_byte(b'T').await.is_err());
        assert_eq!(reader.read_u8().await.unwrap(), b'W');
        let mut byte = [0];
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), reader.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn cancelled_admission_waiter_closes_pipe_without_waiting_for_lease() {
        let (writer, mut reader) = duplex(1);
        let pipe = ControlPipe::start(writer, Instant::now() + Duration::from_secs(30)).unwrap();
        pipe.send_byte(b'W').await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), pipe.send_byte(b'T'))
                .await
                .is_err()
        );
        assert_eq!(reader.read_u8().await.unwrap(), b'W');
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), reader.read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert!(
            pipe.replace_live_deadline(Instant::now() + Duration::from_secs(1))
                .is_err()
        );
    }

    #[tokio::test]
    async fn partial_multibyte_frame_expires_without_retry() {
        let (writer, mut reader) = duplex(4);
        let mut pipe =
            ControlPipe::start(writer, Instant::now() + Duration::from_millis(100)).unwrap();
        assert!(pipe.send_frame(b"U:0123456789\n".to_vec()).await.is_err());
        let mut received = Vec::new();
        reader.read_to_end(&mut received).await.unwrap();
        assert_eq!(received, b"U:01");
        assert!(pipe.send_frame(b"U:0123456789\n".to_vec()).await.is_err());
        assert!(pipe.request_eof(None).await.is_err());
    }

    #[tokio::test]
    async fn cancelled_host_reply_after_flush_withdraws_worker_control() {
        let (writer, mut reader) = duplex(32);
        let mut pipe =
            ControlPipe::start(writer, Instant::now() + Duration::from_secs(30)).unwrap();
        let result = tokio::time::timeout(Duration::from_millis(30), async {
            let pending = pipe.pending_exchange();
            pipe.send_frame(b"U:worker\n".to_vec()).await.unwrap();
            std::future::pending::<()>().await;
            pending.confirm();
        })
        .await;
        assert!(result.is_err());
        let mut received = Vec::new();
        tokio::time::timeout(Duration::from_secs(1), reader.read_to_end(&mut received))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received, b"U:worker\n");
        assert!(pipe.request_eof(None).await.is_err());
    }

    #[tokio::test]
    async fn exact_frame_ack_keeps_live_control_until_explicit_eof() {
        let (writer, mut reader) = duplex(32);
        let mut pipe = ControlPipe::start(writer, Instant::now() + Duration::from_secs(1)).unwrap();
        for frame in [
            b"U:worker\n".to_vec(),
            b"V:traffic\n".to_vec(),
            b"Q:lease\n".to_vec(),
        ] {
            let pending = pipe.pending_exchange();
            pipe.send_frame(frame.clone()).await.unwrap();
            let mut observed = vec![0; frame.len()];
            reader.read_exact(&mut observed).await.unwrap();
            assert_eq!(observed, frame);
            pending.confirm();
        }
        assert!(pipe.live_deadline().is_ok());
        pipe.request_eof(None).await.unwrap();
        assert_eq!(reader.read(&mut [0]).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn expired_planned_stop_cannot_obtain_clean_eof() {
        let (writer, mut reader) = duplex(1);
        let mut pipe = ControlPipe::start(writer, Instant::now() + Duration::from_secs(1)).unwrap();
        assert!(
            pipe.request_eof(Some(Instant::now() - Duration::from_millis(1)))
                .await
                .is_err()
        );
        assert_eq!(reader.read(&mut [0]).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn supervisor_drop_withdraws_sole_writer() {
        let (writer, mut reader) = duplex(1);
        let pipe = ControlPipe::start(writer, Instant::now() + Duration::from_secs(30)).unwrap();
        drop(pipe);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), reader.read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn writer_expiry_or_explicit_eof_escalates_a_child_ignoring_stdin() {
        use crate::native_process::OwnedNativeChild;
        use std::{
            os::unix::process::CommandExt,
            process::{Command, Stdio},
        };
        for explicit in [false, true] {
            let mut child = OwnedNativeChild::spawn(
                Command::new("/bin/sleep")
                    .process_group(0)
                    .arg("60")
                    .stdin(Stdio::piped()),
            )
            .await
            .unwrap();
            let pid = child.id().unwrap();
            let writer = child.take_stdin().unwrap();
            let signal = child.stop_handle().watchdog(Duration::from_millis(100));
            let mut pipe = ControlPipe::start_inner(
                writer,
                Instant::now() + Duration::from_millis(if explicit { 1000 } else { 100 }),
                Some(signal),
            )
            .unwrap();
            if explicit {
                // Writer joins promptly: escalation is still independent.
                pipe.request_eof(None).await.unwrap();
            }
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let stat = tokio::fs::read(format!("/proc/{pid}/stat")).await.unwrap();
                    let close = stat.windows(2).rposition(|part| part == b") ").unwrap();
                    if matches!(stat.get(close + 2), Some(b'Z' | b'X' | b'x')) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(child.wait().await.is_err());
            assert!(
                !crate::native_process::terminate_owned_child(&mut child)
                    .await
                    .unwrap()
                    .success()
            );
        }
    }

    #[test]
    #[ignore = "launched only as the owned worker pipe fixture"]
    fn owned_worker_fixture() {
        use std::io::{Read, Write};
        let mut input = std::io::stdin();
        let mut byte = [0];
        input.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [b'W']);
        let mut output = std::io::stdout().lock();
        output.write_all(b"fixture-worker-active\n").unwrap();
        output.flush().unwrap();
        assert_eq!(input.read(&mut byte).unwrap(), 0);
    }

    #[tokio::test]
    async fn real_worker_child_gets_eof_without_supervisor_polling() {
        use std::process::Stdio;
        use tokio::io::{AsyncBufReadExt, BufReader};
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "native_readiness::managed::control_pipe::tests::owned_worker_fixture",
                "--ignored",
                "--nocapture",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut pipe = ControlPipe::start(
            child.stdin.take().unwrap(),
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap();
        pipe.send_byte(b'W').await.unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let mut line = String::new();
                assert!(output.read_line(&mut line).await.unwrap() > 0);
                if line.contains("fixture-worker-active") {
                    break;
                }
            }
        })
        .await
        .unwrap();
        // The actor owns the only writer. Keep the guard alive but never
        // poll it while waiting for the real child's EOF-driven exit.
        assert!(
            tokio::time::timeout(Duration::from_secs(4), child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        assert!(pipe.request_eof(None).await.is_err());
    }
}
