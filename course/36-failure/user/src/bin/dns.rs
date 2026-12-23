//! `dns MODE` (chapter 33): names to addresses.
//!
//! - `config`: what the stack knows of its place in the network - the address, the mask, the gateway, the name server (what DHCP said)
//! - `local`: a name server and a client in one program, over the loopback address (127.0.0.1): every kind of answer
//! - `NAME`: asks the name server of the DHCP answer (UDP, port 53) for the address of NAME
//! - `NAME tcp SERVER`: the same over TCP to SERVER port 53 - the host script `servers/dnsd.py` that QEMU starts for 10.0.2.102
//! - `bad`: names and messages that must be refused

#![no_std]
#![no_main]

use ulib::dns::{self, Answer, DnsError, MAX_UDP, TYPE_A, TYPE_AAAA};
use ulib::{
    NETCONFIG, address, bind, close, connect, entry, netconfig, println, read, recvfrom, sendto, set_timeout, socket,
    split, stream_socket, syscall, write,
};

entry!(main);

const LOOPBACK: [u8; 4] = [127, 0, 0, 1];

fn main(args: &str) -> u64 {
    let mut words = args.split_whitespace();
    match words.next().unwrap_or("config") {
        "config" => config(),
        "local" => local(),
        "bad" => bad(),
        name => {
            let name = name.trim();
            match (words.next(), words.next()) {
                (None, _) => query_by_dhcp(name),
                (Some("tcp"), Some(server)) => match parse_ip(server) {
                    Some(server) => query_tcp(name, server),
                    None => {
                        println!("dns: {} is no address", server);
                        2
                    }
                },
                _ => {
                    println!("dns: usage: dns NAME [tcp SERVER]");
                    2
                }
            }
        }
    }
}

/// `10.0.2.102` as four numbers.
fn parse_ip(text: &str) -> Option<[u8; 4]> {
    let mut ip = [0u8; 4];
    let mut parts = text.split('.');
    for byte in ip.iter_mut() {
        *byte = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(ip)
}

fn ip_text(ip: [u8; 4]) -> [u8; 15] {
    // (no heap: 15 bytes with spaces at the end, for println)
    let mut text = [b' '; 15];
    let mut at = 0;
    for (i, byte) in ip.iter().enumerate() {
        if i > 0 {
            text[at] = b'.';
            at += 1;
        }
        let digits = [byte / 100, byte / 10 % 10, byte % 10];
        let first = if *byte >= 100 {
            0
        } else if *byte >= 10 {
            1
        } else {
            2
        };
        for digit in &digits[first..] {
            text[at] = b'0' + digit;
            at += 1;
        }
    }
    text
}

fn show(ip: [u8; 4]) -> text::Text {
    text::Text(ip_text(ip))
}

/// A tiny wrapper so that an address can be printed without a heap.
mod text {
    use core::fmt;
    pub struct Text(pub [u8; 15]);
    impl fmt::Display for Text {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            let end = self.0.iter().position(|&b| b == b' ').unwrap_or(15);
            f.write_str(core::str::from_utf8(&self.0[..end]).unwrap_or("?"))
        }
    }
}

fn config() -> u64 {
    match netconfig() {
        Ok(config) => {
            println!(
                "dns: address {} mask {} gateway {} name server {}",
                show(config.ip),
                show(config.netmask),
                show(config.gateway),
                show(config.dns)
            );
            0
        }
        Err(error) => {
            println!("dns: netconfig gave {}", error);
            1
        }
    }
}

/// What can go wrong when a name is looked up: the server or the network.
#[derive(Debug)]
enum Failure {
    Dns(DnsError),
    /// The call failed: minus the number of the error.
    Call(i64),
    /// No answer that was ours in time.
    NoAnswer,
}

/// Asks `server` port `port` over UDP and waits - at most `wait_ms` - for the answer to *this* question: an answer with another id
/// (or for another name) is thrown away and the wait goes on, because anybody on the network can send a datagram to our port.
fn query_udp(server: [u8; 4], port: u16, name: &str, qtype: u16, id: u16, wait_ms: u64) -> Result<Answer, Failure> {
    let fd = socket();
    if fd < 0 {
        return Err(Failure::Call(fd));
    }
    let fd = fd as u64;
    set_timeout(fd, wait_ms);
    let mut message = [0u8; MAX_UDP];
    let length = dns::build_query(id, name, qtype, &mut message).map_err(Failure::Dns)?;
    let sent = sendto(fd, &message[..length], address(server, port));
    if sent < 0 {
        close(fd);
        return Err(Failure::Call(sent));
    }
    let result = loop {
        match recvfrom(fd, &mut message) {
            Err(-11) => break Err(Failure::NoAnswer),
            Err(error) => break Err(Failure::Call(error)),
            Ok((count, from)) => {
                if split(from) != (server, port) {
                    continue; // not from the server we asked
                }
                match dns::parse_response(&message[..count], id, name) {
                    Err(DnsError::NotOurAnswer) => continue,
                    other => break other.map_err(Failure::Dns),
                }
            }
        }
    };
    close(fd);
    result
}

/// The same over TCP: the message with its length in front, and the answer the same way.
fn query_tcp_to(server: [u8; 4], name: &str, qtype: u16, id: u16) -> Result<Answer, Failure> {
    let fd = stream_socket();
    if fd < 0 {
        return Err(Failure::Call(fd));
    }
    let fd = fd as u64;
    set_timeout(fd, 3000);
    let connected = connect(fd, address(server, 53));
    if connected != 0 {
        close(fd);
        return Err(Failure::Call(connected));
    }
    let mut message = [0u8; MAX_UDP];
    let length = dns::build_query(id, name, qtype, &mut message).map_err(Failure::Dns)?;
    let mut framed = [0u8; MAX_UDP + 2];
    let framed_length = dns::frame_for_tcp(&message[..length], &mut framed).map_err(Failure::Dns)?;
    let written = write(fd, &framed[..framed_length]);
    if written < 0 {
        close(fd);
        return Err(Failure::Call(written));
    }
    // two bytes of length, then that many bytes - in as many pieces as TCP likes
    let mut got = 0;
    let mut expected = 2;
    let result = loop {
        if got >= 2 {
            expected = 2 + usize::from(u16::from_be_bytes([framed[0], framed[1]]));
        }
        if expected > framed.len() {
            break Err(Failure::Dns(DnsError::NoRoom));
        }
        if got >= expected {
            break dns::parse_response(&framed[2..expected], id, name).map_err(Failure::Dns);
        }
        let count = read(fd, &mut framed[got..expected]);
        if count == 0 {
            break Err(Failure::Dns(DnsError::Truncated));
        }
        if count < 0 {
            break Err(Failure::Call(count));
        }
        got += count as usize;
    };
    close(fd);
    result
}

fn report(name: &str, result: Result<Answer, Failure>) -> u64 {
    match result {
        Ok(answer) => {
            println!(
                "dns: {} is {} (ttl {} s, {} alias(es))",
                name,
                show(answer.address),
                answer.ttl,
                answer.aliases
            );
            0
        }
        Err(Failure::Dns(DnsError::NoSuchName)) => {
            println!("dns: {}: no such name", name);
            1
        }
        Err(Failure::Dns(DnsError::NoAddress)) => {
            println!("dns: {}: the name exists, but has no address of this kind", name);
            1
        }
        Err(Failure::NoAnswer) => {
            println!("dns: {}: no answer in time", name);
            1
        }
        Err(Failure::Call(code)) => {
            println!("dns: {}: a call failed: {}", name, code);
            1
        }
        Err(other) => {
            println!("dns: {}: {:?}", name, other);
            1
        }
    }
}

fn query_by_dhcp(name: &str) -> u64 {
    let Ok(config) = netconfig() else {
        println!("dns: no network");
        return 1;
    };
    if config.dns == [0; 4] {
        println!("dns: DHCP named no name server");
        return 1;
    }
    println!("dns: asking {} (UDP port 53)", show(config.dns));
    report(name, query_udp(config.dns, 53, name, TYPE_A, 0x5959, 2000))
}

fn query_tcp(name: &str, server: [u8; 4]) -> u64 {
    report(name, query_tcp_to(server, name, TYPE_A, 0x5a5a))
}

/// A server and a client in one program: the server answers from `build_response`, for one name, one alias of it, and nothing else.
fn local() -> u64 {
    let server = socket() as u64;
    if bind(server, 5353) != 5353 {
        println!("dns: could not bind 5353");
        return 1;
    }
    set_timeout(server, 500);
    // the client side is `query_udp`, which sends, then waits; so the server's part is done *between* its two calls by a second thread of
    // control: here it is done first, for every question, because the datagram waits in the queue of the server's socket - the client
    // sends, the server (this function) answers, the client reads
    let known = "yak.test";
    let alias = "www.yak.test";
    let mut failed = 0;
    for (name, qtype, id) in [
        ("yak.test", TYPE_A, 0x0101u16),
        ("www.yak.test", TYPE_A, 0x0102),
        ("YAK.Test", TYPE_A, 0x0103),
        ("nope.test", TYPE_A, 0x0104),
        ("yak.test", TYPE_AAAA, 0x0105),
    ] {
        let client = socket() as u64;
        set_timeout(client, 500);
        let mut query = [0u8; MAX_UDP];
        let length = dns::build_query(id, name, qtype, &mut query).unwrap();
        sendto(client, &query[..length], address(LOOPBACK, 5353));
        let mut received = [0u8; MAX_UDP];
        let Ok((count, from)) = recvfrom(server, &mut received) else {
            println!("dns: the server got nothing");
            return 1;
        };
        let mut response = [0u8; MAX_UDP];
        let response_length = dns::build_response(
            &received[..count],
            known,
            Some(alias),
            [10, 0, 2, 101],
            300,
            &mut response,
        )
        .unwrap();
        // first a response that is not for this question (another id), the way anybody on the network can make one - the client must wait on
        let mut forged = response;
        forged[0] ^= 0xFF;
        sendto(server, &forged[..response_length], from);
        sendto(server, &response[..response_length], from);
        // the client's side, in the same way `query_udp` does it
        let result = loop {
            let Ok((count, _)) = recvfrom(client, &mut received) else {
                break Err(Failure::NoAnswer);
            };
            match dns::parse_response(&received[..count], id, name) {
                Err(DnsError::NotOurAnswer) => {
                    println!("dns: an answer with another id is thrown away");
                    continue;
                }
                other => break other.map_err(Failure::Dns),
            }
        };
        close(client);
        if qtype == TYPE_AAAA {
            println!("dns: (AAAA)");
        }
        failed += report(name, result);
    }
    close(server);
    // and `query_udp` itself - against nobody: no answer, and the call gives up in time
    let result = query_udp(LOOPBACK, 5354, "yak.test", TYPE_A, 0x0200, 200);
    failed += report("yak.test", result);
    println!("dns: {} of the 6 lookups gave no address", failed);
    0
}

fn bad() -> u64 {
    let mut out = [0u8; 600];
    for name in ["", ".", "a..b", "example.org.", "-"] {
        println!(
            "dns: query for {:?}: {:?}",
            name,
            dns::build_query(1, name, TYPE_A, &mut out)
        );
    }
    let long_label = "a23456789012345678901234567890123456789012345678901234567890123x.test";
    println!(
        "dns: a label of 64 characters: {:?}",
        dns::build_query(1, long_label, TYPE_A, &mut out)
    );
    let mut small = [0u8; 20];
    println!(
        "dns: a buffer of 20 bytes: {:?}",
        dns::build_query(1, "example.org", TYPE_A, &mut small)
    );
    let mut buffer = [0u8; 16];
    println!(
        "dns: netconfig with a buffer of 8 bytes: {}",
        syscall(NETCONFIG, buffer.as_mut_ptr() as u64, 8, 0, 0)
    );
    println!("dns: netconfig with no buffer: {}", syscall(NETCONFIG, 0, 16, 0, 0));
    0
}
