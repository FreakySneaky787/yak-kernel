# 32 – TCP

**Goal:** a program in ring 3 makes a *connection* to another program – on this machine or across the network – and the two exchange a stream of bytes that arrives complete,
in order and once, although the packets underneath may be lost.
**You end up with:** TCP (RFC 9293) as a state machine on bytes (`tcp.rs`), a table of sockets with listeners and a backlog, timers with retransmission (RFC 6298), the thread of the network, the system calls
`connect`, `listen`, `accept` and `shutdown` – and `read` and `write` on a socket – and a program `tcp` that talks to itself over 127.0.0.1 and to a *real* TCP server behind the card.
**Code:** [`course/32-tcp/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/32-tcp)
(chapter 31 plus `tcp.rs`, `stream.rs`, the program `user/src/bin/tcp.rs`; `net.rs`, `files.rs`, `socket.rs`, `user.rs`, `run-qemu.sh` grow)
**What changed:** `diff -ru course/31-sockets course/32-tcp` (in the repository) shows every line this chapter adds.

## Background: a stream out of packets
UDP (chapter 31) hands a program one datagram at a time, each of which may be lost, repeated or late. Most programs want something else, and RFC 9293 (the 2022 revision of RFC 793, which it replaces) says what: "TCP provides a reliable, in-order, byte-stream service to
applications". It is built from four ideas, and this chapter builds each of them.

**Sequence numbers.** Every byte of a stream has a number, 32 bits, counted from a start number chosen when the connection is made, and wrapping around at 2³². A segment says the number of its first byte (`seq`); in the other direction it says
which byte it expects next (`ack`: "everything below this has come"). The two flags that open and close a direction, `SYN` and `FIN`, use *one number each*, so that they can be acknowledged like data.
Numbers wrap, so "before" means "the shorter way round": `a` is before `b` if `a - b`, taken as a signed 32-bit number, is negative.

**A state machine.** A connection is opened by the *three-way handshake* (RFC 9293, figure 6): `SYN` – `SYN+ACK` – `ACK`; each direction is closed by a `FIN` and its acknowledgement; and a `RST` ends everything at once. What a side may do and what
a segment means depends on where in this life the connection is – eleven states, drawn in figure 5 of the RFC (the same picture as in RFC 793). The code below follows the order of checks of RFC 9293 section 3.10.7, "SEGMENT ARRIVES".

**A window.** Each side tells the other how much room its receive buffer has (`window`, 16 bits); the sender never has more than that on the way. A receiver that does not read closes the window to 0, and the sender stops – that is *flow control*.
When the room opens again the receiver must say so, and RFC 9293 (3.8.6.1) adds that a sender must also ask from time to time, "to 'probe' the window", because the message that opens it may be lost.

**A timer.** What is not acknowledged in time is sent again. How long to wait is measured from the round trips of the segments that were acknowledged (RFC 6298): the smoothed round trip time and its variation, `RTO = SRTT + 4 * RTTVAR`, never
less than one second ("the RTO SHOULD be rounded up to 1 second", 2.4), and *doubled* after every retransmission (5.5), with a maximum of at least 60 seconds (2.5). A segment that was sent twice must not be used for a measurement – RFC 6298
(3): "RTT samples MUST NOT be made using segments that were retransmitted" (Karn's algorithm) – because it is not known to which of the two the acknowledgement belongs. And a connection that gets no answer at all is given up: RFC 9293 (3.8.3) names two limits, R1 and R2, and
says R2 "SHOULD correspond to at least 100 seconds".

The header is 20 bytes plus options: source port, destination port, sequence number, acknowledgement number, header length (in words of 4 bytes) and flags (`FIN SYN RST PSH ACK` – and `URG`, `ECE`, `CWR`, which this chapter does not use), window, checksum, urgent pointer.
The checksum is the one of UDP: RFC 1071 over a *pseudo header* (both IPv4 addresses, a zero byte, the protocol – 6 – and the length of the TCP segment) and the segment – and, unlike in UDP, it is never optional. The only option this chapter knows is the *maximum segment size*
(kind 2, length 4): how much data in one segment the sender of the option can take. Without it RFC 9293 (3.7.1) says to assume 536, "576 - 40".

**What this chapter does not do** – the honest list first, because a TCP that only *looks* complete is worse than one that says what it lacks: no congestion control (the sender is limited only by the window the receiver gives; on this network – QEMU's, which loses nothing – that is fine, on a
real one it is not), no buffering of segments that come early (they are thrown away and answered with a repeated acknowledgement; the sender sends them again), no fast retransmit, no delayed acknowledgements and no Nagle algorithm (every segment with data is
acknowledged at once, and a program that writes one byte at a time sends one byte at a time), no window scaling, timestamps or selective acknowledgements, no urgent data, and a short `TIME-WAIT`.

**Where the other machine comes from.** For UDP it was QEMU's built-in TFTP server. For TCP there is no such thing in the user network, but there is a way to make a real server without a port on the host and without a program of my own: the QEMU manual (`qemu-options.hx`,
read on 2026-12-22) says of `guestfwd=[tcp]:server:port-cmd:command` – "Forward guest TCP connections to the IP address server on port port to the character device dev or to a program executed by cmd:command which gets spawned for each connection." `run-qemu.sh` has
`guestfwd=tcp:10.0.2.100:7-cmd:cat`: a connection from the guest to 10.0.2.100 port 7 makes QEMU start the host command `cat` and join its input and output to the connection – an *echo server* (port 7 is the one RFC 862 gives to that, from my own knowledge; I did not read it).
It is a real TCP peer: QEMU's slirp makes the handshake, sequence numbers, windows and checksums, and refuses segments that are not right. When our side closes, `cat` sees the end of its input and ends, and the connection is closed from the other side too.

## Step 1: segments as functions on bytes
Like every packet so far: the two functions that make and read a segment know nothing of the card. The pseudo header is in `tcp_sum`; the reader refuses a header that is shorter than 20 bytes or than it says, a wrong checksum, and an option whose length does not fit
(length under 2, over what is left, or an MSS option that is not 4 bytes long); the options it does not know are skipped by their length.

```rust,file=kernel/src/tcp.rs
pub fn tcp_segment(source: Ip, destination: Ip, segment: &Segment) -> Vec<u8> {
    let mss_option = segment.mss.map(|mss| [2, 4, (mss >> 8) as u8, mss as u8]);
    let options: &[u8] = mss_option.as_ref().map_or(&[], |option| option);
    let header = 20 + options.len();
    let mut bytes = Vec::with_capacity(header + segment.data.len());
    bytes.extend_from_slice(&segment.source_port.to_be_bytes());
    bytes.extend_from_slice(&segment.destination_port.to_be_bytes());
    bytes.extend_from_slice(&segment.seq.to_be_bytes());
    bytes.extend_from_slice(&segment.ack.to_be_bytes());
    bytes.push(((header / 4) as u8) << 4); // the header length in words of 4 bytes, in the upper half; the lower half is reserved
    bytes.push(segment.flags);
    bytes.extend_from_slice(&segment.window.to_be_bytes());
    bytes.extend_from_slice(&[0, 0]); // the checksum, below
    bytes.extend_from_slice(&[0, 0]); // the urgent pointer: not used
    bytes.extend_from_slice(options);
    bytes.extend_from_slice(segment.data);
    let sum = tcp_sum(source, destination, &bytes);
    bytes[16..18].copy_from_slice(&sum.to_be_bytes());
    bytes
}
```

```rust,file=kernel/src/tcp.rs
pub fn parse_tcp(source: Ip, destination: Ip, bytes: &[u8]) -> Result<Segment<'_>, ParseError> {
    if bytes.len() < 20 {
        return Err(ParseError::TooShort);
    }
    let header = usize::from(bytes[12] >> 4) * 4;
    if header < 20 || header > bytes.len() {
        return Err(ParseError::BadHeaderLength);
    }
    if tcp_sum(source, destination, bytes) != 0 {
        return Err(ParseError::BadChecksum);
    }
    let mut mss = None;
    let options = &bytes[20..header];
    let mut at = 0;
    while at < options.len() {
        match options[at] {
            0 => break,
            1 => at += 1,
            kind => {
                let length = usize::from(*options.get(at + 1).ok_or(ParseError::BadOption)?);
                if length < 2 || at + length > options.len() {
                    return Err(ParseError::BadOption);
                }
                if kind == 2 {
                    if length != 4 {
                        return Err(ParseError::BadOption);
                    }
                    mss = Some(u16::from_be_bytes([options[at + 2], options[at + 3]]));
                }
                at += length;
            }
        }
    }
    Ok(Segment {
        source_port: u16::from_be_bytes([bytes[0], bytes[1]]),
        destination_port: u16::from_be_bytes([bytes[2], bytes[3]]),
        seq: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        ack: u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        flags: bytes[13],
        window: u16::from_be_bytes([bytes[14], bytes[15]]),
        mss,
        data: &bytes[header..],
    })
}
```

## Step 2: one connection – `Tcb`
RFC 9293 calls it the *transmission control block*. It holds the numbers of the four-tuple (our address and port, theirs), `snd_una` (the oldest number not acknowledged), `snd_nxt` (the next to use), `snd_wnd` (the other side's window), `rcv_nxt` (the next number we expect), the two buffers (`sendq`, `recvq`: 16 KiB each),
the timer, and the segments it has made and not handed over yet (`out`). Nothing in it knows about a card or a clock: time is an argument (`now`, in milliseconds), and what it wants sent comes out as bytes – so the tests can make two minutes pass without waiting.

**Sending** is `flush`: as much data as the window allows, in pieces of at most the maximum segment size; then the `FIN` if the program has closed its side and all data is out; and the timer is started if something is on the way. The first piece that is sent while nothing is being measured is
the one whose round trip is measured.

```rust,file=kernel/src/tcp.rs
    fn flush(&mut self, now: u64) {
        if !matches!(
            self.state,
            State::Established | State::FinWait1 | State::CloseWait | State::Closing | State::LastAck
        ) {
            return;
        }
        let was_idle = self.snd_una == self.snd_nxt;
        loop {
            let flight = self.data_in_flight();
            let unsent = self.sendq.len() - flight;
            let room = (self.snd_wnd as usize).saturating_sub(flight);
            let count = unsent.min(room).min(self.mss);
            if count == 0 {
                break;
            }
            let data: Vec<u8> = self.sendq.iter().skip(flight).take(count).copied().collect();
            let push = if count == unsent { PSH } else { 0 };
            self.emit(self.snd_nxt, ACK | push, &data, false);
            if self.sample.is_none() {
                self.sample = Some((self.snd_nxt.wrapping_add(count as u32), now));
            }
            self.snd_nxt = self.snd_nxt.wrapping_add(count as u32);
        }
        if self.fin_wanted
            && !self.fin_sent
            && self.unsent() == 0
            && matches!(self.state, State::Established | State::CloseWait)
        {
            self.emit(self.snd_nxt, FIN | ACK, &[], false);
            self.snd_nxt = self.snd_nxt.wrapping_add(1);
            self.fin_sent = true;
            self.state = if self.state == State::Established {
                State::FinWait1
            } else {
                State::LastAck
            };
        }
        if self.snd_una != self.snd_nxt {
            if was_idle || self.timer.is_none() {
                self.timer = Some(now + self.rto);
            }
        } else if self.unsent() > 0 && self.snd_wnd == 0 {
            // a window of 0 and something to send: the timer sends a probe, in case the message that opens the window was lost
            if self.timer.is_none() {
                self.timer = Some(now + self.rto);
            }
        } else {
            self.timer = None;
        }
    }
```

**The timer** (`tick`): when it ends and something is on the way, the oldest unacknowledged segment is sent again, the wait is doubled, and the measurement is thrown away (Karn). After the sixth retransmission and the end of the sixth wait – 1, 2, 4, 8, 16, 32 and 60 seconds, 123 in all, with the cap at a minute – the connection is
given up (`TimedOut`). When *nothing* is on the way but there is data and the window is 0, the same timer asks for the window: a segment with no data and a number one *below* the next – an "old" one – which the other side must answer with an acknowledgement that has its current window (RFC 9293 3.10.7.4:
an unacceptable segment is answered by an ACK). That is not what the RFC says literally – it says "transmit at least one octet of new data (if available), or retransmit" – but it does the same job without putting a byte beyond the window; a peer that does not answer old segments would not be probed. The probe never gives up: a peer that answers
with window 0 is alive.

```rust,file=kernel/src/tcp.rs
    pub fn tick(&mut self, now: u64) {
        if self.state == State::TimeWait {
            if now >= self.time_wait_end {
                self.state = State::Closed;
            }
            return;
        }
        let Some(deadline) = self.timer else { return };
        if now < deadline {
            return;
        }
        if self.snd_una == self.snd_nxt {
            // nothing on the way: the timer is the one for a window of 0 - ask what the window is now, with a segment that is "old"
            // (one number below the next), so that the other side must answer with an ACK that has its window
            if self.unsent() > 0 && self.snd_wnd == 0 {
                self.emit(self.snd_nxt.wrapping_sub(1), ACK, &[], false);
                self.rto = (self.rto * 2).min(MAX_RTO_MS);
                self.timer = Some(now + self.rto);
            } else {
                self.timer = None;
            }
            return;
        }
        if self.retries >= MAX_RETRIES {
            self.fail(Failure::TimedOut);
            return;
        }
        self.retries += 1;
        self.retransmissions += 1;
        self.rto = (self.rto * 2).min(MAX_RTO_MS);
        self.timer = Some(now + self.rto);
        self.sample = None; // Karn: a segment that was sent twice says nothing about the round trip
        self.retransmit();
    }
```

**The estimate** is RFC 6298 in integer milliseconds: the first measurement gives `SRTT = R` and `RTTVAR = R/2`; each later one moves them by 1/8 and 1/4 of the difference; the timeout is `SRTT + 4 * RTTVAR`, between one second and a minute.

```rust,file=kernel/src/tcp.rs
    fn measured(&mut self, round_trip: u64) {
        match self.srtt {
            None => {
                self.srtt = Some(round_trip);
                self.rttvar = round_trip / 2;
            }
            Some(srtt) => {
                self.rttvar = (3 * self.rttvar + srtt.abs_diff(round_trip)) / 4;
                self.srtt = Some((7 * srtt + round_trip) / 8);
            }
        }
        let srtt = self.srtt.unwrap_or(0);
        self.rto = (srtt + (4 * self.rttvar).max(1)).clamp(MIN_RTO_MS, MAX_RTO_MS);
    }
```

**Receiving** is `on_segment`, in the order of RFC 9293 3.10.7: first the segments of `SYN-SENT` (the answer to our `SYN`); then, in every other state, *is the segment inside the window?* (an old or far-off one is answered with an ACK and dropped), a `RST` (it ends the connection only if its number is *exactly* the one expected –
RFC 5961, which RFC 9293 takes over: "If the RST bit is set and the sequence number does not exactly match the next expected sequence value, yet is within the current receive window, TCP endpoints MUST send an acknowledgment (challenge ACK)"; one outside the window is dropped), a `SYN` in an open connection (also a challenge ACK, and nothing
else happens), the acknowledgement (what it acknowledges leaves the send buffer, the window is updated – by the newest segment only), the data, the `FIN`. The part that matters most:

```rust,file=kernel/src/tcp.rs
        // 1. is it inside the window? (a segment without data is, when its number is the next one expected, or - with room - inside)
        let length = seg.length();
        let window = self.window();
        let acceptable = if length == 0 {
            if window == 0 {
                seg.seq == self.rcv_nxt
            } else {
                self.in_window(seg.seq)
            }
        } else {
            window != 0 && (self.in_window(seg.seq) || self.in_window(seg.seq.wrapping_add(length - 1)))
        };
        // a segment that starts before what we have has a part that is new if it reaches beyond - `in_window` of its last number
        // says that - but an old FIN or an old ACK is "not acceptable" and is answered by an ACK
        if !acceptable {
            if !seg.has(RST) {
                self.send_ack();
            }
            return;
        }

        // 2. RST (RFC 5961: only if its number is exactly the one expected; one inside the window gets a "challenge" ACK)
        if seg.has(RST) {
            if seg.seq == self.rcv_nxt {
                match self.state {
                    State::Closing | State::LastAck | State::TimeWait => {
                        self.state = State::Closed;
                        self.timer = None;
                    }
                    _ => self.fail(Failure::Reset),
                }
            } else {
                self.send_ack();
            }
            return;
        }

        // 3. a SYN in a connection that is open already: the challenge ACK, the connection goes on
```

```rust,file=kernel/src/tcp.rs
        // 4. the ACK
        if !seg.has(ACK) {
            return;
        }
        if self.state == State::SynReceived {
            if after(seg.ack, self.snd_una) && !after(seg.ack, self.snd_nxt) {
                self.state = State::Established;
                self.snd_wnd = u32::from(seg.window);
                self.snd_wl1 = seg.seq;
                self.snd_wl2 = seg.ack;
            } else {
                // not the ACK of our SYN: say so with a RST
                self.emit_reset(seg.ack);
                return;
            }
        }
        if after(seg.ack, self.snd_nxt) {
            // it acknowledges what was never sent
            self.send_ack();
            return;
        }
        if after(seg.ack, self.snd_una) {
            let newly = seg.ack.wrapping_sub(self.snd_una) as usize;
            let syn = usize::from(self.snd_una == self.iss);
            let fin = usize::from(self.fin_sent && seg.ack == self.snd_nxt);
            let data = newly.saturating_sub(syn + fin).min(self.sendq.len());
            self.sendq.drain(..data);
            self.snd_una = seg.ack;
            if let Some((end, sent)) = self.sample {
                if !before(seg.ack, end) {
                    self.measured(now.saturating_sub(sent));
                    self.sample = None;
                }
            }
            self.retries = 0;
            self.timer = (self.snd_una != self.snd_nxt).then_some(now + self.rto);
            if self.fin_sent && self.snd_una == self.snd_nxt {
                match self.state {
                    State::FinWait1 => self.state = State::FinWait2,
                    State::Closing => {
                        self.state = State::TimeWait;
                        self.time_wait_end = now + TIME_WAIT_MS;
                        self.timer = None;
                    }
                    State::LastAck => {
                        self.state = State::Closed;
                        self.timer = None;
                        return;
                    }
                    _ => {}
                }
            }
        }
        if !before(seg.ack, self.snd_una)
            && (before(self.snd_wl1, seg.seq) || (self.snd_wl1 == seg.seq && !after(self.snd_wl2, seg.ack)))
        {
            self.snd_wnd = u32::from(seg.window);
            self.snd_wl1 = seg.seq;
            self.snd_wl2 = seg.ack;
        }

        // 5. the data: only what comes next in order is kept - a segment that starts earlier is cut at the front, one that starts later
```

```rust,file=kernel/src/tcp.rs
        // 5. the data: only what comes next in order is kept - a segment that starts earlier is cut at the front, one that starts later
        // is thrown away (and answered by an ACK that says what is expected, so the sender knows)
        if matches!(self.state, State::Established | State::FinWait1 | State::FinWait2) && !seg.data.is_empty() {
            let mut data = seg.data;
            let mut seq = seg.seq;
            if before(seq, self.rcv_nxt) {
                let skip = self.rcv_nxt.wrapping_sub(seq) as usize;
                data = if skip >= data.len() { &[] } else { &data[skip..] };
                seq = self.rcv_nxt;
            }
            if seq == self.rcv_nxt && !data.is_empty() {
                let count = data.len().min(self.window() as usize);
                self.recvq.extend(&data[..count]);
                self.rcv_nxt = self.rcv_nxt.wrapping_add(count as u32);
            }
            need_ack = true;
        }

        // 6. the FIN counts only when everything before it has come
        if seg.has(FIN) && seg.seq.wrapping_add(seg.data.len() as u32) == self.rcv_nxt && !self.peer_fin {
            self.rcv_nxt = self.rcv_nxt.wrapping_add(1);
            self.peer_fin = true;
            need_ack = true;
            match self.state {
                State::Established => self.state = State::CloseWait,
                State::FinWait1 => self.state = State::Closing,
                State::FinWait2 => {
                    self.state = State::TimeWait;
                    self.time_wait_end = now + TIME_WAIT_MS;
                    self.timer = None;
                }
                _ => {}
            }
        }

        self.flush(now);
```

Data is kept only if it is the *next* data: a segment that starts earlier is cut at the front (only its new part is kept), one that starts later is dropped and answered with an ACK that says again which number is expected. The `FIN` counts only when everything before it has come. At the end `flush` runs
(the acknowledgement may have opened the window) and, if nothing that was sent carries the acknowledgement, a segment of its own is made.

Before all that comes one special case, for `SYN-RECEIVED`: a `SYN` that has the number of the one we already answered is not "outside the window" – either the other side did not get our `SYN+ACK` and sends its `SYN` again (answer with the `SYN+ACK` again, at once, not
when our own timer ends), or it is the `SYN+ACK` of a connection that was opened from both ends at once (RFC 9293 figure 7, "A TCP implementation MUST support simultaneous open attempts") and is the acknowledgement we wait for. I thought the second case needed
the special case. It does not (counter-check K): without it the segment is answered with an ACK, which does the same job. The first case is what it is for.

```rust,file=kernel/src/tcp.rs
        // 0. in SYN-RECEIVED a SYN that has the number of the one we answered is not "outside the window": either the other side did
        // not get our SYN+ACK and sends its SYN again (answer again), or it is the SYN+ACK of a connection that was opened from both
        // ends at once (RFC 9293 figure 7) - which is the ACK we wait for
        if self.state == State::SynReceived && seg.has(SYN) && seg.seq == self.rcv_nxt.wrapping_sub(1) {
            if seg.has(ACK) && after(seg.ack, self.snd_una) && !after(seg.ack, self.snd_nxt) {
                self.state = State::Established;
                self.snd_una = seg.ack;
                self.snd_wnd = u32::from(seg.window);
                self.snd_wl1 = seg.seq;
                self.snd_wl2 = seg.ack;
                self.retries = 0;
                self.timer = None;
                if let Some((end, sent)) = self.sample.take() {
                    if !before(seg.ack, end) {
                        self.measured(now.saturating_sub(sent));
                    }
                }
                self.send_ack();
                self.flush(now);
            } else {
                self.retransmit();
            }
            return;
```

## Step 3: the table – listeners, the backlog, and a RST for nobody
`TcpTable` is the kernel's side of the sockets: each is *fresh* (maybe with a port), *listening* (a port and a queue of connections that are made and wait for `accept`) or a connection (`Tcb`). `input` finds the connection by the four numbers; if there is none, a listener with the port; if there is none, the answer RFC 9293
prescribes (3.10.7.1): a `RST` – with the acknowledgement number as its own number if the segment had an `ACK`, else number 0 and an acknowledgement of everything the segment used – and never an answer to a `RST`.

A `SYN` to a listener makes a connection in `SYN-RECEIVED` at once and answers it. The listener has room for `backlog` connections (at most 8) *including* those that are in the handshake; a `SYN` that finds no room is **thrown away without an answer** – no `RST` – so that the client's timer sends it again later, when `accept` has made room.

```rust,file=kernel/src/tcp.rs
    pub fn input(&mut self, source: Ip, destination: Ip, bytes: &[u8], now: u64) {
        let seg = match parse_tcp(source, destination, bytes) {
            Ok(seg) => seg,
            Err(_) => {
                self.dropped += 1;
                return;
            }
        };
        let local = (destination, seg.destination_port);
        let remote = (source, seg.source_port);
        let found = self.entries.iter().position(|entry| {
            matches!(entry, Some(Entry { kind: Kind::Conn(tcb), .. }) if tcb.local == local && tcb.remote == remote)
        });
        if let Some(index) = found {
            let id = index as u32;
            if let Some(Some(Entry {
                kind: Kind::Conn(tcb), ..
            })) = self.entries.get_mut(index)
            {
                tcb.on_segment(&seg, now);
            }
            self.collect(id);
            self.sweep();
            return;
        }
        // no connection: a listener on the port?
        let listener = self.entries.iter().position(|entry| {
            matches!(entry, Some(Entry { kind: Kind::Listener { port, .. }, .. }) if *port == seg.destination_port)
        });
        if let Some(listener) = listener {
            if seg.has(SYN) && !seg.has(ACK) && !seg.has(RST) {
                let waiting = self
                    .entries
                    .iter()
                    .flatten()
                    .filter(|entry| {
                        entry.parent == Some(listener as u32)
                            && matches!(&entry.kind, Kind::Conn(tcb) if tcb.state == State::SynReceived)
                    })
                    .count();
                let (queued, max) = match &self.entries[listener] {
                    Some(Entry {
                        kind: Kind::Listener { backlog, max, .. },
                        ..
                    }) => (backlog.len(), *max),
                    _ => (0, 0),
                };
                if queued + waiting >= max {
                    return; // full: the SYN is thrown away, and the sender sends it again later
                }
                let iss = self.new_iss();
                let tcb = Tcb::accept(local, remote, &seg, iss, now);
                if let Ok(id) = self.put(Entry {
                    kind: Kind::Conn(Box::new(tcb)),
                    orphan: true,
                    parent: Some(listener as u32),
                }) {
                    self.collect(id);
                }
                return;
            }
        }
        // nobody wants it: RFC 9293 (3.10.7.1) - a RST, unless it is one itself
        if seg.has(RST) {
            return;
        }
        self.resets_sent += 1;
        let (number, ack, flags) = if seg.has(ACK) {
            (seg.ack, 0, RST)
        } else {
            (0, seg.seq.wrapping_add(seg.length()), RST | ACK)
        };
        let reset = Segment {
            source_port: seg.destination_port,
            destination_port: seg.source_port,
            seq: number,
            ack,
            flags,
            window: 0,
            mss: None,
            data: &[],
        };
        self.out.push(Outgoing {
            source: destination,
            destination: source,
            segment: tcp_segment(destination, source, &reset),
        });
    }
```

When the last descriptor of a socket is closed (`close`), a connection is closed the proper way – whatever was written is still sent, then the `FIN` – and is **left to the stack**: it stays in the table as an orphan until it is `Closed` (`TIME-WAIT` lasts a second here; RFC 9293 says twice the maximum segment lifetime, which it sets to 2 minutes – four minutes,
too long for a course; the price is that a late segment of the old connection could be taken for one of a new one with the same four numbers, which the ports – each connection here gets a new one – prevent). A connection in the handshake, a listener and what waits at it are ended with a `RST`.

## Step 4: the stack carries segments – and the thread of the network
`Stack` (chapter 30, 31) gets the table. A segment for our address is read and given to the table; what the table wants sent is *flushed*: a segment to this machine itself – its own address or 127.x.y.z – goes straight back into the table (there is no card for it, and the answer to it is another
segment to ourselves, so the loop is bounded); any other becomes an IPv4 packet and a frame, if the MAC address of the next hop is known. If it is not, the address is asked for and **the segment is lost** – TCP sends it again, which is what its timer is for. (`connect` asks first, so that the first `SYN` does not cost a second.)

```rust,file=kernel/src/net.rs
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
```

Who gives time to all this when no program is in a call? Until chapter 31 the card was looked at only by a program that waited. A connection needs more: an acknowledgement must be answered, a lost segment sent again, a connection that the program has closed finished – with nobody there. So the stack gets a thread of its own,
which every few milliseconds (a sleep of one tick, 10 to 20 ms) looks at the card and at the timers:

```rust,file=kernel/src/net.rs
pub fn start_worker() {
    task::spawn("net", || {
        loop {
            with_stack(|stack| stack.service(time::uptime_ms()));
            time::sleep_ms(1);
        }
    });
}
```

`net::init` starts the thread (bug #37: the first version started it in the `kmain` of the *test* boot only, and the boot that runs the shell had none – see "What can go wrong").

The thread brought one change to chapter 30's `ping`: it waited for its reply by calling `poll` itself and looking at what came back. If the thread of the network polls first, the reply is gone. The stack now keeps the last 16 echo replies, and `ping_step` looks there.

## Step 5: the system calls
Four new calls (numbers 29 to 32) – and `read`, `write`, `close`, `dup`, `bind` and `set_timeout` now work on a stream socket too:

| call | what it does |
|---|---|
| `socket(1)` | a new stream socket – 1 is Linux's `SOCK_STREAM` – and its descriptor |
| `bind(fd, port)` | the port of the socket (0: any free one); the port, or `EADDRINUSE` |
| `listen(fd, backlog)` | the socket takes connections; `backlog` (1 to 8) of them may wait for `accept`. It needs a port |
| `accept(fd, from)` | waits for a connection and returns a descriptor for it; if `from` is not 0, 8 bytes there get the address and port of the other side (the number of chapter 31) |
| `connect(fd, address)` | the handshake, as long as it takes: 0 when the connection is made, `ECONNREFUSED` (a `RST` came), `ETIMEDOUT`, `EHOSTUNREACH` (nobody answers the ARP request, after a second). A failed `connect` leaves the socket as it was, so that it can be tried again |
| `read(fd, buffer, length)` | what has come, at least one byte; **0 when the other side has closed and everything it sent is read**; `ECONNRESET` after a `RST` |
| `write(fd, buffer, length)` | all of it – the call waits while the send buffer is full – or `EPIPE` after `shutdown`, `ECONNRESET`, `ETIMEDOUT` |
| `shutdown(fd, 1)` | no more writing: the `FIN` follows the data, and reading goes on (only this direction: `how` is 1, as `SHUT_WR`) |
| `set_timeout(fd, ms)` | how long `connect`, `accept`, `read` and `write` wait; at the end `EAGAIN` (`connect`: `ETIMEDOUT`); a `write` that has taken some of its data returns how much |

Everything a program hands in is checked *before* the wait, as in every call since chapter 22 (so a failing `read` does not eat what has come, and a failing `accept` does not take a connection from the queue). The waits look at the stack and then sleep a moment *unless a signal has come* (chapter 28), and never hold the lock of
the stack while sleeping.

```rust,file=kernel/src/stream.rs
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
```

```rust,file=kernel/src/stream.rs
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
```

A socket in the program's table is an `Arc<TcpSocket>` like the UDP socket of chapter 31: `dup` is a second holder, and the last one that lets go – `close`, or the end of the program – closes the socket.

```rust,file=kernel/src/stream.rs
impl Drop for TcpSocket {
    fn drop(&mut self) {
        let id = self.id;
        net::with_stack(|stack| {
            let now = time::uptime_ms();
            stack.tcp_do(now, |table| table.close(id, now));
        });
    }
}
```

## Step 6: the program `tcp`
`user/src/bin/tcp.rs` (Rust, chapter 26's way) has a mode for each thing the tests need: `loop` – a server and a client in one program over 127.0.0.1: 100000 bytes go in pieces of 2500 to the server, come back in capitals, and are checked; then both sides close in the
proper order –, `stall` – the client writes into a connection nobody reads, until the call has to wait –, `echo` – the client side of a connection to the real server –, `refused`, `quick`, `noroute`, `backlog`, `timeout`, `block` and `bad`. The heart of `echo`, the part with a real peer:

```rust,file=user/src/bin/tcp.rs
fn echo(total: usize) -> u64 {
    let fd = stream_socket();
    if fd < 0 {
        println!("tcp: no socket: {}", fd);
        return 1;
    }
    let fd = fd as u64;
    set_timeout(fd, 5000);
    let result = connect(fd, address(PEER, 7));
    if result != 0 {
        println!("tcp: connect to 10.0.2.100 port 7: {}", result);
        return 1;
    }
    let (mut sent, mut wrong) = (0usize, 0usize);
    let mut chunk = [0u8; 1000];
    let mut back = [0u8; 1000];
    while sent < total {
        let size = chunk.len().min(total - sent);
        for (i, byte) in chunk[..size].iter_mut().enumerate() {
            *byte = ((sent + i) * 7 / 3) as u8;
        }
        if write(fd, &chunk[..size]) != size as i64 || !read_exactly(fd, &mut back[..size]) {
            println!("tcp: the exchange failed at {}", sent);
            return 1;
        }
        wrong += (0..size).filter(|&i| back[i] != ((sent + i) * 7 / 3) as u8).count();
        sent += size;
    }
    println!("tcp: {} bytes to 10.0.2.100 port 7 and back, {} wrong", sent, wrong);
    println!("tcp: shutdown: {}", shutdown(fd));
    let end = read(fd, &mut back);
    println!("tcp: the server's cat closed after our end: read gave {}", end);
    close(fd);
    u64::from(wrong != 0 || end != 0)
}
```

## The tests
`make test` runs 353 tests in the kernel (chapter 31: 313). New: 24 in `tcp.rs`, 3 in `net.rs`, 12 in `stream.rs` and 1 in `shell.rs`; and two tests of earlier chapters changed because of this one: the test of `task.rs` that counts the threads now expects the thread of the network, and the test of chapter 31's `socket.rs` that tried `socket(1)` and got `-22` now tries kind 3 (kind 1 is a stream socket now).

**On bytes, with byte strings made by a separate implementation** (Python, written for this chapter – not by the functions they test), `tcp.rs`:
- a SYN with the maximum segment size option, a SYN+ACK, a plain ACK, 5 and 3 bytes of data (odd length: the last byte counts as a high byte), a FIN and a RST have **the bytes of RFC 9293** and a checksum that checks – and are read back as what they were made from;
- a changed data byte, a changed header byte and **the same bytes for another address** (the pseudo header) are `BadChecksum`; a segment of 19 bytes is too short; a header length of 4 words or of 15 words with only 24 bytes there is refused; four kinds of bad option are refused, a window-scale option
  is skipped and the MSS behind it is still read;
- sequence numbers compare across the wrap at 2³², and a connection that starts at 0xFFFFFFF0 sends a segment *across* it;
- the estimate follows RFC 6298 with numbers worked out by hand: R = 2000 gives SRTT 2000, RTTVAR 1000, RTO 6000; then R = 3000 gives 2125, 1000, 6125; a measurement of 20 ms gives a second, one of 100 s gives a minute.

**On two tables with a wire between them** (a test harness that carries the segments of one table to the other, can lose any segment it is told to, and lets the test choose the time):
- the handshake is exactly `SYN seq=1000` – `SYN+ACK seq=5000 ack=1001` – `ACK seq=1001 ack=5001`; data goes both ways and each segment is acknowledged with the next number expected – the window in the ACKs is the room that is *left*;
- 100000 bytes arrive whole and in order in segments of at most 1460, with no segment sent twice; a sender stops at **exactly 32768 bytes** (16384 in the receiver's buffer, 16384 in its own) against a receiver that does not read, and goes on when the receiver reads;
- the ACK that says "there is room" is lost: the sender's timer fires at 1000 ms (not at 999) with the "old" probe, and the data goes on;
- **a lost segment is sent again after a second, a second loss after two more** (not at 2999, at 3000), the wait stays doubled until a new measurement, and then is a second again (Karn's rule: the retransmitted segment was not measured);
- **a dead wire**: retransmissions at 1, 3, 7, 15, 31 and 63 s, none before; at 122.999 s the connection is still open, at 123 s it is `Closed` with `TimedOut`, and `read` and `write` say so;
- a lost SYN and a lost SYN+ACK are sent again; a connect to a port nobody has is a `RST` (`SYN` then `RST+ACK seq=0 ack=1001`) and `Refused`; a segment for nobody gets the RST the RFC asks for in all three cases (the vector of the RST above), a RST gets none, a bad checksum is counted;
- closing goes `FIN-WAIT-1`, `FIN-WAIT-2`, `TIME-WAIT` on one side and `CLOSE-WAIT`, `LAST-ACK`, `CLOSED` on the other, with the exact six segments; the closing side can still read what the other sends and cannot write; `TIME-WAIT` is there at 999 ms and gone at 1000;
  both sides closing at once go through `CLOSING`; a FIN that comes again in `TIME-WAIT` is acknowledged;
- a connection opened from both ends at once works (figure 7 of the RFC: SYN, SYN, SYN+ACK, SYN+ACK, ACK, ACK);
- a RST with a number inside the window but not the next one gets a challenge ACK and the connection lives; one far outside is dropped; the exact one resets (`read` and `write`: `Reset`); a SYN in an open connection gets a challenge ACK;
- a listener that is closed resets what waits at it; a connection that the program closed with 5000 bytes unsent delivers them, then the end, and the table is empty after a second;
- a segment that comes early is dropped and answered with the number expected, a duplicate is taken once, one that overlaps what was received adds only its new part;
- a listener with room for 2 takes two connections, throws the third SYN away without an answer (no RST), and takes it when it comes again after `accept` made room;
- every call on a socket in the wrong state fails with the right error (`NotConnected`, `InvalidState`, `AlreadyBound`, `InUse`, `IsConnected`, `BadPort`, `BadSocket`), at most 32 sockets, a closed one makes room.

**On the stack, with the stand-in for the card** (`net.rs`):
- a connection to the gateway goes out as **the exact frames** the test spells out (IPv4 checksum and TCP checksum from the Python vectors): ARP first, then SYN, then the ACK, then the data; the answers come in frames padded to 60 bytes, and the padding is not data;
- a segment with a wrong checksum is counted and thrown away; a SYN for a listener finds no MAC address yet – ARP is asked for, the SYN+ACK is lost – and the **timer sends it again** a second later with the right bytes; a SYN for a port with no listener gets the RST;
- connections to 127.0.0.1, to 127.1.2.3 and to our own address are made, accepted and used – and **the stand-in saw not one frame**, not even an ARP request.

**On the real thing, in QEMU, with the program `tcp`** (`stream.rs`):
- `tcp loop`: the output is exact – 100000 bytes there and back, 0 wrong, the order of the closes – , **not one frame went to the card**, memory is the same afterwards, and the table of sockets is empty after the `TIME-WAIT`, with nobody calling anything;
- `tcp stall`: 32768 bytes are taken and then the call waits 200 ms (`-11`); the server reads all 32768 – the same number – and the client can write again;
- **a real server**: `tcp echo` sends 20000 bytes to the host command `cat` behind QEMU and gets them back, 0 wrong; at least 20 frames out and 20 in; no segment of the other side was bad; the end – `shutdown`, `cat` ends, `read` gives 0 – works;
- `tcp refused`: a connection to 127.0.0.1 port 9 is `-111`, again on the same socket `-111`, and **to 10.0.2.2 port 1 – QEMU, and the host behind it – `-111` too**: slirp tried the host's port and answered with a RST; `tcp noroute`: 10.0.2.77, which nobody has: `-113` after a second;
- `tcp backlog`: a listener with room for 1 – the second client finds no room, gives up after 300 ms (`-110`), the first is accepted, and the second then connects;
- `accept` gives up after 100 ms (`-11`); every call that must fail fails with the right error – 24 lines, from `-95` (`listen` on a datagram socket, `sendto` on a stream socket), `-107`, `-22`, `-98`, `-106`, `-14` (memory that is not there, for `read`, `write` and `accept`'s place for the sender) and `-32` (write after shutdown)
  to a `dup` of a connected socket that is closed again while the first still reads;
- **a signal ends a program that waits in `accept`** (SIGINT: status 0x202), the socket is closed, nothing is left;
- **a connection that the program has closed is finished by the thread of the network alone**: 9000 bytes written and the socket dropped, the other side reads all 9000 and the end, drops its socket – and the table is empty after the `TIME-WAIT`, with the test only sleeping;
- a socket is closed when its last holder lets go (a `dup` is a second holder) and its port is free again;
- **100 programs** one after the other, each a connection over the loopback address with four bytes each way: not one frame lost, the heap not grown, no socket left.

All of them pass with `KERNEL_SMP=1`, `2` and `4`: eight runs with one CPU, two with two and one with four, in a row after the last change to the code (11 of 11 green).

A real boot of the kernel, in its shell (the boot check of `make test` types `tcp` and `tcp echo`, and – after `exit`, in the kernel's shell – `sleep 1500` and `sockets`; `expected.txt` has their lines):

```text
yak> run /bin/sh
sh> tcp
tcp: client 4 connected to port 7100; server 5 accepted it from 127.0.0.1 port>=49152: true
tcp: 100000 bytes there and back in capitals, 0 wrong
tcp: client shutdown: 0
tcp: server read after the client's shutdown: 0
tcp: server writes after that: 3
tcp: server shutdown: 0
tcp: client reads "bye"
tcp: client read at the end: 0
sh> tcp echo
tcp: 20000 bytes to 10.0.2.100 port 7 and back, 0 wrong
tcp: shutdown: 0
tcp: the server's cat closed after our end: read gave 0
sh> tcp refused
tcp: connect to 127.0.0.1 port 9: -111
tcp: and again on the same socket: -111
tcp: connect to 10.0.2.2 port 1 (QEMU, and the host behind it): -111
sh> tcp stall
tcp: client 4 connected to port 7101; server 5 accepted it from 127.0.0.1 port>=49152: true
tcp: the write that had to wait gave -11 (after 200 ms)
tcp: 32768 bytes taken before the call had to wait (two buffers of 16384)
tcp: the server's read gave -11
tcp: the server read 32768 bytes in all
tcp: and now the client may write again: 1
```

(`tcp refused` and `tcp stall` were typed in addition to the two commands of the boot check. "server 5": the descriptor of the accepted connection.)

Counter-checks, one run each; the failures are the real ones:

| | what I broke | what went red (real result) |
|---|---|---|
| A | the checksum check of `parse_tcp` switched off | `a_segment_with_a_wrong_checksum_is_counted_and_thrown_away_and_one_for_nobody_gets_a_rst`: the damaged segment was taken – `left: (0, 1), right: (1, 0)` (dropped, accepted) |
| B | the pseudo header left out of the checksum | `a_connection_to_the_gateway_goes_out_in_frames_with_the_bytes_of_rfc_9293_and_791`: "frame 1" – the bytes differ in the checksum (`136, 53` instead of `124, 38`) |
| C | an ACK does not remove the data it acknowledges from the send buffer | the same test: "and our ACK of the data" – `left: 6, right: 5`, one frame too many: the data is sent again |
| D | the retransmission timer never ends | `a_segment_with_a_wrong_checksum_…`: the SYN+ACK that the timer should send again does not come (`NotIpv4`: the frame is something else) |
| E | the window of the other side ignored (`room` without limit) | with the other tests switched off, `a_receiver_that_does_not_read_stops_the_sender_at_exactly_the_two_buffers`: `left: 0, right: 16384` – what went beyond the window was thrown away by the receiver. In the run of all tests the first red one is `tcp stall` in `stream.rs` (the output differs: "and now the client may write again: -11") |
| F | the acknowledgement that says "there is room again" after a `read` removed | the same test as E, the same line (`left: 0, right: 16384`): the sender never hears that the window is open (the probe comes only after a second) |
| G | a FIN does not use up a sequence number | `a_connection_that_the_program_has_closed_is_finished_by_the_thread_of_the_network_alone`: `left: 3, right: 2` – a connection is left that should be gone |
| H | `shutdown` of the closing side does nothing (`Established`, `CloseWait`) | the test hangs (the 90 s timeout): a stream that is closed never ends |
| I | the thread of the network is not started | the same test as G: "1 sockets are still there after 4 seconds" – and every other test passes: *programs that are in a call* work without it, only the connection that nobody waits for does not end |
| J | `TIME-WAIT` never ends | the same test as I, the same message |
| K | the special case for a SYN in `SYN-RECEIVED` removed | **nothing went red** – the first time. The simultaneous open still works: the SYN+ACK that is "not acceptable" is answered with an ACK, and that ACK is what the other side waits for; the log is the same. What the special case really does is answer a *repeated SYN* with the SYN+ACK at once, and no test looked at that. So I made the test of the lost SYN+ACK look at the whole log (it is now exact), and removed the case again: `a_lost_syn_or_a_lost_syn_ack_is_sent_again` is red (`('<', 16)` – a plain ACK – instead of `('<', SYN\|ACK)`) |
| L | the backlog counts a connection twice (the first version, see "What can go wrong") | `a_listener_keeps_as_many_connections_as_it_was_told_and_drops_the_syn_of_the_next`: `left: Ok(false), right: Ok(true)` – the second connection finds no room |
| M | a RST resets whatever its number is (inside the window) | `a_rst_ends_a_connection_only_when_its_number_is_exactly_the_one_expected`: no challenge ACK is sent (`left: [], right: [('>', 16)]`) |
| N | a segment to this machine goes out through the card | `a_connection_to_this_machine_itself_does_not_touch_the_card`: `Ok(false)` instead of `Ok(true)` – the stack waits for the MAC address of 127.0.0.1 |
| O | Karn's rule removed (a retransmitted segment is measured) | `a_lost_segment_is_sent_again_after_a_second_and_the_wait_doubles`: "the doubled wait stays until a new measurement" – `left: 3375, right: 4000` |
| Q | the thread of the network started in the test boot only (not in `net::init`) | all 353 unit tests pass; the **boot check** is red: the line `sockets: 0 UDP, 0 TCP` is missing (bug #37) |

How to read the table: the test harness of the kernel **stops at the first red test**, and the tests run in the order of the names of their modules – `net`, `stream`, `tcp`. So for A to D and G to J the first red test is one of `net.rs` or `stream.rs`; it does not say that the tests of `tcp.rs` would not have found it too, and I did not run them alone
(for E and F I did, by switching the other tests off for that run, which is why there are two lines for them). Every row but K went red the first time.

## What can go wrong
- **The first answer to a backlog bug was a double count.** My first version of the listener counted the connections *in the handshake* by looking at their `parent` – which stays set after the handshake, so a connection that waited for `accept` was counted twice, once in the queue and once as "in the handshake". A listener with room for 2 took
  one connection, not two; the test with the third SYN found it (counter-check L puts it back).
- **Not answering is part of the protocol.** A listener that is full does not send a `RST`: that would tell the client "nobody is here", it would give up at once, and the connection would be lost for a queue that is full for a moment. The silence is what makes the client's timer
  try again. The same silence is the *reason* a lost ARP request costs only a retransmission, not an error.
- **Waiting is the program's, working is the stack's.** If only the program in a call looked at the card and the timers, a program that wrote 1 MiB and ended would leave its data in the buffer and nobody to send it, retransmit it, or finish the connection. The thread of the network does that; the tests
  prove it by *only sleeping* while a closed connection is finished.
- **`TIME-WAIT` costs sockets.** A connection that was closed by this side stays a second in the table. 100 programs in a row, each with one connection, would hold 100 – the table has 32 – so the test of 100 programs waits for the table to empty every ten rounds. A program that makes connections faster than that
  gets `ENFILE`. (Linux has a table that is far larger, and lets a new connection reuse a port that is in `TIME-WAIT`.)
- **A probe that is not the RFC's.** The window probe here is an old, empty segment, not one byte of data. It works with a peer that answers every unacceptable segment with an ACK – which RFC 9293 requires, so that the peers I can test with (the loopback and slirp) all do – but it is not what the RFC says, and I did not
  test it against a peer that does not.
- **What QEMU decides.** `connect` to 10.0.2.2 port 1 is refused only because nothing on the host listens there; a host that does would answer with a handshake. The test says so in its name – and in `docs`, not as a fact about all hosts.
- **Two boots, two `kmain`s (bug #37).** The first version of this chapter started the thread of the network in the test boot and nowhere else. All tests passed – they run in the test boot – and the programs worked in the shell, because
  a program that is in a call looks at the card itself. What did not work: a connection that nobody waits for. In the shell boot such a connection would have stayed in the table. I found it by reading `main.rs`, not by a test. The thread is now
  started by `net::init`, there is a kernel shell command `sockets`, and the boot check types `sleep 1500` and `sockets` after the programs and expects `sockets: 0 UDP, 0 TCP` – with the thread started in the test boot only, **all 353 unit tests pass and
  the boot check is red** (counter-check Q).
- **The tests take longer.** A suite with connections that must end (`TIME-WAIT`, a second each) takes about 50 seconds, so the test timeout of `run-qemu.sh` is 90 seconds from this chapter on (it was 30).

## The limits of this chapter
No congestion control, no out-of-order buffering, no fast retransmit, no delayed ACK, no Nagle, no window scaling, timestamps or SACK, no urgent data, no `keepalive`, no `SO_REUSEADDR` (a port that a listener or a bound socket has is `EADDRINUSE`; one of a connection that was accepted is not), no `MSG_PEEK` or `select` or `poll` (a thread waits in one
call – other threads can wait in theirs), no receive `shutdown`, only `shutdown(1)`; no `SIGPIPE` after `EPIPE`; the buffers are 16 KiB each and fixed; at most 32 sockets of TCP; no IP fragments (a datagram that is a fragment is refused, chapter 30), so the maximum segment size is 1460; `TIME-WAIT` is a second; a connection that is not
accepted yet counts against the backlog; the address is fixed (DHCP is chapter 33); one card; the thread of the network wakes every 10 to 20 ms, so a round trip on the real network costs that much (the card is polled, chapter 30); IPv4 only.

## Run it
```sh
cd course/32-tcp
make run
```
In the kernel's shell: `run /bin/tcp loop`, `run /bin/tcp stall`, `run /bin/tcp echo`, `run /bin/tcp bad` – or start `run /bin/sh` and type `tcp`, `tcp echo 100000`, `tcp refused`.

## Experiments
1. `tcp stall` says 32768. Change `RECEIVE_BUFFER` to 4096 and run it again. What is the number now – and why is it not 8192 + the send buffer?
2. Make `TIME_WAIT_MS` 100 and run the test with 100 programs without waiting every ten rounds. How many sockets does it need now?
3. Make the wire in the test harness lose every third segment (both directions) and send 100000 bytes. How long does it take in *milliseconds of the test's clock*? What does a congestion control have to do with that number?
4. Add `Tcb::tick` a *fast retransmit*: when three acknowledgements for the same number come, send the segment at once. Which tests need a change, and which can you not write with this harness?
5. `tcp echo 100000` – where does the time go? (The thread of the network wakes every 10 to 20 ms and each exchange is a round trip.) Change the program to write 8 pieces before it reads and compare.

## Next
A connection to a *number* is not what a program usually has: it has a name, `example.org`, and an address that nobody typed in. Chapter 33 asks the network for both – **DHCP** for our own address, **DNS** for the address of a name – and speaks the first real application protocol, **HTTP**, over the connections of this chapter.
