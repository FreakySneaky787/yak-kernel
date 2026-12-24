# 35 – Giving memory back: TLB shootdown, reused stacks, empty page tables, guard pages for threads

**Goal:** the kernel gives back what it was given – and does it in the one order that is safe on a machine with several CPUs: take the page out of the tables, make **every** CPU forget it, and only then use the frame (or the address) for something else.
**You end up with:** a module `tlb.rs` (`shootdown`: an inter-processor interrupt that makes every CPU drop given translations), kernel stacks whose addresses are used again (bug #36 of chapter 31 is gone: the area no longer fills up, and no frame is lost however many threads come and go), `paging::release` that gives back a range of a program's pages *and the page tables they leave empty* (used by `brk` when the heap shrinks), and – new for programs – two system calls, `stack_alloc` and `stack_free` (34 and 35), that give a thread a stack with an unmapped **guard page** below it, with three test programs: `stackcycle`, `stackguard` and `brkrace` (assembler).
**Code:** [`course/35-memory-reclaim/`](https://github.com/FreakySneaky787/yak-kernel/tree/main/course/35-memory-reclaim)
(chapter 34 plus `kernel/src/tlb.rs`, `programs/stackcycle.S`, `programs/stackguard.S`, `programs/brkrace.S`; `stack.rs`, `paging.rs`, `demand.rs`, `thread.rs`, `task.rs`, `user.rs`, `user/src/lib.rs`, the Makefile and `expected.txt` grow or change)
**What changed:** `diff -ru course/34-smep-smap-xsave course/35-memory-reclaim` (in the repository) shows every line this chapter adds.

## Background: a cache that nobody tells
**Where this comes from.** What I could read in a source is marked with it: the Linux kernel at tag v6.12, file `arch/x86/mm/tlb.c` (read in the sandbox from `raw.githubusercontent.com`). **The Intel manuals (SDM Vol. 3A, section 4.10, "Caching translation information") I could not read here** – what they say I know from memory and mark *own knowledge*; where the machine itself shows it (a test, a real run) it says so.

**The TLB.** To turn a virtual address into a physical one the CPU walks four tables (chapter 9) – four memory reads. So it keeps the result in a small cache of its own, the **TLB** (*translation lookaside buffer*). **Every CPU has one of its own**, and when somebody changes an entry in the tables in memory, no CPU is told (own knowledge; the first test below shows it on this machine). The CPU that made the change drops the old translation itself with `invlpg` – that is what `paging::unmap` has done since chapter 9. The *other* CPUs keep the old translation until the entry is pushed out of their TLB or something flushes it. Nobody can say when.

That is harmless as long as nobody uses the address again – and it was the reason why, until now, the kernel **never** used the address of a stack again (`stack.rs` of chapters 9–34: "virtual addresses are plentiful"). It becomes a crash, or a leak, the moment somebody does: the address is handed to a new stack, a CPU that ran on the old one still has the *old frame* behind it – a frame that has been given back and may belong to somebody else by now. Bug #36 of chapter 31 (`docs/BUGS.md`) has the first attempt: addresses reused, no shootdown, and with 4 CPUs `demand::tests::programs_give_their_heap_back` crashed with a fetch at address 0 in kernel mode. Counter-checks A and B below make the same thing happen again, on purpose.

**What the cost of *not* reusing was.** Every stack took new addresses, and every 2 MiB of addresses needs a page table that `paging::unmap` does not give back. Chapter 31 hid that for the first 64 MiB (`stack::prepare`, about 1800 stacks of a thread) – after that the free frames drifted again.

**A shootdown.** The CPU that changes the tables sends every other CPU an interrupt; the handler there executes `invlpg` for the addresses; the sender waits until all have answered. Linux does exactly that (`native_flush_tlb_multi` in `tlb.c`: `on_each_cpu_mask(cpumask, flush_tlb_func, (void *)info, true)` – the last argument, `true`, is "wait until it has run"). Two more things in the same file are worth taking over:
- **Many pages are not flushed one by one.** `tlb_single_page_flush_ceiling = 33` ("Each single flush is about 100 ns, so this caps the maximum overhead at _about_ 3,000 ns"): more pages than that, and the CPU flushes everything. This chapter does the same with a ceiling of 32 – a number of my own, of the same size, not Linux's.
- **When page tables are freed, everybody must be asked.** Linux's comment: "If no page tables were freed, we can skip sending IPIs to CPUs in lazy TLB mode […] However, if page tables are getting freed, we need to send the IPI everywhere, to prevent CPUs in lazy TLB mode from tripping up on the new contents of what used to be page tables, while doing a speculative memory access." This kernel has no lazy TLB mode and asks *every* CPU always – so it does what the comment demands, by being simpler.

**The rules of a shootdown** – they are in the header of `tlb.rs`, and every one of them is a way to hang the machine:
1. **Interrupts on.** The sender waits for the others. Two CPUs that wait for each other with their interrupts off wait for ever. `shootdown` asserts it.
2. **No lock held** that another CPU could be waiting for with its interrupts off (the page table lock, the heap, the scheduler) – the same reasoning, with a lock in between.
3. **The order is always:** change the tables → shoot down → *then* free the frames or hand out the addresses. Free first, and another thread can be given the frame while a CPU still reads it through the old translation.

**What this chapter does not do** – the honest list first: the shootdown asks *all* CPUs, not only those that ran on the address space (Linux keeps a `cpumask`); there is no batching of shootdowns across calls (each `brk` and each `stack_free` is one); the hole of chapter 34 – a thread of a program shrinks its heap between the kernel's range check and the copy, and the kernel faults inside the copy – **is not closed** (see "What can go wrong"); the stacks of *user* threads are a fixed area of 32 stacks per program; no `invpcid`, no PCID (each switch of CR3 flushes what is not global).

## Step 1: `tlb.rs`
```rust,file=kernel/src/tlb.rs
pub fn invalidate_page_here(address: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
}
```
```rust,file=kernel/src/tlb.rs
fn forget_here(pages: &[u64]) {
    if pages.len() > FLUSH_ALL_FROM {
        flush_all_here();
    } else {
        for &page in pages {
            invalidate_page_here(page);
        }
    }
}
```
`forget_here` is what each CPU runs in the handler of the wake-up interrupt (chapters 14 and 15) – `smp::run_on` is that mechanism: a job in the mailbox of the CPU, an interrupt, the CPU runs the job. A CPU that is asked to run a job on *itself* just runs it. (`invlpg` is `nostack, preserves_flags`; the full flush is a write of CR3 with its own value, own knowledge: that drops all translations except those of pages marked global, and this kernel marks none.)
```rust,file=kernel/src/tlb.rs
pub fn shootdown(pages: &[u64]) {
    if pages.is_empty() {
        return;
    }
    assert!(
        interrupts::enabled(),
        "a shootdown waits for the other CPUs: interrupts must be on"
    );
    SHOOTDOWNS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    for cpu in 0..smp::online() {
        let list: Vec<u64> = pages.to_vec();
        smp::run_on(cpu, move || forget_here(&list));
    }
}
```

Note what is asked: **every** CPU, this one too. A thread can be moved to another CPU by the scheduler at any moment, so "the CPU I am on" is no stable idea.

## Step 2: stacks that come back
`free` takes the pages out of the tables – and no more. The frames and the addresses wait in a list of *pending* stacks, until a thread calls `settle`:
```rust,file=kernel/src/stack.rs
pub fn free(stack: Stack) {
    let mut frames = Vec::with_capacity(stack.pages as usize);
    let mut page = stack.guard + PAGE_SIZE;
    while page < stack.top {
        if let Some(frame) = paging::unmap(page) {
            frames.push(frame);
        }
        page += PAGE_SIZE;
    }
    without_interrupts(|| POOL.lock().pending.push(Pending { stack, frames }));
}
```
```rust,file=kernel/src/stack.rs
pub fn settle() -> usize {
    if !interrupts::enabled() {
        return 0;
    }
    let pending: Vec<Pending> = without_interrupts(|| core::mem::take(&mut POOL.lock().pending));
    if pending.is_empty() {
        return 0;
    }
    let mut pages = Vec::new();
    for item in &pending {
        pages.extend((1..=item.stack.pages).map(|page| item.stack.guard + page * PAGE_SIZE));
    }
    tlb::shootdown(&pages);
    let count = pending.len();
    for item in pending {
        for frame in item.frames {
            pmm::free_frame(frame);
        }
        without_interrupts(|| POOL.lock().free.push(item.stack));
    }
    count
}
```

`free` does not wait – it can be called with interrupts off (the scheduler's `reap` is not, but a caller that holds a lock may be). `settle` waits, so with interrupts off it does *nothing* and says 0; the stacks stay pending until the next call with interrupts on. `alloc` takes a settled stack of the **same number of pages** first, and only makes new addresses if there is none:
```rust,file=kernel/src/stack.rs
pub fn alloc(pages: u64) -> Result<Stack, MapError> {
    let size = (pages + 1) * PAGE_SIZE; // the guard page takes address space, but no frame
    let reused = without_interrupts(|| {
        let mut pool = POOL.lock();
        let at = pool.free.iter().position(|stack| stack.pages == pages);
        at.map(|at| pool.free.swap_remove(at))
    });
    let stack = reused.unwrap_or_else(|| {
        let guard = NEXT.fetch_add(size, Ordering::Relaxed);
        assert!(guard + size <= AREA_END, "the stack area is full");
        Stack {
            guard,
            top: guard + size,
            pages,
        }
    });
    for page in 1..=pages {
        let frame = match pmm::alloc_frame_zeroed() {
            Some(frame) => frame,
            None => {
                give_up(stack, page - 1);
                return Err(MapError::OutOfFrames);
            }
        };
        if let Err(error) = paging::map(stack.guard + page * PAGE_SIZE, frame, Flags::DATA) {
            pmm::free_frame(frame);
            give_up(stack, page - 1);
            return Err(error);
        }
    }
    Ok(stack)
}
```

A stack that comes back has the *same addresses* and **new, zeroed frames** – nothing of the old thread is in it. Who calls `settle`: `task::reap`, which `spawn` and `join` call, with interrupts on and no lock held:
```rust,file=kernel/src/task.rs
fn reap() {
    let dead: Vec<Box<Thread>> = without_interrupts(|| {
        let mut guard = SCHEDULER.lock();
        let Some(scheduler) = guard.as_mut() else {
            return Vec::new();
        };
        let ids: Vec<Id> = scheduler
            .threads
            .iter()
            .filter(|&(_, t)| t.state == State::Dead && t.on_cpu.is_none())
            .map(|(&id, _)| id)
            .collect();
        ids.iter().filter_map(|id| scheduler.threads.remove(id)).collect()
    });
    for thread in dead {
        if let Some(stack) = thread.stack {
            stack::free(stack);
        }
    }
    // the stacks that were taken out of the tables - now, or earlier by a caller that could not wait - are settled: every CPU forgets
    // them, the frames go back, the addresses can be used again (chapter 35). Does nothing if interrupts are off.
    stack::settle();
}
```

## Step 3: page tables that go back
`paging::unmap` gave back pages and left the tables. `take_range` walks the tables of the running program over a range, removes every page and **every table that this leaves without a present entry** (a PT, then the PD, then the PDPT), and returns the frames – it does *not* free them:
```rust,file=kernel/src/paging.rs
pub fn take_range(start: u64, end: u64) -> Taken {
    assert!(
        start % PAGE_SIZE == 0 && end % PAGE_SIZE == 0 && start <= end,
        "whole pages"
    );
    assert!(
        end <= 1 << 47,
        "the lower half only: the kernel's tables are shared by every address space"
    );
    let mut taken = Taken {
        pages: Vec::new(),
        frames: Vec::new(),
    };
    if start < end {
        crate::interrupts::without_interrupts(|| {
            let _lock = LOCK.lock();
            take_level(read_cr3(), 4, 0, start, end, &mut taken);
        });
    }
    taken
}
```
```rust,file=kernel/src/paging.rs
fn take_level(frame: PhysAddr, level: u32, base: u64, start: u64, end: u64, taken: &mut Taken) {
    let span = 1u64 << (12 + 9 * (level - 1)); // what one entry covers: 512 GiB, 1 GiB, 2 MiB, 4 KiB
    let entries = &mut table(frame).0;
    for index in 0..512usize {
        let low = base + index as u64 * span;
        if low >= end {
            break;
        }
        if low + span <= start {
            continue;
        }
        let entry = entries[index];
        if !entry.is(Flags::PRESENT) {
            continue;
        }
        if level == 1 {
            entries[index] = Entry(0);
            crate::tlb::invalidate_page_here(low);
            taken.pages.push(low);
            taken.frames.push(entry.address());
        } else {
            assert!(!entry.is(Flags::HUGE), "a program's address space has no huge pages");
            take_level(entry.address(), level - 1, low, start, end, taken);
            if table(entry.address()).0.iter().all(|e| !e.is(Flags::PRESENT)) {
                entries[index] = Entry(0);
                crate::tlb::invalidate_page_here(low);
                taken.pages.push(low);
                taken.frames.push(entry.address());
            }
        }
    }
}
```
The returned `pages` list holds the pages **and the base address of every table that was removed**, because a table that is gone must be forgotten too: the CPU also caches the upper levels of a walk (own knowledge; Linux's comment above says the same about "what used to be page tables"). Only the lower half is touched (`assert!(end <= 1 << 47)`): the tables of the kernel's half are shared by every address space and are never freed.
`release` is the whole order in four lines:
```rust,file=kernel/src/paging.rs
pub fn release(start: u64, end: u64) {
    let taken = take_range(start, end);
    crate::tlb::shootdown(&taken.pages);
    for frame in taken.frames {
        pmm::free_frame(frame);
    }
}
```

`brk` uses it when the break moves down. And it first moves the break:
```rust,file=kernel/src/demand.rs
pub fn brk(address: u64) -> Result<u64, i64> {
    let me = crate::thread::pid();
    let heap = heap().ok_or(ENOMEM)?;
    if address == 0 {
        return Ok(heap.end);
    }
    if address < heap.start || address - heap.start > HEAP_MAX {
        return Err(ENOMEM);
    }
    // The break moves first: from now on a touch of a page above it is no demand-paging case but the end of the program (a thread on another CPU
    // that touches such a page must not get a *new* page while we take the old ones away).
    interrupts::without_interrupts(|| {
        if let Some(entry) = HEAPS.lock().get_mut(&me) {
            entry.end = address;
        }
    });
    // Moving down: the pages that are above the new break are given back - and the page tables that they leave empty (chapter 35). Another
    // thread of the program may be running on another CPU and hold the translations: every CPU forgets them before the frames are free.
    // A page that was never touched is not there: nothing to give back. Moving up needs no work.
    let (old_end, new_end) = (align_up(heap.end, PAGE_SIZE), align_up(address, PAGE_SIZE));
    if new_end < old_end {
        paging::release(new_end, old_end);
    }
    Ok(address)
}
```

**Why the break moves first.** A thread on another CPU that touches a page above the new break must get the end of the program (chapter 20), not a *new* page from demand paging (chapter 23) – and `handle_page_fault` decides by looking at the heap's end. Counter-check J2 below shows what happens if the order is the other way round.

## Step 4: stacks for threads, with a guard page
Until now a thread of a program (chapter 29) ran on a stack that the program chose – in the test programs a static array. The kernel could not put anything beside it. Two new calls change that:
```text
stack_alloc(pages)  -> the address above the stack, or -ENOMEM / -EINVAL / -EAGAIN     pages: 1 to 64
stack_free(top)     -> 0, or -EINVAL for an address that is no stack of this program, or one that is not in use
```
The stacks lie in an area of the program's address space (`0x7F00_0000_0000`, a number I chose: far from the image, the heap and the main stack just below `0x7FFF_FFFF_0000`), one after the other, each with its **guard page** – the lowest page of the slot, never mapped. A program has at most 32 of them (`MAX_STACKS`).
```rust,file=kernel/src/thread.rs
pub fn stack_alloc(pages: u64) -> Result<u64, i64> {
    if pages == 0 || pages > MAX_STACK_PAGES {
        return Err(EINVAL);
    }
    let pid = pid();
    let guard = with_table(|table| -> Result<u64, i64> {
        let process = table.processes.get_mut(&pid).ok_or(ESRCH)?;
        if process.exit.is_some() {
            return Err(EAGAIN);
        }
        if let Some(stack) = process
            .stacks
            .iter_mut()
            .find(|stack| stack.state == StackState::Free && stack.pages == pages)
        {
            stack.state = StackState::InUse;
            return Ok(stack.guard);
        }
        if process.stacks.len() >= MAX_STACKS {
            return Err(ENOMEM);
        }
        let guard = process
            .stacks
            .iter()
            .map(|stack| stack.top())
            .max()
            .unwrap_or(STACK_AREA);
        process.stacks.push(UserStack {
            guard,
            pages,
            state: StackState::InUse,
        });
        Ok(guard)
    })?;
    // the pages are mapped outside the lock (this thread runs on the program's tables): a page that was not there needs no shootdown
    for page in 1..=pages {
        let address = guard + page * PAGE_SIZE;
        let mapped = pmm::alloc_frame_zeroed().and_then(|frame| match paging::map(address, frame, Flags::USER_DATA) {
            Ok(()) => Some(()),
            Err(_) => {
                pmm::free_frame(frame);
                None
            }
        });
        if mapped.is_none() {
            // nobody has seen these pages: back they go, with nothing to forget
            for done in 1..page {
                if let Some(frame) = paging::unmap(guard + done * PAGE_SIZE) {
                    pmm::free_frame(frame);
                }
            }
            set_stack_state(pid, guard, StackState::Free);
            return Err(ENOMEM);
        }
    }
    Ok(guard + (pages + 1) * PAGE_SIZE)
}
```
```rust,file=kernel/src/thread.rs
pub fn stack_free(top: u64) -> Result<u64, i64> {
    let pid = pid();
    let (guard, pages) = with_table(|table| {
        let process = table.processes.get_mut(&pid).ok_or(ESRCH)?;
        let stack = process
            .stacks
            .iter_mut()
            .find(|stack| stack.top() == top && stack.state == StackState::InUse)
            .ok_or(EINVAL)?;
        stack.state = StackState::Freeing;
        Ok::<(u64, u64), i64>((stack.guard, stack.pages))
    })?;
    paging::release(guard + PAGE_SIZE, top);
    let _ = pages;
    set_stack_state(pid, guard, StackState::Free);
    Ok(0)
}
```
A stack has a state: `InUse`, `Freeing` (out of the tables, not yet forgotten by every CPU: nobody may be handed it) and `Free`. The state changes happen under the table's lock; the paging and the shootdown happen outside it.

**What the kernel cannot know** is whether a thread still runs on a stack that is freed. If one does, its next push is a page fault and the program ends – the programmer's own doing, and the same result as writing through any freed pointer.

## Step 5: three programs
`stackguard` asks for a stack of 4 pages, starts a thread on it and the thread pushes without end. After 2048 pushes (4 pages of 8 bytes) the next one lands on the guard page: a page fault, and the kernel ends the program.
```asm,file=programs/stackguard.S
_start:
        mov     eax, 34                 # stack_alloc(4)
        mov     edi, 4
        int     0x80
        test    rax, rax
        js      fail
        mov     rsi, rax                # the stack: the address above it
        lea     rdi, [rip + runaway]    # the entry
        xor     edx, edx                # the argument
        mov     eax, 18                 # thread_create
        int     0x80
        test    rax, rax
        js      fail
        mov     rdi, rax
        mov     eax, 20                 # thread_join: does not come back - the thread's fault ends the program
        int     0x80
        mov     edi, 5
        jmp     leave
fail:
        mov     edi, 1
leave:
        mov     eax, 2
        int     0x80
        ud2
```

`stackcycle` asks for a stack, looks at it, writes into it, gives it back – 300 times. Every round the kernel must hand out **the same address** and the memory must be **zero** (nothing of the round before). And it asks the kernel *which bytes are the program's*: the system call `open` reads its path from the program's memory and answers `-14` (`EFAULT`) for an address that is not mapped – for the highest and lowest byte of the stack it must say something else, for the byte under the stack (the guard page) and the one above it, `-14`. Then it frees a stack twice, frees a wrong address, and asks for 0 and 65 pages:
```asm,file=programs/stackcycle.S
_start:
        xor     r12d, r12d              # the first top, once there is one
        mov     ebx, 300
again:
        mov     eax, 34                 # stack_alloc(4)
        mov     edi, 4
        int     0x80
        test    rax, rax
        js      bad_alloc
        test    r12, r12
        jnz     compare
        mov     r12, rax
compare:
        cmp     rax, r12
        jne     bad_address
        mov     r13, rax
        cmp     qword ptr [r13 - 8], 0          # the highest word of the stack
        jne     leak
        cmp     qword ptr [r13 - 16384], 0      # the lowest word: top - 4 pages
        jne     leak
        # which bytes the kernel considers the program's: `open` reads its path from the program's memory and answers -14 (EFAULT) for
        # an address that is not mapped - the stack's first and last byte are, the byte under it (the guard page) and the byte over it are not
        lea     rdi, [r13 - 1]
        mov     esi, 1
        mov     edx, 1                  # OPEN_READ: a call with wrong flags is refused before the path is looked at
        mov     eax, 4
        int     0x80
        cmp     rax, -14
        je      bad_top
        lea     rdi, [r13 - 16384]
        mov     esi, 1
        mov     edx, 1                  # OPEN_READ: a call with wrong flags is refused before the path is looked at
        mov     eax, 4
        int     0x80
        cmp     rax, -14
        je      bad_bottom
        lea     rdi, [r13 - 16385]
        mov     esi, 1
        mov     edx, 1                  # OPEN_READ: a call with wrong flags is refused before the path is looked at
        mov     eax, 4
        int     0x80
        cmp     rax, -14
        jne     bad_guard
        mov     rdi, r13
        mov     esi, 1
        mov     edx, 1                  # OPEN_READ: a call with wrong flags is refused before the path is looked at
        mov     eax, 4
        int     0x80
        cmp     rax, -14
        jne     bad_above
        mov     qword ptr [r13 - 8], 0x1234
        mov     qword ptr [r13 - 16384], 0x5678
        mov     rdi, r13
        mov     eax, 35                 # stack_free(top)
        int     0x80
        test    rax, rax
        jnz     bad_free
        dec     ebx
        jnz     again
        mov     rdi, r13                # the same stack again: it is not in use
        mov     eax, 35
        int     0x80
        cmp     rax, -22
        jne     bad_twice
        lea     rdi, [r13 + 1]          # not a stack's top
        mov     eax, 35
        int     0x80
        cmp     rax, -22
        jne     bad_garbage
        xor     edi, edi                # a stack of no pages
        mov     eax, 34
        int     0x80
        cmp     rax, -22
        jne     bad_zero
        mov     edi, 65                 # a stack of 65 pages
        mov     eax, 34
        int     0x80
        cmp     rax, -22
        jne     bad_big
        xor     edi, edi
        jmp     leave
bad_alloc:
        mov     edi, 1
        jmp     leave
leak:
        mov     edi, 2
        jmp     leave
bad_free:
        mov     edi, 3
        jmp     leave
bad_address:
        mov     edi, 4
        jmp     leave
bad_twice:
        mov     edi, 5
        jmp     leave
bad_garbage:
        mov     edi, 6
        jmp     leave
bad_zero:
        mov     edi, 7
        jmp     leave
bad_big:
        mov     edi, 8
        jmp     leave
bad_top:
        mov     edi, 9
        jmp     leave
bad_bottom:
        mov     edi, 10
        jmp     leave
bad_guard:
        mov     edi, 11
        jmp     leave
bad_above:
        mov     edi, 12
leave:
        mov     eax, 2
        int     0x80
        ud2
```

`brkrace` is the program the shootdown is for. A thread reads a heap page in a loop (so its CPU has the translation in its TLB); the main thread moves the break below that page. The reader's next read **must** be a page fault – if the CPU still had the old translation, it would go on reading a frame that has been given back, the main thread would wait for ever in `thread_join`, and the test would time out.
```asm,file=programs/brkrace.S
_start:
        xor     edi, edi                # brk(0): where the heap starts
        mov     eax, 7
        int     0x80
        mov     rbx, rax
        lea     rdi, [rbx + 3 * 4096]   # three pages of heap
        mov     eax, 7
        int     0x80
        mov     qword ptr [rbx], 1      # touch the first page (the kernel maps it now)
        mov     qword ptr [rbx + 8], 0  # the flag: set by the reader as soon as it runs
        mov     eax, 34                 # a stack of one page for the reader
        mov     edi, 1
        int     0x80
        test    rax, rax
        js      fail
        mov     rsi, rax
        lea     rdi, [rip + reader]
        mov     rdx, rbx                # the argument: the heap
        mov     eax, 18                 # thread_create
        int     0x80
        test    rax, rax
        js      fail
        mov     r12, rax
wait:
        cmp     qword ptr [rbx + 8], 1  # until the reader runs
        jne     wait
        mov     rdi, rbx                # brk(start): the page is given back
        mov     eax, 7
        int     0x80
        mov     rdi, r12                # thread_join: the reader's page fault ends the program
        mov     eax, 20
        int     0x80
        mov     edi, 5
        jmp     leave
fail:
        mov     edi, 1
leave:
        mov     eax, 2
        int     0x80
        ud2
```

## The tests
`make test` runs 415 tests in the kernel (chapter 34: 403; `every_shootdown_is_counted_and_asking_for_no_pages_is_not_one` in `tlb.rs` was added after the exercises showed a gap in the tests, see `docs/exercises.md`). New: 3 in `tlb.rs`, 1 in `paging.rs`, 3 in `user.rs`, and `stack.rs` has 6 (two of chapter 31's were replaced, see below).

**The shootdown** (`tlb.rs`):
- `another_cpu_goes_on_using_a_translation_that_cpu_0_has_dropped_until_it_is_shot_down` is the test that shows the *problem*: every CPU reads a word through a page (each now has the translation); then **CPU 0** (the change is done in the handler there, so that "which CPU made it" is not left to the scheduler) unmaps the page and maps another frame at the same address. CPU 0 sees the new word. After `shootdown` **every** CPU sees the new one - in every try. Whether another CPU *still sees the old one* before the shootdown, the test cannot demand of a given CPU in a given try: a CPU is free to drop a translation by itself (another access pushes it out of the TLB, a switch of the tables flushes it). **The first version demanded it – and failed in one run of chapter 36**, after 11 runs of this chapter's SMP series had passed. It now tries up to 50 times and requires that *some* CPU was stale in at least one try (with one CPU there is nobody to be stale, and only the second half is checked). The staleness is therefore *shown*, not *guaranteed*; what the kernel depends on is the second half.
- `a_shootdown_of_many_pages_flushes_everything_and_of_none_does_nothing`: 100 pages named (the full flush), the one that matters is not among them – and it is forgotten anyway; an empty list does not even count as a shootdown.
- `shootdowns_from_several_threads_at_the_same_time_all_finish`: four threads shoot down 50 times each, at once (the deadlock the rules are about).

**Stacks** (`stack.rs`):
- `the_stack_is_mapped_and_its_guard_page_is_not`, and `threads_alive_at_the_same_time_get_different_stacks_and_all_come_back` (40 stacks, none overlaps, all frames back).
- `a_stack_given_back_and_settled_comes_back_with_the_same_addresses_and_fresh_frames`: out of the tables at once, **its frames are not back before `settle`**, then they are; the same `Stack`; the lowest and the highest word are zero (the old words were `0xDEAD_BEEF` and `0xFEED`); a stack of another size does not take its place.
- `another_cpu_that_ran_on_a_stack_does_not_see_the_old_frames_when_the_addresses_come_back`: for every CPU: it reads the stack's word, the stack is given back and made again, a new word is written – the CPU must see the new one.
- `a_stack_that_cannot_be_made_gives_back_what_it_took`: with all but 4 frames hoarded, `alloc(8)` fails and not one frame stays taken.
- `threads_made_and_ended_over_and_over_cost_no_frames_and_the_addresses_stay_few`: **3000 threads one after the other** – 3000 × (8 + 1) pages is 105 MiB of addresses, well past the 64 MiB that `prepare` covers (the ~1800 threads of bug #36) – not one frame lost, and fewer than 64 stacks' worth of *new* addresses used. (The two tests of chapter 31 that counted 800 stacks are replaced by this one and the reuse tests.)

**Pages and tables** (`paging.rs`): `releasing_a_range_gives_back_the_pages_and_the_tables_they_leave_empty` – in a space of its own: 9 pages spread over 10 page tables and 2 directories (22 frames); `release` of the first four pages gives back 4 pages and 4 tables (8 frames, the directory stays); `release` of the rest leaves only the PML4; dropping the space gives that back.
**Programs** (`user.rs`): `a_thread_that_runs_off_its_stack_hits_the_guard_page_and_the_program_ends` (`stackguard`: `Killed("page fault")` and the frame count is the same afterwards); `stacks_asked_for_and_given_back_come_back_at_the_same_address_zeroed` (`stackcycle`: `Code(0)`); `a_page_the_break_took_away_is_gone_for_a_thread_on_another_cpu_too` (`brkrace` **20 times in a row**: `Killed("page fault")`, and no frame lost).
**At boot** (`expected.txt`): the shell runs the three programs: `Code(0)`, `Killed("page fault")`, `Killed("page fault")` (the typed commands are 47 now).

## Real transcript
A real boot of the normal kernel, three commands typed through the QEMU monitor, with the memory report before and after:

```text
yak> mem
frames: 28669 of 29252 free (111 of 114 MiB)
heap: 730448 bytes in use, 804 KiB mapped
yak> run /bin/stackcycle
/bin/stackcycle: Code(0)
yak> run /bin/stackguard
Ring 3: page fault at 0x40004a - the program is ended
/bin/stackguard: Killed("page fault")
yak> run /bin/brkrace
Ring 3: page fault at 0x40008e - the program is ended
/bin/brkrace: Killed("page fault")
yak> mem
frames: 28669 of 29252 free (111 of 114 MiB)
heap: 748288 bytes in use, 804 KiB mapped
```
The free frames are the same before and after: 300 stacks, a runaway thread, a heap that shrank under a reader – nothing lost. (The kernel heap grew by 17 840 bytes between the two reports; it is mapped in whole pages, and the 804 KiB did not change.)

## Counter-checks
One run each, in the sandbox, the results are the real ones. As in earlier chapters the harness **stops at the first red test** and runs the modules in the order of their names, so the test shown is the *first* that went red – not necessarily the one written for the broken line.

| | what I broke | what went red (real result) |
|---|---|---|
| A | `shootdown` sends nothing to anybody | `demand::tests::the_first_touch_of_a_page_maps_it_zeroed`: `PAGE FAULT at address 0x0 – page not present, read, kernel mode, instruction fetch` – **the crash of bug #36 again**: a stack's address reused, another CPU with the old translation. (That the cause is the stale translation is my explanation – the tests of `tlb.rs`, which run later, show the staleness itself.) |
| B | `settle` frees the frames and releases the addresses *without* the shootdown | the same test, the same crash. |
| C | `settle` does not release the addresses | `a_stack_given_back_and_settled_comes_back_with_the_same_addresses_and_fresh_frames`: `the same stack` – left and right differ (a new stack was made). |
| D | `release` without the shootdown (the old `brk`) | `a_page_the_break_took_away_is_gone_for_a_thread_on_another_cpu_too`: **`timeout after 90s – a test hangs?`** – the reader never gets its page fault. This is the stale translation seen from a program. |
| E | `take_level` never frees an emptied table | `releasing_a_range_gives_back_the_pages_and_the_tables_they_leave_empty`: `4 pages and 4 page tables are back, the PD stays` – left 18, right 14: the four tables stayed. |
| F | `alloc` also maps the guard page (and `free` does not know it) | `appproto::…no frame lost in 100 programs`: `left: 26558, right: 26658` – a frame per program is lost. The test written for the guard (`the_stack_is_mapped_and_its_guard_page_is_not`) comes *later* in the order and was not reached. |
| G | `stack_alloc` (programs) also maps the guard page | `stacks_asked_for_and_given_back_come_back_at_the_same_address_zeroed`: `Code(11)` – the program asked the kernel and the kernel said that the byte under the stack is readable. |
| H | `stack_free` does not check that the stack is in use | the same test: `Code(5)` – the second free of the same stack was not refused. |
| I | `stack_alloc` takes frames that are *not zeroed* | the same test: `Code(2)` – the memory of the new stack is not zero. |
| J | `brk` does not remember the new break at all | `demand::tests::a_heap_of_32_mib_costs_the_pages_touched`: the program is `Killed("page fault")` – the heap's end is never lowered *or raised*; it shows that the line is needed, **not** that the order matters. |
| J2 | `brk` lowers the break **after** `release` instead of before | `a_page_the_break_took_away_is_gone_for_a_thread_on_another_cpu_too`: **`timeout after 90s`** – this shows that the order matters. (My explanation, not looked at in detail: the reader's page fault in the gap finds the page still inside the heap and demand paging gives it a fresh page; it then reads for ever.) |

**What these show and what they do not.** A and B show the harm the chapter is about: without the shootdown the kernel crashes in a test that has nothing to do with stacks. D and J2 show it from the program's side, as a program that never ends. **G is the one that taught me something:** my first version of `stackguard` – a runaway thread, `Killed("page fault")` – **does not tell a guard page from no guard page** in a layout where the memory below the first stack is unmapped anyway: with the guard page *mapped* (counter-check G, run with the first version of `stackcycle`), `a_thread_that_runs_off_its_stack_hits_the_guard_page_and_the_program_ends` still **passed** (it is `[ok]` in the log) - the thread ran through the mapped "guard" page and died one page later. That is why `stackcycle` asks the kernel which bytes it counts as the program's (`open` with a path at the edge of the stack) – and with the first version of those probes, `open` refused the call for wrong *flags* (`-22`) before it ever looked at the address, so all four probes "passed" for the wrong reason until I gave them valid flags. `stackguard` shows that the CPU ends a thread at the edge; `stackcycle` shows where the edge is. Neither alone is enough.
**What I did not prove:** that the guard page is the page that ends a *real* overflow in a layout where another stack is mapped right below – the tests have it unmapped below the first stack and below the guard of every later one, but there is no test that makes a thread run off a stack with another, mapped stack next to it.

## What can go wrong
- **A shootdown with a lock held.** The sender waits for the answers; a CPU that waits for that lock with its interrupts off never answers. This is rule 2, and `task::reap` is where it would bite first: it is called from `spawn` and `join`, and a caller that held a lock *with interrupts on* across them would be at risk. The SMP series of this chapter (`KERNEL_SMP=1` 8 of 8, `=2` 2 of 2, `=4` 1 of 1 runs of all 414 tests pass, run before that one test was added) has not hit it; that is not a proof.
- **Order: frame first, shootdown after.** The error in the other direction is silent: a frame given back while a CPU still reads through the old translation. Another thread is given the frame, and the old CPU reads – or *writes* – the new owner's data. No test of the kernel can show this by a crash, only by a wrong word (`tlb.rs`'s first test, `stack.rs`'s CPU test).
- **A page table freed too early.** The base address of every removed table is in the list of addresses to forget; without that the CPU could walk through a table whose frame already belongs to somebody else (Linux's comment, above).
- **`stack_free` of a stack a thread runs on:** the program ends with a page fault at its next push. Not a kernel problem – and a program problem a kernel cannot check without tracking threads and stacks together, which this one does not.
- **The `brk` race of chapter 34 is still there.** A thread shrinks the heap between the kernel's range check (`readable`) and its copy: the copy faults in the kernel and the kernel panics. This chapter made the *release* correct; the *copy* needs a table of the instructions that may fault (Linux has one; I did not read it here). I wrote chapter 34 saying "the first thing chapter 35 should look at" – I looked at it, and it is not what this chapter closes.
- **All CPUs are asked, always.** A machine with 64 CPUs pays for 64 interrupts per `brk`. Linux asks only the CPUs in the address space's mask.

## The limits of this chapter
Every run is QEMU's emulation (TCG, no KVM): it has a TLB per CPU and `invlpg`, as the first test shows, but it is not the silicon, and how a *real* CPU's TLB behaves (size, how long it holds an entry) I did not test. The first counter-checks crash in the *first* test that touches a reused stack; on real hardware the timing would differ. `release` and `stack_free` work on the **current** tables – they can only be called by a thread of the program itself. A program has at most 32 stacks of at most 64 pages; the area is not checked against the other areas of the program (the main stack, the heap, the image). The kernel's own stacks are all of one or two sizes, so the list of settled stacks is searched linearly. No swapping, no reclaim under memory pressure: the "memory reclaim" of the chapter's title is *giving back what the kernel itself took*, not taking back from somebody who holds it.

## Run it
```sh
cd course/35-memory-reclaim
make run
```
In the kernel's shell: `run /bin/stackcycle`, `run /bin/stackguard`, `run /bin/brkrace`, with `mem` before and after.

## Experiments
1. Take the `shootdown` out of `settle` (counter-check B) and run `KERNEL_SMP=1 cargo test` – does anything go red? Then `KERNEL_SMP=4`. What does that say about a bug that "works on my machine"?
2. In `tlb.rs`, change `FLUSH_ALL_FROM` to 0 (every shootdown reloads CR3). Do the tests still pass? What does the first test of the module say now about *which* CPU keeps a stale translation?
3. Make a thread run off a stack that has another, mapped stack right below it (two `stack_alloc`s, the runaway on the upper): what *observable* difference does the guard page make, given that the program is killed either way? (Hint: what can the kernel's own view – `open` at the edge – tell you that the page fault cannot?)
4. Make `stack_free` free the stack and `stack_alloc` hand it out again at once, without the state `Freeing`. Can two threads end up with the same stack? Write the test.
5. Make `release` take the page table lock *around* the shootdown. What does `shootdowns_from_several_threads_at_the_same_time_all_finish` do?
6. The ceiling of 32 pages: measure the time of `release` for 10, 32 and 100 pages (the timer ticks of chapter 6 are too coarse – think about what to use instead).

## Next
The kernel gives back what it took, in the right order. What it has not done is look at *itself* the way an attacker or a bad disk would: **chapter 36** turns the chapters' counter-checks into a method – faults put in on purpose (an allocation that fails, a timeout, a broken packet), a script that breaks one line at a time and counts what goes red, and an evaluation of what *all* the counter-checks of the course showed – including the ones where nothing went red.
