//! The shell, as a program (chapter 26): print a prompt, read a line from the keyboard, split it into words, start the
//! program the first word names, wait for it, say how it ended - and again. `exit` ends the shell.
//!
//! Chapter 27 adds what connects programs: `a | b` (the output of `a` is the input of `b`), `a < file`, `a > file` and
//! `a >> file`. The shell has no `fork`: to start a program with another input or output, it puts the pipe or the file
//! on its *own* descriptor 0 or 1 with `dup2`, starts the program - which gets copies of 0, 1 and 2 - and puts its
//! own descriptors back.

#![no_std]
#![no_main]

use ulib::{
    OPEN_APPEND, OPEN_CREATE, OPEN_READ, OPEN_TRUNCATE, OPEN_WRITE, close, dup, dup2, entry, foreground, open, pipe,
    print, println, read, spawn, wait,
};

entry!(main);

/// The longest line the kernel hands out is 72 characters and a newline (the same limit as the kernel's shell).
const MAX_LINE: usize = 128;
const MAX_WORDS: usize = 16;
/// `a | b | c | d`: at most four programs in one line.
const MAX_STAGES: usize = 4;

const ENOENT: i64 = 2;
const E2BIG: i64 = 7;
const ENOEXEC: i64 = 8;
const ENOMEM: i64 = 12;
const EISDIR: i64 = 21;
const EMFILE: i64 = 24;

/// The words of a line: their bytes one behind the other in `bytes`, and where each one is.
struct Words {
    bytes: [u8; MAX_LINE],
    len: usize,
    ends: [usize; MAX_WORDS],
    /// Whether a word had quotes in it: `"|"` is a word, `|` is an operator.
    quoted: [bool; MAX_WORDS],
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
            quoted: [false; MAX_WORDS],
            count: 0,
        };
        let (mut in_word, mut quoted, mut had_quotes) = (false, false, false);
        for &byte in line.as_bytes() {
            match byte {
                b'"' => {
                    quoted = !quoted;
                    in_word = true;
                    had_quotes = true;
                }
                b' ' if !quoted => {
                    if in_word {
                        words.end_word(had_quotes)?;
                        in_word = false;
                        had_quotes = false;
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
            words.end_word(had_quotes)?;
        }
        Ok(words)
    }

    fn end_word(&mut self, had_quotes: bool) -> Result<(), &'static str> {
        if self.count == MAX_WORDS {
            return Err("too many words");
        }
        self.quoted[self.count] = had_quotes;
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

    /// Word number `index` if it is the operator `operator` - a word with quotes in it never is.
    fn is(&self, index: usize, operator: &str) -> bool {
        index < self.count && !self.quoted[index] && self.get(index) == operator
    }
}

/// One program of a line: its name, its arguments (one string, a space between the words), and where its input comes from
/// and its output goes to, if not from and to the shell's own.
struct Stage {
    command: [u8; MAX_LINE],
    command_len: usize,
    args: [u8; MAX_LINE],
    args_len: usize,
    /// The file after `<` or `>`/`>>`: the index of its word (and whether `>>`).
    input: Option<usize>,
    output: Option<(usize, bool)>,
}

impl Stage {
    fn new() -> Stage {
        Stage {
            command: [0; MAX_LINE],
            command_len: 0,
            args: [0; MAX_LINE],
            args_len: 0,
            input: None,
            output: None,
        }
    }

    fn command(&self) -> &str {
        core::str::from_utf8(&self.command[..self.command_len]).unwrap_or("")
    }

    fn args(&self) -> &str {
        core::str::from_utf8(&self.args[..self.args_len]).unwrap_or("")
    }

    /// The next word is the command, or - if the command is there - an argument.
    fn add(&mut self, word: &str) {
        if self.command_len == 0 {
            self.command[..word.len()].copy_from_slice(word.as_bytes());
            self.command_len = word.len();
        } else {
            if self.args_len > 0 {
                self.args[self.args_len] = b' ';
                self.args_len += 1;
            }
            self.args[self.args_len..self.args_len + word.len()].copy_from_slice(word.as_bytes());
            self.args_len += word.len();
        }
    }
}

/// The line as programs: `a args < in | b | c > out`. Words with quotes are never operators. A line without `|`, `<`
/// and `>` is one stage - the case of chapter 26.
fn parse(words: &Words, stages: &mut [Stage; MAX_STAGES]) -> Result<usize, &'static str> {
    let mut count = 0;
    let mut index = 0;
    while index < words.count {
        if words.is(index, "|") {
            if stages[count].command_len == 0 {
                return Err("nothing to the left of |");
            }
            count += 1;
            if count == MAX_STAGES {
                return Err("too many programs in one line");
            }
        } else if words.is(index, "<") || words.is(index, ">") || words.is(index, ">>") {
            let append = words.is(index, ">>");
            let input = words.is(index, "<");
            index += 1;
            if index >= words.count || words.is(index, "|") || words.is(index, "<") || words.is(index, ">") {
                return Err("a file name is missing");
            }
            if input {
                stages[count].input = Some(index);
            } else {
                stages[count].output = Some((index, append));
            }
        } else {
            stages[count].add(words.get(index));
        }
        index += 1;
    }
    if stages[count].command_len == 0 {
        return Err(if count == 0 {
            "nothing to run"
        } else {
            "nothing to the right of |"
        });
    }
    Ok(count + 1)
}

/// What a number from `spawn` says (the Linux numbers of chapter 22).
fn why(error: i64) -> &'static str {
    match -error {
        ENOENT => "no such program",
        ENOEXEC => "not a program",
        EISDIR => "is a directory",
        E2BIG => "too many arguments",
        ENOMEM => "out of memory",
        EMFILE => "too many open files",
        _ => "cannot be started",
    }
}

/// How a child ended, as `wait` says: its exit code, or 0x100 plus the number of the CPU exception that ended it.
fn report(status: i64) {
    match status {
        0 => {}
        1..=0xFF => println!("[exit {}]", status),
        0x200.. => {
            let name = match status - 0x200 {
                2 => "interrupt",
                9 => "kill",
                10 => "user signal 1",
                15 => "terminate",
                _ => "signal",
            };
            println!("[ended by a signal: {} ({})]", name, status - 0x200);
        }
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

/// The file for a program: `/bin/<name>`, or the name itself if it has a `/`.
fn program_path<'a>(command: &str, buffer: &'a mut [u8; 64]) -> Option<&'a str> {
    let mut put = 0;
    for part in [if command.contains('/') { "" } else { "/bin/" }, command] {
        if put + part.len() > buffer.len() {
            return None;
        }
        buffer[put..put + part.len()].copy_from_slice(part.as_bytes());
        put += part.len();
    }
    core::str::from_utf8(&buffer[..put]).ok()
}

/// Opens `name` (from word `index`) and makes it descriptor `fd` of the shell, for the program that is started next.
fn redirect(words: &Words, index: usize, flags: u64, fd: u64) -> bool {
    let name = words.get(index);
    let opened = open(name, flags);
    if opened < 0 {
        let reason = if opened == -ENOENT { "no such file" } else { why(opened) };
        println!("sh: {}: {}", name, reason);
        return false;
    }
    dup2(opened as u64, fd);
    close(opened as u64);
    true
}

/// Runs the `count` stages as one line: every program but the last has a pipe as its output, every one but the first
/// the read end of the pipe before it as its input. Then the shell waits for all of them, in the order of the line.
///
/// For each program the shell changes its own descriptors 0 and 1, starts the program - which gets copies - and puts
/// them back (`saved_input` and `saved_output` are copies of the shell's own).
fn run_pipeline(words: &Words, stages: &[Stage; MAX_STAGES], count: usize) {
    let (saved_input, saved_output) = (dup(0), dup(1));
    if saved_input < 0 || saved_output < 0 {
        println!("sh: too many open files");
        for saved in [saved_input, saved_output] {
            if saved >= 0 {
                close(saved as u64);
            }
        }
        return;
    }
    let (saved_input, saved_output) = (saved_input as u64, saved_output as u64);
    let mut pids = [0u64; MAX_STAGES];
    let mut started = 0;
    // the read end of the pipe the program before this one writes to: its input
    let mut upstream: Option<u64> = None;
    for (number, stage) in stages[..count].iter().enumerate() {
        let mut ok = true;
        if let Some(read_end) = upstream.take() {
            dup2(read_end, 0);
            close(read_end);
        }
        if number + 1 < count {
            match pipe() {
                Ok((read_end, write_end)) => {
                    dup2(write_end, 1);
                    close(write_end);
                    upstream = Some(read_end);
                }
                Err(error) => {
                    println!("sh: no pipe: {}", why(error));
                    ok = false;
                }
            }
        }
        // a file wins over a pipe: `a < in` for the first program, `b > out` for the last
        if let Some(index) = stage.input {
            ok = ok && redirect(words, index, OPEN_READ, 0);
        }
        if let Some((index, append)) = stage.output {
            let flags = OPEN_WRITE | OPEN_CREATE | if append { OPEN_APPEND } else { OPEN_TRUNCATE };
            ok = ok && redirect(words, index, flags, 1);
        }
        let mut buffer = [0u8; 64];
        let pid = match program_path(stage.command(), &mut buffer) {
            Some(path) if ok => spawn(path, stage.args()),
            Some(_) => -1,
            None => {
                println!("sh: {}: the name is too long", stage.command());
                -1
            }
        };
        // the shell is itself again, whatever happened: the child keeps its copies
        dup2(saved_input, 0);
        dup2(saved_output, 1);
        if pid < 0 {
            if ok {
                println!("sh: {}: {}", stage.command(), why(pid));
            }
            break;
        }
        pids[started] = pid as u64;
        started += 1;
    }
    if let Some(read_end) = upstream {
        close(read_end); // the program that should have read it was not started
    }
    close(saved_input);
    close(saved_output);
    // first all of them, then what happened to each: the programs' own output is all there by then, and a program that
    // has not ended yet cannot write between the reports
    // while it waits, Ctrl+C goes to the programs it started - not to the shell (chapter 28)
    foreground(true);
    let mut statuses = [0i64; MAX_STAGES];
    for (status, &pid) in statuses.iter_mut().zip(&pids[..started]) {
        *status = wait(pid);
    }
    foreground(false);
    for &status in &statuses[..started] {
        report(status);
    }
}

fn help() {
    println!(
        "sh: a word starts the program /bin/<word> (or the path, if it has a /) with the other words as arguments"
    );
    println!("    a | b  the output of a is the input of b    a < f  input from the file f");
    println!("    a > f  output into f (a new file)   a >> f  output at the end of f");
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
        // the two builtins are programs that do not exist: only as the whole line
        if words.count <= 2 && !words.quoted[0] {
            match words.get(0) {
                "exit" => return words.get(1).parse().unwrap_or(0),
                "help" if words.count == 1 => {
                    help();
                    continue;
                }
                _ => {}
            }
        }
        let mut stages = [Stage::new(), Stage::new(), Stage::new(), Stage::new()];
        match parse(&words, &mut stages) {
            Ok(count) => run_pipeline(&words, &stages, count),
            Err(problem) => println!("sh: {}", problem),
        }
    }
}
