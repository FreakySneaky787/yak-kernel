//! `count N` (chapter 27): writes the numbers 1 to N, one to a line (10 without an argument) - something to put into a
//! pipe. With a large N it writes more than a pipe holds, and has to wait for its reader.

#![no_std]
#![no_main]

use ulib::{entry, write};

entry!(main);

fn main(args: &str) -> u64 {
    let last: u64 = if args.is_empty() { 10 } else { args.parse().unwrap_or(0) };
    for number in 1..=last {
        // the number as digits, from the back of a small buffer
        let mut line = [b'\n'; 24];
        let mut at = line.len() - 1;
        let mut rest = number;
        while rest > 0 {
            at -= 1;
            line[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
        }
        let mut text = &line[at..];
        while !text.is_empty() {
            let taken = write(1, text);
            if taken <= 0 {
                return 1; // nobody reads our output any more
            }
            text = &text[taken as usize..];
        }
    }
    0
}
