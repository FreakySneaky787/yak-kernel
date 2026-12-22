# 27 – Pipes

**Goal:** let programs be connected: what one prints is what the next one reads – `count 1000 | wc` – and let the shell put a
file where a program reads or writes: `wc < file`, `count 5 > file`.
**You end up with:** pipes (a ring of 4 KiB in the kernel and its two ends), the system calls `pipe`, `dup` and `dup2`,
descriptors 0, 1 and 2 that a child **inherits** from its parent, a shell that understands `|`, `<`, `>` and `>>`, and
three small programs in Rust to try it on: `upper`, `wc` and `count`. Part VI continues.
**Code:** [`course/27-pipes/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/27-pipes)
(chapter 26 plus `pipe.rs`; `files.rs` has a table of *things* in its slots, no longer of files only; `user/src/bin/` gets
`upper.rs`, `wc.rs` and `count.rs` and a longer `sh.rs`)
**What changed:** `diff -ru course/26-shell course/27-pipes` (in the repository) shows every line this chapter adds.

## Background: programs that do not know each other
A program that reads descriptor 0 and writes descriptor 1 does not know what they are: the keyboard and the screen (chapter
26), a file, or something else. That is what makes small programs useful together – `count` only writes numbers, `wc` only
counts what it reads, and the shell puts one behind the other. The idea has two halves:

1. **A new kind of descriptor: the end of a pipe.** A pipe is a one-way channel in the kernel. One program holds its *write
   end* and writes into it, another holds its *read end* and reads out of it. In between sits a ring of bytes, 4 KiB: the
   writer may be faster than the reader until the ring is full, and then it has to wait.
2. **Descriptors that can be put somewhere else.** If the shell makes a pipe and then starts `count` with *its* descriptor 1
   being the write end, and `wc` with its descriptor 0 being the read end, the two programs are connected – and neither of
   them has a line of code for it. `dup2(old, new)` makes `new` a copy of `old`; a program that is started gets **copies of
   its parent's descriptors 0, 1 and 2** (the kernel does this in `spawn`).

Unix does the second half with `fork` (the child is a copy of the parent, including its descriptors), then the child changes its
own descriptors and `exec`s. This kernel has no `fork` (chapter 25). So the shell does it the other way round: it changes *its
own* descriptors with `dup2`, starts the program – which gets copies – and puts its own descriptors back. The result is the same.

Two rules make a pipe behave:
- **A `read` of an empty pipe waits – unless nobody can write any more.** Then it returns 0, the end of the file. "Nobody can
  write" is counted: the kernel knows how many holders of the write end exist. This is why the shell **closes** its copy of
  the write end after starting the writer: if it did not, `wc` would wait for ever for an end that cannot come.
- **A `write` to a full pipe waits – unless nobody can read any more.** Then it fails with `EPIPE`. (Unix also sends the
  signal SIGPIPE, which usually ends the writer. This kernel has no signals yet – chapter 28 – so the program gets only the
  error.)

The same two rules are those of Linux's `pipe(7)` – from my memory of that manual page, which I could not open in this session,
so I give no quotation. The reference kernel of this project (`kernel/src/process/pipe.rs`, which I could read) has a ring of
64 KiB (`PIPE_CAPACITY`); the 4 KiB here are small on purpose, so that a test needs little data to see the writer wait.

## Step 1: the pipe (`pipe.rs`)
The state of a pipe: the ring, where its data starts and how much there is, and how many readers and writers exist.

```rust,file=kernel/src/pipe.rs
struct State {
    /// The ring: `len` bytes from `start` on, wrapping around at `CAPACITY`.
    data: Box<[u8]>,
    start: usize,
    len: usize,
    /// How many `End`s of each kind exist.
    readers: usize,
    writers: usize,
}
```

`put` and `take` move bytes in and out of the ring; the `% CAPACITY` is the wrap-around – the data may start near the end of
the array and continue at its start.

```rust,file=kernel/src/pipe.rs
impl State {
    /// Moves up to `out.len()` bytes out of the ring; how many.
    fn take(&mut self, out: &mut [u8]) -> usize {
        let count = out.len().min(self.len);
        for (i, byte) in out[..count].iter_mut().enumerate() {
            *byte = self.data[(self.start + i) % CAPACITY];
        }
        self.start = (self.start + count) % CAPACITY;
        self.len -= count;
        count
    }

    /// Moves as much of `bytes` into the ring as fits; how many.
    fn put(&mut self, bytes: &[u8]) -> usize {
        let count = bytes.len().min(CAPACITY - self.len);
        for (i, byte) in bytes[..count].iter().enumerate() {
            self.data[(self.start + self.len + i) % CAPACITY] = *byte;
        }
        self.len += count;
        count
    }
}
```

An `End` is one holder of one end. The pipe is shared by its two ends (and by every copy of them), so it lives in an `Arc`:

```rust,file=kernel/src/pipe.rs
pub fn new() -> (End, End) {
    let pipe = Arc::new(Pipe {
        event: task::Wait::Event(NEXT_EVENT.fetch_add(1, Ordering::Relaxed)),
        state: Mutex::new(State {
            data: alloc::vec![0u8; CAPACITY].into_boxed_slice(),
            start: 0,
            len: 0,
            readers: 1,
            writers: 1,
        }),
    });
    (
        End {
            pipe: pipe.clone(),
            writing: false,
        },
        End { pipe, writing: true },
    )
}
```

Reading waits with the tool of chapter 13, `task::wait_for`: it asks the closure whether the thread may go on and blocks the
thread in between. The thread that changes the pipe wakes whoever waits for it – both readers and writers wait for the same
event of the pipe, and each one asks again:

```rust,file=kernel/src/pipe.rs
    pub fn read(&self, out: &mut [u8]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let count = task::wait_for(self.pipe.event, || {
            self.pipe.locked(|state| {
                if state.len > 0 {
                    Some(state.take(out))
                } else if state.writers == 0 {
                    Some(0)
                } else {
                    None
                }
            })
        });
        if count > 0 {
            task::wake(self.pipe.event); // there is room now
        }
        count
    }
```

Writing is the same the other way round, in a loop, because a write of more than 4 KiB can only get through in pieces:

```rust,file=kernel/src/pipe.rs
    pub fn write(&self, bytes: &[u8]) -> Result<usize, ()> {
        let mut done = 0;
        while done < bytes.len() {
            let step = task::wait_for(self.pipe.event, || {
                self.pipe.locked(|state| {
                    if state.readers == 0 {
                        Some(None)
                    } else if state.len < CAPACITY {
                        Some(Some(state.put(&bytes[done..])))
                    } else {
                        None
                    }
                })
            });
            match step {
                None if done == 0 => return Err(()),
                None => return Ok(done),
                Some(count) => {
                    done += count;
                    task::wake(self.pipe.event); // there is something to read now
                }
            }
        }
        Ok(done)
    }
```

And the counting. `clone` is one more holder (a program that gets a copy of a descriptor); `drop` is one fewer – it happens
at `close`, and at the end of the program that held the end. `drop` wakes whoever waits, because "no writer left" is something a
reader waits for (and "no reader left" something a writer waits for); `clone` changes nothing anybody waits for:

```rust,file=kernel/src/pipe.rs
impl Clone for End {
    /// One more holder of the same end (a program started with a copy of a descriptor).
    fn clone(&self) -> End {
        self.pipe.locked(|state| {
            if self.writing {
                state.writers += 1;
            } else {
                state.readers += 1;
            }
        });
        End {
            pipe: self.pipe.clone(),
            writing: self.writing,
        }
    }
}
```

```rust,file=kernel/src/pipe.rs
impl Drop for End {
    fn drop(&mut self) {
        self.pipe.locked(|state| {
            if self.writing {
                state.writers -= 1;
            } else {
                state.readers -= 1;
            }
        });
        // a reader waits for data or for the last writer to go; a writer waits for room or for the last reader to go
        task::wake(self.pipe.event);
    }
}
```

The lock of a pipe is taken with interrupts off. This is the rule of bugs #34 and #35 (chapters 21 and 23): the end of a program
– also of one that the CPU stopped, in an exception handler – closes its descriptors and so takes this lock.

## Step 2: a table of things (`files.rs`)
Until now a slot of a program's table held a file (a path and an offset), and descriptors 0, 1 and 2 were not in the table at all.
Now every descriptor is a slot, and a slot holds one of three things:

```rust,file=kernel/src/files.rs
pub enum Open {
    /// The console: `input` for descriptor 0 (the keyboard, read only), else the screen (write only).
    Console {
        input: bool,
    },
    File(Handle),
    Pipe(End),
}
```

A program that nobody gave anything starts with the console on 0, 1 and 2 – so everything of chapters 22 to 26 works as before.
The table is 11 slots now: 3 standard ones and room for 8 more (5 until chapter 26; a shell with a pipeline holds two saved
descriptors, a pipe and a file at once).

```rust,file=kernel/src/files.rs
/// A program's own table before it has done anything: the console on 0, 1 and 2.
fn new_table() -> Table {
    let mut table: Table = core::array::from_fn(|_| None);
    table[0] = Some(Open::Console { input: true });
    table[1] = Some(Open::Console { input: false });
    table[2] = Some(Open::Console { input: false });
    table
}
```

`read` and `write` look at what the slot holds. The same two calls, four things behind them:

```rust,file=kernel/src/files.rs
pub fn read(fd: u64, address: u64, length: u64) -> Outcome {
    #[cfg(test)]
    INTERRUPTS_ON_IN_READ.store(interrupts::enabled(), core::sync::atomic::Ordering::SeqCst);
    let (slot, open) = open_at(fd)?;
    let handle = match open {
        Open::Console { input: true } => return read_console(address, length),
        Open::Pipe(end) if !end.is_write_end() => return read_pipe(&end, address, length),
        Open::File(handle) if handle.readable => handle,
        _ => return Err(EBADF), // the screen, the write end of a pipe, a file opened for writing only
    };
    let length = length.min(MAX_IO);
    // the buffer is checked *before* anything happens: a call that fails changes nothing - the next `read` must
    // still start where the file offset says (bug #13 of the reference kernel)
    let buffer = user::user_bytes_mut(address, length).ok_or(EFAULT)?;
    let mut bytes = vec![0u8; length as usize];
    let count = {
        let mut guard = fs::FS.lock();
        let fs = guard.as_mut().ok_or(EIO)?;
        fs.read_at(&handle.path, handle.offset, &mut bytes).map_err(errno)?
    };
    buffer[..count].copy_from_slice(&bytes[..count]);
    with_table(|table| {
        if let Some(Open::File(open)) = &mut table[slot] {
            open.offset += count as u64;
        }
    });
    Ok(count as u64)
}
```

The three new calls:

```rust,file=kernel/src/files.rs
/// `dup(fd)`: a second descriptor for the same thing, the lowest free one from 3 on. For a pipe both are the same end
/// - closing one leaves the other; a file copy has an offset of its own.
pub fn dup(fd: u64) -> Outcome {
    let (_, open) = open_at(fd)?;
    with_table(|table| {
        let slot = free_slot(table)?;
        table[slot] = Some(open);
        Some(slot as u64)
    })
    .ok_or(EMFILE)
}
```

```rust,file=kernel/src/files.rs
/// `dup2(old, new)`: descriptor `new` becomes a copy of `old`; what `new` was before is closed first. `old == new`
/// changes nothing. This is how a shell puts a pipe where a program expects its input or output.
pub fn dup2(old: u64, new: u64) -> Outcome {
    let (_, open) = open_at(old)?;
    let new_slot = slot(new)?;
    if old == new {
        return Ok(new);
    }
    let previous = with_table(|table| table[new_slot].replace(open));
    drop(previous);
    Ok(new)
}
```

```rust,file=kernel/src/files.rs
/// `pipe(fds)`: makes a pipe and writes the descriptor of its read end, then that of its write end, as two 8-byte numbers
/// at `address` (16 bytes). Nothing is made if there is no room for the numbers or for two descriptors.
pub fn pipe(address: u64) -> Outcome {
    let out = user::user_bytes_mut(address, 16).ok_or(EFAULT)?;
    free_slots(2)?;
    let (read_end, write_end) = pipe::new();
    let (read_fd, write_fd) = with_table(|table| {
        let read_fd = free_slot(table).expect("two slots were free");
        table[read_fd] = Some(Open::Pipe(read_end));
        let write_fd = free_slot(table).expect("two slots were free");
        table[write_fd] = Some(Open::Pipe(write_end));
        (read_fd as u64, write_fd as u64)
    });
    out[..8].copy_from_slice(&read_fd.to_le_bytes());
    out[8..].copy_from_slice(&write_fd.to_le_bytes());
    Ok(0)
}
```

`pipe` checks everything *before* it makes anything – the place for the two numbers and two free slots – so that a call that
fails has changed nothing, the rule of chapter 22. The numbers are written as two 8-byte values (Unix has two 4-byte ones).

Two small things that the shell needs: `close` works on 0, 1 and 2 as well now (it was an error "the console is not closed" until
chapter 26), and `seek` on a pipe or the console is `ESPIPE` – "illegal seek": a pipe has no places.

## Step 3: a child inherits 0, 1 and 2 (`process.rs`, `user.rs`)
A parent's descriptors must be copied *when the parent calls `spawn`* – not later, by the child: the parent may change them
the very next instruction (that is exactly what the shell does). So `process::spawn` takes the copies in the parent's thread
and hands them to the child, which installs them as the first thing its own thread does:

```rust,file=kernel/src/process.rs
    // the child gets copies of the parent's descriptors 0, 1 and 2 - taken now: the parent may change them next
    let standard = files::standard(parent);
    let program = user::spawn_with(&image, args, Some(standard)).map_err(|error| match error {
        SpawnError::Elf(_) => ENOEXEC,
        SpawnError::ArgumentsTooLong => E2BIG,
        SpawnError::Memory(_) | SpawnError::NoDisk | SpawnError::File(_) => ENOMEM,
    })?;
    let pid = program.pid();
    interrupts::without_interrupts(|| CHILDREN.lock().insert(pid, Child { parent, program }));
    Ok(pid)
}

/// Waits until the child `pid` of `parent` has ended, and returns how it ended (`Exit::status`). A process can wait only
/// for its own children - and once for each: the child is gone after that.
pub fn wait(parent: Pid, pid: Pid) -> Result<u64, i64> {
    let child = interrupts::without_interrupts(|| {
        let mut children = CHILDREN.lock();
        match children.get(&pid) {
            Some(child) if child.parent == parent => children.remove(&pid),
            _ => None,
        }
    })
    .ok_or(ECHILD)?;
    // not under the lock: the child may run for a long time, and others must be able to spawn and wait meanwhile
    Ok(child.program.join().status())
}

/// A process has ended (called from `Program::join_with`): the children it left behind become orphans.
pub fn orphan_children(pid: Pid) {
    interrupts::without_interrupts(|| {
        let mut children = CHILDREN.lock();
        let mine: Vec<Pid> = children
            .iter()
            .filter(|(_, child)| child.parent == pid)
            .map(|(&child_pid, _)| child_pid)
            .collect();
        let mut orphans = ORPHANS.lock();
        for child_pid in mine {
            if let Some(child) = children.remove(&child_pid) {
                orphans.push(child.program);
            }
        }
    });
}

/// Gives the memory of the orphans that have ended back. Those that still run stay where they are.
pub fn reap_orphans() {
    let orphans = interrupts::without_interrupts(|| core::mem::take(&mut *ORPHANS.lock()));
    let mut still_running = Vec::new();
    for program in orphans {
        if let Err(program) = program.try_join() {
            still_running.push(program);
        }
    }
```

```rust,file=kernel/src/user.rs
        demand::begin(heap); // by the program's own thread: before it is in ring 3, its heap exists
        if let Some(standard) = standard {
            files::install(task::current(), standard); // ... and so do its descriptors
        }
```

There is one more change, in the end of a program. Until now its descriptors were closed in `join` – when somebody *waited* for
it. A reader at the end of a pipe cannot wait for that: a `wc` whose writer has ended but has not been waited for yet would
wait for the end of the file for ever. So they are closed at the moment the program ends (by `exit`, or by a fault):

```rust,file=kernel/src/user.rs
    // closed *now*, not when somebody waits for the program: a pipe it held would keep its reader waiting for an end
    // that has come already
    files::forget(me);
    task::exit()
}

/// The registers as `syscall_entry` saved them, lowest address first - and above them what the CPU pushed.
#[repr(C)]
struct Registers {
    r11: u64,
    r10: u64,
    r9: u64,
    r8: u64,
    rdi: u64,
    rsi: u64,
    rdx: u64,
    rcx: u64,
    rax: u64,
    // pushed by the CPU: where the program was, and its stack
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64,
    ss: u64,
}

// The entry of `int 0x80`. The CPU has switched to the thread's kernel stack (RSP0 of the TSS) and pushed SS, RSP,
// RFLAGS, CS and RIP of the program. We save the registers a Rust function may change (the others it keeps itself),
// hand their address to `syscall`, which writes the result into the saved RAX, and go back with `iretq`.
// 5 + 9 values of 8 bytes: the stack is 16-byte aligned again at the `call`, as the ABI wants.
global_asm!(
    ".global syscall_entry",
    "syscall_entry:",
    "push rax", "push rcx", "push rdx", "push rsi", "push rdi", "push r8", "push r9", "push r10", "push r11",
    "mov rdi, rsp",
    "call {dispatch}",
    "pop r11", "pop r10", "pop r9", "pop r8", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
    "iretq",
    dispatch = sym syscall,
);

unsafe extern "C" {
    pub fn syscall_entry();
}

/// One system call.
extern "C" fn syscall(registers: &mut Registers) {
    debug_assert_eq!(registers.cs & 3, 3, "only ring 3 calls int 0x80");
    // The gate is an interrupt gate: interrupts are off. A call may take long - a disk read waits for the disk's
    // interrupt - so it runs with them on, like the kernel code of any thread; the thread may even be taken off the
    // CPU in the middle of a call, and goes on later with its own kernel stack (RSP0 follows it, chapter 20).
    unsafe { asm!("sti", options(nomem, nostack)) };
    let (a, b, c, d) = (registers.rdi, registers.rsi, registers.rdx, registers.r10);
    registers.rax = match registers.rax {
        SYS_WRITE => files::to_register(files::write(a, b, c)),
        SYS_EXIT => end(Exit::Code(a)),
        SYS_READ => files::to_register(files::read(a, b, c)),
        SYS_OPEN => files::to_register(files::open(a, b, c)),
        SYS_CLOSE => files::to_register(files::close(a)),
        SYS_SEEK => files::to_register(files::seek(a, b, c)),
        SYS_BRK => files::to_register(demand::brk(a)),
        SYS_SPAWN => files::to_register(process::spawn_call(a, b, c, d)),
        SYS_WAIT => files::to_register(process::wait_call(a)),
        SYS_GETPID => task::current(),
        SYS_PIPE => files::to_register(files::pipe(a)),
        SYS_DUP => files::to_register(files::dup(a)),
        SYS_DUP2 => files::to_register(files::dup2(a, b)),
        _ => NO_SUCH_CALL,
    };
}

/// What programs write to the console (file descriptors 1 and 2).
pub fn console_write(bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    console::_print(format_args!("{}", text));
    OUTPUT.lock().push_str(&text);
}

/// Whether the whole range lies in the lower half and on pages that allow at least `needed` - the page tables of the
/// running program decide, not the program.
fn range_allows(address: u64, length: u64, needed: Flags) -> bool {
    let Some(end) = address.checked_add(length) else {
        return false;
    };
    if end > USER_END {
        return false;
    }
```

## Step 4: the shell (`user/src/bin/sh.rs`)
Three more words are operators now – `|`, `<`, `>` and `>>`, **only when they are not in quotes** (`echo "|" x` prints `| x`):
a word remembers whether it had quotes. A line is cut into *stages*, one per program:

```rust,file=user/src/bin/sh.rs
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
```

```rust,file=user/src/bin/sh.rs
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
```

Running the stages is the half of the idea that the shell is responsible for. For every program: the shell puts the read end of
the pipe before it on its own descriptor 0, makes a new pipe and puts its write end on descriptor 1, puts the files of `<` and `>`
there (a file wins over a pipe), starts the program – and then puts its own descriptors back and closes the pipe ends it holds:

```rust,file=user/src/bin/sh.rs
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
    let mut statuses = [0i64; MAX_STAGES];
    for (status, &pid) in statuses.iter_mut().zip(&pids[..started]) {
        *status = wait(pid);
    }
    for &status in &statuses[..started] {
        report(status);
    }
}
```

At the end the shell waits for *all* programs first and then says how each ended – the status of every program of the line in
order. (Saying it right after each `wait` would put `[exit 2]` between the lines of programs that are still writing; the
test would then depend on which of them is faster.)

`ulib` has the new calls as functions (`pipe`, `dup`, `dup2`, `open`, `close`):

```rust,file=user/src/lib.rs
/// Makes a pipe: the descriptors of its read end and its write end, or an error.
pub fn pipe() -> Result<(u64, u64), i64> {
    let mut fds = [0u64; 2];
    let result = syscall(PIPE, fds.as_mut_ptr() as u64, 0, 0, 0);
    if result < 0 { Err(result) } else { Ok((fds[0], fds[1])) }
}
```

## Step 5: three programs to try it on
`count N` writes the numbers 1 to N, one to a line; with N = 1000 it writes 3893 bytes, with 3000 it writes 13 893 – more than
the pipe holds, so it has to wait for its reader:

```rust,file=user/src/bin/count.rs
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
```

`upper` reads descriptor 0 to its end and writes it in capital letters; `wc` counts lines, words and bytes. Neither knows what
its input is:

```rust,file=user/src/bin/upper.rs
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
```

```rust,file=user/src/bin/wc.rs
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
```

`make user` builds every file of `user/src/bin/` (the `Makefile` does not list the programs), and `mkdisk.sh` puts them on the
disk. (There is no Rust `echo` and `cat`: `/bin/echo` and `/bin/cat` are the assembler programs of chapters 22 and 25. `echo` does
not write a newline and exits with the length of its arguments, so `echo hi | upper` ends with a report `[exit 2]`.)

## The tests
`make test` runs 233 tests in the kernel (chapter 26: 215). New:

**`pipe.rs`** (the pipe on its own, with kernel threads as the two programs):
- what is written is read in order, and a read gives what there is, not what was asked for;
- the ring wraps around: fill it, empty most of it, fill again – the data runs over the end of the array and comes out right;
- the end of the file comes when the *last* writer is gone – not before (a copy of the write end keeps the pipe open), and
  data written before is still read afterwards;
- a write without a reader is an error, and writing nothing never is;
- a reader waits for a writer (a thread that writes after 100 ms; the read returns after at least 90);
- **a full pipe makes the writer wait:** a thread writes 41 083 bytes – ten times what fits, and a bit more – and only gets through because the
  test reads it out in pieces of 1000 bytes: every byte arrived, in order;
- a writer that waits for room gets its error when the last reader goes (it had written 4096 bytes before);
- a hundred pipes with all their copies leave no frame behind;
- the lock is held with interrupts off (the test of bug #34 and #35, for the new lock).

**`files.rs`** (the calls, from ring 3):
- a pipe carries bytes from write end to read end; the wrong end is `EBADF`, `seek` is `ESPIPE`, and the end of the file comes
  when the writer is closed;
- a write with no reader left is `EPIPE`;
- `dup` and `dup2`: a second descriptor for the same end (one holder less, one left), `dup2(1, 1)` changes nothing, `dup2` to a
  descriptor that is open closes it first, and a bad descriptor on either side is `EBADF`;
- a failed `pipe` call makes nothing: a bad address, a table with one free slot (a pipe needs two);
- **the ends a program holds are given up when it ends** – also when nobody has waited for it (looked at directly: the numbers
  of holders go from (1, 2) to (1, 1) to (1, 0));
- **a child writes into the pipe that was its output:** a script puts a pipe on its descriptor 1, starts `/bin/echo`, puts the
  screen back, and reads the child's output from the pipe – and the screen stays empty;
- **the end of the file does not wait for a parent that waits:** the same without `wait`: the child ends, and the reader gets
  its three bytes and then the end.

**`user.rs`** (the shell, started first, with 174 characters typed to it while it reads):

```rust,file=kernel/src/user.rs
    fn the_shell_connects_programs_with_pipes_and_files() {
        // chapter 27: `|`, `<`, `>`; the shell's own descriptors are back after every line, or the prompt would not work
        OUTPUT.lock().clear();
        let free = pmm::free_frames();
        // the lines are longer than the keyboard's buffer: the shell is started first and reads while they are typed
        let image = fs::FS.lock().as_mut().unwrap().read_file("/bin/sh").unwrap();
        let shell = spawn(&image).unwrap();
        crate::keyboard::type_text(
            "count 3 | upper | wc\nwc < /hello.txt\ncount 2 > /two.txt\nwc < /two.txt\ncount 2 >> /two.txt\nwc < /two.txt\n\
             echo a | nope\n| wc\necho \"|\" x\nwc < /nothing\nwc <\ncount 3000 | wc\nexit\n",
        );
        assert_eq!(shell.join(), Exit::Code(0));
        let expected = "sh> count 3 | upper | wc\n3 3 6\n\
                        sh> wc < /hello.txt\n1 4 21\n\
                        sh> count 2 > /two.txt\n\
                        sh> wc < /two.txt\n2 2 4\n\
                        sh> count 2 >> /two.txt\n\
                        sh> wc < /two.txt\n4 4 8\n\
                        sh> echo a | nope\nsh: nope: no such program\n[exit 1]\n\
                        sh> | wc\nsh: nothing to the left of |\n\
                        sh> echo \"|\" x\n| x[exit 3]\n\
                        sh> wc < /nothing\nsh: /nothing: no such file\n\
                        sh> wc <\nsh: a file name is missing\n\
                        sh> count 3000 | wc\n3000 3000 13893\n\
                        sh> exit\n";
        assert_eq!(*OUTPUT.lock(), expected);
        assert_eq!(
            pmm::free_frames(),
            free,
            "the shell and all its children gave their memory back"
        );
        assert_eq!(crate::files::tables(), 0);
    }
```

(`type_text` now waits when the keyboard's buffer of 128 bytes is full: a real keyboard cannot type faster than a program reads.
It is also why the test starts the shell first – typing before the shell exists would wait for ever.)

Three tests of earlier chapters had to change, each for a reason that is the chapter's:
- *descriptors are handed out lowest first* ran into `EMFILE` after 5 files; the table has room for 8 now (the test counts `FILES`);
- *bad calls*: `close(1)` returned `EBADF` ("the console is not closed"); now it returns 0;
- the table of every program is `Box`ed in its map. (Found by `a_heap_of_32_mib_costs_the_pages_touched`: with eleven slots in
  place of five, the nodes of the map were four times as big, the kernel's heap grew by a few pages once, and the test, which
  allows the frame count to move by less than 16, saw it. Not a leak – but it shows that a table was bigger than it needed to be.)

The script program lost nothing and gained `pipe`, `dup`, `dup2`; `Script::spawn`, which only `process.rs` knew, moved to `script.rs`.

Counter-checks, one run each (the failures are the real ones):
- **The child gets no descriptors** (`spawn_with(…, None)` instead of the copies): `a_child_writes_into_the_pipe_that_was_its_output`
  fails – `left: [5, 1, 54, 8, 1, 0, 0, 0]`, `right: [5, 1, 54, 8, 1, 0, 8, 0]` – and "hi there" shows up on the *screen*: echo
  wrote to the console, the pipe stayed empty (the read returned 0, the end of the file, at once).
- **Descriptors closed at `join`, not at the end of the program** (the `forget` in `user::end` left out):
  `the_end_of_the_file_does_not_wait_for_a_parent_that_waits` hangs – the harness stops the run after 30 s ("timeout after 30s
  - a test hangs?").
- **The ring without a proper wrap-around** (`take` reads at `min(start + i, CAPACITY - 1)` instead of `% CAPACITY`):
  `a_full_pipe_makes_the_writer_wait_for_the_reader` fails with "bytes were lost or came in the wrong order". (It is the first of
  the pipe tests in alphabetical order that notices; I did not look at whether `the_ring_wraps_around` would, too.)
- **The shell keeps its copy of the write end** (`close(write_end)` left out): the shell test stops after the echo of its first line,
  `sh> count 3 | upper | wc` – `wc` waits for an end of file that cannot come. Timeout again, not an assertion.
- **`clone` does not count the new holder:** `a_child_writes_into_the_pipe_that_was_its_output` panics in `Drop` – "attempt to subtract
  with overflow" – because the count of writers goes below zero when the child's copy is dropped. (That is a *debug build* panic;
  in a release build the counter would wrap around and the pipe would never see its last writer go. The tests run in debug.)
- **`drop` does not wake the waiting threads:** `a_full_pipe_makes_the_writer_wait_for_the_reader` hangs (the reader waits for
  the end of the file that nobody announces).
- **The pipe's lock with interrupts on** (`without_interrupts` removed from `locked`): `the_lock_is_held_with_interrupts_off` fails,
  "interrupts were on while a pipe's lock was held". Whether the 1-CPU hang of bugs #34 and #35 would really show up is another
  question – I did not try to provoke it.

## Run it
```sh
cd course/27-pipes
make run
```
After the disk lines, in the kernel's shell: `run /bin/sh`. What `make test` types into it, and what the serial output shows:

```text
yak> run /bin/sh
sh> count 1000 | wc
1000 1000 3893
sh> echo hi | upper
HI[exit 2]
sh> count 5 > /nums.txt
sh> wc < /nums.txt
5 5 10
sh> count 2 >> /nums.txt
sh> wc < /nums.txt
7 7 14
sh> exit
/bin/sh: Code(0)
```

`1000 1000 3893` is what the arithmetic says: nine numbers of one digit, ninety of two, nine hundred of three and `1000` – one
line each, with the newline: 18 + 270 + 3600 + 5 = 3893. `check-disk.sh` also reads `/nums.txt` from the test disk with mtools
after the run: `1 2 3 4 5 1 2`, a line each.

## What can go wrong
- **A shell that keeps its copy of the write end.** The counter-check D: `wc` waits for an end that the shell keeps open. The
  symptom is a hang, not a wrong answer – the first thing to look at in a hanging pipe is who still holds the other end.
- **A closing that waits for `join`.** The end of a program closed its descriptors only when its parent waited – fine for
  files, wrong for pipes (counter-check B, a hang).
- **Duplicated files have their own offset.** `dup` of a file descriptor makes a copy of the offset, not a shared one, as Unix
  does (there the copies share one "open file"). The shell's `>` is not affected: one program writes. Two programs that write the
  same file would each append at the end *they* last saw, and FAT32 here can only append at the true end – the second `write`
  would fail with `EINVAL` (chapter 22).
- **No SIGPIPE.** `yes | head` is the Unix example: `head` ends, and `yes` is stopped by a signal. Here `yes` gets `EPIPE` from
  its `write` and has to look at it – `count` does and ends. A program that does not look continues to write into nothing.
- **At most four programs in one line**, at most 16 words, no `&`, no `2>`, no pipe into or out of the builtins `exit` and `help`.
- **One reader on the keyboard** – still (chapter 26): `a | sh` would make two programs read the keys.
- **A pipe is 4 KiB, a call moves up to 64 KiB.** A `write` of 64 KiB into a pipe goes through in pieces and waits between them –
  inside *one* call. The program cannot be stopped meanwhile (that is chapter 28).

## Experiments
1. Make the pipe 16 bytes. Which test notices first, and does `count 1000 | wc` still give the same answer?
2. Take out the `wake` in `read`: the one that says "there is room now". What happens to `count 3000 | wc`, and why does the
   small test with 1000 bytes not show it?
3. `count 3 | upper | wc | wc` – what does the second `wc` print? (Work it out before you try: the first one prints a line.)
4. Type `wc` alone. It reads descriptor 0, which is the keyboard. Type a few lines. Why does it never print anything, and
   what would you have to add to the kernel – and to the keyboard decoder – to end it? (Close the QEMU window to stop it.)
5. Look at `kernel/src/process/pipe.rs` of the reference kernel and list what its pipe has that this one does not.

## Next
A program that runs for ever – `count 1000000000` – can only be stopped by switching the machine off: there is nothing that stops a
program from the outside. Chapter 28 adds signals: `kill`, and Ctrl+C on the keyboard, which ends the program in the foreground and
leaves the shell.
