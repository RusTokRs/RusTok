//! Unix process-group containment for trusted native role processes.
//!
//! The leader is retained as a waitable child until group inspection and
//! signaling finish. Never address a numeric PGID after its leader is reaped.
//! This covers cooperating members of the original group, not escaped
//! descendants, independent child reapers, or an abrupt supervisor death.

#[cfg(target_os = "linux")]
use std::fs;
use std::{io, mem::MaybeUninit, process::ExitStatus, time::Duration};
use tokio::{
    process::Child,
    time::{sleep, timeout},
};

const POLL: Duration = Duration::from_millis(15);
const STOP_LIMIT: Duration = Duration::from_secs(3);
#[cfg(target_os = "linux")]
const MAX_PROC_ENTRIES: usize = 131_072;

pub(super) fn child_pid(id: Option<u32>) -> io::Result<libc::pid_t> {
    id.and_then(|pid| libc::pid_t::try_from(pid).ok())
        .filter(|pid| *pid > 1)
        .ok_or_else(|| io::Error::other("native process has no owned live or waitable PID"))
}

/// A non-consuming status read: the original PID remains pinned through
/// group settlement. EINTR can safely retry the same owned child.
pub(super) fn exited_without_reaping(pid: libc::pid_t) -> io::Result<bool> {
    loop {
        let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: positive owned child PID, writable siginfo_t storage.
        // WNOWAIT leaves the exact leader waitable.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            // SAFETY: successful waitid initializes this record, including
            // the zeroed no-event case; si_pid reads its child identity.
            let info = unsafe { info.assume_init() };
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

pub(super) fn running(child: &Child) -> io::Result<bool> {
    match child.id() {
        Some(_) => exited_without_reaping(child_pid(child.id())?).map(|exited| !exited),
        None => Ok(false),
    }
}

/// A group leader must still be our unreaped child AND have its own PGID.
/// A foreign/escaped group is never targeted.
pub(super) fn exact_group(child: &Child) -> io::Result<libc::pid_t> {
    exact_group_pid(child_pid(child.id())?)
}

pub(super) fn exact_group_pid(pid: libc::pid_t) -> io::Result<libc::pid_t> {
    #[cfg(target_os = "linux")]
    exited_without_reaping(pid)?;
    // Darwin's live process lookup can no longer see an unreaped zombie.
    // The positive PID is still pinned by waitid, and the stock command
    // was made its own group leader before exec. Never apply this exception
    // to a running child or a missing/reaped child.
    #[cfg(not(target_os = "linux"))]
    if exited_without_reaping(pid)? {
        return Ok(pid);
    }
    // SAFETY: getpgid observes the positive waitable child's group ID.
    let pgid = unsafe { libc::getpgid(pid) };
    if pgid < 0 {
        let error = io::Error::last_os_error();
        // On Unix implementations that omit zombies from getpgid, the
        // leader may have exited between the two non-consuming reads.
        #[cfg(not(target_os = "linux"))]
        if error.raw_os_error() == Some(libc::ESRCH) && exited_without_reaping(pid)? {
            return Ok(pid);
        }
        return Err(error);
    }
    if pgid != pid {
        return Err(io::Error::other(
            "native child is not its own process-group leader",
        ));
    }
    Ok(pid)
}

pub(super) fn validate(child: &Child) -> io::Result<()> {
    exact_group(child).map(drop)
}

pub(super) fn signal_owned_group(child: &Child) -> io::Result<()> {
    signal_group(exact_group(child)?)
}

/// Only a retained, unreaped group leader (or a locked ownership guard)
/// may supply this PID. Check it again immediately before signaling.
pub(super) fn signal_group(pid: libc::pid_t) -> io::Result<()> {
    let pid = exact_group_pid(pid)?;
    loop {
        // SAFETY: exact_group_pid proved this positive group identifier belongs
        // to our still-waitable leader. No caller reaps concurrently.
        let result = unsafe { libc::kill(-pid, libc::SIGKILL) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(target_os = "linux")]
fn parse_stat(stat: &[u8]) -> io::Result<(u8, libc::pid_t)> {
    // comm may contain spaces, parentheses and non-UTF-8 bytes. Only the
    // final ") " separates it from the ASCII state/ppid/pgrp columns.
    let close = stat
        .windows(2)
        .rposition(|pair| pair == b") ")
        .ok_or_else(|| io::Error::other("invalid native process stat"))?;
    let mut fields = stat[close + 2..]
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty());
    let state = fields
        .next()
        .filter(|field| field.len() == 1)
        .ok_or_else(|| io::Error::other("invalid native process state"))?[0];
    let group = fields
        .nth(1)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|field| field.parse::<libc::pid_t>().ok())
        .ok_or_else(|| io::Error::other("invalid native process group"))?;
    Ok((state, group))
}

#[cfg(target_os = "linux")]
fn has_executing_members(pgid: libc::pid_t) -> io::Result<bool> {
    for (index, entry) in fs::read_dir("/proc")?.enumerate() {
        if index >= MAX_PROC_ENTRIES {
            return Err(io::Error::other(
                "native process-group inspection exceeded its bound",
            ));
        }
        let entry = entry?;
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|value| value.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        if pid == pgid {
            continue;
        }
        let stat = match fs::read(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(libc::ESRCH) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let (state, group) = parse_stat(&stat)?;
        if group == pgid && !matches!(state, b'Z' | b'X' | b'x') {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
async fn group_has_executing_members(pid: libc::pid_t) -> io::Result<bool> {
    let pgid = exact_group_pid(pid)?;
    tokio::task::spawn_blocking(move || has_executing_members(pgid))
        .await
        .map_err(io::Error::other)?
}

/// Observe leader exit BEFORE reaping. On Linux a successful leader exit
/// is insufficient if any executing group member remains. Keep the leader
/// waitable on failure so the owner can still stop its exact group. Linux
/// repeated inspection is conservative, not atomic cgroup emptiness; other
/// Unix targets observe the direct leader without a group membership scan.
pub(super) async fn observe_clean(pid: libc::pid_t) -> io::Result<()> {
    let pid = exact_group_pid(pid)?;
    while !exited_without_reaping(pid)? {
        sleep(POLL).await;
    }
    #[cfg(target_os = "linux")]
    {
        if group_has_executing_members(pid).await? {
            return Err(io::Error::other(
                "native child exited with executing process-group members",
            ));
        }
        sleep(POLL).await;
        if group_has_executing_members(pid).await? {
            return Err(io::Error::other(
                "native process-group did not remain quiescent",
            ));
        }
    }
    // Other Unix platforms have exact leader identity and verified group
    // signaling, but not an implemented group-membership observation.
    // Authoring drains the output pipes before reap; do not call this
    // direct-leader observation a whole-group quiescence certificate.
    Ok(())
}

pub(super) async fn wait_clean(child: &mut Child) -> io::Result<ExitStatus> {
    observe_clean(exact_group(child)?).await?;
    // Raw borrowed drain has exclusive ownership of the child.
    reap_exited(child)
}

pub(super) fn reap_exited(child: &mut Child) -> io::Result<ExitStatus> {
    child
        .try_wait()?
        .ok_or_else(|| io::Error::other("observed native leader exit could not be reaped"))
}

/// Force stop and verify the leader and observed group have ceased executing
/// while the original leader still pins the identity. A timeout/inspection
/// failure leaves the child waitable and must not become a clean receipt.
pub(super) async fn terminate(child: &mut Child) -> io::Result<ExitStatus> {
    observe_forced(exact_group(child)?, || signal_owned_group(child)).await?;
    reap_exited(child)
}

/// Observe quiescence while the leader remains pinned. Owned callers
/// serialize every signal and the final synchronous reap with their guard.
pub(super) async fn observe_forced(
    pid: libc::pid_t,
    mut signal: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let pid = exact_group_pid(pid)?;
    signal()?;
    timeout(STOP_LIMIT, async {
        loop {
            if exited_without_reaping(pid)? {
                #[cfg(target_os = "linux")]
                if !group_has_executing_members(pid).await? {
                    sleep(POLL).await;
                    if !group_has_executing_members(pid).await? {
                        return Ok(());
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    // The direct leader exited; request group stop again
                    // while it is still pinned, without claiming group proof.
                    signal()?;
                    return Ok(());
                }
            }
            signal()?;
            sleep(POLL).await;
        }
    })
    .await
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "native process-group termination unconfirmed",
        )
    })?
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn group_stat_parsing_does_not_confuse_comm_or_parent_with_group() {
        assert_eq!(
            parse_stat(b"123 (weird ) \xff) S 100 42 7 0").unwrap(),
            (b'S', 42)
        );
        assert_eq!(
            parse_stat(b"123 (zombie) Z 100 42 7 0").unwrap(),
            (b'Z', 42)
        );
        assert!(parse_stat(b"123 (broken) S 100").is_err());
    }
}
