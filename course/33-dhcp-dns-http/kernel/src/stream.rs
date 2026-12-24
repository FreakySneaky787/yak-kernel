//! Stream sockets for programs (chapter 32): TCP over the system calls `socket`, `bind`, `listen`, `accept`, `connect`, `shutdown`, and
//! the `read` and `write` that already exist.
//!
//! A TCP socket is a file descriptor like a UDP socket (chapter 31) or a pipe end (chapter 27): a small number in the program's own
//! table that leads to a `TcpSocket`, which holds the number of the socket in the stack's table (`tcp::TcpTable`). The connection - the
//! numbers, the two buffers, the timer - is *there*, not here, because the stack goes on with it whether a program is waiting or not
//! (the thread of the network, `net::start_worker`, looks at the card and the timers every few milliseconds). `dup` makes a second
//! descriptor for the same socket; the last one that is closed - or ends with its program - closes the socket.
//!
//! What the calls do:
//! - `socket(1)`: a stream socket (1 is Linux's `SOCK_STREAM`) - its descriptor
//! - `bind(fd, port)`: the socket gets that port (0: the next free one); the port, or `EADDRINUSE`
//! - `listen(fd, backlog)`: the socket takes connections - `backlog` of them (at most 8) may wait for `accept`
//! - `accept(fd, from)`: waits for a connection and returns a descriptor for it; if `from` is not 0, 8 bytes there get the address and port of the
//!   other side (as in chapter 31: `pack`)
//! - `connect(fd, address)`: the handshake, as long as it takes - the call comes back when the connection is made, or when it is
//!   not: `ECONNREFUSED` (a `RST` came), `ETIMEDOUT` (nothing came; after the seventh wait, about two minutes), `EHOSTUNREACH` (nobody
//!   answers the ARP request)
//! - `read(fd, buffer, length)`: what has come, at least one byte; 0 when the other side has closed and all it sent is read
//! - `write(fd, buffer, length)`: all of it - the call waits while the send buffer is full - or `EPIPE` after `shutdown`, `ECONNRESET`
//!   after a `RST`, `ETIMEDOUT` when the connection was given up
//! - `shutdown(fd, 1)`: no more writing - the `FIN` follows the data - and reading goes on. (Only the write side: `how` is 1, as `SHUT_WR`.)
//! - `set_timeout(fd, ms)`: how long `connect`, `accept`, `read` and `write` wait: the call that gets nothing in that time gives
//!   `EAGAIN` (`connect`: `ETIMEDOUT`). 0 is for ever (the start)

use crate::files::{self, EFAULT, EINTR};
use crate::net::{self, Ip};
use crate::socket::{pack, unpack};
use crate::tcp::{self, TcpError};
use crate::{signal, time, user};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// `socket(kind)`: Linux's number for a stream.
pub const SOCK_STREAM: u64 = 1;
/// How long `connect` waits for the MAC address of the next hop.
const ARP_WAIT_MS: u64 = 1000;

const EPIPE: i64 = 32;
const EAGAIN: i64 = 11;
const EINVAL: i64 = 22;
const ENFILE: i64 = 23;
const EIO: i64 = 5;
const ENOTSOCK: i64 = 88;
const EADDRINUSE: i64 = 98;
const ENETDOWN: i64 = 100;
const ECONNRESET: i64 = 104;
const EISCONN: i64 = 106;
const ENOTCONN: i64 = 107;
const ETIMEDOUT: i64 = 110;
const ECONNREFUSED: i64 = 111;
const EHOSTUNREACH: i64 = 113;

fn errno(error: TcpError) -> i64 {
    match error {
        TcpError::BadSocket => ENOTSOCK,
        TcpError::TooManySockets => ENFILE,
        TcpError::InUse => EADDRINUSE,
        TcpError::AlreadyBound | TcpError::InvalidState | TcpError::BadPort => EINVAL,
        TcpError::IsConnected => EISCONN,
        TcpError::NotConnected => ENOTCONN,
        TcpError::Refused => ECONNREFUSED,
        TcpError::Reset => ECONNRESET,
        TcpError::TimedOut => ETIMEDOUT,
        TcpError::BrokenPipe => EPIPE,
        TcpError::NoCard => ENETDOWN,
        TcpError::NoRoute => EHOSTUNREACH,
        TcpError::Timeout => EAGAIN,
        TcpError::Interrupted => EINTR,
        TcpError::Link(_) => EIO,
    }
}

/// A TCP socket as a program holds it. When the last holder lets go, the socket is closed - a connection is closed the proper way
/// (what was written is still sent, then the `FIN`) and the stack finishes it by itself.
pub struct TcpSocket {
    id: u32,
    timeout_ms: AtomicU64,
}

impl Drop for TcpSocket {
    fn drop(&mut self) {
        let id = self.id;
        net::with_stack(|stack| {
            let now = time::uptime_ms();
            stack.tcp_do(now, |table| table.close(id, now));
        });
    }
}

/// `Ok` or the reason this wait ends: the program's own timeout, or a signal. The call sleeps a moment (the stack's own thread
/// works meanwhile) - that is what a blocking call is.
fn wait(deadline: Option<u64>, on_timeout: TcpError) -> Result<(), TcpError> {
    if deadline.is_some_and(|deadline| time::uptime_ms() >= deadline) {
        return Err(on_timeout);
    }
    if !time::sleep_ms_unless(1, signal::interrupted) {
        return Err(TcpError::Interrupted);
    }
    Ok(())
}

impl TcpSocket {
    /// A new socket, without a port, not connected.
    pub fn open() -> Result<TcpSocket, TcpError> {
        let id = net::with_stack(|stack| stack.tcp_do(time::uptime_ms(), |table| table.open()))
            .ok_or(TcpError::NoCard)??;
        Ok(TcpSocket::from_id(id))
    }

    fn from_id(id: u32) -> TcpSocket {
        TcpSocket {
            id,
            timeout_ms: AtomicU64::new(0),
        }
    }

    pub fn set_timeout(&self, ms: u64) {
        self.timeout_ms.store(ms, Ordering::SeqCst);
    }

    /// The time at which a wait that starts now ends - `None` for ever.
    fn deadline(&self) -> Option<u64> {
        let timeout = self.timeout_ms.load(Ordering::SeqCst);
        (timeout != 0).then(|| time::uptime_ms() + timeout)
    }

    /// Runs `f` on the table with the stack looked at first (the card, the timers), at the time of now.
    fn with_table<T>(&self, f: impl FnOnce(&mut tcp::TcpTable) -> T) -> Result<T, TcpError> {
        net::with_stack(|stack| {
            let now = time::uptime_ms();
            stack.service(now);
            stack.tcp_do(now, f)
        })
        .ok_or(TcpError::NoCard)
    }

    pub fn bind(&self, port: u16) -> Result<u16, TcpError> {
        let id = self.id;
        self.with_table(|table| table.bind(id, port))?
    }

    pub fn listen(&self, backlog: usize) -> Result<(), TcpError> {
        let id = self.id;
        self.with_table(|table| table.listen(id, backlog))?
    }

    /// Makes the connection and waits until it is there. A connection that fails leaves the socket as it was before, with its port, so that
    /// the program may try again.
    pub fn connect(&self, destination: Ip, port: u16) -> Result<(), TcpError> {
        let id = self.id;
        let deadline = self.deadline();
        // first the MAC address of the next hop: a SYN that is lost to an ARP request would cost a second
        let arp_end = time::uptime_ms() + ARP_WAIT_MS;
        loop {
            let ready = net::with_stack(|stack| {
                let now = time::uptime_ms();
                stack.service(now);
                stack.route_ready(destination, now)
            })
            .ok_or(TcpError::NoCard)??;
            if ready {
                break;
            }
            if time::uptime_ms() >= arp_end {
                return Err(TcpError::NoRoute);
            }
            wait(deadline, TcpError::TimedOut)?;
        }
        net::with_stack(|stack| {
            let now = time::uptime_ms();
            let local = stack.local_address_for(destination);
            stack.tcp_do(now, |table| table.connect(id, local, (destination, port), now))
        })
        .ok_or(TcpError::NoCard)??;
        let result = loop {
            match self.with_table(|table| table.established(id))? {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) => break error,
            }
            if let Err(error) = wait(deadline, TcpError::TimedOut) {
                break error;
            }
        };
        // it did not work: the attempt is forgotten, the socket is a new one again
        let _ = self.with_table(|table| table.abandon(id));
        Err(result)
    }

    /// The next connection, and who is at the other end; waits for one.
    pub fn accept(&self) -> Result<(TcpSocket, (Ip, u16)), TcpError> {
        let id = self.id;
        let deadline = self.deadline();
        loop {
            if let Some(child) = self.with_table(|table| table.accept(id))?? {
                let peer = self.with_table(|table| table.peer(child))?.ok_or(TcpError::BadSocket)?;
                return Ok((TcpSocket::from_id(child), peer));
            }
            wait(deadline, TcpError::Timeout)?;
        }
    }

    /// At most `length` bytes of what has come - at least one, unless the other side has closed (0).
    pub fn read(&self, length: usize) -> Result<Vec<u8>, TcpError> {
        let id = self.id;
        let deadline = self.deadline();
        let mut buffer = vec![0u8; length];
        loop {
            if let Some(count) = self.with_table(|table| table.read(id, &mut buffer))?? {
                buffer.truncate(count);
                return Ok(buffer);
            }
            wait(deadline, TcpError::Timeout)?;
        }
    }

    /// All of `data`: the call waits while the send buffer is full. After a timeout or a signal it says how much was taken, if that
    /// was something, and the error if it was not.
    pub fn write(&self, data: &[u8]) -> Result<usize, TcpError> {
        let id = self.id;
        let deadline = self.deadline();
        let mut done = 0;
        while done < data.len() {
            let now = time::uptime_ms();
            let taken = net::with_stack(|stack| {
                stack.service(now);
                stack.tcp_do(now, |table| table.write(id, &data[done..], now))
            })
            .ok_or(TcpError::NoCard)
            .and_then(|result| result);
            match taken {
                Ok(count) => done += count,
                Err(error) if done == 0 => return Err(error),
                Err(_) => return Ok(done),
            }
            if done < data.len() {
                if let Err(error) = wait(deadline, TcpError::Timeout) {
                    return if done > 0 { Ok(done) } else { Err(error) };
                }
            }
        }
        Ok(done)
    }

    pub fn shutdown_write(&self) -> Result<(), TcpError> {
        let id = self.id;
        let now = time::uptime_ms();
        net::with_stack(|stack| stack.tcp_do(now, |table| table.shutdown_write(id, now))).ok_or(TcpError::NoCard)?
    }
}

type Outcome = Result<u64, i64>;

/// `socket(1)`: a descriptor.
pub fn socket_call() -> Outcome {
    files::free_slot_available()?;
    let socket = TcpSocket::open().map_err(errno)?;
    files::add_tcp(Arc::new(socket))
}

pub fn bind_call(socket: &TcpSocket, port: u64) -> Outcome {
    let port = u16::try_from(port).map_err(|_| EINVAL)?;
    socket.bind(port).map(u64::from).map_err(errno)
}

pub fn listen_call(socket: &TcpSocket, backlog: u64) -> Outcome {
    socket
        .listen(backlog.min(tcp::BACKLOG_MAX as u64) as usize)
        .map(|()| 0)
        .map_err(errno)
}

pub fn connect_call(socket: &TcpSocket, destination: u64) -> Outcome {
    let (ip, port) = unpack(destination).ok_or(EINVAL)?;
    socket.connect(ip, port).map(|()| 0).map_err(errno)
}

pub fn accept_call(socket: &TcpSocket, from: u64) -> Outcome {
    // a place for the address of the other side is checked *before* the wait - and before a connection is taken from the queue
    if from != 0 && user::user_bytes(from, 8).is_none() {
        return Err(EFAULT);
    }
    files::free_slot_available()?;
    let (child, peer) = socket.accept().map_err(errno)?;
    let child = Arc::new(child);
    if from != 0 {
        if let Some(place) = user::user_bytes_mut(from, 8) {
            place.copy_from_slice(&pack(peer.0, peer.1).to_le_bytes());
        }
    }
    files::add_tcp(child) // (a full table here: the connection is closed again as the `Arc` is dropped)
}

pub fn shutdown_call(socket: &TcpSocket, how: u64) -> Outcome {
    if how != 1 {
        return Err(EINVAL);
    }
    socket.shutdown_write().map(|()| 0).map_err(errno)
}

/// `read` on a stream socket.
pub fn read(socket: &TcpSocket, address: u64, length: u64) -> Outcome {
    let length = length.min(files::MAX_IO);
    // the buffer is checked *before* the wait: a call that fails must not eat what has come
    let buffer = user::user_bytes_mut(address, length).ok_or(EFAULT)?;
    let bytes = socket.read(length as usize).map_err(errno)?;
    buffer[..bytes.len()].copy_from_slice(&bytes);
    Ok(bytes.len() as u64)
}

/// `write` on a stream socket.
pub fn write(socket: &TcpSocket, address: u64, length: u64) -> Outcome {
    let length = length.min(files::MAX_IO);
    let data = user::user_bytes(address, length).ok_or(EFAULT)?.to_vec();
    socket.write(&data).map(|count| count as u64).map_err(errno)
}

pub fn timeout_call(socket: &TcpSocket, ms: u64) -> Outcome {
    socket.set_timeout(ms);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::user::OUTPUT;
    use crate::{pmm, process, task};
    use alloc::string::String;

    /// Starts `/bin/tcp args`, waits for it, and says what it wrote and how it ended.
    fn run(args: &str) -> (String, u64) {
        OUTPUT.lock().clear();
        let pid = process::spawn(task::current(), "/bin/tcp", args.as_bytes()).unwrap();
        let status = process::wait(task::current(), pid).unwrap();
        (OUTPUT.lock().clone(), status)
    }

    /// Waits until the stack has no TCP socket left. A program that has ended leaves its connections to the thread of the network (the
    /// last acknowledgement, `TIME-WAIT` - a second): nobody in this test does anything to them.
    fn wait_for_the_end_of_all_connections() {
        let end = time::uptime_ms() + 4000;
        while net::tcp_count() != 0 {
            assert!(
                time::uptime_ms() < end,
                "{} sockets are still there after 4 seconds",
                net::tcp_count()
            );
            time::sleep_ms(10);
        }
    }

    /// The heap and the tables have what they need for a connection with 100000 bytes: the first one takes a few pages, and the tests
    /// that count frames must not count those.
    fn warm_up() {
        assert_eq!(run("loop").1, 0);
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn a_server_and_a_client_in_one_program_talk_a_hundred_thousand_bytes_over_the_loopback_address() {
        warm_up();
        let frames = pmm::free_frames();
        let sent_before = net::info().unwrap().sent;
        let (output, status) = run("loop");
        assert_eq!(
            output,
            "tcp: client 4 connected to port 7100; server 5 accepted it from 127.0.0.1 port>=49152: true\n\
             tcp: 100000 bytes there and back in capitals, 0 wrong\n\
             tcp: client shutdown: 0\n\
             tcp: server read after the client's shutdown: 0\n\
             tcp: server writes after that: 3\n\
             tcp: server shutdown: 0\n\
             tcp: client reads \"bye\"\n\
             tcp: client read at the end: 0\n"
        );
        assert_eq!(status, 0);
        assert_eq!(net::info().unwrap().sent, sent_before, "not one frame went to the card");
        wait_for_the_end_of_all_connections();
        assert_eq!(pmm::free_frames(), frames, "the program gave back what it took");
        assert_eq!((files::tables(), signal::states(), process::counts()), (0, 0, (0, 0)));
    }

    #[test_case]
    fn a_writer_that_nobody_answers_is_stopped_by_the_two_buffers_at_exactly_32768_bytes() {
        let started = time::uptime_ms();
        let (output, status) = run("stall");
        assert_eq!(
            output,
            "tcp: client 4 connected to port 7101; server 5 accepted it from 127.0.0.1 port>=49152: true\n\
             tcp: the write that had to wait gave -11 (after 200 ms)\n\
             tcp: 32768 bytes taken before the call had to wait (two buffers of 16384)\n\
             tcp: the server's read gave -11\n\
             tcp: the server read 32768 bytes in all\n\
             tcp: and now the client may write again: 1\n"
        );
        assert_eq!(status, 0);
        assert!(time::uptime_ms() - started >= 400, "two timeouts of 200 ms");
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn a_real_server_behind_the_card_sends_twenty_thousand_bytes_back() {
        // QEMU starts the host command `cat` for every connection to 10.0.2.100 port 7 (`guestfwd` in run-qemu.sh)
        let before = net::info().unwrap();
        let dropped_before = net::with_stack(|stack| stack.tcp.dropped).unwrap();
        let (output, status) = run("echo");
        assert_eq!(
            output,
            "tcp: 20000 bytes to 10.0.2.100 port 7 and back, 0 wrong\n\
             tcp: shutdown: 0\n\
             tcp: the server's cat closed after our end: read gave 0\n"
        );
        assert_eq!(status, 0);
        let after = net::info().unwrap();
        // 20 pieces of 1000 bytes went out and 20 came back (and the handshake and the end, and the acknowledgements)
        assert!(after.sent - before.sent >= 20, "sent {}", after.sent - before.sent);
        assert!(
            after.received - before.received >= 20,
            "received {}",
            after.received - before.received
        );
        assert_eq!(
            net::with_stack(|stack| stack.tcp.dropped).unwrap(),
            dropped_before,
            "no segment of the other side was bad"
        );
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn a_connection_to_a_closed_port_is_refused_by_this_machine_and_by_qemu() {
        let (output, status) = run("refused");
        assert_eq!(
            output,
            "tcp: connect to 127.0.0.1 port 9: -111\n\
             tcp: and again on the same socket: -111\n\
             tcp: connect to 10.0.2.2 port 1 (QEMU, and the host behind it): -111\n"
        );
        assert_eq!(status, 0);
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn a_connection_to_an_address_nobody_has_is_no_route_after_a_second() {
        let started = time::uptime_ms();
        let (output, _) = run("noroute");
        assert_eq!(output, "tcp: connect to 10.0.2.77 (nobody has it): -113\n");
        assert!(time::uptime_ms() - started >= 1000);
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn a_listener_with_room_for_one_throws_away_the_syn_of_the_second_client_until_there_is_room() {
        let (output, status) = run("backlog");
        assert_eq!(
            output,
            "tcp: listen with room for 1: 0\n\
             tcp: the first client connects: 0\n\
             tcp: the second finds no room, and gives up after 300 ms: -110\n\
             tcp: accept takes the first: Ok(())\n\
             tcp: the second tries again, and now there is room: 0\n\
             tcp: and accept takes it: Ok(())\n"
        );
        assert_eq!(status, 0);
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn accept_gives_up_after_its_timeout() {
        let started = time::uptime_ms();
        let (output, _) = run("timeout");
        assert_eq!(output, "tcp: accept with a timeout of 100 ms: Err(-11)\n");
        assert!(time::uptime_ms() - started >= 100);
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn the_calls_that_must_fail_fail_with_the_errors_of_linux() {
        let (output, status) = run("bad");
        assert_eq!(
            output,
            "tcp: listen on a datagram socket: -95\n\
             tcp: sendto on a stream socket: -95\n\
             tcp: recvfrom on a stream socket: Err(-95)\n\
             tcp: read, write, shutdown on a socket that is not connected: -107 -107 -107\n\
             tcp: listen without a port: -22\n\
             tcp: accept on a socket that does not listen: Err(-22)\n\
             tcp: connect to port 0: -22\n\
             tcp: connect with bad address bits: -22\n\
             tcp: bind 7200: 7200\n\
             tcp: bind the same port on another: -98\n\
             tcp: listen with backlog 100: 0\n\
             tcp: connect on a listener: -22\n\
             tcp: accept from nowhere in memory: -14\n\
             tcp: connect 0, connect again: -106\n\
             tcp: read into nowhere: -14\n\
             tcp: write from nowhere: -14\n\
             tcp: shutdown(2): -22\n\
             tcp: write 5 bytes: 5\n\
             tcp: shutdown: 0, again: 0\n\
             tcp: write after shutdown: -32\n\
             tcp: server read \"hello\"\n\
             tcp: and then 0\n\
             tcp: the server still writes: 2\n\
             tcp: dup of the client: 7, close it: 0, the client still reads \"ok\"\n"
        );
        assert_eq!(status, 0);
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn a_signal_ends_a_program_that_waits_in_accept_and_its_socket_is_closed() {
        OUTPUT.lock().clear();
        let pid = process::spawn(task::current(), "/bin/tcp", b"block").unwrap();
        while !OUTPUT.lock().contains("waiting") {
            time::sleep_ms(2);
        }
        time::sleep_ms(30); // it is in `accept` now
        assert_eq!(net::tcp_count(), 1);
        assert_eq!(signal::kill_call(pid, signal::SIGINT), Ok(0));
        assert_eq!(
            process::wait(task::current(), pid),
            Ok(0x202),
            "ended by SIGINT, not by returning from the call"
        );
        assert!(!OUTPUT.lock().contains("accept gave"));
        wait_for_the_end_of_all_connections();
        assert_eq!((files::tables(), signal::states(), process::counts()), (0, 0, (0, 0)));
    }

    #[test_case]
    fn a_connection_that_the_program_has_closed_is_finished_by_the_thread_of_the_network_alone() {
        let listener = Arc::new(TcpSocket::open().unwrap());
        assert_eq!(listener.bind(7300), Ok(7300));
        listener.listen(4).unwrap();
        let client = TcpSocket::open().unwrap();
        client.connect([127, 0, 0, 1], 7300).unwrap();
        let (server, peer) = listener.accept().unwrap();
        assert_eq!(peer.0, [127, 0, 0, 1]);
        let data: Vec<u8> = (0..9000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(client.write(&data), Ok(9000));
        drop(client); // the program is gone: its socket is closed, with data on the way and no `shutdown`
        let mut got = Vec::new();
        loop {
            let piece = server.read(4096).unwrap();
            if piece.is_empty() {
                break;
            }
            got.extend(piece);
        }
        assert!(got == data, "all of it came, then the end of the stream");
        drop(server);
        assert_eq!(
            net::tcp_count(),
            2,
            "the listener, and the side that closed first: it waits out its TIME-WAIT; the other is done"
        );
        drop(listener);
        assert_eq!(net::tcp_count(), 1, "only the TIME-WAIT is left");
        // nobody calls anything now: the thread of the network ends it
        wait_for_the_end_of_all_connections();
    }

    #[test_case]
    fn a_stream_socket_is_closed_when_its_last_holder_lets_go() {
        wait_for_the_end_of_all_connections();
        let socket = Arc::new(TcpSocket::open().unwrap());
        assert_eq!(socket.bind(7301), Ok(7301));
        let other = socket.clone(); // what `dup` does
        drop(socket);
        assert_eq!(net::tcp_count(), 1, "one holder is left");
        assert_eq!(TcpSocket::open().unwrap().bind(7301), Err(TcpError::InUse));
        drop(other);
        assert_eq!(net::tcp_count(), 0);
        assert_eq!(
            TcpSocket::open().unwrap().bind(7301),
            Ok(7301),
            "the port is free again"
        );
    }

    #[test_case]
    fn a_hundred_programs_with_connections_lose_no_frame_and_no_socket() {
        warm_up();
        let mut start = None;
        for round in 0..100 {
            let (_, status) = run("quick");
            assert_eq!(status, 0, "round {round}");
            if round % 10 == 9 {
                wait_for_the_end_of_all_connections(); // (each leaves a TIME-WAIT of a second; 32 sockets exist at most)
            }
            if round == 9 {
                start = Some((pmm::free_frames(), crate::heap::mapped()));
            }
        }
        let (frames, heap) = start.unwrap();
        assert_eq!(crate::heap::mapped(), heap, "the heap did not grow");
        assert_eq!(pmm::free_frames(), frames, "90 more programs lost no frame");
        wait_for_the_end_of_all_connections();
        assert_eq!((files::tables(), signal::states(), process::counts()), (0, 0, (0, 0)));
    }
}
