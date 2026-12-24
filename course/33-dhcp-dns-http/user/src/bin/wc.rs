//! `wc` (chapter 27): counts what comes in on descriptor 0 - lines, words and bytes - and prints `lines words bytes`.

#![no_std]
#![no_main]

use ulib::{entry, println, read};

entry!(main);

fn main(_args: &str) -> u64 {
    let (mut lines, mut words, mut bytes) = (0u64, 0u64, 0u64);
    let mut in_word = false;
    let mut buffer = [0u8; 256];
    loop {
        let count = read(0, &mut buffer);
        if count < 0 {
            return 1;
        }
        if count == 0 {
            break; // the end of the input
        }
        for &byte in &buffer[..count as usize] {
            bytes += 1;
            if byte == b'\n' {
                lines += 1;
            }
            let space = byte == b' ' || byte == b'\n' || byte == b'\t';
            if in_word && space {
                words += 1;
            }
            in_word = !space;
        }
    }
    if in_word {
        words += 1; // the last word has no space behind it
    }
    println!("{} {} {}", lines, words, bytes);
    0
}
