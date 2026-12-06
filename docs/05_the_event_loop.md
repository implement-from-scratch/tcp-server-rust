# Chapter 05: The Event Loop

`src/server.rs` is the C version's `server.c`: accept clients, wait for events, pump the connections that have them, and close the ones that are done. The interesting difference is who owns the connections.

## Ownership instead of a descriptor table

The C version keeps `connection_t *g_connections[MAX_FDS]`, indexed by descriptor, with `malloc` on accept and `free` on close. Forgetting the `free` leaks memory; forgetting to set the slot to `NULL` leaves a dangling pointer that a later descriptor with the same number would reuse.

The port keeps a map:

```rust
let mut connections: HashMap<RawFd, Connection<TcpStream>> = HashMap::new();
```

The map owns each `Connection`, which owns its `TcpStream`, which owns the socket. Closing a client is removing it from the map:

```rust
if close {
    let _ = epoll.delete(fd);
    connections.remove(&fd); // drops the Connection: closes the socket
}
```

`remove` returns the connection, which is dropped at the end of the statement: its buffer is freed and its socket closed. There is no separate step to forget. At shutdown, when `run` returns, the map itself is dropped and every remaining client is closed; the integration test checks that an idle client sees its connection close when the server stops.

The descriptor number is safe to use as the key because the map's entry is what keeps the descriptor open. A number cannot be reused by a new connection while the old connection is still in the map.

## Tokens

epoll returns a 64-bit token with each event. Clients use their descriptor number as the token; the listening socket uses `u64::MAX`, which no descriptor can be:

```rust
const LISTENER: u64 = u64::MAX;
```

## The loop

```rust
while sys::running() {
    // Wake at least once a second to notice a stop signal that arrived
    // just before epoll_wait started.
    let n = match epoll.wait(&mut events, 1000) {
        Ok(n) => n,
        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
        Err(e) => return Err(e),
    };
    for event in &events[..n] {
        // Copy the fields out: references into a packed struct are not
        // allowed, because they might be misaligned.
        let (token, flags) = (event.data, event.events);
        if token == LISTENER {
            accept_all(&listener, &epoll, &mut connections);
        } else {
            handle_client(&epoll, &mut connections, token as RawFd, flags);
        }
    }
}
```

`events` is a fixed array of 128 `EpollEvent`s on the stack, reused for every wait, and `&events[..n]` is exactly the part the kernel filled. The fields are copied out of each event rather than borrowed, because `EpollEvent` is packed on x86-64 and Rust does not allow references to packed fields (chapter 2).

## Handling a client

```rust
let close = if flags & EPOLLERR != 0 {
    true
} else {
    match conn.pump() {
        Err(_) => true,
        // Everything the client sent has been echoed, and it will send
        // no more.
        Ok(()) if conn.is_finished() => true,
        // Both directions are shut: what is left can never be delivered.
        Ok(()) if flags & EPOLLHUP != 0 && conn.state() == State::PeerClosed => true,
        Ok(()) => epoll.modify(fd, conn.interest(), fd as u64).is_err(),
    }
};
```

The decisions are the C version's, written as one `match`:

- A socket error, or an I/O error while pumping: close.
- The client finished sending and everything has been echoed: close.
- Both directions are gone (`EPOLLHUP`) and the client sent its end: what is left can never be delivered, so close.
- Otherwise, tell epoll what to wait for next: input while the client may send, output while there is something to send.

Calling `epoll.modify` after every event also re-arms the edge-triggered registration. If data is already waiting when `modify` runs, the kernel reports it right away, which is a second line of defense against a missed edge.

## The borrow checker at work

`handle_client` takes `conn` as a mutable borrow from the map with `get_mut`, and the closing code needs to remove from the same map. Rust will not allow `connections.remove(&fd)` while `conn` still borrows from `connections`. The code computes a `close` flag first, which ends the borrow, and removes afterwards. In C, freeing a connection while still holding a pointer to it compiles and fails later; here it does not compile.
