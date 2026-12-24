//! TCP (chapter 32): a reliable stream of bytes between two programs, on top of IPv4 packets that may be lost, repeated or late.
//!
//! UDP (chapter 31) hands over datagrams as they come - or not. TCP (RFC 9293, the 2022 revision of RFC 793) builds the thing most
//! programs want out of that: a *connection* with two directions, each a stream of bytes that arrives complete, in order, once.
//! Four ideas do the work:
//!
//! - **Sequence numbers.** Every byte of a stream has a number (32 bits, wrapping around); a segment says the number of its first
//!   byte (`seq`) and, in the other direction, which byte it expects next (`ack`, "everything below this has come"). `SYN` and `FIN`
//!   - the segments that open and close a direction - use one number each, so that they too can be acknowledged.
//! - **A state machine** for the life of a connection: the three-way handshake `SYN`, `SYN+ACK`, `ACK` opens it, a `FIN` and its
//!   `ACK` close each direction, a `RST` ends it at once (figure 5 of RFC 9293 - the diagram of RFC 793 is the same one).
//! - **A window.** The receiver says how much room its buffer has (`window`); the sender never has more than that on the way.
//! - **A timer.** What is not acknowledged in time is sent again; each time the wait is doubled (RFC 6298), and after the sixth try
//!   the connection is given up.
//!
//! What this chapter does **not** do, and says so: no congestion control (the sender is limited only by the window the receiver
//! gives, which on a network that loses nothing is fine and on a real one is not), no out-of-order buffering (a segment that comes
//! early is dropped and acknowledged again - the sender sends it once more), no fast retransmit, no delayed ACKs and no Nagle
//! algorithm (every segment that brings data is acknowledged at once; a program that writes one byte at a time sends one byte at a
//! time), no window scaling or timestamps or SACK (the only option is the maximum segment size), and a short `TIME-WAIT`.
//!
//! This file is the protocol without hardware: `Tcb` is one connection (the "transmission control block" of the RFC), `TcpTable` the
//! table of sockets - fresh ones, listeners and connections - and what goes out is a list of segments with the addresses they go
//! between. `net::Stack` carries them; `stream.rs` is what programs call. Time is an argument (`now`, in milliseconds), so that the
//! tests can make two minutes pass in no time at all.

use crate::net::{Ip, checksum};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub const PROTOCOL_TCP: u8 = 6;
/// The largest amount of data in one segment: 1500 bytes of Ethernet payload, minus 20 of IPv4 header and 20 of TCP header.
pub const MSS: usize = 1500 - 20 - 20;
/// What RFC 9293 says to assume when the other side tells no maximum segment size: 536, the largest that needs no fragmenting
/// on any IPv4 host (576 - 40).
pub const DEFAULT_MSS: usize = 536;
/// Bytes a program may have written that are not yet acknowledged (or not yet sent).
pub const SEND_BUFFER: usize = 16 * 1024;
/// Bytes that have come in and the program has not read. The window we tell the other side is what is left of this.
pub const RECEIVE_BUFFER: usize = 16 * 1024;
/// How many sockets (fresh, listening, connected) exist at once.
pub const MAX_SOCKETS: usize = 32;
/// The ports "any" starts from: the range the IANA names for that.
pub const FIRST_EPHEMERAL: u16 = 49152;
/// The most connections a listener lets wait for `accept` (the ones in the handshake count).
pub const BACKLOG_MAX: usize = 8;
/// RFC 6298 (2.4): "Whenever RTO is computed, if it is less than 1 second, then the RTO SHOULD be rounded up to 1 second." Also
/// the value before the first measurement (2.1).
pub const MIN_RTO_MS: u64 = 1000;
/// RFC 6298 (2.5): a maximum of at least 60 seconds is allowed.
pub const MAX_RTO_MS: u64 = 60_000;
/// How often a segment is sent again before the connection is given up: with 1, 2, 4, 8, 16, 32 and 60 seconds of waiting that is
/// 123 seconds - RFC 1122 (4.2.3.5) asks for at least 100.
pub const MAX_RETRIES: u32 = 6;
/// How long a connection stays in `TIME-WAIT`. RFC 9293 says twice the maximum segment lifetime, which it sets to 2 minutes: four
/// minutes. One second here, so that a program does not hold a socket for four minutes in a course; the price is that a late segment
/// of the old connection could be taken for one of a new one with the same four numbers - the ports differ in every connection
/// made here, which is why it does not happen.
pub const TIME_WAIT_MS: u64 = 1000;

pub const FIN: u8 = 0x01;
pub const SYN: u8 = 0x02;
pub const RST: u8 = 0x04;
pub const PSH: u8 = 0x08;
pub const ACK: u8 = 0x10;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ParseError {
    /// Fewer bytes than the fixed 20-byte header.
    TooShort,
    /// The header length field is less than 20 bytes or more than there is.
    BadHeaderLength,
    /// An option with a length that does not fit.
    BadOption,
    BadChecksum,
}

/// A TCP segment as the header says it: the fixed fields, the maximum segment size option if there is one, and the data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment<'a> {
    pub source_port: u16,
    pub destination_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub mss: Option<u16>,
    pub data: &'a [u8],
}

impl Segment<'_> {
    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// How many sequence numbers it uses: its data, and one each for `SYN` and `FIN`.
    pub fn length(&self) -> u32 {
        self.data.len() as u32 + u32::from(self.has(SYN)) + u32::from(self.has(FIN))
    }
}

/// The checksum over the pseudo header (both addresses, a zero byte, the protocol, the TCP length) and the segment - the same
/// idea as in UDP, and here it is never optional.
fn tcp_sum(source: Ip, destination: Ip, segment: &[u8]) -> u16 {
    let mut block = Vec::with_capacity(12 + segment.len());
    block.extend_from_slice(&source);
    block.extend_from_slice(&destination);
    block.extend_from_slice(&[0, PROTOCOL_TCP]);
    block.extend_from_slice(&(segment.len() as u16).to_be_bytes());
    block.extend_from_slice(segment);
    checksum(&block)
}

/// The bytes of a segment from `source` to `destination`, ready to be the payload of an IPv4 packet.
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

/// Reads the segment in the payload of an IPv4 packet from `source` to `destination`. Of the options only the maximum segment size
/// is looked at; the others are skipped by their length.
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

// Sequence numbers wrap around at 2^32, so "before" is a question of which way round is shorter: a is before b if b - a, taken as a
// signed number, is positive.
fn before(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

fn after(a: u32, b: u32) -> bool {
    before(b, a)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum State {
    SynSent,
    SynReceived,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    Closed,
}

/// Why a connection ended without a clean close.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Failure {
    /// The answer to our `SYN` was a `RST`: nobody is listening on that port.
    Refused,
    /// The other side sent a `RST` in the middle of the connection.
    Reset,
    /// Nothing was acknowledged after the last retry.
    TimedOut,
}

/// One connection: the numbers of the four-tuple, what each side has sent and acknowledged, the two buffers, and the timer.
pub struct Tcb {
    pub state: State,
    /// Our address and port, and theirs.
    pub local: (Ip, u16),
    pub remote: (Ip, u16),
    // what we send: `snd_una` the oldest number not acknowledged, `snd_nxt` the next to use, `snd_wnd` how many the other side takes
    // beyond `snd_una`; `snd_wl1` and `snd_wl2` say which segment gave that window (an old one must not undo a new one)
    iss: u32,
    snd_una: u32,
    snd_nxt: u32,
    snd_wnd: u32,
    snd_wl1: u32,
    snd_wl2: u32,
    // what we receive: `rcv_nxt` is the number we expect next
    rcv_nxt: u32,
    mss: usize,
    /// What the program wrote: the first `snd_nxt - snd_una` bytes (without `SYN` and `FIN`) are on the way, the rest not sent yet.
    sendq: VecDeque<u8>,
    /// What came in and has not been read.
    recvq: VecDeque<u8>,
    /// The program has closed its side: a `FIN` is to be sent after the data.
    fin_wanted: bool,
    fin_sent: bool,
    /// The other side's `FIN` has come: after the data in `recvq` the stream ends.
    peer_fin: bool,
    /// The smoothed round trip time, its variation and the retransmission timeout, in milliseconds (RFC 6298).
    srtt: Option<u64>,
    rttvar: u64,
    rto: u64,
    /// The one segment whose round trip is measured: the number its acknowledgement must reach, and when it was sent.
    sample: Option<(u32, u64)>,
    /// When the timer ends; `None` while nothing is waited for.
    timer: Option<u64>,
    retries: u32,
    time_wait_end: u64,
    /// The window we told the other side last.
    advertised: u32,
    pub error: Option<Failure>,
    /// What this connection wants sent: finished segments, to be picked up by the table.
    out: Vec<Vec<u8>>,
    /// How many segments were sent again - for the tests.
    pub retransmissions: u64,
}

impl Tcb {
    fn new(local: (Ip, u16), remote: (Ip, u16), iss: u32, state: State) -> Tcb {
        Tcb {
            state,
            local,
            remote,
            iss,
            snd_una: iss,
            snd_nxt: iss.wrapping_add(1), // the SYN uses a number
            snd_wnd: 0,
            snd_wl1: 0,
            snd_wl2: 0,
            rcv_nxt: 0,
            mss: DEFAULT_MSS,
            sendq: VecDeque::new(),
            recvq: VecDeque::new(),
            fin_wanted: false,
            fin_sent: false,
            peer_fin: false,
            srtt: None,
            rttvar: 0,
            rto: MIN_RTO_MS,
            sample: None,
            timer: None,
            retries: 0,
            time_wait_end: 0,
            advertised: RECEIVE_BUFFER as u32,
            error: None,
            out: Vec::new(),
            retransmissions: 0,
        }
    }

    /// The active open: a connection from `local` to `remote` that starts with a `SYN` (step 1 of the handshake).
    pub fn connect(local: (Ip, u16), remote: (Ip, u16), iss: u32, now: u64) -> Tcb {
        let mut tcb = Tcb::new(local, remote, iss, State::SynSent);
        tcb.emit(iss, SYN, &[], true);
        tcb.timer = Some(now + tcb.rto);
        tcb.sample = Some((tcb.snd_nxt, now));
        tcb
    }

    /// The passive open: the connection that a `SYN` to a listening port makes. It answers with `SYN+ACK` (step 2) and is
    /// `Established` when the `ACK` of step 3 comes.
    pub fn accept(local: (Ip, u16), remote: (Ip, u16), syn: &Segment, iss: u32, now: u64) -> Tcb {
        let mut tcb = Tcb::new(local, remote, iss, State::SynReceived);
        tcb.rcv_nxt = syn.seq.wrapping_add(1);
        tcb.snd_wnd = u32::from(syn.window);
        tcb.snd_wl1 = syn.seq;
        tcb.snd_wl2 = iss;
        tcb.mss = usize::from(syn.mss.unwrap_or(DEFAULT_MSS as u16)).min(MSS);
        tcb.emit(iss, SYN | ACK, &[], true);
        tcb.timer = Some(now + tcb.rto);
        tcb.sample = Some((tcb.snd_nxt, now));
        tcb
    }

    /// The window we tell: the room in the receive buffer.
    fn window(&self) -> u32 {
        (RECEIVE_BUFFER - self.recvq.len()) as u32
    }

    /// Puts one segment into `out`. The acknowledgement field has what we expect next if the `ACK` flag is set.
    fn emit(&mut self, seq: u32, flags: u8, data: &[u8], with_mss: bool) {
        let window = self.window();
        let segment = Segment {
            source_port: self.local.1,
            destination_port: self.remote.1,
            seq,
            ack: if flags & ACK != 0 { self.rcv_nxt } else { 0 },
            flags,
            window: window.min(0xFFFF) as u16,
            mss: with_mss.then_some(MSS as u16),
            data,
        };
        self.out.push(tcp_segment(self.local.0, self.remote.0, &segment));
        self.advertised = window;
    }

    fn send_ack(&mut self) {
        self.emit(self.snd_nxt, ACK, &[], false);
    }

    fn fail(&mut self, failure: Failure) {
        self.state = State::Closed;
        self.error = Some(failure);
        self.timer = None;
        self.sendq.clear();
        self.recvq.clear();
    }

    /// Is the number inside the window we have for receiving?
    fn in_window(&self, number: u32) -> bool {
        number.wrapping_sub(self.rcv_nxt) < self.window()
    }

    /// Bytes sent and not acknowledged (without the numbers of `SYN` and `FIN`).
    fn data_in_flight(&self) -> usize {
        let flight = self.snd_nxt.wrapping_sub(self.snd_una);
        let syn = u32::from(self.snd_una == self.iss);
        let fin = u32::from(self.fin_sent && flight > 0);
        (flight - syn.min(flight) - fin.min(flight.saturating_sub(syn))) as usize
    }

    /// What the program has written and the stack has not sent yet.
    fn unsent(&self) -> usize {
        self.sendq.len() - self.data_in_flight()
    }

    /// Sends what may be sent: data while the window has room (in pieces of at most `mss`), then the `FIN` if the program has closed
    /// its side and all data is out. Starts the timer when something is on the way.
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

    /// RFC 6298 (2.2, 2.3): the first measurement gives `srtt = R`, `rttvar = R/2`; every later one moves them by 1/8 and 1/4 of the
    /// difference. The timeout is `srtt + 4 * rttvar`, at least a second.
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

    /// The segment at the front of what is not acknowledged, once more.
    fn retransmit(&mut self) {
        match self.state {
            State::SynSent => self.emit(self.iss, SYN, &[], true),
            State::SynReceived => self.emit(self.iss, SYN | ACK, &[], true),
            _ => {
                let flight = self.data_in_flight();
                if flight > 0 {
                    let data: Vec<u8> = self.sendq.iter().take(flight.min(self.mss)).copied().collect();
                    self.emit(self.snd_una, ACK, &data, false);
                } else if self.fin_sent {
                    self.emit(self.snd_nxt.wrapping_sub(1), FIN | ACK, &[], false);
                }
            }
        }
    }

    /// Time has passed: sends again what was not acknowledged in time, or ends the time in `TIME-WAIT`.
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

    /// A segment of the other side has come (its checksum was good, and the table found this connection by the four numbers).
    /// The order of the checks is the one of RFC 9293, 3.10.7.
    pub fn on_segment(&mut self, seg: &Segment, now: u64) {
        let before_count = self.out.len();
        match self.state {
            State::Closed => return,
            State::SynSent => {
                self.on_syn_sent(seg, now);
                return;
            }
            _ => {}
        }
        let mut need_ack = false;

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
        }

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
        if seg.has(SYN) {
            self.send_ack();
            return;
        }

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
        if need_ack && self.out.len() == before_count {
            self.send_ack(); // nothing carried the acknowledgement: a segment of its own
        }
    }

    /// A `RST` that tells the other side its segment was not expected: its number is the acknowledgement number it sent.
    fn emit_reset(&mut self, seq: u32) {
        self.emit(seq, RST, &[], false);
    }

    /// The segment that comes in `SYN-SENT`: the answer to our `SYN`.
    fn on_syn_sent(&mut self, seg: &Segment, now: u64) {
        let ack_good = seg.has(ACK) && after(seg.ack, self.iss) && !after(seg.ack, self.snd_nxt);
        if seg.has(ACK) && !ack_good {
            // an acknowledgement of something we did not send: a RST, unless it is one itself
            if !seg.has(RST) {
                self.emit_reset(seg.ack);
            }
            return;
        }
        if seg.has(RST) {
            if ack_good {
                self.fail(Failure::Refused);
            }
            return;
        }
        if !seg.has(SYN) {
            return;
        }
        self.rcv_nxt = seg.seq.wrapping_add(1);
        self.mss = usize::from(seg.mss.unwrap_or(DEFAULT_MSS as u16)).min(MSS);
        self.snd_wnd = u32::from(seg.window);
        self.snd_wl1 = seg.seq;
        self.snd_wl2 = seg.ack;
        if ack_good {
            self.snd_una = seg.ack;
            self.state = State::Established;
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
            // a SYN without an ACK: the other side opens at the same moment - both answer with SYN+ACK
            self.state = State::SynReceived;
            self.emit(self.iss, SYN | ACK, &[], true);
        }
    }

    /// The program writes: as much as the send buffer has room for - 0 when it is full - and sends what the window allows.
    fn write(&mut self, data: &[u8], now: u64) -> usize {
        let count = data.len().min(SEND_BUFFER - self.sendq.len());
        self.sendq.extend(&data[..count]);
        self.flush(now);
        count
    }

    /// The program reads: what there is, at most `buffer.len()` bytes. When that has opened the window by half a buffer or a whole
    /// segment, the sender is told (it may have stopped at a window of 0, and nothing else would wake it).
    fn read(&mut self, buffer: &mut [u8]) -> usize {
        let count = buffer.len().min(self.recvq.len());
        for (slot, byte) in buffer.iter_mut().zip(self.recvq.drain(..count)) {
            *slot = byte;
        }
        let window = self.window();
        if count > 0 && window >= self.advertised + (MSS.min(RECEIVE_BUFFER / 2)) as u32 {
            self.send_ack();
        }
        count
    }

    /// The program is done sending: the `FIN` follows the data.
    fn shutdown_write(&mut self, now: u64) {
        self.fin_wanted = true;
        self.flush(now);
    }

    /// Ends the connection at once, with a `RST` if the other side knows about it.
    fn abort(&mut self) {
        if matches!(
            self.state,
            State::SynReceived
                | State::Established
                | State::FinWait1
                | State::FinWait2
                | State::CloseWait
                | State::Closing
                | State::LastAck
        ) {
            self.emit(self.snd_nxt, RST, &[], false);
        }
        self.state = State::Closed;
        self.timer = None;
    }
}

/// What a segment of ours has to be: bytes, and between which addresses.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Outgoing {
    pub source: Ip,
    pub destination: Ip,
    pub segment: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum TcpError {
    /// No such socket (a number that was closed).
    BadSocket,
    TooManySockets,
    /// The port is taken by another socket.
    InUse,
    /// The socket has a port already.
    AlreadyBound,
    /// The call does not fit the state of the socket: `listen` without a port, `accept` on a socket that does not listen ...
    InvalidState,
    /// `connect` on a socket that is connected already.
    IsConnected,
    /// `read` or `write` on a socket that is not connected.
    NotConnected,
    BadPort,
    Refused,
    Reset,
    TimedOut,
    /// `write` after the program closed its side of the stream.
    BrokenPipe,
    NoCard,
    NoRoute,
    /// The program's own timeout ran out.
    Timeout,
    Interrupted,
    Link(&'static str),
}

impl From<Failure> for TcpError {
    fn from(failure: Failure) -> TcpError {
        match failure {
            Failure::Refused => TcpError::Refused,
            Failure::Reset => TcpError::Reset,
            Failure::TimedOut => TcpError::TimedOut,
        }
    }
}

enum Kind {
    /// Made by `socket`, maybe with a port from `bind`.
    Fresh {
        port: Option<u16>,
    },
    Listener {
        port: u16,
        /// The connections that are `Established` and wait for `accept`.
        backlog: VecDeque<u32>,
        max: usize,
    },
    Conn(Box<Tcb>),
}

struct Entry {
    kind: Kind,
    /// No program holds it any more (it was closed, or it is a connection that is not accepted yet): it ends by itself, and the
    /// table removes it then.
    orphan: bool,
    /// The listener that a connection in the handshake belongs to.
    parent: Option<u32>,
}

/// All the sockets of TCP.
pub struct TcpTable {
    entries: Vec<Option<Entry>>,
    next_port: u16,
    /// The initial sequence number of the next connection (RFC 9293 3.4.1 asks for a clock of 4 microseconds; see `new_iss`).
    iss_counter: u32,
    out: Vec<Outgoing>,
    /// Segments thrown away as no good (a wrong checksum, too short).
    pub dropped: u64,
    /// Segments for no connection and no listener: each was answered by a `RST`.
    pub resets_sent: u64,
}

impl TcpTable {
    pub fn new() -> TcpTable {
        TcpTable::with_iss(0x1234_0000)
    }

    /// With the first initial sequence number given - the tests need to know it.
    pub fn with_iss(iss: u32) -> TcpTable {
        TcpTable {
            entries: Vec::new(),
            next_port: FIRST_EPHEMERAL,
            iss_counter: iss,
            out: Vec::new(),
            dropped: 0,
            resets_sent: 0,
        }
    }

    /// How many sockets exist.
    pub fn count(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// How many are connections that are not closed yet - the ones that still need the stack's attention.
    pub fn live(&self) -> usize {
        self.entries
            .iter()
            .flatten()
            .filter(|entry| matches!(&entry.kind, Kind::Conn(tcb) if tcb.state != State::Closed))
            .count()
    }

    /// The segments that are to go out; the table is empty of them afterwards.
    pub fn take_out(&mut self) -> Vec<Outgoing> {
        core::mem::take(&mut self.out)
    }

    /// A number for the next connection: the counter moves on by 64000 each time, like the 4-microsecond clock would in a quarter of a
    /// second - two connections between the same ports do not start with the same number.
    fn new_iss(&mut self) -> u32 {
        let iss = self.iss_counter;
        self.iss_counter = self.iss_counter.wrapping_add(64_000);
        iss
    }

    fn entry(&mut self, id: u32) -> Result<&mut Entry, TcpError> {
        self.entries
            .get_mut(id as usize)
            .and_then(|slot| slot.as_mut())
            .ok_or(TcpError::BadSocket)
    }

    fn tcb(&mut self, id: u32) -> Result<&mut Tcb, TcpError> {
        match &mut self.entry(id)?.kind {
            Kind::Conn(tcb) => Ok(tcb),
            _ => Err(TcpError::NotConnected),
        }
    }

    fn put(&mut self, entry: Entry) -> Result<u32, TcpError> {
        if let Some(index) = self.entries.iter().position(Option::is_none) {
            self.entries[index] = Some(entry);
            return Ok(index as u32);
        }
        if self.entries.len() >= MAX_SOCKETS {
            return Err(TcpError::TooManySockets);
        }
        self.entries.push(Some(entry));
        Ok((self.entries.len() - 1) as u32)
    }

    /// A new socket, without a port, not connected.
    pub fn open(&mut self) -> Result<u32, TcpError> {
        self.put(Entry {
            kind: Kind::Fresh { port: None },
            orphan: false,
            parent: None,
        })
    }

    /// Is the port used by a connection of ours (as its local port)?
    fn port_of_connection(&self, port: u16) -> bool {
        self.entries
            .iter()
            .flatten()
            .any(|entry| matches!(&entry.kind, Kind::Conn(tcb) if tcb.local.1 == port))
    }

    /// Is the port bound by a socket that has not connected, or that listens? (A connection that was accepted has the port of its
    /// listener, and does not stop a new `bind` - a short cut compared with the real thing, which asks for `SO_REUSEADDR`.)
    fn port_bound(&self, port: u16, except: u32) -> bool {
        self.entries.iter().enumerate().any(|(index, entry)| {
            index as u32 != except
                && matches!(entry.as_ref().map(|entry| &entry.kind),
                    Some(Kind::Fresh { port: Some(bound) }) | Some(Kind::Listener { port: bound, .. }) if *bound == port)
        })
    }

    fn ephemeral(&mut self, except: u32) -> Option<u16> {
        for _ in 0..(65536 - u32::from(FIRST_EPHEMERAL)) {
            let port = self.next_port;
            self.next_port = if port == 65535 { FIRST_EPHEMERAL } else { port + 1 };
            if !self.port_bound(port, except) && !self.port_of_connection(port) {
                return Some(port);
            }
        }
        None
    }

    /// `bind`: the socket gets `port` - 0 for the next free one. Returns the port.
    pub fn bind(&mut self, id: u32, port: u16) -> Result<u16, TcpError> {
        match &self.entry(id)?.kind {
            Kind::Fresh { port: None } => {}
            Kind::Fresh { port: Some(_) } => return Err(TcpError::AlreadyBound),
            _ => return Err(TcpError::InvalidState),
        }
        let port = if port == 0 {
            self.ephemeral(id).ok_or(TcpError::InUse)?
        } else if self.port_bound(port, id) {
            return Err(TcpError::InUse);
        } else {
            port
        };
        self.entry(id)?.kind = Kind::Fresh { port: Some(port) };
        Ok(port)
    }

    /// `listen`: the socket (it needs a port) takes connections; `backlog` of them (at most `BACKLOG_MAX`) may wait.
    pub fn listen(&mut self, id: u32, backlog: usize) -> Result<(), TcpError> {
        let entry = self.entry(id)?;
        match entry.kind {
            Kind::Fresh { port: Some(port) } => {
                entry.kind = Kind::Listener {
                    port,
                    backlog: VecDeque::new(),
                    max: backlog.clamp(1, BACKLOG_MAX),
                };
                Ok(())
            }
            _ => Err(TcpError::InvalidState),
        }
    }

    /// `connect`: starts the handshake from `local_ip` to `remote`. Returns at once; `established` tells when it is done.
    pub fn connect(&mut self, id: u32, local_ip: Ip, remote: (Ip, u16), now: u64) -> Result<(), TcpError> {
        if remote.1 == 0 {
            return Err(TcpError::BadPort);
        }
        let bound = match &self.entry(id)?.kind {
            Kind::Fresh { port } => *port,
            Kind::Conn(_) => return Err(TcpError::IsConnected),
            Kind::Listener { .. } => return Err(TcpError::InvalidState),
        };
        let port = match bound {
            Some(port) => port,
            None => self.ephemeral(id).ok_or(TcpError::InUse)?,
        };
        let iss = self.new_iss();
        let tcb = Tcb::connect((local_ip, port), remote, iss, now);
        self.entry(id)?.kind = Kind::Conn(Box::new(tcb));
        self.collect(id);
        Ok(())
    }

    /// Is the handshake over? `Ok(false)` while it goes on, the failure if it failed.
    pub fn established(&mut self, id: u32) -> Result<bool, TcpError> {
        let tcb = self.tcb(id)?;
        if let Some(failure) = tcb.error {
            return Err(failure.into());
        }
        Ok(!matches!(tcb.state, State::SynSent | State::SynReceived))
    }

    /// `accept`: the oldest connection that waits, as a socket of its own - or `None`.
    pub fn accept(&mut self, id: u32) -> Result<Option<u32>, TcpError> {
        let child = match &mut self.entry(id)?.kind {
            Kind::Listener { backlog, .. } => backlog.pop_front(),
            _ => return Err(TcpError::InvalidState),
        };
        if let Some(child) = child {
            if let Ok(entry) = self.entry(child) {
                entry.orphan = false;
                entry.parent = None;
            }
        }
        Ok(child)
    }

    /// A connect that did not work (refused, timed out, interrupted) is forgotten: the socket is a fresh one again, with its port.
    pub fn abandon(&mut self, id: u32) -> Result<(), TcpError> {
        let entry = self.entry(id)?;
        let Kind::Conn(tcb) = &mut entry.kind else {
            return Ok(());
        };
        let port = tcb.local.1;
        tcb.abort();
        let (source, destination) = (tcb.local.0, tcb.remote.0);
        let segments: Vec<Vec<u8>> = tcb.out.drain(..).collect();
        entry.kind = Kind::Fresh { port: Some(port) };
        for segment in segments {
            self.out.push(Outgoing {
                source,
                destination,
                segment,
            });
        }
        Ok(())
    }

    /// The other end of a connection.
    pub fn peer(&mut self, id: u32) -> Option<(Ip, u16)> {
        self.tcb(id).ok().map(|tcb| tcb.remote)
    }

    pub fn state(&mut self, id: u32) -> Option<State> {
        self.tcb(id).ok().map(|tcb| tcb.state)
    }

    /// `read`: `Some(n)` bytes (0 at the end of the stream: the other side has closed and all it sent is read), `None` if there is
    /// nothing yet.
    pub fn read(&mut self, id: u32, buffer: &mut [u8]) -> Result<Option<usize>, TcpError> {
        let tcb = self.tcb(id)?;
        if let Some(failure) = tcb.error {
            return Err(failure.into());
        }
        if matches!(tcb.state, State::SynSent | State::SynReceived) {
            return Err(TcpError::NotConnected);
        }
        let result = if !tcb.recvq.is_empty() {
            Some(tcb.read(buffer))
        } else if tcb.peer_fin || tcb.state == State::Closed {
            Some(0)
        } else {
            None
        };
        self.collect(id);
        Ok(result)
    }

    /// `write`: how many bytes the send buffer took - 0 when it is full (the caller waits and tries again).
    pub fn write(&mut self, id: u32, data: &[u8], now: u64) -> Result<usize, TcpError> {
        let tcb = self.tcb(id)?;
        if let Some(failure) = tcb.error {
            return Err(failure.into());
        }
        match tcb.state {
            State::SynSent | State::SynReceived => return Err(TcpError::NotConnected),
            State::Established | State::CloseWait if !tcb.fin_wanted => {}
            _ => return Err(TcpError::BrokenPipe),
        }
        let count = tcb.write(data, now);
        self.collect(id);
        Ok(count)
    }

    /// `shutdown(write)`: the `FIN` follows the data; reading goes on.
    pub fn shutdown_write(&mut self, id: u32, now: u64) -> Result<(), TcpError> {
        let tcb = self.tcb(id)?;
        match tcb.state {
            State::SynSent | State::SynReceived => return Err(TcpError::NotConnected),
            State::Established | State::CloseWait => tcb.shutdown_write(now),
            _ => {}
        }
        self.collect(id);
        Ok(())
    }

    /// The last descriptor of a socket is closed. A connection is closed the proper way (a `FIN` after the data) and left to the
    /// stack to finish; a connection in the handshake, a listener and what waits at it are ended with a `RST`.
    pub fn close(&mut self, id: u32, now: u64) {
        let Some(Some(entry)) = self.entries.get_mut(id as usize) else {
            return;
        };
        match &mut entry.kind {
            Kind::Fresh { .. } => {
                self.entries[id as usize] = None;
            }
            Kind::Listener { .. } => {
                let children: Vec<u32> = (0..self.entries.len() as u32)
                    .filter(|&child| matches!(&self.entries[child as usize], Some(entry) if entry.parent == Some(id)))
                    .collect();
                for child in children {
                    if let Some(Some(entry)) = self.entries.get_mut(child as usize) {
                        if let Kind::Conn(tcb) = &mut entry.kind {
                            tcb.abort();
                        }
                    }
                    self.collect(child);
                    self.entries[child as usize] = None;
                }
                self.entries[id as usize] = None;
            }
            Kind::Conn(tcb) => {
                entry.orphan = true;
                match tcb.state {
                    State::SynSent => tcb.abort(),
                    State::SynReceived => tcb.abort(),
                    State::Established | State::CloseWait => tcb.shutdown_write(now),
                    _ => {}
                }
                self.collect(id);
            }
        }
        self.sweep();
    }

    /// Moves the segments a connection has made into `out`.
    fn collect(&mut self, id: u32) {
        let Some(Some(entry)) = self.entries.get_mut(id as usize) else {
            return;
        };
        let Kind::Conn(tcb) = &mut entry.kind else {
            return;
        };
        let (source, destination) = (tcb.local.0, tcb.remote.0);
        for segment in tcb.out.drain(..) {
            self.out.push(Outgoing {
                source,
                destination,
                segment,
            });
        }
    }

    /// A connection that was in the handshake and is now `Established` goes to the backlog of its listener; connections that nobody
    /// holds and that are `Closed` go away.
    fn sweep(&mut self) {
        for id in 0..self.entries.len() as u32 {
            let Some(Some(entry)) = self.entries.get(id as usize) else {
                continue;
            };
            let Kind::Conn(tcb) = &entry.kind else { continue };
            let (state, orphan, parent) = (tcb.state, entry.orphan, entry.parent);
            if let Some(parent) = parent {
                if state != State::SynReceived {
                    // the handshake is over, one way or the other
                    if matches!(state, State::Closed) || tcb.error.is_some() {
                        self.entries[id as usize] = None;
                    } else if let Some(Some(Entry {
                        kind: Kind::Listener { backlog, .. },
                        ..
                    })) = self.entries.get_mut(parent as usize)
                    {
                        if !backlog.contains(&id) {
                            backlog.push_back(id);
                        }
                    }
                    continue;
                }
            }
            if orphan && state == State::Closed {
                self.entries[id as usize] = None;
            }
        }
    }

    /// Time has passed: timers, `TIME-WAIT`, the sockets that can go.
    pub fn tick(&mut self, now: u64) {
        for id in 0..self.entries.len() as u32 {
            if let Some(Some(Entry {
                kind: Kind::Conn(tcb), ..
            })) = self.entries.get_mut(id as usize)
            {
                tcb.tick(now);
            }
            self.collect(id);
        }
        self.sweep();
    }

    /// A segment came in an IPv4 packet from `source` to `destination` (a packet for this machine).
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
}

impl Default for TcpTable {
    fn default() -> Self {
        TcpTable::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;
    use alloc::vec;

    const A: Ip = [10, 0, 2, 15];
    const B: Ip = [10, 0, 2, 100];

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    fn seg<'a>(sp: u16, dp: u16, seq: u32, ack: u32, flags: u8, window: u16, data: &'a [u8]) -> Segment<'a> {
        Segment {
            source_port: sp,
            destination_port: dp,
            seq,
            ack,
            flags,
            window,
            mss: None,
            data,
        }
    }

    // The vectors in this block were made by a separate implementation (the checksum and the header in Python, from RFC 9293 and
    // RFC 1071), not by this code.
    const SYN_BYTES: &str = "c0000007000003e800000000600240007bc40000020405b4";
    const SYN_ACK_BYTES: &str = "0007c00000001388000003e96012ffffa82b0000020405b4";
    const ACK_BYTES: &str = "c0000007000003e900001389501040007fe80000";
    const HELLO_BYTES: &str = "c0000007000003e900001389501840003c09000068656c6c6f";
    const ABC_BYTES: &str = "c0000007000003e90000138950184000bb7a0000616263";
    const FIN_BYTES: &str = "c0000007000003ee00001389501140007fe20000";
    const RST_BYTES: &str = "0007c00000000000000003e950140000d36d0000";

    #[test_case]
    fn the_segments_of_a_connection_have_the_bytes_of_the_rfc_and_a_checksum_that_checks() {
        let mut syn = seg(49152, 7, 1000, 0, SYN, 16384, &[]);
        syn.mss = Some(1460);
        assert_eq!(tcp_segment(A, B, &syn), hex(SYN_BYTES));
        let mut syn_ack = seg(7, 49152, 5000, 1001, SYN | ACK, 65535, &[]);
        syn_ack.mss = Some(1460);
        assert_eq!(tcp_segment(B, A, &syn_ack), hex(SYN_ACK_BYTES));
        assert_eq!(
            tcp_segment(A, B, &seg(49152, 7, 1001, 5001, ACK, 16384, &[])),
            hex(ACK_BYTES)
        );
        assert_eq!(
            tcp_segment(A, B, &seg(49152, 7, 1001, 5001, PSH | ACK, 16384, b"hello")),
            hex(HELLO_BYTES)
        );
        // an odd number of data bytes: the last one counts as the high byte of a last number (RFC 1071)
        assert_eq!(
            tcp_segment(A, B, &seg(49152, 7, 1001, 5001, PSH | ACK, 16384, b"abc")),
            hex(ABC_BYTES)
        );
        assert_eq!(
            tcp_segment(A, B, &seg(49152, 7, 1006, 5001, FIN | ACK, 16384, &[])),
            hex(FIN_BYTES)
        );
        assert_eq!(
            tcp_segment(B, A, &seg(7, 49152, 0, 1001, RST | ACK, 0, &[])),
            hex(RST_BYTES)
        );
        // and back: every one of them is read as what it was made from
        let bytes = hex(SYN_BYTES);
        assert_eq!(parse_tcp(A, B, &bytes), Ok(syn.clone()));
        let bytes = hex(HELLO_BYTES);
        let parsed = parse_tcp(A, B, &bytes).unwrap();
        assert_eq!(
            (parsed.seq, parsed.ack, parsed.window, parsed.data),
            (1001, 5001, 16384, &b"hello"[..])
        );
        assert!(parsed.has(PSH) && parsed.has(ACK) && !parsed.has(SYN));
        assert_eq!(parsed.length(), 5);
        assert_eq!(syn.length(), 1, "a SYN uses one sequence number");
    }

    #[test_case]
    fn a_wrong_checksum_a_short_header_and_bad_options_are_refused() {
        let good = hex(HELLO_BYTES);
        assert!(parse_tcp(A, B, &good).is_ok());
        // a byte of the data changed, a byte of the header changed, the segment cut, the other address
        let mut bad = good.clone();
        bad[20] ^= 1;
        assert_eq!(parse_tcp(A, B, &bad), Err(ParseError::BadChecksum));
        let mut bad = good.clone();
        bad[4] ^= 0x80;
        assert_eq!(parse_tcp(A, B, &bad), Err(ParseError::BadChecksum));
        assert_eq!(
            parse_tcp(A, [10, 0, 2, 101], &good),
            Err(ParseError::BadChecksum),
            "the pseudo header holds the addresses"
        );
        assert_eq!(parse_tcp(A, B, &good[..19]), Err(ParseError::TooShort));
        // the header length: 4 words (16 bytes, less than the 20 there must be), and 15 words (60 bytes) with only 24 there
        let sum_fixed = |mut bytes: Vec<u8>| {
            bytes[16] = 0;
            bytes[17] = 0;
            let sum = tcp_sum(A, B, &bytes);
            bytes[16..18].copy_from_slice(&sum.to_be_bytes());
            bytes
        };
        let mut short = hex(ACK_BYTES);
        short[12] = 4 << 4;
        assert_eq!(parse_tcp(A, B, &sum_fixed(short)), Err(ParseError::BadHeaderLength));
        let mut long = hex(ACK_BYTES);
        long[12] = 15 << 4;
        assert_eq!(parse_tcp(A, B, &sum_fixed(long)), Err(ParseError::BadHeaderLength));
        // options: NOP, a window scale option (kind 3, length 3) that is skipped, then the MSS; and the end of the list
        let mut with = hex(ACK_BYTES);
        with.splice(20..20, [1, 3, 3, 7, 2, 4, 0x05, 0xB4, 0, 0, 0, 0]);
        with[12] = ((20 + 12) / 4) << 4;
        let with = sum_fixed(with);
        assert_eq!(parse_tcp(A, B, &with).unwrap().mss, Some(1460));
        // an option that says it is 1 byte long or 0 (it would never move on), one longer than the header, an MSS of length 3
        for options in [[2u8, 1, 0, 0], [2, 8, 0, 0], [2, 3, 5, 0], [3, 0, 0, 0]] {
            let mut bad = hex(ACK_BYTES);
            bad.splice(20..20, options);
            bad[12] = (24 / 4) << 4;
            let bad = sum_fixed(bad);
            assert_eq!(parse_tcp(A, B, &bad), Err(ParseError::BadOption), "options {options:?}");
        }
    }

    #[test_case]
    fn sequence_numbers_compare_across_the_wrap_at_two_to_the_32() {
        assert!(before(1, 2));
        assert!(!before(2, 1));
        assert!(!before(5, 5));
        assert!(before(0xFFFF_FFF0, 5), "5 is 21 numbers after 0xFFFFFFF0");
        assert!(after(5, 0xFFFF_FFF0));
        assert!(before(0x7FFF_FFFF, 0xFFFF_FFFE));
        assert!(
            after(0x8000_0001, 1),
            "more than half the range apart: the other way round"
        );
    }

    #[test_case]
    fn the_timeout_follows_rfc_6298() {
        let mut tcb = Tcb::new((A, 1), (B, 2), 0, State::Established);
        assert_eq!(tcb.rto, 1000, "before any measurement: one second (2.1)");
        tcb.measured(2000); // first: srtt = R, rttvar = R/2, rto = srtt + 4 * rttvar
        assert_eq!((tcb.srtt, tcb.rttvar, tcb.rto), (Some(2000), 1000, 6000));
        tcb.measured(3000); // rttvar = 3/4 * 1000 + 1/4 * |2000 - 3000| = 1000, srtt = 7/8 * 2000 + 1/8 * 3000 = 2125
        assert_eq!((tcb.srtt, tcb.rttvar, tcb.rto), (Some(2125), 1000, 6125));
        let mut quick = Tcb::new((A, 1), (B, 2), 0, State::Established);
        quick.measured(20); // 20 + 4 * 10 = 60 ms: rounded up to a second (2.4)
        assert_eq!(quick.rto, 1000);
        let mut slow = Tcb::new((A, 1), (B, 2), 0, State::Established);
        slow.measured(100_000);
        assert_eq!(slow.rto, 60_000, "and at most a minute");
    }

    // ---- two tables with a wire between them ----

    /// What went over the wire, in a form that can be compared.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Line {
        /// `>` from A to B, `<` from B to A
        dir: char,
        flags: u8,
        seq: u32,
        ack: u32,
        window: u16,
        len: usize,
    }

    /// Two machines, A (10.0.2.15) and B (10.0.2.100), each with a table; `deliver` carries what one sends to the other until
    /// nothing moves. `lose` decides which segments the wire loses.
    struct Pair {
        a: TcpTable,
        b: TcpTable,
        now: u64,
        log: Vec<Line>,
        lose: Box<dyn FnMut(&Line) -> bool>,
        /// Chapter 36: `(n, byte, mask)`: the n-th segment that goes out (counted from 0, both directions) arrives with `mask` xor-ed into its byte `byte`.
        damage: Option<(usize, usize, u8)>,
        /// Whether the damage was done: a byte beyond the end of the segment damages nothing.
        damage_hit: bool,
    }

    impl Pair {
        fn new() -> Pair {
            Pair::with_iss(1000, 5000)
        }

        fn with_iss(a: u32, b: u32) -> Pair {
            Pair {
                a: TcpTable::with_iss(a),
                b: TcpTable::with_iss(b),
                now: 0,
                log: Vec::new(),
                lose: Box::new(|_| false),
                damage: None,
                damage_hit: false,
            }
        }

        fn line(dir: char, out: &Outgoing) -> Line {
            let seg =
                parse_tcp(out.source, out.destination, &out.segment).expect("every segment that goes out is good");
            Line {
                dir,
                flags: seg.flags,
                seq: seg.seq,
                ack: seg.ack,
                window: seg.window,
                len: seg.data.len(),
            }
        }

        /// Carries segments from one table to the other until both are quiet.
        fn deliver(&mut self) {
            for _ in 0..10_000 {
                let from_a = self.a.take_out();
                let from_b = self.b.take_out();
                if from_a.is_empty() && from_b.is_empty() {
                    return;
                }
                for out in from_a {
                    let line = Pair::line('>', &out);
                    let lost = (self.lose)(&line);
                    let segment = self.damaged(&out.segment);
                    self.log.push(line);
                    if !lost {
                        self.b.input(out.source, out.destination, &segment, self.now);
                    }
                }
                for out in from_b {
                    let line = Pair::line('<', &out);
                    let lost = (self.lose)(&line);
                    let segment = self.damaged(&out.segment);
                    self.log.push(line);
                    if !lost {
                        self.a.input(out.source, out.destination, &segment, self.now);
                    }
                }
            }
            panic!("the two sides never fall silent");
        }

        /// The bytes of the segment that is being carried now - damaged, if it is the one `damage` names. (`log` has one line per
        /// segment sent, so its length *before* the push is the number of this one.)
        fn damaged(&mut self, segment: &[u8]) -> Vec<u8> {
            let mut bytes = segment.to_vec();
            if let Some((n, at, mask)) = self.damage {
                if n == self.log.len() && at < bytes.len() {
                    bytes[at] ^= mask;
                    self.damage_hit = true;
                }
            }
            bytes
        }

        /// Time is `now`: the timers are looked at, and what that sends is carried.
        fn at(&mut self, now: u64) {
            self.now = now;
            self.a.tick(now);
            self.b.tick(now);
            self.deliver();
        }

        /// B listens on `port`; A connects to it. Returns the socket of A, the listener and the accepted one of B.
        fn connected(&mut self, port: u16) -> (u32, u32, u32) {
            let listener = self.b.open().unwrap();
            self.b.bind(listener, port).unwrap();
            self.b.listen(listener, 4).unwrap();
            let client = self.a.open().unwrap();
            self.a.connect(client, A, (B, port), self.now).unwrap();
            self.deliver();
            assert_eq!(self.a.established(client), Ok(true));
            let server = self
                .b
                .accept(listener)
                .unwrap()
                .expect("the connection waits for accept");
            (client, listener, server)
        }

        fn log_text(&self) -> Vec<(char, u8)> {
            self.log.iter().map(|line| (line.dir, line.flags)).collect()
        }
    }

    fn read_all(table: &mut TcpTable, id: u32) -> Vec<u8> {
        let mut all = Vec::new();
        let mut buffer = [0u8; 4096];
        while let Ok(Some(count)) = table.read(id, &mut buffer) {
            if count == 0 {
                break;
            }
            all.extend_from_slice(&buffer[..count]);
        }
        all
    }

    #[test_case]
    fn the_handshake_is_syn_then_syn_ack_then_ack_with_the_numbers_of_the_rfc() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        assert_eq!(
            pair.log,
            vec![
                Line {
                    dir: '>',
                    flags: SYN,
                    seq: 1000,
                    ack: 0,
                    window: 16384,
                    len: 0
                },
                Line {
                    dir: '<',
                    flags: SYN | ACK,
                    seq: 5000,
                    ack: 1001,
                    window: 16384,
                    len: 0
                },
                Line {
                    dir: '>',
                    flags: ACK,
                    seq: 1001,
                    ack: 5001,
                    window: 16384,
                    len: 0
                },
            ]
        );
        assert_eq!(
            (pair.a.state(client), pair.b.state(server)),
            (Some(State::Established), Some(State::Established))
        );
        assert_eq!(pair.a.peer(client), Some((B, 7)));
        assert_eq!(
            pair.b.peer(server),
            Some((A, FIRST_EPHEMERAL)),
            "A took the first port of the range"
        );
    }

    #[test_case]
    fn data_goes_both_ways_and_each_segment_is_acknowledged_with_the_next_number_expected() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        pair.log.clear();
        assert_eq!(pair.a.write(client, b"hello", 0), Ok(5));
        pair.deliver();
        assert_eq!(read_all(&mut pair.b, server), b"hello");
        assert_eq!(pair.b.write(server, b"HELLO WORLD", 0), Ok(11));
        pair.deliver();
        assert_eq!(read_all(&mut pair.a, client), b"HELLO WORLD");
        // (the window of an ACK is the room that is left: 5 bytes that B has not read yet, 11 that A has not read yet)
        assert_eq!(
            pair.log,
            vec![
                Line {
                    dir: '>',
                    flags: PSH | ACK,
                    seq: 1001,
                    ack: 5001,
                    window: 16384,
                    len: 5
                },
                Line {
                    dir: '<',
                    flags: ACK,
                    seq: 5001,
                    ack: 1006,
                    window: 16379,
                    len: 0
                },
                Line {
                    dir: '<',
                    flags: PSH | ACK,
                    seq: 5001,
                    ack: 1006,
                    window: 16384,
                    len: 11
                },
                Line {
                    dir: '>',
                    flags: ACK,
                    seq: 1006,
                    ack: 5012,
                    window: 16373,
                    len: 0
                },
            ]
        );
        assert_eq!(pair.a.write(client, b"", 0), Ok(0), "nothing to write is nothing");
    }

    #[test_case]
    fn a_hundred_thousand_bytes_arrive_whole_in_order_and_in_segments_of_at_most_1460() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
        let (mut sent, mut got) = (0, Vec::new());
        for _ in 0..1000 {
            if sent < data.len() {
                let end = (sent + 5000).min(data.len());
                sent += pair.a.write(client, &data[sent..end], 0).unwrap();
            }
            pair.deliver();
            got.extend(read_all(&mut pair.b, server));
            pair.deliver();
            if got.len() == data.len() {
                break;
            }
        }
        assert_eq!(got.len(), data.len());
        assert!(got == data, "the bytes are the same ones");
        assert!(
            pair.log.iter().all(|line| line.len <= MSS),
            "no segment is longer than the maximum"
        );
        assert!(pair.log.iter().any(|line| line.len == MSS), "full segments were used");
        assert_eq!(pair.a.live() + pair.b.live(), 2);
        let Some(Some(Entry {
            kind: Kind::Conn(tcb), ..
        })) = pair.a.entries.first()
        else {
            panic!()
        };
        assert_eq!(tcb.retransmissions, 0, "nothing was lost, nothing was sent twice");
    }

    #[test_case]
    fn sequence_numbers_that_wrap_around_make_no_difference() {
        let mut pair = Pair::with_iss(0xFFFF_FFF0, 0xFFFF_FF00);
        let (client, _, server) = pair.connected(7);
        let data: Vec<u8> = (0..3000u32).map(|i| i as u8).collect();
        assert_eq!(pair.a.write(client, &data, 0), Ok(3000));
        pair.deliver();
        assert_eq!(read_all(&mut pair.b, server), data);
        assert!(
            pair.log
                .iter()
                .any(|line| line.dir == '>' && line.len > 0 && line.seq.checked_add(line.len as u32).is_none()),
            "the numbers went past 0xFFFFFFFF"
        );
        pair.a.shutdown_write(client, 0).unwrap();
        pair.deliver();
        assert_eq!(
            pair.b.read(server, &mut [0; 8]),
            Ok(Some(0)),
            "and the FIN came after the data"
        );
    }

    #[test_case]
    fn a_receiver_that_does_not_read_stops_the_sender_at_exactly_the_two_buffers() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        let data = vec![0x55u8; 40_000];
        let mut written = 0;
        for _ in 0..20 {
            written += pair.a.write(client, &data[written..], 0).unwrap();
            pair.deliver();
        }
        // B's buffer is full (16384 bytes, and its window is 0), A's send buffer is full (16384): nothing more is taken
        assert_eq!(written, RECEIVE_BUFFER + SEND_BUFFER);
        assert_eq!(pair.a.write(client, b"x", 0), Ok(0));
        assert_eq!(
            pair.log.iter().rev().find(|line| line.dir == '<').unwrap().window,
            0,
            "B said: no room"
        );
        // B reads everything: the window opens, and B tells A at once (nothing else would) - the rest goes
        assert_eq!(read_all(&mut pair.b, server).len(), RECEIVE_BUFFER);
        pair.deliver();
        assert_eq!(read_all(&mut pair.b, server).len(), SEND_BUFFER);
        assert_eq!(pair.a.write(client, b"x", 0), Ok(1), "A has room again");
    }

    #[test_case]
    fn when_the_message_that_opens_the_window_is_lost_a_probe_asks_for_it() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        let data = vec![1u8; 40_000];
        let mut written = 0;
        for _ in 0..20 {
            written += pair.a.write(client, &data[written..], 0).unwrap();
            pair.deliver();
        }
        pair.log.clear();
        // B reads, and the ACK that says "there is room" is lost
        pair.lose = Box::new(|line| line.dir == '<');
        assert_eq!(read_all(&mut pair.b, server).len(), RECEIVE_BUFFER);
        pair.deliver();
        assert!(
            pair.log.iter().all(|line| line.dir == '<'),
            "only the lost ACK was sent"
        );
        pair.lose = Box::new(|_| false);
        pair.log.clear();
        // A has nothing on the way and 16384 bytes to send into a window it believes to be 0: after its timeout it asks
        pair.at(999);
        assert!(pair.log.is_empty(), "not before the timeout");
        pair.at(1000);
        // the probe has the number *before* the next one to send (1001 + 16384 bytes were sent, so 17384): "old", so that B must answer
        assert_eq!(
            pair.log[0],
            Line {
                dir: '>',
                flags: ACK,
                seq: 1001 + 16384 - 1,
                ack: 5001,
                window: 16384,
                len: 0
            }
        );
        assert!(pair.log.len() > 2, "the answer opened the window and the data went");
        assert_eq!(read_all(&mut pair.b, server).len(), SEND_BUFFER);
    }

    fn tcb(table: &TcpTable, id: u32) -> &Tcb {
        match &table.entries[id as usize].as_ref().unwrap().kind {
            Kind::Conn(tcb) => tcb,
            _ => panic!("not a connection"),
        }
    }

    /// A segment from B to A, made by hand, into A's table - from the port 7 B listens on, to A's first port.
    fn inject_to_a(pair: &mut Pair, seq: u32, ack: u32, flags: u8, data: &[u8]) {
        let bytes = tcp_segment(B, A, &seg(7, FIRST_EPHEMERAL, seq, ack, flags, 16384, data));
        pair.a.input(B, A, &bytes, pair.now);
    }

    /// The same the other way: from A to B's port 7.
    fn inject_to_b(pair: &mut Pair, seq: u32, ack: u32, flags: u8, data: &[u8]) {
        let bytes = tcp_segment(A, B, &seg(FIRST_EPHEMERAL, 7, seq, ack, flags, 16384, data));
        pair.b.input(A, B, &bytes, pair.now);
    }

    #[test_case]
    fn a_lost_segment_is_sent_again_after_a_second_and_the_wait_doubles() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        pair.log.clear();
        let mut losses = 2; // the first try and the first retry
        pair.lose = Box::new(move |line| {
            let lose = line.dir == '>' && line.len > 0 && losses > 0;
            if lose {
                losses -= 1;
            }
            lose
        });
        assert_eq!(pair.a.write(client, b"data", 0), Ok(4));
        pair.deliver();
        pair.at(999);
        assert_eq!(pair.log.len(), 1, "only the first try went out: 999 ms is not a second");
        pair.at(1000);
        assert_eq!(pair.log.len(), 2, "after a second: sent again (and lost again)");
        assert_eq!(tcb(&pair.a, client).rto, 2000, "the wait is doubled");
        pair.at(2999);
        assert_eq!(pair.log.len(), 2);
        pair.at(3000);
        assert_eq!(
            pair.log[2],
            Line {
                dir: '>',
                flags: ACK,
                seq: 1001,
                ack: 5001,
                window: 16384,
                len: 4
            }
        );
        assert_eq!(read_all(&mut pair.b, server), b"data", "the third try came, once");
        assert_eq!(tcb(&pair.a, client).retransmissions, 2);
        assert_eq!(
            tcb(&pair.a, client).rto,
            4000 / 2 * 2 / 2 * 2 - 2000 + 2000,
            "the doubled wait stays until a new measurement"
        );
        // a new segment that goes through at once is measured: the wait is back to a second (a retransmitted one says nothing - Karn)
        assert_eq!(pair.a.write(client, b"more", 3000), Ok(4));
        pair.deliver();
        assert_eq!(tcb(&pair.a, client).rto, 1000);
    }

    #[test_case]
    fn the_connection_is_given_up_after_six_tries_and_123_seconds() {
        let mut pair = Pair::new();
        let (client, _, _) = pair.connected(7);
        pair.lose = Box::new(|_| true); // the wire is dead from now on
        assert_eq!(pair.a.write(client, b"anybody there?", 0), Ok(14));
        pair.deliver();
        // the tries come after 1, 2, 4, 8, 16, 32 seconds (these are the times: 1, 3, 7, 15, 31, 63) - then 60 more until it is given up
        for (n, time) in [1000u64, 3000, 7000, 15_000, 31_000, 63_000].into_iter().enumerate() {
            pair.at(time - 1);
            assert_eq!(
                tcb(&pair.a, client).retransmissions,
                n as u64,
                "not yet at {} ms",
                time - 1
            );
            pair.at(time);
            assert_eq!(tcb(&pair.a, client).retransmissions, n as u64 + 1, "at {time} ms");
            assert_eq!(pair.a.state(client), Some(State::Established));
        }
        assert_eq!(tcb(&pair.a, client).rto, 60_000, "64 seconds, but a minute is the most");
        pair.at(122_999);
        assert_eq!(pair.a.state(client), Some(State::Established));
        pair.at(123_000);
        assert_eq!(pair.a.state(client), Some(State::Closed));
        assert_eq!(tcb(&pair.a, client).retransmissions, 6);
        assert_eq!(pair.a.read(client, &mut [0; 8]), Err(TcpError::TimedOut));
        assert_eq!(pair.a.write(client, b"x", 123_000), Err(TcpError::TimedOut));
    }

    #[test_case]
    fn a_lost_syn_or_a_lost_syn_ack_is_sent_again() {
        // the SYN is lost
        let mut pair = Pair::new();
        let mut once = true;
        pair.lose = Box::new(move |line| core::mem::take(&mut once) && line.dir == '>' && line.flags == SYN);
        let listener = pair.b.open().unwrap();
        pair.b.bind(listener, 7).unwrap();
        pair.b.listen(listener, 4).unwrap();
        let client = pair.a.open().unwrap();
        pair.a.connect(client, A, (B, 7), 0).unwrap();
        pair.deliver();
        assert_eq!(pair.a.established(client), Ok(false));
        pair.at(1000);
        assert_eq!(pair.a.established(client), Ok(true));
        assert_eq!(pair.log_text(), [('>', SYN), ('>', SYN), ('<', SYN | ACK), ('>', ACK)]);
        // the SYN+ACK is lost: the SYN comes again, and B answers it at once - it is in SYN-RECEIVED and knows that SYN
        let mut pair = Pair::new();
        let mut once = true;
        pair.lose = Box::new(move |line| line.dir == '<' && core::mem::take(&mut once));
        let listener = pair.b.open().unwrap();
        pair.b.bind(listener, 7).unwrap();
        pair.b.listen(listener, 4).unwrap();
        let client = pair.a.open().unwrap();
        pair.a.connect(client, A, (B, 7), 0).unwrap();
        pair.deliver();
        assert_eq!(pair.a.established(client), Ok(false));
        assert_eq!(pair.log_text(), [('>', SYN), ('<', SYN | ACK)]);
        pair.at(1000);
        assert_eq!(pair.a.established(client), Ok(true));
        // both timers end at 1000: A sends its SYN again, B its SYN+ACK again; A answers B's SYN+ACK with an ACK; and B answers the
        // repeated SYN with a SYN+ACK at once (it is in SYN-RECEIVED and knows that SYN) - which A, established, answers with an ACK
        assert_eq!(
            pair.log_text(),
            [
                ('>', SYN),
                ('<', SYN | ACK),
                ('>', SYN),
                ('<', SYN | ACK),
                ('>', ACK),
                ('<', SYN | ACK),
                ('>', ACK)
            ]
        );
        assert!(pair.b.accept(listener).unwrap().is_some());
    }

    #[test_case]
    fn a_connect_to_a_port_nobody_listens_on_is_refused_with_a_rst() {
        let mut pair = Pair::new();
        let client = pair.a.open().unwrap();
        pair.a.connect(client, A, (B, 9), 0).unwrap();
        pair.deliver();
        assert_eq!(
            pair.log,
            vec![
                Line {
                    dir: '>',
                    flags: SYN,
                    seq: 1000,
                    ack: 0,
                    window: 16384,
                    len: 0
                },
                Line {
                    dir: '<',
                    flags: RST | ACK,
                    seq: 0,
                    ack: 1001,
                    window: 0,
                    len: 0
                },
            ]
        );
        assert_eq!(pair.a.established(client), Err(TcpError::Refused));
        assert_eq!(pair.a.state(client), Some(State::Closed));
        assert_eq!(pair.b.resets_sent, 1);
        assert_eq!(pair.a.write(client, b"x", 0), Err(TcpError::Refused));
    }

    #[test_case]
    fn a_segment_for_nobody_gets_the_rst_the_rfc_asks_for_and_a_rst_gets_nothing() {
        let mut table = TcpTable::with_iss(1);
        table.input(A, B, &hex(SYN_BYTES), 0);
        let out = table.take_out();
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].source, out[0].destination), (B, A));
        assert_eq!(
            out[0].segment,
            hex(RST_BYTES),
            "no ACK flag in the SYN: RST+ACK, number 0, acknowledging seq + 1"
        );
        // a segment that has an ACK: the RST has the acknowledgement number as its own number, and no ACK
        table.input(A, B, &hex(ACK_BYTES), 0);
        let out = table.take_out();
        let reset = parse_tcp(B, A, &out[0].segment).unwrap();
        assert_eq!((reset.flags, reset.seq, reset.ack), (RST, 5001, 0));
        // data in a segment counts: the acknowledgement is after all of it
        let no_ack = tcp_segment(A, B, &seg(49152, 7, 1001, 0, PSH, 16384, b"hello"));
        table.input(A, B, &no_ack, 0);
        let reset = parse_tcp(B, A, &table.take_out()[0].segment).map(|s| (s.flags, s.seq, s.ack));
        assert_eq!(reset, Ok((RST | ACK, 0, 1006)));
        // a RST is never answered; a segment with a wrong checksum is thrown away
        table.input(A, B, &tcp_segment(A, B, &seg(49152, 7, 5, 0, RST, 0, &[])), 0);
        let mut bad = hex(HELLO_BYTES);
        bad[21] ^= 4;
        table.input(A, B, &bad, 0);
        assert!(table.take_out().is_empty());
        assert_eq!((table.resets_sent, table.dropped), (3, 1));
    }

    #[test_case]
    fn closing_goes_through_fin_wait_close_wait_last_ack_and_time_wait() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        pair.log.clear();
        pair.a.shutdown_write(client, 0).unwrap();
        pair.deliver();
        assert_eq!(
            (pair.a.state(client), pair.b.state(server)),
            (Some(State::FinWait2), Some(State::CloseWait))
        );
        // B sees the end of the stream - and can still talk
        assert_eq!(pair.b.read(server, &mut [0; 8]), Ok(Some(0)));
        assert_eq!(pair.b.read(server, &mut [0; 8]), Ok(Some(0)), "and again");
        assert_eq!(pair.b.write(server, b"bye", 0), Ok(3));
        pair.deliver();
        assert_eq!(read_all(&mut pair.a, client), b"bye", "A closed its side, not its ears");
        assert_eq!(
            pair.a.write(client, b"x", 0),
            Err(TcpError::BrokenPipe),
            "but cannot write any more"
        );
        pair.b.shutdown_write(server, 0).unwrap();
        pair.deliver();
        assert_eq!(
            (pair.a.state(client), pair.b.state(server)),
            (Some(State::TimeWait), Some(State::Closed))
        );
        assert_eq!(
            pair.log,
            vec![
                Line {
                    dir: '>',
                    flags: FIN | ACK,
                    seq: 1001,
                    ack: 5001,
                    window: 16384,
                    len: 0
                },
                Line {
                    dir: '<',
                    flags: ACK,
                    seq: 5001,
                    ack: 1002,
                    window: 16384,
                    len: 0
                },
                Line {
                    dir: '<',
                    flags: PSH | ACK,
                    seq: 5001,
                    ack: 1002,
                    window: 16384,
                    len: 3
                },
                Line {
                    dir: '>',
                    flags: ACK,
                    seq: 1002,
                    ack: 5004,
                    window: 16381,
                    len: 0
                },
                Line {
                    dir: '<',
                    flags: FIN | ACK,
                    seq: 5004,
                    ack: 1002,
                    window: 16384,
                    len: 0
                },
                Line {
                    dir: '>',
                    flags: ACK,
                    seq: 1002,
                    ack: 5005,
                    window: 16384,
                    len: 0
                },
            ]
        );
        pair.at(999);
        assert_eq!(pair.a.state(client), Some(State::TimeWait), "TIME-WAIT lasts");
        pair.at(1000);
        assert_eq!(pair.a.state(client), Some(State::Closed), "its second is over");
    }

    #[test_case]
    fn a_fin_that_comes_again_in_time_wait_is_answered_and_the_wait_starts_over() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        pair.a.shutdown_write(client, 0).unwrap();
        pair.b.shutdown_write(server, 0).unwrap();
        pair.deliver();
        // both closed at the same moment: both sent a FIN before they saw the other one - CLOSING, then TIME-WAIT on both sides
        assert_eq!(
            (pair.a.state(client), pair.b.state(server)),
            (Some(State::TimeWait), Some(State::TimeWait))
        );
        pair.log.clear();
        // B's FIN comes once more (the ACK of it was "lost"): A answers with an ACK, and still is where it was
        pair.now = 500;
        inject_to_a(&mut pair, 5001, 1002, FIN | ACK, &[]);
        pair.deliver();
        assert_eq!(pair.log_text(), [('>', ACK)]);
        assert_eq!(pair.a.state(client), Some(State::TimeWait));
    }

    #[test_case]
    fn a_connection_opened_from_both_ends_at_once_works() {
        let mut pair = Pair::new();
        let a = pair.a.open().unwrap();
        pair.a.bind(a, 5000).unwrap();
        let b = pair.b.open().unwrap();
        pair.b.bind(b, 6000).unwrap();
        pair.a.connect(a, A, (B, 6000), 0).unwrap();
        pair.b.connect(b, B, (A, 5000), 0).unwrap();
        pair.deliver();
        assert_eq!(
            (pair.a.state(a), pair.b.state(b)),
            (Some(State::Established), Some(State::Established))
        );
        // (RFC 9293 figure 7: SYN and SYN, then SYN+ACK and SYN+ACK)
        assert_eq!(
            pair.log_text(),
            [
                ('>', SYN),
                ('<', SYN),
                ('>', SYN | ACK),
                ('<', SYN | ACK),
                ('>', ACK),
                ('<', ACK)
            ]
        );
        assert_eq!(pair.a.write(a, b"x", 0), Ok(1));
        pair.deliver();
        assert_eq!(read_all(&mut pair.b, b), b"x");
    }

    #[test_case]
    fn a_rst_ends_a_connection_only_when_its_number_is_exactly_the_one_expected() {
        let mut pair = Pair::new();
        let (client, listener, _) = pair.connected(7);
        pair.log.clear();
        // inside the window, but not the next number: it could be forged - a "challenge" ACK, and the connection goes on (RFC 5961)
        inject_to_a(&mut pair, 5001 + 10, 1001, RST, &[]);
        pair.deliver();
        assert_eq!(pair.log_text(), [('>', ACK)]);
        assert_eq!(pair.a.state(client), Some(State::Established));
        // far outside the window: thrown away
        inject_to_a(&mut pair, 5001 + 100_000, 1001, RST, &[]);
        pair.deliver();
        assert_eq!(pair.log.len(), 1, "nothing more was sent: it was thrown away");
        // exactly the next number: the connection is reset
        inject_to_a(&mut pair, 5001, 1001, RST, &[]);
        assert_eq!(pair.a.state(client), Some(State::Closed));
        assert_eq!(pair.a.read(client, &mut [0; 8]), Err(TcpError::Reset));
        assert_eq!(pair.a.write(client, b"x", 0), Err(TcpError::Reset));
        // a SYN in an open connection is "challenged" as well; it does not restart anything
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        pair.log.clear();
        inject_to_b(&mut pair, 1001, 0, SYN, &[]);
        pair.deliver();
        assert_eq!(pair.log_text(), [('<', ACK)]);
        assert_eq!(pair.b.state(server), Some(State::Established));
        let _ = (client, listener);
    }

    #[test_case]
    fn closing_a_listener_sends_a_rst_to_the_connections_that_were_not_accepted() {
        let mut pair = Pair::new();
        let listener = pair.b.open().unwrap();
        pair.b.bind(listener, 7).unwrap();
        pair.b.listen(listener, 4).unwrap();
        let client = pair.a.open().unwrap();
        pair.a.connect(client, A, (B, 7), 0).unwrap();
        pair.deliver();
        assert_eq!(
            pair.a.established(client),
            Ok(true),
            "the handshake is done; nobody has called accept"
        );
        assert_eq!(pair.b.count(), 2);
        pair.log.clear();
        pair.b.close(listener, 0);
        pair.deliver();
        assert_eq!(pair.log_text(), [('<', RST)]);
        assert_eq!(pair.a.read(client, &mut [0; 8]), Err(TcpError::Reset));
        assert_eq!(pair.b.count(), 0, "the listener and the waiting connection are gone");
    }

    #[test_case]
    fn a_segment_that_comes_early_is_dropped_and_one_that_comes_twice_is_taken_once() {
        let mut pair = Pair::new();
        let (client, _, server) = pair.connected(7);
        pair.log.clear();
        let mut once = true;
        pair.lose = Box::new(move |line| line.dir == '>' && line.len > 0 && core::mem::take(&mut once));
        assert_eq!(pair.a.write(client, b"aaaa", 0), Ok(4));
        assert_eq!(pair.a.write(client, b"bbbb", 0), Ok(4));
        pair.deliver();
        // the second segment (1005..1009) came first: no room for it yet - B says again that it waits for 1001
        assert_eq!(read_all(&mut pair.b, server), b"");
        assert_eq!(
            pair.log[2],
            Line {
                dir: '<',
                flags: ACK,
                seq: 5001,
                ack: 1001,
                window: 16384,
                len: 0
            }
        );
        pair.at(1000);
        assert_eq!(
            read_all(&mut pair.b, server),
            b"aaaabbbb",
            "A sends what is not acknowledged: both pieces in one segment"
        );
        assert_eq!(tcb(&pair.a, client).retransmissions, 1);
        // the same segment once more: it is acknowledged again, and not taken again
        pair.log.clear();
        inject_to_b(&mut pair, 1001, 5001, PSH | ACK, b"aaaa");
        assert_eq!(read_all(&mut pair.b, server), b"");
        // one that starts before what B has and goes beyond: only the new part is kept
        inject_to_b(&mut pair, 1005, 5001, PSH | ACK, b"bbbbcc");
        assert_eq!(read_all(&mut pair.b, server), b"cc");
        let acks: Vec<u32> = pair
            .b
            .take_out()
            .iter()
            .map(|o| parse_tcp(o.source, o.destination, &o.segment).unwrap().ack)
            .collect();
        assert_eq!(acks, [1009, 1011]);
    }

    #[test_case]
    fn a_connection_that_the_program_has_closed_is_finished_by_the_stack_alone() {
        let mut pair = Pair::new();
        let (client, listener, server) = pair.connected(7);
        let data: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        assert_eq!(pair.a.write(client, &data, 0), Ok(5000));
        pair.a.close(client, 0); // the program is gone: its socket is closed with data on the way
        pair.deliver();
        assert_eq!(read_all(&mut pair.b, server), data, "what was written arrived");
        assert_eq!(pair.b.read(server, &mut [0; 8]), Ok(Some(0)), "and then the end");
        assert_eq!(
            pair.a.count(),
            1,
            "the closed socket stays as long as the connection lives"
        );
        pair.b.close(server, 0);
        pair.deliver();
        pair.at(999);
        assert_eq!(pair.a.count(), 1, "A waits in TIME-WAIT");
        pair.at(1000);
        assert_eq!(pair.a.count(), 0, "and goes");
        assert_eq!(pair.b.count(), 1, "B has its listener");
        pair.b.close(listener, 1000);
        assert_eq!(pair.b.count(), 0);
        // a program that ends in the handshake: a RST, not a connection nobody holds
        let mut pair = Pair::new();
        let listener = pair.b.open().unwrap();
        pair.b.bind(listener, 7).unwrap();
        pair.b.listen(listener, 4).unwrap();
        let client = pair.a.open().unwrap();
        pair.a.connect(client, A, (B, 7), 0).unwrap();
        pair.a.close(client, 0);
        assert_eq!(pair.a.count(), 0);
    }

    #[test_case]
    fn a_listener_keeps_as_many_connections_as_it_was_told_and_drops_the_syn_of_the_next() {
        let mut pair = Pair::new();
        let listener = pair.b.open().unwrap();
        pair.b.bind(listener, 7).unwrap();
        pair.b.listen(listener, 2).unwrap();
        let clients: Vec<u32> = (0..3).map(|_| pair.a.open().unwrap()).collect();
        for &client in &clients {
            pair.a.connect(client, A, (B, 7), 0).unwrap();
            pair.deliver();
        }
        assert_eq!(pair.a.established(clients[0]), Ok(true));
        assert_eq!(pair.a.established(clients[1]), Ok(true));
        assert_eq!(
            pair.a.established(clients[2]),
            Ok(false),
            "the third SYN was thrown away: no answer, no RST"
        );
        assert_eq!(pair.b.resets_sent, 0);
        // one is taken: there is room, and the SYN that is sent again gets in
        assert!(pair.b.accept(listener).unwrap().is_some());
        pair.at(1000);
        assert_eq!(pair.a.established(clients[2]), Ok(true));
        assert!(pair.b.accept(listener).unwrap().is_some());
        assert!(pair.b.accept(listener).unwrap().is_some());
        assert_eq!(pair.b.accept(listener), Ok(None), "nothing waits now");
    }

    #[test_case]
    fn the_calls_on_a_socket_fail_when_the_socket_is_in_the_wrong_state() {
        let mut table = TcpTable::new();
        let a = table.open().unwrap();
        let b = table.open().unwrap();
        assert_eq!(table.read(a, &mut [0; 4]), Err(TcpError::NotConnected));
        assert_eq!(table.write(a, b"x", 0), Err(TcpError::NotConnected));
        assert_eq!(table.shutdown_write(a, 0), Err(TcpError::NotConnected));
        assert_eq!(table.accept(a), Err(TcpError::InvalidState), "not a listener");
        assert_eq!(table.listen(a, 4), Err(TcpError::InvalidState), "no port yet");
        assert_eq!(table.bind(a, 0), Ok(FIRST_EPHEMERAL), "port 0: the first of the range");
        assert_eq!(table.bind(a, 80), Err(TcpError::AlreadyBound));
        assert_eq!(table.bind(b, FIRST_EPHEMERAL), Err(TcpError::InUse));
        assert_eq!(table.bind(b, 0), Ok(FIRST_EPHEMERAL + 1), "and the next");
        assert_eq!(table.listen(a, 100), Ok(()));
        assert_eq!(
            table.connect(a, A, (B, 7), 0),
            Err(TcpError::InvalidState),
            "a listener does not connect"
        );
        assert_eq!(table.bind(a, 5), Err(TcpError::InvalidState));
        assert_eq!(table.connect(b, A, (B, 0), 0), Err(TcpError::BadPort));
        assert_eq!(table.connect(b, A, (B, 7), 0), Ok(()));
        assert_eq!(table.connect(b, A, (B, 7), 0), Err(TcpError::IsConnected));
        assert_eq!(table.read(99, &mut [0; 4]), Err(TcpError::BadSocket));
        table.close(a, 0);
        assert_eq!(table.accept(a), Err(TcpError::BadSocket), "closed");
        // the number of sockets is limited, and a closed one makes room
        let mut table = TcpTable::new();
        let all: Vec<u32> = (0..MAX_SOCKETS).map(|_| table.open().unwrap()).collect();
        assert_eq!(table.open(), Err(TcpError::TooManySockets));
        table.close(all[5], 0);
        assert_eq!(table.open(), Ok(5));
    }

    // ---- chapter 36: a wire that goes wrong in exactly one place

    /// What a whole session came to.
    #[derive(Debug, PartialEq, Eq)]
    struct Session {
        /// What B read of what A wrote, and the other way round.
        at_b: Vec<u8>,
        at_a: Vec<u8>,
        states: (Option<State>, Option<State>),
        /// How many segments went out, retransmissions included.
        segments: usize,
        /// After how many milliseconds both ends were done (None: they never were, within five minutes).
        done_at: Option<u64>,
        /// Whether the damage that was asked for really hit a byte of a segment.
        hit: bool,
    }

    fn up() -> Vec<u8> {
        (0..3000u32).map(|n| (n * 7 + 3) as u8).collect()
    }

    fn down() -> Vec<u8> {
        (0..1200u32).map(|n| (n * 13 + 5) as u8).collect()
    }

    /// A connects to B:7, writes 3000 bytes, B writes 1200 bytes, both close - through a wire that loses the segment number `lose` (counted from
    /// 0 over everything that is sent, in both directions) or damages one byte of one as `damage` says. Time moves in steps of half a second.
    fn session(lose: Option<usize>, damage: Option<(usize, usize, u8)>) -> Session {
        let (up, down) = (up(), down());
        let mut pair = Pair::new();
        let mut number = 0usize;
        pair.lose = Box::new(move |_| {
            number += 1;
            lose == Some(number - 1)
        });
        pair.damage = damage;
        let listener = pair.b.open().unwrap();
        pair.b.bind(listener, 7).unwrap();
        pair.b.listen(listener, 4).unwrap();
        let client = pair.a.open().unwrap();
        pair.a.connect(client, A, (B, 7), 0).unwrap();
        pair.deliver();
        let (mut server, mut sent_up, mut sent_down) = (None, 0, 0);
        let (mut at_b, mut at_a) = (Vec::new(), Vec::new());
        let (mut a_closed, mut b_closed) = (false, false);
        let mut done_at = None;
        for step in 0..600u64 {
            let now = step * 500;
            pair.at(now);
            if server.is_none() {
                server = pair.b.accept(listener).ok().flatten();
            }
            if pair.a.established(client) == Ok(true) && sent_up < up.len() {
                if let Ok(count) = pair.a.write(client, &up[sent_up..], now) {
                    sent_up += count;
                }
            }
            if let Some(server) = server {
                if sent_down < down.len() {
                    if let Ok(count) = pair.b.write(server, &down[sent_down..], now) {
                        sent_down += count;
                    }
                }
                at_b.extend(read_all(&mut pair.b, server));
            }
            at_a.extend(read_all(&mut pair.a, client));
            if sent_up == up.len() && !a_closed {
                a_closed = pair.a.shutdown_write(client, now).is_ok();
            }
            if let Some(server) = server {
                if sent_down == down.len() && at_b.len() == up.len() && !b_closed {
                    b_closed = pair.b.shutdown_write(server, now).is_ok();
                }
            }
            pair.deliver();
            // what came with this last delivery is read before the session is called done
            if let Some(server) = server {
                at_b.extend(read_all(&mut pair.b, server));
            }
            at_a.extend(read_all(&mut pair.a, client));
            let states = (pair.a.state(client), server.and_then(|s| pair.b.state(s)));
            if matches!(states.0, Some(State::TimeWait) | Some(State::Closed)) && states.1 == Some(State::Closed) {
                done_at = Some(now);
                break;
            }
        }
        let states = (pair.a.state(client), server.and_then(|s| pair.b.state(s)));
        Session {
            at_b,
            at_a,
            states,
            segments: pair.log.len(),
            done_at,
            hit: pair.damage_hit,
        }
    }

    #[test_case]
    fn a_clean_session_moves_all_the_bytes_and_closes() {
        let clean = session(None, None);
        assert_eq!(clean.at_b, up());
        assert_eq!(clean.at_a, down());
        assert_eq!(clean.states, (Some(State::TimeWait), Some(State::Closed)));
        assert!(clean.done_at.is_some());
        assert!(clean.segments >= 15, "{} segments", clean.segments);
        crate::println!("{} segments in a clean session", clean.segments);
    }

    #[test_case]
    fn whichever_single_segment_the_wire_loses_the_session_still_moves_all_the_bytes_and_closes() {
        let total = session(None, None).segments;
        for n in 0..total {
            let result = session(Some(n), None);
            assert!(
                result.at_b == up(),
                "segment {} of {} lost: what B got: {} bytes",
                n,
                total,
                result.at_b.len()
            );
            assert!(
                result.at_a == down(),
                "segment {} of {} lost: what A got: {} bytes",
                n,
                total,
                result.at_a.len()
            );
            assert!(
                result.done_at.is_some(),
                "segment {} of {} lost: never done: {:?}",
                n,
                total,
                result.states
            );
        }
    }

    #[test_case]
    fn whichever_byte_of_whichever_segment_the_wire_flips_the_session_still_moves_all_the_bytes_and_closes() {
        let total = session(None, None).segments;
        let (mut runs, mut hits) = (0, 0);
        for n in 0..total {
            // every byte of the first 28 (the header, the option of the SYN), and every 211th after that, up to 1500 (the data)
            let mut positions: Vec<usize> = (0..28).collect();
            positions.extend((28..1500).step_by(211));
            for at in positions {
                for mask in [0x01u8, 0x80] {
                    let result = session(None, Some((n, at, mask)));
                    runs += 1;
                    hits += result.hit as usize;
                    assert!(
                        result.at_b == up(),
                        "segment {} byte {} ^ {:#x}: what B got: {} bytes",
                        n,
                        at,
                        mask,
                        result.at_b.len()
                    );
                    assert!(
                        result.at_a == down(),
                        "segment {} byte {} ^ {:#x}: what A got: {} bytes, {:?}, done {:?}",
                        n,
                        at,
                        mask,
                        result.at_a.len(),
                        result.states,
                        result.done_at
                    );
                    assert!(
                        result.done_at.is_some(),
                        "segment {} byte {} ^ {:#x}: never done: {:?}",
                        n,
                        at,
                        mask,
                        result.states
                    );
                }
            }
        }
        // a byte beyond the end of a short segment (the ACKs have 20 bytes) damages nothing: those runs are clean sessions, and are not counted as damaged
        assert!(hits > 700, "{} of {} runs hit a byte", hits, runs);
        crate::println!("{} sessions, {} of them with a byte of a segment flipped", runs, hits);
    }
}
