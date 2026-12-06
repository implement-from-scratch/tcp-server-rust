# TCP Echo Server in Rust

The echo server from [tcp-server-c](https://github.com/implement-from-scratch/tcp-server-c), ported to Rust with no dependencies: one thread, non-blocking `std::net` sockets, and edge-triggered `epoll` called through hand-written FFI. Connections are owned by a map, so closing one is dropping it. It is an educational implementation, not meant for production use.

## Architecture Overview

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

- **`src/sys.rs`**: `epoll_create1`, `epoll_ctl`, `epoll_wait`, `close`, and `signal`, declared with `extern "C"`; the packed `epoll_event` layout; an `Epoll` type that closes its descriptor on drop. All of the program's `unsafe` code is here.
- **`src/connection.rs`**: `Connection<S: Read + Write>`, one 4 KiB buffer per client, and `pump`, which reads and writes until neither makes progress. Unit tests drive it with a scripted fake stream.
- **`src/server.rs`**: the event loop; a `HashMap<RawFd, Connection<TcpStream>>` owns every client.
- **`src/main.rs`**: the port argument, the stop-signal handler, the exit code.

## Memory Layout

```text
server::run (stack)
+------------------------------+
| listener: TcpListener        | --> listening socket (fd)
| epoll: Epoll { fd }          | --> epoll instance (closed on drop)
| events: [EpollEvent; 128]    |     12 bytes each on x86-64 (packed):
|                              |     | events u32 | data u64 (token) |
| connections: HashMap ------------+
+------------------------------+   |
                                   v
        key: RawFd    value: Connection<TcpStream>
        +------+      +--------------------------------------+
        |  5   | ---> | stream: TcpStream (owns fd 5)        |
        |  6   |      | buf: Box<[u8; 4096]> ---------------------> heap:
        | ...  |      | start, end                           |     [ sent | waiting | free ]
        +------+      | state: Open | PeerClosed             |     0   start      end   4096
                      | bytes_received, bytes_sent           |
                      +--------------------------------------+
```

Removing an entry drops the `Connection`: the buffer is freed and the socket closed. When `run` returns, the map, the epoll instance, and the listener are dropped in turn, closing every descriptor.

## How it Works

1. **Listen**: `TcpListener::bind`, made non-blocking, registered with epoll under a reserved token.
2. **Accept**: accept until "would block"; each stream is made non-blocking, registered edge-triggered with its descriptor as the token, and stored in the map.
3. **Pump**: on an event, read until the socket is empty or the buffer full, write until the buffer is empty or the socket full, and repeat while either moved bytes.
4. **Re-arm**: ask epoll for input while the client may send, and output while bytes are waiting.
5. **Close**: on an error, or once the client has closed its side and every byte is echoed, remove the connection from the map.
6. **Stop**: SIGINT or SIGTERM sets an atomic flag; the loop (which wakes at least once a second) exits and everything is dropped.

## Building and Testing

Linux only (`epoll`). Requires a stable Rust toolchain.

```bash
make build                 # ./tcp_server (release)
./tcp_server 8080          # then: nc localhost 8080
make test                  # unit tests and integration tests
make integration-test      # only the tests against the real binary
make check                 # rustfmt, clippy (warnings are errors), tests
make docker-check          # make check inside the Dockerfile's image
```

## Documentation

The guide in [docs/](docs/README.md) explains the port chapter by chapter:

1. [From C to Rust](docs/01_from_c_to_rust.md)
2. [Talking to the Kernel](docs/02_talking_to_the_kernel.md)
3. [Sockets with std](docs/03_sockets_with_std.md)
4. [The Connection](docs/04_the_connection.md)
5. [The Event Loop](docs/05_the_event_loop.md)
6. [Signals and Shutdown](docs/06_signals_and_shutdown.md)
7. [Testing](docs/07_testing.md)

## Limitations

Echo only, IPv4 only, one thread. A stop signal that arrives just before `epoll_wait` is noticed within a second rather than at once (chapter 6 describes `signalfd` and the self-pipe trick).

## License

MIT. See [LICENSE](LICENSE).
