# Chapter 35: asks the kernel for a stack of 4 pages (stack_alloc: the kernel leaves a page *below* it unmapped), starts a thread on it - and the
# thread pushes without end. After 2048 pushes (4 pages of 8 bytes) the next one touches the guard page: a page fault, and the kernel ends the
# whole program (chapter 29). The main thread waits for the thread; if it ever gets an answer, something is wrong: exit code 5.
# Exit codes: 1 stack_alloc or thread_create failed, 5 the thread ended by itself.
        .intel_syntax noprefix
        .text
        .globl  _start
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
runaway:
        xor     eax, eax
again:
        push    rax
        jmp     again
