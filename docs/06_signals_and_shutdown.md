# Chapter 06: Signals and Shutdown

Pressing Ctrl-C sends `SIGINT`. By default it kills the process at once. The server should instead finish its current loop iteration, close every connection, print `Server shutting down...`, and exit with status 0.

## A handler through FFI

The standard library has no signal API, so `sys.rs` declares the C library's `signal` function:

```rust
fn signal(signum: c_int, handler: usize) -> usize;
```

A handler address is passed as an integer, which is how the C function's `sighandler_t` looks at the machine level. The return value is the previous handler, or `SIG_ERR` (all bits set) on failure.

```rust
static RUNNING: AtomicBool = AtomicBool::new(true);

extern "C" fn on_stop_signal(_signum: c_int) {
    // Storing to an atomic is async-signal-safe; almost nothing else is.
    RUNNING.store(false, Ordering::SeqCst);
}
```

A signal handler can interrupt the program between any two instructions, including in the middle of `malloc` or of printing. So a handler may only do things that are **async-signal-safe**: no allocation, no locks, no I/O through `println!`. Storing to an atomic is safe. It is the Rust equivalent of the C version's `volatile sig_atomic_t g_server_running`, and the event loop checks it with `sys::running()` on each iteration.

The C version uses `sigaction`, which gives full control over flags. Declaring `struct sigaction` by hand means matching another layout that differs between architectures, so the port uses the simpler `signal`. With glibc, `signal` installs the handler with BSD semantics: it stays installed after each signal, and some interrupted system calls restart automatically. `epoll_wait` is never restarted, whatever the flags: a signal makes it return `EINTR`, which the loop turns into another check of `running()`.

## The race, and the timeout

There is a small window: if the signal arrives after the loop checks `running()` but before `epoll_wait` starts, `epoll_wait` will sleep until some other event arrives, which might be never on an idle server. The C version has the same window. The port bounds it by waking at least once a second:

```rust
let n = match epoll.wait(&mut events, 1000) {
```

The proper fixes are to make the signal itself an event: `signalfd` turns signals into a readable descriptor that can be added to epoll, and the "self-pipe trick" has the handler write a byte to a pipe that epoll watches. Either removes the timeout, at the cost of more FFI.

## SIGPIPE

Writing to a socket whose peer has closed raises `SIGPIPE`, which kills the process by default. The C version ignores it by hand in `main.c`. A Rust program does not need to: the standard library's startup code sets `SIGPIPE` to ignored before `main` runs, so the write returns an error (`ErrorKind::BrokenPipe`) instead, and `pump` returns it and the connection is closed.

## Shutting down

When `running()` turns false, the loop exits, `run` prints its last line, and returns. Then everything is dropped in reverse order of creation: the connection map (closing every client), the epoll instance (closing its descriptor), and the listener. `main` turns `Ok(())` into exit status 0.

The integration test `shuts_down_cleanly_on_sigint` sends `SIGINT` with `kill -INT`, then checks the exit status, that the last line printed was `Server shutting down...`, and that an idle client's connection was closed.
