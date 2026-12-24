# 28 – Signals

**Goal:** stop a program from the outside: `kill`, and Ctrl+C on the keyboard – a program that never ends, or one that waits for
something that never comes, ends, and the shell goes on.
**You end up with:** signals (`kill`, `ignore`, `sleep`, `foreground`), the status `0x200 + signal` for a program that a signal
ended, delivery of a signal at the end of every system call and at every timer interrupt in ring 3, blocking calls that give up
when a signal comes, Ctrl+C that ends the programs the shell is waiting for, and three programs to try it on: `spin`,
`stubborn` and `killer`. Part VI continues.
**Code:** [`course/28-signals/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/28-signals)
(chapter 27 plus `signal.rs`; the timer handler, `user.rs`, `keyboard.rs`, `pipe.rs` and `files.rs` get a few lines each;
`user/src/bin/` gets `spin.rs`, `stubborn.rs` and `killer.rs`)
**What changed:** `diff -ru course/27-pipes course/28-signals` (in the repository) shows every line this chapter adds.

## Background: a message from outside
Until now a program could end in two ways: it calls `exit`, or the CPU stops it (a fault, chapter 20). Neither helps with
`count 1000000000 | wc` or with a loop: nothing short of switching the machine off ends them. A **signal** is the third way: a small
number that a process – or the kernel on behalf of the keyboard – sends to another process. `2` is "interrupt" (Ctrl+C), `9` is
"kill", `15` is "terminate", `10` is a signal for programs to use among themselves (the numbers are those of Linux on x86, from
my memory; I could not open `signal(7)` in this session).

What happens when a signal arrives is its *action*. Unix has three: end the program, ignore it, or call a function of the program –
a **handler**. A handler is a real piece of work: the kernel must save the program's registers, build a frame on its stack, jump
to the handler, and `sigreturn` must put everything back. **This course stops before it.** What a program can do here is ignore a
signal – except `SIGKILL`, the signal that no program can ignore. Everything else ends the program.

A signal is not *delivered* at the moment it is sent: the receiver may be running on another CPU or be in the middle of anything. So
sending only writes down "this signal is pending" (one bit per signal) and wakes the receiver if it is blocked. The receiver takes
the signal at the first moment at which the kernel can end it **in its own thread** – and there are three such moments:

1. **when a system call returns** – the program is in the kernel anyway;
2. **when the timer interrupts it in ring 3** – a program in a loop makes no system call, so without this nothing would ever end it;
3. **a blocked system call gives up:** a `read` of the keyboard, a `read` of an empty pipe, a `write` to a full pipe, a `sleep`
   – each of them asks "is a signal pending?" whenever the thread wakes up, and returns `EINTR` ("interrupted") if so. Then the
   delivery of moment 1 ends the program. (No program ever *sees* `EINTR` in this chapter: the kernel ends it before it can look.
   The error becomes visible to programs only together with handlers, which are not here.)

Who may signal whom: a process may signal itself and its own children – as it may `wait` only for those (chapter 25). **Ctrl+C is the
keyboard's signal:** it goes to the children of the process that has said "I am the foreground" (`foreground(1)`) – which is what the
shell does while it waits for the programs of a line. The shell itself is not hit; at its prompt Ctrl+C does nothing.

## Step 1: pending, ignored, taken (`signal.rs`)
Per process, two sets of signals – two numbers with one bit per signal:

```rust,file=kernel/src/signal.rs
/// What is known about the signals of one process: which have been sent and not yet taken, which it ignores.
#[derive(Default)]
struct State {
    pending: u32,
    ignored: u32,
}
```

`send` writes a bit and wakes the receiver. A signal that the receiver ignores is thrown away – except `SIGKILL`:

```rust,file=kernel/src/signal.rs
pub fn send(pid: task::Id, signal: u64) {
    let delivered = with_states(|states| match states.get_mut(&pid) {
        Some(state) if signal == SIGKILL || state.ignored & bit(signal) == 0 => {
            state.pending |= bit(signal);
            true
        }
        _ => false,
    });
    if delivered {
        task::wake_thread(pid); // blocked in a system call that can be interrupted? It looks again, and gives up.
    }
}
```

`take` is the receiver's side: the lowest pending signal, and the bit is cleared – so a signal ends the program once:

```rust,file=kernel/src/signal.rs
pub fn take(pid: task::Id) -> Option<u64> {
    with_states(|states| {
        let state = states.get_mut(&pid)?;
        if state.pending == 0 {
            return None;
        }
        let signal = state.pending.trailing_zeros() as u64;
        state.pending &= !bit(signal);
        Some(signal)
    })
}
```

The system call `kill(pid, signal)` checks who may signal whom, and `signal` 0 sends nothing: it only asks "could I?" (as in Unix).
`pid` 0 means the caller itself – a program does not know its own pid without `getpid`:

```rust,file=kernel/src/signal.rs
pub fn kill_call(pid: u64, signal: u64) -> Result<u64, i64> {
    if signal > LAST {
        return Err(EINVAL);
    }
    let me = task::current();
    let target = if pid == 0 { me } else { pid };
    if target != me && !process::is_child_of(me, target) {
        return Err(if exists(target) { EPERM } else { ESRCH });
    }
    if signal != 0 {
        send(target, signal);
    }
    Ok(0)
}
```

The state of a process is made when the program starts (`signal::begin`, by its own thread) and dropped when it ends. The lock
of the table is taken with interrupts off – **again the rule of bugs #34 and #35**: the keyboard's interrupt handler sends the
signal for Ctrl+C, and a handler that waits for a lock whose holder it interrupted waits for ever. The test of this chapter that
records "were interrupts ever on while the lock was held?" is the third of its kind.

## Step 2: delivery
At the end of a system call – the one place in `syscall` that every call passes:

```rust,file=kernel/src/user.rs
    // the way back to ring 3: a signal that came meanwhile ends the program here, not later
    end_if_signalled();
}

/// The longest `sleep` takes: a minute (a program that asks for more gets a short sleep and asks again).
const MAX_SLEEP_MS: u64 = 60_000;

/// `sleep(milliseconds)`: waits - and gives up at once, with `EINTR`, when a signal comes. 0 when the time is over.
fn sleep_call(milliseconds: u64) -> Result<u64, i64> {
    if crate::time::sleep_ms_unless(milliseconds.min(MAX_SLEEP_MS), signal::interrupted) {
        Ok(0)
    } else {
        Err(files::EINTR)
    }
```

```rust,file=kernel/src/user.rs
/// A signal is waiting for the running program: it ends - now, in its own thread. Called when a system call returns
/// and when the timer interrupts ring 3 (a program in a loop makes no system call).
pub fn end_if_signalled() {
    if let Some(signal) = signal::take(task::current()) {
        end(Exit::Signal(signal));
    }
}
```

`end` is the function of chapter 20 that every end of a program goes through (`exit`, a fault) – it now also takes the program's
signal state and descriptors away. A program that a signal ended has the status `0x200 + signal`: 0x202 for Ctrl+C, 0x209 for
`SIGKILL`. (Exit codes are 0–255 and exceptions are 0x100 + vector, so the three ranges do not meet.)

In the timer handler, after the end of the interrupt and after the scheduler has done its work – only if the code that was
interrupted was in ring 3 (the two lowest bits of the CS the CPU saved):

```rust,file=kernel/src/interrupts.rs
extern "x86-interrupt" fn timer(frame: InterruptStackFrame) {
    // every CPU has a timer now, but the clock is counted once: by the BSP's
    if smp::cpu() == 0 {
        time::tick();
    }
    TIMER_INTERRUPTS[smp::cpu()].fetch_add(1, Ordering::Relaxed);
    // without it, the local APIC would never deliver the next tick - and it must come first: `on_tick` may switch to
    // another thread, and this handler finishes only when this thread runs again
    lapic::end_of_interrupt();
    task::on_tick();
    // a program in ring 3 that a signal is waiting for ends here (chapter 28) - a loop makes no system call that would
    if frame.cs & 3 == 3 {
        user::end_if_signalled();
    }
}
```

So a program that is in a loop ends at the next tick – at most 10 ms – after the signal was sent, even if it runs on another CPU:
that CPU has its own timer.

## Step 3: blocked calls give up
`wake_thread` (in `task.rs`) wakes a thread whatever it waits for: it runs its `wait_for` closure again, and the closure asks for the
signal. There are four places. The keyboard:

```rust,file=kernel/src/keyboard.rs
pub fn read_key_unless(cancel: impl Fn() -> bool) -> Option<Key> {
    loop {
        let byte = task::wait_for(Wait::Input, || {
            if cancel() {
                Some(None)
            } else {
                SCANCODES.lock().pop().map(Some)
            }
        })?;
        if let Some(key) = DECODER.lock().feed(byte) {
            return Some(key);
        }
    }
}
```

```rust,file=kernel/src/files.rs
            // a signal gives the wait up (chapter 28): the line typed so far is lost, the program ends
            let key = keyboard::read_key_unless(signal::interrupted).ok_or(EINTR)?;
            if let Some(line) = editor.feed(key, &mut Echo) {
                break line;
            }
```

The pipe – a read of an empty pipe and a write to a full one both ask, after the other two answers ("data", "end of file") are no:

```rust,file=kernel/src/pipe.rs
    pub fn read(&self, out: &mut [u8]) -> Result<usize, Stop> {
        if out.is_empty() {
            return Ok(0);
        }
        let count = task::wait_for(self.pipe.event, || {
            self.pipe.locked(|state| {
                if state.len > 0 {
                    Some(Ok(state.take(out)))
                } else if state.writers == 0 {
                    Some(Ok(0))
                } else if signal::interrupted() {
                    Some(Err(Stop::Interrupted))
                } else {
                    None
                }
            })
        });
        if count.as_ref().is_ok_and(|&count| count > 0) {
            task::wake(self.pipe.event); // there is room now
        }
        count
    }
```

And `sleep(milliseconds)`, a new call – something for a program to wait for that is not a key and not a pipe:

```rust,file=kernel/src/user.rs
fn sleep_call(milliseconds: u64) -> Result<u64, i64> {
    if crate::time::sleep_ms_unless(milliseconds.min(MAX_SLEEP_MS), signal::interrupted) {
        Ok(0)
    } else {
        Err(files::EINTR)
    }
}
```

What does **not** give up is `wait`: a parent that waits for its child cannot be signalled out of it. It does not have to be: when
the signal ends the *child*, the wait is over. (A parent that waits for a child that ignores everything has no way out – `stubborn`
below. Real shells have the same problem and the user then switches to another terminal and sends `SIGKILL`.)

## Step 4: Ctrl+C in the keyboard handler
Ctrl is a key, and the interrupt handler sees its codes: `0x1D` when it is pressed, `0x9D` when it is let go. A C pressed while
Ctrl is held is not a letter for a program but the signal:

```rust,file=kernel/src/keyboard.rs
fn accept(byte: u8) {
    match byte {
        CONTROL_DOWN => CONTROL_HELD.store(true, core::sync::atomic::Ordering::Relaxed),
        CONTROL_UP => CONTROL_HELD.store(false, core::sync::atomic::Ordering::Relaxed),
        C_DOWN if CONTROL_HELD.load(core::sync::atomic::Ordering::Relaxed) => {
            crate::signal::interrupt_foreground();
            return;
        }
        _ => {}
    }
    SCANCODES.lock().push(byte);
    task::wake(Wait::Input); // the thread that waits in `read_key`, if there is one
}
```

`interrupt_foreground` finds the children of the foreground process in the table of chapter 25 and sends each of them `SIGINT`. One
detail needed a change in that table: **a child that its parent waits for must stay in the table** while the parent waits. Until this
chapter `wait` took the child out first ("a second `wait` is an error") – and Ctrl+C could not find a program the shell was waiting
for. It is now an `Option` that `wait` takes, with the entry staying until the child has ended:

```rust,file=kernel/src/process.rs
/// A child that has been started and not waited for: who started it, and the program itself. While the parent waits the
/// program is *out* of the table (the waiter has it) and the entry stays: the child is still the parent's - Ctrl+C and
/// `kill` must still find it (chapter 28) - and a second `wait` for it is still an error.
struct Child {
    parent: Pid,
    program: Option<Program>,
}
```

(This was found by the shell's Ctrl+C test, which failed in the first version – see below.)

## Step 5: the shell and three programs
The shell says when Ctrl+C is meant for its children: during the `wait`s, and not when it reads a line or starts a program:

```rust,file=user/src/bin/sh.rs
    // while it waits, Ctrl+C goes to the programs it started - not to the shell (chapter 28)
    foreground(true);
    let mut statuses = [0i64; MAX_STAGES];
    for (status, &pid) in statuses.iter_mut().zip(&pids[..started]) {
        *status = wait(pid);
    }
```

`report` knows signals now: `[ended by a signal: interrupt (2)]`.

`ulib` has the four calls: `kill`, `ignore`, `sleep` and `foreground`.

```rust,file=user/src/lib.rs
/// Sends `signal` to the process `pid` - a child of the caller, or 0 for the caller itself. A signal ends the process (with
/// the status `0x200 + signal`) unless it ignores it; `SIGKILL` cannot be ignored.
pub fn kill(pid: u64, signal: u64) -> i64 {
    syscall(KILL, pid, signal, 0, 0)
}
```

The programs. `spin` is a loop without a system call; `stubborn` ignores `SIGINT` and `SIGTERM` and then loops; `killer` is the
program that sends signals – it starts one of them, waits a moment, sends `SIGTERM`, and then `SIGKILL` as well (a program that ignored
the first is ended by the second; for one that is gone it does nothing):

```rust,file=user/src/bin/spin.rs
fn main(_args: &str) -> u64 {
    println!("spin: running - Ctrl+C ends it");
    loop {
        core::hint::spin_loop();
    }
}
```

```rust,file=user/src/bin/stubborn.rs
fn main(_args: &str) -> u64 {
    ignore(SIGINT, true);
    ignore(SIGTERM, true);
    loop {
        core::hint::spin_loop();
    }
}
```

```rust,file=user/src/bin/killer.rs
fn main(args: &str) -> u64 {
    let mut words = args.split(' ').filter(|word| !word.is_empty());
    let program = words.next().unwrap_or("spin");
    let signal: u64 = words.next().and_then(|word| word.parse().ok()).unwrap_or(SIGTERM);
    let mut path = [0u8; 40];
    let name = [b"/bin/".as_slice(), program.as_bytes()].concat_into(&mut path);
    let pid = spawn(name, "");
    if pid < 0 {
        println!("killer: cannot start {}", program);
        return 1;
    }
    // give the child time to start - and to say what it ignores
    sleep(200);
    println!("killer: signal {} to {}", signal, program);
    kill(pid as u64, signal);
    sleep(100);
    // a program that ignored the signal is still there: the signal nobody can ignore
    if signal != SIGKILL {
        println!("killer: and, to be sure, signal {} to {}", SIGKILL, program);
        kill(pid as u64, SIGKILL);
    }
    let status = wait(pid as u64);
    if status >= 0x200 {
        println!("killer: {} ended by signal {}", program, status - 0x200);
    } else {
        println!("killer: {} ended with status {}", program, status);
    }
    0
}
```

## The tests
`make test` runs 248 tests in the kernel (chapter 27: 233). New, in `signal.rs` – first the table on its own:
- a signal is written down and taken once, lowest first, and sending twice is once (a bit, not a count); a process that has ended
  has none;
- an ignored signal is thrown away, `SIGKILL` is not;
- a signal to a process that does not exist makes nothing;
- the lock of the table is held with interrupts off.

– then with real programs:
- **a program signals itself** (from ring 3, with a script): signal 0 asks and gets yes, signal 32 is `EINVAL`, a number nobody has
  is `ESRCH`, a thread that is not its child is `EPERM`, `ignore(SIGKILL)` and `ignore(0)` are `EINVAL`; a signal it ignores does
  not end it – and one it does not ignore ends it *in the call that sends it*: the next call of the script never ran (its record
  still holds its call number), and the status is 0x20A;
- `SIGKILL` goes through where `SIGTERM` is ignored;
- `sleep(60)` takes at least 55 ms;
- **a loop without a system call is ended by a signal:** `/bin/spin` runs for 80 ms and does not end by itself; `kill` with
  `SIGTERM`; `wait` says 0x20F; all frames are back and the table of signals is empty;
- **`/bin/stubborn` ignores `SIGTERM` and `SIGINT`** (still there after 100 and 50 ms) **and ends with `SIGKILL`** (0x209);
- **a read that waits for a key gives up:** `/bin/wc` reads the keyboard, nobody types; `SIGINT`; status 0x202;
- only the parent may signal a child: a kernel thread that is nobody's parent gets `EPERM`.

And in `user.rs`, with the shell, started first and typed to while it runs:

```rust,file=kernel/src/user.rs
    fn ctrl_c_ends_the_programs_of_the_line_and_not_the_shell() {
        // chapter 28: `count` writes for ever into a pipe that `wc` empties; the shell waits for both
        OUTPUT.lock().clear();
        let free = pmm::free_frames();
        let image = fs::FS.lock().as_mut().unwrap().read_file("/bin/sh").unwrap();
        let shell = spawn(&image).unwrap();
        let shell_pid = shell.pid();
        crate::keyboard::type_text("count 1000000000 | wc\n");
        // both programs are children of the shell, and the shell has said that it waits for them
        wait_until("two children and a foreground", || {
            process::counts().0 == 2 && crate::signal::foreground() == shell_pid
        });
        crate::time::sleep_ms(100); // let them run for a while: the pipe is full, `count` waits for `wc`
        crate::keyboard::press_ctrl_c();
        wait_until("the shell to say how they ended", || {
            OUTPUT.lock().matches("interrupt").count() == 2
        });
        crate::keyboard::type_text("echo alive\nexit\n");
        assert_eq!(shell.join(), Exit::Code(0), "the shell was not hit");
        let expected = "sh> count 1000000000 | wc\n\
                        [ended by a signal: interrupt (2)]\n[ended by a signal: interrupt (2)]\n\
                        sh> echo alive\nalive[exit 5]\n\
                        sh> exit\n";
        assert_eq!(*OUTPUT.lock(), expected);
        assert_eq!(pmm::free_frames(), free, "everything was given back");
        assert_eq!(
            (crate::files::tables(), crate::signal::states(), process::counts()),
            (0, 0, (0, 0))
        );
    }
```

- **Ctrl+C ends both programs of `count 1000000000 | wc`** – `count` waits for `wc` and `wc` for `count`, both blocked in the pipe – and
  the shell reports it twice and goes on: `echo alive` and `exit` work, nothing is left (frames, tables of descriptors, tables of
  signals, children);
- Ctrl+C at the prompt does nothing;
- `killer` and `killer stubborn` in the shell: `spin ended by signal 15` and `stubborn ended by signal 9`;
- `Exit::Signal(2).status()` is 0x202.

The **boot check** of `make test` types the three new lines into `/bin/sh` of the real kernel, and the third one with a real Ctrl+C
(QEMU's `sendkey ctrl-c`: the keyboard sends `0x1D 0x2E 0xAE 0x9D`). Between `spin` and Ctrl+C go three `shift` keys – they change
nothing, and each costs 0.2 s, enough for the shell to start `spin` and say that it waits.

Six counter-checks, one run each; the failures are the real ones:

| | What was broken | The first red | Result |
|---|---|---|---|
| A | the timer handler does not deliver (the `if frame.cs & 3 == 3 { … }` block removed) | `a_loop_without_system_calls_is_ended_by_a_signal` | `spin` never ends: **timeout after 30 s – a test hangs?** |
| B | `syscall` does not look for a signal on the way out | `a_read_that_waits_for_a_key_gives_up_when_a_signal_comes` | `wait` says `Ok(1)` where `Ok(514)` (0x202) is expected: `wc` got `EINTR`, ended by itself, and the signal never ended it |
| C | `send` does not wake the receiver | the same test | `wc` sleeps in its read for ever: **timeout after 30 s**. The `spin` test is not affected – it does not wait for anything |
| D | `SIGKILL` can be ignored (`|| signal == SIGKILL` removed) | `an_ignored_signal_is_thrown_away_but_not_sigkill` | `left: None, right: Some(9)`. **Only this unit test sees it:** the system call `ignore` refuses 9 before it gets that far, so none of the program tests is red |
| F | the lock of the signal table without `without_interrupts` | `the_lock_is_held_with_interrupts_off` | "interrupts were on while the lock was held" |
| G | the shell does not call `foreground(true)` | `ctrl_c_ends_the_programs_of_the_line_and_not_the_shell` | `waited for: two children and a foreground (children, orphans: (2, 0), foreground: 0)` – Ctrl+C would have nobody to go to |

(The letters are those of my notes; E, "only the parent may signal", I did not break – the test `only_the_parent_may_signal_a_child` is not
backed by a counter-check. I did not try to break the first `accept` rule either – Ctrl+C at the prompt – beyond its test.)
Each mutation was undone afterwards and the sources touched so that no stale build is reused.

**What the first versions got wrong,** found by tests, not by thinking: the first version of the table of children took the child out
on `wait` (see "What can go wrong" – the shell test said `children: (1, 0)` instead of two); an assertion of mine about the
results of the self-signalling test was off by two on the first run, because the unused records of a script keep their call numbers.
Both were fixed in my own code; neither is a bug of an earlier chapter.

## Run it
```sh
cd course/28-signals
make run
```
After the disk lines, in the kernel's shell: `run /bin/sh`. What `make test` types into it, and what the serial output shows:

```text
sh> killer
spin: running - Ctrl+C ends it
killer: signal 15 to spin
killer: and, to be sure, signal 9 to spin
killer: spin ended by signal 15
sh> killer stubborn
killer: signal 15 to stubborn
killer: and, to be sure, signal 9 to stubborn
killer: stubborn ended by signal 9
sh> spin
spin: running - Ctrl+C ends it
[ended by a signal: interrupt (2)]
sh> exit
```

This is the real serial output of the boot check (`make test`, QEMU, 1 CPU of the boot check's default), lines 126–138 of `build/serial.log`. `spin` ends by
signal 15 in the first case and not by 9: the second signal comes when it is dead. The last `spin` is ended by the key combination, sent by QEMU's
`sendkey ctrl-c`. To try it yourself with the keyboard: `make run`, `run /bin/sh`, `spin`, Ctrl+C (in the QEMU window; the serial console
does not send key codes).

## What can go wrong
- **A signal that nobody delivers.** The program waits, the signal is pending – counter-checks A and C. The test for it is a hang
  (30 s, "a test hangs?"), not a wrong answer. A signal that is written down and no thread ever looks at is the usual mistake.
- **`EINTR` is not the end.** The call returns the error, the *delivery* ends the program (counter-check B: without it `wc` sees
  the error, returns 1, and ends with a status that says nothing about the signal).
- **Ctrl+C before the shell is waiting.** The shell says `foreground(1)` *after* it has started the programs. A Ctrl+C in between
  is lost – nobody is the foreground, and the key does nothing. A real terminal has the same hole, and closes it with process groups
  set *before* the start. Here a person types too slowly to hit it; the boot check has the three `shift` keys.
- **The program in the foreground that ignores Ctrl+C.** `stubborn` under the shell has no way out: Ctrl+C is ignored, there is no
  `kill` that the shell could use (a program may signal only its own children), `wait` cannot be interrupted. Only `killer` can end
  it, as the parent that started it – and the machine can be switched off.
- **Ctrl+C in the kernel's own shell** (the one of chapters 11 to 26, where `run /bin/spin` waits inside the kernel) does nothing.
  There is no foreground process.
- **One bit per signal.** Two `SIGINT`s before the program looks are one – as in Unix for the signals of this kind.
- **A signal needs a tick.** A program in a loop on another CPU ends at *its* CPU's next timer interrupt: up to 10 ms later. The
  tests wait for `wait`, not for a time.
- **A table that a lookup left stale** – the finding of this chapter: the first version of the shell test failed with
  `waited for: two children and a foreground (children, orphans: (1, 0), foreground: 303)`. The shell *was* the foreground, but the
  table of children had only one child: `wait` had taken the first one out. A program the parent waits for was no longer anybody's
  child as far as `kill` and Ctrl+C could see. That is why `Child::program` is an `Option` now.

## Experiments
1. Make `stubborn` ignore `SIGKILL` as well: what does `ignore` say, and why is that a good answer?
2. Take out the check `frame.cs & 3 == 3` in the timer handler. Think before you run it: the timer can interrupt a program that is in
   the middle of a system call, in ring 0, holding a lock. What would `end` do there? (I did not run this one.)
3. `killer spin 2`: `SIGINT` instead of `SIGTERM`. What does it print – and why does it still send `SIGKILL`?
4. Add `SIGUSR1` as a way for a parent to tell its child "stop writing": the child ignores it, and checks something else... Why can
   it not check *whether it arrived*? (This is the question that handlers answer.)
5. In Unix a signal to a process group reaches the whole pipeline. Here Ctrl+C reaches the children of the shell, and that is the
   same only because the shell runs one line at a time. What would break if the shell could run a line in the background (`&`)?

## Next
A program has one thread of control, and everything it does happens one thing after the other. Chapter 29 adds **threads**: several
threads in one address space, `thread_create`, and the tool that makes them safe to use together – the **futex**, a wait on an address
– with a mutex in Rust on top of it.
