//! One client connection: read what arrives, write it back.
//!
//! `Connection` works on any stream that implements `Read` and `Write`, not
//! only on `TcpStream`. The server uses sockets; the unit tests below use a
//! fake stream that can say "would block" or "closed" on cue.

use std::io::{self, ErrorKind, Read, Write};

use crate::sys::{EPOLLET, EPOLLIN, EPOLLOUT};

pub const BUF_SIZE: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The client may send more.
    Open,
    /// The client closed its sending side; finish echoing, then close.
    PeerClosed,
}

/// Bytes received and not yet echoed are `buf[start..end]`:
///
/// ```text
/// buf: [ already sent | waiting to be sent | free space ]
///      0            start                 end       BUF_SIZE
/// ```
pub struct Connection<S> {
    stream: S,
    buf: Box<[u8; BUF_SIZE]>,
    start: usize,
    end: usize,
    state: State,
    pub bytes_received: u64,
    pub bytes_sent: u64,
}

impl<S: Read + Write> Connection<S> {
    pub fn new(stream: S) -> Connection<S> {
        Connection {
            stream,
            buf: Box::new([0; BUF_SIZE]),
            start: 0,
            end: 0,
            state: State::Open,
            bytes_received: 0,
            bytes_sent: 0,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn stream(&self) -> &S {
        &self.stream
    }

    pub fn has_pending(&self) -> bool {
        self.start < self.end
    }

    /// The client is gone and everything it sent has been echoed.
    pub fn is_finished(&self) -> bool {
        self.state == State::PeerClosed && !self.has_pending()
    }

    /// The events to wait for: input while the client may still send,
    /// output while there is something left to send.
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

    /// Moves as much data as possible: read until the socket is empty or
    /// the buffer is full, write until the buffer is empty or the socket is
    /// full, and repeat while that makes progress. With edge-triggered
    /// epoll, stopping early would leave data that no event will report.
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

    /// Reads into the free space until the stream would block, the buffer
    /// is full, or the client closes. Returns the bytes read.
    fn fill(&mut self) -> io::Result<usize> {
        let mut total = 0;
        loop {
            if self.end == BUF_SIZE {
                if self.start == 0 {
                    break; // full: stop reading until some is sent
                }
                // Slide the unsent bytes to the front to make room.
                self.buf.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            match self.stream.read(&mut self.buf[self.end..]) {
                Ok(0) => {
                    self.state = State::PeerClosed;
                    break;
                }
                Ok(n) => {
                    self.end += n;
                    self.bytes_received += n as u64;
                    total += n;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(total)
    }

    /// Writes pending bytes until none are left or the stream would block.
    /// Returns the bytes written.
    fn flush(&mut self) -> io::Result<usize> {
        let mut total = 0;
        while self.start < self.end {
            match self.stream.write(&self.buf[self.start..self.end]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.start += n;
                    self.bytes_sent += n as u64;
                    total += n;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// What the fake stream's next read returns.
    enum Input {
        Data(Vec<u8>),
        WouldBlock,
        Interrupted,
        Eof,
        Fail,
    }

    /// A stream whose reads follow a script and whose writes accept at most
    /// `write_room` bytes before saying "would block".
    struct FakeStream {
        input: VecDeque<Input>,
        output: Vec<u8>,
        write_room: usize,
    }

    impl FakeStream {
        fn new(input: Vec<Input>, write_room: usize) -> FakeStream {
            FakeStream {
                input: input.into(),
                output: Vec::new(),
                write_room,
            }
        }
    }

    impl Read for FakeStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.input.pop_front() {
                Some(Input::Data(mut data)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    if n < data.len() {
                        // The rest stays for the next read.
                        self.input.push_front(Input::Data(data.split_off(n)));
                    }
                    Ok(n)
                }
                Some(Input::WouldBlock) | None => Err(ErrorKind::WouldBlock.into()),
                Some(Input::Interrupted) => Err(ErrorKind::Interrupted.into()),
                Some(Input::Eof) => Ok(0),
                Some(Input::Fail) => Err(ErrorKind::ConnectionReset.into()),
            }
        }
    }

    impl Write for FakeStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.write_room == 0 {
                return Err(ErrorKind::WouldBlock.into());
            }
            let n = buf.len().min(self.write_room);
            self.output.extend_from_slice(&buf[..n]);
            self.write_room -= n;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn echoes_what_arrives() {
        let stream = FakeStream::new(
            vec![Input::Data(b"hello ".to_vec()), Input::Data(b"world".to_vec())],
            usize::MAX,
        );
        let mut conn = Connection::new(stream);
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, b"hello world");
        assert_eq!(conn.state(), State::Open);
        assert!(!conn.has_pending());
        assert_eq!(conn.interest(), EPOLLIN | EPOLLET);
        assert_eq!((conn.bytes_received, conn.bytes_sent), (11, 11));
    }

    #[test]
    fn stops_when_the_socket_has_nothing_more() {
        // "Would block" ends this round; the next event's pump continues.
        // After writing, pump looks at the socket once more (writing may
        // have freed a full buffer), so it takes two would-blocks in a row
        // to end the round.
        let stream = FakeStream::new(
            vec![
                Input::Data(b"first ".to_vec()),
                Input::WouldBlock,
                Input::WouldBlock,
                Input::Data(b"second".to_vec()),
            ],
            usize::MAX,
        );
        let mut conn = Connection::new(stream);
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, b"first ");
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, b"first second");
    }

    #[test]
    fn retries_interrupted_calls() {
        let stream = FakeStream::new(vec![Input::Interrupted, Input::Data(b"abc".to_vec())], usize::MAX);
        let mut conn = Connection::new(stream);
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, b"abc");
    }

    #[test]
    fn keeps_unsent_bytes_when_the_socket_is_full() {
        let stream = FakeStream::new(vec![Input::Data(b"0123456789".to_vec())], 4);
        let mut conn = Connection::new(stream);
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, b"0123");
        assert!(conn.has_pending());
        assert_eq!(conn.interest(), EPOLLIN | EPOLLOUT | EPOLLET);

        // The socket drains (EPOLLOUT): the rest goes out.
        conn.stream.write_room = usize::MAX;
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, b"0123456789");
        assert_eq!(conn.interest(), EPOLLIN | EPOLLET);
    }

    #[test]
    fn stops_reading_when_the_buffer_is_full() {
        // More input than fits, and a socket that accepts nothing yet.
        let data = pattern(BUF_SIZE * 3);
        let stream = FakeStream::new(vec![Input::Data(data.clone())], 0);
        let mut conn = Connection::new(stream);
        conn.pump().unwrap();
        assert_eq!(conn.bytes_received, BUF_SIZE as u64); // exactly one buffer
        assert!(conn.has_pending());

        // Let it all through: everything arrives, in order.
        conn.stream.write_room = usize::MAX;
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, data);
    }

    #[test]
    fn makes_room_by_sliding_unsent_bytes_forward() {
        // The socket takes 1000 bytes at a time; the buffer must keep
        // reusing the space those bytes leave.
        let data = pattern(BUF_SIZE * 2 + 123);
        let stream = FakeStream::new(vec![Input::Data(data.clone())], 1000);
        let mut conn = Connection::new(stream);
        let mut rounds = 0;
        while conn.stream().output.len() < data.len() {
            conn.pump().unwrap();
            conn.stream.write_room = 1000;
            rounds += 1;
            assert!(rounds < 100);
        }
        assert_eq!(conn.stream().output, data);
    }

    #[test]
    fn finishes_after_the_client_closes() {
        let stream = FakeStream::new(vec![Input::Data(b"last words".to_vec()), Input::Eof], 3);
        let mut conn = Connection::new(stream);
        conn.pump().unwrap();
        assert_eq!(conn.state(), State::PeerClosed);
        assert!(!conn.is_finished()); // still has bytes to send
        assert_eq!(conn.interest(), EPOLLOUT | EPOLLET); // no more EPOLLIN

        conn.stream.write_room = usize::MAX;
        conn.pump().unwrap();
        assert_eq!(conn.stream().output, b"last words");
        assert!(conn.is_finished());
    }

    #[test]
    fn reports_socket_errors() {
        let stream = FakeStream::new(vec![Input::Data(b"x".to_vec()), Input::Fail], usize::MAX);
        let mut conn = Connection::new(stream);
        let err = conn.pump().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::ConnectionReset);
    }
}
