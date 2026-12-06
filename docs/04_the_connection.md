# Chapter 04: The Connection

`src/connection.rs` holds one client's state and the logic that moves its bytes. It is the same algorithm as `connection.c` and `pump_connection` in tcp-server-c, with one buffer instead of two.

## One buffer

```rust
pub struct Connection<S> {
    stream: S,
    buf: Box<[u8; BUF_SIZE]>,
    start: usize,
    end: usize,
    state: State,
    pub bytes_received: u64,
    pub bytes_sent: u64,
}
```

```text
buf: [ already sent | waiting to be sent | free space ]
     0            start                 end       BUF_SIZE
```

The C version reads into `read_buf`, copies to `write_buf`, and writes from there. For an echo server the copy does nothing useful, so the port reads into the free space and writes from the waiting bytes of the same buffer. When the free space at the end runs out but some bytes at the front have been sent, the waiting bytes slide to the front:

```rust
if self.end == BUF_SIZE {
    if self.start == 0 {
        break; // full: stop reading until some is sent
    }
    // Slide the unsent bytes to the front to make room.
    self.buf.copy_within(self.start..self.end, 0);
    self.end -= self.start;
    self.start = 0;
}
```

The buffer is boxed, so a `Connection` is small to move around and the 4 KiB lives on the heap, like the C version's `malloc`ed `connection_t`.

## Generic over the stream

```rust
impl<S: Read + Write> Connection<S> {
```

`Connection` does not mention `TcpStream`. It works with anything that can be read from and written to. The server uses `Connection<TcpStream>`; the unit tests use a fake stream that returns data, "would block", or end of file in whatever order a test needs (chapter 7). The compiler generates a separate copy of the code for each stream type, so the generic version costs nothing at run time compared with a `TcpStream`-only one.

## pump

```rust
pub fn pump(&mut self) -> io::Result<()> {
    loop {
        let read = if self.state == State::Open { self.fill()? } else { 0 };
        let written = self.flush()?;
        if self.has_pending() {
            return Ok(()); // the socket is full: wait for EPOLLOUT
        }
        // Writing can free a full buffer, so data may still be waiting
        // in the socket even when this round read nothing.
        if read == 0 && written == 0 {
            return Ok(());
        }
    }
}
```

`fill` reads until the socket would block, the buffer is full, or the client closes. `flush` writes until the buffer is empty or the socket would block. With edge-triggered epoll, the kernel reports new data once, so `pump` must keep going until it has moved everything it can.

The stopping rule needs care. The first draft of this port stopped as soon as a round read nothing; the flaw came to light while writing the unit test `stops_reading_when_the_buffer_is_full`. When the buffer is full, `fill` reads nothing because there is no room, even if the socket has more data waiting. `flush` then empties the buffer, and if `pump` stops there, the waiting data is never read: no new edge will report it, because it arrived long ago. So a round that wrote something goes round again, and `pump` stops only when a round neither read nor wrote anything.

## Closing politely

```rust
pub fn is_finished(&self) -> bool {
    self.state == State::PeerClosed && !self.has_pending()
}
```

When `read` returns 0, the client has shut down its sending side, but it may still be reading. The connection stops reading (`interest` drops `EPOLLIN`) and keeps writing until everything the client sent has been echoed. Only then does the server close it. The integration test `finishes_echoing_after_the_client_stops_sending` sends 300,000 bytes, shuts down its sending side, and requires every byte back before the server closes.

## What to wait for

```rust
pub fn interest(&self) -> u32 {
    let mut events = EPOLLET;
    if self.state == State::Open {
        events |= EPOLLIN;
    }
    if self.has_pending() {
        events |= EPOLLOUT;
    }
    events
}
```

`EPOLLOUT` is requested only while there is something to send. A socket is writable almost all the time, so asking for `EPOLLOUT` with nothing to write would wake the loop for no reason.
