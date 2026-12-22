//! `stubborn` (chapter 28): ignores `SIGINT` and `SIGTERM`, then spins. Only `SIGKILL` ends it - the signal that no program
//! can ignore.

#![no_std]
#![no_main]

use ulib::{SIGINT, SIGTERM, entry, ignore};

entry!(main);

fn main(_args: &str) -> u64 {
    ignore(SIGINT, true);
    ignore(SIGTERM, true);
    loop {
        core::hint::spin_loop();
    }
}
