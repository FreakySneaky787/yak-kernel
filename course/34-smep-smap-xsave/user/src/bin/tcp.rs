//! `tcp MODE` (chapter 32): the programs the tests of the stream sockets run.
//!
//! - `loop`: a server and a client in one program, over the loopback address (127.0.0.1) - no card involved: 100000 bytes go to the
//!   server in pieces, come back in capitals, and are checked; then both sides close
//! - `stall`: the client writes into a connection nobody reads, until the call has to wait: how much did the two buffers take?
//! - `echo`: the client side of a connection to a real server - the host command `cat`, which QEMU starts for the address 10.0.2.100
//!   port 7 and which sends back what it gets
//! - `refused`: a connection to a port nobody listens on
//! - `quick`: a connection over the loopback address, four bytes each way, everything closed - the test runs it again and again
//! - `noroute`: a connection to an address nobody has
//! - `backlog`: a listener with room for one connection, and a second client that has to wait for it
//! - `timeout`: `accept` with a timeout of 100 ms, and nobody comes
//! - `block`: `accept` without a timeout - something to send a signal to
//! - `bad`: calls that must fail, and how

#![no_std]
#![no_main]

use ulib::{
    accept, address, bind, close, connect, entry, listen, println, read, recvfrom, sendto, set_timeout, shutdown,
    sleep, socket, split, stream_socket, write,
};

entry!(main);

const LOOPBACK: [u8; 4] = [127, 0, 0, 1];
const PEER: [u8; 4] = [10, 0, 2, 100];

fn main(args: &str) -> u64 {
    let mut words = args.split_whitespace();
    match words.next().unwrap_or("loop") {
        "loop" => echo_loop(),
        "stall" => stall(),
        "echo" => echo(words.next().and_then(|n| n.parse().ok()).unwrap_or(20000)),
        "refused" => refused(),
        "quick" => quick(),
        "noroute" => noroute(),
        "backlog" => backlog(),
        "timeout" => timeout(),
        "block" => block(),
        "bad" => bad(),
        other => {
            println!("tcp: unknown mode {}", other);
            2
        }
    }
}

/// A connection over the loopback address: the listener, the client, and the accepted end.
fn pair(port: u16, verbose: bool) -> Option<(u64, u64, u64)> {
    let listener = stream_socket();
    let client = stream_socket();
    if listener < 0 || client < 0 || bind(listener as u64, port) != i64::from(port) || listen(listener as u64, 4) != 0 {
        println!("tcp: could not make a listener");
        return None;
    }
    if connect(client as u64, address(LOOPBACK, port)) != 0 {
        println!("tcp: could not connect");
        return None;
    }
    let Ok((server, from)) = accept(listener as u64) else {
        println!("tcp: nothing to accept");
        return None;
    };
    let (ip, from_port) = split(from);
    if verbose {
        println!(
            "tcp: client {} connected to port {}; server {} accepted it from {}.{}.{}.{} port>=49152: {}",
            client,
            port,
            server,
            ip[0],
            ip[1],
            ip[2],
            ip[3],
            from_port >= 49152
        );
    }
    Some((listener as u64, client as u64, server))
}

/// Reads exactly `buffer.len()` bytes (a read may bring less).
fn read_exactly(fd: u64, buffer: &mut [u8]) -> bool {
    let mut done = 0;
    while done < buffer.len() {
        let count = read(fd, &mut buffer[done..]);
        if count <= 0 {
            return false;
        }
        done += count as usize;
    }
    true
}

fn echo_loop() -> u64 {
    let Some((listener, client, server)) = pair(7100, true) else {
        return 1;
    };
    let mut sent = 0usize;
    let mut wrong = 0;
    let mut chunk = [0u8; 2500];
    let mut back = [0u8; 2500];
    while sent < 100_000 {
        for (i, byte) in chunk.iter_mut().enumerate() {
            *byte = b'a' + ((sent + i) % 26) as u8;
        }
        if write(client, &chunk) != chunk.len() as i64 || !read_exactly(server, &mut back) {
            println!("tcp: the client's write or the server's read failed at {}", sent);
            return 1;
        }
        for byte in &mut back {
            byte.make_ascii_uppercase();
        }
        if write(server, &back) != back.len() as i64 || !read_exactly(client, &mut chunk) {
            println!("tcp: the server's write or the client's read failed at {}", sent);
            return 1;
        }
        wrong += chunk
            .iter()
            .enumerate()
            .filter(|&(i, &b)| b != b'A' + ((sent + i) % 26) as u8)
            .count();
        sent += chunk.len();
    }
    println!("tcp: {} bytes there and back in capitals, {} wrong", sent, wrong);
    // the client closes its side: the server sees the end, and closes its own
    println!("tcp: client shutdown: {}", shutdown(client));
    println!(
        "tcp: server read after the client's shutdown: {}",
        read(server, &mut back)
    );
    println!("tcp: server writes after that: {}", write(server, b"bye"));
    println!("tcp: server shutdown: {}", shutdown(server));
    let count = read(client, &mut back);
    println!(
        "tcp: client reads {:?}",
        core::str::from_utf8(&back[..count.max(0) as usize]).unwrap_or("?")
    );
    println!("tcp: client read at the end: {}", read(client, &mut back));
    close(client);
    close(server);
    close(listener);
    u64::from(wrong != 0)
}

fn stall() -> u64 {
    let Some((listener, client, server)) = pair(7101, true) else {
        return 1;
    };
    set_timeout(client, 200);
    let chunk = [7u8; 1000];
    let mut taken = 0i64;
    loop {
        let count = write(client, &chunk);
        if count <= 0 {
            println!("tcp: the write that had to wait gave {} (after 200 ms)", count);
            break;
        }
        taken += count;
    }
    println!(
        "tcp: {} bytes taken before the call had to wait (two buffers of 16384)",
        taken
    );
    // the server reads it all: the window opens, and the rest that is waiting goes
    set_timeout(server, 200);
    let mut total = 0i64;
    let mut buffer = [0u8; 4096];
    loop {
        let count = read(server, &mut buffer);
        if count <= 0 {
            println!("tcp: the server's read gave {}", count);
            break;
        }
        total += count;
    }
    println!("tcp: the server read {} bytes in all", total);
    println!("tcp: and now the client may write again: {}", write(client, b"x"));
    close(client);
    close(server);
    close(listener);
    u64::from(taken != total)
}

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

fn refused() -> u64 {
    let fd = stream_socket() as u64;
    println!(
        "tcp: connect to 127.0.0.1 port 9: {}",
        connect(fd, address(LOOPBACK, 9))
    );
    println!(
        "tcp: and again on the same socket: {}",
        connect(fd, address(LOOPBACK, 9))
    );
    let result = connect(fd, address([10, 0, 2, 2], 1));
    println!(
        "tcp: connect to 10.0.2.2 port 1 (QEMU, and the host behind it): {}",
        result
    );
    close(fd);
    0
}

fn quick() -> u64 {
    let Some((listener, client, server)) = pair(7110, false) else {
        return 1;
    };
    let mut buffer = [0u8; 8];
    write(client, b"ping");
    let got = read(server, &mut buffer);
    write(server, b"PONG");
    let back = read(client, &mut buffer[4..]);
    close(client);
    close(server);
    close(listener);
    u64::from(got != 4 || back != 4 || &buffer != b"pingPONG")
}

fn noroute() -> u64 {
    let fd = stream_socket() as u64;
    println!(
        "tcp: connect to 10.0.2.77 (nobody has it): {}",
        connect(fd, address([10, 0, 2, 77], 7))
    );
    0
}

fn backlog() -> u64 {
    let listener = stream_socket() as u64;
    bind(listener, 7104);
    println!("tcp: listen with room for 1: {}", listen(listener, 1));
    let first = stream_socket() as u64;
    let second = stream_socket() as u64;
    println!(
        "tcp: the first client connects: {}",
        connect(first, address(LOOPBACK, 7104))
    );
    set_timeout(second, 300);
    println!(
        "tcp: the second finds no room, and gives up after 300 ms: {}",
        connect(second, address(LOOPBACK, 7104))
    );
    let taken = accept(listener).map(|_| ());
    println!("tcp: accept takes the first: {:?}", taken);
    set_timeout(second, 0);
    println!(
        "tcp: the second tries again, and now there is room: {}",
        connect(second, address(LOOPBACK, 7104))
    );
    let again = accept(listener).map(|_| ());
    println!("tcp: and accept takes it: {:?}", again);
    0
}

fn timeout() -> u64 {
    let listener = stream_socket() as u64;
    bind(listener, 7102);
    listen(listener, 2);
    set_timeout(listener, 100);
    let result = accept(listener);
    println!("tcp: accept with a timeout of 100 ms: {:?}", result.map(|_| ()));
    0
}

fn block() -> u64 {
    let listener = stream_socket() as u64;
    bind(listener, 7103);
    listen(listener, 2);
    println!("tcp: waiting in accept");
    let result = accept(listener);
    println!("tcp: accept gave {:?}", result.map(|_| ()));
    1
}

fn bad() -> u64 {
    let udp = socket() as u64;
    let fresh = stream_socket() as u64;
    println!("tcp: listen on a datagram socket: {}", listen(udp, 1));
    println!(
        "tcp: sendto on a stream socket: {}",
        sendto(fresh, b"x", address(LOOPBACK, 9))
    );
    println!("tcp: recvfrom on a stream socket: {:?}", recvfrom(fresh, &mut [0u8; 4]));
    let mut buffer = [0u8; 16];
    println!(
        "tcp: read, write, shutdown on a socket that is not connected: {} {} {}",
        read(fresh, &mut buffer),
        write(fresh, b"x"),
        shutdown(fresh)
    );
    println!("tcp: listen without a port: {}", listen(fresh, 1));
    println!("tcp: accept on a socket that does not listen: {:?}", accept(fresh));
    println!("tcp: connect to port 0: {}", connect(fresh, address(LOOPBACK, 0)));
    println!("tcp: connect with bad address bits: {}", connect(fresh, 1 << 50));
    println!("tcp: bind 7200: {}", bind(fresh, 7200));
    let other = stream_socket() as u64;
    println!("tcp: bind the same port on another: {}", bind(other, 7200));
    println!("tcp: listen with backlog 100: {}", listen(fresh, 100));
    println!(
        "tcp: connect on a listener: {}",
        connect(fresh, address(LOOPBACK, 7200))
    );
    println!(
        "tcp: accept from nowhere in memory: {}",
        ulib::syscall(ulib::ACCEPT, fresh, 8, 0, 0)
    );
    // a connection, to look at the calls on it
    let client = other;
    let connected = connect(client, address(LOOPBACK, 7200));
    let Ok((server, _)) = accept(fresh) else {
        println!("tcp: the connection did not come");
        return 1;
    };
    println!(
        "tcp: connect {}, connect again: {}",
        connected,
        connect(client, address(LOOPBACK, 7200))
    );
    println!(
        "tcp: read into nowhere: {}",
        ulib::syscall(ulib::READ, client, 8, 16, 0)
    );
    println!(
        "tcp: write from nowhere: {}",
        ulib::syscall(ulib::WRITE, client, 8, 16, 0)
    );
    println!("tcp: shutdown(2): {}", ulib::syscall(ulib::SHUTDOWN, client, 2, 0, 0));
    println!("tcp: write 5 bytes: {}", write(client, b"hello"));
    println!("tcp: shutdown: {}, again: {}", shutdown(client), shutdown(client));
    println!("tcp: write after shutdown: {}", write(client, b"x"));
    let count = read(server, &mut buffer);
    let text = core::str::from_utf8(&buffer[..count.max(0) as usize]).unwrap_or("?");
    println!("tcp: server read {:?}", text);
    println!("tcp: and then {}", read(server, &mut [0u8; 16]));
    println!("tcp: the server still writes: {}", write(server, b"ok"));
    // the table of descriptors: a stream socket is a descriptor like any other
    let copy = ulib::syscall(ulib::DUP, client, 0, 0, 0);
    println!(
        "tcp: dup of the client: {}, close it: {}, the client still reads {:?}",
        copy,
        close(copy as u64),
        {
            let n = read(client, &mut buffer);
            core::str::from_utf8(&buffer[..n.max(0) as usize]).unwrap_or("?")
        }
    );
    sleep(0);
    0
}
