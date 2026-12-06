# Chapter 03: Sockets with std

For sockets themselves, no FFI is needed. `std::net` wraps the same system calls the C version makes by hand.

## The listening socket

```rust
let listener = TcpListener::bind(("0.0.0.0", port))?;
listener.set_nonblocking(true)?;
```

These two lines replace most of `socket_ops.c`:

| C | What `std` does |
| :--- | :--- |
| `getaddrinfo` with `AI_PASSIVE` | turns `("0.0.0.0", port)` into a socket address (a literal address needs no lookup) |
| `socket(AF_INET, SOCK_STREAM, 0)` | creates the socket, with close-on-exec set |
| `setsockopt(SO_REUSEADDR)` | sets it on Unix, so a restarted server can bind at once |
| `bind`, `listen(fd, backlog)` | binds, and listens with a backlog the standard library chooses |
| `fcntl(F_SETFL, O_NONBLOCK)` | `set_nonblocking(true)` |

One difference: the C version passes `AF_UNSPEC` and may end up listening on IPv6. This port binds the IPv4 wildcard `0.0.0.0` explicitly, which keeps the behavior the same on every machine. Binding `"[::]"` instead would accept IPv6 clients (and, on most Linux systems, IPv4 ones too).

## Non-blocking I/O as an error kind

In C, a non-blocking `read` with nothing to read returns -1 with `errno` set to `EAGAIN` or `EWOULDBLOCK`. In Rust, it returns `Err` with kind `ErrorKind::WouldBlock`:

```rust
match self.stream.read(&mut self.buf[self.end..]) {
    Ok(0) => { ...the client closed its side... }
    Ok(n) => { ...n bytes arrived... }
    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
    Err(e) => return Err(e),
}
```

The cases are the same as in C, but the compiler makes the code handle all of them: a `match` that left one out would not compile. `EINTR` becomes `ErrorKind::Interrupted`, and `EAGAIN` and `EWOULDBLOCK` both become `WouldBlock`, so the C version's double check disappears.

The buffer slice also carries its own length. `read(&mut self.buf[self.end..])` cannot write past the end of the buffer, because the slice ends where the buffer does. The C version computes `CONN_BUF_SIZE - conn->read_len` and must get it right.

## Accepting

```rust
match listener.accept() {
    Ok((stream, _addr)) => {
        if stream.set_nonblocking(true).is_err() {
            continue; // dropping `stream` closes it
        }
        ...
    }
    Err(e) if e.kind() == ErrorKind::WouldBlock => return,
    ...
}
```

`accept` returns a `TcpStream`, which owns the client's descriptor. If anything goes wrong before the stream is stored, `continue` drops it, and dropping a `TcpStream` closes its socket. The C version has a `close(conn_fd)` on each of four error paths; here there is none to forget.

## Getting at the descriptor

`epoll` deals in raw descriptors, so the server asks each socket for its number:

```rust
let fd = stream.as_raw_fd();
if epoll.add(fd, EPOLLIN | EPOLLET, fd as u64).is_err() {
    continue;
}
```

`as_raw_fd` (from the `AsRawFd` trait) only lends the number; the `TcpStream` still owns the socket. Registering the number with epoll does not transfer ownership either, which is why the server must keep the stream alive in its map for as long as the descriptor is registered (chapter 5).
