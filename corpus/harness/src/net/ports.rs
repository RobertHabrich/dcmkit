//! The ports the harness chooses for the servers that are told where to listen: DCMTK's SCPs,
//! `movescu`'s receiver and Orthanc. No port is handed out twice.
//!
//! The ports are below the ephemeral ranges of Linux (from 32768), Windows and macOS (from
//! 49152), from which the system picks for a listener at port 0 (`dcmkit listen`, pynetdicom's
//! SCP, the example) and for a connection's own end: none of those is given a port of ours. A
//! run claims a block of ports by listening at its first one as long as the process lives, so two
//! runs at once on one machine hand out different ports. Each port is bound once before it is
//! handed out, which passes over one in use or reserved by the system.

//!
//! # Why starting a process and trying a port exclude each other
//!
//! Trying a port listens at it for a moment. A process another case's thread starts in that
//! moment is forked with a copy of that listening socket, which it holds until its `exec` closes
//! it, and a connection to the port is accepted into that socket's backlog for as long: the
//! readiness probe of the server that is to listen there succeeds on a socket no server owns, and
//! when the child has exec'd the port refuses again. So a thread tries a port only while no
//! thread is between the fork and the exec of a child, and every child of the harness is started
//! through [`spawn`], [`output`] or [`status`], which are in that state only for the call that
//! starts it, not while it runs.

use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Mutex, PoisonError, RwLock};

/// Held for reading while a child is started, for writing while a port is tried.
static STARTING: RwLock<()> = RwLock::new(());

/// Runs `start`, which starts a process, while no port is being tried.
fn starting<T>(start: impl FnOnce() -> T) -> T {
    let _guard = STARTING.read().unwrap_or_else(PoisonError::into_inner);
    start()
}

/// Starts `command`; it returns once the program is running, so once the child holds nothing it
/// inherited without being meant to.
pub(super) fn spawn(command: &mut Command) -> io::Result<Child> {
    starting(|| command.spawn())
}

/// [`Command::output`], with the start of the child in [`spawn`]'s state and not its whole run.
pub(super) fn output(command: &mut Command) -> io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(command)?.wait_with_output()
}

/// [`Command::status`], with the start of the child in [`spawn`]'s state and not its whole run.
pub(super) fn status(command: &mut Command) -> io::Result<ExitStatus> {
    spawn(command)?.wait()
}

/// The first port of the first block.
const BASE: u16 = 20_000;
/// How many ports a block has, its first one included, which only marks it as claimed.
const BLOCK: u16 = 200;
/// How many blocks there are: they end below 32000.
const BLOCKS: u16 = 60;

/// A port of this machine that is free now and that no other call, of this run or of another,
/// is given.
pub(super) fn free_port() -> Result<u16, String> {
    static PORTS: Mutex<Option<Ports>> = Mutex::new(None);
    PORTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(Ports::new)
        .next()
}

/// The ports one run hands out.
struct Ports {
    /// The block tried first: the process's own, so that a run seldom starts where the last did.
    first: u16,
    /// How many blocks have been tried, each once.
    tried: u16,
    /// The ports of the claimed block not handed out yet.
    rest: std::ops::Range<u16>,
    /// The listeners at the first port of each block claimed.
    claims: Vec<TcpListener>,
}

impl Ports {
    fn new() -> Self {
        let first = u16::try_from(std::process::id() % u32::from(BLOCKS)).unwrap_or(0);
        Self::from_block(first)
    }

    fn from_block(first: u16) -> Self {
        Self {
            first,
            tried: 0,
            rest: 0..0,
            claims: Vec::new(),
        }
    }

    /// The next free port, from the next block when this one is used up.
    fn next(&mut self) -> Result<u16, String> {
        loop {
            if let Some(port) = self.rest.find(|&port| is_free(port)) {
                return Ok(port);
            }
            self.claim()?;
        }
    }

    /// Claims the next block no one else has.
    fn claim(&mut self) -> Result<(), String> {
        while self.tried < BLOCKS {
            let start = BASE + (self.first + self.tried) % BLOCKS * BLOCK;
            self.tried += 1;
            if let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, start)) {
                self.claims.push(listener);
                self.rest = start + 1..start + BLOCK;
                return Ok(());
            }
        }
        Err(format!(
            "no free port from {BASE} to {}",
            BASE + BLOCKS * BLOCK - 1
        ))
    }
}

/// Whether `port` can be listened at, on every interface and on the loopback one: a system can
/// allow one of the two while the other is taken.
fn is_free(port: u16) -> bool {
    let _guard = STARTING.write().unwrap_or_else(PoisonError::into_inner);
    [Ipv4Addr::UNSPECIFIED, Ipv4Addr::LOCALHOST]
        .into_iter()
        .all(|address| TcpListener::bind((address, port)).is_ok())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn hands_each_port_out_once_below_the_ephemeral_ranges() {
        let mut ports = Ports::new();
        let mut given = BTreeSet::new();
        // More than one block holds.
        for _ in 0..usize::from(BLOCK) * 2 {
            let port = ports.next().expect("a port");
            assert!((BASE..32_000).contains(&port), "{port}");
            assert!(given.insert(port), "{port} handed out twice");
        }
    }

    #[test]
    fn two_runs_at_once_hand_out_different_ports() {
        // Both start at the same block, as two processes may.
        let (mut one, mut other) = (Ports::from_block(7), Ports::from_block(7));
        let mut given = BTreeSet::new();
        for _ in 0..50 {
            for ports in [&mut one, &mut other] {
                let port = ports.next().expect("a port");
                assert!(given.insert(port), "{port} handed out twice");
            }
        }
    }

    #[test]
    fn passes_over_a_port_in_use() {
        let mut ports = Ports::from_block(20);
        let first = ports.next().expect("a port");
        let busy: Vec<TcpListener> = (first + 1..first + 4)
            .filter_map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok())
            .collect();
        let next = ports.next().expect("a port");
        for listener in &busy {
            assert_ne!(next, listener.local_addr().expect("an address").port());
        }
    }

    #[test]
    fn no_port_is_tried_while_a_child_is_being_started() {
        use std::sync::mpsc;
        use std::time::Duration;

        let (began, inside) = mpsc::channel();
        let (over, outside) = mpsc::channel();
        std::thread::scope(|scope| {
            // A child between its fork and its exec, as far as the lock can tell.
            scope.spawn(|| {
                starting(|| {
                    began.send(()).expect("sent");
                    std::thread::sleep(Duration::from_millis(300));
                    over.send(()).expect("sent");
                });
            });
            inside.recv().expect("the start began");
            let _ = is_free(BASE + BLOCK - 1);
            assert!(
                outside.try_recv().is_ok(),
                "a port was tried while a child was being started"
            );
        });
    }

    #[test]
    fn output_and_status_run_a_program() {
        let program = std::env::current_exe().expect("this test binary");
        let mut command = Command::new(program);
        command.arg("--list");
        assert!(output(&mut command).expect("starts").status.success());
        assert!(status(&mut command).expect("starts").success());
    }

    #[test]
    fn fails_when_every_block_has_been_tried() {
        let mut ports = Ports::from_block(0);
        ports.tried = BLOCKS;
        assert!(ports.next().is_err());
    }
}
