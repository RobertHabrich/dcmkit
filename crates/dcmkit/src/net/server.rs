//! A server of associations over TCP: many at once, within limits, with a shutdown (PS3.8 §7,
//! PS3.8 §9.2).
//!
//! Needs the feature `tokio`, which is on by default in `dcmkit-net`, and off by default in the
//! `dcmkit` facade.
//!
//! A [`Server`] listens on an address and serves each association that a peer requests in a task
//! of its own, with a [`Handler`]: the handler [answers](Handler::answer) the request, and
//! [serves](Handler::serve) the association once it is accepted. The server owns the
//! association: it releases it when the handler returns, and aborts it if the handler panics or a
//! shutdown cannot wait for it any longer. A handler that must abort it itself calls
//! [`Association::abort_in_place`]. What happens is told to [`Handler::event`], for a log.
//!
//! ```
//! use dcmkit::core::Uid;
//! use dcmkit::dictionary::uids;
//! use dcmkit::net::association::{Association, AssociationOptions, Message, Received};
//! use dcmkit::net::dimse::{CEchoRq, CEchoRsp, Command, Status};
//! use dcmkit::net::negotiation::{Acceptor, Answer, AssociationRequest, ProposedContext};
//! use dcmkit::net::server::{Connection, Handler, Server, ServerEvent, ServerOptions, Shutdown};
//! use dcmkit::parser::Implementation;
//! use tokio::io::{AsyncRead, AsyncWrite};
//!
//! /// Answers C-ECHO requests.
//! struct Echo {
//!     acceptor: Acceptor,
//! }
//!
//! impl Handler for Echo {
//!     async fn answer(&self, _: &Connection, request: &AssociationRequest) -> Answer {
//!         self.acceptor.answer(request)
//!     }
//!
//!     async fn serve<S>(
//!         &self,
//!         _: &Connection,
//!         association: &mut Association<S>,
//!         shutdown: &Shutdown,
//!     ) where
//!         S: AsyncRead + AsyncWrite + Unpin + Send,
//!     {
//!         while !shutdown.is_requested() {
//!             let Ok(Received::Message(Message { context_id, command, .. })) =
//!                 association.receive().await
//!             else {
//!                 return; // released, aborted, or failed
//!             };
//!             let Ok(Command::CEchoRq(echo)) = command else { continue };
//!             let response = CEchoRsp::answering(&echo, Status::SUCCESS);
//!             if association.send(context_id, &response.into(), None::<&[u8]>).await.is_err() {
//!                 return;
//!             }
//!         }
//!     }
//!
//!     fn event(&self, event: &ServerEvent) {
//!         println!("{event:?}");
//!     }
//! }
//!
//! # tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
//! let verification = Uid::new(uids::VERIFICATION)?;
//! let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//! let acceptor = Acceptor::new(identity).with_abstract_syntax(verification, [implicit]);
//!
//! // Port 0: the operating system chooses one.
//! let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
//! let address = server.local_addr()?;
//! let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
//! let serving = tokio::spawn(server.serve(Echo { acceptor }, async {
//!     let _ = stopped.await;
//! }));
//!
//! // A C-ECHO, as a requestor.
//! let contexts = ProposedContext::numbered([(verification, [implicit])])?;
//! let request = AssociationRequest::new("ECHO_SCP".parse()?, "ACME".parse()?, identity, contexts);
//! let options = AssociationOptions::new();
//! let mut association = Association::connect(address, request, &options).await?;
//! let echo = CEchoRq::new(association.next_message_id(), verification);
//! association.send(1, &echo.into(), None::<&[u8]>).await?;
//! let Received::Message(message) = association.receive().await? else {
//!     panic!("the response");
//! };
//! assert!(matches!(message.command, Ok(Command::CEchoRsp(_))));
//! association.release().await?;
//!
//! // The shutdown: `serve` returns once every association has ended.
//! let _ = stop.send(());
//! serving.await?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! # })?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! ```
//!
//! # Limits
//!
//! [`ServerOptions`] bound what untrusted peers can cost the server: how many associations it
//! holds at once, and how many of them one peer address, how long an association may last, how
//! long the handler may take to answer, and how long a shutdown waits. A connection beyond a
//! limit is rejected as PS3.8 §9.3.4 says, not left hanging. Each
//! association is bounded by its [`AssociationOptions`](crate::net::association::AssociationOptions):
//! a connection that never sends a request ends when the ARTIM timer runs out (PS3.8 §9.1.5),
//! and one that stops answering when the idle timeout does.
//!
//! # Shutdown
//!
//! [`Server::serve`] takes a future that says when to shut down: a signal handler such as
//! `tokio::signal::ctrl_c`, a channel, or [`std::future::pending`] for never. When it completes,
//! the server
//!
//! 1. stops accepting connections, and frees the port;
//! 2. tells the handlers, through the [`Shutdown`] each of them is given;
//! 3. rejects the requests still to be answered, as rejected-transient by the service-provider,
//!    with the reason temporary-congestion (PS3.8 §9.3.4);
//! 4. waits for the connections to end, at most until the
//!    [`shutdown_deadline`](ServerOptions::shutdown_deadline), whatever they wait for: a
//!    handler, a request still to come, a rejection or an acceptance to go out, the answer to a
//!    release;
//! 5. then stops what is still running: it aborts the associations, as the service-user (AA-1 of
//!    PS3.8 Table 9-9), and closes every connection at once, without waiting for the peer to close
//!    it, as AA-2 does when the ARTIM timer runs out. The A-ABORT PDU is given a tenth of a second
//!    to go out, so that a peer that does not read cannot hold the server.
//!
//! So `serve` returns at most a little more than the deadline after the shutdown future has
//! completed. Dropping its future instead closes every connection at once, without an A-ABORT
//! PDU.
//!
//! [`Server::serve_with_abort`] takes a second future, which brings the deadline forward: when it
//! completes, step 5 follows at once, so that an application can let a second Ctrl-C end the
//! shutdown without the wait.
//!
//! # Testing a handler
//!
//! A handler can serve an association over any connection, not only the server's: over one of
//! `tokio::io::duplex`, for example, with a [`Connection`] made by [`Connection::new`] and a
//! [`Shutdown`] by [`Shutdown::channel`], whose [`ShutdownTrigger`] requests it, or by
//! [`Shutdown::never`].
//!
//! # Panics
//!
//! A handler that panics ends its own association only: the server catches the panic, aborts
//! the association, and goes on serving the others. That needs panics to unwind: built with
//! `panic = "abort"`, a panic ends the process, and no server can keep the others apart.

mod event;
mod options;

use std::collections::HashMap;
use std::future::{Future, pending, poll_fn};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream, ToSocketAddrs};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::{self, JoinSet};
use tokio::time::Sleep;

pub use event::{EndReason, RejectReason, ServerEvent};
pub use options::ServerOptions;

use crate::net::association::{Association, Ending, Incoming};
use crate::net::negotiation::{Answer, AssociationRequest};
use crate::net::pdu::{
    AssociateRj, PresentationRejectReason, RejectResult, RejectSource, UserRejectReason,
};

/// What a [`Server`] does with the associations peers request: answers them, and serves them.
///
/// The methods are `async fn`s in an implementation, whose futures must be [`Send`]: each
/// association is served in a task of its own, on any thread of the runtime.
pub trait Handler: Send + Sync + 'static {
    /// The answer to `request`, a request of the peer on `connection`: to accept it, usually with
    /// an [`Acceptor`](crate::net::negotiation::Acceptor)'s
    /// [`answer`](crate::net::negotiation::Acceptor::answer), or to reject it.
    ///
    /// It must answer within the
    /// [`negotiation_timeout`](ServerOptions::negotiation_timeout), or the request is rejected.
    /// It is stopped, and the request rejected, if the server shuts down in the meantime.
    fn answer(
        &self,
        connection: &Connection,
        request: &AssociationRequest,
    ) -> impl Future<Output = Answer> + Send;

    /// Serves `association`, which has just been accepted on `connection`, until it ends or the
    /// handler is done with it.
    ///
    /// When it returns, the server releases the association if it is still open. To abort it
    /// instead, as the service-user, the handler calls [`Association::abort_in_place`] before it
    /// returns: the server makes no release then, and tells [`EndReason::Aborted`]. A handler
    /// should return soon once `shutdown` is [requested](Shutdown::requested): at the
    /// [`shutdown_deadline`](ServerOptions::shutdown_deadline), the server stops it wherever it
    /// waits, and aborts the association.
    ///
    /// It is generic over the connection `S`, so that the same handler can serve associations
    /// over TCP and, later, over TLS.
    fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) -> impl Future<Output = ()> + Send
    where
        S: AsyncRead + AsyncWrite + Unpin + Send;

    /// Told what has happened on the server, for a log. It is called from the tasks of the
    /// server, and should not block. By default it does nothing.
    fn event(&self, event: &ServerEvent) {
        let _ = event;
    }
}

impl<H: Handler> Handler for Arc<H> {
    fn answer(
        &self,
        connection: &Connection,
        request: &AssociationRequest,
    ) -> impl Future<Output = Answer> + Send {
        H::answer(self, connection, request)
    }

    fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) -> impl Future<Output = ()> + Send
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        H::serve(self, connection, association, shutdown)
    }

    fn event(&self, event: &ServerEvent) {
        H::event(self, event);
    }
}

/// A connection the server has accepted, as a [`Handler`] is told.
///
/// The [`ServerEvent`]s about it carry the same number and address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Connection {
    /// The number of the connection: 1, 2, 3 and so on, in the order the server accepts them.
    /// It is `connection` in the events.
    pub id: u64,
    /// The peer's address.
    pub peer: SocketAddr,
}

impl Connection {
    /// A connection with this number and peer, as a server would give it: for the tests of a
    /// [`Handler`], which can serve an association over any connection, such as one of
    /// `tokio::io::duplex`, without a server.
    ///
    /// ```
    /// use std::net::{Ipv4Addr, SocketAddr};
    ///
    /// use dcmkit::net::server::Connection;
    ///
    /// let connection = Connection::new(1, SocketAddr::from((Ipv4Addr::LOCALHOST, 104)));
    /// assert_eq!(connection.id, 1);
    /// ```
    #[must_use]
    pub const fn new(id: u64, peer: SocketAddr) -> Self {
        Self { id, peer }
    }

    const fn rejected(self, reason: RejectReason) -> ServerEvent {
        ServerEvent::Rejected {
            connection: self.id,
            peer: self.peer,
            reason,
        }
    }

    const fn failed(self, error: crate::net::association::AssociateError) -> ServerEvent {
        ServerEvent::ConnectionFailed {
            connection: self.id,
            peer: self.peer,
            error,
        }
    }

    const fn ended(self, reason: EndReason) -> ServerEvent {
        ServerEvent::Ended {
            connection: self.id,
            peer: self.peer,
            reason,
        }
    }
}

/// Whether the server is shutting down, as a [`Handler`] is told.
///
/// It can be cloned, and kept as long as the handler likes. A server gives one to each handler;
/// [`channel`](Self::channel) and [`never`](Self::never) make one without a server, for the tests
/// of a handler.
#[derive(Debug, Clone)]
pub struct Shutdown {
    /// The signal, or `None` for one that is never requested.
    requested: Option<watch::Receiver<bool>>,
}

impl Shutdown {
    /// A shutdown, and the trigger that requests it: for the tests of a [`Handler`], without a
    /// server. Dropping the trigger requests the shutdown too, as a server that is gone does.
    ///
    /// ```
    /// use dcmkit::net::server::Shutdown;
    ///
    /// let (trigger, shutdown) = Shutdown::channel();
    /// assert!(!shutdown.is_requested());
    /// trigger.trigger();
    /// assert!(shutdown.is_requested());
    /// ```
    #[must_use]
    pub fn channel() -> (ShutdownTrigger, Self) {
        let (sender, receiver) = watch::channel(false);
        (
            ShutdownTrigger { sender },
            Self {
                requested: Some(receiver),
            },
        )
    }

    /// A shutdown that is never requested: [`requested`](Self::requested) waits for ever.
    #[must_use]
    pub const fn never() -> Self {
        Self { requested: None }
    }

    /// Whether the shutdown has been requested.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.requested
            .as_ref()
            .is_some_and(|requested| *requested.borrow())
    }

    /// Waits until the shutdown is requested, or the server is gone. It is cancel-safe: in
    /// `tokio::select!` beside [`Association::receive`], for example.
    pub async fn requested(&self) {
        let Some(requested) = &self.requested else {
            return std::future::pending().await;
        };
        let mut requested = requested.clone();
        // An error says that the server is gone, which is as good as a shutdown.
        let _ = requested.wait_for(|requested| *requested).await;
    }
}

/// What requests the [`Shutdown`] it was made with by [`Shutdown::channel`]: for the tests of a
/// [`Handler`], without a server.
#[derive(Debug)]
pub struct ShutdownTrigger {
    sender: watch::Sender<bool>,
}

impl ShutdownTrigger {
    /// Requests the shutdown. Requesting it again changes nothing.
    pub fn trigger(&self) {
        self.sender.send_replace(true);
    }
}

impl Drop for ShutdownTrigger {
    /// Requests the shutdown: a trigger that is gone can request it no more, as a server that is
    /// gone cannot.
    fn drop(&mut self) {
        self.trigger();
    }
}

/// A signal for [`Shutdown`]s, which the server keeps.
struct Signal {
    sender: watch::Sender<bool>,
}

impl Signal {
    fn new() -> Self {
        Self {
            sender: watch::Sender::new(false),
        }
    }

    fn subscribe(&self) -> Shutdown {
        Shutdown {
            requested: Some(self.sender.subscribe()),
        }
    }

    fn raise(&self) {
        self.sender.send_replace(true);
    }
}

/// A server of associations over TCP.
///
/// See the [module documentation](self).
#[derive(Debug)]
pub struct Server {
    listener: TcpListener,
    options: ServerOptions,
}

impl Server {
    /// A server listening on `address`. Port 0 lets the operating system choose a port, which
    /// [`local_addr`](Self::local_addr) tells.
    ///
    /// # Errors
    ///
    /// If the address cannot be bound.
    pub async fn bind(address: impl ToSocketAddrs, options: ServerOptions) -> io::Result<Self> {
        Ok(Self::from_listener(
            TcpListener::bind(address).await?,
            options,
        ))
    }

    /// A server listening with `listener`, which the application has set up.
    #[must_use]
    pub const fn from_listener(listener: TcpListener, options: ServerOptions) -> Self {
        Self { listener, options }
    }

    /// The address the server listens on.
    ///
    /// # Errors
    ///
    /// If the operating system cannot tell it.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// The options of the server.
    #[must_use]
    pub const fn options(&self) -> &ServerOptions {
        &self.options
    }

    /// Serves the associations peers request, with `handler`, until `shutdown` completes; then
    /// shuts down, and returns once every connection is done. See the [module
    /// documentation](self#shutdown).
    ///
    /// It needs a tokio runtime with its time driver enabled, as `#[tokio::main]` has it.
    pub async fn serve<H: Handler>(self, handler: H, shutdown: impl Future<Output = ()> + Send) {
        serve_from(self.listener, self.options, handler, shutdown, pending()).await;
    }

    /// [`serve`](Self::serve), with a second future, `at_once`, that brings the shutdown
    /// deadline forward: when it completes while the server is shutting down, the server goes
    /// on to step 5 of the [shutdown](self#shutdown) at once, without waiting for the
    /// [`shutdown_deadline`](ServerOptions::shutdown_deadline) to pass. Every association still
    /// open is aborted with an A-ABORT PDU, and ends with [`EndReason::ShutDown`], as at the
    /// deadline. An application's second Ctrl-C is the use case.
    ///
    /// If `at_once` completes before `shutdown` does, it shuts the server down as well, and at
    /// once.
    ///
    /// It needs a tokio runtime with its time driver enabled, as `#[tokio::main]` has it.
    pub async fn serve_with_abort<H: Handler>(
        self,
        handler: H,
        shutdown: impl Future<Output = ()> + Send,
        at_once: impl Future<Output = ()> + Send,
    ) {
        serve_from(self.listener, self.options, handler, shutdown, at_once).await;
    }
}

/// Where the server gets its connections from: a [`TcpListener`], or the tests' own, which can
/// fail to accept when a test says so.
trait Listener {
    /// A connection.
    type Stream: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static;

    /// The next connection and its peer's address, as [`TcpListener::poll_accept`] has them.
    fn poll_accept(&mut self, cx: &mut Context<'_>)
    -> Poll<io::Result<(Self::Stream, SocketAddr)>>;
}

impl Listener for TcpListener {
    type Stream = TcpStream;

    fn poll_accept(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<(TcpStream, SocketAddr)>> {
        let accepted = ready!(Self::poll_accept(self, cx));
        if let Ok((stream, _)) = &accepted {
            // Each PDU goes out at once. Nothing depends on it.
            let _ = stream.set_nodelay(true);
        }
        Poll::Ready(accepted)
    }
}

/// [`Server::serve`], with the connections of `listener`.
async fn serve_from<L: Listener, H: Handler>(
    mut listener: L,
    options: ServerOptions,
    handler: H,
    shutdown: impl Future<Output = ()> + Send,
    at_once: impl Future<Output = ()> + Send,
) {
    let slots = permits(options.max_associations);
    let peers = Peers::new(options.max_associations_per_peer);
    let shared = Arc::new(Shared {
        handler,
        options,
        shutdown: Signal::new(),
        deadline: Signal::new(),
    });
    let mut tasks = Connections::new();
    let mut shutdown = pin!(shutdown);
    let mut at_once = pin!(at_once);
    // Whether `at_once` completed: it is polled no more then.
    let mut hurried = false;
    // The connections over the limit, which are read only to be rejected.
    let rejecting = permits(options.max_associations);
    let mut pause: Option<Pin<Box<Sleep>>> = None;
    let mut count: u64 = 0;
    loop {
        let accepted = poll_fn(|cx| {
            // Either future ends the serving.
            if shutdown.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            if at_once.as_mut().poll(cx).is_ready() {
                hurried = true;
                return Poll::Ready(None);
            }
            // The tasks that are done, so that they are not kept.
            let _ = tasks.poll_reap(&shared, cx);
            if let Some(sleep) = pause.as_mut() {
                if sleep.as_mut().poll(cx).is_pending() {
                    return Poll::Pending;
                }
                pause = None;
            }
            listener.poll_accept(cx).map(Some)
        })
        .await;
        let (stream, peer) = match accepted {
            None => break,
            Some(Ok(accepted)) => accepted,
            Some(Err(error)) => {
                let pauses = pauses_after(&error);
                shared.emit(&ServerEvent::AcceptFailed { error });
                if pauses {
                    pause = Some(Box::pin(tokio::time::sleep(ACCEPT_PAUSE)));
                }
                continue;
            }
        };
        count = count.saturating_add(1);
        let connection = Connection { id: count, peer };
        match Place::take(&slots, peers.as_ref(), peer.ip()) {
            Ok(place) => {
                let opened = Arc::new(AtomicBool::new(false));
                let task = serve_connection(
                    Arc::clone(&shared),
                    stream,
                    connection,
                    Arc::clone(&opened),
                    place,
                );
                tasks.spawn(connection, opened, task);
            }
            Err(reason) => {
                if let Ok(permit) = Arc::clone(&rejecting).try_acquire_owned() {
                    let opened = Arc::new(AtomicBool::new(false));
                    let task =
                        refuse_connection(Arc::clone(&shared), stream, connection, reason, permit);
                    tasks.spawn(connection, opened, task);
                } else {
                    drop(stream);
                    shared.emit(&connection.rejected(RejectReason::Overloaded));
                }
            }
        }
    }

    // The shutdown.
    drop(listener);
    shared.shutdown.raise();
    let mut deadline = pin!(tokio::time::sleep(shared.options.shutdown_deadline));
    let all_done = poll_fn(|cx| {
        if tasks.poll_reap(&shared, cx).is_ready() {
            return Poll::Ready(true);
        }
        if hurried || at_once.as_mut().poll(cx).is_ready() {
            hurried = true;
            return Poll::Ready(false);
        }
        deadline.as_mut().poll(cx).map(|()| false)
    })
    .await;
    if !all_done {
        shared.deadline.raise();
        poll_fn(|cx| tasks.poll_reap(&shared, cx)).await;
    }
}

/// How long the server pauses after a connection could not be accepted for want of its own
/// resources.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// Whether the server pauses after `error` of an accept. Not after an error of the one
/// connection, which its peer may cause at will: the next connection is accepted at once then.
/// The others, such as too many open files, are of the server's resources, which tend to last a
/// little.
fn pauses_after(error: &io::Error) -> bool {
    !matches!(
        error.kind(),
        io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::Interrupted
    )
}

/// The tasks of the connections, each with the connection it serves.
struct Connections {
    tasks: JoinSet<()>,
    running: HashMap<task::Id, Running>,
}

/// A connection whose task runs.
struct Running {
    connection: Connection,
    /// Whether its association has been [opened](ServerEvent::Opened).
    opened: Arc<AtomicBool>,
}

impl Connections {
    fn new() -> Self {
        Self {
            tasks: JoinSet::new(),
            running: HashMap::new(),
        }
    }

    fn spawn(
        &mut self,
        connection: Connection,
        opened: Arc<AtomicBool>,
        task: impl Future<Output = ()> + Send + 'static,
    ) {
        let id = self.tasks.spawn(task).id();
        self.running.insert(id, Running { connection, opened });
    }

    /// Takes the tasks that are done; ready once none is left. A task that panicked outside the
    /// handler's calls, which the server catches, has not told how its connection ended: that is
    /// told here.
    fn poll_reap<H: Handler>(&mut self, shared: &Shared<H>, cx: &mut Context<'_>) -> Poll<()> {
        loop {
            match ready!(self.tasks.poll_join_next_with_id(cx)) {
                None => return Poll::Ready(()),
                Some(Ok((id, ()))) => {
                    self.running.remove(&id);
                }
                Some(Err(error)) => {
                    let Some(running) = self.running.remove(&error.id()) else {
                        continue;
                    };
                    if !error.is_panic() {
                        continue;
                    }
                    shared.emit(&if running.opened.load(Ordering::Acquire) {
                        running.connection.ended(EndReason::Panicked)
                    } else {
                        running.connection.rejected(RejectReason::Panicked)
                    });
                }
            }
        }
    }
}

/// A pool of `count` permits.
fn permits(count: usize) -> Arc<Semaphore> {
    Arc::new(Semaphore::new(count.min(Semaphore::MAX_PERMITS)))
}

/// What a connection the server serves takes up until it ends: one of the
/// [`max_associations`](ServerOptions::max_associations), and one of its peer's
/// [`max_associations_per_peer`](ServerOptions::max_associations_per_peer) if they are limited.
struct Place {
    _permit: OwnedSemaphorePermit,
    _peer: Option<PeerPlace>,
}

/// The connections the server serves for each peer address, within
/// [`max_associations_per_peer`](ServerOptions::max_associations_per_peer).
struct Peers {
    limit: usize,
    /// The number for each address that has any.
    held: Mutex<HashMap<IpAddr, usize>>,
}

impl Place {
    /// The place of a connection from `address`: of `slots`, and of `peers` if they are limited.
    /// The peer's first, so that a connection over its peer's limit takes none of the server's.
    /// Otherwise the reason of the rejection.
    fn take(
        slots: &Arc<Semaphore>,
        peers: Option<&Arc<Peers>>,
        address: IpAddr,
    ) -> Result<Self, RejectReason> {
        let peer = match peers {
            Some(peers) => {
                Some(Peers::try_acquire(peers, address).ok_or(RejectReason::PeerLimitExceeded)?)
            }
            None => None,
        };
        let permit = Arc::clone(slots)
            .try_acquire_owned()
            .map_err(|_| RejectReason::LimitExceeded)?;
        Ok(Self {
            _permit: permit,
            _peer: peer,
        })
    }
}

impl Peers {
    /// The count of up to `limit` connections for each address; `None` for no limit.
    fn new(limit: usize) -> Option<Arc<Self>> {
        (limit > 0).then(|| {
            Arc::new(Self {
                limit,
                held: Mutex::new(HashMap::new()),
            })
        })
    }

    /// A place for a connection from `address`, unless it has as many as it may. An IPv4-mapped
    /// IPv6 address counts as the IPv4 address it maps.
    fn try_acquire(peers: &Arc<Self>, address: IpAddr) -> Option<PeerPlace> {
        let address = address.to_canonical();
        let mut held = peers.held.lock().unwrap_or_else(PoisonError::into_inner);
        let count = held.entry(address).or_insert(0);
        if *count >= peers.limit {
            return None;
        }
        *count += 1;
        Some(PeerPlace {
            peers: Arc::clone(peers),
            address,
        })
    }
}

/// One of the places of a peer address: given back when it is dropped.
struct PeerPlace {
    peers: Arc<Peers>,
    address: IpAddr,
}

impl Drop for PeerPlace {
    fn drop(&mut self) {
        // Nothing is left half done under the lock: a poisoned one is as good as any.
        let mut held = self
            .peers
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = held.get_mut(&self.address) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                held.remove(&self.address);
            }
        }
    }
}

/// What the tasks of a server share.
struct Shared<H> {
    handler: H,
    options: ServerOptions,
    /// Raised when the shutdown begins.
    shutdown: Signal,
    /// Raised at the shutdown deadline.
    deadline: Signal,
}

impl<H: Handler> Shared<H> {
    /// Tells the handler about `event`. A panic in there is the handler's own: it ends nothing.
    fn emit(&self, event: &ServerEvent) {
        let _ = catch_unwind(AssertUnwindSafe(|| self.handler.event(event)));
    }
}

/// The rejection of the server: rejected-transient by the service-provider, in its Presentation
/// related function (PS3.8 §9.3.4). It is sent once the request has been read, as the answer to
/// it (AE-8 of PS3.8 Table 9-6), which is why a connection over the limit is read at all.
const fn provider_rejection(reason: PresentationRejectReason) -> AssociateRj {
    AssociateRj {
        result: RejectResult::Transient,
        source: RejectSource::ProviderPresentation(reason),
    }
}

/// The rejection of a request whose handler panicked: rejected-transient by the service-user,
/// with no reason given (PS3.8 §9.3.4).
const PANIC_REJECTION: AssociateRj = AssociateRj {
    result: RejectResult::Transient,
    source: RejectSource::ServiceUser(UserRejectReason::NoReasonGiven),
};

/// How long the A-ABORT PDU of an association aborted at the shutdown deadline is given to go
/// out, before the connection is closed all the same.
const ABORT_GRACE: Duration = Duration::from_millis(100);

impl<H: Handler> Shared<H> {
    /// Runs `future` until the shutdown deadline: `None` if it was cut off there.
    async fn until_deadline<F: Future>(&self, future: F) -> Option<F::Output> {
        let deadline = self.deadline.subscribe();
        match race(future, deadline.requested()).await {
            Either::Left(output) => Some(output),
            Either::Right(()) => None,
        }
    }
}

/// Waits on `stream` for a request, until the shutdown deadline. `None` if there is none, which
/// has been told.
async fn receive<H: Handler, S: AsyncRead + AsyncWrite + Unpin>(
    shared: &Shared<H>,
    stream: S,
    connection: Connection,
) -> Option<Incoming<S>> {
    let received = shared
        .until_deadline(Incoming::receive(stream, &shared.options.association))
        .await;
    match received {
        Some(Ok(incoming)) => Some(incoming),
        Some(Err(error)) => {
            shared.emit(&connection.failed(error));
            None
        }
        None => {
            shared.emit(&connection.rejected(RejectReason::ShuttingDown));
            None
        }
    }
}

/// Rejects `incoming` with `rejection`, and tells it with `reason`. At the shutdown deadline the
/// connection is closed, whether the rejection is out or not.
async fn reject<H: Handler, S: AsyncRead + AsyncWrite + Unpin>(
    shared: &Shared<H>,
    incoming: Incoming<S>,
    connection: Connection,
    rejection: AssociateRj,
    reason: RejectReason,
) {
    shared.emit(
        &match shared.until_deadline(incoming.reject(rejection)).await {
            Some(Ok(())) | None => connection.rejected(reason),
            Some(Err(error)) => connection.failed(error),
        },
    );
}

/// Rejects the request on a connection over the limit of the server or of its peer, which
/// `reason` tells (PS3.8 §9.3.4).
async fn refuse_connection<H: Handler, S: AsyncRead + AsyncWrite + Unpin>(
    shared: Arc<Shared<H>>,
    stream: S,
    connection: Connection,
    reason: RejectReason,
    _permit: OwnedSemaphorePermit,
) {
    let Some(incoming) = receive(&shared, stream, connection).await else {
        return;
    };
    let rejection = provider_rejection(PresentationRejectReason::LocalLimitExceeded);
    reject(&shared, incoming, connection, rejection, reason).await;
}

/// Serves the association a peer requests on `stream`: from the request to its end.
async fn serve_connection<H: Handler, S: AsyncRead + AsyncWrite + Unpin + Send + Sync>(
    shared: Arc<Shared<H>>,
    stream: S,
    connection: Connection,
    opened: Arc<AtomicBool>,
    _place: Place,
) {
    let Some(incoming) = receive(&shared, stream, connection).await else {
        return;
    };
    let shutdown = shared.shutdown.subscribe();
    let congestion = provider_rejection(PresentationRejectReason::TemporaryCongestion);
    if shutdown.is_requested() {
        let reason = RejectReason::ShuttingDown;
        return reject(&shared, incoming, connection, congestion, reason).await;
    }
    // Sta3 has no timer (PS3.8 Table 9-10): the negotiation timeout bounds it.
    let answer = race(
        tokio::time::timeout(
            shared.options.negotiation_timeout,
            // Called in the async block, so that a panic of the call itself is caught too.
            catching(async { shared.handler.answer(&connection, incoming.request()).await }),
        ),
        shutdown.requested(),
    )
    .await;
    let accept = match answer {
        Either::Left(Ok(Ok(Answer::Accept(accept)))) => accept,
        Either::Left(Ok(Ok(Answer::Reject(rejection)))) => {
            let reason = RejectReason::Handler(rejection);
            return reject(&shared, incoming, connection, rejection, reason).await;
        }
        Either::Left(Ok(Err(Panicked))) => {
            let reason = RejectReason::Panicked;
            return reject(&shared, incoming, connection, PANIC_REJECTION, reason).await;
        }
        Either::Left(Err(_elapsed)) => {
            let reason = RejectReason::NegotiationTimeout;
            return reject(&shared, incoming, connection, congestion, reason).await;
        }
        Either::Right(()) => {
            let reason = RejectReason::ShuttingDown;
            return reject(&shared, incoming, connection, congestion, reason).await;
        }
    };
    let request = incoming.request();
    let (calling_ae_title, called_ae_title) = (request.calling_ae_title, request.called_ae_title);
    // Boxed: the acceptance is a large future, one per association.
    let accepting = Box::pin(incoming.accept(accept));
    let mut association = match shared.until_deadline(accepting).await {
        Some(Ok(association)) => association,
        Some(Err(error)) => return shared.emit(&connection.failed(error)),
        // The acceptance did not go out by the deadline: the connection is closed.
        None => return shared.emit(&connection.rejected(RejectReason::ShuttingDown)),
    };
    opened.store(true, Ordering::Release);
    shared.emit(&ServerEvent::Opened {
        connection: connection.id,
        peer: connection.peer,
        calling_ae_title,
        called_ae_title,
    });
    let reason = serve_association(&shared, &connection, &mut association, &shutdown).await;
    shared.emit(&connection.ended(reason));
}

/// Has the handler serve `association`, and ends it: how it ended.
async fn serve_association<H: Handler, S: AsyncRead + AsyncWrite + Unpin + Send>(
    shared: &Shared<H>,
    connection: &Connection,
    association: &mut Association<S>,
    shutdown: &Shutdown,
) -> EndReason {
    // The maximum duration counts from here, the establishment.
    let expired = async {
        match shared.options.max_association_duration {
            Some(duration) => tokio::time::sleep(duration).await,
            None => pending().await,
        }
    };
    let served = shared
        .until_deadline(race(
            // Called in the async block, so that a panic of the call itself is caught too.
            catching(async {
                shared
                    .handler
                    .serve(connection, association, shutdown)
                    .await;
            }),
            expired,
        ))
        .await;
    match served {
        Some(Either::Left(Ok(()))) => {
            if !association.is_over() {
                // How it ends is kept as its ending, which says more than the error.
                let released = shared.until_deadline(association.release_in_place()).await;
                if released.is_none() {
                    association.abort_at_once(ABORT_GRACE).await;
                    return EndReason::ShutDown;
                }
            }
            ending(association).await
        }
        // The handler is stopped where it waits, as at the shutdown deadline. An association
        // that a call of the handler's found ended has ended as that call found.
        Some(Either::Right(())) => {
            if association.is_over() {
                return ending(association).await;
            }
            association.abort_at_once(ABORT_GRACE).await;
            EndReason::DurationExceeded
        }
        Some(Either::Left(Err(Panicked))) => {
            // AA-1 of PS3.8 Table 9-9: the local application aborts.
            if shared
                .until_deadline(association.abort_in_place())
                .await
                .is_none()
            {
                association.abort_at_once(ABORT_GRACE).await;
            }
            EndReason::Panicked
        }
        None => {
            association.abort_at_once(ABORT_GRACE).await;
            EndReason::ShutDown
        }
    }
}

/// How `association` ended, which a call has found out.
async fn ending<S: AsyncRead + AsyncWrite + Unpin + Send>(
    association: &mut Association<S>,
) -> EndReason {
    match association.take_ending() {
        Some(Ending::ReleaseConfirmed) => EndReason::Released,
        Some(Ending::Released) => EndReason::PeerReleased,
        Some(Ending::Aborted(abort)) => EndReason::PeerAborted(abort),
        Some(Ending::Failed(error)) => EndReason::Failed(error),
        // The handler aborted it, with `abort_in_place`. If it cancelled the call, the A-ABORT
        // PDU may not be out yet: it is given its grace, and is not sent twice.
        Some(Ending::Abandoned) => {
            association.abort_at_once(ABORT_GRACE).await;
            EndReason::Aborted
        }
        // A call of the handler's that ended it was cancelled before it found out how.
        None => EndReason::Failed(crate::net::association::AssociationError::Ended),
    }
}

/// A panic caught in a future.
#[derive(Debug)]
struct Panicked;

/// Polls `future` to its end, and catches a panic in it.
async fn catching<F: Future>(future: F) -> Result<F::Output, Panicked> {
    let mut future = pin!(future);
    poll_fn(
        |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(Err(Panicked)),
        },
    )
    .await
}

/// The output of [`race`].
enum Either<A, B> {
    Left(A),
    Right(B),
}

/// Waits for whichever of `left` and `right` is done first, `left` if both are, and drops the
/// other.
async fn race<A: Future, B: Future>(left: A, right: B) -> Either<A::Output, B::Output> {
    let mut left = pin!(left);
    let mut right = pin!(right);
    poll_fn(|cx| {
        if let Poll::Ready(output) = left.as_mut().poll(cx) {
            return Poll::Ready(Either::Left(output));
        }
        right.as_mut().poll(cx).map(Either::Right)
    })
    .await
}

#[cfg(test)]
mod tests {
    use crate::core::Uid;
    use crate::dictionary::uids;
    use crate::parser::Implementation;
    use tokio::io::DuplexStream;
    use tokio::sync::{mpsc, oneshot};
    use tokio::time::Instant;

    use super::*;
    use crate::net::association::AssociationOptions;
    use crate::net::negotiation::{Acceptor, ProposedContext};

    #[test]
    fn pauses_only_for_errors_of_the_server() {
        use io::ErrorKind::{
            ConnectionAborted, ConnectionRefused, ConnectionReset, Interrupted, Other, OutOfMemory,
        };
        for kind in [
            ConnectionAborted,
            ConnectionReset,
            ConnectionRefused,
            Interrupted,
        ] {
            assert!(!pauses_after(&io::Error::from(kind)), "{kind:?}");
        }
        for kind in [OutOfMemory, Other] {
            assert!(pauses_after(&io::Error::from(kind)), "{kind:?}");
        }
        // Too many open files, as the operating system says it.
        let too_many = if cfg!(windows) { 10024 } else { 24 };
        assert!(pauses_after(&io::Error::from_raw_os_error(too_many)));
    }

    #[test]
    fn a_connection_is_made_as_given() {
        let peer = SocketAddr::from(([192, 0, 2, 1], 11112));
        let connection = Connection::new(7, peer);
        assert_eq!((connection.id, connection.peer), (7, peer));
    }

    /// Whether `shutdown` says that it is requested, within a while of the paused clock.
    async fn requested_soon(shutdown: &Shutdown) -> bool {
        tokio::time::timeout(Duration::from_hours(1), shutdown.requested())
            .await
            .is_ok()
    }

    #[tokio::test(start_paused = true)]
    async fn a_trigger_requests_its_shutdown_and_every_clone() {
        let (trigger, shutdown) = Shutdown::channel();
        let clone = shutdown.clone();
        assert!(!shutdown.is_requested());
        assert!(!requested_soon(&shutdown).await);
        trigger.trigger();
        trigger.trigger();
        for shutdown in [&shutdown, &clone, &shutdown.clone()] {
            assert!(shutdown.is_requested());
            assert!(requested_soon(shutdown).await);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_trigger_dropped_requests_its_shutdown() {
        let (trigger, shutdown) = Shutdown::channel();
        let waiting = tokio::spawn({
            let shutdown = shutdown.clone();
            async move { requested_soon(&shutdown).await }
        });
        tokio::task::yield_now().await;
        drop(trigger);
        assert!(shutdown.is_requested());
        assert!(requested_soon(&shutdown).await);
        assert!(waiting.await.expect("the task ends"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_shutdown_that_never_comes_is_never_requested() {
        let shutdown = Shutdown::never();
        assert!(!shutdown.is_requested());
        // There is no sender whose drop could pass for a request.
        assert!(!requested_soon(&shutdown).await);
        assert!(!requested_soon(&shutdown.clone()).await);
    }

    /// What [`Scripted`] accepts next.
    type Next = io::Result<(DuplexStream, SocketAddr)>;

    /// A listener that accepts what the test sends it, without a socket.
    struct Scripted {
        next: mpsc::UnboundedReceiver<Next>,
        /// When each was taken from it.
        taken: mpsc::UnboundedSender<Instant>,
    }

    impl Listener for Scripted {
        type Stream = DuplexStream;

        fn poll_accept(&mut self, cx: &mut Context<'_>) -> Poll<Next> {
            // With nothing more to come it waits, as a listener nobody connects to does.
            let Some(next) = ready!(self.next.poll_recv(cx)) else {
                return Poll::Pending;
            };
            let _ = self.taken.send(Instant::now());
            Poll::Ready(next)
        }
    }

    /// What a test is told of the server's events.
    #[derive(Debug, PartialEq, Eq)]
    enum Seen {
        AcceptFailed(io::ErrorKind),
        Opened(u64),
        PeerReleased(u64),
        Rejected(u64, RejectReason),
        DurationExceeded(u64),
        /// Any other. It is not a panic in [`Recording`], which the server would catch.
        Other(String),
    }

    /// The next of what the server tells: a test of one that tells nothing fails, and does not
    /// hang.
    async fn told(events: &mut mpsc::UnboundedReceiver<Seen>) -> Seen {
        tokio::time::timeout(Duration::from_hours(1), events.recv())
            .await
            .expect("an event in time")
            .expect("an event")
    }

    /// Accepts Verification, leaves the association at once, and tells the events.
    struct Recording {
        acceptor: Acceptor,
        events: mpsc::UnboundedSender<Seen>,
    }

    impl Handler for Recording {
        async fn answer(&self, _: &Connection, request: &AssociationRequest) -> Answer {
            self.acceptor.answer(request)
        }

        async fn serve<S>(&self, _: &Connection, association: &mut Association<S>, _: &Shutdown)
        where
            S: AsyncRead + AsyncWrite + Unpin + Send,
        {
            // Until the peer releases.
            let _ = association.receive().await;
        }

        fn event(&self, event: &ServerEvent) {
            let seen = match event {
                ServerEvent::AcceptFailed { error } => Seen::AcceptFailed(error.kind()),
                ServerEvent::Opened { connection, .. } => Seen::Opened(*connection),
                ServerEvent::Ended {
                    connection,
                    reason: EndReason::PeerReleased,
                    ..
                } => Seen::PeerReleased(*connection),
                ServerEvent::Rejected {
                    connection, reason, ..
                } => Seen::Rejected(*connection, *reason),
                ServerEvent::Ended {
                    connection,
                    reason: EndReason::DurationExceeded,
                    ..
                } => Seen::DurationExceeded(*connection),
                other => Seen::Other(format!("{other:?}")),
            };
            let _ = self.events.send(seen);
        }
    }

    fn verification() -> (Uid, Uid, Implementation) {
        (
            Uid::new(uids::VERIFICATION).unwrap(),
            Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).unwrap(),
            Implementation::new("1.2.3", "ACME_1").unwrap(),
        )
    }

    /// A server over a [`Scripted`] listener, running, and what the test holds of it.
    struct Served {
        connections: mpsc::UnboundedSender<Next>,
        taken: mpsc::UnboundedReceiver<Instant>,
        events: mpsc::UnboundedReceiver<Seen>,
        stop: oneshot::Sender<()>,
        serving: task::JoinHandle<()>,
    }

    fn served() -> Served {
        served_with(ServerOptions::new())
    }

    fn served_with(options: ServerOptions) -> Served {
        let (verification, implicit, identity) = verification();
        let (connections, next) = mpsc::unbounded_channel();
        let (taken_sender, taken) = mpsc::unbounded_channel();
        let (events_sender, events) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel::<()>();
        let listener = Scripted {
            next,
            taken: taken_sender,
        };
        let handler = Recording {
            // Requests that call another title are rejected by the handler.
            acceptor: Acceptor::new(identity)
                .with_abstract_syntax(verification, [implicit])
                .with_called_ae_titles(["SCP".parse().unwrap()]),
            events: events_sender,
        };
        let serving = tokio::spawn(serve_from(
            listener,
            options,
            handler,
            async {
                let _ = stopped.await;
            },
            pending(),
        ));
        Served {
            connections,
            taken,
            events,
            stop,
            serving,
        }
    }

    /// An error of `kind` to accept, then a connection: how long after the error the server takes
    /// the connection, which it then serves.
    async fn accepted_after(kind: io::ErrorKind) -> Duration {
        let mut served = served();
        let (client, accepted) = tokio::io::duplex(64 * 1024);
        let peer = SocketAddr::from(([192, 0, 2, 1], 11112));
        served.connections.send(Err(kind.into())).unwrap();
        served.connections.send(Ok((accepted, peer))).unwrap();

        let (verification, implicit, identity) = verification();
        let contexts = ProposedContext::numbered([(verification, [implicit])]).unwrap();
        let request = AssociationRequest::new(
            "SCP".parse().unwrap(),
            "SCU".parse().unwrap(),
            identity,
            contexts,
        );
        let options = AssociationOptions::new();
        let association = Association::request(client, request, &options)
            .await
            .expect("the later connection is served");
        association.release().await.expect("released");

        // The connection is the first: a failed accept is none.
        for seen in [
            Seen::AcceptFailed(kind),
            Seen::Opened(1),
            Seen::PeerReleased(1),
        ] {
            assert_eq!(told(&mut served.events).await, seen);
        }
        let failed = served.taken.recv().await.unwrap();
        let accepted = served.taken.recv().await.unwrap();
        served.stop.send(()).unwrap();
        served.serving.await.unwrap();
        accepted - failed
    }

    // In the tests of the accept loop there is no socket, so the paused clock moves only when the
    // server and the test both wait for it, and the times are exact.

    // Covers: REQ-NET-0006
    #[tokio::test(start_paused = true)]
    async fn after_an_error_of_one_connection_the_next_is_accepted_at_once() {
        for kind in [
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::ConnectionReset,
        ] {
            assert_eq!(accepted_after(kind).await, Duration::ZERO, "{kind:?}");
        }
    }

    // Covers: REQ-NET-0006
    #[tokio::test(start_paused = true)]
    async fn after_an_error_of_the_server_the_next_is_accepted_after_a_pause() {
        let waited = accepted_after(io::ErrorKind::OutOfMemory).await;
        // A timer of tokio may be a millisecond late.
        assert!(
            waited >= ACCEPT_PAUSE && waited < ACCEPT_PAUSE * 2,
            "{waited:?}"
        );
    }

    // Covers: REQ-NET-0006
    #[tokio::test(start_paused = true)]
    async fn a_shutdown_during_a_pause_does_not_wait_for_its_end() {
        let mut served = served();
        let (_client, accepted) = tokio::io::duplex(64);
        let peer = SocketAddr::from(([192, 0, 2, 1], 11112));
        let error = io::ErrorKind::OutOfMemory;
        served.connections.send(Err(error.into())).unwrap();
        served.connections.send(Ok((accepted, peer))).unwrap();
        assert_eq!(told(&mut served.events).await, Seen::AcceptFailed(error));

        let stopping = Instant::now();
        served.stop.send(()).unwrap();
        served.serving.await.unwrap();
        assert_eq!(stopping.elapsed(), Duration::ZERO);
        // The server was in its pause: it has not taken the connection that waits.
        assert!(served.taken.recv().await.is_some());
        assert_eq!(served.taken.recv().await, None);
    }

    impl Served {
        /// Opens a connection from `peer`, and requests an association on it.
        async fn connect(
            &self,
            peer: IpAddr,
        ) -> Result<Association<DuplexStream>, crate::net::association::AssociateError> {
            self.connect_to(peer, "SCP").await
        }

        /// Opens a connection from `peer`, and requests an association of `called` on it.
        async fn connect_to(
            &self,
            peer: IpAddr,
            called: &str,
        ) -> Result<Association<DuplexStream>, crate::net::association::AssociateError> {
            let (client, accepted) = tokio::io::duplex(64 * 1024);
            self.connections
                .send(Ok((accepted, SocketAddr::new(peer, 11112))))
                .unwrap();
            let (verification, implicit, identity) = verification();
            let contexts = ProposedContext::numbered([(verification, [implicit])]).unwrap();
            let request = AssociationRequest::new(
                called.parse().unwrap(),
                "SCU".parse().unwrap(),
                identity,
                contexts,
            );
            Association::request(client, request, &AssociationOptions::new()).await
        }
    }

    /// The rejection of a connection over a limit (PS3.8 §9.3.4).
    const LIMIT_EXCEEDED: AssociateRj =
        provider_rejection(PresentationRejectReason::LocalLimitExceeded);

    // Covers: REQ-NET-0006
    // #632: one peer address holds at most 8 associations by default, whatever its ports; a
    // ninth connection is rejected as one over the server's limit is, while another address is
    // served, and an association that ends gives its place back.
    #[tokio::test(start_paused = true)]
    async fn one_peer_holds_at_most_8_associations() {
        assert_eq!(ServerOptions::new().max_associations_per_peer, 8);
        let mut served = served();
        let one = IpAddr::from([192, 0, 2, 1]);
        let other = IpAddr::from([192, 0, 2, 2]);
        let mut held = Vec::new();
        for n in 1..=8 {
            held.push(served.connect(one).await.expect("one of the 8"));
            assert_eq!(told(&mut served.events).await, Seen::Opened(n));
        }
        // The same address as IPv4-mapped IPv6, as a server listening on both sees it.
        let mapped = IpAddr::from(std::net::Ipv4Addr::new(192, 0, 2, 1).to_ipv6_mapped());
        for (n, peer) in [(9, one), (10, mapped)] {
            let refused = served.connect(peer).await;
            assert!(
                matches!(
                    refused,
                    Err(crate::net::association::AssociateError::Rejected(rejection))
                        if rejection == LIMIT_EXCEEDED
                ),
                "{:?}",
                refused.map(|_| ())
            );
            assert_eq!(
                told(&mut served.events).await,
                Seen::Rejected(n, RejectReason::PeerLimitExceeded)
            );
        }
        let elsewhere = served.connect(other).await.expect("another address");
        assert_eq!(told(&mut served.events).await, Seen::Opened(11));

        // Released, the first gives its place back.
        held.remove(0).release().await.expect("released");
        assert_eq!(told(&mut served.events).await, Seen::PeerReleased(1));
        held.push(served.connect(one).await.expect("the freed place"));
        assert_eq!(told(&mut served.events).await, Seen::Opened(12));

        for association in held.into_iter().chain([elsewhere]) {
            association.release().await.expect("released");
        }
        served.stop.send(()).unwrap();
        served.serving.await.unwrap();
    }

    // Covers: REQ-NET-0006
    // A peer over its limit takes none of the server's places: the rejected connection does not
    // count against `max_associations`.
    #[tokio::test(start_paused = true)]
    async fn a_peer_over_its_limit_takes_no_place_of_the_server() {
        let options = ServerOptions::new()
            .with_max_associations(2)
            .with_max_associations_per_peer(1);
        let mut served = served_with(options);
        let one = IpAddr::from([192, 0, 2, 1]);
        let _first = served.connect(one).await.expect("the first");
        assert_eq!(told(&mut served.events).await, Seen::Opened(1));
        assert!(served.connect(one).await.is_err());
        assert_eq!(
            told(&mut served.events).await,
            Seen::Rejected(2, RejectReason::PeerLimitExceeded)
        );
        let _second = served
            .connect(IpAddr::from([192, 0, 2, 2]))
            .await
            .expect("the server's second place");
        assert_eq!(told(&mut served.events).await, Seen::Opened(3));
        assert!(served.connect(IpAddr::from([192, 0, 2, 3])).await.is_err());
        assert_eq!(
            told(&mut served.events).await,
            Seen::Rejected(4, RejectReason::LimitExceeded)
        );
    }

    // Covers: REQ-NET-0006
    // A connection that ends before an association is established, its request rejected by the
    // handler, gives its peer's place back: a peer that has had more such connections than its
    // limit is served all the same.
    #[tokio::test(start_paused = true)]
    async fn a_connection_rejected_by_the_handler_gives_its_place_back() {
        let mut served = served_with(ServerOptions::new().with_max_associations_per_peer(2));
        let one = IpAddr::from([192, 0, 2, 1]);
        for n in 1..=3 {
            let refused = served.connect_to(one, "ELSEWHERE").await;
            assert!(
                matches!(
                    refused,
                    Err(crate::net::association::AssociateError::Rejected(rejection))
                        if rejection.result == RejectResult::Permanent
                ),
                "{:?}",
                refused.map(|_| ())
            );
            let Seen::Rejected(connection, RejectReason::Handler(_)) =
                told(&mut served.events).await
            else {
                panic!("not rejected by the handler");
            };
            assert_eq!(connection, n);
        }
        let mut held = Vec::new();
        for n in 4..=5 {
            held.push(served.connect(one).await.expect("a place of the peer"));
            assert_eq!(told(&mut served.events).await, Seen::Opened(n));
        }
        // The limit still holds.
        assert!(served.connect(one).await.is_err());
        assert_eq!(
            told(&mut served.events).await,
            Seen::Rejected(6, RejectReason::PeerLimitExceeded)
        );
        for association in held {
            association.release().await.expect("released");
        }
        served.stop.send(()).unwrap();
        served.serving.await.unwrap();
    }

    // Covers: REQ-NET-0006
    #[tokio::test(start_paused = true)]
    async fn no_limit_per_peer_with_0() {
        let mut served = served_with(ServerOptions::new().with_max_associations_per_peer(0));
        let one = IpAddr::from([192, 0, 2, 1]);
        let mut held = Vec::new();
        for n in 1..=12 {
            held.push(served.connect(one).await.expect("no limit per peer"));
            assert_eq!(told(&mut served.events).await, Seen::Opened(n));
        }
        for association in held {
            association.release().await.expect("released");
        }
    }

    // Covers: REQ-NET-0006
    // #632: an association that lasts longer than it may is aborted, as the service-user, when
    // the time since its establishment is up, though the peer and the handler both wait on.
    #[tokio::test(start_paused = true)]
    async fn an_association_that_lasts_too_long_is_aborted() {
        let duration = Duration::from_secs(5);
        let options = ServerOptions::new().with_max_association_duration(Some(duration));
        assert_eq!(ServerOptions::new().max_association_duration, None);
        let mut served = served_with(options);
        let mut association = served
            .connect(IpAddr::from([192, 0, 2, 1]))
            .await
            .expect("accepted");
        let established = Instant::now();
        assert_eq!(told(&mut served.events).await, Seen::Opened(1));
        let received = association.receive().await;
        let waited = established.elapsed();
        assert!(
            matches!(
                received,
                Ok(crate::net::association::Received::Aborted(
                    crate::net::pdu::Abort::ServiceUser
                ))
            ),
            "{:?}",
            received.map(|_| ())
        );
        // A timer of tokio may be a millisecond late.
        assert!(
            waited >= duration && waited < duration + Duration::from_secs(1),
            "{waited:?}"
        );
        assert_eq!(told(&mut served.events).await, Seen::DurationExceeded(1));
        served.stop.send(()).unwrap();
        served.serving.await.unwrap();
    }
}
