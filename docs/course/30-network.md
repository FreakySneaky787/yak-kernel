# 30 – The network: e1000, Ethernet, ARP, IPv4 and ping

**Goal:** the kernel talks to another machine: it sends an ICMP echo request ("ping") and reads the reply – through a real device
driver, by hand-made Ethernet, ARP and IPv4 packets.
**You end up with:** a driver for the Intel e1000 network card (the card QEMU emulates), the packets of Ethernet, ARP, IPv4 and ICMP
echo as functions on bytes with the Internet checksum, a small stack that learns MAC addresses and answers ARP and ping, and the
shell commands `netinfo` and `ping a.b.c.d`. Part VII starts.
**Code:** [`course/30-network/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/30-network)
(chapter 29 plus `e1000.rs` and `net.rs`; `main.rs`, `shell.rs` and `run-qemu.sh` get a few lines each)
**What changed:** `diff -ru course/29-threads course/30-network` (in the repository) shows every line this chapter adds.

## Background: frames, layers, and a card that reads RAM by itself
A network card sends and receives **frames**: a string of bytes with an Ethernet header. The kernel and the card meet in RAM: the
kernel prepares buffers, the card reads from them and writes into them by **DMA** – exactly like the SATA controller of chapter 17.
The e1000 has two **rings** of 16-byte *descriptors*: in the receive ring each descriptor points to an empty 2 KiB buffer, the card
fills them in order and sets "descriptor done" in each; in the transmit ring the kernel fills a descriptor with the address and length of
a frame and moves the *tail* register behind it, and the card sends it. A register in the card's memory (a PCI BAR, chapter 16) tells
the card where the rings are and how many descriptors they have.

The frame itself is boxes in boxes, each header saying what the next box is:

- **Ethernet:** destination MAC (6 bytes), source MAC (6), type (2): 0x0806 is ARP, 0x0800 is IPv4.
- **ARP** (RFC 826) answers "which MAC address belongs to this IPv4 address?" – a request goes to everybody (the broadcast address
  ff:ff:ff:ff:ff:ff), the owner answers. The packet is: hardware type 1 (Ethernet), protocol type 0x0800, 6 and 4 (bytes per address), the
  operation (1 request, 2 reply), and four addresses: sender MAC, sender IP, target MAC (zeros in a request), target IP.
- **IPv4** (RFC 791): a header of 20 bytes without options – version and length, total length, an identifier, flags and fragment offset, TTL,
  protocol (1 is ICMP), a header checksum, source and destination address – and the payload.
- **ICMP echo** (RFC 792): type 8 is a request, 0 is a reply; a checksum, an identifier and a sequence number, and data. RFC 792: "The data
  received in the echo message must be returned in the echo reply message", and "the identifier and sequence number may be used by the echo
  sender to aid in matching the replies with the echo requests" – which is what `ping` does here.

Everything in a header is big-endian. Both IPv4 and ICMP protect themselves with the **Internet checksum** (RFC 1071): "adjacent octets to be
checksummed are paired to form 16-bit integers, and the 1's complement sum of these 16-bit integers is formed. To generate a checksum, the checksum
field itself is cleared, the 16-bit 1's complement sum is computed over the octets concerned, and the 1's complement of this sum is placed in the
checksum field. To check a checksum, the 1's complement sum is computed over the same set of octets, including the checksum field. If the result is
all 1 bits, the check succeeds." In code: add the 16-bit numbers in a 32-bit variable, add the part above bit 16 to the bottom again ("end-around
carry") until nothing is above, and invert.

**Where the other machine comes from.** QEMU's *user mode network* (`-netdev user`) needs no setup on the host. The QEMU manual (`docs/system/devices/net.rst`)
draws it: the guest is 10.0.2.15, a "firewall/DHCP server" – QEMU itself – is at 10.0.2.2, a DNS server at 10.0.2.3; the DHCP server assigns addresses "starting
from 10.0.2.15"; and "ICMP traffic in general does not work with user mode networking. `ping`, aka. ICMP echo, to the local router (10.0.2.2) shall work,
however." That is what this chapter pings. It does not do DHCP: **the address is fixed**, the one a first DHCP lease would give.

## Step 1: the card (`e1000.rs`)
The driver finds the card by its PCI id (8086:100E, the 82540EM), enables memory access and DMA (`enable_dma`, chapter 16), maps the first six pages of
its registers (`map_device`, chapter 17) and allocates two frames for the rings and frames for the buffers (two buffers of 2 KiB in one frame).
I did **not** read Intel's 8254x manual (it was not reachable from here). The register offsets and bits I checked against two sources I could read: the header of
Linux's `e1000` driver (`drivers/net/ethernet/intel/e1000/e1000_hw.h`) and QEMU's emulation (`hw/net/e1000.c`). The command bits of a transmit descriptor
(end of packet, insert CRC, report status) are bits 0, 1 and 3 of its command *byte*.

Reset and start: no interrupts, reset the card, wait for the reset bit to clear, link up; read the MAC address (QEMU puts it into the receive-address
registers; a real card has it in an EEPROM – the code reads that when the register is empty); clear the multicast table; tell the card where the receive ring is,
how long it is, and give it all descriptors but one; the same for the transmit ring:

```rust,file=kernel/src/e1000.rs
    fn reset_and_start(&mut self) {
        self.write(REG_IMC, 0xFFFF_FFFF); // no interrupts: this driver polls
        self.write(REG_CTRL, self.read(REG_CTRL) | CTRL_RST);
        for _ in 0..1_000_000 {
            if self.read(REG_CTRL) & CTRL_RST == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        self.write(REG_IMC, 0xFFFF_FFFF);
        self.read(REG_ICR); // reading clears what was pending
        self.write(REG_CTRL, self.read(REG_CTRL) | CTRL_SLU);
        self.mac = self.read_mac();
        for entry in 0..128 {
            self.write(REG_MTA + entry * 4, 0); // no multicast
        }

        for index in 0..RX_COUNT {
            let descriptor = RxDescriptor {
                buffer: self.rx_buffers[index].0,
                length: 0,
                checksum: 0,
                status: 0,
                errors: 0,
                special: 0,
            };
            unsafe { self.rx_descriptor(index).write_volatile(descriptor) };
        }
        self.write(REG_RDBAL, self.rx_ring.0 as u32);
        self.write(REG_RDBAH, (self.rx_ring.0 >> 32) as u32);
        self.write(REG_RDLEN, (RX_COUNT * 16) as u32);
        self.write(REG_RDH, 0);
        self.write(REG_RDT, (RX_COUNT - 1) as u32); // every buffer but one belongs to the card
        self.write(REG_RCTL, RCTL_EN | RCTL_BAM | RCTL_SECRC); // buffer size bits 00: 2048 bytes

        for index in 0..TX_COUNT {
            let descriptor = TxDescriptor {
                buffer: self.tx_buffers[index].0,
                length: 0,
                checksum_offset: 0,
                command: 0,
                status: STATUS_DD, // "done" means "free" for a descriptor that was never used
                checksum_start: 0,
                special: 0,
            };
            unsafe { self.tx_descriptor(index).write_volatile(descriptor) };
        }
        self.write(REG_TDBAL, self.tx_ring.0 as u32);
        self.write(REG_TDBAH, (self.tx_ring.0 >> 32) as u32);
        self.write(REG_TDLEN, (TX_COUNT * 16) as u32);
        self.write(REG_TDH, 0);
        self.write(REG_TDT, 0);
        // collision threshold 0x10 and distance 0x40: the values the manual gives for full duplex
        self.write(REG_TCTL, TCTL_EN | TCTL_PSP | (0x10 << 4) | (0x40 << 12));
        self.write(REG_TIPG, 0x0060_200A);
    }
```

**This driver polls.** The card could interrupt when a frame has come. Its INTA# pin reaches an input of the I/O APIC – which one is in the ACPI
tables as AML code (`_PRT`), and this kernel reads no AML. (The reference kernel finds the input by trying one after the other; the driver's own
comment says so.) A ping needs a few milliseconds, so the stack looks at the card when something is waiting for it, once a millisecond.

Sending: wait until the descriptor is free (DD set), copy the frame into its buffer, fill the descriptor with "end of packet, add the CRC, report status",
and move the tail – *after* the descriptor is written (the `fence`), because the card may read it the moment the tail moves:

```rust,file=kernel/src/e1000.rs
    fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if frame.len() > MAX_FRAME {
            return Err("frame too long");
        }
        let index = self.tx_next;
        let descriptor = self.tx_descriptor(index);
        // the card must be done with this one - it has had a full lap of the ring to do it
        let mut tries = 0u32;
        while unsafe { (*descriptor).status } & STATUS_DD == 0 {
            fence(Ordering::Acquire);
            tries += 1;
            if tries > 10_000_000 {
                return Err("the card does not send");
            }
            core::hint::spin_loop();
        }
        let buffer = self.tx_buffers[index].to_virt() as *mut u8;
        unsafe { core::ptr::copy_nonoverlapping(frame.as_ptr(), buffer, frame.len()) };
        let filled = TxDescriptor {
            buffer: self.tx_buffers[index].0,
            length: frame.len() as u16,
            checksum_offset: 0,
            command: CMD_EOP | CMD_IFCS | CMD_RS,
            status: 0,
            checksum_start: 0,
            special: 0,
        };
        unsafe { descriptor.write_volatile(filled) };
        fence(Ordering::Release); // the descriptor is written before the card is told
        self.tx_next = (index + 1) % TX_COUNT;
        self.write(REG_TDT, self.tx_next as u32);
        self.tx_frames += 1;
        Ok(())
    }
```

Receiving: look at the descriptor the kernel is at; if DD is set the buffer holds a frame (the CRC is stripped); copy it out, make the descriptor free
again, and **give it back to the card by moving the receive tail**:

```rust,file=kernel/src/e1000.rs
    fn receive(&mut self) -> Option<Vec<u8>> {
        loop {
            let index = self.rx_next;
            let descriptor = unsafe { self.rx_descriptor(index).read_volatile() };
            if descriptor.status & STATUS_DD == 0 {
                return None;
            }
            fence(Ordering::Acquire); // the buffer is read after the status that says it is there
            let length = (descriptor.length as usize).min(BUFFER_SIZE);
            let buffer = self.rx_buffers[index].to_virt() as *const u8;
            let data = unsafe { core::slice::from_raw_parts(buffer, length) }.to_vec();
            let complete = descriptor.status & STATUS_EOP != 0;
            let free = RxDescriptor {
                buffer: self.rx_buffers[index].0,
                length: 0,
                checksum: 0,
                status: 0,
                errors: 0,
                special: 0,
            };
            unsafe { self.rx_descriptor(index).write_volatile(free) };
            fence(Ordering::Release);
            self.write(REG_RDT, index as u32); // the buffer is the card's again
            self.rx_next = (index + 1) % RX_COUNT;
            if complete {
                self.rx_frames += 1;
                return Some(data);
            }
            // a frame in several buffers: we make none, and a longer one than a buffer is not for us - look at the next
        }
    }
```

## Step 2: the packets as functions on bytes (`net.rs`)
The functions that make and read the boxes know nothing of the card. That is what the tests test with fixed byte strings.

```rust,file=kernel/src/net.rs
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
```

```rust,file=kernel/src/net.rs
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
```

```rust,file=kernel/src/net.rs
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
```

The parser **cuts the payload at the total length** of the header (the card pads a short frame to 60 bytes, and the padding is no part of the packet),
throws away a header whose checksum is wrong, and throws away a **fragment** – a packet that is only a piece of a bigger one. (This stack puts no packets
together.) ARP (`Arp::bytes` and `Arp::parse`) and the echo message (`echo_message`, `parse_echo`) are of the same kind.

## Step 3: the stack
`Stack` is the little bit of state around the functions: the address, a table of the MAC addresses it has learned (eight; the oldest goes), two counters. It talks
to a `Link` – the card, or, in the tests, a stand-in that is a wire to nobody. `poll` looks at every frame the card has and does what has to be done:

```rust,file=kernel/src/net.rs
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
                if header.destination != self.config.ip || header.protocol != PROTOCOL_ICMP {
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
```

- an ARP request for our address is answered, and the asker's pair (IP, MAC) is kept; so is the sender of an ARP reply to us;
- an echo request to us is answered with the same data;
- an echo reply is returned to the caller;
- a frame that is not for our MAC address (or the broadcast address), a packet to another address, and everything else is left alone; whatever is damaged
  (a wrong checksum, too short) is counted in `dropped`.

To ping, the stack needs the MAC address of the *next hop*: the destination if it is in the own network (the same address under the netmask), otherwise
the gateway. It looks in its table, and if it is not there asks by ARP – again every 100 ms – until the deadline:

```rust,file=kernel/src/net.rs
    fn resolve(&mut self, hop: Ip, deadline: u64, pause: &mut dyn FnMut()) -> Result<Mac, PingError> {
        let mut ask_again_at = 0;
        loop {
            self.poll();
            if let Some(mac) = self.cached(hop) {
                return Ok(mac);
            }
            let now = time::uptime_ms();
            if now >= deadline {
                return Err(PingError::NoRoute);
            }
            if now >= ask_again_at {
                self.send_arp_request(hop).map_err(PingError::Link)?;
                ask_again_at = now + 100;
            }
            pause();
        }
    }
```

```rust,file=kernel/src/net.rs
    pub fn ping(&mut self, destination: Ip, timeout_ms: u64, pause: &mut dyn FnMut()) -> Result<u64, PingError> {
        let deadline = time::uptime_ms() + timeout_ms;
        let hop = self.next_hop(destination);
        let mac = self.resolve(hop, deadline, pause)?;
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        let data: Vec<u8> = (0..PING_DATA as u8).collect();
        let message = echo_message(false, PING_ID, sequence, &data);
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let packet = ipv4_packet(self.config.ip, destination, PROTOCOL_ICMP, id, &message);
        self.send_frame(mac, ETHERTYPE_IPV4, &packet).map_err(PingError::Link)?;
        let sent_at = time::uptime_ms();
        loop {
            for reply in self.poll() {
                if reply.from == destination && reply.id == PING_ID && reply.sequence == sequence {
                    return Ok(time::uptime_ms() - sent_at);
                }
            }
            if time::uptime_ms() >= deadline {
                return Err(PingError::Timeout);
            }
            pause();
        }
    }
```

A reply counts only if it comes *from the address we pinged*, with *our identifier* and *the sequence number of this request*. The time is in milliseconds,
the resolution of `time::uptime_ms()` – QEMU answers a ping in less than that, so it prints `0 ms`. `pause` is what the kernel does between two looks at the
card: sleep a millisecond.

## Step 4: the shell, and QEMU
`netinfo` and `ping a.b.c.d` (four requests, like the program of the same name) are two more entries of the table of commands of chapter 11. `run-qemu.sh` adds
`-netdev user,id=net0 -device e1000,netdev=net0`.

## The tests
`make test` runs 287 tests in the kernel (chapter 29: 265; `a_number_has_at_most_three_digits` was added after the exercises showed a gap in the tests, see `docs/exercises.md`). New, in `net.rs`:

**On bytes, with byte strings made by a separate implementation** (a few lines of Python that I wrote for this chapter – not by the functions they test):
- the checksum is the one of RFC 1071: the RFC's own example `00 01 f2 03 f4 f5 f6 f7` has the sum 0xddf2 and so the checksum 0x220d; an odd last byte is
  the high byte of a last number; the empty block has 0xFFFF; the carry goes around; a block with its checksum added in sums to 0;
- an Ethernet frame is cut into its parts (and one shorter than a header is refused);
- an ARP request is the 28 bytes the test spells out, and is read back – also with the padding of a real frame behind it; the wrong hardware type, a wrong operation
  and a short packet are refused;
- an IPv4 header has the bytes the test spells out (checksum 0x107d) and a payload; and a packet "that is no good" is refused *for the right reason*: too short,
  shorter than its total length, one changed byte of the header (`BadChecksum`), version 6, a header length of 16 bytes, a fragment with a correct checksum;
  padding behind the packet is cut off;
- an echo message is the bytes the test spells out (checksum 0xada4) and is read back; a changed byte, a code other than 0 and a short message are refused;
- an address is four decimal numbers with dots: 10 wrong spellings are refused.

**On the stack, with a stand-in for the card** (it keeps what was sent, hands out what the test puts in and, if asked, answers like a gateway):
- an ARP request for our address is answered – with the exact pair of addresses – and remembered; one for another address is left alone and not believed;
- an echo request to us gets the same data back, to the MAC address it came from;
- a bad header, a bad message, a frame too short and frames for other addresses get no answer, and exactly three of them are counted as dropped;
- a ping asks for the gateway's address once – two frames, an ARP request and the echo request – and the second ping asks nobody; an address outside the network
  goes to the gateway's MAC with the far address inside;
- **no answer to the ARP request is `NoRoute`** (and the request is repeated: at least two in 250 ms), **no answer to the echo request is `Timeout`**;
- a reply with another sequence number or another identifier is not the answer;
- the table holds eight addresses and forgets the oldest.

**On the real card in QEMU:**
- the card is found, with the MAC address 52:54:00:12:34:56, link up, the address 10.0.2.15 (and `netinfo` says so);
- **QEMU answers ARP and ping for its gateway:** the table then holds 52:55:0a:00:02:02 for 10.0.2.2, and the card has sent and received at least two frames;
- **300 pings** – 300 requests and 300 replies through rings of 8 and 32 descriptors, so every descriptor is used more than nine times – and the stack has thrown
  nothing away;
- a ping to 10.0.2.77, which nobody has, is `NoRoute`, and the command says so;
- the command `ping 10.0.2.2` prints four replies and "4 sent, 4 received", and the wrong spellings (`ping`, `ping 10.0.2`, `ping 1 2`) are errors.

All of them pass with `KERNEL_SMP=1`, `2` and `4`.

The **boot check** of `make test` types `netinfo` and `ping 10.0.2.2` into the shell of the real kernel; its output:

```text
yak> netinfo
e1000 at 00:02.0: MAC 52:54:00:12:34:56, link up
IP 10.0.2.15/24, gateway 10.0.2.2
frames: 0 sent, 0 received, 0 thrown away
yak> ping 10.0.2.2
reply from 10.0.2.2: seq 1, 0 ms
reply from 10.0.2.2: seq 2, 0 ms
reply from 10.0.2.2: seq 3, 0 ms
reply from 10.0.2.2: seq 4, 0 ms
4 sent, 4 received
yak> ping 10.0.2.77
no route to 10.0.2.77: nobody answers the ARP request
1 sent, 0 received
yak> netinfo
e1000 at 00:02.0: MAC 52:54:00:12:34:56, link up
IP 10.0.2.15/24, gateway 10.0.2.2
frames: 15 sent, 5 received, 0 thrown away
```

(A real boot, with `ping 10.0.2.77` and a second `netinfo` typed in addition to the two lines the check types. 15 frames sent: one ARP request and four echo requests for the gateway, ten
ARP requests – one every 100 ms for a second – for the address nobody has; 5 received: the ARP reply and four echo replies.) The line `Network: e1000 at 00:02.0, MAC 52:54:00:12:34:56, link up, 10.0.2.15 via 10.0.2.2`
is in the boot output too, and `expected.txt` has it, with the new line `PCI 00:02.0  8086:100e  network controller`.

Counter-checks, one run each; the failures are the real ones:

| | what I broke | what went red (real result) |
|---|---|---|
| A | the check of the IPv4 header checksum switched off | `a_packet_that_is_no_good_is_refused_for_the_right_reason`: `left: None, right: Some(BadChecksum)` |
| B | the checksum without the end-around carry | `an_echo_message_has_the_right_bytes_and_is_read_back`: the checksum byte is 165 instead of 164 – the test with the RFC's and the separately computed bytes |
| C | ARP replies not written into the table | `a_ping_asks_for_the_gateways_address_once_and_then_knows_it`: the ping fails (nobody finds the MAC address) |
| D | the transmit tail not moved | `a_ping_to_an_address_nobody_has_finds_no_route`: the command prints `no reply … (Link("the card does not send"))` four times instead of the "no route" line – the card never takes a frame, no descriptor gets its "done" bit, and when the ring of 8 has gone round once `send` finds a descriptor that is never done and gives up (the earlier tests had used the ring up) |
| E | the receive tail not moved after reading a frame | `three_hundred_pings_go_round_the_rings_many_times`: `ping 25 failed: Timeout` – the card has used up its buffers |
| F | the IPv4 header checksum not written when sending | `a_packet_that_is_no_good_is_refused_for_the_right_reason`: our own parser refuses our own packet (`BadChecksum`). **On the real network** (a boot with the change, `ping 10.0.2.2`): `no reply … (Timeout)` four times, `4 sent, 0 received` – QEMU's network drops a packet whose header checksum is wrong |
| G1, G2 | a reply counts without the identifier check / without the sequence check | `a_reply_with_another_identifier_or_sequence_is_not_ours`: `left: Ok(0), right: Err(Timeout)` – both variants |

Two honest remarks. **First**, my first version of G changed the condition to "any reply from the address" and *nothing* went red: the stray replies of the test were in the inbox *before* the ping, and
`resolve` reads the card while it waits for the ARP answer and throws the echo replies away. The test was built so that the stray frames come in only when the echo request is sent (a field `strays` of the
stand-in); with that the mutation goes red. **Second**, the tail checks D and E only show up in the tests with the *real* card; the stand-in has no rings. That is the reason for the 300 pings.

## What can go wrong
- **Byte order.** Everything in a header is big-endian and the CPU is little-endian. The tests with byte strings from outside are what finds a swapped field: the
  string is written by hand, not by the function.
- **The tail registers.** The kernel gives the card buffers by moving a tail, and forgetting to do it – for the transmit ring, for the receive ring – is silent: the
  card sends nothing, or stops receiving after the last buffer it was given. Counter-checks D and E.
- **A checksum that nobody checks.** If the code that *sends* writes a wrong header checksum, the only thing that notices is the other side. QEMU's network does (I
  saw it: counter-check F) – and so does this stack's own parser, which is why a test with the own bytes goes red first.
- **An ARP cache that nobody asks.** The first packet to an address needs its MAC address, and the wait for it is part of the ping. A stack that does not ask again after
  the first request loses it with the request.
- **The lock.** `ping` holds the lock of the stack while it waits. `netinfo` in another thread waits too. It is a teaching kernel and one waiter at a time.

## The limits of this chapter
No interrupts (polling); one card; a fixed address (no DHCP – chapter 33), no UDP and no TCP (chapters 31 and 32), no fragments, no IPv4 options, no IPv6; the table of
addresses is eight entries and its entries never expire; no route table beyond "own network or gateway"; the reply to a ping *to us* is sent, but only tested with the stand-in – I did not make a real
machine ping the guest; no checksum offload; frames of at most 2 KiB; the ping has one request in flight; and **no program in ring 3 can reach
the network** – there are no system calls for it yet (sockets are chapter 31).

## Run it
```sh
cd course/30-network
make run
```
After the disk lines the boot output has the line `Network: e1000 at 00:02.0, MAC 52:54:00:12:34:56, link up, 10.0.2.15 via 10.0.2.2`. In the kernel's shell: `netinfo`, `ping 10.0.2.2`,
and `ping 10.0.2.3` (QEMU's DNS server – whether it answers an echo request I did not test).

## Experiments
1. `ping 10.0.2.77` waits for the whole timeout, one second: why? Make the ARP request repeat every 10 ms and watch the count of frames in `netinfo`.
2. Read the frames: print the first 60 bytes of every frame in `send` and `receive` as hex, and find the three boxes of an echo request by eye.
3. `ping 10.0.2.3`. What happens, and what does the table of addresses hold afterwards? (Look at what QEMU's manual says about ICMP.)
4. Remove the check of the identifier (counter-check G1) and watch the test with the stray replies go red: why does it need the stand-in, and not the real card?
5. The stack never answers a ping from *outside*. Send one from the stand-in in a test of your own and look at the reply's bytes.

## Next
A ping is one message that one reply answers. Chapter 31 puts **UDP** on the same stack and gives programs in ring 3 **sockets**: a system call to send a datagram, and one to wait for one.
