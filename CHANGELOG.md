# Changelog

## 2.0.0 (2026-12-23)
The release of the complete course: chapters 1–36 (1.1.0 had chapters 1–20) and the first version of phase E (exercises, diagrams, glossary). **The reference kernel (`kernel/`, `user/`) is the one of 1.1.0** – `git diff v1.1.0..HEAD -- kernel user` shows only the version number; the new major version is for the course, which now goes from the first boot to TCP, DNS, SMEP/SMAP and a test of how the kernel fails. What the course does not have (see `docs/PROGRESS.md`, "Known limitations"): a reader who has worked through it, exercises that ask for a design or a bug hunt, a look at the rendered pages by a person (mdBook builds all 58 pages with 0 broken links, but nobody has looked at them). The first CI run on GitHub for chapters 21–36 found one test that depended on the host's network (bug #41, fixed). Four wrong versions of exercises still pass the tests (`docs/exercises.md`).

**Course**
- Chapter 21 – Address spaces and ELF files: a PML4 per program whose upper half is the kernel's (`paging::init`
  gives every upper-half entry a table first, so later kernel mappings reach every space), `AddressSpace` that gives
  back every frame and table on `drop`, an ELF loader that refuses damaged, wrapping and writable-and-executable
  files, a CR3 per thread loaded by the scheduler, `spawn`/`join` for programs, and programs built from
  `programs/*.S` with `as` and `ld` into `/bin` of the test disk. Two programs run at the same addresses at once;
  the shell gets `run`. New in the course folders: `programs/`, and `make programs`.
- Chapter 22 – Files for programs: file descriptors and the calls `open`, `read`, `write` (now `write(fd, …)`), `seek` and
  `close`; a table of open files per program that is closed when the program ends; `FatFs::read_at`; every call checks
  what it gets and answers with a negative error number, one call moves at most 64 KiB; system calls run with interrupts
  on; the programs `cat` and `copy`, and `run /bin/copy` in the shell. Bug #33 (a chapter 4 test that expected a kernel SS
  which ring 3 had made null) found on the way: the test is fixed.
- Chapter 23 – A heap for programs: `brk` and demand paging: a heap of up to 64 MiB per program that starts behind its
  image, frames mapped by the page fault handler on the first touch (and by the system calls that look at a buffer
  in the heap), given back when the break moves down or the program ends; a 32 MiB heap with three touched pages costs
  17 frames. The page fault handler tells a missing page from a protection fault.
- Chapter 24 – Floating point and SSE state: the FPU and SSE switched on in every CPU (`fpu::init`), an `FpuState` per thread
  that the scheduler saves and loads at every switch (`FXSAVE`/`FXRSTOR`, eager), new threads start with clean
  registers; the programs `float`, `fputest` and `xmmpeek`. XSAVE/AVX stay out of the course (the course CPU `qemu64` has
  neither) until a later chapter.
- Chapter 25 – Processes: the system calls `spawn` (a program from a file, with arguments on its stack in RDI/RSI), `wait` and
  `getpid`; a table of children that only the parent may wait on, orphans that the kernel gives back the memory of, an exit
  status that tells `exit` (0-255) from a CPU fault (0x100 + exception); the programs `echo`, `pid` and `parent`; `run
  <program> [words]` in the shell.
- Chapter 26 – The shell as a program: `read(0, …)` returns one line the user typed (echo and Backspace in the kernel, a line
  at most; no Ctrl+D yet), the first programs in Rust (a `user/` crate with a target of its own, the system calls, `print!`
  and `entry!`), and `/bin/sh`: prompt, words with quotes, `spawn` + `wait`, `[exit N]` or the CPU exception that ended
  a program, builtins `exit` and `help`.
- Chapter 27 – Pipes: `pipe.rs` (a ring of 4 KiB and two counted ends: a read waits for data or for the last writer to go, a
  write waits for room or fails with `EPIPE`), the calls `pipe`, `dup` and `dup2`, a descriptor table whose slots hold the
  console, a file or the end of a pipe (11 slots), descriptors 0–2 that a child inherits at `spawn` and that a program gives
  up at the moment it ends, a shell with `|`, `<`, `>` and `>>`, and the Rust programs `upper`, `wc` and `count`.
- Chapter 28 – Signals: `signal.rs` (pending and ignored signals as bits per process, `kill`, `ignore`, `sleep` and `foreground`
  as system calls 14–17), a program that a signal ended has the status `0x200 + signal`, delivery at the end of every system call
  and at every timer tick in ring 3, blocking reads of the keyboard and of pipes, writes to a full pipe and `sleep` that give up
  at once, Ctrl+C in the keyboard handler (`SIGINT` for the children of the foreground process), a shell that reports it, and the
  Rust programs `spin`, `stubborn` and `killer`. No handlers and no `sigreturn`. A child that its parent waits for stays in the
  table of children while it is waited for.
- Chapter 29 – Threads and futexes: `thread.rs` (a program is a table of threads on one set of page tables; `pid()` maps a thread to
  its program; `thread_create`, `thread_exit`, `thread_join`, `gettid` as system calls 18–19, 20 and 23; the program ends as a whole when
  any thread ends it, and its main thread waits for all the others before the address space goes), `futex.rs` (`futex_wait` and
  `futex_wake`, system calls 21 and 22, queues by program and address), and in the program library `thread::spawn` with a stack the
  program gives and a `Mutex` on the futex; the program `threads` (four threads count to 400 000 under the mutex). No kernel-made stacks,
  no thread-local storage, no futex timeouts.
- Chapter 30 – The network: `e1000.rs` (a polling driver for the Intel 82540EM that QEMU emulates: registers mapped from the PCI BAR, a receive
  ring of 32 and a transmit ring of 8 descriptors with DMA buffers), `net.rs` (Ethernet, ARP, IPv4 and ICMP echo as functions on bytes, the
  Internet checksum of RFC 1071, a `Stack` with a table of eight MAC addresses that answers ARP requests and echo requests and pings with a
  timeout), the shell commands `netinfo` and `ping a.b.c.d`; QEMU runs with `-netdev user -device e1000`, the address is fixed (10.0.2.15,
  gateway 10.0.2.2). No interrupts, no UDP/TCP/DHCP, and no system call: a program in ring 3 cannot reach the network yet.
- Chapter 34 – SMEP, SMAP and XSAVE: `uaccess.rs` (SMEP and SMAP switched on in the CR4 of every CPU if CPUID offers them; `copy_from_user`, `copy_to_user` and `load_user_u32` are the only places where the kernel touches a program's memory, with `stac`/`clac` and interrupts off around the copy; `user_bytes` is gone and all system calls that move bytes use the copies), two crash boots `fault=smap` and `fault=smep`, `fpu.rs` saves x87, SSE and AVX with `xsave64`/`xrstor64` (CR4.OSXSAVE, XCR0 = 7, area 832 bytes from CPUID) and falls back to `fxsave64` on a CPU without XSAVE, programs `ymmtest` and `ymmpeek` (the upper halves of the ymm registers), `run-qemu.sh` asks QEMU for `-cpu qemu64,+smep,+smap,+xsave,+xsaveopt,+avx` (`KERNEL_CPU` overrides). Not done: pinning of CR4, a fix-up for a fault inside a copy (a `brk` of a sibling thread can still crash the kernel), AVX-512 and the other XSAVE components (see the page).
- Chapter 35 – Giving memory back: `tlb.rs` (`shootdown`: an inter-processor interrupt makes every CPU drop given translations; more than 32 pages are flushed by reloading CR3), kernel stacks are used again after a shootdown (`stack::free` takes the pages out of the tables, `stack::settle` – called by `task::reap` – shoots down, gives the frames back and releases the addresses; the drift of bug #36 after ~1800 threads is gone), `paging::release` gives back a range of a program's pages **and the page tables they leave empty** (used by `brk`, which now lowers the break first), system calls 34 and 35 (`stack_alloc`, `stack_free`: a thread stack with an unmapped guard page below it), programs `stackcycle`, `stackguard`, `brkrace`. Not done: shootdowns only to the CPUs that ran the address space, batching, a fix-up for a fault inside a copy (the `brk` race of chapter 34 is still there), PCID (see the page).
- Chapter 36 – Testing how a kernel fails: `inject.rs` (`pmm::alloc_frame_zeroed` fails once at the n-th call; `for_each_failure_point` runs an operation with every failure point and checks that no frame is lost), `chaos.rs` (every message of the course damaged at every position: cut, bit flipped, byte set to 0/255; one flipped bit is never accepted where there is a checksum), a TCP session through a wire that loses or damages each segment in turn (`tcp.rs` tests: 16 segments, 1120 sessions, 762 with a flipped byte), `mutate.py` + `mutations.json` (`make mutate`: 18 mutations, 17 killed, 1 survives on purpose) and `scripts/counterchecks.py` (counts the counter-checks of the pages). Found and fixed in the chapter-36 copy only: `task::new_thread` panicked when a program's thread had no frame for its stack (bug #38), `http::parse_head` accepted the status 000 (bug #39); a test of chapter 35 that demanded a stale TLB entry on every CPU was made robust (bug #40, also in chapter 35). `run-qemu.sh` test timeout 180 s (the suite takes 82–95 s). Not done: no injection into the heap, disks or timers, only single damage, no fuzzer that follows coverage, mutations chosen by hand.
- Course extras (phase E, first version): `docs/exercises.md` and `scripts/exercise.py` (37 exercises, at least one in every chapter: a function of the chapter becomes `todo!()`, the chapter's own tests are the check; `exercise.py check` proves for each that the stub is red and the original green); `exercise.py wrong` tries 82 wrong versions of 35 of them: 53 red, 29 green at the first run; 17 gaps in the tests of chapters 1, 2, 3, 5, 12, 14, 18, 19, 20, 26, 30, 33 and 35 were closed with 12 new tests and two checks in `run-qemu.sh` (second run: 70 red, 12 green, of which 4 are real gaps that stay open), `docs/diagrams.md` (five text diagrams, the numbers in them checked against the source by `scripts/check-diagrams.py`), `docs/glossary.md` (67 words with the chapter that introduces them, `scripts/check-glossary.py`); all three in `make docs-check`. Not done: design or bug-hunt exercises, any test with a real learner.
- Chapter 33 – DHCP, DNS and HTTP: `dhcp.rs` (RFC 2131/2132: DISCOVER – OFFER – REQUEST – ACK over UDP to 255.255.255.255 from 0.0.0.0, retransmission after 0.5/1/2 s, replies of other exchanges thrown away), `net::init` asks for the address at boot (fallback: QEMU's user network), the stack takes UDP – and only UDP – to the limited broadcast address;
  the system call `netconfig` (33); the user libraries `dns.rs` (RFC 1035: compression pointers followed only backwards, CNAME chains, a response must be the answer to our id and question) and `http.rs` (HTTP/1.0 request, head parser, where a body ends: RFC 9112 6.3); the programs `dns` and `http`;
  two real servers behind QEMU's `guestfwd`, `servers/httpd.sh` (10.0.2.101:80) and `servers/dnsd.py` (10.0.2.102:53, DNS over TCP, written independently). Not done: DHCP renewal, DNS over UDP against a name that exists (not verifiable in the sandbox), chunked decoding, redirects, TLS (see the page).
- Chapter 32 – TCP: `tcp.rs` (RFC 9293 as a state machine on bytes: handshake, sequence numbers, window and zero-window probe, retransmission with the RTO of RFC 6298 and Karn's rule,
  `TIME-WAIT`, challenge ACKs of RFC 5961, simultaneous open and close, a listener with a backlog, a RST for nobody), `stream.rs` and the system calls `connect`, `listen`, `accept`, `shutdown` (29–32);
  `read`, `write`, `dup`, `close`, `bind`, `set_timeout` also work on a stream socket; a thread of the network (`net::start_worker`) that gives the card and the timers time when no program is in a call;
  QEMU `guestfwd=tcp:10.0.2.100:7-cmd:cat` as a real TCP server; the program `tcp`; the test timeout of `run-qemu.sh` is 90 s; the kernel shell command `sockets`. Bug #37 (the thread of the network was started by the test boot only): fixed in `net::init`. No congestion control, no out-of-order buffering (see the page).
- Chapter 31 – UDP and sockets: `udp.rs` (UDP datagrams with the pseudo-header checksum of RFC 768, a table of sockets with ports and queues of 16),
  `socket.rs` and the system calls `socket`, `bind`, `sendto`, `recvfrom`, `set_timeout` (24–28) with a file descriptor as the handle (`dup` and the end of a program
  close it correctly), `Stack::udp_send_step` (waits for ARP without holding the lock), `ping` split into steps; QEMU's built-in TFTP server
  as a real server (`run-qemu.sh` makes `hello.txt` and `numbers.txt`); the program `udp`. Bug #36 (the page tables of the kernel stack area, found by a test that
  counts free frames): fixed in chapter 31 on by `stack::prepare`.
- Bug #41 (found by the first CI run of the 2.0.0 pull request): a test of chapters 33–36 expected a refusal from the host's network (`-111` from `10.0.2.101:81`), which a GitHub runner answers with silence (`-110`); it asks `10.0.2.2` now.
- Bug #34 (the console lock held with interrupts on: with one CPU the unit tests of chapter 25 hung in 6 of 6 runs) and
  bug #35 (the same for the page table lock and the frame allocator, once the page fault handler maps pages): fixed in
  chapters 20–30 (#34) and 23–30 (#35), with a test each. Chapter 20 (released in 1.1.0) got the #34 fix after the release, by the
  owner's decision – see `docs/BUGS.md`.
- Bug #32: in chapters 20 and 21 a ring 3 program could panic the kernel with `write(0, 0)` (an empty slice from a null
  pointer). Fixed in chapter 20 (a test and the fix, after the release) and in chapter 21 on – see `docs/BUGS.md`.

## 1.1.0 (2026-11-06)
The course release: chapters 1–20 of the course – parts I to V and the start of part VI – each a complete project
in `course/NN-slug/` with its own `make test`, all of them built and tested by CI. The reference kernel is the one of
1.0.0, with two test fixes. I decided on 2026-11-06 to stop the course at chapter 20 for now (`docs/ROADMAP.md`).

**Course**
- Chapter 20 – Ring 3 and the first system call, the start of part VI: user segments, RSP0 set per thread at every
  switch, USER pages, `iretq` into ring 3, `int 0x80` with `write` (addresses checked) and `exit`, and faults in
  ring 3 that end the program instead of the kernel.
- Chapter 19 – A block cache, and the disk's interrupt, the end of part V: a write-through sector cache (394 disk
  commands for a 100 000-byte file become 196, then 0) and MSI from the SATA controller, so disk commands sleep in
  `wait_for`.
- Chapter 18 – Writing FAT32: new files, appended data, directories and removal in a crash-tolerant order;
  `check-disk.sh` hands the disk image to `fsck.fat` and mtools after every test run.
- Chapter 17 – Reading FAT32: boot sector, cluster chains (a chain in a circle is an error, not a hang), long names
  and the lower-case flags, `ls` and `cat`; the test disks are made by `mkfs.fat` and mtools.
- Chapter 16 – PCI and a SATA disk, the start of part V: PCI enumeration, an AHCI driver that reads sectors by DMA,
  `disk` and `read` in the shell.
- Chapter 15 – One scheduler for all CPUs, the end of part IV: a timer and an idle thread per CPU, the scheduler lock
  held through the switch, waiting that cannot lose a wake-up sent from another CPU. Bugs #29 (a timer test window
  too narrow for a busy host) and #30 (`join` returned while the ended thread was still on its CPU) found on the way.
- Chapter 14 – The other CPUs: a real-mode trampoline below 1 MiB, INIT/STARTUP IPIs, a GDT, TSS and stack per
  CPU, and `run_on` for jobs on other CPUs; QEMU runs with 4 CPUs. Bug #28 in chapter 13 fixed on the way (the
  boot hung about once in 20 in `task::init`).
- Chapter 13 – Threads and a scheduler: kernel threads with guarded stacks, a context switch in assembly,
  round-robin preemption by the local APIC timer, and blocking waits (sleep, keyboard, `join`) without lost wake-ups;
  the heap now locks with interrupts off, since the timer handler allocates.
- Chapter 12 – ACPI and the APIC, the start of part IV: the MADT from the ACPI tables, the I/O APIC routing the
  timer and the keyboard, and the local APIC timer measured against the PIT; QEMU runs with a local APIC again.
  Bug #27 found and fixed on the way (the PIT's square wave ticked twice per period through the I/O APIC).
- Chapter 11 – A first shell, part III: a line editor, a splitter for words with quotes, and a table of six
  commands; `make test` types four commands with QEMU's `sendkey` and checks the answers.
- Chapter 10 – The heap, the end of part II: a free-list allocator behind `#[global_allocator]` that grows by
  mapping pages with chapter 9's `map`; `Box`, `Vec` and `String` work in the kernel, and a request over the
  limit (`fault=heap`) ends in a panic.
- Chapter 9 – Paging: the live page tables read and changed (`translate`, `map`, `unmap`), and kernel stacks with
  a guard page – a real stack overflow ends in the double fault handler.
- Chapter 8 – Physical memory, the start of part II: Limine's memory map, a bitmap frame allocator over the
  usable RAM, and physical addresses reached through the higher-half direct map.
- Chapter 7 – The keyboard, the end of part I: IRQ 1, a ring buffer between handler and kernel, a scancode
  decoder with Shift and Caps Lock, and a kernel that echoes what you type. `make test` types on the emulated
  keyboard with QEMU's `sendkey`.
- Chapter 6 – Hardware interrupts and the timer: the 8259 PIC moved to vectors 32–47, a 100 Hz PIT timer, and
  `sleep_ms` that waits in `hlt` and never ends early. From this chapter on QEMU runs with a CPU without local APIC
  (bug #25: under QEMU 8.2 no PIC interrupt arrives otherwise).
- Chapter 5 – Interrupts and exceptions: an IDT with handlers for six CPU exceptions, a double fault that survives a
  broken stack on IST1, and faults on purpose via the kernel command line (`KERNEL_CMDLINE=fault=page make run`).
- Chapters 1–4 checked as a first reader would use them: the pages now show every line a learner has to change
  (including the calls in `kmain`), name the `diff` command against the previous chapter, and QEMU's own messages in
  `make test` go to `build/qemu.log` (printed when a check fails).
- Issue forms "I got stuck in a course chapter" and "Feedback on the course"; `CONTRIBUTING.md`.
- `scripts/check-course.py` also checks the course table, the issue form's chapter list and the `diff` line of each page.

**Infrastructure**
- The CI course job builds and tests every chapter (20 now, about 6½ minutes) and installs dosfstools and mtools
  for the FAT32 test disks of chapters 17–20.

**Tests**
- `paging::translate` no longer reads the PAT bit of a 2 MiB or 1 GiB page as an address bit (bug #26; no caller
  was affected, all of them translate 4 KiB pages).
- The userspace integration test no longer fails when a 100 ms sleep wakes up two ticks late on a busy host (bug #24).

## 1.0.0 (2026-10-27)
The first stable release: a reliable, text-based x86-64 system for QEMU (`docs/GOALS.md`). Stages 9 to 12 (`docs/ROADMAP.md`, phases A–C; `docs/PROGRESS.md`).

**Shell and console**
- `/bin/sh`: command substitution `$(...)`, `"$@"` / `"$*"`, `case … esac`, `local` variables in functions; an
  assignment the environment cannot hold (> 4096 bytes) is an error instead of being lost.
- Input lines up to 4096 characters, edited over several screen rows (was: 120 characters); the console understands
  the cursor movement sequences `ESC[nA/B/C/D`.

**Kernel**
- Thread stacks have an unmapped guard below them: a thread's stack overflow kills the process instead of overwriting
  the heap (`thread_spawn` with stack 0 = kernel-chosen slot).
- UDP checksums are verified on receipt.

**Release and tests**
- Release files: a bootable ISO, the disk image, `run-yak.sh` – YAK runs with nothing but QEMU (README, "Try it
  without building"); attached to every GitHub release by `.github/workflows/release.yml`; checklist
  `docs/RELEASING.md`.
- README "Supported environment" with measured RAM limits (BIOS from 24 MiB, UEFI from 160 MiB).
- Fault tests: a disk that fails at every single I/O of seven file operations (FAT32 stays mountable, only
  fsck-repairable damage); TCP with lost packets, a silent peer and connect timeouts (`kernel/tests/netfault.rs`);
  a misbehaving DNS server.

**Name**
- The project is now called **YAK – Yet Another Kernel** (formerly KernelTry): boot banner, `uname`, disk label,
  docs and website.

**Infrastructure**
- CI: `make check` on fresh Ubuntu and Fedora machines for every push and pull request
  (`.github/workflows/check.yml`); the website is built there too.
- Website: the documentation as a book (mdBook over `docs/`, `make book`), deployed to GitHub Pages from `main`.
- `docs/ROADMAP.md`: the plan to turn YAK into a course that rebuilds the kernel chapter by chapter.

**Fixed** (see `docs/BUGS.md`)
- #21: a program's heap could grow into its stack area.
- #20: `docs/DESIGN.md` said there was no block cache (found by an outside review).
- #19: a new process could run its first syscall before its process table entry existed (SMP race in `spawn_with`);
  the user-space panic handler needed the heap and recursed when an allocation failed.
- #18: `sleep_ms` could end up to one tick early.
- #17: the TLB shootdown regression test's time limit was too strict for CI machines.

## 0.8.0 – pre-release (2026-10-26)
Stage 8: no new subsystems, but the release criteria of `docs/GOALS.md`.

**For readers**
- `README.md` with screenshot, host packages and quick start; `docs/GOALS.md` (purpose, audience, release criteria).
- Four walkthroughs through the code (`docs/walkthrough/`), checked by `scripts/check-doc-refs.py` in `make check`.
- Guided experiments (`docs/EXPERIMENTS.md`) and recipes for extending the system (`docs/HACKING.md`).
- License: GNU General Public License v3 or later (`LICENSE`).

**Reproducibility**
- Rust toolchain pinned in `rust-toolchain.toml`; `make deps` checks the host tools (Fedora and Debian/Ubuntu package names).
- OVMF firmware found on Fedora and Debian/Ubuntu.

**Reliability**
- `/bin/syscheck`: every syscall with bad pointers, lengths, descriptors and numbers, seeded random calls, and a race
  mode; `make soak` (long mixed workload) and `make stress` (the whole suite many times with 1/2/4 CPUs, `qemu64`, UEFI).
- Fixed: a huge length froze the machine (#11); an empty buffer with a null pointer panicked the kernel (#12);
  `readdir` lost an entry on EFAULT (#13); a user copy racing with `brk` crashed the kernel (#14); TLB shootdowns waited
  for idle CPUs, up to forever (#15, now a dedicated IPI); one `write` could grow the kernel heap by its whole buffer (#16).

**New**
- Syscall 52 `uname` and `/bin/uname` (the worked example of `docs/HACKING.md`).

## Before 0.8.0 – stages 1–7 (version number 0.1.0 throughout) (2026-10-24 … 2026-10-25)
Milestones M1–M38, see `docs/PROGRESS.md`: boot via Limine (BIOS/UEFI), own GDT/IDT/paging/allocators, APIC and SMP
scheduler, AHCI + FAT32, ring 3 with ELF loader and syscalls, `/bin/sh`, pipes, signals, threads, editor, FPU/AVX state,
SMEP/SMAP, e1000 + IPv4/UDP/TCP/DHCP/DNS/HTTP.
