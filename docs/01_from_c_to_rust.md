# Chapter 01: From C to Rust

This guide ports the echo server from [tcp-server-c](https://github.com/implement-from-scratch/tcp-server-c) to Rust. The design does not change: one thread, non-blocking sockets, and edge-triggered `epoll`, echoing every byte back to the client that sent it. What changes is who is responsible for what. In C, the programmer remembers to close every descriptor, free every buffer, and check every length. In Rust, the compiler checks most of that, and the places where it cannot are marked `unsafe` and kept small.

Read the C guide first, or alongside. This one assumes its chapters on sockets, TCP, and `epoll`, and concentrates on what Rust does differently.

## What maps to what

| C (tcp-server-c) | Rust (this repository) |
| :--- | :--- |
| `socket_ops.c`: `getaddrinfo`, `socket`, `bind`, `listen`, `fcntl(O_NONBLOCK)` | `std::net::TcpListener::bind`, `set_nonblocking` |
| `epoll_handler.c`: `epoll_create1`, `epoll_ctl`, `epoll_wait` | `src/sys.rs`: the same calls declared with `extern "C"`, wrapped in an `Epoll` type |
| `connection.c`: `connection_t`, read and write buffers | `src/connection.rs`: `Connection<S>`, generic over the stream |
| `server.c`: `g_connections[MAX_FDS]`, `malloc`/`free` per client | `src/server.rs`: a `HashMap` that owns every connection |
| `main.c`: `sigaction`, `SIGPIPE` ignored by hand | `src/main.rs` and `src/sys.rs`: `signal` through FFI; the Rust runtime already ignores `SIGPIPE` |
| `close(fd)` on every exit path | `Drop`: a socket closes when its owner goes away |
| `errno` and `-1` returns | `io::Result` and `io::ErrorKind` |

## No dependencies

`Cargo.toml` has an empty `[dependencies]` section. Most Rust network servers would use the `libc` crate for system calls, or a runtime such as `tokio` or `mio` for the event loop. Those are the right tools for real programs, but they hide the parts this guide is about. Instead, the few system calls the standard library does not offer are declared by hand in about a hundred lines (chapter 2). That is all `libc` does for them.

## How the code is laid out

```text
+-------------+     +----------------+     +--------------------+
| main.rs     | --> | server.rs      | --> | connection.rs      |
| args,       |     | epoll loop,    |     | buffer, fill,      |
| signals     |     | accept, close  |     | flush, pump        |
+-------------+     +----------------+     +--------------------+
                            |
                            v
                    +----------------+
                    | sys.rs         |   extern "C": epoll_*, signal
                    | Epoll, signals |
                    +----------------+
```

`lib.rs` makes the modules a library, so the integration tests and the binary share them.

## Running it

```bash
make build            # ./tcp_server (release build)
./tcp_server 8080
nc localhost 8080     # type a line; it comes back
make test             # unit tests and integration tests
make check            # rustfmt, clippy with warnings as errors, tests
```

Linux only: `epoll` is a Linux system call.
