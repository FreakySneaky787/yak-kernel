//! Chapter 36: tests that make things go wrong on purpose.
//!
//! The tests of chapters 1-35 check what happens when everything works. This module asks the other question: what happens when it does
//! not - and it asks it *exhaustively* where it can. Two methods:
//!
//! 1. **A failure at every point** (`inject.rs`): an operation that needs k frames is run k times, and the n-th run has its n-th frame
//!    refused. No run may crash, hang, or lose a frame.
//! 2. **Damaged input** (`for_each_damage`): a good message is damaged in every way a wire can damage it - cut off after every byte, every
//!    single bit flipped, every byte set to 0 and to 255 - and every damaged version is given to the parser. Not one may panic. And where the format has a checksum, a
//!    *single flipped bit must be found*: that is a property of the Internet checksum (RFC 1071), and the test holds the code to it.
//!
//! The tests of the TCP stack against a lossy wire (a lost or damaged segment at every position of a whole session) are in `tcp.rs`, the ones of the
//! stack against damaged frames in `net.rs`, and those of DNS and HTTP in `appproto.rs` - each next to the code and the helpers it needs.

use alloc::vec::Vec;

/// Calls `f` with `golden` damaged in every way: cut off after 0, 1, ..., len-1 bytes; each single bit flipped; each byte set to 0x00 and to 0xFF.
/// (Not the whole product - every *pair* of damages - which would be len² runs: the single ones find what a single fault can do, and a
/// wire that damages two bits has to get past the checksum for both at once.) Returns how many damaged versions it made.
pub fn for_each_damage(golden: &[u8], mut f: impl FnMut(&[u8])) -> usize {
    let mut count = 0;
    for length in 0..golden.len() {
        f(&golden[..length]);
        count += 1;
    }
    let mut copy = golden.to_vec();
    for at in 0..golden.len() {
        for bit in 0..8 {
            copy[at] ^= 1 << bit;
            f(&copy);
            copy[at] ^= 1 << bit;
            count += 1;
        }
        for value in [0x00u8, 0xFF] {
            let old = copy[at];
            if old != value {
                copy[at] = value;
                f(&copy);
                count += 1;
                copy[at] = old;
            }
        }
    }
    count
}

/// Calls `f(at, bit, damaged)` with `golden` once for each single bit flipped.
pub fn for_each_bit_flip(golden: &[u8], mut f: impl FnMut(usize, u8, &[u8])) {
    let mut copy: Vec<u8> = golden.to_vec();
    for at in 0..golden.len() {
        for bit in 0..8 {
            copy[at] ^= 1 << bit;
            f(at, bit, &copy);
            copy[at] ^= 1 << bit;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address_space::AddressSpace;
    use crate::net::{self, Ip};
    use crate::paging::Flags;
    use crate::tcp::{self, Segment};
    use crate::user::{self, Exit, SpawnError};
    use crate::{dhcp, fs, inject, pmm, stack, udp};

    const A: Ip = [10, 0, 2, 15];
    const B: Ip = [10, 0, 2, 2];

    // ---- a failure at every point

    #[test_case]
    fn the_injection_counts_and_fires_exactly_once() {
        let before = pmm::free_frames();
        inject::fail_nth_frame(3);
        let first = pmm::alloc_frame_zeroed();
        let second = pmm::alloc_frame_zeroed();
        let third = pmm::alloc_frame_zeroed();
        let fourth = pmm::alloc_frame_zeroed();
        assert!(inject::disarm(), "it fired");
        assert!(first.is_some() && second.is_some() && fourth.is_some());
        assert!(third.is_none(), "the third call is the one that fails");
        for frame in [first, second, fourth].into_iter().flatten() {
            pmm::free_frame(frame);
        }
        assert_eq!(pmm::free_frames(), before);
        // armed for more calls than are made: nothing fires, and `disarm` says so
        inject::fail_nth_frame(50);
        let frame = pmm::alloc_frame_zeroed().unwrap();
        assert!(!inject::disarm());
        pmm::free_frame(frame);
        // off: the next call is a call
        let frame = pmm::alloc_frame_zeroed().unwrap();
        pmm::free_frame(frame);
    }

    #[test_case]
    fn a_stack_that_fails_in_the_middle_gives_everything_back() {
        let points = inject::for_each_failure_point("stack::alloc(8)", || {
            if let Ok(stack) = stack::alloc(8) {
                stack::free(stack);
            }
            stack::settle();
        });
        assert_eq!(
            points, 8,
            "eight pages, eight frames - and the page tables of the area exist already (`prepare`)"
        );
    }

    #[test_case]
    fn an_address_space_that_fails_in_the_middle_gives_everything_back() {
        let points = inject::for_each_failure_point("address space", || {
            let Some(mut space) = AddressSpace::new() else {
                return;
            };
            // three pages far from each other: each needs a PDPT-PD-PT chain of its own
            for address in [0x40_0000u64, 0x80_0000_0000, 0x7000_0000_0000] {
                if space.map_fresh(address, Flags::USER_DATA).is_err() {
                    return; // the space is dropped here: what was mapped so far must go back
                }
            }
        });
        // PML4, then 3 pages + (PDPT, PD, PT) for the first, the others share the PML4 entry or not: at least 10 points
        assert!(points >= 10, "{} failure points", points);
    }

    /// Starts `/bin/NAME` with the n-th zeroed frame failing for every n, and says what each run did.
    fn program_under_failure(name: &str, allowed: impl Fn(&Result<Exit, SpawnError>) -> bool) -> u64 {
        let path = alloc::format!("/bin/{}", name);
        let image = fs::FS.lock().as_mut().unwrap().read_file(&path).unwrap();
        // the frames a clean run takes are the failure points
        inject::for_each_failure_point(&path, || {
            let result = user::spawn(&image).map(|program| program.join());
            let result = match result {
                Ok(exit) => Ok(exit),
                Err(error) => Err(error),
            };
            assert!(allowed(&result), "{}: an unexpected end: {:?}", path, result);
        })
    }

    #[test_case]
    fn a_program_that_gets_no_frame_at_any_point_ends_cleanly_and_gives_everything_back() {
        // /bin/hello exits with 42: it needs frames for its address space, its segments and its stack. If one is refused, `spawn` says so
        // - there is no other way for it to end.
        let points = program_under_failure("hello", |result| match result {
            Ok(Exit::Code(42)) => true,
            Err(SpawnError::Memory(_)) => true,
            _ => false,
        });
        assert!(points >= 6, "{} failure points", points);
    }

    #[test_case]
    fn a_program_whose_heap_gets_no_frame_is_ended_by_the_page_fault_and_gives_everything_back() {
        // /bin/heap touches three pages of a heap of 32 MiB: each is a frame from the page fault handler. A refused frame is the end of
        // the program, as a page the kernel cannot map is - and nothing else.
        let points = program_under_failure("heap", |result| match result {
            Ok(Exit::Code(0)) => true,
            Ok(Exit::Killed("page fault")) => true,
            Err(SpawnError::Memory(_)) => true,
            _ => false,
        });
        assert!(points >= 9, "{} failure points", points);
    }

    #[test_case]
    fn a_program_that_asks_for_a_stack_and_a_thread_is_told_no_when_there_is_no_frame() {
        // /bin/stackguard asks for a stack of 4 pages and starts a thread on it, which runs off the stack: `Killed("page fault")` when all goes
        // well. A refused frame is -ENOMEM from `stack_alloc` (then the program ends with its own code 1), or from `thread_create` - the
        // thread of the kernel needs a stack of 8 pages too, which `task::spawn_in` used to take with an `expect` (a *panic*: the first thing
        // this test found, see "What the tests found" on the page).
        let points = program_under_failure("stackguard", |result| match result {
            Ok(Exit::Code(1)) => true,
            Ok(Exit::Killed("page fault")) => true,
            Err(SpawnError::Memory(_)) => true,
            _ => false,
        });
        assert!(points >= 12, "{} failure points", points);
    }

    // ---- damaged messages: no parser may panic

    #[test_case]
    fn the_damage_makes_what_it_says() {
        // 3 bytes: 3 cuts (0, 1, 2 bytes), 24 bit flips, and per byte two settings (a byte that is 0 or 0xFF already makes one)
        let mut seen = 0;
        let count = for_each_damage(&[0x00, 0xFF, 0x12], |_| seen += 1);
        assert_eq!(count, 3 + 24 + 1 + 1 + 2);
        assert_eq!(seen, count);
    }

    #[test_case]
    fn an_ipv4_header_with_one_bit_flipped_is_never_accepted() {
        let message = net::echo_message(false, 1, 1, b"data");
        let packet = net::ipv4_packet(B, A, net::PROTOCOL_ICMP, 7, &message);
        assert!(net::parse_ipv4(&packet).is_ok());
        let mut flips = 0;
        for_each_bit_flip(&packet[..20], |at, bit, damaged| {
            let mut packet = packet.clone();
            packet[..20].copy_from_slice(damaged);
            flips += 1;
            assert!(
                net::parse_ipv4(&packet).is_err(),
                "bit {} of byte {} of the header flipped, and the packet is accepted",
                bit,
                at
            );
        });
        assert_eq!(flips, 160);
    }

    #[test_case]
    fn an_echo_message_with_one_bit_flipped_is_never_an_echo() {
        let message = net::echo_message(false, 0x1234, 9, b"hello, wire");
        assert!(net::parse_echo(&message).is_some());
        for_each_bit_flip(&message, |at, bit, damaged| {
            assert!(
                net::parse_echo(damaged).is_none(),
                "bit {} of byte {} flipped, and it is still an echo message",
                bit,
                at
            );
        });
    }

    #[test_case]
    fn a_datagram_with_one_bit_flipped_is_never_delivered_as_it_was() {
        let datagram = udp::udp_datagram(B, A, 53, 49152, b"an answer of some length");
        assert_eq!(udp::parse_udp(B, A, &datagram).unwrap().2, b"an answer of some length");
        for_each_bit_flip(&datagram, |at, bit, damaged| {
            // one exception, and it is the format's, not the code's: a checksum field that is *made* 0 means "the sender made none" (RFC 768)
            if (6..8).contains(&at) && damaged[6] == 0 && damaged[7] == 0 {
                return;
            }
            assert!(
                udp::parse_udp(B, A, damaged).is_err(),
                "bit {} of byte {} flipped, and the datagram is accepted",
                bit,
                at
            );
        });
    }

    #[test_case]
    fn a_tcp_segment_with_one_bit_flipped_is_never_accepted() {
        let segment = Segment {
            source_port: 40000,
            destination_port: 80,
            seq: 1000,
            ack: 2000,
            flags: tcp::ACK | tcp::PSH,
            window: 16384,
            mss: None,
            data: b"GET / HTTP/1.0\r\n\r\n",
        };
        let bytes = tcp::tcp_segment(A, B, &segment);
        assert!(tcp::parse_tcp(A, B, &bytes).is_ok());
        for_each_bit_flip(&bytes, |at, bit, damaged| {
            assert!(
                tcp::parse_tcp(A, B, damaged).is_err(),
                "bit {} of byte {} flipped, and the segment is accepted",
                bit,
                at
            );
        });
    }

    #[test_case]
    fn no_parser_panics_on_a_damaged_message() {
        let message = net::echo_message(false, 1, 1, b"x");
        let packet = net::ipv4_packet(B, A, net::PROTOCOL_ICMP, 7, &message);
        let frame = net::ethernet_frame([2; 6], [4; 6], net::ETHERTYPE_IPV4, &packet);
        let arp = net::Arp::request([2; 6], B, A).bytes();
        let datagram = udp::udp_datagram(B, A, 67, 68, b"payload");
        let segment = tcp::tcp_segment(
            A,
            B,
            &Segment {
                source_port: 1,
                destination_port: 2,
                seq: 3,
                ack: 4,
                flags: tcp::SYN,
                window: 5,
                mss: Some(1460),
                data: b"",
            },
        );
        let mut total = 0;
        total += for_each_damage(&frame, |bytes| {
            if let Some((_, _, _, payload)) = net::parse_ethernet(bytes) {
                if let Ok((_, body)) = net::parse_ipv4(payload) {
                    let _ = net::parse_echo(body);
                }
            }
        });
        total += for_each_damage(&arp, |bytes| {
            let _ = net::Arp::parse(bytes);
        });
        total += for_each_damage(&datagram, |bytes| {
            let _ = udp::parse_udp(B, A, bytes);
        });
        total += for_each_damage(&segment, |bytes| {
            let _ = tcp::parse_tcp(A, B, bytes);
        });
        assert!(total > 1000, "{} damaged messages", total);
    }

    #[test_case]
    fn the_dhcp_messages_of_the_vectors_survive_every_damage() {
        let mut parsed = 0;
        let mut refused = 0;
        for text in [
            include_str!("../testdata/dhcp-discover.hex"),
            include_str!("../testdata/dhcp-offer.hex"),
            include_str!("../testdata/dhcp-ack.hex"),
            include_str!("../testdata/dhcp-nak.hex"),
        ] {
            let text = text.trim();
            let bytes: Vec<u8> = (0..text.len() / 2)
                .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
                .collect();
            for_each_damage(&bytes, |damaged| match dhcp::parse(damaged) {
                Ok(message) => {
                    parsed += 1;
                    let _ = dhcp::lease_of(&message);
                }
                Err(_) => refused += 1,
            });
        }
        // the damage is no checksum's business here (UDP carries it): most damaged messages still parse - and the cut ones do not
        assert!(parsed > 1000 && refused > 100, "{} parsed, {} refused", parsed, refused);
    }
}
