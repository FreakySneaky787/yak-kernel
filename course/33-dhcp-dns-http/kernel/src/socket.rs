//! Sockets for programs (chapter 31): UDP over the system calls `socket`, `bind`, `sendto`, `recvfrom` and `set_timeout`.
//!
//! A socket is a file descriptor, like a file or a pipe end (chapter 22, 27): a small number in the program's own table that
//! leads to a `UdpSocket`. That holds the number of the socket in the stack's table (`udp::SocketTable`) - the port and the
//! queue of datagrams are *there*, not here, because the stack puts datagrams in when they come, whether a program is waiting or not.
//! `dup` makes a second descriptor for the same socket (the `Arc` counts the holders); the last one that is closed - or ends with
//! its program - closes the socket and frees the port.
//!
//! Where a datagram comes from or goes to is one number in the system call: the IPv4 address as the 32 bits it is, in the upper
//! part, and the port in the lowest 16 bits (`pack` and `unpack`) - `10.0.2.2` port 69 is `0x0A000202_0045`.
//!
//! What the calls do:
//! - `socket(2)`: a datagram socket (the number 2 is Linux's `SOCK_DGRAM`; 1, `SOCK_STREAM`, makes a TCP socket: `stream.rs`) - its descriptor
//! - `bind(fd, port)`: the socket gets that port (0: the next free one); the port, or an error (`EADDRINUSE` if it is taken)
//! - `sendto(fd, buffer, length, destination)`: one datagram of at most 1472 bytes; a socket without a port gets one. The call waits
//!   (at most a second) while the machine finds out the MAC address of the next hop; it does not wait for anything else
//! - `recvfrom(fd, buffer, length, from)`: waits for the oldest datagram of the socket and copies it - a datagram longer than the
//!   buffer is cut and the rest is lost, like in UDP; the length it had is *not* told. If `from` is not 0, 8 bytes there get the sender
//!   (`pack`)
//! - `set_timeout(fd, ms)`: how long `recvfrom` waits - 0 is for ever (the start). When the time is over: `EAGAIN`
//! - `netconfig(buffer, 16)` (chapter 33): this machine's address, mask, gateway and name server, 4 bytes each - where the name server is, which a program
//!   needs for DNS (the resolver is in the program, not in the kernel)

use crate::files::{self, EFAULT, EINTR};
use crate::net::{self, Ip};
use crate::udp::{Datagram, SocketError};
use crate::{signal, time, user};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};

const EAGAIN: i64 = 11;
const EINVAL: i64 = 22;
const ENFILE: i64 = 23;
const EIO: i64 = 5;
const ENOTSOCK: i64 = 88;
const EMSGSIZE: i64 = 90;
const EADDRINUSE: i64 = 98;
const ENETDOWN: i64 = 100;
const EHOSTUNREACH: i64 = 113;

/// `socket(kind)`: the only kind there is, for now.
pub const SOCK_DGRAM: u64 = 2;
/// How long `sendto` waits for the MAC address of the next hop.
const ARP_WAIT_MS: u64 = 1000;

/// A socket as a program holds it. When the last holder lets go, the socket is closed.
pub struct UdpSocket {
    id: u32,
    timeout_ms: AtomicU64,
}

impl Drop for UdpSocket {
    fn drop(&mut self) {
        let id = self.id;
        net::with_stack(|stack| stack.sockets.close(id));
    }
}

fn errno(error: SocketError) -> i64 {
    match error {
        SocketError::NoCard => ENETDOWN,
        SocketError::BadSocket => ENOTSOCK,
        SocketError::InUse => EADDRINUSE,
        SocketError::AlreadyBound | SocketError::BadPort => EINVAL,
        SocketError::TooLong => EMSGSIZE,
        SocketError::TooManySockets => ENFILE,
        SocketError::NoRoute => EHOSTUNREACH,
        SocketError::Timeout => EAGAIN,
        SocketError::Interrupted => EINTR,
        SocketError::Link(_) => EIO,
    }
}

/// An address and a port as one number: the address in bits 16 to 47, the port in bits 0 to 15.
pub fn pack(ip: Ip, port: u16) -> u64 {
    u64::from(u32::from_be_bytes(ip)) << 16 | u64::from(port)
}

/// The other way; `None` if a bit above 47 is set.
pub fn unpack(value: u64) -> Option<(Ip, u16)> {
    if value >> 48 != 0 {
        return None;
    }
    Some((((value >> 16) as u32).to_be_bytes(), value as u16))
}

impl UdpSocket {
    /// A new socket without a port.
    pub fn open() -> Result<UdpSocket, SocketError> {
        let id = net::with_stack(|stack| stack.sockets.open()).ok_or(SocketError::NoCard)??;
        Ok(UdpSocket {
            id,
            timeout_ms: AtomicU64::new(0),
        })
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn bind(&self, port: u16) -> Result<u16, SocketError> {
        net::with_stack(|stack| stack.sockets.bind(self.id, port)).ok_or(SocketError::NoCard)?
    }

    pub fn set_timeout(&self, ms: u64) {
        self.timeout_ms.store(ms, Ordering::SeqCst);
    }

    /// Sends one datagram. Waits - looking at the card every millisecond, so that the answer to the ARP request is seen - until the
    /// MAC address of the next hop is known; gives up after a second (`NoRoute`) or when a signal comes.
    pub fn send_to(&self, destination: Ip, port: u16, data: &[u8]) -> Result<(), SocketError> {
        let deadline = time::uptime_ms() + ARP_WAIT_MS;
        loop {
            let now = time::uptime_ms();
            let step = net::with_stack(|stack| {
                stack.poll();
                stack.udp_send_step(self.id, destination, port, data, now)
            })
            .ok_or(SocketError::NoCard)??;
            if step {
                return Ok(());
            }
            if now >= deadline {
                return Err(SocketError::NoRoute);
            }
            if !time::sleep_ms_unless(1, signal::interrupted) {
                return Err(SocketError::Interrupted);
            }
        }
    }

    /// The oldest datagram of the socket; waits for one (as long as the timeout says, 0 for ever).
    pub fn receive(&self) -> Result<Datagram, SocketError> {
        let timeout = self.timeout_ms.load(Ordering::SeqCst);
        let deadline = (timeout != 0).then(|| time::uptime_ms() + timeout);
        loop {
            let found = net::with_stack(|stack| {
                stack.poll();
                stack.sockets.take(self.id)
            })
            .ok_or(SocketError::NoCard)??;
            if let Some(datagram) = found {
                return Ok(datagram);
            }
            if deadline.is_some_and(|deadline| time::uptime_ms() >= deadline) {
                return Err(SocketError::Timeout);
            }
            if !time::sleep_ms_unless(1, signal::interrupted) {
                return Err(SocketError::Interrupted);
            }
        }
    }
}

type Outcome = Result<u64, i64>;

/// `socket(kind)`: a descriptor.
pub fn socket_call(kind: u64) -> Outcome {
    if kind == crate::stream::SOCK_STREAM {
        return crate::stream::socket_call();
    }
    if kind != SOCK_DGRAM {
        return Err(EINVAL);
    }
    files::free_slot_available()?;
    let socket = UdpSocket::open().map_err(errno)?;
    files::add_socket(Arc::new(socket))
}

pub fn bind_call(fd: u64, port: u64) -> Outcome {
    let socket = match files::any_socket_of(fd)? {
        files::AnySocket::Udp(socket) => socket,
        files::AnySocket::Tcp(socket) => return crate::stream::bind_call(&socket, port),
    };
    let port = u16::try_from(port).map_err(|_| EINVAL)?;
    socket.bind(port).map(u64::from).map_err(errno)
}

pub fn sendto_call(fd: u64, address: u64, length: u64, destination: u64) -> Outcome {
    let socket = files::socket_of(fd)?;
    let (ip, port) = unpack(destination).ok_or(EINVAL)?;
    // more than a datagram can hold is refused, not cut: the length is checked *before* the memory is read
    if length > crate::udp::MAX_DATA as u64 {
        return Err(EMSGSIZE);
    }
    let data = user::user_bytes(address, length).ok_or(EFAULT)?;
    socket.send_to(ip, port, data).map_err(errno)?;
    Ok(length)
}

pub fn recvfrom_call(fd: u64, address: u64, length: u64, from: u64) -> Outcome {
    let socket = files::socket_of(fd)?;
    let length = length.min(files::MAX_IO);
    // both places are checked *before* the wait: a call that fails must not eat a datagram
    let buffer = user::user_bytes_mut(address, length).ok_or(EFAULT)?;
    if from != 0 && user::user_bytes(from, 8).is_none() {
        return Err(EFAULT);
    }
    let datagram = socket.receive().map_err(errno)?;
    let count = buffer.len().min(datagram.data.len());
    buffer[..count].copy_from_slice(&datagram.data[..count]);
    if from != 0 {
        // (only now: a `from` inside the buffer must not be a second `&mut` to the same bytes while the buffer is used)
        let place = user::user_bytes_mut(from, 8).ok_or(EFAULT)?;
        place.copy_from_slice(&pack(datagram.from, datagram.from_port).to_le_bytes());
    }
    Ok(count as u64)
}

/// `netconfig(buffer, length)`: the four addresses the stack has - this machine, the mask, the gateway, the name server - as 16 bytes in
/// the buffer (4 each, in this order, in the order of the bytes of an address). A program that has no name resolver of its own in the
/// kernel (chapter 33: DNS is in the program) asks here where the name server is. The length must be at least 16.
pub fn netconfig_call(address: u64, length: u64) -> Outcome {
    if length < 16 {
        return Err(EINVAL);
    }
    let buffer = user::user_bytes_mut(address, 16).ok_or(EFAULT)?;
    let config = net::info().ok_or(ENETDOWN)?.config;
    for (i, part) in [config.ip, config.netmask, config.gateway, config.dns]
        .iter()
        .enumerate()
    {
        buffer[4 * i..4 * i + 4].copy_from_slice(part);
    }
    Ok(16)
}

pub fn timeout_call(fd: u64, ms: u64) -> Outcome {
    match files::any_socket_of(fd)? {
        files::AnySocket::Udp(socket) => socket.set_timeout(ms),
        files::AnySocket::Tcp(socket) => socket.set_timeout(ms),
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::user::OUTPUT;
    use crate::{files, pmm, process, signal, task};
    use alloc::format;
    use alloc::string::String;

    /// Starts `/bin/udp args`, waits for it, and says what it wrote and how it ended.
    fn run(args: &str) -> (String, u64) {
        OUTPUT.lock().clear();
        let pid = process::spawn(task::current(), "/bin/udp", args.as_bytes()).unwrap();
        let status = process::wait(task::current(), pid).unwrap();
        (OUTPUT.lock().clone(), status)
    }

    /// Nothing of a program is left: no socket, no table, no frame.
    fn assert_clean(frames: usize) {
        assert_eq!(pmm::free_frames(), frames, "the program gave its memory back");
        assert_eq!(
            net::socket_count(),
            0,
            "every socket was closed - by the program, or when it ended"
        );
        assert_eq!((files::tables(), signal::states(), process::counts()), (0, 0, (0, 0)));
    }

    #[test_case]
    fn the_address_and_the_port_are_one_number() {
        assert_eq!(pack([10, 0, 2, 2], 69), 0x0A00_0202_0045);
        assert_eq!(unpack(0x0A00_0202_0045), Some(([10, 0, 2, 2], 69)));
        assert_eq!(unpack(pack([255, 255, 255, 255], 65535)), Some(([255; 4], 65535)));
        assert_eq!(unpack(1 << 48), None, "a bit above the 48 that mean something");
    }

    #[test_case]
    fn a_socket_is_closed_when_its_last_holder_lets_go() {
        assert_eq!(net::socket_count(), 0);
        let socket = Arc::new(UdpSocket::open().unwrap());
        assert_eq!(socket.bind(8123), Ok(8123));
        let other = socket.clone(); // what `dup` does
        drop(socket);
        assert_eq!(net::socket_count(), 1, "one holder is left");
        assert_eq!(UdpSocket::open().unwrap().bind(8123), Err(SocketError::InUse));
        drop(other);
        assert_eq!(net::socket_count(), 0);
        let again = UdpSocket::open().unwrap();
        assert_eq!(again.bind(8123), Ok(8123), "the port is free again");
    }

    #[test_case]
    fn two_sockets_of_one_program_talk_over_the_loopback_address() {
        let frames = pmm::free_frames();
        let sent_before = net::info().unwrap().sent;
        let (output, status) = run("echo");
        assert_eq!(
            output,
            "udp: server 3 client 4, port 7000\n\
             udp: sent 9, server got \"hello udp\" from 127.0.0.1 port>=49152: true\n\
             udp: client got \"HELLO UDP\" from port 7000\n"
        );
        assert_eq!(status, 0);
        assert_eq!(net::info().unwrap().sent, sent_before, "not one frame went to the card");
        assert_clean(frames);
        // the ports were given back: the same program can bind 7000 again
        assert_eq!(run("echo").0.lines().next(), Some("udp: server 3 client 4, port 7000"));
    }

    #[test_case]
    fn a_small_file_comes_from_the_tftp_server_of_qemu() {
        let frames = pmm::free_frames();
        let (output, status) = run("tftp hello.txt");
        assert_eq!(
            output,
            "Hello from the TFTP server!\nudp: tftp 1 blocks, 28 bytes, answered from port 69\n"
        );
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn a_file_of_three_blocks_comes_whole_and_in_order() {
        let frames = pmm::free_frames();
        let (output, status) = run("tftp numbers.txt");
        let mut expected = String::new();
        for number in 1..=300 {
            expected.push_str(&format!("{}\n", number));
        }
        assert_eq!(
            output,
            format!("{}udp: tftp 3 blocks, 1092 bytes, answered from port 69\n", expected)
        );
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn a_missing_file_is_an_error_packet_of_the_server() {
        let (output, status) = run("tftp nope.txt");
        assert_eq!(output, "udp: the server says: File not found\n");
        assert_eq!(status, 1);
        assert_eq!(net::socket_count(), 0);
    }

    #[test_case]
    fn recvfrom_gives_up_after_its_timeout() {
        let frames = pmm::free_frames();
        let start = time::uptime_ms();
        let (output, status) = run("timeout");
        let took = time::uptime_ms() - start;
        assert_eq!(output, "udp: recvfrom after 100 ms: Err(-11)\n");
        assert_eq!(status, 0);
        assert!(took >= 100, "{} ms", took);
        assert_clean(frames);
    }

    #[test_case]
    fn a_datagram_to_an_address_nobody_has_gives_up_after_a_second() {
        let start = time::uptime_ms();
        let (output, _) = run("noroute");
        let took = time::uptime_ms() - start;
        assert_eq!(output, "udp: sendto 10.0.2.77: -113\n");
        assert!(took >= 1000, "{} ms", took);
        assert_eq!(net::socket_count(), 0);
    }

    #[test_case]
    fn calls_that_are_no_good_fail_with_the_right_error_and_leave_things_as_they_were() {
        let frames = pmm::free_frames();
        let (output, status) = run("bad");
        assert_eq!(
            output,
            "udp: socket kind 3 (raw): -22\n\
             udp: bind a 9000: 9000\n\
             udp: bind a again: -22\n\
             udp: bind b 9000 (taken): -98\n\
             udp: bind b 70000: -22\n\
             udp: bind fd 1 (the screen): -88\n\
             udp: bind fd 99: -9\n\
             udp: sendto port 0: -22\n\
             udp: sendto too long: -90\n\
             udp: sendto the longest: 1472\n\
             udp: sendto bad address bits: -22\n\
             udp: sendto nowhere in memory: -14\n\
             udp: recvfrom into nowhere: -14\n\
             udp: recvfrom with a bad from: -14\n\
             udp: recvfrom into 8 bytes: Ok(8)\n\
             udp: after 8 sockets: -24\n"
        );
        assert_eq!(status, 0);
        assert_clean(frames);
    }

    #[test_case]
    fn a_signal_ends_a_program_that_waits_for_a_datagram_and_its_socket_is_closed() {
        let frames = pmm::free_frames();
        OUTPUT.lock().clear();
        let pid = process::spawn(task::current(), "/bin/udp", b"block").unwrap();
        while !OUTPUT.lock().contains("waiting") {
            time::sleep_ms(2);
        }
        time::sleep_ms(30); // it is in `recvfrom` now
        assert_eq!(net::socket_count(), 1);
        assert_eq!(signal::kill_call(pid, signal::SIGINT), Ok(0));
        assert_eq!(
            process::wait(task::current(), pid),
            Ok(0x202),
            "ended by SIGINT, not by returning from the call"
        );
        assert!(!OUTPUT.lock().contains("not reached"));
        assert_clean(frames);
    }

    #[test_case]
    fn a_hundred_datagrams_through_the_card_and_back() {
        // QEMU's TFTP server answers every read request: 100 requests and 100 answers through the rings of the card
        let before = net::info().unwrap();
        let mut start = None;
        for round in 0..100 {
            let (output, status) = run("tftp hello.txt");
            assert!(output.starts_with("Hello from the TFTP server!\n"), "{}", output);
            assert_eq!(status, 0);
            if round == 9 {
                // what the kernel heap took by now it keeps; from here on, every frame that is gone must be a page of the heap
                start = Some((pmm::free_frames(), crate::heap::mapped()));
            }
        }
        let after = net::info().unwrap();
        assert!(after.sent - before.sent >= 200, "request and acknowledgement each");
        assert!(after.received - before.received >= 100);
        assert_eq!(after.dropped, before.dropped);
        // 90 programs with threads on kernel stacks: the page tables of the stack area were made at boot (`stack::prepare`, bug #36), so not
        // one frame is lost - not for a page table either. (Until chapter 30 about one frame in 50 programs was: see BUGS.md.)
        let (frames, heap) = start.unwrap();
        assert_eq!(crate::heap::mapped(), heap, "the kernel heap did not grow");
        assert_eq!(pmm::free_frames(), frames, "90 programs lost no frame");
        assert_clean(pmm::free_frames());
    }
}
