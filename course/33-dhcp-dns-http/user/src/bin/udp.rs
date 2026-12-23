//! `udp MODE` (chapter 31): the programs the tests of the sockets run.
//!
//! - `echo`: two sockets of one program talk over the loopback address (127.0.0.1) - no card involved
//! - `tftp NAME`: reads the file NAME from QEMU's TFTP server at 10.0.2.2:69 (a real server on the other side of the card) and
//!   writes it to the screen
//! - `timeout`: `recvfrom` with a timeout of 100 ms on a socket nobody sends to
//! - `block`: `recvfrom` without a timeout - something to send a signal to
//! - `bad`: calls that must fail, and how
//! - `noroute`: a datagram to an address nobody has

#![no_std]
#![no_main]

use ulib::{
    BIND, RECVFROM, SENDTO, SOCKET, address, bind, close, entry, println, recvfrom, sendto, set_timeout, socket, split,
    syscall, write,
};

entry!(main);

const QEMU: [u8; 4] = [10, 0, 2, 2];
const LOOPBACK: [u8; 4] = [127, 0, 0, 1];

fn main(args: &str) -> u64 {
    let mut words = args.split_whitespace();
    match words.next().unwrap_or("echo") {
        "echo" => echo(),
        "tftp" => tftp(words.next().unwrap_or("hello.txt")),
        "timeout" => timeout(),
        "block" => block(),
        "bad" => bad(),
        "noroute" => noroute(),
        other => {
            println!("udp: unknown mode {}", other);
            2
        }
    }
}

fn echo() -> u64 {
    let server = socket();
    let client = socket();
    println!(
        "udp: server {} client {}, port {}",
        server,
        client,
        bind(server as u64, 7000)
    );
    // the client has no port: the first sendto gives it one
    let sent = sendto(client as u64, b"hello udp", address(LOOPBACK, 7000));
    let mut buffer = [0u8; 64];
    let Ok((count, from)) = recvfrom(server as u64, &mut buffer) else {
        println!("udp: the server got nothing");
        return 1;
    };
    let (ip, port) = split(from);
    println!(
        "udp: sent {}, server got {:?} from {}.{}.{}.{} port>=49152: {}",
        sent,
        core::str::from_utf8(&buffer[..count]).unwrap_or("?"),
        ip[0],
        ip[1],
        ip[2],
        ip[3],
        port >= 49152
    );
    // the answer goes back to where the datagram came from
    for byte in &mut buffer[..count] {
        byte.make_ascii_uppercase();
    }
    sendto(server as u64, &buffer[..count], from);
    let mut back = [0u8; 64];
    match recvfrom(client as u64, &mut back) {
        Ok((count, from)) => println!(
            "udp: client got {:?} from port {}",
            core::str::from_utf8(&back[..count]).unwrap_or("?"),
            split(from).1
        ),
        Err(error) => println!("udp: client got error {}", error),
    }
    close(server as u64);
    close(client as u64);
    0
}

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

fn timeout() -> u64 {
    let fd = socket() as u64;
    bind(fd, 7001);
    set_timeout(fd, 100);
    let mut buffer = [0u8; 16];
    println!("udp: recvfrom after 100 ms: {:?}", recvfrom(fd, &mut buffer));
    0
}

fn block() -> u64 {
    let fd = socket() as u64;
    bind(fd, 7002);
    println!("udp: waiting");
    let mut buffer = [0u8; 16];
    let _ = recvfrom(fd, &mut buffer);
    println!("udp: not reached");
    0
}

fn bad() -> u64 {
    let a = socket() as u64;
    let b = socket() as u64;
    let data = [0u8; 4];
    println!("udp: socket kind 3 (raw): {}", syscall(SOCKET, 3, 0, 0, 0));
    println!("udp: bind a 9000: {}", bind(a, 9000));
    println!("udp: bind a again: {}", bind(a, 9001));
    println!("udp: bind b 9000 (taken): {}", bind(b, 9000));
    println!("udp: bind b 70000: {}", syscall(BIND, b, 70000, 0, 0));
    println!("udp: bind fd 1 (the screen): {}", bind(1, 1));
    println!("udp: bind fd 99: {}", bind(99, 1));
    println!("udp: sendto port 0: {}", sendto(a, &data, address(LOOPBACK, 0)));
    println!(
        "udp: sendto too long: {}",
        sendto(a, &[0u8; 1473], address(LOOPBACK, 9000))
    );
    println!(
        "udp: sendto the longest: {}",
        sendto(a, &[7u8; 1472], address(LOOPBACK, 9000))
    );
    println!(
        "udp: sendto bad address bits: {}",
        syscall(SENDTO, a, data.as_ptr() as u64, 4, 1 << 48)
    );
    println!(
        "udp: sendto nowhere in memory: {}",
        syscall(SENDTO, a, 0, 4, address(LOOPBACK, 9000))
    );
    println!("udp: recvfrom into nowhere: {}", syscall(RECVFROM, a, 0, 4, 0));
    println!(
        "udp: recvfrom with a bad from: {}",
        syscall(RECVFROM, a, data.as_ptr() as u64, 4, 8)
    );
    // the cut: a datagram longer than the buffer loses the rest
    let mut small = [0u8; 8];
    println!(
        "udp: recvfrom into 8 bytes: {:?}",
        recvfrom(a, &mut small).map(|(count, _)| count)
    );
    // no more descriptors
    let mut made = 2;
    loop {
        let fd = socket();
        if fd < 0 {
            println!("udp: after {} sockets: {}", made, fd);
            break;
        }
        made += 1;
    }
    0
}

fn noroute() -> u64 {
    let fd = socket() as u64;
    println!(
        "udp: sendto 10.0.2.77: {}",
        sendto(fd, b"anybody?", address([10, 0, 2, 77], 9))
    );
    0
}
