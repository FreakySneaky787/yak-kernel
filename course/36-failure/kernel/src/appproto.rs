//! Tests of the protocols of the programs (chapter 33): DNS and HTTP.
//!
//! The code of these two protocols is not in the kernel - it is in the user library (`user/src/dns.rs`, `user/src/http.rs`), because
//! name lookup and web clients are things a *program* does. The tests here compile the very same files into the test kernel (`#[path]`) and
//! check them against byte strings made by other implementations (Python), and then run the real programs `dns` and `http` against real
//! servers: QEMU's DHCP and DNS, and two host scripts (`servers/`) behind `guestfwd`.

#[path = "../../user/src/dns.rs"]
mod dns;
#[path = "../../user/src/http.rs"]
mod http;

use crate::user::OUTPUT;
use crate::{net, pmm, process, task, time};
use alloc::string::String;
use alloc::vec::Vec;
use dns::{Answer, DnsError, TYPE_A, TYPE_AAAA};
use http::{Framing, Head, HttpError};

/// The messages that `testdata/dns-vectors.py` made, by name.
const DNS_VECTORS: &str = include_str!("../testdata/dns-vectors.txt");

fn vector(name: &str) -> Vec<u8> {
    let line = DNS_VECTORS
        .lines()
        .find(|line| line.split(' ').next() == Some(name))
        .unwrap_or_else(|| panic!("no vector {}", name));
    let hex = line.split(' ').nth(1).unwrap();
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn parse(name: &str, id: u16, asked: &str) -> Result<Answer, DnsError> {
    dns::parse_response(&vector(name), id, asked)
}

#[test_case]
fn a_query_has_the_bytes_of_rfc_1035() {
    let mut out = [0u8; 512];
    let length = dns::build_query(0x1234, "example.org", TYPE_A, &mut out).unwrap();
    assert!(out[..length] == vector("query_example")[..], "{:02x?}", &out[..length]);
    assert_eq!(
        length, 29,
        "12 bytes of header, 13 of name (7example3org0), 4 of type and class"
    );
    // a name may end with the dot of the root
    let length = dns::build_query(0x1234, "example.org.", TYPE_A, &mut out).unwrap();
    assert!(out[..length] == vector("query_example")[..]);
    let length = dns::build_query(0x1234, "example.org", TYPE_AAAA, &mut out).unwrap();
    assert!(out[..length] == vector("query_aaaa")[..]);
    // in words: recursion desired, one question, nothing else
    assert_eq!(&out[2..12], [0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
}

#[test_case]
fn a_name_that_is_no_good_is_refused_and_a_buffer_that_is_too_small_is_noticed() {
    let mut out = [0u8; 512];
    for name in ["", ".", "..", "a..b", ".a", "a.b..", "example.org.."] {
        assert_eq!(
            dns::build_query(1, name, TYPE_A, &mut out),
            Err(DnsError::BadName),
            "{:?}",
            name
        );
    }
    let sixty_three = "a".repeat(63);
    let sixty_four = "a".repeat(64);
    assert!(dns::build_query(1, &alloc::format!("{}.test", sixty_three), TYPE_A, &mut out).is_ok());
    assert_eq!(
        dns::build_query(1, &alloc::format!("{}.test", sixty_four), TYPE_A, &mut out),
        Err(DnsError::BadName)
    );
    // 253 characters: the longest name (RFC 1035 2.3.4: 255 bytes on the wire); 254 is too long
    let long = [
        "a".repeat(61),
        "b".repeat(61),
        "c".repeat(61),
        "d".repeat(61),
        "eeeee".into(),
    ]
    .join(".");
    assert_eq!(long.len(), 253);
    assert!(dns::build_query(1, &long, TYPE_A, &mut out).is_ok());
    assert_eq!(
        dns::build_query(1, &alloc::format!("{}e", long), TYPE_A, &mut out),
        Err(DnsError::BadName)
    );
    // the exact size: 29 bytes fit, 28 do not, and nothing fits in less than a header
    assert_eq!(dns::build_query(1, "example.org", TYPE_A, &mut out[..29]), Ok(29));
    assert_eq!(
        dns::build_query(1, "example.org", TYPE_A, &mut out[..28]),
        Err(DnsError::NoRoom)
    );
    assert_eq!(
        dns::build_query(1, "example.org", TYPE_A, &mut out[..11]),
        Err(DnsError::NoRoom)
    );
}

#[test_case]
fn a_response_with_an_address_is_read() {
    assert_eq!(
        parse("response_a", 0x1234, "example.org"),
        Ok(Answer {
            address: [93, 184, 216, 34],
            ttl: 3600,
            aliases: 0
        })
    );
    // the question comes back in another case - a name is the same name (RFC 1035 2.3.3), and so is ours
    assert_eq!(
        parse("response_uppercase", 0x1234, "example.org").unwrap().address,
        [93, 184, 216, 34]
    );
    assert_eq!(
        parse("response_a", 0x1234, "EXAMPLE.ORG.").unwrap().address,
        [93, 184, 216, 34]
    );
}

#[test_case]
fn an_alias_is_followed_through_pointers_in_the_name_and_in_the_data() {
    let expected = Answer {
        address: [10, 0, 2, 101],
        ttl: 300,
        aliases: 1,
    };
    assert_eq!(parse("response_alias", 0x0102, "www.yak.test"), Ok(expected));
    // the data of the CNAME is a label and a pointer into the question
    assert_eq!(
        parse("response_alias_pointer", 1, "www.example.org"),
        Ok(Answer {
            address: [10, 1, 2, 3],
            ttl: 300,
            aliases: 1
        })
    );
    // two aliases in the order of the chain
    assert_eq!(
        parse("response_cname_chain_2", 0x1234, "n0.test"),
        Ok(Answer {
            address: [7, 7, 7, 7],
            ttl: 300,
            aliases: 2
        })
    );
    // a record about another name before ours is skipped
    assert_eq!(
        parse("response_other_name_first", 0x1234, "example.org")
            .unwrap()
            .address,
        [93, 184, 216, 34]
    );
    // ten aliases in a row: a client gives up after eight
    assert_eq!(
        parse("response_cname_chain_10", 0x1234, "n0.test"),
        Err(DnsError::Malformed)
    );
}

#[test_case]
fn what_the_server_says_besides_an_address_is_told_for_what_it_is() {
    for (name, expected) in [
        ("response_nxdomain", DnsError::NoSuchName),
        ("response_servfail", DnsError::ServerError(2)),
        ("response_refused", DnsError::ServerError(5)),
        ("response_truncated", DnsError::TruncatedAnswer),
        ("response_nodata", DnsError::NoAddress),
        ("response_aaaa_only", DnsError::NoAddress),
        ("response_class_ch", DnsError::NoAddress),
    ] {
        assert_eq!(parse(name, 0x1234, "example.org"), Err(expected), "{}", name);
    }
}

#[test_case]
fn a_message_that_is_not_the_answer_to_our_question_is_not_taken() {
    assert_eq!(
        parse("response_wrong_id", 0x1234, "example.org"),
        Err(DnsError::NotOurAnswer)
    );
    assert_eq!(
        parse("response_a", 0x1235, "example.org"),
        Err(DnsError::NotOurAnswer),
        "our id is another"
    );
    assert_eq!(
        parse("response_not_a_response", 0x1234, "example.org"),
        Err(DnsError::NotOurAnswer)
    );
    assert_eq!(
        parse("response_other_question", 0x1234, "example.org"),
        Err(DnsError::NotOurAnswer)
    );
    assert_eq!(
        parse("response_no_question", 0x1234, "example.org"),
        Err(DnsError::NotOurAnswer)
    );
    assert_eq!(
        parse("response_a", 0x1234, "example.com"),
        Err(DnsError::NotOurAnswer),
        "we asked for another name"
    );
}

#[test_case]
fn a_pointer_that_could_go_round_for_ever_and_labels_that_do_not_exist_are_refused() {
    for name in [
        "response_pointer_forward",
        "response_pointer_self",
        "response_label_bits_01",
        "response_label_bits_10",
    ] {
        assert_eq!(parse(name, 0x1234, "example.org"), Err(DnsError::Malformed), "{}", name);
    }
    // a message that ends inside something
    assert_eq!(
        parse("response_rdlength_too_long", 0x1234, "example.org"),
        Err(DnsError::Truncated)
    );
    assert_eq!(
        parse("response_cut_in_question", 0x1234, "example.org"),
        Err(DnsError::Truncated)
    );
    assert_eq!(
        parse("response_cut_in_header", 0x1234, "example.org"),
        Err(DnsError::Truncated)
    );
}

#[test_case]
fn no_prefix_and_no_damaged_byte_of_a_response_makes_the_reader_panic() {
    // every cut of every response, and every byte of it changed to some values: the answer may be anything - but there is one
    // (an index out of range would end the whole test)
    let mut tried = 0;
    for line in DNS_VECTORS.lines().filter(|line| !line.starts_with('#')) {
        let name = line.split(' ').next().unwrap();
        if !name.starts_with("response") {
            continue;
        }
        let message = vector(name);
        for cut in 0..=message.len() {
            let _ = dns::parse_response(&message[..cut], 0x1234, "example.org");
            tried += 1;
        }
        for at in 0..message.len() {
            for value in [0x00, 0x01, 0x3F, 0x40, 0x80, 0xBF, 0xC0, 0xFF] {
                let mut damaged = message.clone();
                damaged[at] = value;
                let _ = dns::parse_response(&damaged, 0x1234, "example.org");
                let _ = dns::parse_response(&damaged, 0x0102, "www.yak.test");
                tried += 2;
            }
        }
    }
    assert!(tried > 20000, "{}", tried);
}

#[test_case]
fn a_name_is_read_with_its_pointers_and_into_a_place_that_may_be_too_small() {
    let message = vector("response_alias");
    let mut text = [0u8; 255];
    // the name of the question: it starts at byte 12 and ends behind its zero byte
    let (end, length) = dns::read_name(&message, 12, &mut text).unwrap();
    assert_eq!((&text[..length], end), (&b"www.yak.test"[..], 12 + 14));
    // the owner of the first answer: a pointer (2 bytes), and the name that it points to
    let (end, length) = dns::read_name(&message, 12 + 14 + 4, &mut text).unwrap();
    assert_eq!(
        (&text[..length], end),
        (&b"www.yak.test"[..], 12 + 14 + 4 + 2),
        "it ends where the pointer ends"
    );
    let mut small = [0u8; 5];
    assert_eq!(dns::read_name(&message, 12, &mut small), Err(DnsError::NoRoom));
}

#[test_case]
fn the_answers_of_the_program_that_plays_the_server_have_the_bytes_of_the_other_implementation() {
    let mut out = [0u8; 512];
    // a plain answer
    let length = dns::build_response(
        &vector("query_example"),
        "example.org",
        None,
        [93, 184, 216, 34],
        3600,
        &mut out,
    )
    .unwrap();
    assert!(out[..length] == vector("response_a")[..], "{:02x?}", &out[..length]);
    // an alias with the record's owner pointing into the CNAME's data - what `servers/dnsd.py` makes
    let length = dns::build_response(
        &vector("query_www_yak"),
        "yak.test",
        Some("www.yak.test"),
        [10, 0, 2, 101],
        300,
        &mut out,
    )
    .unwrap();
    assert!(out[..length] == vector("response_alias")[..], "{:02x?}", &out[..length]);
    // a name that is not known: NXDOMAIN, with the question
    let length = dns::build_response(&vector("query_example"), "yak.test", None, [1, 2, 3, 4], 1, &mut out).unwrap();
    assert!(out[..length] == vector("response_nxdomain")[..]);
    // another type for a known name: no records
    let length = dns::build_response(&vector("query_aaaa"), "example.org", None, [1, 2, 3, 4], 1, &mut out).unwrap();
    assert_eq!(
        dns::parse_response(&out[..length], 0x1234, "example.org"),
        Err(DnsError::NoAddress)
    );
    assert_eq!(&out[6..8], [0, 0], "no answer record");
}

#[test_case]
fn over_tcp_a_message_has_its_length_in_two_bytes_in_front() {
    let mut out = [0u8; 40];
    let query = vector("query_example");
    assert_eq!(dns::frame_for_tcp(&query, &mut out), Ok(31));
    assert_eq!(&out[..2], [0, 29]);
    assert!(out[2..31] == query[..]);
    assert_eq!(dns::frame_for_tcp(&query, &mut out[..30]), Err(DnsError::NoRoom));
}

// ---- HTTP ----

fn head(text: &str) -> Result<Head, HttpError> {
    http::parse_head(text.as_bytes())
}

#[test_case]
fn a_request_has_the_bytes_of_rfc_9112() {
    let mut out = [0u8; 200];
    let length = http::build_get("example.org", "/index.html", &mut out).unwrap();
    assert_eq!(
        core::str::from_utf8(&out[..length]).unwrap(),
        "GET /index.html HTTP/1.0\r\nHost: example.org\r\nUser-Agent: yak\r\nConnection: close\r\n\r\n"
    );
    // with a port the Host header says it (RFC 9112 3.2)
    let length = http::build_get("10.0.2.101:8080", "/", &mut out).unwrap();
    assert!(out[..length].starts_with(b"GET / HTTP/1.0\r\nHost: 10.0.2.101:8080\r\n"));
    for (host, path) in [
        ("", "/"),
        ("a b", "/"),
        ("a", ""),
        ("a", "x"),
        ("a", "/x y"),
        ("a", "/x\r\nY: z"),
        ("a\n", "/"),
    ] {
        assert_eq!(
            http::build_get(host, path, &mut out),
            Err(HttpError::BadTarget),
            "{:?} {:?}",
            host,
            path
        );
    }
    // the size: a request of 87 bytes does not fit in 86
    let exact = http::build_get("example.org", "/index.html", &mut out).unwrap();
    assert_eq!(
        http::build_get("example.org", "/index.html", &mut out[..exact]),
        Ok(exact)
    );
    assert_eq!(
        http::build_get("example.org", "/index.html", &mut out[..exact - 1]),
        Err(HttpError::NoRoom)
    );
}

#[test_case]
fn the_head_of_a_response_says_the_status_and_how_the_body_ends() {
    let ok = "HTTP/1.0 200 OK\r\nContent-Length: 20\r\nContent-Type: text/plain\r\n\r\nhello";
    assert_eq!(
        head(ok),
        Ok(Head {
            status: 200,
            minor_version: 0,
            head_length: ok.len() - 5,
            framing: Framing::Length(20)
        })
    );
    // the same with HTTP/1.1, another case of the name, spaces around the value, and no reason phrase
    let ok = "HTTP/1.1 404\r\nCONTENT-length:   7  \r\n\r\n";
    assert_eq!(
        head(ok),
        Ok(Head {
            status: 404,
            minor_version: 1,
            head_length: ok.len(),
            framing: Framing::Length(7)
        })
    );
    // no length: the end of the connection ends the body (rule 8 of RFC 9112 6.3)
    assert_eq!(
        head("HTTP/1.0 200 OK\r\nServer: x\r\n\r\n").unwrap().framing,
        Framing::UntilClose
    );
    assert_eq!(
        head("HTTP/1.0 200 OK\r\n\r\n").unwrap().framing,
        Framing::UntilClose,
        "no header at all"
    );
    // chunked, alone or last in a list, and another coding that is not chunked (read until close)
    for value in ["chunked", "Chunked", "gzip, chunked", "gzip,chunked"] {
        let text = alloc::format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: {}\r\n\r\n", value);
        assert_eq!(head(&text).unwrap().framing, Framing::Chunked, "{}", value);
    }
    assert_eq!(
        head("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked, gzip\r\n\r\n")
            .unwrap()
            .framing,
        Framing::UntilClose,
        "chunked is not the last: RFC 9112 6.3 rule 4"
    );
    // Transfer-Encoding decides over Content-Length
    assert_eq!(
        head("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n")
            .unwrap()
            .framing,
        Framing::Chunked
    );
    // 204, 304 and the 1xx have no body whatever the headers say (RFC 9112 6.3 rule 1)
    for status in ["204 No Content", "304 Not Modified", "100 Continue", "101 Switching"] {
        let text = alloc::format!("HTTP/1.1 {}\r\nContent-Length: 50\r\n\r\n", status);
        assert_eq!(head(&text).unwrap().framing, Framing::Length(0), "{}", status);
    }
}

#[test_case]
fn a_head_that_is_not_complete_asks_for_more_and_one_that_is_no_good_is_refused() {
    let text = "HTTP/1.0 200 OK\r\nContent-Length: 20\r\n\r\n";
    // every cut of a good head is "more, please"
    for cut in 0..text.len() {
        assert_eq!(head(&text[..cut]), Err(HttpError::NeedMore), "{}", cut);
    }
    assert!(head(text).is_ok());
    for (bad, error) in [
        ("HTTP/2 200 OK\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.1 20 OK\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.1 2000 OK\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.1 200OK\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.x 200 OK\r\n\r\n", HttpError::BadStatusLine),
        ("http/1.1 200 OK\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.1  200 OK\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.1 2x0 OK\r\n\r\n", HttpError::BadStatusLine),
        ("\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.1 200 OK\nServer: x\r\n\r\n", HttpError::BadStatusLine),
        ("HTTP/1.1 200 OK\r\nServer x\r\n\r\n", HttpError::BadHeader),
        ("HTTP/1.1 200 OK\r\nServer : x\r\n\r\n", HttpError::BadHeader),
        ("HTTP/1.1 200 OK\r\n: x\r\n\r\n", HttpError::BadHeader),
        ("HTTP/1.1 200 OK\r\nServer: x\nY: z\r\n\r\n", HttpError::BadHeader),
    ] {
        assert_eq!(head(bad), Err(error), "{:?}", bad);
    }
}

#[test_case]
fn a_content_length_that_is_not_a_clean_number_or_that_disagrees_with_itself_is_refused() {
    for value in ["abc", "-1", "+5", "5 5", "", "0x10", "99999999999", "2147483648", "1.5"] {
        let text = alloc::format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", value);
        assert_eq!(head(&text), Err(HttpError::BadContentLength), "{:?}", value);
    }
    let two_equal = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\n";
    assert_eq!(head(two_equal).unwrap().framing, Framing::Length(5));
    let two_different = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\n";
    assert_eq!(head(two_different), Err(HttpError::BadContentLength));
    assert_eq!(
        head("HTTP/1.1 200 OK\r\nContent-Length: 2147483647\r\n\r\n")
            .unwrap()
            .framing,
        Framing::Length(2147483647)
    );
}

// ---- the programs, against the real servers ----

fn run(program: &str, args: &str) -> (String, u64) {
    OUTPUT.lock().clear();
    let path = alloc::format!("/bin/{}", program);
    let pid = process::spawn(task::current(), &path, args.as_bytes()).unwrap();
    let status = process::wait(task::current(), pid).unwrap();
    (OUTPUT.lock().clone(), status)
}

/// Waits until no TCP socket is left (a connection that the program closed is finished by the thread of the network).
fn wait_for_the_end_of_all_connections() {
    let end = time::uptime_ms() + 4000;
    while net::tcp_count() != 0 {
        assert!(time::uptime_ms() < end, "{} sockets are still there", net::tcp_count());
        time::sleep_ms(10);
    }
}

const DNS_TCP: &str = "10.0.2.102";

#[test_case]
fn the_program_dns_says_what_dhcp_told() {
    let (output, status) = run("dns", "config");
    assert_eq!(
        output,
        "dns: address 10.0.2.15 mask 255.255.255.0 gateway 10.0.2.2 name server 10.0.2.3\n"
    );
    assert_eq!(status, 0);
}

#[test_case]
fn a_name_server_and_a_client_in_one_program_talk_every_kind_of_answer_over_the_loopback_address() {
    let sent_before = net::info().unwrap().sent;
    let (output, status) = run("dns", "local");
    assert_eq!(
        output,
        "dns: an answer with another id is thrown away\n\
         dns: yak.test is 10.0.2.101 (ttl 300 s, 0 alias(es))\n\
         dns: an answer with another id is thrown away\n\
         dns: www.yak.test is 10.0.2.101 (ttl 300 s, 1 alias(es))\n\
         dns: an answer with another id is thrown away\n\
         dns: YAK.Test is 10.0.2.101 (ttl 300 s, 0 alias(es))\n\
         dns: an answer with another id is thrown away\n\
         dns: nope.test: no such name\n\
         dns: an answer with another id is thrown away\n\
         dns: (AAAA)\n\
         dns: yak.test: the name exists, but has no address of this kind\n\
         dns: yak.test: no answer in time\n\
         dns: 3 of the 6 lookups gave no address\n"
    );
    assert_eq!(status, 0);
    assert_eq!(net::info().unwrap().sent, sent_before, "not one frame went to the card");
}

#[test_case]
fn a_name_is_looked_up_at_a_real_name_server_over_tcp() {
    for (arguments, expected) in [
        ("yak.test tcp", "dns: yak.test is 10.0.2.101 (ttl 300 s, 0 alias(es))\n"),
        (
            "www.yak.test tcp",
            "dns: www.yak.test is 10.0.2.101 (ttl 300 s, 1 alias(es))\n",
        ),
        (
            "WWW.YAK.TEST tcp",
            "dns: WWW.YAK.TEST is 10.0.2.101 (ttl 300 s, 1 alias(es))\n",
        ),
        (
            "big.yak.test tcp",
            "dns: big.yak.test is 10.0.2.101 (ttl 300 s, 0 alias(es))\n",
        ),
        ("nope.test tcp", "dns: nope.test: no such name\n"),
        ("trunc.yak.test tcp", "dns: trunc.yak.test: Dns(TruncatedAnswer)\n"),
        ("loop.yak.test tcp", "dns: loop.yak.test: Dns(Malformed)\n"),
    ] {
        let (output, status) = run("dns", &alloc::format!("{} {}", arguments, DNS_TCP));
        assert_eq!(output, expected, "{}", arguments);
        assert_eq!(status, if expected.contains(" is ") { 0 } else { 1 }, "{}", arguments);
    }
    wait_for_the_end_of_all_connections();
}

#[test_case]
fn a_query_over_udp_goes_to_the_name_server_that_dhcp_named_and_something_comes_back() {
    // QEMU's own name server at 10.0.2.3 forwards to the resolver of the host. `.test` is a name that does not exist (RFC 6761), so a
    // working resolver answers NXDOMAIN - and one that cannot be reached makes QEMU answer NXDOMAIN or say nothing: the first line is the
    // test, the second is one of the three that this can be
    let (output, _) = run("dns", "yak.test");
    let mut lines = output.lines();
    assert_eq!(lines.next(), Some("dns: asking 10.0.2.3 (UDP port 53)"));
    let second = lines.next().unwrap_or("");
    assert!(
        [
            "dns: yak.test: no such name",
            "dns: yak.test: no answer in time",
            "dns: yak.test: Dns(ServerError(2))"
        ]
        .contains(&second),
        "{}",
        second
    );
}

#[test_case]
fn the_calls_and_the_names_that_must_fail_fail() {
    let (output, status) = run("dns", "bad");
    assert_eq!(
        output,
        "dns: query for \"\": Err(BadName)\n\
         dns: query for \".\": Err(BadName)\n\
         dns: query for \"a..b\": Err(BadName)\n\
         dns: query for \"example.org.\": Ok(29)\n\
         dns: query for \"-\": Ok(19)\n\
         dns: a label of 64 characters: Err(BadName)\n\
         dns: a buffer of 20 bytes: Err(NoRoom)\n\
         dns: netconfig with a buffer of 8 bytes: -22\n\
         dns: netconfig with no buffer: -14\n"
    );
    assert_eq!(status, 0);
}

#[test_case]
fn a_web_page_comes_from_a_real_server_behind_the_card() {
    let before = net::info().unwrap();
    for (arguments, expected, status) in [
        (
            "10.0.2.101 /",
            "http: status 200\nhello from the host\nhttp: body of 20 bytes (1 lines), as Content-Length said\n",
            0,
        ),
        (
            "10.0.2.101 /missing",
            "http: status 404\nnot here\nhttp: body of 9 bytes (1 lines), as Content-Length said\n",
            0,
        ),
        (
            "10.0.2.101 /a_b",
            "http: status 404\nnot here\nhttp: body of 9 bytes (1 lines), as Content-Length said\n",
            0,
        ),
        (
            "10.0.2.101 /moved",
            "http: status 301\nhttp: body of 0 bytes (0 lines), as Content-Length said\n",
            0,
        ),
        (
            "10.0.2.101 /nolength",
            "http: status 200\nthe end of this body is the end of the connection\n\
             http: body of 50 bytes (1 lines), the server closed the connection\n",
            0,
        ),
        (
            "10.0.2.101 /short",
            "http: status 200\nhttp: the body is incomplete: 10 of 100 bytes, then the server closed\n",
            1,
        ),
        (
            "10.0.2.101 /chunked",
            "http: status 200\nhttp: the body is chunked - this client does not decode that\n",
            1,
        ),
    ] {
        let (output, code) = run("http", arguments);
        assert_eq!(output, expected, "{}", arguments);
        assert_eq!(code, status, "{}", arguments);
    }
    let after = net::info().unwrap();
    assert!(
        after.sent - before.sent >= 7 * 3 && after.received - before.received >= 7 * 3,
        "frames went both ways"
    );
    wait_for_the_end_of_all_connections();
}

#[test_case]
fn a_page_of_thirteen_thousand_bytes_comes_whole_in_many_segments() {
    let before = net::info().unwrap();
    let (output, status) = run("http", "10.0.2.101 /big");
    assert_eq!(
        output,
        "http: status 200\nhttp: body of 13893 bytes (3000 lines), as Content-Length said\n"
    );
    assert_eq!(status, 0);
    // 13893 bytes do not go in one segment of a connection that QEMU makes: many frames came, and the card did not lose one
    assert!(net::info().unwrap().received - before.received >= 10);
    assert_eq!(
        net::info().unwrap().dropped,
        before.dropped,
        "nothing was thrown away as no good"
    );
    wait_for_the_end_of_all_connections();
}

#[test_case]
fn a_name_is_found_by_dns_and_the_host_header_says_it() {
    let (output, status) = run("http", &alloc::format!("yak.test /host dns-tcp {}", DNS_TCP));
    assert_eq!(
        output,
        "http: yak.test is 10.0.2.101\nhttp: status 200\nHost: yak.test\n\
         http: body of 15 bytes (1 lines), as Content-Length said\n"
    );
    assert_eq!(status, 0);
    // a port is part of what the Host header says - but the connection to a port where nobody listens is refused. The host behind
    // QEMU's gateway (10.0.2.2 is 127.0.0.1 there) answers a port without a listener with a reset on every machine; a port of 10.0.2.101
    // that is not forwarded would be tried on the host's network, and whether that is refused or silent (-110) is not for us to say (bug #41)
    let (output, status) = run("http", "10.0.2.2:81 /");
    assert_eq!(output, "http: connect to 10.0.2.2 port 81: -111\n");
    assert_eq!(status, 1);
    let (output, _) = run("http", "nope.test / dns-tcp 10.0.2.102");
    assert_eq!(output, "http: nope.test: NoSuchName\n");
    let (output, _) = run("http", "10.0.2.77 /");
    assert_eq!(output, "http: connect to 10.0.2.77 port 80: -113\n");
    wait_for_the_end_of_all_connections();
}

#[test_case]
fn the_programs_refuse_wrong_arguments() {
    for (program, arguments, expected) in [
        ("http", "", "http: usage: http HOST[:PORT] PATH [dns-tcp SERVER]\n"),
        (
            "http",
            "10.0.2.101",
            "http: usage: http HOST[:PORT] PATH [dns-tcp SERVER]\n",
        ),
        (
            "http",
            "10.0.2.101 / dns-tcp",
            "http: usage: http HOST[:PORT] PATH [dns-tcp SERVER]\n",
        ),
        ("http", "10.0.2.101:0 /", "http: 0 is no port\n"),
        ("http", "10.0.2.101:80x /", "http: 80x is no port\n"),
        ("http", "yak.test / dns-tcp nowhere", "http: nowhere is no address\n"),
        ("http", "10.0.2.101 x", "http: no request: BadTarget\n"),
        ("dns", "yak.test tcp", "dns: usage: dns NAME [tcp SERVER]\n"),
        ("dns", "yak.test tcp 10.0.2", "dns: 10.0.2 is no address\n"),
    ] {
        let (output, status) = run(program, arguments);
        assert_eq!(output, expected, "{} {}", program, arguments);
        assert_eq!(status, 2, "{} {}", program, arguments);
    }
    wait_for_the_end_of_all_connections();
}

#[test_case]
fn a_hundred_web_pages_one_after_the_other_lose_no_frame_no_socket_and_no_heap() {
    // the first ones make the tables and the heap as big as they get
    for _ in 0..10 {
        assert_eq!(run("http", "10.0.2.101 /").1, 0);
    }
    wait_for_the_end_of_all_connections();
    let frames = pmm::free_frames();
    let heap = crate::heap::mapped();
    for round in 0..100 {
        let (output, status) = run("http", "10.0.2.101 /");
        assert_eq!(status, 0, "round {}: {}", round, output);
        if round % 10 == 9 {
            wait_for_the_end_of_all_connections();
        }
    }
    wait_for_the_end_of_all_connections();
    assert_eq!(pmm::free_frames(), frames, "no frame lost in 100 programs");
    assert_eq!(crate::heap::mapped(), heap, "the heap did not grow");
    assert_eq!(
        (crate::files::tables(), crate::signal::states(), process::counts()),
        (0, 0, (0, 0))
    );
}

// ---- chapter 36: damaged answers

#[test_case]
fn no_damaged_dns_response_makes_the_parser_panic_or_lie() {
    let mut total = 0;
    let mut accepted = 0;
    for line in DNS_VECTORS.lines().filter(|line| line.starts_with("response_")) {
        let name = line.split(' ').next().unwrap();
        let golden = vector(name);
        total += crate::chaos::for_each_damage(&golden, |damaged| {
            for (id, asked) in [
                (0x1234u16, "example.org"),
                (0x0102, "www.yak.test"),
                (0x0001, "www.yak.test"),
            ] {
                if let Ok(answer) = dns::parse_response(damaged, id, asked) {
                    accepted += 1;
                    // what it says is within what the format can say: a TTL is a number, an alias count is not more than the records there can be
                    assert!(answer.aliases <= damaged.len() / 2, "{}: {:?}", name, answer);
                }
            }
        });
    }
    assert!(total > 5000, "{} damaged responses", total);
    assert!(
        accepted > 100,
        "{} accepted: the damage that leaves the answer alone (a TTL, a padding byte) is no mistake",
        accepted
    );
}

#[test_case]
fn no_damaged_http_head_makes_the_parser_panic_or_lie() {
    let heads: [&[u8]; 4] = [
        b"HTTP/1.0 200 OK\r\nContent-Length: 20\r\nContent-Type: text/plain\r\n\r\nhello",
        b"HTTP/1.1 404\r\nCONTENT-length:   7  \r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
        b"HTTP/1.0 301 Moved\r\nLocation: /elsewhere\r\nConnection: close\r\n\r\n",
    ];
    let mut total = 0;
    for head in heads {
        total += crate::chaos::for_each_damage(head, |damaged| {
            if let Ok(parsed) = http::parse_head(damaged) {
                assert!(
                    parsed.head_length <= damaged.len(),
                    "the body starts inside the input: {:?}",
                    parsed
                );
                assert!((100..600).contains(&parsed.status), "status {}", parsed.status);
            }
        });
    }
    assert!(total > 1000, "{} damaged heads", total);
}

#[test_case]
fn a_status_outside_100_to_599_is_refused() {
    // RFC 9110 15: "Values outside the range 100..599 are invalid". Found by `no_damaged_http_head_makes_the_parser_panic_or_lie`: `000` was taken.
    for status in ["000", "001", "099", "600", "999"] {
        let head = alloc::format!("HTTP/1.0 {} X\r\nContent-Length: 0\r\n\r\n", status);
        assert_eq!(
            http::parse_head(head.as_bytes()),
            Err(HttpError::BadStatusLine),
            "{}",
            status
        );
    }
    for status in ["100", "200", "404", "599"] {
        let head = alloc::format!("HTTP/1.0 {} X\r\nContent-Length: 0\r\n\r\n", status);
        assert!(http::parse_head(head.as_bytes()).is_ok(), "{}", status);
    }
}
