//! `http HOST[:PORT] PATH [dns-tcp SERVER]` (chapter 33): the smallest web client.
//!
//! It finds the address of HOST (an address written with dots is taken as it is; a name is looked up by DNS - over UDP at the name server
//! DHCP named, or, with `dns-tcp SERVER`, over TCP at SERVER), makes a TCP connection to port 80 (or PORT), sends `GET PATH HTTP/1.0`, reads
//! the head of the response and then the body as its framing says (`Content-Length`, or until the server closes), and prints the status, the
//! body (if it is short) and what it counted.
//!
//! On the test disk the server is the host script `servers/httpd.sh`, which QEMU starts for every connection to 10.0.2.101 port 80.

#![no_std]
#![no_main]

use ulib::dns::{self, DnsError, MAX_UDP, TYPE_A};
use ulib::http::{self, Framing, HttpError};
use ulib::{
    address, close, connect, entry, netconfig, println, read, recvfrom, sendto, set_timeout, shutdown, socket, split,
    stream_socket, write,
};

entry!(main);

/// The head of a response is read into this: a head longer than that is refused.
const HEAD_BUFFER: usize = 2048;

fn main(args: &str) -> u64 {
    let mut words = args.split_whitespace();
    let (Some(host), Some(path)) = (words.next(), words.next()) else {
        println!("http: usage: http HOST[:PORT] PATH [dns-tcp SERVER]");
        return 2;
    };
    let dns_tcp = match (words.next(), words.next()) {
        (Some("dns-tcp"), Some(server)) => match parse_ip(server) {
            Some(server) => Some(server),
            None => {
                println!("http: {} is no address", server);
                return 2;
            }
        },
        (None, _) => None,
        _ => {
            println!("http: usage: http HOST[:PORT] PATH [dns-tcp SERVER]");
            return 2;
        }
    };
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => match port.parse::<u16>() {
            Ok(port) if port != 0 => (name, port),
            _ => {
                println!("http: {} is no port", port);
                return 2;
            }
        },
        None => (host, 80),
    };
    let ip = match parse_ip(name) {
        Some(ip) => ip,
        None => match resolve(name, dns_tcp) {
            Some(ip) => ip,
            None => return 1,
        },
    };
    get(host, ip, port, path)
}

fn parse_ip(text: &str) -> Option<[u8; 4]> {
    let mut ip = [0u8; 4];
    let mut parts = text.split('.');
    for byte in ip.iter_mut() {
        *byte = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(ip)
}

/// Prints an address (no heap: byte by byte).
struct Ip([u8; 4]);

impl core::fmt::Display for Ip {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{}.{}.{}", self.0[0], self.0[1], self.0[2], self.0[3])
    }
}

/// The address of `name`, by DNS: over TCP at `server` if there is one, else over UDP at the name server of the DHCP answer.
fn resolve(name: &str, server_tcp: Option<[u8; 4]>) -> Option<[u8; 4]> {
    let mut message = [0u8; MAX_UDP + 2];
    let id = 0x4848;
    let length = match dns::build_query(id, name, TYPE_A, &mut message[2..]) {
        Ok(length) => length,
        Err(error) => {
            println!("http: {} is no name: {:?}", name, error);
            return None;
        }
    };
    let result = if let Some(server) = server_tcp {
        // over TCP: the length in front, then the message; the answer the same way
        let fd = stream_socket() as u64;
        set_timeout(fd, 3000);
        if connect(fd, address(server, 53)) != 0 {
            println!("http: no connection to the name server {}", Ip(server));
            close(fd);
            return None;
        }
        message[..2].copy_from_slice(&(length as u16).to_be_bytes());
        write(fd, &message[..2 + length]);
        let mut got = 0;
        let mut expected = 2;
        let mut answer = [0u8; MAX_UDP + 2];
        while got < expected {
            let count = read(fd, &mut answer[got..expected]);
            if count <= 0 {
                break;
            }
            got += count as usize;
            if got >= 2 {
                expected = (2 + usize::from(u16::from_be_bytes([answer[0], answer[1]]))).min(answer.len());
            }
        }
        close(fd);
        if got < expected || got < 2 {
            println!("http: the name server's answer is not complete");
            return None;
        }
        dns::parse_response(&answer[2..got], id, name)
    } else {
        let Ok(config) = netconfig() else { return None };
        let fd = socket() as u64;
        set_timeout(fd, 2000);
        sendto(fd, &message[2..2 + length], address(config.dns, 53));
        let mut answer = [0u8; MAX_UDP];
        let result = loop {
            match recvfrom(fd, &mut answer) {
                Err(error) => {
                    println!("http: no answer from the name server {} ({})", Ip(config.dns), error);
                    close(fd);
                    return None;
                }
                Ok((count, from)) => {
                    if split(from) != (config.dns, 53) {
                        continue;
                    }
                    match dns::parse_response(&answer[..count], id, name) {
                        Err(DnsError::NotOurAnswer) => continue,
                        other => break other,
                    }
                }
            }
        };
        close(fd);
        result
    };
    match result {
        Ok(answer) => {
            println!("http: {} is {}", name, Ip(answer.address));
            Some(answer.address)
        }
        Err(error) => {
            println!("http: {}: {:?}", name, error);
            None
        }
    }
}

fn get(host: &str, ip: [u8; 4], port: u16, path: &str) -> u64 {
    let fd = stream_socket() as u64;
    set_timeout(fd, 3000);
    let connected = connect(fd, address(ip, port));
    if connected != 0 {
        println!("http: connect to {} port {}: {}", Ip(ip), port, connected);
        close(fd);
        return 1;
    }
    let mut request = [0u8; 512];
    let length = match http::build_get(host, path, &mut request) {
        Ok(length) => length,
        Err(error) => {
            println!("http: no request: {:?}", error);
            close(fd);
            return 2;
        }
    };
    if write(fd, &request[..length]) != length as i64 {
        println!("http: the request was not sent");
        close(fd);
        return 1;
    }
    // the head: read until the empty line is there
    let mut buffer = [0u8; HEAD_BUFFER];
    let mut have = 0;
    let head = loop {
        match http::parse_head(&buffer[..have]) {
            Ok(head) => break head,
            Err(HttpError::NeedMore) => {}
            Err(error) => {
                println!("http: the head is no good: {:?}", error);
                close(fd);
                return 1;
            }
        }
        if have == buffer.len() {
            println!("http: the head is longer than {} bytes", HEAD_BUFFER);
            close(fd);
            return 1;
        }
        let count = read(fd, &mut buffer[have..]);
        if count <= 0 {
            println!("http: the connection ended inside the head ({})", count);
            close(fd);
            return 1;
        }
        have += count as usize;
    };
    println!("http: status {}", head.status);
    if head.framing == Framing::Chunked {
        println!("http: the body is chunked - this client does not decode that");
        close(fd);
        return 1;
    }
    // the body: what came with the head, then what comes
    let mut body_bytes = have - head.head_length;
    let mut lines = buffer[head.head_length..have].iter().filter(|&&b| b == b'\n').count();
    let mut shown = [0u8; 256];
    let mut shown_length = body_bytes.min(shown.len());
    shown[..shown_length].copy_from_slice(&buffer[head.head_length..head.head_length + shown_length]);
    let mut ended_by_server = false;
    loop {
        if let Framing::Length(n) = head.framing {
            if body_bytes >= n {
                break;
            }
        }
        let count = read(fd, &mut buffer);
        if count == 0 {
            ended_by_server = true;
            break;
        }
        if count < 0 {
            println!("http: reading failed: {}", count);
            close(fd);
            return 1;
        }
        let count = count as usize;
        lines += buffer[..count].iter().filter(|&&b| b == b'\n').count();
        let room = shown.len() - shown_length;
        let take = room.min(count);
        shown[shown_length..shown_length + take].copy_from_slice(&buffer[..take]);
        shown_length += take;
        body_bytes += count;
    }
    close(fd);
    if let Framing::Length(n) = head.framing {
        if body_bytes != n {
            println!(
                "http: the body is incomplete: {} of {} bytes, then the server closed",
                body_bytes, n
            );
            return 1;
        }
    }
    if body_bytes <= shown.len() {
        write(1, &shown[..shown_length]);
        if shown_length > 0 && shown[shown_length - 1] != b'\n' {
            println!();
        }
    }
    match head.framing {
        Framing::Length(n) => println!("http: body of {} bytes ({} lines), as Content-Length said", n, lines),
        _ => println!(
            "http: body of {} bytes ({} lines), the server closed the connection{}",
            body_bytes,
            lines,
            if ended_by_server { "" } else { "?" }
        ),
    }
    let _ = shutdown;
    0
}
