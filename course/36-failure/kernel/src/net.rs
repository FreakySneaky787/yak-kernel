//! The network (chapter 30): Ethernet, ARP, IPv4 and ICMP echo - enough to answer `ping` and to send one.
//!
//! A frame from the card is bytes. The layers are boxes in boxes, and each layer's header says what the next one is:
//!
//! ```text
//! Ethernet  destination MAC (6) | source MAC (6) | type (2: 0x0800 IPv4, 0x0806 ARP)
//!   IPv4    version+length (1) ... total length (2) ... TTL (1) | protocol (1: 1 = ICMP) | checksum (2) | source (4) | destination (4)
//!     ICMP  type (1: 8 echo request, 0 echo reply) | code (1) | checksum (2) | identifier (2) | sequence (2) | data
//!   ARP     "who has 10.0.2.2? tell 10.0.2.15" and its answer: which MAC address belongs to an IPv4 address
//! ```
//!
//! Everything in a header is big-endian. The functions that make and read the boxes work on bytes only and know nothing
//! of the card - they are what the tests with fixed byte strings test. `Stack` is the little bit of state around them (the
//! address, a table of the MAC addresses it has learned, a counter) and talks to a `Link`: the card (`e1000.rs`), or, in
//! the tests, a stand-in.
//!
//! What is *not* here: UDP, TCP, DHCP and DNS (the address is fixed, the one QEMU's user network gives), fragments, IPv4 options,
//! a route table (an address in the own network is asked for directly, every other goes to the gateway), and a thread that
//! listens: the stack looks at the card when something asks (`ping`), and answers whatever has come in then.

use crate::dhcp::{self, DhcpError, Lease};
use crate::e1000::E1000;
use crate::tcp::{self, TcpError, TcpTable};
use crate::udp::{self, Datagram, SocketError, SocketTable};
use crate::{task, time};
use alloc::vec::Vec;
use spin::Mutex;

pub type Mac = [u8; 6];
pub type Ip = [u8; 4];

pub const BROADCAST: Mac = [0xFF; 6];
pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const ETHERTYPE_ARP: u16 = 0x0806;
pub const PROTOCOL_ICMP: u8 = 1;
const ARP_REQUEST: u16 = 1;
const ARP_REPLY: u16 = 2;
const ICMP_ECHO_REQUEST: u8 = 8;
const ICMP_ECHO_REPLY: u8 = 0;
/// The identifier our own pings carry; a reply with another one is somebody else's.
const PING_ID: u16 = 0x5959;
/// The bytes a ping carries: 32, the numbers 0 to 31.
const PING_DATA: usize = 32;
/// How many MAC addresses the stack remembers; when it is full the oldest goes.
const ARP_CACHE: usize = 8;

/// The Internet checksum (RFC 1071): the ones' complement of the ones' complement sum of the data taken as 16-bit
/// big-endian numbers - an odd last byte counts as the high byte of a last number, the low byte 0. Whoever receives a block
/// *with* its checksum in it adds it all up and gets 0xFFFF (so the checksum of the whole block is 0).
pub fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut pairs = data.chunks_exact(2);
    for pair in &mut pairs {
        sum += u32::from(u16::from_be_bytes([pair[0], pair[1]]));
    }
    if let [last] = pairs.remainder() {
        sum += u32::from(*last) << 8;
    }
    // end-around carry: what overflows the 16 bits is added to the bottom again
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// An Ethernet frame: destination, source, type, payload. (The card adds the padding to 60 bytes and the CRC.)
pub fn ethernet_frame(destination: Mac, source: Mac, ethertype: u16, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(14 + payload.len());
    frame.extend_from_slice(&destination);
    frame.extend_from_slice(&source);
    frame.extend_from_slice(&ethertype.to_be_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// Destination, source, type and payload of a frame - `None` if it is shorter than a header.
pub fn parse_ethernet(frame: &[u8]) -> Option<(Mac, Mac, u16, &[u8])> {
    if frame.len() < 14 {
        return None;
    }
    let destination = frame[0..6].try_into().ok()?;
    let source = frame[6..12].try_into().ok()?;
    Some((
        destination,
        source,
        u16::from_be_bytes([frame[12], frame[13]]),
        &frame[14..],
    ))
}

/// An ARP packet for IPv4 over Ethernet (RFC 826): who asks, and for what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arp {
    pub operation: u16,
    pub sender_mac: Mac,
    pub sender_ip: Ip,
    pub target_mac: Mac,
    pub target_ip: Ip,
}

impl Arp {
    /// "Who has `target_ip`? Tell `sender_ip`" - the target's MAC is not known yet, zeros.
    pub fn request(sender_mac: Mac, sender_ip: Ip, target_ip: Ip) -> Arp {
        Arp {
            operation: ARP_REQUEST,
            sender_mac,
            sender_ip,
            target_mac: [0; 6],
            target_ip,
        }
    }

    /// The 28 bytes: hardware type 1 (Ethernet), protocol type 0x0800 (IPv4), 6 and 4 bytes per address, the operation, the four
    /// addresses.
    pub fn bytes(&self) -> [u8; 28] {
        let mut bytes = [0u8; 28];
        bytes[0..2].copy_from_slice(&1u16.to_be_bytes());
        bytes[2..4].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
        bytes[4] = 6;
        bytes[5] = 4;
        bytes[6..8].copy_from_slice(&self.operation.to_be_bytes());
        bytes[8..14].copy_from_slice(&self.sender_mac);
        bytes[14..18].copy_from_slice(&self.sender_ip);
        bytes[18..24].copy_from_slice(&self.target_mac);
        bytes[24..28].copy_from_slice(&self.target_ip);
        bytes
    }

    /// Reads a packet - `None` if it is too short (a frame is padded to 60 bytes, so *more* than 28 is the normal case) or is
    /// not IPv4 over Ethernet, or is neither a request nor a reply.
    pub fn parse(payload: &[u8]) -> Option<Arp> {
        if payload.len() < 28 {
            return None;
        }
        let hardware = u16::from_be_bytes([payload[0], payload[1]]);
        let protocol = u16::from_be_bytes([payload[2], payload[3]]);
        let operation = u16::from_be_bytes([payload[6], payload[7]]);
        if hardware != 1 || protocol != ETHERTYPE_IPV4 || payload[4] != 6 || payload[5] != 4 {
            return None;
        }
        if operation != ARP_REQUEST && operation != ARP_REPLY {
            return None;
        }
        Some(Arp {
            operation,
            sender_mac: payload[8..14].try_into().ok()?,
            sender_ip: payload[14..18].try_into().ok()?,
            target_mac: payload[18..24].try_into().ok()?,
            target_ip: payload[24..28].try_into().ok()?,
        })
    }
}

/// What is wrong with an IPv4 packet.
#[derive(Debug, PartialEq, Eq)]
pub enum Ipv4Error {
    /// Shorter than a header, or than its own total length.
    TooShort,
    NotIpv4,
    /// The header length field says less than 20 bytes or more than the packet has.
    BadHeaderLength,
    /// The total length field is less than the header.
    BadTotalLength,
    BadChecksum,
    /// A part of a bigger packet: this stack puts no packets together.
    Fragment,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Ipv4Header {
    pub source: Ip,
    pub destination: Ip,
    pub protocol: u8,
    pub ttl: u8,
    pub id: u16,
}

/// An IPv4 packet (RFC 791) without options: 20 bytes of header - version 4, header length 5 words, total length, `id`,
/// "don't fragment", TTL 64, the protocol, the header checksum, the two addresses - and the payload.
pub fn ipv4_packet(source: Ip, destination: Ip, protocol: u8, id: u16, payload: &[u8]) -> Vec<u8> {
    let total = 20 + payload.len();
    let mut packet = Vec::with_capacity(total);
    packet.extend_from_slice(&[0x45, 0]);
    packet.extend_from_slice(&(total as u16).to_be_bytes());
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&[0x40, 0]); // flags: don't fragment; offset 0
    packet.extend_from_slice(&[64, protocol, 0, 0]); // TTL, protocol, checksum (below)
    packet.extend_from_slice(&source);
    packet.extend_from_slice(&destination);
    let sum = checksum(&packet[..20]);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    packet.extend_from_slice(payload);
    packet
}

/// Reads an IPv4 packet: the header and the payload - cut at the *total length* of the header, since a frame is padded.
/// A header whose checksum is not right is thrown away, so is a fragment.
pub fn parse_ipv4(packet: &[u8]) -> Result<(Ipv4Header, &[u8]), Ipv4Error> {
    if packet.len() < 20 {
        return Err(Ipv4Error::TooShort);
    }
    if packet[0] >> 4 != 4 {
        return Err(Ipv4Error::NotIpv4);
    }
    let header_length = usize::from(packet[0] & 0xF) * 4;
    if header_length < 20 || header_length > packet.len() {
        return Err(Ipv4Error::BadHeaderLength);
    }
    let total = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
    if total < header_length {
        return Err(Ipv4Error::BadTotalLength);
    }
    if total > packet.len() {
        return Err(Ipv4Error::TooShort);
    }
    // the checksum of a header with its own checksum in it is 0
    if checksum(&packet[..header_length]) != 0 {
        return Err(Ipv4Error::BadChecksum);
    }
    let flags_and_offset = u16::from_be_bytes([packet[6], packet[7]]);
    if flags_and_offset & 0x2000 != 0 || flags_and_offset & 0x1FFF != 0 {
        return Err(Ipv4Error::Fragment); // "more fragments" set, or not the first piece
    }
    let header = Ipv4Header {
        source: packet[12..16].try_into().map_err(|_| Ipv4Error::TooShort)?,
        destination: packet[16..20].try_into().map_err(|_| Ipv4Error::TooShort)?,
        protocol: packet[9],
        ttl: packet[8],
        id: u16::from_be_bytes([packet[4], packet[5]]),
    };
    Ok((header, &packet[header_length..total]))
}

/// An ICMP echo message (RFC 792): type 8 (request) or 0 (reply), code 0, the checksum over the whole message, an identifier, a
/// sequence number, and the data - which a reply gives back unchanged.
pub fn echo_message(reply: bool, id: u16, sequence: u16, data: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(8 + data.len());
    message.push(if reply { ICMP_ECHO_REPLY } else { ICMP_ECHO_REQUEST });
    message.push(0);
    message.extend_from_slice(&[0, 0]); // checksum (below)
    message.extend_from_slice(&id.to_be_bytes());
    message.extend_from_slice(&sequence.to_be_bytes());
    message.extend_from_slice(data);
    let sum = checksum(&message);
    message[2..4].copy_from_slice(&sum.to_be_bytes());
    message
}

#[derive(Debug, PartialEq, Eq)]
pub struct Echo<'a> {
    pub reply: bool,
    pub id: u16,
    pub sequence: u16,
    pub data: &'a [u8],
}

/// Reads an echo request or reply - `None` for another kind of message, a code other than 0, or a wrong checksum.
pub fn parse_echo(message: &[u8]) -> Option<Echo<'_>> {
    if message.len() < 8 || message[1] != 0 || checksum(message) != 0 {
        return None;
    }
    let reply = match message[0] {
        ICMP_ECHO_REQUEST => false,
        ICMP_ECHO_REPLY => true,
        _ => return None,
    };
    Some(Echo {
        reply,
        id: u16::from_be_bytes([message[4], message[5]]),
        sequence: u16::from_be_bytes([message[6], message[7]]),
        data: &message[8..],
    })
}

/// `"10.0.2.2"` as four bytes - `None` unless it is exactly four decimal numbers 0 to 255 with dots between.
pub fn parse_ip(text: &str) -> Option<Ip> {
    let mut ip = [0u8; 4];
    let mut parts = text.split('.');
    for byte in &mut ip {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *byte = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(ip)
}

/// `52:54:00:12:34:56`
pub fn mac_text(mac: Mac) -> alloc::string::String {
    alloc::format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac[0],
        mac[1],
        mac[2],
        mac[3],
        mac[4],
        mac[5]
    )
}

/// `10.0.2.15`
pub fn ip_text(ip: Ip) -> alloc::string::String {
    alloc::format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

/// What a card has to be able to do for the stack.
pub trait Link {
    fn mac(&self) -> Mac;
    /// Hands one frame (without CRC) to the card.
    fn send(&mut self, frame: &[u8]) -> Result<(), &'static str>;
    /// The next frame that has come, if one has.
    fn receive(&mut self) -> Option<Vec<u8>>;
}

/// The address of this machine and of its surroundings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub ip: Ip,
    pub netmask: Ip,
    pub gateway: Ip,
    /// The name server (chapter 33); 0.0.0.0: none.
    pub dns: Ip,
}

/// What QEMU's user network (`-netdev user`) gives a guest: 10.0.2.15/24, the gateway - which is QEMU itself, and answers ARP and
/// ping - at 10.0.2.2, and a name server at 10.0.2.3. Until chapter 32 this was the address of the kernel; since chapter 33 it is what
/// the stack starts with and falls back to when no DHCP server answers - the address comes from `dhcp::acquire`.
pub const QEMU_USER: Config = Config {
    ip: [10, 0, 2, 15],
    netmask: [255, 255, 255, 0],
    gateway: [10, 0, 2, 2],
    dns: [10, 0, 2, 3],
};

/// What a machine has before DHCP has told it anything: no address. (It may send - from 0.0.0.0, to everybody - and it takes what
/// is sent to everybody.)
pub const UNCONFIGURED: Config = Config {
    ip: [0; 4],
    netmask: [0; 4],
    gateway: [0; 4],
    dns: [0; 4],
};

/// The address that means "every host on this network" (RFC 919): a frame to it goes to the MAC address `ff:ff:ff:ff:ff:ff`.
pub const LIMITED_BROADCAST: Ip = [255; 4];

/// An echo reply that has come.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Reply {
    pub from: Ip,
    pub id: u16,
    pub sequence: u16,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum PingError {
    /// There is no card.
    NoCard,
    /// Nobody answered the ARP request for the address (or its gateway): there is nobody to send to.
    NoRoute,
    /// The card took the frame, but no reply came in time.
    Timeout,
    /// The card did not take the frame.
    Link(&'static str),
}

/// Where a ping is: the ARP wait for the next hop, then the wait for the reply. `Stack::ping_step` moves it on - without
/// waiting itself, so that the lock of the stack can be let go between two steps.
#[derive(Debug)]
pub struct PingJob {
    destination: Ip,
    hop: Ip,
    deadline: u64,
    sequence: Option<u16>,
    sent_at: u64,
}

pub struct Stack<L: Link> {
    link: L,
    config: Config,
    /// MAC addresses learned: the oldest first.
    cache: Vec<(Ip, Mac)>,
    next_id: u16,
    next_sequence: u16,
    /// The sockets (chapter 31).
    pub sockets: SocketTable,
    /// The TCP connections (chapter 32).
    pub tcp: TcpTable,
    /// Time as of the last look at the card, in milliseconds (`uptime_ms`) - what the connections' timers are measured by.
    now: u64,
    /// The echo replies that came and have not been looked at by a ping yet: somebody else may have been polling the card (the
    /// thread of the network, since chapter 32), and the reply must not be lost with that.
    echoes: Vec<Reply>,
    /// The next hop that was last asked for by ARP, and when.
    arp_asked: Option<(Ip, u64)>,
    /// Frames and packets that were thrown away as no good (a wrong checksum, a wrong length ...).
    pub dropped: u64,
}

impl<L: Link> Stack<L> {
    pub fn new(link: L, config: Config) -> Stack<L> {
        Stack {
            link,
            config,
            cache: Vec::new(),
            next_id: 1,
            next_sequence: 1,
            sockets: SocketTable::new(),
            tcp: TcpTable::new(),
            now: 0,
            echoes: Vec::new(),
            arp_asked: None,
            dropped: 0,
        }
    }

    pub fn link(&self) -> &L {
        &self.link
    }

    pub fn config(&self) -> Config {
        self.config
    }

    /// Takes another address (chapter 33: what DHCP said). What was learned about MAC addresses stays: it does not depend on ours.
    pub fn set_config(&mut self, config: Config) {
        self.config = config;
    }

    /// Who a packet for `destination` goes to first: itself, if it is in the own network (the same address under the mask),
    /// otherwise the gateway.
    pub fn next_hop(&self, destination: Ip) -> Ip {
        let same_network =
            (0..4).all(|i| destination[i] & self.config.netmask[i] == self.config.ip[i] & self.config.netmask[i]);
        if same_network { destination } else { self.config.gateway }
    }

    pub fn cached(&self, ip: Ip) -> Option<Mac> {
        self.cache.iter().find(|entry| entry.0 == ip).map(|entry| entry.1)
    }

    fn learn(&mut self, ip: Ip, mac: Mac) {
        self.cache.retain(|entry| entry.0 != ip);
        if self.cache.len() == ARP_CACHE {
            self.cache.remove(0); // the oldest
        }
        self.cache.push((ip, mac));
    }

    fn send_frame(&mut self, destination: Mac, ethertype: u16, payload: &[u8]) -> Result<(), &'static str> {
        let frame = ethernet_frame(destination, self.link.mac(), ethertype, payload);
        self.link.send(&frame)
    }

    fn send_arp_request(&mut self, target: Ip) -> Result<(), &'static str> {
        let request = Arp::request(self.link.mac(), self.config.ip, target);
        self.send_frame(BROADCAST, ETHERTYPE_ARP, &request.bytes())
    }

    /// Looks at every frame the card has: answers what has to be answered (an ARP request for us, an echo request to us), learns
    /// MAC addresses, and returns the echo replies that came.
    pub fn poll(&mut self) -> Vec<Reply> {
        self.poll_at(time::uptime_ms())
    }

    /// The same at the time `now` (milliseconds) - the tests that need a time of their own.
    pub fn poll_at(&mut self, now: u64) -> Vec<Reply> {
        self.now = now;
        let mut replies = Vec::new();
        while let Some(frame) = self.link.receive() {
            if let Some(reply) = self.handle(&frame) {
                replies.push(reply);
                if self.echoes.len() == 16 {
                    self.echoes.remove(0);
                }
                self.echoes.push(reply);
            }
        }
        replies
    }

    /// Everything the stack does by itself: the card is looked at, and the timers of the TCP connections are looked at - a segment
    /// that was not acknowledged in time goes out again, a connection in `TIME-WAIT` ends.
    pub fn service(&mut self, now: u64) {
        self.poll_at(now);
        self.tcp.tick(now);
        self.tcp_flush();
    }

    /// Sends what the TCP table has made: a segment to this machine itself (its own address, or 127.x.y.z) goes straight into the
    /// table again - there is no card for it - and any other into an IPv4 packet and a frame, if the MAC address of the next hop is
    /// known (if not, it is asked for, and the segment is lost: TCP sends it again, which is what its timer is for).
    pub fn tcp_flush(&mut self) {
        // a segment to ourselves makes an answer, which is a segment to ourselves ...: bounded, so that a mistake cannot loop for ever
        for _ in 0..1000 {
            let outgoing = self.tcp.take_out();
            if outgoing.is_empty() {
                return;
            }
            for segment in outgoing {
                if segment.destination == self.config.ip || segment.destination[0] == 127 {
                    self.tcp
                        .input(segment.source, segment.destination, &segment.segment, self.now);
                    continue;
                }
                let hop = self.next_hop(segment.destination);
                let Some(mac) = self.cached(hop) else {
                    let _ = self.ask_for(hop, self.now);
                    continue;
                };
                let id = self.next_id;
                self.next_id = self.next_id.wrapping_add(1);
                let packet = ipv4_packet(
                    segment.source,
                    segment.destination,
                    tcp::PROTOCOL_TCP,
                    id,
                    &segment.segment,
                );
                let _ = self.send_frame(mac, ETHERTYPE_IPV4, &packet);
            }
        }
    }

    /// Runs `f` on the TCP table, at the time `now`, and sends what that made.
    pub fn tcp_do<T>(&mut self, now: u64, f: impl FnOnce(&mut TcpTable) -> T) -> T {
        self.now = now;
        let result = f(&mut self.tcp);
        self.tcp_flush();
        result
    }

    /// The address a connection to `destination` is made from: the destination itself for this machine's own addresses (the loopback
    /// network, 127.x.y.z, and the address of the card), otherwise the address of the card.
    pub fn local_address_for(&self, destination: Ip) -> Ip {
        if destination[0] == 127 || destination == self.config.ip {
            destination
        } else {
            self.config.ip
        }
    }

    /// `Ok(true)` if a packet to `destination` can go now - it is this machine, or the MAC address of the next hop is known;
    /// `Ok(false)` if that address has just been asked for (again every 100 ms).
    pub fn route_ready(&mut self, destination: Ip, now: u64) -> Result<bool, TcpError> {
        if destination == self.config.ip || destination[0] == 127 {
            return Ok(true);
        }
        let hop = self.next_hop(destination);
        if self.cached(hop).is_some() {
            return Ok(true);
        }
        self.ask_for(hop, now).map_err(TcpError::Link)?;
        Ok(false)
    }

    fn handle(&mut self, frame: &[u8]) -> Option<Reply> {
        let Some((destination, source, ethertype, payload)) = parse_ethernet(frame) else {
            self.dropped += 1;
            return None;
        };
        // the card lets in what is for its address and what is for everybody; anything else is not for us
        if destination != self.link.mac() && destination != BROADCAST {
            return None;
        }
        match ethertype {
            ETHERTYPE_ARP => {
                let Some(arp) = Arp::parse(payload) else {
                    self.dropped += 1;
                    return None;
                };
                // a request for our address, or the reply to ours: the sender's pair is true, and kept
                if arp.operation == ARP_REPLY && arp.target_ip == self.config.ip {
                    self.learn(arp.sender_ip, arp.sender_mac);
                } else if arp.operation == ARP_REQUEST && arp.target_ip == self.config.ip {
                    self.learn(arp.sender_ip, arp.sender_mac);
                    let reply = Arp {
                        operation: ARP_REPLY,
                        sender_mac: self.link.mac(),
                        sender_ip: self.config.ip,
                        target_mac: arp.sender_mac,
                        target_ip: arp.sender_ip,
                    };
                    let _ = self.send_frame(arp.sender_mac, ETHERTYPE_ARP, &reply.bytes());
                }
                None
            }
            ETHERTYPE_IPV4 => {
                let (header, body) = match parse_ipv4(payload) {
                    Ok(parsed) => parsed,
                    Err(_) => {
                        self.dropped += 1;
                        return None;
                    }
                };
                // for us - or, for UDP only, for everybody: what a DHCP server answers to a client without an address
                let for_everybody = header.destination == LIMITED_BROADCAST && header.protocol == udp::PROTOCOL_UDP;
                if header.destination != self.config.ip && !for_everybody {
                    return None;
                }
                if header.protocol == udp::PROTOCOL_UDP {
                    match udp::parse_udp(header.source, header.destination, body) {
                        Ok((from_port, to_port, data)) => self.sockets.deliver(
                            to_port,
                            Datagram {
                                from: header.source,
                                from_port,
                                data: data.to_vec(),
                            },
                        ),
                        Err(_) => self.dropped += 1,
                    }
                    return None;
                }
                if header.protocol == tcp::PROTOCOL_TCP {
                    self.tcp.input(header.source, header.destination, body, self.now);
                    self.tcp_flush();
                    return None;
                }
                if header.protocol != PROTOCOL_ICMP {
                    return None;
                }
                let Some(echo) = parse_echo(body) else {
                    self.dropped += 1;
                    return None;
                };
                if echo.reply {
                    return Some(Reply {
                        from: header.source,
                        id: echo.id,
                        sequence: echo.sequence,
                    });
                }
                // somebody pings us: the same data back, as a reply, to the address the frame came from
                let message = echo_message(true, echo.id, echo.sequence, echo.data);
                let id = self.next_id;
                self.next_id = self.next_id.wrapping_add(1);
                let packet = ipv4_packet(self.config.ip, header.source, PROTOCOL_ICMP, id, &message);
                let _ = self.send_frame(source, ETHERTYPE_IPV4, &packet);
                None
            }
            _ => None,
        }
    }

    /// Asks for the MAC address of `hop` unless that was done less than 100 ms ago.
    fn ask_for(&mut self, hop: Ip, now: u64) -> Result<(), &'static str> {
        if let Some((asked, at)) = self.arp_asked {
            if asked == hop && now < at + 100 {
                return Ok(());
            }
        }
        self.send_arp_request(hop)?;
        self.arp_asked = Some((hop, now));
        Ok(())
    }

    /// Starts a ping to `destination`.
    pub fn ping_start(&self, destination: Ip, timeout_ms: u64, now: u64) -> PingJob {
        PingJob {
            destination,
            hop: self.next_hop(destination),
            deadline: now + timeout_ms,
            sequence: None,
            sent_at: 0,
        }
    }

    /// One look at the card and what follows from it: `None` while the ping goes on - the MAC address of the next hop is asked for
    /// (again every 100 ms), the echo request sent, the reply waited for - and `Some(result)` at the end (the milliseconds the
    /// reply took, `NoRoute` or `Timeout`). `now` is `uptime_ms`.
    pub fn ping_step(&mut self, job: &mut PingJob, now: u64) -> Option<Result<u64, PingError>> {
        self.poll();
        for reply in core::mem::take(&mut self.echoes) {
            if job.sequence == Some(reply.sequence) && reply.from == job.destination && reply.id == PING_ID {
                return Some(Ok(time::uptime_ms().saturating_sub(job.sent_at)));
            }
        }
        if job.sequence.is_none() {
            let Some(mac) = self.cached(job.hop) else {
                if now >= job.deadline {
                    return Some(Err(PingError::NoRoute));
                }
                return self
                    .ask_for(job.hop, now)
                    .err()
                    .map(|problem| Err(PingError::Link(problem)));
            };
            let sequence = self.next_sequence;
            self.next_sequence = self.next_sequence.wrapping_add(1);
            let data: Vec<u8> = (0..PING_DATA as u8).collect();
            let message = echo_message(false, PING_ID, sequence, &data);
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            let packet = ipv4_packet(self.config.ip, job.destination, PROTOCOL_ICMP, id, &message);
            if let Err(problem) = self.send_frame(mac, ETHERTYPE_IPV4, &packet) {
                return Some(Err(PingError::Link(problem)));
            }
            job.sequence = Some(sequence);
            job.sent_at = time::uptime_ms();
            return self.ping_step(job, now); // a reply may be there already
        }
        if now >= job.deadline {
            return Some(Err(PingError::Timeout));
        }
        None
    }

    /// One echo request to `destination` and the wait for its reply: the milliseconds it took. `pause` is called between two looks
    /// at the card - the kernel sleeps a millisecond there.
    pub fn ping(&mut self, destination: Ip, timeout_ms: u64, pause: &mut dyn FnMut()) -> Result<u64, PingError> {
        let mut job = self.ping_start(destination, timeout_ms, time::uptime_ms());
        loop {
            if let Some(result) = self.ping_step(&mut job, time::uptime_ms()) {
                return result;
            }
            pause();
        }
    }

    /// One try to send `data` as a datagram from socket `id` to `destination`:`port`. `Ok(true)`: it is sent. `Ok(false)`: the MAC address of
    /// the next hop is not known yet, it has been asked for (again every 100 ms) - try again after a moment. A socket without a port
    /// gets the next free one, as on Linux. A datagram to this machine's own address, or to 127.x.y.z, does not touch the card: it goes
    /// into the queue of the socket that has the port (the sender shows as the address it was sent to).
    pub fn udp_send_step(
        &mut self,
        id: u32,
        destination: Ip,
        port: u16,
        data: &[u8],
        now: u64,
    ) -> Result<bool, SocketError> {
        if port == 0 {
            return Err(SocketError::BadPort);
        }
        if data.len() > udp::MAX_DATA {
            return Err(SocketError::TooLong);
        }
        let source_port = match self.sockets.port(id) {
            Some(port) => port,
            None => self.sockets.bind(id, 0)?,
        };
        if destination == self.config.ip || destination[0] == 127 {
            self.sockets.deliver(
                port,
                Datagram {
                    from: destination,
                    from_port: source_port,
                    data: data.to_vec(),
                },
            );
            return Ok(true);
        }
        // a datagram to everybody goes to every MAC address: there is nobody to ask
        let mac = if destination == LIMITED_BROADCAST {
            BROADCAST
        } else {
            let hop = self.next_hop(destination);
            let Some(mac) = self.cached(hop) else {
                self.ask_for(hop, now).map_err(SocketError::Link)?;
                return Ok(false);
            };
            mac
        };
        let segment = udp::udp_datagram(self.config.ip, destination, source_port, port, data);
        let ip_id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let packet = ipv4_packet(self.config.ip, destination, udp::PROTOCOL_UDP, ip_id, &segment);
        self.send_frame(mac, ETHERTYPE_IPV4, &packet)
            .map_err(SocketError::Link)?;
        Ok(true)
    }
}

/// The stack of this machine, once `init` has found a card.
static NET: Mutex<Option<Stack<E1000>>> = Mutex::new(None);

/// Finds the card and starts the stack with the QEMU address.
pub fn init() -> Result<(), &'static str> {
    let mut net = NET.lock();
    if net.is_some() {
        return Err("the network is set up already");
    }
    *net = Some(Stack::new(E1000::start()?, QEMU_USER));
    drop(net);
    // the thread of the network belongs to the stack: started here, it cannot be forgotten by one of the two boots (bug #37)
    start_worker();
    // and the address is asked for here too (chapter 33); if nobody answers, the stack keeps the address of QEMU's user network
    let _ = configure_by_dhcp();
    Ok(())
}

/// What the DHCP server gave, if one did (`None`: the stack has the static address `QEMU_USER`).
static LEASE: Mutex<Option<Lease>> = Mutex::new(None);

pub fn lease() -> Option<Lease> {
    *LEASE.lock()
}

/// Asks the network for an address (`dhcp::acquire`) and gives it to the stack. While the exchange runs the stack has no address -
/// that is what the protocol is for; if nobody answers it gets the one of QEMU's user network back, and the error says why.
pub fn configure_by_dhcp() -> Result<Lease, DhcpError> {
    let mac = with_stack(|stack| {
        stack.set_config(UNCONFIGURED);
        stack.link().mac()
    })
    .ok_or(DhcpError::Socket(SocketError::NoCard))?;
    // a transaction number that differs from boot to boot and from machine to machine: the last bytes of the MAC address and the time
    let xid = u32::from_be_bytes([mac[2], mac[3], mac[4], mac[5]]) ^ (time::uptime_ms() as u32);
    let result = dhcp::acquire(mac, xid);
    match &result {
        Ok(lease) => {
            with_stack(|stack| stack.set_config(lease.config));
            *LEASE.lock() = Some(*lease);
        }
        Err(_) => {
            with_stack(|stack| stack.set_config(QEMU_USER));
            *LEASE.lock() = None;
        }
    }
    result
}

/// What `netinfo` shows.
pub struct Info {
    pub mac: Mac,
    pub link_up: bool,
    pub config: Config,
    pub sent: u64,
    pub received: u64,
    pub dropped: u64,
    pub location: Option<crate::pci::Location>,
}

pub fn info() -> Option<Info> {
    let net = NET.lock();
    let stack = net.as_ref()?;
    Some(Info {
        mac: stack.link().mac(),
        link_up: stack.link().link_up(),
        config: stack.config(),
        sent: stack.link().tx_frames,
        received: stack.link().rx_frames,
        dropped: stack.dropped,
        location: E1000::pci_location(),
    })
}

/// One ping to `destination` over the card. The lock of the stack is let go between two looks at the card, so other threads - another
/// ping, `netinfo`, a socket - are not kept waiting while this one waits for its reply.
pub fn ping(destination: Ip, timeout_ms: u64) -> Result<u64, PingError> {
    let mut job = {
        let net = NET.lock();
        net.as_ref()
            .ok_or(PingError::NoCard)?
            .ping_start(destination, timeout_ms, time::uptime_ms())
    };
    loop {
        {
            let mut net = NET.lock();
            let stack = net.as_mut().ok_or(PingError::NoCard)?;
            if let Some(result) = stack.ping_step(&mut job, time::uptime_ms()) {
                return result;
            }
        }
        time::sleep_ms(1);
    }
}

/// Starts the thread of the network: every few milliseconds it looks at the card and at the timers of the TCP connections, so that a
/// connection goes on - an acknowledgement is answered, a segment that was lost is sent again, a connection that the program has closed
/// is finished - whether a program is in a call or not.
pub fn start_worker() {
    task::spawn("net", || {
        loop {
            with_stack(|stack| stack.service(time::uptime_ms()));
            time::sleep_ms(1);
        }
    });
}

/// How many UDP sockets exist - for the shell command `sockets` and the tests that look for leaks.
pub fn socket_count() -> usize {
    with_stack(|stack| stack.sockets.count()).unwrap_or(0)
}

/// How many TCP sockets exist (those that are closed and wait out their `TIME-WAIT` too).
pub fn tcp_count() -> usize {
    with_stack(|stack| stack.tcp.count()).unwrap_or(0)
}

/// Runs `f` on the stack, if there is one. (The lock is held meanwhile: `f` must not wait.)
pub fn with_stack<T>(f: impl FnOnce(&mut Stack<E1000>) -> T) -> Option<T> {
    NET.lock().as_mut().map(f)
}

/// The MAC address the stack has for `ip` - for the tests.
#[cfg(test)]
pub fn cached(ip: Ip) -> Option<Mac> {
    NET.lock().as_ref()?.cached(ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::VecDeque;
    use alloc::string::String;
    use alloc::vec;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    // The byte strings below were made by a separate implementation (a few lines of Python, written for this chapter), not by
    // the functions they test.
    const US: Mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    const GATEWAY_MAC: Mac = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
    const ARP_REQUEST_BYTES: &str = "00010800060400015254001234560a00020f0000000000000a000202";
    const ECHO_REQUEST_BYTES: &str = "0800ada459590001000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const IPV4_HEADER_BYTES: &str = "4500003c123440004001107d0a00020f0a000202";

    #[test_case]
    fn the_checksum_is_the_one_of_rfc_1071() {
        // RFC 1071, section 3: the bytes 00 01 f2 03 f4 f5 f6 f7 sum to 0xddf2, and the checksum is its complement
        assert_eq!(checksum(&hex("0001f203f4f5f6f7")), 0x220d);
        assert_eq!(
            checksum(&hex("0001f2")),
            0x0dfe,
            "an odd last byte is the high byte of a last number"
        );
        assert_eq!(checksum(&[]), 0xFFFF);
        assert_eq!(checksum(&[0xFF; 4]), 0, "the carry goes around");
        // a block with its own checksum added sums to zero
        let mut block = hex("0001f203f4f5f6f7");
        block.extend_from_slice(&0x220du16.to_be_bytes());
        assert_eq!(checksum(&block), 0);
    }

    #[test_case]
    fn an_ethernet_frame_is_cut_into_its_parts() {
        let frame = ethernet_frame(BROADCAST, US, ETHERTYPE_ARP, &[1, 2, 3]);
        assert_eq!(&frame[..14], &hex("ffffffffffff5254001234560806")[..]);
        assert_eq!(
            parse_ethernet(&frame),
            Some((BROADCAST, US, ETHERTYPE_ARP, &[1u8, 2, 3][..]))
        );
        assert_eq!(parse_ethernet(&frame[..13]), None, "shorter than a header");
    }

    #[test_case]
    fn an_arp_request_is_28_bytes_and_comes_back_out_as_it_went_in() {
        let request = Arp::request(US, [10, 0, 2, 15], [10, 0, 2, 2]);
        assert_eq!(request.bytes().to_vec(), hex(ARP_REQUEST_BYTES));
        assert_eq!(Arp::parse(&request.bytes()), Some(request));
        // the card pads a frame to 60 bytes: more than 28 is the normal case
        let mut padded = request.bytes().to_vec();
        padded.resize(46, 0);
        assert_eq!(Arp::parse(&padded), Some(request));
        assert_eq!(Arp::parse(&request.bytes()[..27]), None);
        let mut other_hardware = request.bytes();
        other_hardware[1] = 6; // hardware type 6: not Ethernet
        assert_eq!(Arp::parse(&other_hardware), None);
        let mut other_operation = request.bytes();
        other_operation[7] = 3;
        assert_eq!(Arp::parse(&other_operation), None);
    }

    #[test_case]
    fn an_ipv4_header_has_the_right_bytes_and_a_checksum_that_checks() {
        let echo = hex(ECHO_REQUEST_BYTES);
        let packet = ipv4_packet([10, 0, 2, 15], [10, 0, 2, 2], PROTOCOL_ICMP, 0x1234, &echo);
        assert_eq!(&packet[..20], &hex(IPV4_HEADER_BYTES)[..]);
        assert_eq!(&packet[20..], &echo[..]);
        let (header, payload) = parse_ipv4(&packet).unwrap();
        assert_eq!(
            header,
            Ipv4Header {
                source: [10, 0, 2, 15],
                destination: [10, 0, 2, 2],
                protocol: 1,
                ttl: 64,
                id: 0x1234
            }
        );
        assert_eq!(payload, &echo[..]);
    }

    #[test_case]
    fn a_packet_that_is_no_good_is_refused_for_the_right_reason() {
        let packet = ipv4_packet([10, 0, 2, 2], [10, 0, 2, 15], PROTOCOL_ICMP, 7, &[0; 12]);
        // padding behind the packet is cut off by the total length
        let mut padded = packet.clone();
        padded.extend_from_slice(&[0; 14]);
        assert_eq!(parse_ipv4(&padded).unwrap().1.len(), 12);
        assert_eq!(parse_ipv4(&packet[..19]).err(), Some(Ipv4Error::TooShort));
        assert_eq!(
            parse_ipv4(&packet[..30]).err(),
            Some(Ipv4Error::TooShort),
            "shorter than its total length"
        );
        let mut flipped = packet.clone();
        flipped[8] ^= 1; // the TTL: the header checksum no longer fits
        assert_eq!(parse_ipv4(&flipped).err(), Some(Ipv4Error::BadChecksum));
        let mut version_6 = packet.clone();
        version_6[0] = 0x65;
        assert_eq!(parse_ipv4(&version_6).err(), Some(Ipv4Error::NotIpv4));
        let mut short_header = packet.clone();
        short_header[0] = 0x44; // header length 4 words = 16 bytes
        assert_eq!(parse_ipv4(&short_header).err(), Some(Ipv4Error::BadHeaderLength));
        // a fragment, with a header checksum that fits again
        let mut fragment = packet.clone();
        fragment[6] = 0x20; // "more fragments"
        fragment[10] = 0;
        fragment[11] = 0;
        let sum = checksum(&fragment[..20]);
        fragment[10..12].copy_from_slice(&sum.to_be_bytes());
        assert_eq!(parse_ipv4(&fragment).err(), Some(Ipv4Error::Fragment));
    }

    #[test_case]
    fn an_echo_message_has_the_right_bytes_and_is_read_back() {
        let data: Vec<u8> = (0..32).collect();
        let request = echo_message(false, 0x5959, 1, &data);
        assert_eq!(request, hex(ECHO_REQUEST_BYTES));
        assert_eq!(
            parse_echo(&request),
            Some(Echo {
                reply: false,
                id: 0x5959,
                sequence: 1,
                data: &data
            })
        );
        let reply = echo_message(true, 0x5959, 1, &data);
        assert_eq!(reply[0], 0);
        assert!(parse_echo(&reply).unwrap().reply);
        let mut damaged = request.clone();
        damaged[20] ^= 0x10;
        assert_eq!(parse_echo(&damaged), None, "a changed byte: the checksum is wrong");
        let mut other_code = echo_message(false, 1, 1, &[]);
        other_code[1] = 1;
        assert_eq!(parse_echo(&other_code), None);
        assert_eq!(parse_echo(&request[..7]), None);
    }

    #[test_case]
    fn an_address_is_four_numbers_with_dots() {
        assert_eq!(parse_ip("10.0.2.2"), Some([10, 0, 2, 2]));
        assert_eq!(parse_ip("255.255.255.255"), Some([255; 4]));
        for bad in [
            "",
            "10.0.2",
            "10.0.2.2.1",
            "10.0.2.256",
            "10.0.2.",
            "10..2.2",
            "a.b.c.d",
            "10.0.2.-1",
            "10.0.2.+1",
            " 10.0.2.2",
        ] {
            assert_eq!(parse_ip(bad), None, "{:?}", bad);
        }
        assert_eq!(ip_text([10, 0, 2, 15]), "10.0.2.15");
        assert_eq!(mac_text(US), "52:54:00:12:34:56");
    }

    // ---- the stack on a stand-in for the card

    /// A card that is a wire to nobody: it keeps what was sent, and hands out what the test put in - and, if `gateway` is set,
    /// answers like a gateway at 10.0.2.2 would (ARP and echo).
    struct Wire {
        sent: Vec<Vec<u8>>,
        inbox: VecDeque<Vec<u8>>,
        gateway: bool,
        answers_echo: bool,
        /// frames that come in as soon as an IPv4 frame is sent
        strays: Vec<Vec<u8>>,
    }

    impl Wire {
        fn new(gateway: bool) -> Wire {
            Wire {
                sent: Vec::new(),
                inbox: VecDeque::new(),
                gateway,
                answers_echo: true,
                strays: Vec::new(),
            }
        }
    }

    impl Link for Wire {
        fn mac(&self) -> Mac {
            US
        }

        fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
            self.sent.push(frame.to_vec());
            if !self.gateway {
                return Ok(());
            }
            let (_, _, ethertype, payload) = parse_ethernet(frame).unwrap();
            if ethertype == ETHERTYPE_ARP {
                let arp = Arp::parse(payload).unwrap();
                if arp.operation == ARP_REQUEST && arp.target_ip == [10, 0, 2, 2] {
                    let reply = Arp {
                        operation: ARP_REPLY,
                        sender_mac: GATEWAY_MAC,
                        sender_ip: [10, 0, 2, 2],
                        target_mac: arp.sender_mac,
                        target_ip: arp.sender_ip,
                    };
                    self.inbox
                        .push_back(ethernet_frame(US, GATEWAY_MAC, ETHERTYPE_ARP, &reply.bytes()));
                }
            } else if ethertype == ETHERTYPE_IPV4 {
                self.inbox.extend(self.strays.drain(..));
            }
            if ethertype == ETHERTYPE_IPV4 && self.answers_echo {
                let (header, body) = parse_ipv4(payload).unwrap();
                let echo = parse_echo(body).unwrap();
                let message = echo_message(true, echo.id, echo.sequence, echo.data);
                let packet = ipv4_packet(header.destination, header.source, PROTOCOL_ICMP, 99, &message);
                self.inbox
                    .push_back(ethernet_frame(US, GATEWAY_MAC, ETHERTYPE_IPV4, &packet));
            }
            Ok(())
        }

        fn receive(&mut self) -> Option<Vec<u8>> {
            self.inbox.pop_front()
        }
    }

    fn stack(gateway: bool) -> Stack<Wire> {
        Stack::new(Wire::new(gateway), QEMU_USER)
    }

    fn sent_kinds(stack: &Stack<Wire>) -> Vec<u16> {
        stack
            .link()
            .sent
            .iter()
            .map(|frame| parse_ethernet(frame).unwrap().2)
            .collect()
    }

    #[test_case]
    fn an_arp_request_for_our_address_is_answered_and_remembered() {
        let mut stack = stack(false);
        let asker = [0x02, 0, 0, 0, 0, 0x09];
        let request = Arp::request(asker, [10, 0, 2, 9], [10, 0, 2, 15]);
        stack
            .link
            .inbox
            .push_back(ethernet_frame(BROADCAST, asker, ETHERTYPE_ARP, &request.bytes()));
        stack.poll();
        assert_eq!(stack.link().sent.len(), 1);
        let (to, from, ethertype, payload) = parse_ethernet(&stack.link().sent[0]).unwrap();
        assert_eq!((to, from, ethertype), (asker, US, ETHERTYPE_ARP));
        assert_eq!(
            Arp::parse(payload),
            Some(Arp {
                operation: ARP_REPLY,
                sender_mac: US,
                sender_ip: [10, 0, 2, 15],
                target_mac: asker,
                target_ip: [10, 0, 2, 9]
            })
        );
        assert_eq!(stack.cached([10, 0, 2, 9]), Some(asker));
    }

    #[test_case]
    fn an_arp_request_for_another_address_is_left_alone() {
        let mut stack = stack(false);
        let request = Arp::request([2, 0, 0, 0, 0, 9], [10, 0, 2, 9], [10, 0, 2, 77]);
        stack.link.inbox.push_back(ethernet_frame(
            BROADCAST,
            [2, 0, 0, 0, 0, 9],
            ETHERTYPE_ARP,
            &request.bytes(),
        ));
        stack.poll();
        assert!(stack.link().sent.is_empty());
        assert_eq!(
            stack.cached([10, 0, 2, 9]),
            None,
            "a request for somebody else says nothing we may believe"
        );
    }

    #[test_case]
    fn an_echo_request_to_us_gets_the_same_data_back() {
        let mut stack = stack(false);
        let asker = [2, 0, 0, 0, 0, 9];
        let message = echo_message(false, 0x1111, 5, b"hello");
        let packet = ipv4_packet([10, 0, 2, 9], [10, 0, 2, 15], PROTOCOL_ICMP, 3, &message);
        stack
            .link
            .inbox
            .push_back(ethernet_frame(US, asker, ETHERTYPE_IPV4, &packet));
        assert_eq!(stack.poll(), []);
        let (to, _, ethertype, payload) = parse_ethernet(&stack.link().sent[0]).unwrap();
        assert_eq!((to, ethertype), (asker, ETHERTYPE_IPV4));
        let (header, body) = parse_ipv4(payload).unwrap();
        assert_eq!((header.source, header.destination), ([10, 0, 2, 15], [10, 0, 2, 9]));
        assert_eq!(
            parse_echo(body),
            Some(Echo {
                reply: true,
                id: 0x1111,
                sequence: 5,
                data: b"hello"
            })
        );
    }

    #[test_case]
    fn what_is_not_for_us_or_not_good_is_thrown_away_and_counted_or_left() {
        let mut stack = stack(false);
        let message = echo_message(false, 1, 1, b"x");
        let to_us = ipv4_packet([10, 0, 2, 9], [10, 0, 2, 15], PROTOCOL_ICMP, 1, &message);
        let to_others = ipv4_packet([10, 0, 2, 9], [10, 0, 2, 16], PROTOCOL_ICMP, 1, &message);
        let mut bad_header = to_us.clone();
        bad_header[8] ^= 1;
        let mut bad_message = to_us.clone();
        let last = bad_message.len() - 1;
        bad_message[last] ^= 1; // the data: the ICMP checksum no longer fits
        for (destination, packet) in [
            (US, &to_others),
            (US, &bad_header),
            (US, &bad_message),
            ([9; 6], &to_us),
        ] {
            stack
                .link
                .inbox
                .push_back(ethernet_frame(destination, [2; 6], ETHERTYPE_IPV4, packet));
        }
        stack.link.inbox.push_back(vec![0; 5]); // not even an Ethernet header
        stack.poll();
        assert!(stack.link().sent.is_empty(), "not one of them gets an answer");
        assert_eq!(
            stack.dropped, 3,
            "a bad header, a bad message, a frame too short - the other two are no mistake"
        );
    }

    #[test_case]
    fn a_ping_asks_for_the_gateways_address_once_and_then_knows_it() {
        let mut stack = stack(true);
        assert!(stack.ping([10, 0, 2, 2], 500, &mut || ()).is_ok());
        assert_eq!(stack.cached([10, 0, 2, 2]), Some(GATEWAY_MAC));
        assert_eq!(
            sent_kinds(&stack),
            [ETHERTYPE_ARP, ETHERTYPE_IPV4],
            "an ARP request, then the echo request"
        );
        assert!(stack.ping([10, 0, 2, 2], 500, &mut || ()).is_ok());
        assert_eq!(
            sent_kinds(&stack),
            [ETHERTYPE_ARP, ETHERTYPE_IPV4, ETHERTYPE_IPV4],
            "the second asks nobody"
        );
        let (to, ..) = parse_ethernet(&stack.link().sent[1]).unwrap();
        assert_eq!(to, GATEWAY_MAC);
    }

    #[test_case]
    fn an_address_outside_the_network_goes_through_the_gateway() {
        let mut stack = stack(true);
        assert_eq!(stack.next_hop([10, 0, 2, 77]), [10, 0, 2, 77]);
        assert_eq!(stack.next_hop([93, 184, 216, 34]), [10, 0, 2, 2]);
        assert!(stack.ping([93, 184, 216, 34], 500, &mut || ()).is_ok());
        let (to, _, _, payload) = parse_ethernet(&stack.link().sent[1]).unwrap();
        let (header, _) = parse_ipv4(payload).unwrap();
        assert_eq!(
            (to, header.destination),
            (GATEWAY_MAC, [93, 184, 216, 34]),
            "the gateway's MAC, the far address inside"
        );
    }

    #[test_case]
    fn nobody_answering_the_arp_request_is_no_route_and_nobody_answering_the_echo_is_a_timeout() {
        let mut silent = stack(false);
        assert_eq!(silent.ping([10, 0, 2, 2], 250, &mut || ()), Err(PingError::NoRoute));
        let asked = sent_kinds(&silent);
        assert!(
            asked.len() >= 2 && asked.iter().all(|&kind| kind == ETHERTYPE_ARP),
            "asked again every 100 ms: {:?}",
            asked
        );
        let mut deaf = stack(true);
        deaf.link.answers_echo = false;
        assert_eq!(deaf.ping([10, 0, 2, 2], 50, &mut || ()), Err(PingError::Timeout));
    }

    #[test_case]
    fn a_reply_with_another_identifier_or_sequence_is_not_ours() {
        let mut stack = stack(true);
        stack.link.answers_echo = false; // the only replies are the two strays below
        stack.cache.push(([10, 0, 2, 2], GATEWAY_MAC));
        // two stray replies come in right after our request: one with another sequence number, one with another identifier
        for (id, sequence) in [(PING_ID, 4000), (0x1234, 1)] {
            let message = echo_message(true, id, sequence, b"x");
            let packet = ipv4_packet([10, 0, 2, 2], [10, 0, 2, 15], PROTOCOL_ICMP, 5, &message);
            stack
                .link
                .strays
                .push(ethernet_frame(US, GATEWAY_MAC, ETHERTYPE_IPV4, &packet));
        }
        assert_eq!(
            stack.ping([10, 0, 2, 2], 60, &mut || ()),
            Err(PingError::Timeout),
            "neither is the answer to our request"
        );
        assert!(
            stack.link().strays.is_empty() && stack.link().inbox.is_empty(),
            "both were read"
        );
    }

    #[test_case]
    fn the_table_of_addresses_keeps_eight_and_forgets_the_oldest() {
        let mut stack = stack(false);
        for last in 1..=9u8 {
            stack.learn([10, 0, 2, last], [2, 0, 0, 0, 0, last]);
        }
        assert_eq!(stack.cached([10, 0, 2, 1]), None);
        assert_eq!(stack.cached([10, 0, 2, 2]), Some([2, 0, 0, 0, 0, 2]));
        assert_eq!(stack.cached([10, 0, 2, 9]), Some([2, 0, 0, 0, 0, 9]));
        stack.learn([10, 0, 2, 2], [2, 0, 0, 0, 0, 0x22]); // news about a known address: replaces, and counts as the newest
        assert_eq!(stack.cached([10, 0, 2, 2]), Some([2, 0, 0, 0, 0, 0x22]));
        assert_eq!(stack.cache.len(), 8);
    }

    // ---- the card: e1000 in QEMU, behind its user network

    fn netinfo_text() -> String {
        let mut out = String::new();
        crate::shell::execute("netinfo", &mut out);
        out
    }

    #[test_case]
    fn the_card_is_found_with_qemus_mac_address_and_a_link() {
        let info = info().expect("the e1000 card");
        assert_eq!(info.mac, US);
        assert!(info.link_up);
        assert_eq!(info.config, QEMU_USER);
        let text = netinfo_text();
        assert!(text.contains("MAC 52:54:00:12:34:56, link up"), "{}", text);
        assert!(text.contains("IP 10.0.2.15/24, gateway 10.0.2.2"), "{}", text);
        assert_eq!(init(), Err("the network is set up already"));
    }

    #[test_case]
    fn qemu_answers_arp_and_ping_for_its_gateway() {
        let milliseconds = ping([10, 0, 2, 2], 1000).expect("a reply from the gateway");
        assert!(milliseconds < 1000);
        assert_eq!(
            cached([10, 0, 2, 2]),
            Some(GATEWAY_MAC),
            "the address QEMU's gateway has"
        );
        let (sent, received) = info().map(|info| (info.sent, info.received)).unwrap();
        assert!(sent >= 2 && received >= 2, "{} sent, {} received", sent, received);
    }

    #[test_case]
    fn three_hundred_pings_go_round_the_rings_many_times() {
        // 8 transmit and 32 receive descriptors: after 300 requests and 300 replies each ring has been round 9 times or more
        let before = info().unwrap();
        for number in 0..300 {
            ping([10, 0, 2, 2], 1000).unwrap_or_else(|error| panic!("ping {} failed: {:?}", number, error));
        }
        let after = info().unwrap();
        assert!(after.sent - before.sent >= 300 && after.received - before.received >= 300);
        assert_eq!(
            after.dropped, before.dropped,
            "nothing the card gave us was thrown away"
        );
    }

    #[test_case]
    fn a_ping_to_an_address_nobody_has_finds_no_route() {
        assert_eq!(ping([10, 0, 2, 77], 300), Err(PingError::NoRoute));
        let mut out = String::new();
        crate::shell::execute("ping 10.0.2.77", &mut out);
        assert_eq!(
            out,
            "no route to 10.0.2.77: nobody answers the ARP request\n1 sent, 0 received\n"
        );
    }

    #[test_case]
    fn the_ping_command_says_what_it_did() {
        let mut out = String::new();
        crate::shell::execute("ping 10.0.2.2", &mut out);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 5, "{}", out);
        for (index, line) in lines[..4].iter().enumerate() {
            assert!(
                line.starts_with(&alloc::format!("reply from 10.0.2.2: seq {}, ", index + 1)),
                "{}",
                line
            );
        }
        assert_eq!(lines[4], "4 sent, 4 received");
        for wrong in ["ping", "ping 10.0.2", "ping 1 2"] {
            let mut out = String::new();
            crate::shell::execute(wrong, &mut out);
            assert!(out.starts_with("ping: "), "{}: {}", wrong, out);
        }
    }

    // ---- UDP on the stack (chapter 31)

    const UDP_RRQ_FRAME_TAIL: &str =
        "4500002c00014000401122b00a00020f0a000202c00000450018a32568656c6c6f2e747874006f6374657400";

    fn udp_stack() -> Stack<Wire> {
        let mut stack = stack(true);
        stack.link.answers_echo = false; // the stand-in would try to read the UDP datagram as an echo request
        stack
    }

    fn udp_frame_to_us(source_port: u16, destination_port: u16, data: &[u8]) -> Vec<u8> {
        let segment = udp::udp_datagram([10, 0, 2, 2], [10, 0, 2, 15], source_port, destination_port, data);
        let packet = ipv4_packet([10, 0, 2, 2], [10, 0, 2, 15], udp::PROTOCOL_UDP, 9, &segment);
        ethernet_frame(US, GATEWAY_MAC, ETHERTYPE_IPV4, &packet)
    }

    #[test_case]
    fn a_datagram_waits_for_the_mac_address_and_then_goes_out_with_the_bytes_of_rfc_768_and_791() {
        let mut stack = udp_stack();
        let id = stack.sockets.open().unwrap();
        let request = b"hello.txt\0octet\0";
        assert_eq!(stack.udp_send_step(id, [10, 0, 2, 2], 69, request, 0), Ok(false));
        assert_eq!(
            sent_kinds(&stack),
            [ETHERTYPE_ARP],
            "the first thing out is the question for the MAC address"
        );
        // asked a moment ago: not asked again before 100 ms are over
        assert_eq!(stack.udp_send_step(id, [10, 0, 2, 2], 69, request, 50), Ok(false));
        assert_eq!(stack.link().sent.len(), 1);
        stack.poll(); // the answer is in the inbox
        assert_eq!(stack.udp_send_step(id, [10, 0, 2, 2], 69, request, 60), Ok(true));
        let frame = &stack.link().sent[1];
        let mut expected = GATEWAY_MAC.to_vec();
        expected.extend_from_slice(&US);
        expected.extend_from_slice(&[0x08, 0x00]);
        expected.extend_from_slice(&hex(UDP_RRQ_FRAME_TAIL));
        assert_eq!(*frame, expected);
        assert_eq!(
            stack.sockets.port(id),
            Some(49152),
            "a socket without a port got the first free one"
        );
    }

    #[test_case]
    fn a_datagram_that_comes_in_is_queued_for_its_port_with_its_sender() {
        let mut stack = udp_stack();
        let id = stack.sockets.open().unwrap();
        stack.sockets.bind(id, 7000).unwrap();
        stack.link.inbox.push_back(udp_frame_to_us(69, 7000, b"data"));
        // padded to the 60 bytes of a short Ethernet frame, as the card gives it
        let mut padded = udp_frame_to_us(70, 7000, b"x");
        padded.resize(60, 0);
        stack.link.inbox.push_back(padded);
        stack.poll();
        assert_eq!(
            stack.sockets.take(id).unwrap(),
            Some(Datagram {
                from: [10, 0, 2, 2],
                from_port: 69,
                data: b"data".to_vec()
            })
        );
        assert_eq!(
            stack.sockets.take(id).unwrap().unwrap().data,
            b"x",
            "the padding is not part of the datagram"
        );
        assert_eq!(stack.dropped, 0);
    }

    #[test_case]
    fn a_datagram_for_nobody_or_with_a_wrong_checksum_is_thrown_away_and_counted() {
        let mut stack = udp_stack();
        let id = stack.sockets.open().unwrap();
        stack.sockets.bind(id, 7000).unwrap();
        stack
            .link
            .inbox
            .push_back(udp_frame_to_us(69, 7001, b"no socket has this port"));
        let mut damaged = udp_frame_to_us(69, 7000, b"damaged");
        let last = damaged.len() - 1;
        damaged[last] ^= 0x40;
        stack.link.inbox.push_back(damaged);
        // a datagram for another IPv4 address is not ours at all
        let segment = udp::udp_datagram([10, 0, 2, 2], [10, 0, 2, 99], 69, 7000, b"x");
        let packet = ipv4_packet([10, 0, 2, 2], [10, 0, 2, 99], udp::PROTOCOL_UDP, 9, &segment);
        stack
            .link
            .inbox
            .push_back(ethernet_frame(US, GATEWAY_MAC, ETHERTYPE_IPV4, &packet));
        stack.poll();
        assert_eq!(stack.sockets.take(id).unwrap(), None);
        assert_eq!(stack.sockets.dropped_no_socket, 1);
        assert_eq!(stack.dropped, 1, "the damaged one");
        assert!(
            stack.link().sent.is_empty(),
            "nobody is told: no ICMP port unreachable here"
        );
    }

    #[test_case]
    fn a_datagram_to_oneself_does_not_touch_the_card() {
        let mut stack = udp_stack();
        let server = stack.sockets.open().unwrap();
        let client = stack.sockets.open().unwrap();
        stack.sockets.bind(server, 7000).unwrap();
        for address in [[127, 0, 0, 1], [127, 1, 2, 3], [10, 0, 2, 15]] {
            assert_eq!(stack.udp_send_step(client, address, 7000, b"hi", 0), Ok(true));
            let datagram = stack.sockets.take(server).unwrap().unwrap();
            assert_eq!(
                (datagram.from, datagram.from_port, &datagram.data[..]),
                (address, 49152, &b"hi"[..])
            );
        }
        assert!(stack.link().sent.is_empty());
    }

    #[test_case]
    fn the_checks_come_before_anything_is_sent() {
        let mut stack = udp_stack();
        let id = stack.sockets.open().unwrap();
        assert_eq!(
            stack.udp_send_step(id, [10, 0, 2, 2], 0, b"x", 0),
            Err(SocketError::BadPort)
        );
        let too_long = vec![0u8; udp::MAX_DATA + 1];
        assert_eq!(
            stack.udp_send_step(id, [10, 0, 2, 2], 9, &too_long, 0),
            Err(SocketError::TooLong)
        );
        assert_eq!(
            stack.udp_send_step(99, [10, 0, 2, 2], 9, b"x", 0),
            Err(SocketError::BadSocket)
        );
        assert!(stack.link().sent.is_empty());
        assert_eq!(
            stack.sockets.port(id),
            None,
            "a refused send did not take a port either"
        );
        let longest = vec![1u8; udp::MAX_DATA];
        assert_eq!(stack.udp_send_step(id, [127, 0, 0, 1], 9, &longest, 0), Ok(true));
    }

    // The IPv4 packets of a connection to the gateway (10.0.2.2 port 7), made by a separate implementation in Python (RFC 791, RFC 9293,
    // RFC 1071): our SYN with the first number 1000, the gateway's SYN+ACK, our ACK, 5 bytes of data, the gateway's ACK and its own data.
    const TCP_SYN_PACKET: &str =
        "4500002c00014000400622bb0a00020f0a000202c0000007000003e800000000600240007c260000020405b4";
    const TCP_SYN_ACK_PACKET: &str =
        "4500002c00094000400622b30a0002020a00020f0007c00000001388000003e96012ffffa88d0000020405b4";
    const TCP_ACK_PACKET: &str = "4500002800024000400622be0a00020f0a000202c0000007000003e90000138950104000804a0000";
    const TCP_DATA_PACKET: &str =
        "4500002d00034000400622b80a00020f0a000202c0000007000003e900001389501840003c6b000068656c6c6f";
    const TCP_GATEWAY_ACK_PACKET: &str =
        "4500002800094000400622b70a0002020a00020f0007c00000001389000003ee5010ffffc0450000";
    const TCP_GATEWAY_DATA_PACKET: &str =
        "4500002d00094000400622b20a0002020a00020f0007c00000001389000003ee5018ffff725c0000776f726c64";
    /// A SYN from the gateway's port 9 to our port 50000, which nobody has.
    const TCP_SYN_TO_NOBODY_PACKET: &str =
        "4500002800094000400622b70a0002020a00020f0009c3500000000000000000500203e8d0900000";

    /// A frame from the gateway with this IPv4 packet in it - padded to the 60 bytes an Ethernet frame has at least, as the card gives it.
    fn frame_from_gateway(packet: &str) -> Vec<u8> {
        let mut frame = ethernet_frame(US, GATEWAY_MAC, ETHERTYPE_IPV4, &hex(packet));
        if frame.len() < 60 {
            frame.resize(60, 0);
        }
        frame
    }

    /// What the stack should have sent as frame number `n`: the packet in an Ethernet frame to the gateway.
    fn assert_sent(stack: &Stack<Wire>, n: usize, packet: &str) {
        let mut expected = GATEWAY_MAC.to_vec();
        expected.extend_from_slice(&US);
        expected.extend_from_slice(&[0x08, 0x00]);
        expected.extend_from_slice(&hex(packet));
        assert_eq!(stack.link().sent[n], expected, "frame {n}");
    }

    #[test_case]
    fn a_connection_to_the_gateway_goes_out_in_frames_with_the_bytes_of_rfc_9293_and_791() {
        let mut stack = udp_stack();
        stack.tcp = TcpTable::with_iss(1000);
        let gateway = [10, 0, 2, 2];
        assert_eq!(
            stack.route_ready(gateway, 0),
            Ok(false),
            "the MAC address is not known: it is asked for"
        );
        assert_eq!(sent_kinds(&stack), [ETHERTYPE_ARP]);
        stack.poll_at(1);
        assert_eq!(stack.route_ready(gateway, 2), Ok(true));
        let local = stack.local_address_for(gateway);
        assert_eq!(local, [10, 0, 2, 15], "from the address of the card");
        let id = stack.tcp_do(2, |table| table.open()).unwrap();
        stack
            .tcp_do(2, |table| table.connect(id, local, (gateway, 7), 2))
            .unwrap();
        assert_sent(&stack, 1, TCP_SYN_PACKET);
        // the answer comes in a frame padded to 60 bytes: the two bytes of padding are not data
        stack.link.inbox.push_back(frame_from_gateway(TCP_SYN_ACK_PACKET));
        stack.poll_at(3);
        assert_eq!(stack.tcp_do(3, |table| table.established(id)), Ok(true));
        assert_sent(&stack, 2, TCP_ACK_PACKET);
        assert_eq!(stack.tcp_do(4, |table| table.write(id, b"hello", 4)), Ok(5));
        assert_sent(&stack, 3, TCP_DATA_PACKET);
        // the gateway acknowledges and answers with 5 bytes; the frame with them has 1 byte of padding
        stack.link.inbox.push_back(frame_from_gateway(TCP_GATEWAY_ACK_PACKET));
        stack.link.inbox.push_back(frame_from_gateway(TCP_GATEWAY_DATA_PACKET));
        stack.poll_at(5);
        let mut buffer = [0u8; 16];
        assert_eq!(stack.tcp_do(5, |table| table.read(id, &mut buffer)), Ok(Some(5)));
        assert_eq!(&buffer[..5], b"world");
        assert_eq!(stack.link().sent.len(), 5, "and our ACK of the data");
        assert_eq!((stack.tcp.dropped, stack.dropped), (0, 0));
    }

    #[test_case]
    fn a_segment_with_a_wrong_checksum_is_counted_and_thrown_away_and_one_for_nobody_gets_a_rst() {
        let mut stack = udp_stack();
        stack.tcp = TcpTable::with_iss(1000);
        let listener = stack.tcp_do(0, |table| table.open()).unwrap();
        stack.tcp_do(0, |table| table.bind(listener, 50000)).unwrap();
        stack.tcp_do(0, |table| table.listen(listener, 4)).unwrap();
        // the SYN to the port 50000 with a changed byte: no answer
        let mut damaged = frame_from_gateway(TCP_SYN_TO_NOBODY_PACKET);
        damaged[14 + 20 + 17] ^= 1;
        stack.link.inbox.push_back(damaged);
        stack.poll_at(1);
        assert_eq!((stack.tcp.dropped, stack.link().sent.len()), (1, 0));
        // the good one is for a listener: it answers with a SYN+ACK - to a MAC address it does not know yet? It does not: ARP first
        // (the gateway's frame made it learn nothing - only ARP does), and the segment is lost; the SYN+ACK comes with the timer
        stack.link.inbox.push_back(frame_from_gateway(TCP_SYN_TO_NOBODY_PACKET));
        stack.poll_at(2);
        assert_eq!(
            sent_kinds(&stack),
            [ETHERTYPE_ARP],
            "the MAC address of the next hop is asked for, the segment is lost"
        );
        stack.poll_at(3); // the answer to the ARP request
        assert_eq!(stack.cached([10, 0, 2, 2]), Some(GATEWAY_MAC));
        stack.service(1002); // the timer of the SYN+ACK: a second
        let frame = stack.link().sent.last().unwrap();
        let (_, _, ethertype, payload) = parse_ethernet(frame).unwrap();
        let (header, body) = parse_ipv4(payload).unwrap();
        let segment = tcp::parse_tcp(header.source, header.destination, body).unwrap();
        assert_eq!(ethertype, ETHERTYPE_IPV4);
        assert_eq!(
            (
                header.protocol,
                segment.flags,
                segment.source_port,
                segment.destination_port
            ),
            (6, tcp::SYN | tcp::ACK, 50000, 9)
        );
        assert_eq!(
            segment.ack, 1,
            "it acknowledges the SYN of the gateway (number 0) with the next number"
        );
        // a segment to a port with no listener (50001): a RST that fits - the number 0, and the acknowledgement of the SYN's number + 1
        stack.link.inbox.push_back(frame_from_gateway(
            "4500002800094000400622b70a0002020a00020f0009c3510000000000000000500203e8d08f0000",
        ));
        stack.poll_at(1003);
        let frame = stack.link().sent.last().unwrap();
        let (_, _, _, payload) = parse_ethernet(frame).unwrap();
        let (header, body) = parse_ipv4(payload).unwrap();
        let reset = tcp::parse_tcp(header.source, header.destination, body).unwrap();
        assert_eq!(
            (
                reset.flags,
                reset.seq,
                reset.ack,
                reset.source_port,
                reset.destination_port
            ),
            (tcp::RST | tcp::ACK, 0, 1, 50001, 9)
        );
        assert_eq!(stack.tcp.resets_sent, 1);
    }

    #[test_case]
    fn a_connection_to_this_machine_itself_does_not_touch_the_card() {
        let mut stack = udp_stack();
        let listener = stack.tcp_do(0, |table| table.open()).unwrap();
        stack.tcp_do(0, |table| table.bind(listener, 7)).unwrap();
        stack.tcp_do(0, |table| table.listen(listener, 4)).unwrap();
        for (round, destination) in [[127, 0, 0, 1], [127, 1, 2, 3], [10, 0, 2, 15]].into_iter().enumerate() {
            let round = round as u16;
            let client = stack.tcp_do(0, |table| table.open()).unwrap();
            let local = stack.local_address_for(destination);
            assert_eq!(local, destination, "the connection is made from the address it goes to");
            stack
                .tcp_do(0, |table| table.connect(client, local, (destination, 7), 0))
                .unwrap();
            assert_eq!(
                stack.tcp_do(0, |table| table.established(client)),
                Ok(true),
                "{destination:?}"
            );
            let server = stack
                .tcp_do(0, |table| table.accept(listener))
                .unwrap()
                .expect("it was accepted");
            assert_eq!(stack.tcp_do(0, |table| table.write(client, b"loop", 0)), Ok(4));
            let mut buffer = [0u8; 8];
            assert_eq!(stack.tcp_do(0, |table| table.read(server, &mut buffer)), Ok(Some(4)));
            assert_eq!(
                stack.tcp_do(0, |table| table.peer(server)),
                Some((destination, tcp::FIRST_EPHEMERAL + round))
            );
        }
        assert!(
            stack.link().sent.is_empty(),
            "nothing went to the card, not even an ARP request"
        );
    }

    // ---- chapter 33: a machine without an address ----

    #[test_case]
    fn a_datagram_to_everybody_goes_out_from_0_0_0_0_to_every_mac_address_without_asking_anybody() {
        let mut stack = Stack::new(Wire::new(false), UNCONFIGURED);
        let id = stack.sockets.open().unwrap();
        assert_eq!(stack.sockets.bind(id, 68), Ok(68));
        let discover = crate::dhcp::discover(US, 0x12345678);
        assert_eq!(stack.udp_send_step(id, LIMITED_BROADCAST, 67, &discover, 0), Ok(true));
        // one frame, no ARP request first - and exactly the bytes that the Python script made (checksums of IPv4 and UDP included)
        assert_eq!(stack.link().sent.len(), 1);
        assert_eq!(
            stack.link().sent[0],
            hex(include_str!("../testdata/dhcp-discover-frame.hex").trim())
        );
    }

    #[test_case]
    fn what_a_server_sends_to_everybody_reaches_the_socket_of_port_68_but_a_tcp_segment_to_everybody_does_not() {
        let mut stack = Stack::new(Wire::new(false), UNCONFIGURED);
        let id = stack.sockets.open().unwrap();
        stack.sockets.bind(id, 68).unwrap();
        let offer = hex(include_str!("../testdata/dhcp-offer.hex").trim());
        let segment = udp::udp_datagram([10, 0, 2, 2], LIMITED_BROADCAST, 67, 68, &offer);
        let packet = ipv4_packet([10, 0, 2, 2], LIMITED_BROADCAST, udp::PROTOCOL_UDP, 5, &segment);
        stack
            .link
            .inbox
            .push_back(ethernet_frame(BROADCAST, GATEWAY_MAC, ETHERTYPE_IPV4, &packet));
        // the same to everybody, but TCP: a stack does not take a connection from everybody
        let segment = crate::tcp::tcp_segment(
            [10, 0, 2, 2],
            LIMITED_BROADCAST,
            &crate::tcp::Segment {
                source_port: 80,
                destination_port: 68,
                seq: 1,
                ack: 0,
                flags: crate::tcp::SYN,
                window: 1000,
                mss: None,
                data: &[],
            },
        );
        let packet = ipv4_packet([10, 0, 2, 2], LIMITED_BROADCAST, tcp::PROTOCOL_TCP, 6, &segment);
        stack
            .link
            .inbox
            .push_back(ethernet_frame(BROADCAST, GATEWAY_MAC, ETHERTYPE_IPV4, &packet));
        stack.poll();
        let datagram = stack.sockets.take(id).unwrap().expect("the offer was queued");
        assert_eq!((datagram.from, datagram.from_port), ([10, 0, 2, 2], 67));
        assert!(datagram.data == offer);
        assert_eq!(
            stack.sockets.take(id).unwrap().map(|d| d.data.len()),
            None,
            "only the one"
        );
        assert!(stack.link().sent.is_empty(), "the SYN to everybody got no RST");
    }

    #[test_case]
    fn a_stack_with_an_address_does_not_take_udp_for_another_address_but_does_take_it_for_everybody() {
        let mut stack = udp_stack();
        let id = stack.sockets.open().unwrap();
        stack.sockets.bind(id, 5000).unwrap();
        for destination in [[10, 0, 2, 16], [255, 255, 255, 0], [224, 0, 0, 1]] {
            let segment = udp::udp_datagram([10, 0, 2, 2], destination, 7, 5000, b"x");
            let packet = ipv4_packet([10, 0, 2, 2], destination, udp::PROTOCOL_UDP, 3, &segment);
            stack
                .link
                .inbox
                .push_back(ethernet_frame(BROADCAST, GATEWAY_MAC, ETHERTYPE_IPV4, &packet));
        }
        stack.poll();
        assert_eq!(stack.sockets.take(id).unwrap().map(|d| d.data), None);
        let segment = udp::udp_datagram([10, 0, 2, 2], LIMITED_BROADCAST, 7, 5000, b"y");
        let packet = ipv4_packet([10, 0, 2, 2], LIMITED_BROADCAST, udp::PROTOCOL_UDP, 4, &segment);
        stack
            .link
            .inbox
            .push_back(ethernet_frame(BROADCAST, GATEWAY_MAC, ETHERTYPE_IPV4, &packet));
        stack.poll();
        assert_eq!(stack.sockets.take(id).unwrap().map(|d| d.data), Some(b"y".to_vec()));
    }

    // ---- chapter 36: the stack and a damaged wire

    #[test_case]
    fn a_datagram_with_one_bit_flipped_anywhere_in_the_ip_packet_never_reaches_the_socket() {
        let good = udp_frame_to_us(5000, 7000, b"a datagram of some length");
        let end = good.len(); // no padding: every byte after the Ethernet header is covered by a checksum
        let mut stack = udp_stack();
        let id = stack.sockets.open().unwrap();
        stack.sockets.bind(id, 7000).unwrap();
        stack.link.inbox.push_back(good.clone());
        stack.poll();
        assert!(stack.sockets.take(id).unwrap().is_some(), "the intact one is queued");
        let mut tried = 0;
        for at in 14..end {
            for bit in 0..8 {
                let mut damaged = good.clone();
                damaged[at] ^= 1 << bit;
                // the one exception is the format's: a UDP checksum field that becomes 0 means "none made" (RFC 768)
                if at == 14 + 20 + 6 || at == 14 + 20 + 7 {
                    if damaged[14 + 20 + 6] == 0 && damaged[14 + 20 + 7] == 0 {
                        continue;
                    }
                }
                stack.link.inbox.push_back(damaged);
                stack.poll();
                tried += 1;
                assert_eq!(
                    stack.sockets.take(id).unwrap(),
                    None,
                    "bit {} of byte {} flipped, and a datagram was queued",
                    bit,
                    at
                );
            }
        }
        assert!(tried > 400, "{} flips", tried);
    }

    #[test_case]
    fn a_tcp_segment_with_one_bit_flipped_anywhere_in_the_ip_packet_gets_no_answer() {
        // the SYN to a port nobody listens on is answered with a RST (RFC 9293) - when it is good
        let packet = hex(TCP_SYN_TO_NOBODY_PACKET);
        let good = frame_from_gateway(TCP_SYN_TO_NOBODY_PACKET);
        let mut stack = udp_stack();
        stack.link.inbox.push_back(good.clone());
        stack.poll_at(1);
        assert_eq!(
            stack.link().sent.len(),
            1,
            "a good SYN to nobody gets an answer: ARP first, since the gateway is not known"
        );
        for at in 14..14 + packet.len() {
            for bit in 0..8 {
                let mut stack = udp_stack();
                let mut damaged = good.clone();
                damaged[at] ^= 1 << bit;
                stack.link.inbox.push_back(damaged);
                stack.poll_at(1);
                assert!(
                    stack.link().sent.is_empty(),
                    "bit {} of byte {} flipped, and the stack answered ({} frames)",
                    bit,
                    at,
                    stack.link().sent.len()
                );
            }
        }
    }

    #[test_case]
    fn the_stack_survives_every_damage_of_every_kind_of_frame() {
        let echo = ethernet_frame(
            US,
            [2; 6],
            ETHERTYPE_IPV4,
            &ipv4_packet(
                [10, 0, 2, 9],
                [10, 0, 2, 15],
                PROTOCOL_ICMP,
                3,
                &echo_message(false, 1, 1, b"hello"),
            ),
        );
        let arp = ethernet_frame(
            BROADCAST,
            [2; 6],
            ETHERTYPE_ARP,
            &Arp::request([2; 6], [10, 0, 2, 9], [10, 0, 2, 15]).bytes(),
        );
        let datagram = udp_frame_to_us(5000, 7000, b"data");
        let syn = frame_from_gateway(TCP_SYN_TO_NOBODY_PACKET);
        let mut total = 0;
        for golden in [&echo, &arp, &datagram, &syn] {
            // one stack for all the damage of one frame: what an earlier damaged frame left behind (an ARP entry, a socket) is
            // part of what the next one meets
            let mut stack = udp_stack();
            let id = stack.sockets.open().unwrap();
            stack.sockets.bind(id, 7000).unwrap();
            total += crate::chaos::for_each_damage(golden, |damaged| {
                stack.link.inbox.push_back(damaged.to_vec());
                stack.poll_at(1);
                stack.link.sent.clear();
                while stack.sockets.take(id).unwrap().is_some() {}
            });
        }
        assert!(total > 2000, "{} damaged frames", total);
    }
}
