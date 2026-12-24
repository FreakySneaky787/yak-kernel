# The course: build a kernel, chapter by chapter

In this course you write an x86-64 kernel in Rust from nothing, the same way YAK was built: one small, working
step at a time. Every chapter ends with a kernel that boots in QEMU and passes its own tests.

## How it works
- Each chapter has **a page here** (what we build, why, the code with explanations) and **a folder in the
  repository**, [`course/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course): `course/01-boot/`,
  `course/02-tests/`, … Each folder is a complete project – the state of the kernel at the end of that chapter.
- **Follow along:** start with an empty directory and type the code from the chapter pages. When you are stuck,
  compare with the chapter's folder.
- **Or jump in anywhere:** copy a chapter folder and continue from there. Every folder builds on its own.
- In every folder, `make run` boots the kernel in a QEMU window and `make test` boots it headless and checks its
  output – the same check the project's CI runs on every chapter.
- The finished kernel of the project (the "reference kernel") has more programs and features than the kernel of chapter 36 (a full-screen editor, shell scripts, `httpd`); the
  [walkthroughs](../walkthrough/README.md) explain it as it is today.

## What you need
- The host tools from the [quick start](../../README.md#quick-start) (QEMU, xorriso, make, gcc, git, python3; from
  chapter 17 on also dosfstools and mtools, which make the test disks) and Rust via rustup. Each chapter folder contains a `rust-toolchain.toml`; rustup installs the exact compiler version.
- Some Rust: ownership, `struct`/`impl`, traits, modules. No previous kernel or assembly knowledge – the chapters
  explain what the hardware expects.

## Chapters

| # | Chapter | You end up with |
|---|---|---|
| 1 | [Booting with Limine](01-boot.md) | a kernel that boots and prints to the serial port |
| 2 | [Testing without an operating system](02-tests.md) | `make test` running unit tests inside the kernel |
| 3 | [Text on the screen](03-console.md) | a framebuffer console with its own font renderer |
| 4 | [GDT and TSS](04-gdt.md) | our own segments and a safe stack for double faults |
| 5 | [Interrupts and exceptions](05-interrupts.md) | exception handlers – a page fault reports itself, a double fault survives a broken stack |
| 6 | [Hardware interrupts and the timer](06-timer.md) | the PIC moved to vector 32, a 100 Hz timer, `sleep_ms` that waits in `hlt` |
| 7 | [The keyboard](07-keyboard.md) | keys from the PS/2 keyboard on the screen – IRQ 1, a ring buffer, a scancode decoder; the end of part I |
| 8 | [Physical memory](08-frames.md) | Limine's memory map and a bitmap frame allocator, reached through the higher-half direct map |
| 9 | [Paging](09-paging.md) | `translate`, `map` and `unmap` on the live page tables, and kernel stacks whose overflow hits a guard page |
| 10 | [The heap](10-heap.md) | a free-list allocator behind `#[global_allocator]` on pages mapped with `map` – `Box`, `Vec` and `String` in the kernel; the end of part II |
| 11 | [A first shell](11-shell.md) | a prompt, a line editor, words with quotes and a table of commands – the kernel answers what you type; part III |
| 12 | [ACPI and the APIC](12-apic.md) | the MADT read from the ACPI tables, the I/O APIC routing timer and keyboard, and the local APIC timer measured against the PIT; part IV |
| 13 | [Threads and a scheduler](13-threads.md) | kernel threads with their own stacks, a context switch in assembly, preemption by the APIC timer, and waiting that blocks instead of spinning |
| 14 | [The other CPUs](14-smp.md) | the other cores started through a real-mode trampoline (INIT/STARTUP IPIs), each with its own GDT, TSS and stack, running jobs sent with `run_on` |
| 15 | [One scheduler for all CPUs](15-scheduler.md) | every CPU runs threads from one queue: a timer and an idle thread per CPU, the scheduler lock held through the switch, waiting that cannot lose a wake-up; the end of part IV |
| 16 | [PCI and a SATA disk](16-ahci.md) | every PCI device listed at boot, and an AHCI driver that reads sectors from a SATA disk by DMA; part V |
| 17 | [Reading FAT32](17-fat32.md) | files and directories from a FAT32 volume made by `mkfs.fat` and mtools: cluster chains, long names, `ls` and `cat` |
| 18 | [Writing FAT32](18-fat32-write.md) | new files, appended data, directories and removal, written in a safe order – `fsck.fat` finds nothing, mtools reads what the kernel wrote |
| 19 | [A block cache, and the disk's interrupt](19-disk-irq.md) | a write-through sector cache (394 disk commands for a file become 196, then 0) and MSI from the SATA controller, so disk commands sleep in `wait_for`; the end of part V |
| 20 | [Ring 3 and the first system call](20-ring3.md) | code in ring 3 that can only compute and ask: user segments, RSP0 per thread, USER pages, `iretq`, `int 0x80` with `write` and `exit`, faults that end the program, not the kernel; part VI |
| 21 | [Address spaces and ELF files](21-elf.md) | a page table of its own for every program (the upper half is the kernel's), an ELF loader that refuses what it should not load, a CR3 per thread loaded at every switch, and programs built with `as` and `ld` that run from `/bin` of the disk – two of them at the same addresses at once |
| 22 | [Files for programs](22-files.md) | file descriptors and the calls `open`, `read`, `write`, `seek` and `close`: a table of open files per program that goes away with it, `FatFs::read_at`, errors as negative numbers – and the programs `cat` and `copy` |
| 23 | [A heap for programs: `brk` and demand paging](23-demand-paging.md) | `brk` and a heap of up to 64 MiB per program whose frames are mapped by the page fault handler when a page is first touched, and given back when the break moves down – a 32 MiB heap with three touched pages costs 17 frames |
| 24 | [Floating point and SSE state](24-fpu.md) | the FPU and SSE switched on in every CPU, a register state per thread that the scheduler saves and loads at every switch (`FXSAVE`/`FXRSTOR`), new threads that start clean – programs calculate with `f64` and cannot see each other's `xmm` registers |
| 25 | [Processes](25-processes.md) | `spawn` (a program from a file, with arguments), `wait` and `getpid`: a pid and a parent for every program, a table of children that only the parent may wait on, an exit status that tells `exit` from a CPU fault, orphans that the kernel cleans up – and programs that start programs |
| 26 | [The shell as a program](26-shell.md) | `read(0, …)` gives a program one edited line from the keyboard; the first programs in Rust (a small `user/` crate) and a shell in ring 3 that starts programs, waits for them and says how they ended. Bugs #34 and #35 (1-CPU hangs in earlier chapters) found and fixed on the way |
| 27 | [Pipes](27-pipes.md) | `pipe`, `dup` and `dup2`: a ring of 4 KiB with two counted ends, descriptors 0–2 that a child inherits, and a shell with `\|`, `<`, `>` and `>>`; three Rust programs (`upper`, `wc`, `count`) to try it on |
| 28 | [Signals](28-signals.md) | `kill`, `ignore`, `sleep` and Ctrl+C: a signal ends a program at the end of a system call or at a timer tick, blocked reads and writes give up, the shell hands Ctrl+C to the programs it waits for; no handlers (the limit is named); the programs `spin`, `stubborn` and `killer` |
| 29 | [Threads and futexes](29-threads.md) | `thread_create`, `thread_exit`, `thread_join`: a program is a table of threads on one set of page tables and ends as a whole; the futex (`futex_wait`/`futex_wake`) and a `Mutex` built on it – four threads count to 400 000 together; the stack is the program's own |
| 30 | [The network: e1000, Ethernet, ARP, IPv4 and ping](30-network.md) | a driver for the Intel e1000 card (rings, DMA, polling), Ethernet/ARP/IPv4/ICMP-echo packets as functions on bytes with the Internet checksum (RFC 1071), a small stack that learns MAC addresses and answers ARP and ping, the shell commands `netinfo` and `ping` – QEMU's gateway answers |
| 31 | [UDP and sockets](31-sockets.md) | UDP with its pseudo-header checksum, a table of sockets (ports, queues), the system calls `socket`, `bind`, `sendto`, `recvfrom`, `set_timeout` with a descriptor as the handle; a program that talks to itself over 127.0.0.1 and downloads a file from QEMU's TFTP server |
| 32 | [TCP](32-tcp.md) | TCP (RFC 9293) as a state machine on bytes: handshake, sequence numbers, window, retransmission with the timer of RFC 6298, `TIME-WAIT`, a listener with a backlog; a thread of the network; the system calls `connect`, `listen`, `accept`, `shutdown` and `read`/`write` on a socket; a program that talks to itself over 127.0.0.1 and to a real echo server behind the card (QEMU `guestfwd`) |
| 33 | [DHCP, DNS and HTTP](33-dhcp-dns-http.md) | the kernel asks QEMU's DHCP server for its address at boot (DISCOVER – OFFER – REQUEST – ACK over the limited broadcast, with retransmission) and a system call `netconfig` tells programs what it got; a DNS client (RFC 1035: compression pointers followed only backwards, CNAME chains, a check that a response is the answer to *our* question) and an HTTP/1.0 client (where a body ends, RFC 9112 6.3), both as libraries of the user crate and programs; two real servers on the host side behind `guestfwd` – a web server (shell) and a name server over TCP (Python) |
| 34 | [SMEP, SMAP and XSAVE](34-smep-smap-xsave.md) | the processor's guards against the *kernel* touching programs' memory are switched on in every CPU (SMEP: no execution of user pages, SMAP: no access unless `stac`/`clac` opened the door), so every place that reads or writes a program's memory becomes one of three small functions that copy; two new crash boots show the CPU refusing; the floating point state is saved with XSAVE (x87, SSE and the upper halves of AVX's 256-bit registers, 832 bytes) with the old FXSAVE as fallback, and two assembler programs prove that the upper halves stay apart |
| 35 | [Giving memory back](35-memory-reclaim.md) | a cache that nobody tells: every CPU has its own TLB, so a page may only be freed after a *shootdown* (an interrupt that makes all CPUs forget it); kernel stacks come back at the same addresses (the drift of bug #36 is gone), `brk` gives back the page tables it empties, and `stack_alloc`/`stack_free` give a thread a stack with an unmapped guard page; `brkrace` shows what a missing shootdown does to a program |
| 36 | [Testing how a kernel fails](36-failure.md) | the *n*-th frame allocation fails, once, at every point of an operation (`inject.rs`), and every message of the course is damaged at every position (cut, bit flipped, byte set to 0/255) - two things were found that no counter-check had pointed at: a program that could panic the kernel by being unlucky with frames (`task::new_thread`), and an HTTP status `000` that was accepted; a TCP session through a wire that loses or damages each segment in turn; `mutate.py` breaks one line at a time (18 lines: 17 killed, 1 survives on purpose), and `scripts/counterchecks.py` counts the counter-checks of the pages |

The course of the plan ends with chapter 36 (release 1.1.0 had chapters 1–20; chapters 21–23 were added on 2026-11-27, 24–25
on 2026-12-15, 26–33 on 2026-12-22 and 34–36 on 2026-12-23; release 2.0.0 of 2026-12-24 is the first with all of them – [`docs/ROADMAP.md`](../ROADMAP.md) has the history). Beside the chapters there are [exercises](../exercises.md) (a function of a chapter to write again, with the chapter's own tests as the check), [diagrams](../diagrams.md) of the finished kernel and a [glossary](../glossary.md) with the chapter that introduces each word. The pilot (chapters 1–4) gets a round of feedback from readers, and the chapters
after it change with what they report. If you get stuck, use the issue form
[**I got stuck in a course chapter**](https://github.com/FreakySneaky787/yak-kernel/issues/new?template=course-stuck.yml);
if something was unclear even though it worked, use
[**Feedback on the course**](https://github.com/FreakySneaky787/yak-kernel/issues/new?template=course-feedback.yml).
That is exactly the feedback the pilot is for – [CONTRIBUTING.md](../../CONTRIBUTING.md) says more.
