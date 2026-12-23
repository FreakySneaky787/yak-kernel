//! `upper` (chapter 27): a filter. Reads descriptor 0 to its end, writes everything to descriptor 1 in capital letters.
//! It does not know whether its input is the keyboard, a file or another program - that is the shell's business.

#![no_std]
#![no_main]

use ulib::{entry, read, write};

entry!(main);

fn main(_args: &str) -> u64 {
    let mut buffer = [0u8; 256];
    loop {
        let count = read(0, &mut buffer);
        if count < 0 {
            return 1; // an error: no input
        }
        if count == 0 {
            return 0; // the end of the input
        }
        let part = &mut buffer[..count as usize];
        part.make_ascii_uppercase();
        let mut rest = &part[..];
        while !rest.is_empty() {
            let taken = write(1, rest);
            if taken <= 0 {
                return 2; // nobody reads our output any more
            }
            rest = &rest[taken as usize..];
        }
    }
}
