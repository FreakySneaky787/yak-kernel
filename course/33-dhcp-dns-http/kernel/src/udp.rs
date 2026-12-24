//! UDP (chapter 31): datagrams between *ports*, and the table of sockets that owns the ports.
//!
//! IPv4 brings a packet to a machine; UDP (RFC 768) says which program on it. The header is eight bytes - source port,
//! destination port, length, checksum - and then the data. There is no connection, no order, no resend: one datagram is sent, and it
//! arrives or does not, once or (rarely) twice, and a program that needs more has to build it (TCP is chapter 32).
//!
//! The checksum covers more than the datagram: it starts with a *pseudo header* made of the two IPv4 addresses, a zero byte, the
//! protocol (17) and the UDP length - "information from the IP header", RFC 768 says, which "gives protection against misrouted
//! datagrams". A checksum field of 0 means "no checksum"; a checksum that is computed as 0 is sent as 0xFFFF.
//!
//! `SocketTable` is the kernel's side of a socket: a number (the program holds a file descriptor that leads to it), the port it
//! is bound to, and the datagrams that have come for that port and have not been taken yet. The table does nothing by itself -
//! `net::Stack` puts the datagrams in, the system calls (`socket.rs`) take them out.

use crate::net::Ip;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub const PROTOCOL_UDP: u8 = 17;
/// The most data one datagram carries here: an Ethernet frame holds 1500 bytes of IPv4 packet, minus 20 of IPv4 header and 8 of UDP.
pub const MAX_DATA: usize = 1500 - 20 - 8;
/// How many datagrams wait for a program at one socket; the next one is thrown away (the sender is not told - this is UDP).
pub const QUEUE: usize = 16;
/// How many sockets exist at once.
pub const MAX_SOCKETS: usize = 32;
/// Ports from here on are given out when a program asks for "any" (port 0): the range the IANA names for such uses.
pub const FIRST_EPHEMERAL: u16 = 49152;

/// The checksum over the pseudo header and `segment` (the UDP header with its checksum field as it is, and the data).
fn udp_sum(source: Ip, destination: Ip, segment: &[u8]) -> u16 {
    let mut block = Vec::with_capacity(12 + segment.len());
    block.extend_from_slice(&source);
    block.extend_from_slice(&destination);
    block.extend_from_slice(&[0, PROTOCOL_UDP]);
    block.extend_from_slice(&(segment.len() as u16).to_be_bytes());
    block.extend_from_slice(segment);
    crate::net::checksum(&block)
}

/// A UDP datagram - the header and the data - ready to be the payload of an IPv4 packet from `source` to `destination`.
pub fn udp_datagram(source: Ip, destination: Ip, source_port: u16, destination_port: u16, data: &[u8]) -> Vec<u8> {
    let length = 8 + data.len();
    let mut segment = Vec::with_capacity(length);
    segment.extend_from_slice(&source_port.to_be_bytes());
    segment.extend_from_slice(&destination_port.to_be_bytes());
    segment.extend_from_slice(&(length as u16).to_be_bytes());
    segment.extend_from_slice(&[0, 0]); // the checksum, below
    segment.extend_from_slice(data);
    let mut sum = udp_sum(source, destination, &segment);
    if sum == 0 {
        sum = 0xFFFF; // 0 would mean "no checksum"
    }
    segment[6..8].copy_from_slice(&sum.to_be_bytes());
    segment
}

#[derive(Debug, PartialEq, Eq)]
pub enum UdpError {
    /// Shorter than the header, or than its own length field.
    TooShort,
    /// The length field says less than the header.
    BadLength,
    BadChecksum,
}

/// Reads a datagram that came in an IPv4 packet from `source` to `destination`: source port, destination port, data. The data
/// stops at the *length field* - an Ethernet frame is padded to 60 bytes, and the padding is no part of the datagram. A
/// checksum field of 0 is accepted (the sender made none); any other must fit.
pub fn parse_udp(source: Ip, destination: Ip, segment: &[u8]) -> Result<(u16, u16, &[u8]), UdpError> {
    if segment.len() < 8 {
        return Err(UdpError::TooShort);
    }
    let length = usize::from(u16::from_be_bytes([segment[4], segment[5]]));
    if length < 8 {
        return Err(UdpError::BadLength);
    }
    if length > segment.len() {
        return Err(UdpError::TooShort);
    }
    let segment = &segment[..length];
    let checksum = u16::from_be_bytes([segment[6], segment[7]]);
    if checksum != 0 && udp_sum(source, destination, segment) != 0 {
        return Err(UdpError::BadChecksum);
    }
    Ok((
        u16::from_be_bytes([segment[0], segment[1]]),
        u16::from_be_bytes([segment[2], segment[3]]),
        &segment[8..],
    ))
}

/// A datagram that has come, and who sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datagram {
    pub from: Ip,
    pub from_port: u16,
    pub data: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SocketError {
    /// There is no card, so no stack.
    NoCard,
    /// The socket is not (or no longer) there.
    BadSocket,
    /// The port belongs to another socket.
    InUse,
    /// The socket has a port already.
    AlreadyBound,
    TooLong,
    TooManySockets,
    /// Nobody answered the ARP request for the next hop.
    NoRoute,
    /// No datagram came in time.
    Timeout,
    /// A signal ended the wait (chapter 28).
    Interrupted,
    /// Port 0 is nothing a datagram can be sent to.
    BadPort,
    /// The card did not take the frame.
    Link(&'static str),
}

struct Entry {
    id: u32,
    port: Option<u16>,
    queue: VecDeque<Datagram>,
}

/// The sockets of the machine.
pub struct SocketTable {
    entries: Vec<Entry>,
    next_id: u32,
    next_ephemeral: u16,
    /// Datagrams thrown away because the queue of their socket was full.
    pub dropped_full: u64,
    /// Datagrams for a port that no socket has (a real stack would answer with an ICMP "port unreachable"; this one does not).
    pub dropped_no_socket: u64,
}

impl SocketTable {
    pub const fn new() -> SocketTable {
        SocketTable {
            entries: Vec::new(),
            next_id: 1,
            next_ephemeral: FIRST_EPHEMERAL,
            dropped_full: 0,
            dropped_no_socket: 0,
        }
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    /// A new socket without a port; its number.
    pub fn open(&mut self) -> Result<u32, SocketError> {
        if self.entries.len() >= MAX_SOCKETS {
            return Err(SocketError::TooManySockets);
        }
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(Entry {
            id,
            port: None,
            queue: VecDeque::new(),
        });
        Ok(id)
    }

    /// The socket and its queue are gone, and its port is free again. (A socket that is not there is nothing to close.)
    pub fn close(&mut self, id: u32) {
        self.entries.retain(|entry| entry.id != id);
    }

    fn entry(&mut self, id: u32) -> Result<&mut Entry, SocketError> {
        self.entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or(SocketError::BadSocket)
    }

    pub fn port(&self, id: u32) -> Option<u16> {
        self.entries.iter().find(|entry| entry.id == id)?.port
    }

    fn port_used(&self, port: u16) -> bool {
        self.entries.iter().any(|entry| entry.port == Some(port))
    }

    /// Gives the socket `port` - or, for port 0, the next free port from 49152 on. The port it got.
    pub fn bind(&mut self, id: u32, port: u16) -> Result<u16, SocketError> {
        if self.entry(id)?.port.is_some() {
            return Err(SocketError::AlreadyBound);
        }
        let port = if port == 0 {
            let range = u32::from(u16::MAX - FIRST_EPHEMERAL) + 1;
            let mut candidate = self.next_ephemeral;
            let mut tries = 0;
            while self.port_used(candidate) {
                candidate = if candidate == u16::MAX {
                    FIRST_EPHEMERAL
                } else {
                    candidate + 1
                };
                tries += 1;
                if tries >= range {
                    return Err(SocketError::InUse);
                }
            }
            self.next_ephemeral = if candidate == u16::MAX {
                FIRST_EPHEMERAL
            } else {
                candidate + 1
            };
            candidate
        } else if self.port_used(port) {
            return Err(SocketError::InUse);
        } else {
            port
        };
        self.entry(id)?.port = Some(port);
        Ok(port)
    }

    /// A datagram has come for `port`: into the queue of the socket that has it - or thrown away.
    pub fn deliver(&mut self, port: u16, datagram: Datagram) {
        match self.entries.iter_mut().find(|entry| entry.port == Some(port)) {
            None => self.dropped_no_socket += 1,
            Some(entry) if entry.queue.len() >= QUEUE => self.dropped_full += 1,
            Some(entry) => entry.queue.push_back(datagram),
        }
    }

    /// The oldest datagram that waits at the socket.
    pub fn take(&mut self, id: u32) -> Result<Option<Datagram>, SocketError> {
        Ok(self.entry(id)?.queue.pop_front())
    }

    pub fn waiting(&self, id: u32) -> usize {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map_or(0, |entry| entry.queue.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    const US: Ip = [10, 0, 2, 15];
    const GATEWAY: Ip = [10, 0, 2, 2];

    // The byte strings were made by a separate implementation (Python, written for this chapter), not by the functions they test.
    #[test_case]
    fn a_datagram_has_the_bytes_of_rfc_768() {
        let request = udp_datagram(US, GATEWAY, 49152, 69, b"hello.txt\0octet\0");
        assert_eq!(request, hex("c00000450018a32568656c6c6f2e747874006f6374657400"));
        // an odd number of data bytes: the pseudo header sum pads with a zero byte
        assert_eq!(
            udp_datagram(US, GATEWAY, 49152, 7, b"abc"),
            hex("c0000007000b635d616263")
        );
        // no data at all, and the loopback address
        assert_eq!(
            udp_datagram([127, 0, 0, 1], [127, 0, 0, 1], 1000, 2000, b""),
            hex("03e807d00008f623")
        );
    }

    #[test_case]
    fn a_checksum_that_comes_out_as_zero_is_sent_as_all_ones() {
        // found by a search in Python: with these ports and addresses the data dc 11 makes the sum 0
        let datagram = udp_datagram(US, GATEWAY, 1000, 2000, &hex("dc11"));
        assert_eq!(datagram, hex("03e807d0000affffdc11"));
        assert!(
            parse_udp(US, GATEWAY, &datagram).is_ok(),
            "0xFFFF checks out like any other sum"
        );
    }

    #[test_case]
    fn a_datagram_is_read_back_and_the_padding_is_cut_off() {
        let datagram = udp_datagram(US, GATEWAY, 49152, 69, b"abc");
        assert_eq!(parse_udp(US, GATEWAY, &datagram), Ok((49152, 69, &b"abc"[..])));
        let mut padded = datagram.clone();
        padded.extend_from_slice(&[0; 20]);
        assert_eq!(parse_udp(US, GATEWAY, &padded), Ok((49152, 69, &b"abc"[..])));
    }

    #[test_case]
    fn a_datagram_that_is_no_good_is_refused_for_the_right_reason() {
        let datagram = udp_datagram(US, GATEWAY, 49152, 69, b"abc");
        assert_eq!(parse_udp(US, GATEWAY, &datagram[..7]), Err(UdpError::TooShort));
        assert_eq!(
            parse_udp(US, GATEWAY, &datagram[..10]),
            Err(UdpError::TooShort),
            "shorter than its length field"
        );
        let mut short_field = datagram.clone();
        short_field[5] = 4;
        assert_eq!(parse_udp(US, GATEWAY, &short_field), Err(UdpError::BadLength));
        let mut flipped = datagram.clone();
        flipped[10] ^= 1;
        assert_eq!(parse_udp(US, GATEWAY, &flipped), Err(UdpError::BadChecksum));
        // the pseudo header protects against misrouted datagrams: the same bytes for another address do not check
        assert_eq!(parse_udp(US, [10, 0, 2, 3], &datagram), Err(UdpError::BadChecksum));
        // a checksum field of 0 means "none was made": accepted, even with changed data
        let mut none = datagram.clone();
        none[6] = 0;
        none[7] = 0;
        none[10] ^= 1;
        assert_eq!(parse_udp(US, GATEWAY, &none), Ok((49152, 69, &b"abb"[..])));
    }

    fn datagram(byte: u8) -> Datagram {
        Datagram {
            from: GATEWAY,
            from_port: 69,
            data: vec![byte],
        }
    }

    #[test_case]
    fn a_socket_gets_the_port_it_asks_for_once() {
        let mut table = SocketTable::new();
        let a = table.open().unwrap();
        let b = table.open().unwrap();
        assert_eq!(table.bind(a, 7000), Ok(7000));
        assert_eq!(table.port(a), Some(7000));
        assert_eq!(table.bind(b, 7000), Err(SocketError::InUse));
        assert_eq!(table.bind(a, 7001), Err(SocketError::AlreadyBound));
        assert_eq!(table.bind(99, 1), Err(SocketError::BadSocket));
        table.close(a);
        assert_eq!(table.bind(b, 7000), Ok(7000), "closing frees the port");
    }

    #[test_case]
    fn port_zero_means_the_next_free_port_from_49152_on() {
        let mut table = SocketTable::new();
        let a = table.open().unwrap();
        let b = table.open().unwrap();
        let c = table.open().unwrap();
        assert_eq!(table.bind(a, 0), Ok(49152));
        assert_eq!(table.bind(b, 49153), Ok(49153), "taken by hand");
        assert_eq!(
            table.bind(c, 0),
            Ok(49154),
            "and skipped when it comes to the turn of 49153 - the next free one"
        );
    }

    #[test_case]
    fn the_ephemeral_ports_run_out_and_start_again_at_the_bottom() {
        let mut table = SocketTable::new();
        let a = table.open().unwrap();
        table.next_ephemeral = u16::MAX;
        assert_eq!(table.bind(a, 0), Ok(65535));
        let b = table.open().unwrap();
        assert_eq!(table.bind(b, 0), Ok(49152), "after 65535 comes 49152");
    }

    #[test_case]
    fn datagrams_come_out_in_the_order_they_came_and_only_at_their_own_socket() {
        let mut table = SocketTable::new();
        let a = table.open().unwrap();
        let b = table.open().unwrap();
        table.bind(a, 7000).unwrap();
        table.bind(b, 7001).unwrap();
        table.deliver(7000, datagram(1));
        table.deliver(7001, datagram(9));
        table.deliver(7000, datagram(2));
        assert_eq!(table.waiting(a), 2);
        assert_eq!(table.take(a).unwrap(), Some(datagram(1)));
        assert_eq!(table.take(a).unwrap(), Some(datagram(2)));
        assert_eq!(table.take(a).unwrap(), None);
        assert_eq!(table.take(b).unwrap(), Some(datagram(9)));
        assert_eq!(table.take(77), Err(SocketError::BadSocket));
    }

    #[test_case]
    fn a_full_queue_and_a_port_nobody_has_throw_datagrams_away_and_count_them() {
        let mut table = SocketTable::new();
        let a = table.open().unwrap();
        table.bind(a, 7000).unwrap();
        for byte in 0..(QUEUE as u8 + 3) {
            table.deliver(7000, datagram(byte));
        }
        assert_eq!(table.waiting(a), QUEUE);
        assert_eq!(table.dropped_full, 3);
        assert_eq!(
            table.take(a).unwrap(),
            Some(datagram(0)),
            "the old ones stay, the new ones are lost"
        );
        table.deliver(7002, datagram(0));
        assert_eq!(table.dropped_no_socket, 1);
    }

    #[test_case]
    fn there_is_a_limit_to_the_number_of_sockets() {
        let mut table = SocketTable::new();
        for _ in 0..MAX_SOCKETS {
            table.open().unwrap();
        }
        assert_eq!(table.open(), Err(SocketError::TooManySockets));
        table.close(1);
        assert!(table.open().is_ok());
        assert_eq!(table.count(), MAX_SOCKETS);
    }
}
