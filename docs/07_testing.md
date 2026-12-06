# Chapter 07: Testing

```bash
make test               # cargo test: unit tests and integration tests
make integration-test   # only tests/echo.rs
make lint               # clippy, every warning an error
make fmt-check          # rustfmt
```

CI runs the tests in debug and release builds, clippy and rustfmt, CodeQL, and `make check` inside the repository's Docker image.

## Unit tests with a fake stream

Because `Connection` is generic over `Read + Write`, its tests do not need sockets. The fake stream in `src/connection.rs` follows a script:

```rust
enum Input {
    Data(Vec<u8>),
    WouldBlock,
    Interrupted,
    Eof,
    Fail,
}

...
struct FakeStream {
    input: VecDeque<Input>,
    output: Vec<u8>,
    write_room: usize,
}
```

Each read takes the next step of the script, and writes are accepted until `write_room` runs out, after which they report "would block". A test can then create exactly the situation it wants, which real sockets make hard to arrange on purpose:

| Test | Situation |
| :--- | :--- |
| `echoes_what_arrives` | two reads, then nothing more |
| `stops_when_the_socket_has_nothing_more` | "would block" in the middle: the round ends, the next pump continues |
| `retries_interrupted_calls` | a read interrupted by a signal |
| `keeps_unsent_bytes_when_the_socket_is_full` | the socket takes only 4 bytes; the rest waits for `EPOLLOUT` |
| `stops_reading_when_the_buffer_is_full` | 12 KiB arrive while the socket accepts nothing: exactly one buffer is read |
| `makes_room_by_sliding_unsent_bytes_forward` | the socket takes 1,000 bytes at a time; the buffer reuses freed space |
| `finishes_after_the_client_closes` | end of file with bytes still to send |
| `reports_socket_errors` | a connection reset |

The unit tests live in the same file as the code, in a `#[cfg(test)]` module that is compiled only for `cargo test`, so they can reach private fields such as `write_room` on the stream inside the connection.

## Integration tests against the real binary

`tests/echo.rs` starts the compiled server as a child process. Cargo builds the binary before running integration tests and tells the tests where it is:

```rust
let mut child = Command::new(env!("CARGO_BIN_EXE_tcp_server"))
```

Each test starts its own server on its own port, so the tests can run in parallel. The port comes from the kernel: bind to port 0, read which port was assigned, close it, and pass that number to the server. A thread reads the server's output into a channel, and the test waits for the `Server listening` line before connecting.

| Test | What it checks |
| :--- | :--- |
| `echoes_a_message` | the basic round trip |
| `echoes_eight_megabytes_in_order` | a large transfer, written and read at the same time |
| `serves_many_clients_at_once` | 20 clients, each 100,000 bytes, on 20 threads |
| `waits_for_a_slow_reader` | 4 MiB sent before the client reads anything: the server must stop and resume |
| `finishes_echoing_after_the_client_stops_sending` | half-close: everything comes back, then the server closes |
| `shuts_down_cleanly_on_sigint` | exit status, last line, idle client closed |
| `rejects_a_bad_port` | exit status 2 and a message for `tcp_server http` |

Every transfer test compares the bytes received with the bytes sent, using a pattern that differs per client, so a byte delivered to the wrong client or out of order fails the test.

## What the compiler checks instead

Some C tests have no Rust counterpart because the bug they would catch cannot be written. There is no test that a buffer index stays in range (slices check it), that a closed socket is not used again (ownership forbids it), or that every error path closes its descriptor (`Drop` does). The C version runs under valgrind and AddressSanitizer to catch those; the port relies on the compiler for everything outside the five `unsafe` blocks in `sys.rs`.
