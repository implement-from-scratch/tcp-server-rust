//! The event loop: one thread, non-blocking sockets, edge-triggered epoll.

use std::collections::HashMap;
use std::io::{self, ErrorKind, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::io::{AsRawFd, RawFd};

use crate::connection::{Connection, State};
use crate::sys::{self, Epoll, EpollEvent, EPOLLERR, EPOLLET, EPOLLHUP, EPOLLIN};

const MAX_EVENTS: usize = 128;
/// The listening socket's token. Client tokens are their descriptors,
/// which are never this large.
const LISTENER: u64 = u64::MAX;

/// Serves clients on `port` until SIGINT or SIGTERM. Every connection is
/// owned by the map; removing it from the map drops it, which closes the
/// socket.
pub fn run(port: u16) -> io::Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    listener.set_nonblocking(true)?;
    let epoll = Epoll::new()?;
    epoll.add(listener.as_raw_fd(), EPOLLIN | EPOLLET, LISTENER)?;

    let mut connections: HashMap<RawFd, Connection<TcpStream>> = HashMap::new();
    let mut events = [EpollEvent::zeroed(); MAX_EVENTS];

    println!("Server listening on port {port}");
    io::stdout().flush()?;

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

    println!("Server shutting down...");
    Ok(())
}

fn accept_all(listener: &TcpListener, epoll: &Epoll, connections: &mut HashMap<RawFd, Connection<TcpStream>>) {
    loop {
        match listener.accept() {
            Ok((stream, _addr)) => {
                if stream.set_nonblocking(true).is_err() {
                    continue; // dropping `stream` closes it
                }
                let fd = stream.as_raw_fd();
                if epoll.add(fd, EPOLLIN | EPOLLET, fd as u64).is_err() {
                    continue;
                }
                connections.insert(fd, Connection::new(stream));
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                eprintln!("accept: {e}");
                return;
            }
        }
    }
}

fn handle_client(epoll: &Epoll, connections: &mut HashMap<RawFd, Connection<TcpStream>>, fd: RawFd, flags: u32) {
    let Some(conn) = connections.get_mut(&fd) else {
        return;
    };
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
    if close {
        let _ = epoll.delete(fd);
        connections.remove(&fd); // drops the Connection: closes the socket
    }
}
