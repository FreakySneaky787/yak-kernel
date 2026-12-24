# 33 – DHCP, DNS and HTTP

**Goal:** the machine gets its address from the network instead of having it written into the code, a program turns a *name* into an address, and a program fetches a web page – the first three protocols that sit *on top of* the UDP and TCP of chapters 31 and 32.
**You end up with:** a DHCP client in the kernel (`dhcp.rs`: DISCOVER – OFFER – REQUEST – ACK, with retransmission, used by `net::init`), a system call `netconfig` that tells a program what DHCP said, a DNS client and a small HTTP/1.0 client written as *libraries of the user crate* (`user/src/dns.rs`, `user/src/http.rs`),
two programs, `dns` and `http`, and two real servers on the host side that the tests talk to through the card: a web server (a shell script) and a name server (a Python script, written independently of the course's code).
**Code:** [`course/33-dhcp-dns-http/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/33-dhcp-dns-http)
(chapter 32 plus `kernel/src/dhcp.rs`, `kernel/src/appproto.rs` (the tests), `user/src/dns.rs`, `user/src/http.rs`, `user/src/bin/dns.rs`, `user/src/bin/http.rs`, `servers/httpd.sh`, `servers/dnsd.py`, `kernel/testdata/dhcp-*.hex`, `dns-vectors.*`; `net.rs`, `socket.rs`, `user.rs`, `run-qemu.sh`, the Makefile grow)
**What changed:** `diff -ru course/32-tcp course/33-dhcp-dns-http` (in the repository) shows every line this chapter adds.

## Background: three protocols, three kinds of "one more layer"
**DHCP** (RFC 2131, the options in RFC 2132) answers a question that every earlier chapter dodged: *what is my address?* Until now `net.rs` had the numbers of QEMU's user network written in (`10.0.2.15`, gateway `10.0.2.2`). A machine that has no address cannot receive a packet addressed to it – so the protocol has to work with
the *limited broadcast address* `255.255.255.255` and with the source address `0.0.0.0`. The exchange has four messages: the client broadcasts a **DISCOVER**, a server answers with an **OFFER** (it names an address, `yiaddr`, and the options), the client broadcasts a **REQUEST** for that address (broadcast, so that other servers see that
theirs was not taken), and the server answers with an **ACK** – or a **NAK** if it cannot give it. The messages are the format of BOOTP (RFC 951): 236 bytes of fixed fields, then, RFC 2131 says (section 3), "the first four octets of the 'options' field of the DHCP message contain the (decimal) values 99, 130, 83 and 99" – the *magic cookie* – and after it
the options, each `code, length, data`, ended by code 255 and padded with zeros. The ones this chapter uses (RFC 2132): 1 subnet mask, 3 router, 6 domain name server, 50 requested address, 51 lease time, 53 message type, 54 server identifier, 55 parameter request list.
A client that cannot receive a unicast datagram before it has an address "SHOULD set the BROADCAST bit in the 'flags' field to 1" (RFC 2131 4.1) – so the server answers with a broadcast, which is the only thing the client can read; this one does. Retransmission: the RFC says (4.1) a client "MUST adopt a retransmission strategy that incorporates a randomized exponential backoff
algorithm", and as an example, on a 10 Mb/s Ethernet, 4 seconds, then 8, doubling "up to a maximum of 64 seconds". **This chapter does not do that**: the server is QEMU on the same machine, the delays are 0.5, 1 and 2 seconds (three tries), and there is no random part. It is a boot-time client, not one for a network where servers
are slow – see the limits.

**DNS** (RFC 1035) turns a name into data. A *message* is a 12-byte header (id, flags, four counts), the **question** (name, type, class) and **resource records** (name, type, class, ttl, data). Names are *labels* – a length byte of at most 63 and that many characters – ended by a zero byte; RFC 1035 (2.3.4) limits labels to
63 and names to 255 octets and (also 2.3.4) UDP messages to 512 octets, "longer messages are truncated and the TC bit is set" (4.2.1). Names are compared without regard to case. To save room a name may end in a **pointer**: two bytes, the top two bits 1 and 1, then a 14-bit offset from the start of the message (4.1.4) – "the 10 and 01 combinations are reserved for future use".
Pointers are the dangerous part of DNS: a pointer that points to itself – or to a place that points back – makes a reader that follows it loop for ever, and the message that does that is a few bytes long and can come from anybody who can send a datagram to the port. This client follows only pointers that point *backwards*, to a place before the pointer; then every walk ends,
because the position gets smaller. A record of type **CNAME** says "this name is another name"; the answer to a question for the alias contains the CNAME and then the records of the name it points to, and a client has to follow that. Over **TCP** the same message is sent with its length in two bytes in front of it (4.2.2: "prefixed with a two byte length field").

**HTTP** (RFC 9110 for the meaning, RFC 9112 for HTTP/1.1 on the wire) is text: a request line `GET /path HTTP/1.0`, header lines, an empty line; the response is a status line `HTTP/1.0 200 OK`, header lines, an empty line and the *body*. The only hard part of a client is **where the body ends** (RFC 9112 6.3, in the order of its rules): a response to a request
with `204`, `304` or a `1xx` status has no body whatever the headers say; if there is a `Transfer-Encoding` whose last coding is `chunked`, the body is in chunks; else if there is a `Content-Length`, the body has that many bytes; else the body ends when the server closes the connection. A message with *both* headers "might indicate an attempt to perform request smuggling … or response
splitting … and ought to be handled as an error" (6.3 rule 3) – a client that believes the wrong one is a client that can be fooled. A client that is told `Content-Length: 100` and gets 10 bytes and a closed connection has *not* received the page, and must say so; RFC 9112 6.3 rule 6 says "the recipient MUST consider the message to be incomplete", and section 8 says a client that gets an incomplete response "MUST record the message as incomplete".
`Host` is the header that lets one server with one address serve many names: "A client MUST send a Host header field in all HTTP/1.1 request messages" (RFC 9112 3.2). This client speaks HTTP/1.0 (so it should never have to decode chunks: RFC 9112 6.1 says "A server MUST NOT send a response containing Transfer-Encoding unless the corresponding request indicates HTTP/1.1 (or later minor revisions)" – the test server of this chapter does it anyway, to see what the client does) and sends `Host` regardless – a
name-based server needs it, and the page `/host` of the test server shows it.

**What this chapter does not do** – the honest list first: no DHCP renewal, rebinding or release (the lease is read once, at boot; its length is stored and never used), no check of the address with ARP before it is used (RFC 2131 says "the client SHOULD probe the newly received address, e.g., with ARP"), the first OFFER is taken, no random delays; DNS asks for `A` records only
(no AAAA, no PTR, no MX), has no cache, no search list, no retry on another server, and a truncated answer is *reported* (`TruncatedAnswer`), not asked again over TCP automatically – the program `dns NAME tcp SERVER` is how you ask over TCP; HTTP is version 1.0 only, no chunked decoding (the client says so and stops), no redirects (a 301 is shown as a 301), no
`https` (TLS is not part of this course), no cookies, no keep-alive, no compression.

**Where the other machines come from.** QEMU's user network already has a DHCP server (10.0.2.2) – the kernel asks it, for real, at every boot – and a name server at 10.0.2.3 that *forwards* to the resolver of the host. In the sandbox where this chapter was written that resolver cannot be reached, so **real UDP lookups through QEMU can only be shown to time out or to say "no such name"**
(the test accepts the three answers that can honestly come). To test DNS with a real server anyway, two more `guestfwd` entries (chapter 32 made one for `cat`) start host programs for every connection of the guest to an invented address: `10.0.2.101` port 80 is `sh servers/httpd.sh` (a web server), and `10.0.2.102` port 53 is `python3 servers/dnsd.py`
(a name server that speaks DNS *over TCP* – so it needs a connection, not a datagram – written with Python's `struct`, with nothing in common with `user/src/dns.rs`). They are real peers: their bytes come through the card, through slirp's TCP and through the TCP of chapter 32. What I could not test: DNS over *UDP* against a server that answers – `dns local` does that between two sockets of one
program (a server and a client of one process, over `127.0.0.1`), which tests the code but not the card.

## Step 1: DHCP messages as functions on bytes
Like every packet so far: a message is made from numbers and read back into numbers, and nothing in these functions knows about a card or a clock. `discover` and `request` make the two messages of the client (both with the broadcast bit, both padded to 300 bytes, the size of a BOOTP message – RFC 951, from my own knowledge, not read; RFC 2131 only says a *client* must be ready to receive up to 576); `parse` reads any message.

```rust,file=kernel/src/dhcp.rs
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
```

```rust,file=kernel/src/dhcp.rs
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
```

The reader does what a program that reads data from the network must do: it checks the length *before* it reads a field (`TooShort`), that the hardware is Ethernet (`NotEthernetBootp`), the cookie (`BadCookie`), and every option's length against what is left (`BadOption`); it skips options it does not know by their length, accepts them in any order,
skips pad bytes, and accepts a message with no END (a truncated one stops at the end of the bytes). `lease_of` turns an OFFER or an ACK into a `Lease` – the address, mask, gateway and name server, the server and the seconds – and insists on the options a client cannot live without (`Incomplete`: no mask or no address).

```rust,file=kernel/src/dhcp.rs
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
```

## Step 2: the exchange, over an ordinary socket
`acquire` is a program like the ones of chapter 31: a socket bound to port 68, `send_to` 255.255.255.255:67, and `receive` with a time-out. It needs two things from the stack that chapters 30 and 31 did not have: a datagram *to* the limited broadcast address must go out with the MAC address `ff:ff:ff:ff:ff:ff`
(there is nobody to ask by ARP), and a datagram *from* 0.0.0.0 must be possible while the stack has no address. And the other way round: a stack that has no address (all zeros) must still accept a **UDP** datagram addressed to 255.255.255.255 – and *only* UDP: the stack answers a SYN to a closed port with a RST (chapter 32), and
must not do that to a broadcast. `net.rs` has these three cases and a test for each (the exact broadcast frame is compared with bytes made in Python; a broadcast SYN gets no RST; a stack that has an address ignores UDP for other addresses but takes the limited broadcast).

```rust,file=kernel/src/dhcp.rs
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
```

Two details: a message of another exchange (another `xid`) or of another kind is thrown away *and the wait goes on* (the deadline is not extended) – anybody on the network can broadcast a datagram to port 68; and a NAK for this exchange ends the wait with `Refused`.

## Step 3: the stack is configured by the exchange
`Config` gets a field, `dns`, and the stack a function `set_config`. `net::init` starts the thread of the network (chapter 32, bug #37) and then calls `configure_by_dhcp`: the stack gets the address 0.0.0.0, `acquire` runs, and the stack gets the lease – or, if nobody answers in three tries, the old fixed address of QEMU's user network (so that a network without a
DHCP server still boots; the lease is `None`, and the error says why).

```rust,file=kernel/src/net.rs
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
```

The system call `netconfig` (33) is how a program learns what it got – it writes the address, mask, gateway and name server as 4 × 4 bytes into a buffer of at least 16 bytes and returns 16 (`EINVAL` for a shorter buffer, `EFAULT` for a bad pointer, `ENETDOWN` if there is no card).

```rust,file=kernel/src/socket.rs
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
```

## Step 4: DNS as functions on bytes (a library of the user crate)
`user/src/dns.rs` has no heap (the user crate does not link an allocator): fixed buffers and `core` only. `build_query` writes the header (recursion desired, one question) and the question; `write_name` refuses an empty name, an empty label (`a..b`), a label of 64 bytes and a name over 253 characters (255 on the wire); one dot at the end is the root and is allowed.

```rust,file=user/src/dns.rs
pub fn build_query(id: u16, name: &str, qtype: u16, out: &mut [u8]) -> Result<usize, DnsError> {
    if out.len() < HEADER {
        return Err(DnsError::NoRoom);
    }
    out[0..2].copy_from_slice(&id.to_be_bytes());
    out[2..4].copy_from_slice(&FLAG_RECURSION_DESIRED.to_be_bytes());
    out[4..6].copy_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    out[6..12].fill(0); // no answers, no authority, no additional
    let mut at = HEADER;
    at += write_name(name, &mut out[at..])?;
    let tail = out.get_mut(at..at + 4).ok_or(DnsError::NoRoom)?;
    tail[0..2].copy_from_slice(&qtype.to_be_bytes());
    tail[2..4].copy_from_slice(&CLASS_IN.to_be_bytes());
    Ok(at + 4)
}
```

`read_name` is the careful part: it follows a pointer *only backwards*, refuses the bits 01 and 10 and a name that grows beyond 255 bytes, and reports *where the name ends in its own place* (after the zero byte, or after the first pointer) – the caller needs that to find the next field.

```rust,file=user/src/dns.rs
pub fn read_name(message: &[u8], start: usize, text: &mut [u8]) -> Result<(usize, usize), DnsError> {
    let mut at = start;
    let mut end = None; // where the name ends in its own place: set at the first pointer
    let mut written = 0;
    let mut total = 0;
    loop {
        let length = *message.get(at).ok_or(DnsError::Truncated)?;
        match length & 0xC0 {
            0x00 => {
                at += 1;
                if length == 0 {
                    return Ok((end.unwrap_or(at), written));
                }
                let label = message.get(at..at + length as usize).ok_or(DnsError::Truncated)?;
                total += 1 + length as usize;
                if total > MAX_NAME {
                    return Err(DnsError::Malformed);
                }
                if written > 0 {
                    *text.get_mut(written).ok_or(DnsError::NoRoom)? = b'.';
                    written += 1;
                }
                text.get_mut(written..written + label.len())
                    .ok_or(DnsError::NoRoom)?
                    .copy_from_slice(label);
                written += label.len();
                at += length as usize;
            }
            0xC0 => {
                let low = *message.get(at + 1).ok_or(DnsError::Truncated)?;
                let target = (usize::from(length & 0x3F) << 8) | usize::from(low);
                if target >= at {
                    // forwards or to itself: could go round in a circle for ever
                    return Err(DnsError::Malformed);
                }
                end.get_or_insert(at + 2);
                at = target;
            }
            _ => return Err(DnsError::Malformed), // 01 and 10 are not labels (RFC 1035 4.1.4 keeps them for later)
        }
    }
}
```

`parse_response` then checks that the message **is the answer to our question** before it believes a byte of it: QR set, the same id, exactly one question, the same name (compared without regard to case: a server may answer with another case, RFC 1035 2.3.3's rule – and some do it on purpose). Everything else is `NotOurAnswer`, and the program waits on. Then the RCODE (3 is "no such name"), the TC bit, and the records in order: a CNAME changes
the name that is looked for (it is read *in its place*, pointers and all) – at most 8 times, then it is a loop –, and the first `A` record for the name looked for is the answer. `build_response` is the other side – a server's answer for one name with an optional alias – and exists so that the tests, and the program `dns local`, can play a name server; the test compares what it makes with the bytes of the Python server.

```rust,file=user/src/dns.rs
pub fn parse_response(message: &[u8], id: u16, name: &str) -> Result<Answer, DnsError> {
    if message.len() < HEADER {
        return Err(DnsError::Truncated);
    }
    let flags = u16::from_be_bytes([message[2], message[3]]);
    if flags & FLAG_RESPONSE == 0 || u16::from_be_bytes([message[0], message[1]]) != id {
        return Err(DnsError::NotOurAnswer);
    }
    let questions = u16::from_be_bytes([message[4], message[5]]);
    let answers = u16::from_be_bytes([message[6], message[7]]);
    // the question comes back in the response: it must be ours (a server that answers another question is not answering us)
    let mut at = HEADER;
    let mut text = [0u8; MAX_NAME];
    if questions != 1 {
        return Err(DnsError::NotOurAnswer);
    }
    let (next, length) = read_name(message, at, &mut text)?;
    if !same_name(&text[..length], name) {
        return Err(DnsError::NotOurAnswer);
    }
    at = next + 4; // type and class
    if at > message.len() {
        return Err(DnsError::Truncated);
    }
    match (flags & RCODE_MASK) as u8 {
        0 => {}
        3 => return Err(DnsError::NoSuchName),
        other => return Err(DnsError::ServerError(other)),
    }
    if flags & FLAG_TRUNCATED != 0 {
        return Err(DnsError::TruncatedAnswer);
    }
    // the name we are looking for now: the one asked, then what the CNAMEs say
    let mut wanted = [0u8; MAX_NAME];
    let mut wanted_length = {
        let name = name.strip_suffix('.').unwrap_or(name);
        wanted[..name.len()].copy_from_slice(name.as_bytes());
        name.len()
    };
    let mut aliases = 0;
    for _ in 0..answers {
        let (next, length) = read_name(message, at, &mut text)?;
        let fixed = message.get(next..next + 10).ok_or(DnsError::Truncated)?;
        let kind = u16::from_be_bytes([fixed[0], fixed[1]]);
        let class = u16::from_be_bytes([fixed[2], fixed[3]]);
        let ttl = u32::from_be_bytes([fixed[4], fixed[5], fixed[6], fixed[7]]);
        let data_length = usize::from(u16::from_be_bytes([fixed[8], fixed[9]]));
        let data_at = next + 10;
        let data = message.get(data_at..data_at + data_length).ok_or(DnsError::Truncated)?;
        at = data_at + data_length;
        // an answer about another name (not the one we look for now) is not for us
        if class != CLASS_IN || !text[..length].eq_ignore_ascii_case(&wanted[..wanted_length]) {
            continue;
        }
        if kind == TYPE_A && data_length == 4 {
            return Ok(Answer {
                address: [data[0], data[1], data[2], data[3]],
                ttl,
                aliases,
            });
        }
        if kind == TYPE_CNAME {
            // the data is a name, and may use pointers into the message: it is read in its place
            let (_, target) = read_name(message, data_at, &mut wanted)?;
            wanted_length = target;
            aliases += 1;
            if aliases > 8 {
                return Err(DnsError::Malformed); // a chain of aliases that long is a loop
            }
        }
    }
    Err(DnsError::NoAddress)
}
```

## Step 5: HTTP as functions on bytes
`build_get` makes the request (`GET path HTTP/1.0`, `Host`, `User-Agent: yak`, `Connection: close`) and refuses a target with a space or a control character – a request line with a line break in it is how an attacker adds headers (*request splitting*). `parse_head` reads what has come so far: `NeedMore` until the empty line is there;
then the status line (`HTTP/1.` + digit, a space, three digits, optionally a space and a reason; `HTTP/2`, `http/1.1`, two digits, no space are refused), then the headers (no space between name and colon – RFC 9112 5.1 says a server must reject such a request and a *proxy* must remove the space; this client refuses – no empty name, only `\r\n` as the end of a line). `Content-Length` must be a clean number
(digits only, no sign, no `0x`, and not more than 2³¹−1) and a second one must be the same number. The answer is the *framing* of the body:

```rust,file=user/src/http.rs
pub fn parse_head(bytes: &[u8]) -> Result<Head, HttpError> {
    let head_length = find_head_end(bytes).ok_or(HttpError::NeedMore)?;
    let head = &bytes[..head_length - 2]; // up to and including the CR LF of the last line
    let mut lines = head.split(|&b| b == b'\n');
    let status_line = lines.next().ok_or(HttpError::BadStatusLine)?;
    let status_line = status_line.strip_suffix(b"\r").ok_or(HttpError::BadStatusLine)?;
    // HTTP/1.x SP 3DIGIT [ SP reason ]
    if status_line.len() < 12 || &status_line[..7] != b"HTTP/1." || status_line[8] != b' ' {
        return Err(HttpError::BadStatusLine);
    }
    let minor_version = match status_line[7] {
        digit @ b'0'..=b'9' => digit - b'0',
        _ => return Err(HttpError::BadStatusLine),
    };
    let code = &status_line[9..12];
    if !code.iter().all(u8::is_ascii_digit) || (status_line.len() > 12 && status_line[12] != b' ') {
        return Err(HttpError::BadStatusLine);
    }
    let status = u16::from(code[0] - b'0') * 100 + u16::from(code[1] - b'0') * 10 + u16::from(code[2] - b'0');

    let mut length: Option<usize> = None;
    let mut chunked = false;
    let mut other_coding = false;
    for line in lines {
        if line.is_empty() {
            break; // what follows the last LF
        }
        let line = line.strip_suffix(b"\r").ok_or(HttpError::BadHeader)?;
        let colon = line.iter().position(|&b| b == b':').ok_or(HttpError::BadHeader)?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        // no space between the name and the colon (RFC 9112 5.1: a response with one must be thrown away or repaired - this client refuses)
        if name.is_empty() || name.iter().any(|&b| b <= b' ') {
            return Err(HttpError::BadHeader);
        }
        let value = trim(value);
        if name.eq_ignore_ascii_case(b"content-length") {
            let number = parse_number(value).ok_or(HttpError::BadContentLength)?;
            if length.is_some_and(|before| before != number) {
                return Err(HttpError::BadContentLength);
            }
            length = Some(number);
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            // the last coding in the list decides (RFC 9112 6.3 rule 4)
            let last = value.rsplit(|&b| b == b',').next().map(trim).unwrap_or(&[]);
            if last.eq_ignore_ascii_case(b"chunked") {
                chunked = true;
            } else {
                other_coding = true;
            }
        }
    }
    // a response to a GET with these codes has no body whatever the headers say (RFC 9112 6.3 rules 1 and 2): 1xx, 204, 304
    let framing = if status < 200 || status == 204 || status == 304 {
        Framing::Length(0)
    } else if chunked {
        Framing::Chunked
    } else if other_coding {
        Framing::UntilClose
    } else if let Some(length) = length {
        Framing::Length(length)
    } else {
        Framing::UntilClose
    };
    Ok(Head {
        status,
        minor_version,
        head_length,
        framing,
    })
}
```

## Step 6: the programs `dns` and `http`
`user/src/bin/dns.rs` has a mode for each thing the tests need: `config` (what DHCP said), `local` (a name server and a client in one program over `127.0.0.1`: an alias, a name in capitals, no such name, no such type, a forged answer with another id in front of every real one, and one question to nobody), `NAME` (a real query over UDP to the name server of the lease), `NAME tcp SERVER`
(over TCP) and `bad` (names and buffers that must be refused). `query_udp` is the part with a real peer – the wait loop *throws away* what is not an answer to *this* question and what does not come from the server asked:

```rust,file=user/src/bin/dns.rs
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
```

`user/src/bin/http.rs` connects, writes the request, reads until the head is complete (at most 2048 bytes of head), and then reads the body as the head says: for `Content-Length n` until *exactly* n bytes have come – and if the server closes before, says so and exits with 1; for a body that ends with the connection until `read` gives 0; for `chunked` it says that it does not decode it and stops.
The program prints what it counted – *not* the whole body if it is long (the 13893 bytes of `/big` are counted, not shown).

```rust,file=user/src/bin/http.rs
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
```

**The servers.** `servers/httpd.sh` is about fifty lines of POSIX shell: it reads the request line and the headers from standard input and writes a response to standard output; QEMU makes both ends of the pipe a TCP connection. Its pages: `/` (20 bytes with `Content-Length`), `/host` (the `Host` header it received), `/big` (3000 lines, 13893 bytes), `/nolength` (no length: ends with the connection),
`/short` (says 100, sends 10), `/moved` (301 with `Location`), `/chunked` (chunked body), and a 404 for everything else. `servers/dnsd.py` answers `yak.test` (an address), `www.yak.test` (a CNAME and an address, the address record's name a *pointer into the CNAME's data*), `big.yak.test` (five addresses), `trunc.yak.test` (no records, TC set), `loop.yak.test` (a CNAME whose data is a pointer to itself),
`NXDOMAIN` for any other name and an empty answer for any other type.

## The tests
`make test` runs 391 tests in the kernel (chapter 32: 353). New: 9 in `dhcp.rs`, 3 in `net.rs` and 25 in `appproto.rs` – and one more in `appproto.rs`, `a_name_of_more_than_255_bytes_is_refused_however_much_room_there_is`, added after the exercises showed a gap in the tests, see `docs/exercises.md`.

**DHCP on bytes, with byte strings made by Python** (`kernel/testdata/dhcp-vectors.py`, written for this chapter, not by the code it tests): the DISCOVER has exactly these 300 bytes (fixed fields, cookie, option 53 = 1, option 55 = 1,3,6,51, END, zeros, the broadcast bit) and the REQUEST names the address (50) and the server (54); an OFFER and an ACK are read to
the numbers that were put in (an ACK with two name servers: the first is taken); a NAK has a type and no lease; a message that is too short, one with another cookie, one of another hardware type, and an option whose length runs past the end are each refused with their own error; options in another order, pad bytes and unknown options give the same lease;
an OFFER without an address or a mask is no lease.
**The wait on the wire, with two sockets of the kernel talking over 127.0.0.1** (`the_client_takes_only_the_message_of_its_own_exchange_and_of_the_kind_it_waits_for`): before the right OFFER come an OFFER of another exchange, an ACK of ours (wrong kind), a message that a *client* would send and 50 bytes of nothing – none is taken; with nothing but those the wait ends at its time (300 ms) with `NoAnswer`;
a NAK of our exchange is `Refused`, one of another exchange is ignored. **This test was added after counter-check A found that nothing tested it – see below.**
**On the real network:** `the_boot_asked_qemus_dhcp_server_and_got_the_address_of_the_user_network` – the lease of the boot is 10.0.2.15/24, gateway 10.0.2.2, name server 10.0.2.3, server 10.0.2.2, **86400 seconds** (the first version of the test guessed 0; the real value is 86400 – a day – which is what QEMU's server gives, and the test now says so).

**In `net.rs`:** the frame that `udp_send_step` makes to 255.255.255.255 is exactly the one in `dhcp-discover-frame.hex` (destination MAC `ff:ff:ff:ff:ff:ff`, source IP 0.0.0.0, checksums that check); a stack without an address delivers a broadcast UDP datagram to the socket on port 68 and answers a broadcast SYN with *nothing*; a stack *with* an address ignores a UDP datagram for another or a
multicast address, and takes one for 255.255.255.255.

**DNS and HTTP on bytes** (`appproto.rs` compiles the very files of the user crate into the test kernel, so the tests check the code the programs run):
- the query for `example.org` has exactly the 29 bytes of the Python vector, with and without a final dot, for type A and AAAA; names that are no good (`""`, `.`, `..`, `a..b`, `.a`, `a.b..`, a label of 64) are `BadName`, a name of 253 characters passes and one of 254 does not; a buffer of exactly 29 bytes works, of 28 is `NoRoom`;
- responses: an address with ttl; the question in other case; **an alias followed through pointers** in the name of the record and in the data of the CNAME; a chain of 2; another name's record first; ten aliases in a row are refused;
- what is not an address: NXDOMAIN, SERVFAIL (`ServerError(2)`), REFUSED (5), TC, an empty answer, an AAAA record only, a record of class CH – each is told for what it is;
- **not our answer:** another id, QR clear, another question, no question, a question for another name than the one asked;
- **bad pointers:** forward, to itself, label bits 01 and 10 – all `Malformed`; an RDLENGTH that runs past the end, a cut in the question, 11 bytes: `Truncated`;
- **robustness:** every prefix of every response, and every byte of every response changed to eight values (0, 1, 0x3F, 0x40, 0x80, 0xBF, 0xC0, 0xFF), is fed to the reader – more than 20000 messages. The test passes if the reader never panics (an index out of range would stop the kernel); the answer may be anything.
- `build_response` makes the bytes of the Python vectors (plain, alias with a pointer into the CNAME's data, NXDOMAIN); the TCP frame has the two length bytes;
- HTTP: the request has exactly the bytes shown above; a target with a space, a line break, or no slash is refused; the size of the buffer is exact; heads: `Content-Length`, `HTTP/1.1` with no reason phrase and a header in capitals with spaces around the value; no length means until close; **chunked** alone and last in a list (not when `chunked` is not last); chunked wins over `Content-Length`;
  204, 304, 100 and 101 have no body whatever the headers say; **every prefix of a good head is "more, please"**; fourteen kinds of bad head are each refused with the right error; nine kinds of bad `Content-Length` (`abc`, `-1`, `+5`, `5 5`, empty, `0x10`, 11 digits, 2³¹, `1.5`) are refused, two equal values are fine, two different are an error.

**The programs against the real servers:**
- `dns config` prints what the lease said; `dns local` prints the exact output shown below, *and not one frame goes to the card* (the counter of sent frames does not change);
- `dns NAME tcp 10.0.2.102` against the Python name server: `yak.test`, `www.yak.test` (with one alias), `WWW.YAK.TEST`, `big.yak.test` (five records, the first is taken), `nope.test` (no such name), `trunc.yak.test` (`TruncatedAnswer`), `loop.yak.test` (`Malformed`);
- `dns yak.test` goes over UDP to 10.0.2.3: the first line says so, the second is *one of three* – the honest ones: "no such name", "no answer in time", or the server's failure 2 – because the host's resolver is not under the test's control;
- `http` fetches `/`, a 404 (and `/a_b`), the 301, `/nolength`, `/short` (exit 1: "the body is incomplete: 10 of 100 bytes"), `/chunked` (exit 1), `/big` (13893 bytes, 3000 lines, many frames, no frame dropped) – each with the exact output;
- `http yak.test /host dns-tcp 10.0.2.102` looks the name up and the page says `Host: yak.test`; a closed port on the host behind QEMU's gateway (`10.0.2.2`) is `-111` (`ECONNREFUSED`) and an address nobody has is `-113` (`EHOSTUNREACH`); wrong arguments are `exit 2` with a usage line;
- **a hundred pages in a row** lose no frame, no heap and no file table (the first ten make the tables as big as they get).

## Real transcript
A real boot (`make run` style, commands typed through the QEMU monitor), copied from the serial output:

```text
sh> dns config
dns: address 10.0.2.15 mask 255.255.255.0 gateway 10.0.2.2 name server 10.0.2.3
sh> dns local
dns: an answer with another id is thrown away
dns: yak.test is 10.0.2.101 (ttl 300 s, 0 alias(es))
dns: an answer with another id is thrown away
dns: www.yak.test is 10.0.2.101 (ttl 300 s, 1 alias(es))
dns: an answer with another id is thrown away
dns: YAK.Test is 10.0.2.101 (ttl 300 s, 0 alias(es))
dns: an answer with another id is thrown away
dns: nope.test: no such name
dns: an answer with another id is thrown away
dns: (AAAA)
dns: yak.test: the name exists, but has no address of this kind
dns: yak.test: no answer in time
dns: 3 of the 6 lookups gave no address
sh> dns yak.test tcp 10.0.2.102
dns: yak.test is 10.0.2.101 (ttl 300 s, 0 alias(es))
sh> dns www.yak.test tcp 10.0.2.102
dns: www.yak.test is 10.0.2.101 (ttl 300 s, 1 alias(es))
sh> dns big.yak.test tcp 10.0.2.102
dns: big.yak.test is 10.0.2.101 (ttl 300 s, 0 alias(es))
sh> dns trunc.yak.test tcp 10.0.2.102
dns: trunc.yak.test: Dns(TruncatedAnswer)
[exit 1]
sh> dns loop.yak.test tcp 10.0.2.102
dns: loop.yak.test: Dns(Malformed)
[exit 1]
sh> dns yak.test
dns: asking 10.0.2.3 (UDP port 53)
dns: yak.test: no such name
[exit 1]
sh> http 10.0.2.101 /
http: status 200
hello from the host
http: body of 20 bytes (1 lines), as Content-Length said
sh> http yak.test /host dns-tcp 10.0.2.102
http: yak.test is 10.0.2.101
http: status 200
Host: yak.test
http: body of 15 bytes (1 lines), as Content-Length said
sh> http 10.0.2.101 /big
http: status 200
http: body of 13893 bytes (3000 lines), as Content-Length said
sh> http 10.0.2.101 /nolength
http: status 200
the end of this body is the end of the connection
http: body of 50 bytes (1 lines), the server closed the connection
sh> http 10.0.2.101 /short
http: status 200
http: the body is incomplete: 10 of 100 bytes, then the server closed
[exit 1]
sh> http 10.0.2.101 /chunked
http: status 200
http: the body is chunked - this client does not decode that
[exit 1]
sh> http 10.0.2.2:81 /
http: connect to 10.0.2.2 port 81: -111
[exit 1]
sh> http 10.0.2.77 /
http: connect to 10.0.2.77 port 80: -113
[exit 1]
sh> http yak.test /
http: yak.test: NoSuchName
[exit 1]
```

Read three things in it with care. **`dns yak.test` says "no such name"** – that is a real answer from the name server at 10.0.2.3, which the client parsed: a message with *our* id and *our* question and the RCODE 3. `yak.test` does not exist (`.test` is reserved for tests, RFC 6761 – from my own knowledge, not read), so the answer is right for that name;
*why* QEMU gives it while the host's resolver cannot be reached here, I did not look into. It proves that a real datagram goes out of the card to 10.0.2.3 and a real answer comes back and is read – **it does not prove that a name that exists would be found over UDP**; for that the TCP server is the evidence, and only for the TCP path.
**`dns local`** has *three* failures of six: the name that does not exist, the name of the wrong type, and the question to nobody – all three expected. And **`http yak.test /`** without `dns-tcp` goes through the same UDP path and ends with the same "no such name" – so a name can be fetched only with `dns-tcp 10.0.2.102` in this sandbox.

**Is the address really from the server?** The way to tell is to make the server give another one. QEMU's user network has an option for that (`dhcpstart`, "the first of the 16 IPs the built-in DHCP server can assign" – from my own knowledge of the QEMU manual; the option exists, as the next lines show). With `dhcpstart=10.0.2.40` added to the `-netdev` line of `run-qemu.sh` for one boot (the line was put back afterwards):

```text
sh> dns config
dns: address 10.0.2.40 mask 255.255.255.0 gateway 10.0.2.2 name server 10.0.2.3
sh> http 10.0.2.101 /
http: status 200
hello from the host
http: body of 20 bytes (1 lines), as Content-Length said
```

The kernel's address is 10.0.2.40 – a number that is *nowhere in the code* – and the whole stack (ARP, TCP, the web page) works with it. (The unit tests that expect 10.0.2.15 would be red in that boot; they were not run with it.)

## Counter-checks
Counter-checks, one run each, in the sandbox; the results are the real ones. Mutations in `user/src/*.rs` change the copy in the test kernel *and* the programs on the test disk (the mutation script runs `make user` first).

| | what I broke | what went red (real result) |
|---|---|---|
| A | the exchange number (`xid`) of a reply not checked | **nothing went red** – the first time. No test sent the client a message of another exchange; QEMU's server always answers with the right one. I wrote `the_client_takes_only_the_message_of_its_own_exchange_and_of_the_kind_it_waits_for` (two sockets over 127.0.0.1 send other messages first) and ran A again: red, `left: (305419897, [6, 6, 6, 6])`, `right: (305419896, [10, 0, 2, 15])` – the client took the OFFER of the *other* exchange |
| B | the magic cookie not checked | `a_message_that_is_no_good_is_refused_for_the_right_reason`: `Ok(Message { … })` instead of `Err(BadCookie)` |
| C | the stack takes *any* protocol to 255.255.255.255 (not only UDP) | `what_a_server_sends_to_everybody_reaches_the_socket_of_port_68_but_a_tcp_segment_to_everybody_does_not`: "the SYN to everybody got no RST" – the stack answered a broadcast SYN with a RST |
| D | `net::init` does not ask DHCP | `the_boot_asked_qemus_dhcp_server_and_got_the_address_of_the_user_network`: "the DHCP server of QEMU answered at boot" – no lease |
| E | a datagram to 255.255.255.255 goes out by ARP (like any other address) | the same test as D: nothing can be sent, there is nobody to ask – the DISCOVER never leaves |
| F | a DNS pointer may point forwards (the check `target >= at` removed) | **the test hangs** (the 90-second timeout of `run-qemu.sh`): `dns loop.yak.test tcp 10.0.2.102` – a CNAME whose data is a pointer to itself – makes the *program* loop for ever in ring 3. The last line before the timeout is the output of the test before it |
| G | a CNAME does not change the name that is looked for | `a_name_is_looked_up_at_a_real_name_server_over_tcp`: `www.yak.test` is "the name exists, but has no address of this kind" instead of the address (the real Python server's answer, through the card) |
| H | the limit of 8 aliases raised to 80 | `an_alias_is_followed_through_pointers_in_the_name_and_in_the_data`: ten aliases give `Err(NoAddress)` instead of `Err(Malformed)` |
| I | the id of a response not compared | `a_message_that_is_not_the_answer_to_our_question_is_not_taken`: `Ok(Answer { address: [1, 2, 3, 4], … })` instead of `Err(NotOurAnswer)` |
| J | names compared with case (`==` instead of without regard to case) | `a_name_server_and_a_client_in_one_program_talk_every_kind_of_answer…`: "4 of the 6 lookups gave no address" instead of 3 – `YAK.Test` is not found |
| K | 204 and 304 not special: the `Content-Length` of the head decides | `the_head_of_a_response_says_the_status_and_how_the_body_ends`: "204 No Content" gives `Length(50)` instead of `Length(0)` |
| L | two `Content-Length` headers that disagree are accepted | `a_content_length_that_is_not_a_clean_number_or_that_disagrees_with_itself_is_refused`: `Ok(Head { … framing: Length(6) })` instead of `Err(BadContentLength)` |
| M | the program `http` does not check that all `Content-Length` bytes came | `a_web_page_comes_from_a_real_server_behind_the_card`: `/short` prints "body of 100 bytes … as Content-Length said" after 10 bytes instead of "the body is incomplete: 10 of 100 bytes" |

How to read the table: the test harness **stops at the first red test**, and the tests run in the order of the names of their modules – `ahci`, `appproto`, …, `dhcp`, `net`, … So the red test shown is the first one in that order; it does not say that no other test would have found the same break. (For example, I and J are also found by the unit tests on bytes, but the first red one comes earlier in the order.) A mutation of `user/src/*.rs` changes
the copy that is compiled into the test kernel *and* the program on the test disk (the script runs `make user` and `make programs` before the test and again after the file is put back). Every row but A went red the first time; A is the one that taught something. F is red by *time-out*, which is how an endless loop shows itself in this test harness – there is no better test of "this reader ends" than a message that would make it not end.

## What can go wrong

- **A closed port of a forwarded address is not refused by QEMU.** The first version of the test asked `10.0.2.101` port 81 (the address of the web server behind `guestfwd`, but only port 80 is forwarded) and expected `-111`. QEMU's user network tries every other port *on the host's network*: in the sandbox where I wrote the chapter the host answered with a reset at once, on a GitHub runner nobody answered and the call ended with `-110` after 3 seconds – the first CI run of this chapter failed in chapters 33 to 36 for that reason (bug #41; the log of the run is the source). The test now asks `10.0.2.2`, which QEMU turns into the host's loopback, where an unused port is refused on every machine (chapter 32's test of a closed port at `10.0.2.2` passed on the runner too). What the kernel does with a reset is tested without QEMU in `tcp.rs`.
- **The test at the heart of DHCP was a guess.** The first version of the test said the lease lasts 0 seconds (I had not looked); the real server says 86400. A test that asserts what the code does by luck is worse than none – it now asserts the value QEMU gives, in a test that names QEMU.
- **A broadcast is a promise to many.** A stack that accepts *every* datagram to 255.255.255.255 would answer a TCP SYN to a closed port with a RST *to everybody who sent it* – a broadcast storm waiting. That is why the stack takes the limited broadcast for UDP only, and a test sends a broadcast SYN.
- **A DNS answer is data from the network, not from a friend.** Everything the reader trusts is checked before it is used: the id, the question, a pointer's direction, a length against what is left, a label against 63, the number of aliases. And the 20000-message test is there because the *next* bug in this code would be one that
  my own tests did not think of.
- **A name that exists is not an address.** `NoAddress` and `NoSuchName` are different answers, and a program that treats both as "not found" tells the user the wrong thing when a name has only an IPv6 address. Here they are two lines of output.
- **"The server closed" is not always an error, and not always fine.** With `Content-Length` it is an error when the bytes are fewer; without it, it is the end of the body. A client that does not tell these apart shows half a page as a whole one – and calls it a success.
- **The test of UDP DNS against QEMU is soft on purpose.** A test that expected "no such name" would fail on a machine whose resolver is *reachable and answers SERVFAIL*, and one that expected an address needs the Internet. The three accepted lines are the honest ones; the page does not claim more.
- **A missed count.** The headers of chapters 29 to 32 in the Makefile say "type thirty-one … thirty-nine commands", and the real number of `ret` keys in each is two less; the header of this chapter says *forty-two*, which is the count of `ret` tokens in `TYPED` (the earlier chapters are left as they were).

## The limits of this chapter
DHCP: no renewal or rebinding or release (the lease time is stored and never used), no ARP probe of the new address, no random part in the delays, 0.5/1/2 s instead of 4/8/16 s, the first OFFER wins, options 1, 3, 6, 51 and 54 only (no NTP, no search domain, no MTU), no `giaddr`/relay, no BOOTP-only answers (a reply without option 53 is not taken). DNS: A records only; over UDP up to 512
bytes (no EDNS0); a truncated answer is reported, not retried over TCP by itself; no cache (every `http` call asks again); one server; no search list; names are ASCII – no IDNA, no `\.` escapes in a label; no DNSSEC. HTTP: 1.0 only, a GET only, no redirects, no chunked decoding, no `https`, a head of at most 2048 bytes, a body is counted, not stored; the output shows only 256 bytes of it. The real
UDP DNS path could be tested only against a failing resolver; and the test servers need `sh` and `python3` on the host.

## Run it
```sh
cd course/33-dhcp-dns-http
make run
```
In the kernel's shell: `run /bin/dns config`, `run /bin/dns local` – or start `run /bin/sh` and type `dns www.yak.test tcp 10.0.2.102` and `http 10.0.2.101 /big`.

## Experiments
1. `dns local` says "an answer with another id is thrown away" before every real answer. Make the client *accept* the first answer whatever its id (counter-check I does that) – which line of the output changes, and what would a real attacker need to know to do the same to the real client?
2. Add a path `/sleep` to `servers/httpd.sh` that waits ten seconds before it answers. What does `http` print? Which time-out is it – and what would you set it to for a real page?
3. Add `dhcpstart=10.0.2.40` to the `-netdev` line of `run-qemu.sh` and run `make test`. Which tests are red, and why is that *right*? Which line of the page's transcript above would show it on a real boot?
   (Harder: stop the DHCP server from answering – how? – change `WAITS_MS` to the RFC's `[4000, 8000, 16000]` and measure the boot. Is `net::lease()` `None` afterwards, and which address does the stack have?)
4. Make `parse_response` take the *last* A record and run `dns big.yak.test tcp 10.0.2.102`. Which test changes – and is it a bug, a choice, or neither? (RFC 1035 does not say which of several addresses to prefer.)
5. Write a `servers/httpd.sh` page that sends `Content-Length: 5` and `Transfer-Encoding: chunked` together, and teach the client what RFC 9112 6.3 rule 3 says about it.

## Next
A kernel that has a name server, a web client and a DHCP client has a lot of code that reads bytes from strangers – and one more piece that it never turned on: the processor's own guards against the kernel *itself* touching what it should not. Chapter 34 turns on **SMEP** and **SMAP** (the kernel may not execute or read user pages by accident), and moves the floating-point state of the threads
to **XSAVE**.
