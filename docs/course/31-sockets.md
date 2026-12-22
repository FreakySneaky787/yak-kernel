# 31 – UDP and sockets

**Goal:** programs in ring 3 reach the network: a program sends a datagram to a port of another machine and receives the answer – through
system calls, with a file descriptor as the handle, like a file or a pipe.
**You end up with:** UDP (RFC 768) with its pseudo-header checksum, a table of sockets with ports and queues, the system calls `socket`,
`bind`, `sendto`, `recvfrom` and `set_timeout`, a program `udp` that talks to itself over 127.0.0.1 and downloads a file from QEMU's TFTP
server – a real server on the other side of the card.
**Code:** [`course/31-sockets/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/31-sockets)
(chapter 30 plus `udp.rs`, `socket.rs`, the program `user/src/bin/udp.rs`; `net.rs`, `files.rs`, `user.rs` and `run-qemu.sh` grow)
**What changed:** `diff -ru course/30-network course/31-sockets` (in the repository) shows every line this chapter adds.

## Background: a port says which program
An IPv4 address brings a packet to a *machine*. **UDP** (RFC 768) adds two 16-bit **ports** – source and destination – and so says which
program on that machine the datagram is for. RFC 768's own words about what it is and what it is not: "This protocol provides a procedure for
application programs to send messages to other programs with a minimum of protocol mechanism. The protocol is transaction oriented, and delivery
and duplicate protection are not guaranteed. Applications requiring ordered reliable delivery of streams of data should use the Transmission
Control Protocol (TCP)" – that is chapter 32.

The header is eight bytes: source port, destination port, length (header and data), checksum; then the data. Everything is big-endian again.
The **checksum** is the one of chapter 30 (RFC 1071) but over more than the datagram. RFC 768: it is "the 16-bit one's complement of the one's complement sum
of a pseudo header of information from the IP header, the UDP header, and the data, padded with zero octets at the end (if necessary) to make a multiple of
two octets" – the pseudo header being the source address, the destination address, a zero byte, the protocol (17) and the UDP length, 12 bytes
that are never sent as such. "This information gives protection against misrouted datagrams": the same bytes sent to another address do not check any more. Two special
cases: a computed checksum of 0 "is transmitted as all ones", because 0 in the field means "the sender made none"; and a receiver accepts a field of 0.

A **socket** is the program's end of such an exchange: a port, and the datagrams that came for it and are not taken yet. In Unix it is a file descriptor, and
that is what it is here: `socket()` gives the lowest free descriptor of the program's table (chapter 22), which can be `dup`ed, is closed by `close`, and is closed
by the kernel when the program ends. What a descriptor leads to is, since chapter 27, one of several things (`Open`): the console, a file, a pipe end – and now a socket.

**Where the other machine comes from.** QEMU's user network has a TFTP server built in (`-netdev user,tftp=DIR`): the QEMU manual (`qemu-options.hx`, read
on 2026-12-22) says "The files in dir will be exposed as the root of a TFTP server. The TFTP client on the guest must be configured in binary mode … The built-in TFTP
server is read-only". TFTP (RFC 1350) is a protocol small enough to write in one screen: a read request is the opcode 1, the name of the file, a zero byte, the mode `octet`, a zero byte –
sent to port 69; the answer is DATA packets (opcode 3, block number, up to 512 bytes), each of which the client acknowledges (opcode 4, block number); "a data packet of less than 512 bytes
signals termination of a transfer" (RFC 1350). It is a *real* UDP server: it answers only if the datagram is built right – addresses, ports, lengths and the checksum. `run-qemu.sh`
makes two files for it: `hello.txt` (one line) and `numbers.txt` (the numbers 1 to 300, 1092 bytes, three blocks).

## Step 1: UDP as functions on bytes (`udp.rs`)
Like the packets of chapter 30: the functions that make and read a datagram know nothing of the card.

```rust,file=kernel/src/udp.rs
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
```

```rust,file=kernel/src/udp.rs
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
```

The reader cuts the data at the *length field* (a short Ethernet frame is padded to 60 bytes; the padding is no part of the datagram), refuses a length that is shorter than the
header or longer than what came, and checks the checksum – including the pseudo header, which is why it needs the two IPv4 addresses of the packet the datagram came in.

## Step 2: the table of sockets
`SocketTable` is the kernel's side of the sockets: for each one a number, the port it is bound to (or none yet), and a queue of at most 16 datagrams. `bind` gives a port – or, for
port 0, the next free one from 49152 on (the range the IANA names for such use; from my own knowledge, I did not read it here) – and refuses a port that is taken. `deliver` puts a datagram into the
queue of the socket that has the port, or throws it away and counts it: nobody has the port, or the queue is full (the old ones stay, the new one is lost – UDP promises nothing). A real
stack would answer a datagram for a port nobody has with an ICMP "port unreachable"; this one does not.

```rust,file=kernel/src/udp.rs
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
```

## Step 3: the stack takes datagrams in and sends them out
In `Stack::handle` (chapter 30) an IPv4 packet with protocol 17 for our address is now read with `parse_udp` and delivered; one that does not check is counted as dropped:

```rust,file=kernel/src/net.rs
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
```

Sending is one *try*, because a datagram to 10.0.2.2 needs the MAC address of 10.0.2.2 first (chapter 30's ARP) and the stack must not wait while it holds a lock the whole
machine needs. `udp_send_step` does what can be done at once: checks the port and the length, gives an unbound socket a port, delivers a datagram to this machine's own address (or 127.x.y.z) straight into the queue
without touching the card, asks for the MAC address if it is not known (at most once in 100 ms) and answers `Ok(false)` – or builds the UDP datagram, the IPv4 packet and the frame and answers `Ok(true)`:

```rust,file=kernel/src/net.rs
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
        let hop = self.next_hop(destination);
        let Some(mac) = self.cached(hop) else {
            self.ask_for(hop, now).map_err(SocketError::Link)?;
            return Ok(false);
        };
        let segment = udp::udp_datagram(self.config.ip, destination, source_port, port, data);
        let ip_id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let packet = ipv4_packet(self.config.ip, destination, udp::PROTOCOL_UDP, ip_id, &segment);
        self.send_frame(mac, ETHERTYPE_IPV4, &packet)
            .map_err(SocketError::Link)?;
        Ok(true)
    }
```

The same came to `ping` in this chapter: it was one loop that held the lock of the stack the whole time, and is now `ping_start` and `ping_step`, one look at the card each, so that the caller
can let go of the lock and sleep a millisecond between two steps. (The tests of chapter 30 for `ping` run unchanged.)

## Step 4: the system calls
A program has five new calls (numbers 24 to 28 here; the arguments are in RDI, RSI, RDX, R10 as always):

| call | what it does |
|---|---|
| `socket(2)` | a new datagram socket – 2 is Linux's `SOCK_DGRAM`; 1, `SOCK_STREAM`, is for chapter 32 – and its descriptor |
| `bind(fd, port)` | the port of the socket (0: any free one); the port, or `EADDRINUSE` |
| `sendto(fd, buffer, length, destination)` | one datagram of at most 1472 bytes (an Ethernet frame holds 1500 bytes of IPv4 packet, minus 20 and 8); waits at most a second for the MAC address |
| `recvfrom(fd, buffer, length, from)` | waits for the oldest datagram, copies it – a longer one is *cut* and the rest is lost, like in UDP – and writes the sender to `from` if that is not 0 |
| `set_timeout(fd, ms)` | how long `recvfrom` waits; 0 (the start) is for ever; at the end `EAGAIN` |

The address and the port are one number in a register: the address as the 32 bits it is in bits 16 to 47, the port in bits 0 to 15 (`10.0.2.2` port 69 is `0x0A00_0202_0045`).

```rust,file=kernel/src/socket.rs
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
```

Everything a program hands in is checked *before* anything happens, as in every call since chapter 22: the buffer and the place for the sender are looked at before the wait, so that a call that fails
does not eat a datagram; a length over 1472 is refused, not cut. The wait itself is the one of pipes and sleeping: look at the card, take what is there, else sleep a millisecond **unless a signal
has come** (chapter 28) – so `Ctrl+C` ends a program that waits for a datagram that never comes. The lock of the stack is held only for one look, never while sleeping.

The handle in the program's table is an `Arc<UdpSocket>`: `dup` makes a second descriptor for the *same* socket, and the last holder that lets go – `close`, or the end of the program, which closes its whole table – closes the socket and frees the port:

```rust,file=kernel/src/socket.rs
impl Drop for UdpSocket {
    fn drop(&mut self) {
        let id = self.id;
        net::with_stack(|stack| stack.sockets.close(id));
    }
}
```

## Step 5: the program `udp`
`user/src/bin/udp.rs` (Rust, chapter 26's way) has a mode for each thing the tests need: `echo` – two sockets of one program talk over 127.0.0.1, the server answers to the address the datagram came
from –, `tftp NAME` – the read request, the loop of DATA and ACK packets, the file to the screen –, `timeout`, `block`, `noroute` and `bad`, which makes every call that must fail. The heart of `tftp`:

```rust,file=user/src/bin/udp.rs
fn tftp(name: &str) -> u64 {
    let fd = socket() as u64;
    set_timeout(fd, 2000);
    // RFC 1350: a read request is the opcode 1, the file name, a zero, the mode, a zero
    let mut request = [0u8; 80];
    let mut length = 0;
    for part in [&[0u8, 1][..], name.as_bytes(), &[0], b"octet", &[0]] {
        request[length..length + part.len()].copy_from_slice(part);
        length += part.len();
    }
    if sendto(fd, &request[..length], address(QEMU, 69)) < 0 {
        println!("udp: the request was not sent");
        return 1;
    }
    let mut expected = 1u16;
    let mut bytes = 0;
    let mut server_port; // where the answer came from (RFC 1350 lets a server answer from a new port)
    loop {
        let mut packet = [0u8; 600];
        let (count, from) = match recvfrom(fd, &mut packet) {
            Ok(received) => received,
            Err(error) => {
                println!("\nudp: tftp error {}", error);
                return 1;
            }
        };
        let (ip, port) = split(from);
        if ip != QEMU || count < 4 {
            continue;
        }
        let opcode = u16::from_be_bytes([packet[0], packet[1]]);
        let block = u16::from_be_bytes([packet[2], packet[3]]);
        if opcode == 5 {
            // the text of an error packet ends with a zero byte (RFC 1350)
            let text = core::str::from_utf8(&packet[4..count]).unwrap_or("?");
            println!("udp: the server says: {}", text.trim_end_matches('\0'));
            return 1;
        }
        if opcode != 3 || block != expected {
            continue;
        }
        server_port = port;
        write(1, &packet[4..count]);
        bytes += count - 4;
        // acknowledge: opcode 4 and the block number, to the port the data came from
        sendto(fd, &[0, 4, packet[2], packet[3]], address(QEMU, port));
        if count - 4 < 512 {
            break; // a block shorter than 512 bytes is the last
        }
        expected += 1;
    }
    println!(
        "udp: tftp {} blocks, {} bytes, answered from port {}",
        expected, bytes, server_port
    );
    close(fd);
    0
}
```

## The tests
`make test` runs 313 tests in the kernel (chapter 30: 286). New: 10 in `udp.rs`, 5 in `net.rs`, 11 in `socket.rs` and one in `stack.rs` (see "What can go wrong"):

**On bytes, with byte strings made by a separate implementation** (Python, written for this chapter – not by the functions they test), `udp.rs`:
- a datagram has the bytes of RFC 768: the read request for `hello.txt` (checksum 0xa325), one with an odd number of data bytes (the pseudo header sum pads with a zero byte), one without data on 127.0.0.1;
- a checksum that comes out as 0 is sent as 0xFFFF – I searched for a payload that does it (`dc 11` for these ports and addresses) – and checks;
- a datagram is read back, the padding behind it is cut off; one that is no good is refused for the right reason: too short, shorter than its length field, a length field under 8,
  a changed byte (`BadChecksum`), **the same bytes for another destination address** (the pseudo header at work), and a checksum field of 0 is accepted even with changed data;
- the table: a port once, taken ports refused, closing frees the port; port 0 gives 49152, 49153 … and skips taken ones; after 65535 comes 49152 again; datagrams come out in order and only at their own socket;
  a full queue throws the *new* datagrams away and counts them, a port nobody has counts too; at most 32 sockets.

**On the stack, with the stand-in for the card** (`net.rs`):
- a datagram first asks for the MAC address (one frame out: ARP), does not ask again within 100 ms, and after the answer goes out as **the exact frame** the test spells out (IPv4 header checksum 0x22b0, UDP checksum 0xa325);
- a datagram that comes in is queued with its sender, the padding of a 60-byte frame is not part of it; one for a port nobody has, one with a wrong checksum and one for another IPv4 address are thrown away – the right counter
  goes up and nobody is told;
- a datagram to 127.0.0.1, to 127.1.2.3 or to our own address does not touch the card (the stand-in saw no frame);
- port 0, 1473 bytes and a socket that is not there are refused before anything is sent, and the refused send did not take a port either; 1472 bytes go.

**On the real thing, in QEMU, with the program `udp`** (`socket.rs`):
- the address and the port are one number, and back; a socket is closed when its last holder lets go (a `dup` is a second holder) and its port is free again;
- two sockets of one program talk over 127.0.0.1: the output is exact, **not one frame went to the card**, nothing is left afterwards, and the same program can bind 7000 again;
- **a file comes from the TFTP server of QEMU:** `hello.txt`, 28 bytes; `numbers.txt` – 1092 bytes in three blocks, compared with the numbers 1 to 300 – whole and in order; a missing file is the server's error packet;
- `recvfrom` gives up after 100 ms (`-11`, `EAGAIN`, after at least 100 ms); a datagram to 10.0.2.77, which nobody has, gives up after a second (`-113`, `EHOSTUNREACH`);
- every call that is no good fails with the right error – 16 lines, from `-22` (a socket of kind 1, a second `bind`, port 0, bits above 48), `-98` (port taken), `-88` (descriptor of the screen), `-9`, `-90` (1473 bytes), `-14`
  (memory that is not there, also the place for the sender) to `-24` after the eighth socket – and the longest datagram (1472 bytes) goes and is cut to 8 bytes by a buffer of 8;
- **a signal ends a program that waits** in `recvfrom` (SIGINT: status 0x202) and its socket is closed, its memory given back;
- **100 programs** one after the other, each a read request and an acknowledgement: at least 200 frames out, 100 in, nothing thrown away, no socket left, the heap not grown, and – after the tenth – *not one frame
  lost* (see "What can go wrong": this is the test that found bug #36).

All of them pass with `KERNEL_SMP=1`, `2` and `4`.

A real boot of the kernel, in its shell (the boot check of `make test` types `udp` and `udp tftp hello.txt`, and `expected.txt` has their lines):

```text
yak> run /bin/sh
sh> udp
udp: server 3 client 4, port 7000
udp: sent 9, server got "hello udp" from 127.0.0.1 port>=49152: true
udp: client got "HELLO UDP" from port 7000
sh> udp tftp hello.txt
Hello from the TFTP server!
udp: tftp 1 blocks, 28 bytes, answered from port 69
sh> udp bad
udp: socket kind 1: -22
udp: bind a 9000: 9000
udp: bind a again: -22
udp: bind b 9000 (taken): -98
udp: bind b 70000: -22
udp: bind fd 1 (the screen): -88
udp: bind fd 99: -9
udp: sendto port 0: -22
udp: sendto too long: -90
udp: sendto the longest: 1472
udp: sendto bad address bits: -22
udp: sendto nowhere in memory: -14
udp: recvfrom into nowhere: -14
udp: recvfrom with a bad from: -14
udp: recvfrom into 8 bytes: Ok(8)
udp: after 8 sockets: -24
```

(`udp bad` was typed in addition to the two commands the boot check types.)

Counter-checks, one run each; the failures are the real ones:

| | what I broke | what went red (real result) |
|---|---|---|
| A | the check of the UDP checksum switched off | `a_datagram_for_nobody_or_with_a_wrong_checksum_is_thrown_away_and_counted` (the damaged datagram was queued, `dropped` stayed 0) – the first red one; the tests of `udp.rs` follow |
| B | the pseudo header left out of the checksum | `a_datagram_waits_for_the_mac_address_and_then_goes_out_with_the_bytes_of_rfc_768_and_791`: the frame differs from the spelled-out bytes |
| C | a datagram goes to the first socket that has *a* port, not *its* port | the same test as A: the datagram "for nobody" was queued |
| D | closing a socket does not remove it | `a_datagram_to_an_address_nobody_has_gives_up_after_a_second`: `left: 1, right: 0` – a socket is left after the program ended |
| E | `recvfrom` does not look at the card | `a_file_of_three_blocks_comes_whole_and_in_order`: the program prints `udp: tftp error -11` (no answer within 2 s) – the answers are in the card's ring, nobody reads them |
| F | the length check of `sendto` in the system call removed | **nothing went red**: the same check is in `udp_send_step` as well (`-90` still comes) |
| F2 | the length check in `udp_send_step` removed | `the_checks_come_before_anything_is_sent`: `left: Ok(false), right: Err(TooLong)` – so the lower one is tested; the one in the call is only a second line of defense and *not* tested on its own |
| G | the place for the sender not checked before the wait | the test hangs (30 s timeout): `recvfrom` takes the datagram, finds the bad address afterwards, and the next `recvfrom` waits for ever – exactly the "eats a datagram" the check is for |
| H | a datagram to one's own address goes out through the card | `a_datagram_to_oneself_does_not_touch_the_card`: `Ok(false)` (the stack waits for a MAC address of 127.0.0.1) |
| P | `stack::prepare` (page tables of the stack area made at boot) switched off | `a_hundred_datagrams_through_the_card_and_back`: `left: 26950, right: 26952` with 4 CPUs, 26993 against 26994 with one – frames lost to page tables |

## What can go wrong
- **The pseudo header.** A UDP checksum without it still *looks* right to a reader that is built the same wrong way. Only the byte strings from outside – and a real server that refuses the datagram – find it (counter-check B).
- **Waiting while holding the lock.** Chapter 30's `ping` held the lock of the stack for its whole wait. A `recvfrom` in one thread would have kept every other thread – a second ping, `netinfo`, a socket – out for as long.
  The stack now does one *step*, the caller sleeps between steps without the lock.
- **Datagrams nobody takes.** A socket whose program never calls `recvfrom` fills its queue (16) and then loses datagrams quietly. That is UDP; a program that cannot afford it needs an acknowledgement of its own – or TCP.
- **The cut.** A datagram longer than the buffer loses the rest, and the call does not say so (Linux has a flag for it, `MSG_TRUNC`, that this kernel does not). The tests show the cut.
- **A server that answers from another port.** RFC 1350 has the server answer from a new port of its own; the client must send its next packet there, not to 69. My program does exactly that – and QEMU's server, as I saw in the
  test, answers *from port 69* (the program prints the port it saw). The code is right for both; I did not read QEMU's TFTP source to find out why it answers from 69.
- **Frames that vanish slowly (bug #36).** The test with 100 programs found that the free frames fell by one or two – with no heap growth, and the same for `/bin/hello`, which has nothing to do with the network.
  The cause is in `stack.rs`: the addresses of kernel stacks are **never used again**, so every 512 pages of stack addresses leave one more page table behind – about one frame for 50 programs, not one per program, and not a leak
  in the sense that nothing could ever use it. It was harmless until it was not: a test that counts the free frames across a few programs (the one that stops `count | wc` with Ctrl+C) *lost one frame in 8 of 8 runs with one CPU* as soon as this chapter's tests
  had moved the position of the next stack in the stack area over a 2 MiB border – the same test had passed in chapter 30. Why not use the addresses again? I tried it (a list of stacks given back): with 4 CPUs the kernel crashed in `programs_give_their_heap_back` –
  another CPU still had the old translation in its TLB (the chapters have no TLB shootdown; the "never reused" of chapter 9 was the reason all along). So the fix is the small one: `stack::prepare` makes the page tables of the first 64 MiB of stack addresses at boot
  (a page mapped and unmapped at each 2 MiB border; the tables stay). Beyond 64 MiB – about 1800 threads – the old drift starts again. Reusing addresses properly (with a shootdown) is chapter 35. Chapters 9 to 30 keep the old behaviour; their tests pass, but the same fragility is in them
  (`docs/BUGS.md`, #36).

## The limits of this chapter
UDP only (no TCP – chapter 32); IPv4 only; no ICMP errors (a datagram for a port nobody has is thrown away without a word); no broadcast or multicast sockets, no `connect` (every `sendto` says where); the address is fixed (DHCP is chapter 33); one
card; no `MSG_TRUNC`, no `select` or `poll` (a thread waits in one `recvfrom` only – other threads can wait in theirs); the port of a datagram can be 1 to 65535, and a program may use any (no privileged ports, no users); the queue
of a socket is 16 datagrams; the wait of a `recvfrom` looks at the card every millisecond – nothing wakes it up (the card is polled, chapter 30); a datagram of more than 1472 bytes is refused, there is no fragmentation; no `read`/`write` on a
socket (they say `EBADF`; `sendto` and `recvfrom` are all). The TFTP of the test program has no resend and no timeout per block beyond the 2 seconds of `set_timeout`.

## Run it
```sh
cd course/31-sockets
make run
```
In the kernel's shell: `run /bin/udp echo`, `run /bin/udp tftp numbers.txt`, `run /bin/udp bad`, or start `run /bin/sh` and type `udp tftp hello.txt`, `udp tftp numbers.txt | wc` (the file and the program's own last line go
through the pipe: the last line is part of the count).

## Experiments
1. `udp tftp numbers.txt` prints the port the answers came from. Change the program so that it sends its acknowledgements to port 69 instead of that port – does the transfer still work? What does that tell you about QEMU's server?
2. Make the queue of a socket 2 datagrams long and send 5 to it from a second program. Which ones arrive? Why are the *old* ones kept?
3. `udp noroute` takes a second. Where is the second? Change it to 200 ms and watch `bad` and `noroute`.
4. Add `MSG_TRUNC`: make `recvfrom` return the *real* length of a cut datagram. Which tests change?
5. Send a datagram to port 7000 of a program that is not running. Nothing comes back. Write the ICMP "destination unreachable, port unreachable" (RFC 792) – type 3, code 3, with the IPv4 header and the first 8 bytes of the datagram – and send it from `handle`.

## Next
A datagram is one message that may be lost. Chapter 32 builds what a program usually wants instead: **TCP**, a stream of bytes that arrives complete and in order – with a handshake, sequence numbers, acknowledgements, a window and timers – on the same stack.
