//! `spin` (chapter 28): a program that never ends - a loop that makes no system call. Only a signal can stop it; the timer
//! interrupt that finds it in ring 3 is what delivers the signal.

#![no_std]
#![no_main]

use ulib::{entry, println};

entry!(main);

fn main(_args: &str) -> u64 {
    println!("spin: running - Ctrl+C ends it");
    loop {
        core::hint::spin_loop();
    }
}
