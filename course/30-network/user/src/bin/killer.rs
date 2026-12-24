//! `killer [program [signal]]` (chapter 28): starts a program (`spin` without an argument), sends it a signal (15, `SIGTERM`,
//! without one) after a short while, waits for it and says how it ended. It sends `SIGKILL` as a second signal in any case -
//! a program that ignored the first is ended by it, and for one that is gone already it does nothing.

#![no_std]
#![no_main]

use ulib::{SIGKILL, SIGTERM, entry, kill, println, sleep, spawn, wait};

entry!(main);

fn main(args: &str) -> u64 {
    let mut words = args.split(' ').filter(|word| !word.is_empty());
    let program = words.next().unwrap_or("spin");
    let signal: u64 = words.next().and_then(|word| word.parse().ok()).unwrap_or(SIGTERM);
    let mut path = [0u8; 40];
    let name = [b"/bin/".as_slice(), program.as_bytes()].concat_into(&mut path);
    let pid = spawn(name, "");
    if pid < 0 {
        println!("killer: cannot start {}", program);
        return 1;
    }
    // give the child time to start - and to say what it ignores
    sleep(200);
    println!("killer: signal {} to {}", signal, program);
    kill(pid as u64, signal);
    sleep(100);
    // a program that ignored the signal is still there: the signal nobody can ignore
    if signal != SIGKILL {
        println!("killer: and, to be sure, signal {} to {}", SIGKILL, program);
        kill(pid as u64, SIGKILL);
    }
    let status = wait(pid as u64);
    if status >= 0x200 {
        println!("killer: {} ended by signal {}", program, status - 0x200);
    } else {
        println!("killer: {} ended with status {}", program, status);
    }
    0
}

/// Pieces of text into a buffer, as one string - there is no heap here.
trait ConcatInto {
    fn concat_into<'a>(&self, buffer: &'a mut [u8]) -> &'a str;
}

impl ConcatInto for [&[u8]] {
    fn concat_into<'a>(&self, buffer: &'a mut [u8]) -> &'a str {
        let mut put = 0;
        for part in self {
            let room = buffer.len() - put;
            let take = part.len().min(room);
            buffer[put..put + take].copy_from_slice(&part[..take]);
            put += take;
        }
        core::str::from_utf8(&buffer[..put]).unwrap_or("")
    }
}
