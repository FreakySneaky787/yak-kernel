//! DNS (chapter 33): names to addresses - the messages of RFC 1035, as functions on bytes.
//!
//! A person says `example.org`; a packet needs `93.184.216.34`. The *domain name system* is the phone book in between: a program sends
//! a **query** - "what is the address (type A) of this name?" - to a name server (UDP port 53, 512 bytes at most; or TCP port 53 with
//! the length of the message in two bytes in front) and gets a **response** that has the question again and the *resource records*
//! that answer it. A message is 12 bytes of header, then the question(s), then the answers:
//!
//! ```text
//!  id (2)  flags (2)  QDCOUNT (2)  ANCOUNT (2)  NSCOUNT (2)  ARCOUNT (2)      <- the header
//!  name  type (2)  class (2)                                                   <- a question
//!  name  type (2)  class (2)  TTL (4)  RDLENGTH (2)  RDATA                     <- an answer
//! ```
//!
//! A name is a list of *labels* - one length byte (at most 63) and that many characters - ending with a zero byte: `3www7example3org0`.
//! To save room a name may end in a **pointer**: two bytes, the top two bits 11 and 14 bits for the place in the message where the rest of
//! the name is (RFC 1035 4.1.4). A reader that follows pointers has to be careful: a pointer that points to itself, or in a circle,
//! would never end - this one only follows pointers that point *backwards*, to a place before the pointer, so the walk always ends.
//!
//! This file is used by the programs (`dns`, `http`) and - through `#[path]` - by the tests of the kernel, so that the tests check the code
//! the programs run. It uses only `core`: a program of the course has no heap.

/// The longest message over UDP (RFC 1035 2.3.4); a longer answer has the flag TC ("truncated") and is asked again over TCP.
pub const MAX_UDP: usize = 512;
/// The longest name: 255 bytes in the format on the wire (RFC 1035 2.3.4), which is 253 characters in the text form.
pub const MAX_NAME: usize = 255;
pub const TYPE_A: u16 = 1;
pub const TYPE_CNAME: u16 = 5;
pub const TYPE_AAAA: u16 = 28;
pub const CLASS_IN: u16 = 1;

const FLAG_RESPONSE: u16 = 0x8000;
const FLAG_TRUNCATED: u16 = 0x0200;
const FLAG_RECURSION_DESIRED: u16 = 0x0100;
const FLAG_RECURSION_AVAILABLE: u16 = 0x0080;
const RCODE_MASK: u16 = 0x000F;
const HEADER: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsError {
    /// The name has an empty label (`a..b`), a label over 63 characters, a name over 253, or is empty.
    BadName,
    /// The buffer for the message is too small.
    NoRoom,
    /// Shorter than the header, or something runs over the end of the message.
    Truncated,
    /// Not a response (the flag QR is 0), or for another query (the id), or for another question than ours.
    NotOurAnswer,
    /// A pointer that points forwards or to itself, a label of 64 or more (the top bits are 01 or 10), a name that is too long, a chain of
    /// aliases that is too long.
    Malformed,
    /// The server says the name does not exist (RCODE 3).
    NoSuchName,
    /// The server says something else went wrong: the RCODE (1 format error, 2 server failure, 4 not implemented, 5 refused ...).
    ServerError(u8),
    /// The answer did not fit in 512 bytes (flag TC): ask again over TCP.
    TruncatedAnswer,
    /// The answer has no address record (the name exists, but not as an A record - "NODATA").
    NoAddress,
}

/// Makes the query "what is the address (type A) of `name`?" with the recursion-desired flag: the server may ask others on our behalf.
/// Returns the length of the message in `out`.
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

/// `www.example.org` as labels. One trailing dot (the root) is allowed. How many bytes it took.
pub fn write_name(name: &str, out: &mut [u8]) -> Result<usize, DnsError> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.len() > 253 {
        return Err(DnsError::BadName);
    }
    let mut at = 0;
    for label in name.split('.') {
        let length = label.len();
        if length == 0 || length > 63 {
            return Err(DnsError::BadName);
        }
        let place = out.get_mut(at..at + 1 + length).ok_or(DnsError::NoRoom)?;
        place[0] = length as u8;
        place[1..].copy_from_slice(label.as_bytes());
        at += 1 + length;
    }
    *out.get_mut(at).ok_or(DnsError::NoRoom)? = 0;
    Ok(at + 1)
}

/// Where the name that starts at `start` in `message` ends *in the place where it starts* (after the zero byte or after the first pointer),
/// and the name itself, written as text with dots into `text` (its length). Pointers are followed, but only backwards.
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

/// Do two names - the one that was read as text, the one that was asked - say the same? Names are compared without regard to case (RFC 1035 2.3.3).
fn same_name(a: &[u8], b: &str) -> bool {
    let b = b.strip_suffix('.').unwrap_or(b);
    a.eq_ignore_ascii_case(b.as_bytes())
}

/// What a response said about the name that was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub address: [u8; 4],
    /// How long the address may be kept, in seconds.
    pub ttl: u32,
    /// How many CNAME records ("this name is another name") the answer went through.
    pub aliases: usize,
}

/// Reads the response to the query `id`/`name`: checks that it *is* the answer (a response, the same id, the same question), reads the
/// answer records in order - a CNAME makes the name that is looked for the name it points to - and takes the first A record for it.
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

/// What a server does, for the tests and the program `dns local`: a response to `query` that says `address` for the name `known`
/// (compared without regard to case), `NXDOMAIN` for any other name, and the question copied. With `alias` = Some(name) the
/// answer is two records: `alias` is a CNAME for `known`, and `known` has the address - the second record's name is a pointer to the CNAME's data
/// (which is how real servers save room). Returns the length of the response.
pub fn build_response(
    query: &[u8],
    known: &str,
    alias: Option<&str>,
    address: [u8; 4],
    ttl: u32,
    out: &mut [u8],
) -> Result<usize, DnsError> {
    if query.len() < HEADER + 5 {
        return Err(DnsError::Truncated);
    }
    let mut text = [0u8; MAX_NAME];
    let (question_end, length) = read_name(query, HEADER, &mut text)?;
    let question_end = question_end + 4;
    if question_end > query.len() || out.len() < question_end {
        return Err(DnsError::NoRoom);
    }
    let asked = &text[..length];
    let qtype = u16::from_be_bytes([query[question_end - 4], query[question_end - 3]]);
    out[..question_end].copy_from_slice(&query[..question_end]);
    let id_and_flags = FLAG_RESPONSE | FLAG_RECURSION_DESIRED | FLAG_RECURSION_AVAILABLE;
    out[2..4].copy_from_slice(&id_and_flags.to_be_bytes());
    out[4..6].copy_from_slice(&1u16.to_be_bytes());
    out[8..12].fill(0);
    let via_alias = alias.is_some_and(|alias| same_name(asked, alias));
    if !(same_name(asked, known) || via_alias) {
        out[2..4].copy_from_slice(&(id_and_flags | 3).to_be_bytes()); // NXDOMAIN
        out[6..8].fill(0);
        return Ok(question_end);
    }
    let mut at = question_end;
    let mut records = 0u16;
    if via_alias && qtype == TYPE_A {
        // alias CNAME known
        let rdata_length_at = at + 10;
        let pointer = out.get_mut(at..at + 12).ok_or(DnsError::NoRoom)?;
        pointer[0..2].copy_from_slice(&[0xC0, HEADER as u8]); // the name of the question
        pointer[2..4].copy_from_slice(&TYPE_CNAME.to_be_bytes());
        pointer[4..6].copy_from_slice(&CLASS_IN.to_be_bytes());
        pointer[6..10].copy_from_slice(&ttl.to_be_bytes());
        at += 12;
        let name_length = write_name(known, out.get_mut(at..).ok_or(DnsError::NoRoom)?)?;
        out[rdata_length_at..rdata_length_at + 2].copy_from_slice(&(name_length as u16).to_be_bytes());
        let name_at = at;
        at += name_length;
        records += 1;
        // known A address: its name is a pointer to the data of the CNAME
        let record = out.get_mut(at..at + 16).ok_or(DnsError::NoRoom)?;
        record[0..2].copy_from_slice(&[0xC0 | (name_at >> 8) as u8, name_at as u8]);
        record[2..4].copy_from_slice(&TYPE_A.to_be_bytes());
        record[4..6].copy_from_slice(&CLASS_IN.to_be_bytes());
        record[6..10].copy_from_slice(&ttl.to_be_bytes());
        record[10..12].copy_from_slice(&4u16.to_be_bytes());
        record[12..16].copy_from_slice(&address);
        at += 16;
        records += 1;
    } else if qtype == TYPE_A {
        let record = out.get_mut(at..at + 16).ok_or(DnsError::NoRoom)?;
        record[0..2].copy_from_slice(&[0xC0, HEADER as u8]);
        record[2..4].copy_from_slice(&TYPE_A.to_be_bytes());
        record[4..6].copy_from_slice(&CLASS_IN.to_be_bytes());
        record[6..10].copy_from_slice(&ttl.to_be_bytes());
        record[10..12].copy_from_slice(&4u16.to_be_bytes());
        record[12..16].copy_from_slice(&address);
        at += 16;
        records += 1;
    }
    // (any other type for a name that exists: no records - NODATA)
    out[6..8].copy_from_slice(&records.to_be_bytes());
    Ok(at)
}

/// A message over TCP has its length in front, in two bytes (RFC 1035 4.2.2). Writes the length and the message to `out`.
pub fn frame_for_tcp(message: &[u8], out: &mut [u8]) -> Result<usize, DnsError> {
    let place = out.get_mut(..2 + message.len()).ok_or(DnsError::NoRoom)?;
    place[..2].copy_from_slice(&(message.len() as u16).to_be_bytes());
    place[2..].copy_from_slice(message);
    Ok(2 + message.len())
}
