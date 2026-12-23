//! HTTP/1 (chapter 33): a request and the head of a response, as functions on bytes (RFC 9112).
//!
//! HTTP is text on top of a TCP connection. The client sends a **request**: one line with the method, the path and the version, some
//! header lines `Name: value`, an empty line - all lines end with CR LF:
//!
//! ```text
//! GET /index.html HTTP/1.0\r\n
//! Host: example.org\r\n
//! \r\n
//! ```
//!
//! The server answers with a **status line** (`HTTP/1.0 200 OK`), header lines, an empty line and the *body*. The hard part is only to know
//! where the body ends - RFC 9112 section 6.3 has eight rules; this client knows three: a `Content-Length` says how many bytes; a
//! response with neither `Content-Length` nor `Transfer-Encoding` ends when the server closes the connection ("close-delimited"); and
//! `Transfer-Encoding: chunked` - which this client does *not* decode: it asks with HTTP/1.0, and RFC 9112 6.1 says a server must not
//! use a transfer coding for an HTTP/1.0 request; if one does, the program says so and stops.
//!
//! Like `dns.rs` this file uses only `core` and is used by the programs and - through `#[path]` - by the tests of the kernel.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpError {
    /// The buffer for the request is too small.
    NoRoom,
    /// A host or a path with a character that cannot be in a request line (a space, a control character).
    BadTarget,
    /// The head is not complete yet (no empty line so far): read more.
    NeedMore,
    /// The first line is not `HTTP/1.x SSS reason`.
    BadStatusLine,
    /// A header line without a colon, with a space before the colon, or with a name that is empty.
    BadHeader,
    /// A `Content-Length` that is not a number, or two that say different things (RFC 9112 6.3 rule 5: the message cannot be trusted).
    BadContentLength,
}

/// How the end of the body is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// This many bytes, no more (a server that closes sooner has sent an incomplete message: RFC 9112 6.3 rule 6).
    Length(usize),
    /// The server closes the connection when the body is over.
    UntilClose,
    /// `Transfer-Encoding: chunked`: not decoded by this client.
    Chunked,
}

/// What the head of a response says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    /// 0 for HTTP/1.0, 1 for HTTP/1.1.
    pub minor_version: u8,
    /// How many bytes the head has, the empty line included: the body starts here.
    pub head_length: usize,
    pub framing: Framing,
}

/// `GET path HTTP/1.0`, `Host: host`, `Connection: close` (what HTTP/1.0 means anyway; some servers like to be told) and the empty line.
/// `host` is what the user typed - with a port if there is one: the `Host` header says it as it is (RFC 9112 3.2).
pub fn build_get(host: &str, path: &str, out: &mut [u8]) -> Result<usize, HttpError> {
    let bad = |text: &str| text.is_empty() || text.bytes().any(|b| b <= b' ' || b == 0x7F);
    if bad(host) || bad(path) || !path.starts_with('/') {
        return Err(HttpError::BadTarget);
    }
    let mut at = 0;
    for part in [
        "GET ",
        path,
        " HTTP/1.0\r\nHost: ",
        host,
        "\r\nUser-Agent: yak\r\nConnection: close\r\n\r\n",
    ] {
        let place = out.get_mut(at..at + part.len()).ok_or(HttpError::NoRoom)?;
        place.copy_from_slice(part.as_bytes());
        at += part.len();
    }
    Ok(at)
}

/// Where the empty line that ends the head is: the number of bytes up to and including it.
fn find_head_end(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|w| w == b"\r\n\r\n").map(|at| at + 4)
}

/// Reads the head of a response from the bytes that came so far. `NeedMore` until the empty line is there.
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
    // RFC 9110 15: "All valid status codes are within the range of 100 to 599, inclusive", and a client that gets another "SHOULD process the
    // response as if it had a 5xx". This client refuses it instead - a status the protocol does not have is a broken server, and nothing
    // that follows can be trusted (chapter 36: found by damaging a head byte by byte; `000` was accepted before).
    if !(100..=599).contains(&status) {
        return Err(HttpError::BadStatusLine);
    }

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

fn trim(mut bytes: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = bytes {
        bytes = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = bytes {
        bytes = rest;
    }
    bytes
}

/// A number of digits only (no sign, no space, not empty, not larger than 2^31).
fn parse_number(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() || bytes.len() > 10 {
        return None;
    }
    let mut value: usize = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + usize::from(b - b'0');
    }
    (value <= i32::MAX as usize).then_some(value)
}
