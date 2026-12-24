//! Linux direct-role fail-stop when its spawning agent thread exits.
//! This is not process-tree containment: children do not inherit the
//! setting across fork, and privileged exec/credential changes may clear it.

use std::{io, os::unix::process::CommandExt, process::Command};

pub(super) fn configure(command: &mut Command) {
    // Capture before fork, in the agent's PID namespace. Checking only the
    // child's initial getppid would accept an already-reparented process.
    install(command, std::process::id() as libc::pid_t);
}

fn install(command: &mut Command, expected_parent: libc::pid_t) {
    // SAFETY: the child hook performs only direct libc syscalls and constructs
    // OS errors; it does not allocate, lock, log, or invoke the Tokio runtime.
    // SIGKILL cannot be blocked or caught by the admitted executable.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(
                libc::PR_SET_PDEATHSIG,
                libc::SIGKILL as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            // If the agent died before prctl, no parent-death signal was
            // pending. Abort spawn before executing the role. Death after
            // prctl is handled by the kernel without any agent code running.
            if libc::getppid() != expected_parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write, os::unix::process::ExitStatusExt, path::Path, process::Stdio, time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        time::{Instant, sleep, timeout},
    };

    #[tokio::test]
    async fn wrong_parent_prevents_exec() {
        let mut command = Command::new("/bin/true");
        install(&mut command, -1);
        let error = command.spawn().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ESRCH));
    }

    fn native_role(executable: &str) -> Command {
        let mut command =
            super::super::command_for_paths(Path::new(executable), Path::new("/")).unwrap();
        super::super::isolate_linux_command(&mut command);
        command
    }

    #[tokio::test]
    async fn live_parent_allows_normal_exit() {
        assert!(native_role("/bin/true").status().unwrap().success());
    }

    #[tokio::test]
    async fn spawning_thread_exit_stops_role_even_while_agent_is_alive() {
        // Linux defines parent death in terms of the thread that called
        // fork, not the overall thread group. Treat worker-thread loss as
        // fail-stop too instead of letting a role run without its owner.
        let mut role = std::thread::spawn(|| native_role("/bin/sleep").arg("30").spawn().unwrap())
            .join()
            .unwrap();
        let exit = match timeout(Duration::from_secs(3), async {
            loop {
                if let Some(exit) = role.try_wait().unwrap() {
                    break exit;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        {
            Ok(exit) => exit,
            Err(_) => {
                role.kill().unwrap();
                role.wait().unwrap();
                panic!("role survived its spawning thread");
            }
        };
        assert_eq!(exit.signal(), Some(libc::SIGKILL));
    }

    fn fixture(name: &str) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                &format!("native_process::parent_death::tests::{name}"),
                "--ignored",
                "--nocapture",
            ])
            .kill_on_drop(true);
        command
    }

    #[tokio::test]
    async fn abrupt_agent_death_kills_role_without_drop_or_watchdog() {
        // Use a disposable subreaper process to isolate the fixture's
        // reparented child from the test runner and reap it ourselves.
        let result = timeout(
            Duration::from_secs(15),
            fixture("subreaper_fixture").output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(String::from_utf8_lossy(&result.stdout).contains("ROLE_REAPED_BY_SIGNAL"));
    }

    #[tokio::test]
    #[ignore = "invoked in an isolated subprocess by the abrupt agent death regression"]
    async fn subreaper_fixture() {
        // SAFETY: this process is a dedicated test fixture, not the shared
        // runner. It adopts only descendants that lose their parent here.
        assert_eq!(
            unsafe {
                libc::prctl(
                    libc::PR_SET_CHILD_SUBREAPER,
                    1 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                    0 as libc::c_ulong,
                )
            },
            0
        );
        let mut agent = fixture("agent_fixture")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(agent.stdout.take().unwrap()).lines();
        let role = timeout(Duration::from_secs(5), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if let Some((_, pid)) = line.split_once("ROLE_PID=") {
                    return pid.parse::<libc::pid_t>().unwrap();
                }
            }
            panic!("agent fixture exited without spawning the role");
        })
        .await
        .unwrap();
        assert!(role > 1);
        // SIGKILL bypasses Rust Drop/kill_on_drop, the Tokio writer, and the
        // escalation task. The kernel must stop the direct role on its own.
        agent.start_kill().unwrap();
        assert_eq!(agent.wait().await.unwrap().signal(), Some(libc::SIGKILL));

        let until = Instant::now() + Duration::from_secs(3);
        let mut status = 0;
        loop {
            // SAFETY: the exact positive PID is now a child of this isolated
            // subreaper. No other code in this fixture can reap it.
            let result = unsafe { libc::waitpid(role, &mut status, libc::WNOHANG) };
            if result == role {
                break;
            }
            assert_eq!(result, 0, "{}", io::Error::last_os_error());
            if Instant::now() >= until {
                // Failure cleanup: waitpid returned 0 for our exact unreaped
                // child, so the PID cannot have been reused.
                assert_eq!(unsafe { libc::kill(role, libc::SIGKILL) }, 0);
                assert_eq!(unsafe { libc::waitpid(role, &mut status, 0) }, role);
                panic!("role survived abrupt agent death");
            }
            sleep(Duration::from_millis(10)).await;
        }
        assert!(libc::WIFSIGNALED(status));
        assert_eq!(libc::WTERMSIG(status), libc::SIGKILL);
        writeln!(io::stdout().lock(), "ROLE_REAPED_BY_SIGNAL").unwrap();
    }

    #[tokio::test]
    #[ignore = "invoked by the isolated subreaper fixture"]
    async fn agent_fixture() {
        let child = native_role("/bin/sleep").arg("30").spawn().unwrap();
        // stdout is the fixture's private IPC channel, not a runtime log.
        {
            let mut output = io::stdout().lock();
            writeln!(output, "ROLE_PID={}", child.id()).unwrap();
            output.flush().unwrap();
        }
        // No polling, stdin protocol, or watchdog is involved.
        sleep(Duration::from_secs(30)).await;
        drop(child);
    }
}
