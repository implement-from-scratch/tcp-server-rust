//! Integration tests: start the real server binary and talk to it over TCP.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

struct Server {
    child: Child,
    port: u16,
    output: mpsc::Receiver<String>,
}

impl Server {
    /// Starts the server on a free port and waits until it is listening.
    fn start() -> Server {
        // Ask the kernel for a free port, then release it for the server.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut child = Command::new(env!("CARGO_BIN_EXE_tcp_server"))
            .arg(port.to_string())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start tcp_server");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let first = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("server printed nothing");
        assert_eq!(first, format!("Server listening on port {port}"));
        Server {
            child,
            port,
            output: rx,
        }
    }

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        stream
    }

    /// Sends SIGINT and returns the exit status success and remaining output.
    fn stop(mut self) -> (bool, Vec<String>) {
        let status = Command::new("kill")
            .args(["-INT", &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        let exit = self.child.wait().unwrap();
        // The reader thread ends at end of file, which closes the channel.
        let rest: Vec<String> = self.output.iter().collect();
        (exit.success(), rest)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// Sends `data` from one thread while reading the echo on this one, so
/// neither side's buffers can fill up and stall the other.
fn echo_round_trip(stream: TcpStream, data: Vec<u8>) -> Vec<u8> {
    let mut writer = stream.try_clone().unwrap();
    let expected_len = data.len();
    let sender = thread::spawn(move || writer.write_all(&data).unwrap());
    let mut reader = stream;
    let mut received = vec![0; expected_len];
    reader.read_exact(&mut received).unwrap();
    sender.join().unwrap();
    received
}

#[test]
fn echoes_a_message() {
    let server = Server::start();
    let mut stream = server.connect();
    stream.write_all(b"hello, server\n").unwrap();
    let mut reply = [0; 14];
    stream.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"hello, server\n");
}

#[test]
fn echoes_eight_megabytes_in_order() {
    let server = Server::start();
    let data = pattern(8 << 20, 7);
    let received = echo_round_trip(server.connect(), data.clone());
    assert!(received == data, "the echo differs from what was sent");
}

#[test]
fn serves_many_clients_at_once() {
    let server = Server::start();
    let handles: Vec<_> = (0..20u8)
        .map(|i| {
            let stream = server.connect();
            thread::spawn(move || {
                let data = pattern(100_000, i);
                assert!(
                    echo_round_trip(stream, data.clone()) == data,
                    "client {i} got a wrong echo"
                );
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
}

#[test]
fn waits_for_a_slow_reader() {
    // Send far more than the socket buffers hold, without reading. The
    // server must stop, wait for EPOLLOUT, and resume, losing nothing.
    let server = Server::start();
    let stream = server.connect();
    let data = pattern(4 << 20, 3);
    let mut writer = stream.try_clone().unwrap();
    let to_send = data.clone();
    let sender = thread::spawn(move || writer.write_all(&to_send).unwrap());
    thread::sleep(Duration::from_millis(500));
    let mut reader = stream;
    let mut received = vec![0; data.len()];
    reader.read_exact(&mut received).unwrap();
    sender.join().unwrap();
    assert!(received == data);
}

#[test]
fn finishes_echoing_after_the_client_stops_sending() {
    // Half-close: the client shuts its sending side; the server must still
    // send back everything, then close.
    let server = Server::start();
    let mut stream = server.connect();
    let data = pattern(300_000, 9);
    let mut writer = stream.try_clone().unwrap();
    let to_send = data.clone();
    let sender = thread::spawn(move || {
        writer.write_all(&to_send).unwrap();
        writer.shutdown(Shutdown::Write).unwrap();
    });
    let mut received = Vec::new();
    stream.read_to_end(&mut received).unwrap(); // ends when the server closes
    sender.join().unwrap();
    assert!(received == data);
}

#[test]
fn shuts_down_cleanly_on_sigint() {
    let server = Server::start();
    let mut idle = server.connect(); // an open connection must not block shutdown
    idle.write_all(b"x").unwrap();
    let mut one = [0; 1];
    idle.read_exact(&mut one).unwrap();
    let (success, output) = server.stop();
    assert!(success, "the server did not exit with status 0");
    assert_eq!(output, vec!["Server shutting down...".to_string()]);
    // The server closed the idle connection when it exited.
    let mut rest = Vec::new();
    assert_eq!(idle.read_to_end(&mut rest).unwrap(), 0);
}

#[test]
fn rejects_a_bad_port() {
    let out = Command::new(env!("CARGO_BIN_EXE_tcp_server"))
        .arg("http")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid port: http"));
}
