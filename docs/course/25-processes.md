# 25 – Processes

**Goal:** let a program start other programs, wait for them, and learn how they ended – and give every program a number.
**You end up with:** the system calls `spawn` (a program from a file, with arguments), `wait` and `getpid`, a table of
children that no process but the parent may wait on, orphans that the kernel cleans up after, and an exit status that
tells a program's own `exit` from a fault. Three new programs: `echo`, `pid` and `parent`. Part VI continues.
**Code:** [`course/25-processes/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/25-processes)
(chapter 24 plus `process.rs` and `programs/echo.S`, `pid.S`, `parent.S`; `user.rs` gets arguments, the three calls and
`Exit::status`; the shell's `run` passes arguments on)
**What changed:** `diff -ru course/24-fpu course/25-processes` (in the repository) shows every line this chapter adds.

## Background: the parts come together
Chapters 21 to 24 built, one at a time, what a program owns: an address space, open files, a heap, registers of its
own – and a thread to run it. Until now the *kernel* started a program (`run_file`) and waited for it; the program itself
could do nothing but compute and ask. A **process** is those parts taken together, with two things added: a number, its
*pid* – here the id of its thread – and a *parent*, the process that started it and may ask how it ended.

Unix does this in two steps: `fork` copies the process, `exec` replaces the copy's program by one from a file. This kernel
has no `fork`: a new process is made from a file in one step, which is what `posix_spawn` and Windows' `CreateProcess` do
too, and it is less to build – the address space of chapter 21 is made empty and filled from an ELF file, there is nothing
to copy.

Three calls make the relation:
- `spawn(path, path_length, arguments, arguments_length)` starts the program in the file and returns the child's pid *at
  once*; the child runs concurrently with its parent;
- `wait(pid)` blocks until that child has ended, and returns **how**; only then are the child's memory and tables given
  back;
- `getpid()` returns the number of the caller.

How a program ended is one number: the exit code, 0 to 255, if it called `exit` – and `0x100` plus the number of the CPU
exception if the CPU stopped it: 0x10E for a page fault, 0x10D for a general protection fault, 0x106 for an invalid
opcode. Codes are 8 bits, so the two kinds cannot be mistaken for each other.

## Step 1: starting with arguments (`user.rs`)
A program needs to be told something – the name of a file, a number. The simplest way is a string of bytes. The kernel copies
it to the very top of the child's stack, below it the stack begins, and the program starts with the string's address in `RDI`
and its length in `RSI` – the registers of the first two arguments of a function call, as if the kernel had called
`_start(arguments, length)`:

```rust,file=kernel/src/user.rs
pub fn spawn_with_args(image: &[u8], args: &[u8]) -> Result<Program, SpawnError> {
    if args.len() > MAX_ARGS {
        return Err(SpawnError::ArgumentsTooLong);
    }
    let elf = elf::parse(image)?;
    let mut space = AddressSpace::new().ok_or(MapError::OutOfFrames)?;
    // an error from here on drops `space`, which gives back what was mapped so far
    elf::load(&mut space, image, &elf)?;
    for page in 1..=STACK_PAGES {
        space.map_fresh(STACK_TOP - page * PAGE_SIZE, Flags::USER_DATA)?;
    }
    // the arguments sit at the very top of the stack, and the stack pointer is below them, still a multiple of 16
    let args_at = STACK_TOP - align_up(args.len() as u64, 16);
    space.write(args_at, args)?;
    let entry = elf.entry;
    let length = args.len() as u64;
    // the heap starts at the first page behind the last segment
    let heap = elf
        .segments
        .iter()
        .map(|s| align_up(s.vaddr + s.memsz, PAGE_SIZE))
        .max()
        .unwrap_or(PAGE_SIZE);
    let thread = task::spawn_in("user", space.root(), move || {
        demand::begin(heap); // by the program's own thread: before it is in ring 3, its heap exists
        enter(entry, args_at, args_at, length)
    });
    Ok(Program { thread, space })
}
```

`enter` cleared all registers so far, because they held kernel values; now RDI and RSI are the exceptions:

```rust,file=kernel/src/user.rs
fn enter(rip: u64, stack_top: u64, arg0: u64, arg1: u64) -> ! {
    unsafe {
        asm!(
            "push {ss}",
            "push {sp}",
            "push {flags}",
            "push {cs}",
            "push {ip}",
            "xor eax, eax", "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx",
            "xor ebp, ebp",
            "xor r8d, r8d", "xor r9d, r9d", "xor r10d, r10d", "xor r11d, r11d",
            "xor r12d, r12d", "xor r13d, r13d", "xor r14d, r14d", "xor r15d, r15d",
            "iretq",
            ss = in(reg) USER_DATA_SELECTOR as u64,
            sp = in(reg) stack_top,
            flags = in(reg) 0x202u64,
            cs = in(reg) USER_CODE_SELECTOR as u64,
            ip = in(reg) rip,
            in("rdi") arg0,
            in("rsi") arg1,
            options(noreturn)
        )
    }
}
```

(Splitting the string into words, `argv`, is the program's own business here; the kernel moves bytes. A program that wants
`argc` and `argv` has a few lines of parsing.)

## Step 2: the table of children (`process.rs`)
A parent may wait only for its children, so the kernel keeps for every child who its parent is. The table owns the
`Program` – the thread and the address space:

```rust,file=kernel/src/process.rs
struct Child {
    parent: Pid,
    program: Program,
}
```

`spawn` reads the file, starts the program with the arguments and puts the child into the table:

```rust,file=kernel/src/process.rs
pub fn spawn(parent: Pid, path: &str, args: &[u8]) -> Result<Pid, i64> {
    reap_orphans();
    let image = {
        let mut guard = fs::FS.lock();
        guard
            .as_mut()
            .ok_or(files::errno(crate::fat32::FsError::NotFound))?
            .read_file(path)
            .map_err(files::errno)?
    };
    let program = user::spawn_with_args(&image, args).map_err(|error| match error {
        SpawnError::Elf(_) => ENOEXEC,
        SpawnError::ArgumentsTooLong => E2BIG,
        SpawnError::Memory(_) | SpawnError::NoDisk | SpawnError::File(_) => ENOMEM,
    })?;
    let pid = program.pid();
    interrupts::without_interrupts(|| CHILDREN.lock().insert(pid, Child { parent, program }));
    Ok(pid)
}
```

`wait` takes the child *out* of the table first and waits for it afterwards. Waiting happens without any lock held: a child
may run for a minute, and in the meantime others must be able to start and wait for theirs. Only the parent gets the child
– for anybody else the answer is `ECHILD` (10), "no such child":

```rust,file=kernel/src/process.rs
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
```

That is also why a pid is safe to hand out: a process cannot do anything to a pid that is not its own child. (Pids here are
thread ids, which are never used twice, so an old pid cannot come to mean a new process. Unix reuses them, and its programs
have to be careful.)

The child stays in the table, with its address space, from the moment it ends until its parent waits – a *zombie*, in Unix
words. In Unix a zombie is a small record, because the memory is freed at exit. Here the table holds the `Program` and
with it all its frames, up to 13 of them for a small program; a parent that starts many children and never waits keeps
many frames.

## Step 3: orphans
What if the parent ends first? Nobody can ask how its children ended. They go on running – there is no signal yet to stop
them – and `orphan_children`, called when a process ends, moves them out of the table into a list of *orphans*, which
`reap_orphans` visits at every `spawn`: those that have ended get their memory back, the others stay:

```rust,file=kernel/src/process.rs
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
```

```rust,file=kernel/src/process.rs
pub fn reap_orphans() {
    let orphans = interrupts::without_interrupts(|| core::mem::take(&mut *ORPHANS.lock()));
    let mut still_running = Vec::new();
    for program in orphans {
        if let Err(program) = program.try_join() {
            still_running.push(program);
        }
    }
    if !still_running.is_empty() {
        interrupts::without_interrupts(|| ORPHANS.lock().extend(still_running));
    }
}
```

(Unix gives the orphans to a process that waits for them, `init`. Here the kernel is its own `init`, and it looks only when
somebody starts a new process. A system that never starts another one keeps the memory of its last orphans.)

## Step 4: the calls
The calls check what they are given – the path and the arguments are memory of the program, which the kernel never
trusts (chapters 20 and 22):

```rust,file=kernel/src/process.rs
pub fn spawn_call(path: u64, path_length: u64, args: u64, args_length: u64) -> Result<u64, i64> {
    let path = files::user_path(path, path_length)?;
    if args_length > MAX_ARGS as u64 {
        return Err(E2BIG);
    }
    let args = user::user_bytes(args, args_length).ok_or(files::EFAULT)?.to_vec();
    spawn(task::current(), &path, &args)
}
```

`spawn` has four arguments, and the fourth goes in `R10` (the register the 64-bit system calls of Linux use for it), so the
dispatcher in `user.rs` now reads four registers; `getpid` is `task::current()`. `Exit::status` turns how a program ended into the number `wait`
returns.

## Step 5: programs
`programs/echo.S` writes its arguments to the console and exits with their length. `programs/pid.S` exits with the low 8
bits of its own pid. And `programs/parent.S` starts two children and waits for both; the first:

```text
_start:
        mov     eax, 8                  # spawn("/bin/echo", "child says hi\n")
        lea     rdi, [rip + echo]
        mov     esi, offset echo_length
        lea     rdx, [rip + words]
        mov     r10d, offset words_length
        int     0x80
        test    rax, rax
        js      first_failed
        mov     rdi, rax                # wait(pid)
        mov     eax, 9
        int     0x80
        cmp     rax, 14
        jne     first_failed
```

then the same again with `/bin/cli` (which executes the privileged `cli`): its status must be `0x10D`, the general
protection fault – and the parent, which sees it, goes on, writes "parent: both children ended as expected" and exits with
0. One program's fault ends *that program*, as since chapter 20; now somebody can hear of it.

The shell's `run` passes the words after the program's name as arguments: `run /bin/echo hello world`.

## The tests
`make test` runs 207 tests in the kernel (chapter 24: 198; both counts include the tests for bugs #34 and #35, see chapters 21 and 23), nine of them new, in `process.rs`. The script program of
chapter 22 learned two things for them: a call with four arguments, and a pseudo call that does `wait` for what the previous
call returned – a pid from `spawn`, which the test cannot know in advance.
- a program starts `/bin/echo` and learns that it ended with 8 (the length of "hi there"), starts it without arguments (0),
  starts `/bin/cli` and learns `0x10D`, starts `/bin/hello` and learns 42 – the parent exits with 0 after all of it;
- `/bin/parent` from the disk: output "child says hi" then its own line, and no table is left;
- nine calls, nine errors: a missing file (`ENOENT`), a file that is no program (`ENOEXEC`), a directory
  (`EISDIR`), a path and arguments in the kernel (`EFAULT`), more than 1024 bytes of arguments (`E2BIG`), `wait` for the
  process 0, for the idle thread and for a pid nobody has (`ECHILD`) – and no child is made by a failing call;
- `getpid` is the same twice and differs from the child's; the child's own `getpid` is the pid `spawn` returned;
- `wait` for `/bin/fputest`, which runs for a while: its status is 0; the arguments' limit: 1024 bytes are taken, 1025 are
  `E2BIG`;
- only the parent can wait, and only once: somebody else's `wait` and the child's own are `ECHILD`, the parent's works, a
  second one does not;
- **orphans**: two parents end without waiting, one of them killed by the CPU; their children are orphans, a stranger cannot wait for
  them, they end, `reap_orphans` collects them, and at most 16 frames are missing afterwards;
- four copies of `/bin/parent` at once, three times;
- 20 runs of `/bin/parent` – each is three processes – lose at most 24 frames.

Five counter-checks, one run each:
- **`wait` without looking at the parent:** `only_the_parent_can_wait_and_only_once` – somebody else's `wait` succeeds (`Ok(3)`
  where `ECHILD` is due);
- **no orphans made:** the children stay in the table of children: three, where none is expected;
- **orphans never given back:** `wait_for_the_orphans` gives up – "the orphans are still there";
- **the fourth argument not passed on** (`R10`): the child gets no arguments and ends with 0 where 8 is expected;
- **RDI not set at the start** (`in("rdi") 0`): `echo` writes nothing – the output of the first test holds only the line of
  `/bin/hello`, the fourth child.

## Run it
```sh
cd course/25-processes
make run
```
After the disk lines:

```text
child says hi
Ring 3: general protection fault at 0x400000 - the program is ended
parent: both children ended as expected
Ring 3: /bin/parent ended with Code(0)
```

and in the shell: `run /bin/echo hello world` prints `hello world` and `/bin/echo: Code(11)`.

## What can go wrong
- **A parent that waits for a child that never ends:** `wait` blocks in the kernel until the child is done. There is
  no signal to stop the child yet (chapter 28 of the plan), nor a time-out – the parent is stuck as long as the child runs.
- **A parent that never waits:** its children's frames stay where they are until it ends, and then they are orphans. See step 2.
- **A lock held across the wait:** `wait` takes the child out of the table *before* it blocks. Had it kept the lock, every
  other `spawn` and `wait` in the system would have waited too.
- **Trusting the arguments:** length first (at most 1024), then the memory – the test with 2000 bytes on a valid pointer
  checks the first, the one with a kernel pointer the second.
- **Two meanings in one number:** if a status were just the exit code, a program that exits with 13 and one the CPU stopped
  with a general protection fault would look the same. Stopped programs are `0x100` and above.

## Experiments
1. Let `parent.S` skip the second `wait`. Run it, and look at `counts()` with a test of your own: when does the second child's
   memory come back, and what has to happen for that?
2. Write `programs/spawner.S` that starts `/bin/parent` and waits for it. How many processes does a run have, and which
   pids? (`getpid`, `pid.S` and the console are enough.)
3. What does `Exit::status` return for a program that calls `exit(269)`? Why can that not be mistaken for a general protection fault?
4. Look for `wait_child` and `exit_current` in the reference kernel (`kernel/src/process/mod.rs`): what do they do that this
   chapter's `wait` and `orphan_children` do not?

## Next
The programs of this course still do not read: nothing a user types arrives anywhere but the kernel's own shell. Chapter 26 of
the plan makes the shell a program, which needs `read` from the keyboard – and a way to start programs: `spawn` is the first half
of it.
