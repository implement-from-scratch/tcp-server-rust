# tcp-server-rust Documentation

This guide ports the echo server from [tcp-server-c](https://github.com/implement-from-scratch/tcp-server-c) to Rust, with no dependencies. Read the C guide's chapters on sockets, TCP, and epoll first; these chapters cover what Rust changes.

## Part 1: Foundations

1. [From C to Rust](./01_from_c_to_rust.md): what maps to what, and why there are no crates.
2. [Talking to the Kernel](./02_talking_to_the_kernel.md): `extern "C"`, the packed `epoll_event`, and safe wrappers (`src/sys.rs`).
3. [Sockets with std](./03_sockets_with_std.md): `TcpListener`, non-blocking I/O as an error kind, ownership of descriptors.

## Part 2: The Server

4. [The Connection](./04_the_connection.md): one buffer, a generic stream, and when to stop pumping (`src/connection.rs`).
5. [The Event Loop](./05_the_event_loop.md): a map that owns every connection, tokens, and closing by dropping (`src/server.rs`).
6. [Signals and Shutdown](./06_signals_and_shutdown.md): a signal handler through FFI, async-signal-safety, and SIGPIPE (`src/sys.rs`, `src/main.rs`).

## Part 3: Proving It Works

7. [Testing](./07_testing.md): unit tests with a scripted fake stream, and integration tests against the real binary (`src/connection.rs`, `tests/echo.rs`).
