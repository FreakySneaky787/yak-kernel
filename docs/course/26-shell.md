# 26 – The shell as a program

**Goal:** move the shell out of the kernel: a program in ring 3 that reads a line the user types, starts the program the line
names, waits for it and says how it ended.
**You end up with:** `read(0, …)` – one edited line from the keyboard – the first programs written in **Rust** (a small `user/`
crate with the system calls, `print!` and the start of a program), the shell `/bin/sh`, and a test disk that carries both
the assembler programs of the last chapters and the Rust ones. Part VI continues.
**Code:** [`course/26-shell/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/26-shell)
(chapter 25 plus `user/` – `Cargo.toml`, `linker.ld`, `src/lib.rs`, `src/bin/sh.rs` –; `files.rs` reads the keyboard for
descriptor 0; `Makefile` and `mkdisk.sh` build and copy the Rust programs; `console.rs`, `paging.rs` and `pmm.rs` carry the fixes
of bugs #34 and #35, see below)
**What changed:** `diff -ru course/25-processes course/26-shell` (in the repository) shows every line this chapter adds.

## Background: a shell is a program like any other
Until now the shell was part of the kernel: `shell.rs` reads keys, splits a line and calls a function in the kernel – `run
/bin/hello` is one of its commands. A shell does not need any of that. All it does is: print a prompt, read a line, split it
into words, start a program, wait for it, say how it ended – and again. Chapters 20 to 25 gave us everything but the first
half of "read a line": a program that **reads**.

What `read(0, buffer, length)` does is chosen by what descriptor 0 is: until now nothing (it returned 0 – the end), now the
keyboard. The kernel does what a terminal does for a Unix program in its *canonical mode*: it collects the keys of one
line, **echoes** them as they are typed, lets Backspace erase, and hands the line over when the user presses Enter – with the
newline at its end. The program sees no single key, and no half line.

What this chapter does not have, and the shell therefore does not:
- **no end of input.** The keyboard decoder of chapter 7 knows letters, Enter and Backspace – no Ctrl, so no Ctrl+D. A program
  that reads leaves with `exit` or is stopped; chapter 28 adds signals.
- **no `cd`.** There is no working directory: a path is always complete (chapter 22). So the shell finds a program as
  `/bin/<word>` – or uses the word as the path if it contains a `/`.
- **no redirection and no pipes** – the programs have no standard input to redirect to yet. That is chapter 27.
- **one reader at a time.** The line goes to whoever asks first; two programs that read at once would each get some keys.

## Step 1: descriptor 0 is the keyboard (`files.rs`)
The kernel already has everything: `keyboard::read_key` (a thread that waits for a key is blocked and woken by the interrupt,
chapter 13), and the `LineEditor` of the kernel's own shell – a small state machine that takes keys, echoes and erases. `read`
sends descriptor 0 to a function of its own:

```rust,file=kernel/src/files.rs
    if fd == 0 {
        return read_console(address, length);
    }
```

The function keeps what was typed and not yet taken, because a program may ask for less than a line:

```rust,file=kernel/src/files.rs
/// What the user has typed and no `read(0)` has taken yet: the rest of a line. A `read` that asks for less than the
/// line hands out a piece and leaves the rest for the next call.
static TYPED: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// The echo of the keys the user types goes to the console like a program's own output.
struct Echo;

impl Write for Echo {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        user::console_write(text.as_bytes());
        Ok(())
    }
}
```

```rust,file=kernel/src/files.rs
/// `read(0, buffer, length)`: one line, with the newline, from the keyboard. The call waits (the thread blocks, the
/// keyboard handler wakes it) until the user has pressed Enter; what the user types is shown as it is typed, and
/// Backspace erases - the same `LineEditor` as the kernel's shell. A line longer than `length` is handed out in
/// pieces. There is no end of input: the keyboard does not close. (One reader at a time: two programs that read
/// at once would each get some of the keys.)
fn read_console(address: u64, length: u64) -> Outcome {
    let length = length.min(MAX_IO);
    // the buffer is checked *before* the wait: a call that fails must not eat the line
    let buffer = user::user_bytes_mut(address, length).ok_or(EFAULT)?;
    if buffer.is_empty() {
        return Ok(0);
    }
    if TYPED.lock().is_empty() {
        let mut editor = LineEditor::new();
        let line = loop {
            if let Some(line) = editor.feed(keyboard::read_key(), &mut Echo) {
                break line;
            }
        };
        let mut typed = TYPED.lock();
        typed.extend_from_slice(line.as_bytes());
        typed.push(b'\n');
    }
    let mut typed = TYPED.lock();
    let count = buffer.len().min(typed.len());
    buffer[..count].copy_from_slice(&typed[..count]);
    typed.drain(..count);
    Ok(count as u64)
}
```

Two details are the same kind of thing as the rules of chapter 22:
- **The buffer is checked first.** A call that fails changes nothing – and that includes the *wait*: a call with a pointer into
  the kernel must come back at once, not after somebody has typed a line. (The test for it has nobody type, and a counter-check
  waits for ever.)
- **A short buffer gets the line in pieces.** A `read` for two bytes of "hello\n" returns "he"; the next one returns "llo\n"
  without anybody typing again.

The echo goes where a program's own output goes, to the console (`user::console_write`) – and into the `OUTPUT` that the tests
read, so a test sees the screen as a user would.

## Step 2: programs in Rust (`user/`)
An assembler program of the last chapters is a page of instructions – fine for `echo`, which only writes its arguments; a shell
that splits a line, finds the program and says how it ended is not. So the programs from here on are Rust: a **second crate**
beside the kernel, built for its own target. Nothing of the kernel is in it – a program and the kernel only meet at `int 0x80`.

```toml,file=user/Cargo.toml
[package]
name = "user"
version = "0.1.0"
edition = "2024"
license = "GPL-3.0-or-later"

# The little library every program of the course links against (system calls, print!, _start) ...
[lib]
name = "ulib"
test = false
bench = false

# ... and the programs: every file src/bin/NAME.rs becomes /bin/NAME on the test disk

[profile.dev]
panic = "abort"

[profile.release]
panic = "abort"
opt-level = "s"
```

`ulib` is the library every program links against; every file `src/bin/NAME.rs` becomes a program. How it is built:

```toml,file=user/.cargo/config.toml
# Programs have a target of their own (x86_64-yak-user.json): no operating system, no libc, linked low (small code
# model), with SSE2 floating point - the kernel keeps the FPU registers apart per thread since chapter 24.
# `core` is built from source for it (needs the rust-src component, which rust-toolchain.toml asks for).
[build]
target = "x86_64-yak-user.json"
rustflags = ["-C", "link-arg=-Tlinker.ld", "-C", "link-arg=-zmax-page-size=0x1000"]

[unstable]
build-std = ["core"]
build-std-features = ["compiler-builtins-mem"]
json-target-spec = true
```

- **its own target** (`x86_64-yak-user.json`): like `x86_64-unknown-none` – no operating system, no libc – but with SSE2 hardware
  floating point (the scheduler keeps the registers of every thread apart since chapter 24) and a small code model: programs are
  linked at `0x400000`, not in the top 2 GiB like the kernel;
- **`build-std = ["core"]`**: there is no ready-made `core` for a target that did not exist yesterday, so cargo compiles it from
  source (that is what the `rust-src` component of `rust-toolchain.toml` is for). No `alloc`: the shell needs no heap, and a program that
  has none loads faster. The first build compiles `core` and takes about 20 seconds here;
- **the linker script** puts the program where the loader of chapter 21 wants it:

```text,file=user/linker.ld
OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

PHDRS
{
    code PT_LOAD FLAGS(5); /* R X */
    data PT_LOAD FLAGS(6); /* R W */
}

SECTIONS
{
    . = 0x400000;
    .text   : { *(.text._start) *(.text .text.*) } :code
    .rodata : { *(.rodata .rodata.*) } :code

    . = ALIGN(0x1000);
    .data : { *(.data .data.*) } :data
    .bss  : { *(.bss .bss.* COMMON) } :data

    /DISCARD/ : { *(.note .note.* .comment .eh_frame*) }
}
```

A program with nothing writable has an empty data segment; the loader skips segments of size 0 (chapter 21), so this is fine.

The library is short. A system call is `int 0x80` with the number in `RAX` and up to four arguments in `RDI`, `RSI`, `RDX`
and `R10` – exactly what the kernel's dispatch of chapter 25 expects:

```rust,file=user/src/lib.rs
#[inline(always)]
pub fn syscall(number: u64, a: u64, b: u64, c: u64, d: u64) -> i64 {
    let result: i64;
    unsafe {
        asm!("int 0x80", inlateout("rax") number as i64 => result, in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d,
             options(nostack));
    }
    result
}
```

and the calls the shell needs are one line each:

```rust,file=user/src/lib.rs
/// Writes `bytes` to `fd` (1 and 2: the console); how many were taken, or an error.
pub fn write(fd: u64, bytes: &[u8]) -> i64 {
    syscall(WRITE, fd, bytes.as_ptr() as u64, bytes.len() as u64, 0)
}
```

```rust,file=user/src/lib.rs
/// Reads at most `buffer.len()` bytes from `fd` (0: one line from the keyboard).
pub fn read(fd: u64, buffer: &mut [u8]) -> i64 {
    syscall(READ, fd, buffer.as_mut_ptr() as u64, buffer.len() as u64, 0)
}
```

```rust,file=user/src/lib.rs
/// Starts the program in the file `path` with `args` as its arguments; its process number, or an error.
pub fn spawn(path: &str, args: &str) -> i64 {
    syscall(
        SPAWN,
        path.as_ptr() as u64,
        path.len() as u64,
        args.as_ptr() as u64,
        args.len() as u64,
    )
}
```

```rust,file=user/src/lib.rs
/// Waits for the child `pid`: how it ended (its exit code, or 0x100 + the number of the CPU exception that ended it).
pub fn wait(pid: u64) -> i64 {
    syscall(WAIT, pid, 0, 0, 0)
}
```

**Starting a program.** The kernel starts a program with `RDI` = the address and `RSI` = the length of its arguments (chapter 25) –
a small assembler stub turns that into a function call, `ulib_start(arguments, length)`, which calls the program's `main`.
Every program says which function that is with a macro, so that the library can find it:

```rust,file=user/src/lib.rs
global_asm!(
    ".section .text._start, \"ax\"",
    ".global _start",
    "_start:",
    "and rsp, -16",
    "call ulib_start",
    "ud2",
);
```

```rust,file=user/src/lib.rs
/// `entry!(main)` makes `fn main(args: &str) -> u64` the start of the program: it gets its arguments as one string
/// and the number it returns is how the program ends (the exit code).
#[macro_export]
macro_rules! entry {
    ($main:ident) => {
        #[unsafe(no_mangle)]
        pub fn ulib_main(args: &str) -> u64 {
            $main(args)
        }
    };
}
```

`and rsp, -16` is there because Rust's code expects a stack aligned to 16 bytes when it is called; the kernel starts a program
with the stack pointer at an address it chose, not one a compiler would. (A `main` that returns is a program that calls
`exit` with what it returned – the exit code.)

## Step 3: the shell (`user/src/bin/sh.rs`)
First a line becomes words. The rules are the ones of the kernel's `words.rs` (chapter 11), and short: spaces separate words;
inside double quotes a space belongs to the word, and `""` is a word with nothing in it:

```rust,file=user/src/bin/sh.rs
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
```

The words are kept in one buffer, one behind the other, with the end of each: no heap, no `Vec`. `get(index)` gives a word – and the
empty string for an `index` the line does not have; that line of `get` is a **bug fix**, see "What can go wrong".

Starting a program is `spawn` and `wait` of chapter 25, and a sentence for the user:

```rust,file=user/src/bin/sh.rs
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
```

```rust,file=user/src/bin/sh.rs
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
```

`wait` returns what `Exit::status` made of it: the exit code of a program that called `exit`, or `0x100` plus the number of the CPU
exception that stopped it. So the shell can tell `[exit 42]` – the program decided that – from `[ended by the CPU: general
protection fault (13)]`. A program that ends with 0 says nothing.

The loop is the whole shell:

```rust,file=user/src/bin/sh.rs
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
```

`exit` ends the shell with the number after it (0 if there is none); `help` prints two lines; everything else is a program. The
other words are its arguments – as one string, a space between the words, the way `spawn` takes them.

## Step 4: the disk
`make programs` builds the assembler programs, `make user` the Rust ones; `make run` and `make test` do both first:

```make,file=Makefile
# The programs in Rust (chapter 26): every user/src/bin/NAME.rs becomes build/user/bin/NAME. cargo decides what needs
# building, so the target always runs it.
USER_BINS := $(notdir $(basename $(wildcard user/src/bin/*.rs)))

.PHONY: run test clean programs user

programs: $(PROGRAMS)

user:
	cd user && cargo build --release
	mkdir -p build/user/bin
	for name in $(USER_BINS); do cp user/target/x86_64-yak-user/release/$$name build/user/bin/$$name; done
```

`mkdisk.sh` copies both sets into `/bin` of the test disk:

```sh,file=mkdisk.sh
# ... and the programs in Rust of chapter 26 (`make user`)
if [ ! -d build/user/bin ]; then
    echo "mkdisk.sh: build/user/bin is missing - run \`make user\` (make run and make test do)" >&2
    exit 1
fi
mmd -i "$IMG" ::/bin
mcopy -i "$IMG" build/programs/* build/user/bin/* ::/bin/
```

Rust and assembler programs live side by side, and `spawn` does not know which is which: both are ELF files.

## The tests
`make test` runs 216 tests in the kernel (chapter 25: 207), eight of them new (and `an_empty_pair_of_quotes_is_a_word_with_nothing_in_it` was added after the exercises showed a gap in the tests, see `docs/exercises.md`) – six for descriptor 0 in `files.rs`, two for the shell in
`user.rs`. One existing test changed: the "bad calls" test read descriptor 0 and expected the end of input (0); now that read would
wait for a line, so it hands the keyboard a buffer in the kernel and expects `EFAULT`.

The tests need keys. `type_text` (in `keyboard.rs`, for tests only) types a string as the keyboard would send it – the scancodes of
each character, with Shift for capitals, `\n` for Enter and `\x08` for Backspace – by *asking the decoder* which code it turns into
which key, so the table of the layout exists only once:

```rust,file=kernel/src/keyboard.rs
/// Types `text` as the keyboard would send it (chapter 26): the codes of each character - Shift around a capital -
/// with `\n` as Enter and `\x08` as Backspace. Found by asking the decoder, so the table exists only once.
#[cfg(test)]
pub(crate) fn type_text(text: &str) {
    use crate::scancode::Decoder;
    for c in text.chars() {
        let key = match c {
            '\n' => Key::Enter,
            '\x08' => Key::Backspace,
            c => Key::Char(c),
        };
        let mut found = None;
        'search: for shift in [false, true] {
            for code in 1u8..0x40 {
                let mut decoder = Decoder::new();
                if shift {
                    decoder.feed(0x2A);
                }
                if decoder.feed(code) == Some(key) {
                    found = Some((shift, code));
                    break 'search;
                }
            }
        }
        let (shift, code) = found.expect("a key for every character the tests type");
        if shift {
            inject(0x2A);
        }
        inject(code);
        inject(code | 0x80);
        if shift {
            inject(0xAA);
        }
    }
}
```

- a program reads the line that was typed, with its newline, and the screen shows the echo;
- Backspace erases before the program sees the line, and the screen erases the same way (`x`, then `\x08 \x08`);
- a buffer of 2 bytes gets "he", the next read the rest – "llo\n" – and a read for 0 bytes does not wait;
- two lines typed at once are two reads;
- a read with a buffer in the kernel, or at address 0, is `EFAULT` **at once** – nobody types;
- a read waits: a thread types after 120 ms, and the call returns after at least 100;
- **the shell**: the "user" types `echo hi there`, `cli`, `nope`, `/bin/hello` and `exit 7`; the whole screen is compared with
  what a user sees – and the shell ends with 7, and every frame of the shell and its four children is back:

```rust,file=kernel/src/user.rs
    fn the_shell_starts_programs_and_says_how_they_ended() {
        // chapter 26: /bin/sh is a Rust program (user/src/bin/sh.rs); the "user" types, it reads the lines with read(0)
        OUTPUT.lock().clear();
        let free = pmm::free_frames();
        crate::keyboard::type_text("echo hi there\ncli\nnope\n/bin/hello\nexit 7\n");
        assert_eq!(
            run_file("/bin/sh").unwrap(),
            Exit::Code(7),
            "exit 7 ends the shell with 7"
        );
        let shown = OUTPUT.lock().clone();
        let expected = "sh> echo hi there\nhi there[exit 8]\n\
                        sh> cli\n[ended by the CPU: general protection fault (13)]\n\
                        sh> nope\nsh: nope: no such program\n\
                        sh> /bin/hello\nHello from ring 3!\n[exit 42]\n\
                        sh> exit 7\n";
        assert_eq!(shown, expected);
        assert_eq!(
            pmm::free_frames(),
            free,
            "the shell and its four children gave all their memory back"
        );
    }
```

- `echo "a  b" c` is one word with two spaces and a second word; `echo "x` is an error, not a command; `exit` alone ends with 0.

Four counter-checks, one run each:
- **the rest of a line not removed** (`typed.drain(..count)` left out): `a_program_reads_the_line_the_user_types` fails with `left: [5]`,
  `right: [6]` – the first read got the *leftover of an earlier test's line* ("keep\n", 5 bytes) instead of its own. The failure
  shows up in the wrong test, which is what a state that outlives a call does;
- **the buffer checked after the wait:** `a_bad_buffer_fails_at_once_without_waiting_for_a_line` hangs, and the harness stops the run with
  "timeout after 30s - a test hangs?" – a failing assertion is not possible when the call never returns;
- **the shell without `wait`:** the transcript of the shell test is wrong in the way one expects – the prompt `sh> ` comes
  before the output of the program it started: `"sh> echo hi there\nsh> hi therecli\nsh> nope\n…"`;
- **`get` without the check for a missing word:** `the_shell_ends_with_exit_and_keeps_quotes_together` fails with `left: Code(101)`,
  `right: Code(0)`: `exit` alone panicked the shell (exit code 101 is what the panic handler of `ulib` gives).

## Run it
```sh
cd course/26-shell
make run
```
After the disk lines, in the kernel's shell: `run /bin/sh` starts the new one. What `make test` types into it, and what the serial
output shows:

```text
yak> run /bin/sh
sh> echo hi
hi[exit 2]
sh> cli
Ring 3: general protection fault at 0x400000 - the program is ended
[ended by the CPU: general protection fault (13)]
sh> nope
sh: nope: no such program
sh> exit
/bin/sh: Code(0)
```

`echo` is the assembler program of chapter 25: it writes its arguments (no newline) and exits with their length, so the shell
reports `[exit 2]` – a quirk of that program, not of the shell. The line `Ring 3: general protection fault …` is the
kernel's, printed by the exception handler of the program `cli` – and the shell goes on.

## What can go wrong
- **A bug the unit tests missed.** The first version of the shell asked for word number 1 of a line that has one word – `exit` – and
  `get` read the end of a word that was never stored: a panic, `Code(101)`. The *unit* tests typed `exit 7`; it was the boot check of
  `make test`, which types `exit`, that found it. The fix is the first line of `get` (a word that the line does not have is the empty
  string), and the test `the_shell_ends_with_exit_and_keeps_quotes_together`. A test that always supplies the optional argument
  tests half of the code.
- **A panic in a program is a program that ends.** The panic handler of `ulib` prints the message and calls `exit(101)`. The kernel
  does not panic, and the shell – the parent – tells the user, if there is one.
- **The reader's buffer is the user's pointer.** `read(0, …)` writes into the program's memory while the kernel waits: the same
  address checks as every call (chapter 20), done *before* the wait.
- **Echo and a full line.** The editor (chapter 11) stops at 72 characters so that a line never wraps and Backspace never has to
  go up a row. Program and kernel shell share the limit – the shell's buffer holds 128 bytes, more than needed.
- **Two threads on the keyboard.** The kernel's own shell is blocked while it waits for `/bin/sh` (it is inside `run`), so it does not
  read the keys the shell needs. Start a second reader and the keys are shared.
- **A bug found while writing this chapter, in the chapters before it.** Running the unit tests with one CPU (`KERNEL_SMP=1`) hung in
  chapter 25 – twice, for two different locks that a handler and a thread took with interrupts on. That is bugs #34 (the console,
  chapters 21 on) and #35 (the page tables and the frame allocator, chapters 23 on), and the fixes are in this chapter's
  `console.rs`, `paging.rs` and `pmm.rs` and in the chapters named there. Look at the notes "A bug found later" in chapters 21 and 23.

## Experiments
1. Let the shell print `[exit 0]` too. What does the output of `hello` look like, and why does the shell not do that?
2. Add a builtin `echo` to the shell that prints the words. What is the difference to `/bin/echo` for the user – and for the system
   (count the processes)?
3. Start `/bin/sh` from the shell: `sh> sh`. What happens to the keys, and who reads which line? (Look at the limit "one reader at a
   time" – and at `exit`.)
4. `help` is a builtin because it must not need a file. Which of the programs of the disk could be one, and which could not?
5. Look at `user/src/bin/sh/` in the reference kernel (1500 lines): list five things it does that this one does not.

## Next
The shell starts programs one after the other, and what they print goes to the console. A shell worth the name connects them: `a | b`
sends the output of `a` to the input of `b`. That needs a pipe and, before it, descriptors 0 and 1 that are not always the console –
chapter 27.
