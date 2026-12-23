# Diagrams

Five pictures of how the finished kernel (the code of [chapter 36](course/36-failure.md)) is put together. They are plain text on
purpose: they show everywhere, they can be diffed, and **a script checks the numbers in them against the source** –
`scripts/check-diagrams.py` reads the block at the end of this page and compares every line with the constant in
`course/36-failure/kernel/src/`. What it does *not* check is the *shape* of a picture (an arrow, a box); that is my reading of the code and of the chapters
named under each picture – if a picture and a chapter disagree, the chapter (which has a test) is right and the picture is a bug: please report it.

## 1. The address space

```text
 virtual address                                      who maps it                          chapter
 ──────────────────────────────────────────────────────────────────────────────────────────────────
 0xFFFF_FFFF_8000_0000 ─ the kernel image            Limine, from linker.ld                1, 9
 0xFFFF_FF80_0000_0000 ┐
                       │  kernel stacks of threads   stack.rs (8 pages each, a guard page  13, 35
 0xFFFF_FF00_0000_0000 ┘  (reused after a TLB shootdown)  below each)
 0xFFFF_FD80_0000_0000 ─  the kernel heap, from here  heap.rs                              10
        ...               HHDM: all physical memory,  Limine (the address is given at boot) 8, 9
                          reached by adding an offset
 ═══════════════ the kernel half above, the program's half below (bit 47) ═════════════════
 0x0000_8000_0000_0000 ─ USER_END: the first address that is no program's
 0x0000_7FFF_FFFF_0000 ─ the top of the program's stack (4 pages grow down from here)      20, 21
 0x0000_7F00_0000_0000 ─ STACK_AREA: stacks of the program's other threads (guard pages)   29, 35
 0x0000_7000_0000_0000 ─ IMAGE_END: no ELF segment may reach this                          21
          ...             the heap of the program: starts behind the image, grows up        23
                          with brk, pages appear on the first touch (demand paging)
 0x0000_0000_0001_0000 ─ IMAGE_START: the lowest address an ELF segment may have          21
 0x0000_0000_0000_0000 ─ page 0 is never mapped: a null pointer faults                    9
```

*Read it as:* every program has its own lower half and shares the upper half; the kernel can reach a program's memory (that is what `uaccess.rs`
is for, chapter 34) but a program cannot reach the kernel's. The two heaps are different things: the kernel's (`alloc`, chapter 10) and a program's (`brk`,
chapter 23).

## 2. The states of a thread

```text
                      a CPU takes it from the queue
              ┌───────────────────────────────────────┐
              │                                       ▼
          ┌───────┐   yield / the tick of the timer ┌─────────┐   it ends   ┌──────┐
 spawn ──▶│ Ready │◀────────────────────────────────│ Running │────────────▶│ Dead │
          └───────┘                                 └─────────┘             └──────┘
              ▲                                          │                    │
              │ wake(wait)                               │ wait_for(wait)     │ reap(): the stack
              │                                          ▼                    ▼ is given back
              │                                ┌─────────────────┐       (chapters 13, 35)
              └────────────────────────────────│ Blocked(Wait)   │
                                               └─────────────────┘
   Wait is one of:  Until(tick)  Input  Join(thread)  Event(number)
```

*Read it as:* a thread that waits is not in the queue at all; whoever makes the thing happen calls `wake` for that wait. A thread that is
still on a CPU when the wake-up comes (it said "I wait" but has not switched away yet) is *not lost*: the block is cancelled. Chapters 13 and 15; the
test `no_wake_up_is_lost_between_cpus` shows it.

## 3. A system call, from `int 0x80` to the result

```text
 ring 3 (the program)                         ring 0 (the kernel, on the thread's own kernel stack)
 ─────────────────────                        ───────────────────────────────────────────────────
 mov rax, number ; mov rdi, a ; ...
 int 0x80 ───────────────────────────────────▶ the CPU switches to RSP0 of the TSS and pushes SS, RSP, RFLAGS, CS, RIP
                                              syscall_entry: pushes the registers a Rust function may change
                                              syscall(): `sti` (the call may wait), then match on RAX
                                                 → files::read / demand::brk / process::spawn_call / ...
                                              the result is written into the saved RAX (negative = minus errno)
 rax = result ◀───────────────────────────── pops the registers; iretq (back to ring 3)
```

*Read it as:* the program's registers are saved on the *kernel* stack of its thread, so a call that waits can be switched away from and resumed later, possibly on
another CPU. Chapter 20 (the mechanism), 22 (files), 34 (the checks of the pointers a program gives).

## 4. A frame from the network card to a socket

```text
 e1000 (the card; the kernel looks at its ring, no interrupt: chapter 30)
   │  the "net" thread: service() every millisecond, and a call that waits looks too
   ▼
 Ethernet ──── type 0x0806 ──▶ ARP: learn who has which MAC address, answer "who has my address?"
   │
   │ type 0x0800
   ▼
 IPv4 ── checksum wrong, or not for our address (UDP to the limited broadcast excepted) ──▶ dropped, counted
   │
   │ protocol field
   ├── 1  ──▶ ICMP echo: answer a request; a reply wakes the `ping` that waits
   ├── 17 ──▶ UDP: checksum; the destination port picks a socket; the datagram waits in its queue  (chapter 31, 33)
   └── 6  ──▶ TCP: checksum; the connection table; the state machine answers or delivers bytes (chapter 32)
```

*Read it as:* each layer checks its own checksum and throws away what it cannot trust; chapter 36 damages every bit of such frames to show that.

## 5. Giving memory back: the one safe order

```text
  1. take the page (or the stack) out of the tables        paging::take_range / stack::free    ← the frames are NOT free yet
  2. shoot down: every CPU executes invlpg for it          tlb::shootdown   (interrupts on, no lock held, waits for all CPUs)
  3. only now: give the frames back, release the addresses stack::settle / paging::release
```

*Read it as:* with several CPUs each has its own TLB. A frame freed before step 2 may still be reached through a CPU's old translation while somebody else
already owns it. Chapter 35; counter-checks A and B of that chapter put the order wrong on purpose and the kernel crashes.

## The numbers that are checked

Every line is `NAME = value` and `file`: the script finds `const NAME` in that file (below `course/36-failure/kernel/src/`) and compares the value.

```constants
USER_END = 0x0000_8000_0000_0000                  address_space.rs
IMAGE_START = 0x1_0000                            elf.rs
IMAGE_END = 0x7000_0000_0000                      elf.rs
STACK_TOP = 0x7FFF_FFFF_0000                      user.rs
STACK_PAGES = 4                                   user.rs
STACK_AREA = 0x7F00_0000_0000                     thread.rs
AREA_START = 0xFFFF_FF00_0000_0000                stack.rs
AREA_END = 0xFFFF_FF80_0000_0000                  stack.rs
START = 0xFFFF_FD80_0000_0000                     heap.rs
PROTOCOL_UDP = 17                                 udp.rs
PROTOCOL_TCP = 6                                  tcp.rs
PROTOCOL_ICMP = 1                                 net.rs
ETHERTYPE_IPV4 = 0x0800                           net.rs
ETHERTYPE_ARP = 0x0806                            net.rs
SYSCALL_VECTOR = 0x80                             user.rs
STACK_PAGES = 8                                   task.rs
FLUSH_ALL_FROM = 32                               tlb.rs
```

The enum of picture 2 is checked too: `State` in `task.rs` must have exactly `Ready`, `Running`, `Blocked(Wait)`, `Dead`, and `Wait` exactly `Until`, `Input`,
`Join`, `Event`.
