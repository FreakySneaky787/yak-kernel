//! DHCP (chapter 33): the client that asks the network which address this machine has.
//!
//! Until chapter 32 the address was written into the kernel (10.0.2.15, what QEMU's user network gives a guest). A machine that is
//! plugged into a network it does not know has to *ask*: it sends a message to everybody - it has no address, and nobody has told it
//! whom to ask - and a DHCP server answers with an address, the mask of the network, the gateway, the name server and for how long
//! it may keep them (RFC 2131, the options are in RFC 2132). Four messages make the exchange:
//!
//! ```text
//! client                         server
//!   DISCOVER  (anybody there?)   ->
//!             <-  OFFER          (you may have 10.0.2.15, and here is the rest)
//!   REQUEST   (I take that one)  ->
//!             <-  ACK            (it is yours for 86400 seconds)
//! ```
//!
//! A message is the BOOTP format of 1985 (RFC 951) that DHCP kept: 236 bytes of fixed fields, four bytes of "magic cookie" (99.130.83.99)
//! that say "what follows is DHCP", and then *options*: a code, a length, the data - ending with 255. Everything is big-endian.
//! Like the packets of chapters 30 to 32 the messages here are made and read by functions on bytes that know nothing of the card;
//! `acquire` is the part that talks, over an ordinary UDP socket (chapter 31) on port 68 - the server listens on 67.
//!
//! What this client does not do: it does not renew the lease (it asks once, at the start), it does not give the address back, it does not
//! ask whether somebody else has the address (RFC 2131 4.4.1: an ARP probe), and it takes the first offer.

use crate::net::{Config, Ip, Mac};
use crate::socket::UdpSocket;
use crate::time;
use crate::udp::SocketError;
use alloc::vec::Vec;

/// The ports of the protocol: the client's and the server's.
pub const CLIENT_PORT: u16 = 68;
pub const SERVER_PORT: u16 = 67;

/// The first four bytes after the fixed part of every DHCP message (RFC 2131 section 3, from RFC 1497).
const MAGIC_COOKIE: [u8; 4] = [99, 130, 83, 99];
/// 236 bytes of BOOTP and the cookie.
const FIXED: usize = 240;
/// A BOOTP message is 300 bytes: 236 of fixed fields and 64 of vendor area (RFC 951 - from my own knowledge, not read). RFC 2131 (2) says a client must
/// be prepared to receive up to 576 bytes; what this client sends is padded to 300, the size that old BOOTP servers and relay agents expect (from my own knowledge, not read).
const MINIMUM: usize = 300;

const BOOT_REQUEST: u8 = 1;
const BOOT_REPLY: u8 = 2;
/// The "broadcast" flag: the client cannot receive a unicast before it has an address, so it asks for the reply to go to everybody.
const FLAG_BROADCAST: u16 = 0x8000;

pub const DISCOVER: u8 = 1;
pub const OFFER: u8 = 2;
pub const REQUEST: u8 = 3;
pub const ACK: u8 = 5;
pub const NAK: u8 = 6;

const OPTION_PAD: u8 = 0;
const OPTION_SUBNET_MASK: u8 = 1;
const OPTION_ROUTER: u8 = 3;
const OPTION_DNS: u8 = 6;
const OPTION_REQUESTED_ADDRESS: u8 = 50;
const OPTION_LEASE_TIME: u8 = 51;
const OPTION_MESSAGE_TYPE: u8 = 53;
const OPTION_SERVER_ID: u8 = 54;
const OPTION_PARAMETER_LIST: u8 = 55;
const OPTION_END: u8 = 255;

/// What a message that was read says. An option that is not in the message is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// 1 from a client, 2 from a server.
    pub op: u8,
    pub xid: u32,
    pub flags: u16,
    /// "your" address: the one the server gives.
    pub yiaddr: Ip,
    pub server_address: Ip,
    pub client_mac: Mac,
    pub kind: Option<u8>,
    pub subnet_mask: Option<Ip>,
    /// The first of the routers the server names.
    pub router: Option<Ip>,
    /// The first of the name servers.
    pub dns: Option<Ip>,
    pub server_id: Option<Ip>,
    pub requested: Option<Ip>,
    /// How long the address may be kept, in seconds.
    pub lease_seconds: Option<u32>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DhcpError {
    /// Shorter than the fixed part and the cookie.
    TooShort,
    /// Not BOOTP over Ethernet (hardware type 1, address length 6), or an op that is neither request nor reply.
    NotEthernetBootp,
    /// The four bytes after the fixed part are not the magic cookie.
    BadCookie,
    /// An option that runs over the end of the message, or has a length that its kind cannot have.
    BadOption,
    /// A reply that has no type, an address that is 0, or no mask - nothing a client can use.
    Incomplete,
    /// The server said no (DHCPNAK).
    Refused,
    /// Nobody answered in time.
    NoAnswer,
    Socket(SocketError),
}

/// The address a client got, with what the server said with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    pub config: Config,
    pub server: Ip,
    pub seconds: u32,
}

/// The fixed part of a message of a client, the cookie, `options` and padding up to 300 bytes.
fn message(op: u8, mac: Mac, xid: u32, options: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(MINIMUM);
    bytes.push(op);
    bytes.push(1); // hardware type: Ethernet
    bytes.push(6); // hardware address length
    bytes.push(0); // hops
    bytes.extend_from_slice(&xid.to_be_bytes());
    bytes.extend_from_slice(&[0, 0]); // seconds since the client began
    bytes.extend_from_slice(&FLAG_BROADCAST.to_be_bytes());
    bytes.extend_from_slice(&[0; 16]); // ciaddr, yiaddr, siaddr, giaddr: all unknown, all 0
    bytes.extend_from_slice(&mac);
    bytes.extend_from_slice(&[0; 10]); // the rest of chaddr (16 bytes)
    bytes.extend_from_slice(&[0; 64]); // sname
    bytes.extend_from_slice(&[0; 128]); // file
    bytes.extend_from_slice(&MAGIC_COOKIE);
    bytes.extend_from_slice(options);
    bytes.resize(bytes.len().max(MINIMUM), 0);
    bytes
}

/// What the client wants to be told besides the address: the mask, the router, the name server, the lease time.
const PARAMETER_REQUEST: [u8; 6] = [
    OPTION_PARAMETER_LIST,
    4,
    OPTION_SUBNET_MASK,
    OPTION_ROUTER,
    OPTION_DNS,
    OPTION_LEASE_TIME,
];

/// DHCPDISCOVER: "is there a server?" - sent to 255.255.255.255 port 67 from 0.0.0.0 port 68.
pub fn discover(mac: Mac, xid: u32) -> Vec<u8> {
    let mut options = Vec::new();
    options.extend_from_slice(&[OPTION_MESSAGE_TYPE, 1, DISCOVER]);
    options.extend_from_slice(&PARAMETER_REQUEST);
    options.push(OPTION_END);
    message(BOOT_REQUEST, mac, xid, &options)
}

/// DHCPREQUEST: "I take the address that this server offered" - still to everybody (other servers learn that their offer was not taken).
pub fn request(mac: Mac, xid: u32, address: Ip, server: Ip) -> Vec<u8> {
    let mut options = Vec::new();
    options.extend_from_slice(&[OPTION_MESSAGE_TYPE, 1, REQUEST]);
    options.extend_from_slice(&[OPTION_REQUESTED_ADDRESS, 4]);
    options.extend_from_slice(&address);
    options.extend_from_slice(&[OPTION_SERVER_ID, 4]);
    options.extend_from_slice(&server);
    options.extend_from_slice(&PARAMETER_REQUEST);
    options.push(OPTION_END);
    message(BOOT_REQUEST, mac, xid, &options)
}

fn ip_at(bytes: &[u8], at: usize) -> Ip {
    [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
}

/// Reads a message - of a client or of a server. The options come in any order, an option we do not know is skipped by its length,
/// and one that runs over the end is `BadOption`.
pub fn parse(bytes: &[u8]) -> Result<Message, DhcpError> {
    if bytes.len() < FIXED {
        return Err(DhcpError::TooShort);
    }
    let op = bytes[0];
    if (op != BOOT_REQUEST && op != BOOT_REPLY) || bytes[1] != 1 || bytes[2] != 6 {
        return Err(DhcpError::NotEthernetBootp);
    }
    if bytes[236..240] != MAGIC_COOKIE {
        return Err(DhcpError::BadCookie);
    }
    let mut result = Message {
        op,
        xid: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        flags: u16::from_be_bytes([bytes[10], bytes[11]]),
        yiaddr: ip_at(bytes, 16),
        server_address: ip_at(bytes, 20),
        client_mac: [bytes[28], bytes[29], bytes[30], bytes[31], bytes[32], bytes[33]],
        kind: None,
        subnet_mask: None,
        router: None,
        dns: None,
        server_id: None,
        requested: None,
        lease_seconds: None,
    };
    let mut at = FIXED;
    loop {
        let Some(&code) = bytes.get(at) else {
            // no END: some servers leave it out at the end of the data; what was read is what there is
            break;
        };
        at += 1;
        match code {
            OPTION_PAD => continue,
            OPTION_END => break,
            _ => {}
        }
        let length = *bytes.get(at).ok_or(DhcpError::BadOption)? as usize;
        at += 1;
        let data = bytes.get(at..at + length).ok_or(DhcpError::BadOption)?;
        at += length;
        match code {
            OPTION_MESSAGE_TYPE => {
                if length != 1 {
                    return Err(DhcpError::BadOption);
                }
                result.kind = Some(data[0]);
            }
            OPTION_SUBNET_MASK | OPTION_SERVER_ID | OPTION_REQUESTED_ADDRESS => {
                if length != 4 {
                    return Err(DhcpError::BadOption);
                }
                let value = ip_at(data, 0);
                match code {
                    OPTION_SUBNET_MASK => result.subnet_mask = Some(value),
                    OPTION_SERVER_ID => result.server_id = Some(value),
                    _ => result.requested = Some(value),
                }
            }
            OPTION_ROUTER | OPTION_DNS => {
                // a list of addresses: 4 bytes each, at least one
                if length < 4 || length % 4 != 0 {
                    return Err(DhcpError::BadOption);
                }
                let first = ip_at(data, 0);
                if code == OPTION_ROUTER {
                    result.router = Some(first);
                } else {
                    result.dns = Some(first);
                }
            }
            OPTION_LEASE_TIME => {
                if length != 4 {
                    return Err(DhcpError::BadOption);
                }
                result.lease_seconds = Some(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
            }
            _ => {} // an option this client does not use
        }
    }
    Ok(result)
}

/// What a DHCPACK (or an OFFER) gives: an address, a mask, and - if the server names them - a gateway and a name server (0.0.0.0: none).
pub fn lease_of(reply: &Message) -> Result<Lease, DhcpError> {
    if reply.yiaddr == [0; 4] {
        return Err(DhcpError::Incomplete);
    }
    let netmask = reply.subnet_mask.ok_or(DhcpError::Incomplete)?;
    let server = reply.server_id.unwrap_or(reply.server_address);
    Ok(Lease {
        config: Config {
            ip: reply.yiaddr,
            netmask,
            gateway: reply.router.unwrap_or([0; 4]),
            dns: reply.dns.unwrap_or([0; 4]),
        },
        server,
        seconds: reply.lease_seconds.unwrap_or(0),
    })
}

/// How long the client waits for an answer before it asks again (RFC 2131 4.1 says 4 s, 8 s, 16 s ... with a random part, on a slow
/// network; on the same machine as the server three tries of a half, one and two seconds are enough, and the boot does not wait for ever).
const WAITS_MS: [u64; 3] = [500, 1000, 2000];

/// Waits for a message of `kind` for the exchange `xid`, up to `deadline`. Other messages - for other exchanges, or of another kind - are
/// thrown away. A NAK for this exchange ends the wait with `Refused`.
fn wait_for(socket: &UdpSocket, xid: u32, kind: u8, deadline: u64) -> Result<Message, DhcpError> {
    loop {
        let now = time::uptime_ms();
        if now >= deadline {
            return Err(DhcpError::NoAnswer);
        }
        socket.set_timeout(deadline - now);
        let datagram = match socket.receive() {
            Ok(datagram) => datagram,
            Err(SocketError::Timeout) => return Err(DhcpError::NoAnswer),
            Err(other) => return Err(DhcpError::Socket(other)),
        };
        let Ok(reply) = parse(&datagram.data) else { continue };
        if reply.op != BOOT_REPLY || reply.xid != xid {
            continue;
        }
        match reply.kind {
            Some(found) if found == kind => return Ok(reply),
            Some(NAK) => return Err(DhcpError::Refused),
            _ => {}
        }
    }
}

/// The whole exchange, over UDP on port 68. The stack must have the address 0.0.0.0 meanwhile (`net::configure_by_dhcp` does that).
pub fn acquire(mac: Mac, first_xid: u32) -> Result<Lease, DhcpError> {
    let socket = UdpSocket::open().map_err(DhcpError::Socket)?;
    socket.bind(CLIENT_PORT).map_err(DhcpError::Socket)?;
    let everybody = [255, 255, 255, 255];
    let mut xid = first_xid;
    for wait in WAITS_MS {
        socket
            .send_to(everybody, SERVER_PORT, &discover(mac, xid))
            .map_err(DhcpError::Socket)?;
        let offer = match wait_for(&socket, xid, OFFER, time::uptime_ms() + wait) {
            Ok(offer) => offer,
            Err(DhcpError::NoAnswer) => {
                xid = xid.wrapping_add(1);
                continue;
            }
            Err(other) => return Err(other),
        };
        let offered = lease_of(&offer)?;
        socket
            .send_to(
                everybody,
                SERVER_PORT,
                &request(mac, xid, offered.config.ip, offered.server),
            )
            .map_err(DhcpError::Socket)?;
        let ack = wait_for(&socket, xid, ACK, time::uptime_ms() + wait)?;
        return lease_of(&ack);
    }
    Err(DhcpError::NoAnswer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: Mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];

    /// The messages below were made with a separate implementation (Python's `struct`, written for this chapter, not by the code
    /// above); the zeros that pad them to 300 bytes are left off the strings.
    const DISCOVER_HEX: &str = include_str!("../testdata/dhcp-discover.hex");
    const REQUEST_HEX: &str = include_str!("../testdata/dhcp-request.hex");
    const OFFER_HEX: &str = include_str!("../testdata/dhcp-offer.hex");
    const ACK_HEX: &str = include_str!("../testdata/dhcp-ack.hex");
    const NAK_HEX: &str = include_str!("../testdata/dhcp-nak.hex");

    fn unhex(text: &str) -> Vec<u8> {
        let text = text.trim();
        (0..text.len() / 2)
            .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }

    /// The bytes of a vector, padded with zeros to 300.
    fn padded(text: &str) -> Vec<u8> {
        let mut bytes = unhex(text);
        bytes.resize(bytes.len().max(MINIMUM), 0);
        bytes
    }

    #[test_case]
    fn a_discover_has_the_bytes_of_rfc_2131() {
        let bytes = discover(US, 0x12345678);
        assert_eq!(bytes.len(), 300);
        assert!(bytes == padded(DISCOVER_HEX), "{:02x?}", &bytes[..64]);
        // and a few of the fields in words
        assert_eq!(
            &bytes[0..4],
            [1, 1, 6, 0],
            "BOOTREQUEST, Ethernet, 6 bytes of address, no hops"
        );
        assert_eq!(&bytes[4..8], [0x12, 0x34, 0x56, 0x78], "the transaction number");
        assert_eq!(&bytes[10..12], [0x80, 0x00], "the broadcast flag");
        assert_eq!(&bytes[28..34], US, "chaddr");
        assert_eq!(&bytes[236..240], [99, 130, 83, 99], "the magic cookie");
        assert_eq!(&bytes[240..243], [53, 1, 1], "option 53: DHCPDISCOVER");
    }

    #[test_case]
    fn a_request_names_the_address_and_the_server() {
        let bytes = request(US, 0x12345678, [10, 0, 2, 15], [10, 0, 2, 2]);
        assert!(bytes == padded(REQUEST_HEX));
        let read = parse(&bytes).unwrap();
        assert_eq!(read.kind, Some(REQUEST));
        assert_eq!(read.requested, Some([10, 0, 2, 15]));
        assert_eq!(read.server_id, Some([10, 0, 2, 2]));
    }

    #[test_case]
    fn an_offer_and_an_ack_are_read_into_an_address_and_a_lease() {
        let offer = parse(&padded(OFFER_HEX)).unwrap();
        assert_eq!(offer.op, BOOT_REPLY);
        assert_eq!(offer.xid, 0x12345678);
        assert_eq!(offer.kind, Some(OFFER));
        assert_eq!(offer.yiaddr, [10, 0, 2, 15]);
        assert_eq!(offer.client_mac, US);
        let lease = lease_of(&offer).unwrap();
        assert_eq!(
            lease,
            Lease {
                config: Config {
                    ip: [10, 0, 2, 15],
                    netmask: [255, 255, 255, 0],
                    gateway: [10, 0, 2, 2],
                    dns: [10, 0, 2, 3]
                },
                server: [10, 0, 2, 2],
                seconds: 86400,
            }
        );
        // an ACK with two name servers: the first is taken
        let ack = parse(&padded(ACK_HEX)).unwrap();
        assert_eq!(ack.kind, Some(ACK));
        assert_eq!(lease_of(&ack).unwrap().config.dns, [10, 0, 2, 3]);
    }

    #[test_case]
    fn a_nak_has_a_type_and_no_address() {
        let nak = parse(&padded(NAK_HEX)).unwrap();
        assert_eq!(nak.kind, Some(NAK));
        assert_eq!(lease_of(&nak), Err(DhcpError::Incomplete));
    }

    #[test_case]
    fn a_message_that_is_no_good_is_refused_for_the_right_reason() {
        let good = padded(OFFER_HEX);
        assert_eq!(parse(&good[..239]), Err(DhcpError::TooShort));
        let mut bad = good.clone();
        bad[0] = 3;
        assert_eq!(parse(&bad), Err(DhcpError::NotEthernetBootp), "op 3");
        let mut bad = good.clone();
        bad[1] = 6;
        assert_eq!(
            parse(&bad),
            Err(DhcpError::NotEthernetBootp),
            "hardware type 6 (IEEE 802)"
        );
        let mut bad = good.clone();
        bad[2] = 8;
        assert_eq!(parse(&bad), Err(DhcpError::NotEthernetBootp), "an address of 8 bytes");
        let mut bad = good.clone();
        bad[239] ^= 1;
        assert_eq!(parse(&bad), Err(DhcpError::BadCookie));
        // an option that runs over the end of the message: code 6, length 200, and the message ends
        let mut bad = good[..240].to_vec();
        bad.extend_from_slice(&[OPTION_DNS, 200, 10, 0, 2, 3]);
        assert_eq!(parse(&bad), Err(DhcpError::BadOption));
        // a code at the very end, with no length
        let mut bad = good[..240].to_vec();
        bad.push(OPTION_DNS);
        assert_eq!(parse(&bad), Err(DhcpError::BadOption));
        // lengths that their kinds cannot have
        for options in [
            &[OPTION_MESSAGE_TYPE, 2, 2, 2][..],
            &[OPTION_SUBNET_MASK, 3, 255, 255, 255][..],
            &[OPTION_ROUTER, 0][..],
            &[OPTION_ROUTER, 6, 10, 0, 2, 2, 10, 0][..],
            &[OPTION_LEASE_TIME, 2, 1, 1][..],
        ] {
            let mut bad = good[..240].to_vec();
            bad.extend_from_slice(options);
            assert_eq!(parse(&bad), Err(DhcpError::BadOption), "{:?}", options);
        }
    }

    #[test_case]
    fn options_in_any_order_with_pads_and_unknown_ones_are_read() {
        let mut bytes = padded(OFFER_HEX)[..240].to_vec();
        bytes.extend_from_slice(&[OPTION_PAD, OPTION_PAD]);
        bytes.extend_from_slice(&[15, 5, b'y', b'a', b'k', b'.', b'x']); // 15: the domain name, which this client does not use
        bytes.extend_from_slice(&[OPTION_ROUTER, 8, 10, 0, 2, 2, 10, 0, 2, 9]);
        bytes.extend_from_slice(&[OPTION_SUBNET_MASK, 4, 255, 255, 0, 0]);
        bytes.extend_from_slice(&[OPTION_MESSAGE_TYPE, 1, ACK]);
        bytes.extend_from_slice(&[OPTION_END, OPTION_SUBNET_MASK, 4, 1, 2, 3, 4]); // nothing after END is read
        bytes[16..20].copy_from_slice(&[172, 16, 0, 9]); // yiaddr
        let read = parse(&bytes).unwrap();
        assert_eq!(read.kind, Some(ACK));
        assert_eq!(read.subnet_mask, Some([255, 255, 0, 0]));
        assert_eq!(read.router, Some([10, 0, 2, 2]), "the first of two routers");
        assert_eq!(read.dns, None);
        let lease = lease_of(&read).unwrap();
        assert_eq!(lease.config.ip, [172, 16, 0, 9]);
        assert_eq!(lease.config.dns, [0; 4], "no name server named: 0.0.0.0");
        assert_eq!(lease.seconds, 0);
        // a message without the END option ends where the data ends
        let mut bytes = padded(OFFER_HEX)[..240].to_vec();
        bytes.extend_from_slice(&[OPTION_MESSAGE_TYPE, 1, OFFER]);
        assert_eq!(parse(&bytes).unwrap().kind, Some(OFFER));
    }

    #[test_case]
    fn an_offer_without_an_address_or_a_mask_is_no_lease() {
        let mut offer = parse(&padded(OFFER_HEX)).unwrap();
        offer.yiaddr = [0; 4];
        assert_eq!(lease_of(&offer), Err(DhcpError::Incomplete));
        let mut offer = parse(&padded(OFFER_HEX)).unwrap();
        offer.subnet_mask = None;
        assert_eq!(lease_of(&offer), Err(DhcpError::Incomplete));
        // no server id option: the server's address in the fixed part (siaddr) is the server
        let mut offer = parse(&padded(OFFER_HEX)).unwrap();
        offer.server_id = None;
        assert_eq!(lease_of(&offer).unwrap().server, [10, 0, 2, 2]);
    }

    /// Two sockets of the kernel, which talk over 127.0.0.1: the "server" sends `messages` to the "client" (port 6868), which waits for
    /// a message of `kind` for the exchange `xid` - what `acquire` does twice.
    fn wait_with(messages: &[Vec<u8>], xid: u32, kind: u8, wait_ms: u64) -> Result<Message, DhcpError> {
        let client = UdpSocket::open().unwrap();
        client.bind(6868).unwrap();
        let server = UdpSocket::open().unwrap();
        for message in messages {
            server.send_to([127, 0, 0, 1], 6868, message).unwrap();
        }
        wait_for(&client, xid, kind, time::uptime_ms() + wait_ms)
    }

    /// The OFFER of the vector with another exchange number and another address in it.
    fn offer_for(xid: u32, address: Ip) -> Vec<u8> {
        let mut bytes = padded(OFFER_HEX);
        bytes[4..8].copy_from_slice(&xid.to_be_bytes());
        bytes[16..20].copy_from_slice(&address);
        bytes
    }

    #[test_case]
    fn the_client_takes_only_the_message_of_its_own_exchange_and_of_the_kind_it_waits_for() {
        let ours = 0x12345678;
        // before the right message come: an OFFER of another exchange, an ACK of ours (the wrong kind now), a message that a *client*
        // would send (op 1), and bytes that are no message at all - none of them may be taken, and the wait goes on
        let mut ack = padded(ACK_HEX);
        ack[16..20].copy_from_slice(&[7, 7, 7, 7]);
        let mut from_a_client = offer_for(ours, [8, 8, 8, 8]);
        from_a_client[0] = BOOT_REQUEST;
        let messages = [
            offer_for(ours + 1, [6, 6, 6, 6]),
            ack,
            from_a_client,
            alloc::vec![0xAB; 50],
            offer_for(ours, [10, 0, 2, 15]),
        ];
        let taken = wait_with(&messages, ours, OFFER, 2000).unwrap();
        assert_eq!((taken.xid, taken.yiaddr), (ours, [10, 0, 2, 15]));
        // with nothing but the others the wait ends at its time, with no answer
        let start = time::uptime_ms();
        assert_eq!(
            wait_with(&messages[..4], ours, OFFER, 300).unwrap_err(),
            DhcpError::NoAnswer
        );
        assert!(time::uptime_ms() - start >= 300, "the wait lasted to its end");
        // a NAK of our exchange ends the wait with `Refused` - a NAK of another one does not
        let mut nak = padded(NAK_HEX);
        assert_eq!(
            wait_with(&[nak.clone()], ours, ACK, 2000).unwrap_err(),
            DhcpError::Refused
        );
        nak[4..8].copy_from_slice(&(ours + 1).to_be_bytes());
        assert_eq!(wait_with(&[nak], ours, ACK, 200).unwrap_err(), DhcpError::NoAnswer);
    }

    #[test_case]
    fn the_boot_asked_qemus_dhcp_server_and_got_the_address_of_the_user_network() {
        let lease = crate::net::lease().expect("the DHCP server of QEMU answered at boot");
        assert_eq!(lease.config, crate::net::QEMU_USER);
        assert_eq!(lease.server, [10, 0, 2, 2]);
        assert_eq!(lease.seconds, 86400, "a day: the lease time slirp gives");
        assert_eq!(crate::net::info().unwrap().config, lease.config);
    }
}
