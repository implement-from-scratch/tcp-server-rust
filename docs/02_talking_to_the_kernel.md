# Chapter 02: Talking to the Kernel

The standard library wraps sockets, files, and threads, but not `epoll`, which is Linux-specific. Rust can call any C function directly, given its signature. `src/sys.rs` does that for four functions.

## Declaring C functions

```rust
extern "C" {
    fn epoll_create1(flags: c_int) -> c_int;
    fn epoll_ctl(epfd: c_int, op: c_int, fd: c_int, event: *mut EpollEvent) -> c_int;
    fn epoll_wait(epfd: c_int, events: *mut EpollEvent, maxevents: c_int, timeout: c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn signal(signum: c_int, handler: usize) -> usize;
}
```

`extern "C"` says these follow the C calling convention, and the linker finds them in the C library that every Rust program on Linux already links. The declarations are a promise from the programmer: the compiler cannot check them against the real C headers. A wrong type here is undefined behavior, which is why every call through them is `unsafe`.

The constants (`EPOLLIN = 0x001`, `EPOLL_CTL_ADD = 1`, ...) are copied from `<sys/epoll.h>`. They are part of the Linux ABI and never change.

## A struct that must match the kernel's

`epoll_wait` fills an array of `struct epoll_event`. Rust's version must have exactly the same layout, or the program and the kernel will disagree about where each event starts:

```rust
#[cfg_attr(target_arch = "x86_64", repr(C, packed))]
#[cfg_attr(not(target_arch = "x86_64"), repr(C))]
#[derive(Clone, Copy)]
pub struct EpollEvent {
    pub events: u32,
    pub data: u64,
}
```

`repr(C)` lays the fields out as C would. The surprise is `packed` on x86-64. With normal C layout, `data` (8 bytes) would be aligned to 8, leaving 4 bytes of padding after `events`, for 16 bytes in all. But the Linux headers declare the struct with `__attribute__((packed))` on x86-64, for compatibility with 32-bit code, so it is 12 bytes with `data` at offset 4. Other architectures use the natural 16-byte layout. In C the header takes care of this. Declaring it by hand means knowing it, and getting it wrong would corrupt every event after the first.

Packed fields may be misaligned, so Rust forbids taking a reference to one. The event loop copies the fields out instead (chapter 5).

## Safe wrappers

The rest of the program never calls the C functions. It uses a type that owns the epoll descriptor:

```rust
pub struct Epoll {
    fd: RawFd,
}

impl Epoll {
    pub fn new() -> io::Result<Epoll> {
        // SAFETY: epoll_create1 takes no pointers.
        let fd = unsafe { epoll_create1(EPOLL_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Epoll { fd })
    }
    ...
}

impl Drop for Epoll {
    fn drop(&mut self) {
        // SAFETY: we own the descriptor and close it exactly once.
        unsafe {
            close(self.fd);
        }
    }
}
```

Three things carry the C conventions over into Rust's:

- **Errors.** A C system call returns -1 and sets `errno`. `io::Error::last_os_error()` reads `errno` and turns it into an `io::Error`, so callers get `io::Result` like any standard library function, and `?` works.
- **Ownership.** `Epoll` owns its descriptor. `Drop` closes it when the value goes out of scope, on every path, including an early `return` or `?`. The C version has to close it by hand on each error path in `server_run`.
- **SAFETY comments.** Each `unsafe` block says why it is sound. `epoll_wait` writes up to `maxevents` events into the buffer, so the wrapper passes the slice's own length, and a caller cannot ask for more events than it has room for:

```rust
pub fn wait(&self, events: &mut [EpollEvent], timeout_ms: i32) -> io::Result<usize> {
    let max = c_int::try_from(events.len()).unwrap_or(c_int::MAX);
    // SAFETY: the kernel writes at most `max` events, and `events` has
    // room for that many.
    let n = unsafe { epoll_wait(self.fd, events.as_mut_ptr(), max, timeout_ms) };
    ...
}
```

All the `unsafe` code in the program is in this one file: five small blocks. Everything outside `sys.rs` is checked by the compiler.

## EPOLL_CLOEXEC

`epoll_create1(EPOLL_CLOEXEC)` makes the descriptor close automatically if the process ever runs another program with `exec`. The standard library opens all of its sockets with the same flag, so this keeps the hand-written part consistent with it.
