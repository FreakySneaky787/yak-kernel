//! The shell, as a program (chapter 26): print a prompt, read a line from the keyboard, split it into words, start the
//! program the first word names, wait for it, say how it ended - and again. `exit` ends the shell.

#![no_std]
#![no_main]

use ulib::{entry, print, println, read, spawn, wait};

entry!(main);

/// The longest line the kernel hands out is 72 characters and a newline (the same limit as the kernel's shell).
const MAX_LINE: usize = 128;
const MAX_WORDS: usize = 16;

const ENOENT: i64 = 2;
const E2BIG: i64 = 7;
const ENOEXEC: i64 = 8;
const ENOMEM: i64 = 12;
const EISDIR: i64 = 21;

/// The words of a line: their bytes one behind the other in `bytes`, and where each one is.
struct Words {
    bytes: [u8; MAX_LINE],
    len: usize,
    ends: [usize; MAX_WORDS],
    count: usize,
}

impl Words {
    /// Splits `line` at spaces. Between double quotes a space belongs to the word - and `""` is a word with nothing in
    /// it. The quotes themselves are not part of the words.
    fn split(line: &str) -> Result<Words, &'static str> {
        let mut words = Words {
            bytes: [0; MAX_LINE],
            len: 0,
            ends: [0; MAX_WORDS],
            count: 0,
        };
        let (mut in_word, mut quoted) = (false, false);
        for &byte in line.as_bytes() {
            match byte {
                b'"' => {
                    quoted = !quoted;
                    in_word = true;
                }
                b' ' if !quoted => {
                    if in_word {
                        words.end_word()?;
                        in_word = false;
                    }
                }
                _ => {
                    words.bytes[words.len] = byte;
                    words.len += 1;
                    in_word = true;
                }
            }
        }
        if quoted {
            return Err("a quote is not closed");
        }
        if in_word {
            words.end_word()?;
        }
        Ok(words)
    }

    fn end_word(&mut self) -> Result<(), &'static str> {
        if self.count == MAX_WORDS {
            return Err("too many words");
        }
        self.ends[self.count] = self.len;
        self.count += 1;
        Ok(())
    }

    /// Word number `index`; "" if the line has no such word (`exit` has no number, for one).
    fn get(&self, index: usize) -> &str {
        if index >= self.count {
            return "";
        }
        let start = if index == 0 { 0 } else { self.ends[index - 1] };
        core::str::from_utf8(&self.bytes[start..self.ends[index]]).unwrap_or("")
    }
}

/// What a number from `spawn` says (the Linux numbers of chapter 22).
fn why(error: i64) -> &'static str {
    match -error {
        ENOENT => "no such program",
        ENOEXEC => "not a program",
        EISDIR => "is a directory",
        E2BIG => "too many arguments",
        ENOMEM => "out of memory",
        _ => "cannot be started",
    }
}

/// How a child ended, as `wait` says: its exit code, or 0x100 plus the number of the CPU exception that ended it.
fn report(status: i64) {
    match status {
        0 => {}
        1..=0xFF => println!("[exit {}]", status),
        _ => {
            let name = match status - 0x100 {
                0 => "divide error",
                6 => "invalid opcode",
                13 => "general protection fault",
                14 => "page fault",
                _ => "exception",
            };
            println!("[ended by the CPU: {} ({})]", name, status - 0x100);
        }
    }
}

/// Starts `command` with `args` and waits for it.
fn run(command: &str, args: &str) {
    let mut path = [0u8; 64];
    let mut put = 0;
    for part in [if command.contains('/') { "" } else { "/bin/" }, command] {
        if put + part.len() > path.len() {
            println!("sh: {}: the name is too long", command);
            return;
        }
        path[put..put + part.len()].copy_from_slice(part.as_bytes());
        put += part.len();
    }
    let path = core::str::from_utf8(&path[..put]).unwrap_or("");
    let pid = spawn(path, args);
    if pid < 0 {
        println!("sh: {}: {}", command, why(pid));
        return;
    }
    report(wait(pid as u64));
}

fn help() {
    println!(
        "sh: a word starts the program /bin/<word> (or the path, if it has a /) with the other words as arguments"
    );
    println!("    \"a b\" is one word, help shows this, exit [code] ends the shell");
}

fn main(_args: &str) -> u64 {
    let mut line = [0u8; MAX_LINE];
    loop {
        print!("sh> ");
        let count = read(0, &mut line);
        if count <= 0 {
            return 1;
        }
        let Ok(text) = core::str::from_utf8(&line[..count as usize]) else {
            println!("sh: the line is not text");
            continue;
        };
        let words = match Words::split(text.trim_end_matches('\n')) {
            Ok(words) => words,
            Err(problem) => {
                println!("sh: {}", problem);
                continue;
            }
        };
        if words.count == 0 {
            continue;
        }
        match words.get(0) {
            "exit" => return words.get(1).parse().unwrap_or(0),
            "help" => help(),
            command => {
                // the other words are the program's arguments: one string, a space between the words
                let mut args = [0u8; MAX_LINE];
                let mut put = 0;
                for index in 1..words.count {
                    if index > 1 {
                        args[put] = b' ';
                        put += 1;
                    }
                    let word = words.get(index).as_bytes();
                    args[put..put + word.len()].copy_from_slice(word);
                    put += word.len();
                }
                run(command, core::str::from_utf8(&args[..put]).unwrap_or(""));
            }
        }
    }
}
