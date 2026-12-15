# ADR 0007 — Async traits: native `async fn` with `Send` futures, boxed only inside the library

- **Status:** accepted
- **Date:** 2026-12-15
- **Issue:** #47 · **Requirement:** REQ-SVC-0006, REQ-NET-0006

## Context

An application supplies the behavior of an SCP through traits: what to do with a received
instance, how to answer a query, whether to accept an association (REQ-SVC-0006). These methods
wait for disks, databases and other peers, so they are asynchronous, and the server runs them in
tasks on tokio's multi-threaded runtime (REQ-NET-0006), which needs `Send` futures.

Rust offers two ways to write such a trait, and each lacks something:

- **Native `async fn` in traits** allocates nothing and needs no macro, but a trait with such a
  method cannot be used as `dyn Trait`, and a plain `async fn` in a trait does not promise that its
  future is `Send`. A generic caller that spawns it does not compile, and stable Rust 1.95 cannot
  state the missing bound at the call site.
- **The `async-trait` crate** rewrites the methods to return `Pin<Box<dyn Future + Send>>`. The
  trait can be used as `dyn`, but the macro is part of the public API: every implementer depends on
  it, the documentation shows the rewritten signatures, and every call allocates.

The library needs both properties in different places: implementers should write plain Rust, and a
server holds handlers of different types side by side, chosen at run time by SOP Class.

## Decision

1. **Public traits declare native asynchronous methods with the bound spelled out:**
   `fn handle(&self, request: &Request) -> impl Future<Output = Status> + Send;`. An implementer
   writes `async fn handle(&self, request: &Request) -> Status`. If its future is not `Send`, the
   compiler says so at the implementation.
2. **Handler traits require `Send + Sync + 'static`** and take `&self`: one handler serves many
   associations at once, and shares state as it sees fit.
3. **Where the library stores handlers of different types, it boxes them itself:** a private,
   `dyn`-compatible twin of the trait returns a boxed future, with a blanket implementation for
   every type that implements the public trait. The twin is not part of the API. Registering a
   handler takes `impl Handler`.
4. **No macro crate** (`async-trait`, `trait-variant`) for this in the library crates.
5. **`Send` is required everywhere.** There is no second, non-`Send` set of traits for WASM: a
   browser cannot open a TCP connection, so `dcmkit-net` and `dcmkit-services` are not WASM crates.
   The crates the browser tools use have no asynchronous traits.
6. **Only what waits is asynchronous.** The protocol parts of `dcmkit-net` (PDUs, negotiation,
   state machine, DIMSE codec, fragmentation) are synchronous and do no I/O, and a policy that only
   computes is an ordinary method.

## Consequences

- A handler is a type with an `async fn`; no attribute, no extra dependency.
- A call through the registry allocates one future per operation. That is one allocation per DIMSE
  message with its network round trip. The data set's fragments don't pass through boxed calls of
  their own unless a trait is designed that way, which its issue must then weigh.
- Each public handler trait has a private twin to keep in step, a few lines per method.
- An application that wants its own `dyn` collection of handlers writes such an adapter itself. If
  that turns out to be common, the library can offer one later without breaking anything.
- Default methods of these traits are written as `fn … -> impl Future + Send { async move { … } }`
  or equivalent, as the bound must hold for them too.
- When Rust can use such traits as `dyn` directly, the twins go away without an API change.

The pattern was checked with Rust 1.95 before this record was accepted: two handlers of different
types in one registry, written with `async fn`, run through a `Send` future; a handler that holds
an `Rc` across an `.await` is refused at its implementation with "future cannot be sent between
threads safely".

## Alternatives rejected

- **`async-trait` for the public traits:** least code for us, but it puts a macro and a boxed
  signature into an API meant to be stable at 1.0, where removing them would be a break.
- **Generic handlers only, no `dyn`:** no allocation at all, but the server's type would grow with
  every registered handler, and handlers could not be chosen at run time.
- **Plain `async fn` in the public traits:** the shortest signature, but nothing promises `Send`,
  so the server could not spawn the future.
- **`trait-variant`:** generates the `Send` version from a plain one. It adds a dependency to save
  writing out one bound, and solves nothing for `dyn`.
