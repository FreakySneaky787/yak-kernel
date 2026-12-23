# Chapter 35: a thread reads a page of the heap over and over (so the CPU it runs on has the translation in its TLB); the main thread moves the
# break below that page - the kernel takes the page out of the tables. The reader's next read must be a page fault, and the kernel ends the
# program. If the other CPU still had the old translation, the reader would go on reading a frame that has been given back: the program would
# never end (the main thread waits for the reader for ever). Exit code 5: the reader came back; 1: a call failed.
        .intel_syntax noprefix
        .text
        .globl  _start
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
reader:
        mov     qword ptr [rdi + 8], 1
spin:
        mov     rax, [rdi]
        jmp     spin
