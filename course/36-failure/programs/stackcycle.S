# Chapter 35: asks for a stack of 4 pages, looks at it, gives it back - 300 times. Every time the kernel must hand out *the same addresses*
# (a stack that was given back is used again), and the memory must be *zeroed* (nothing of what the program wrote there in the last round
# may be found: fresh frames). Then the error cases: a stack freed twice, an address that is no stack, a stack of 0 pages and one of 65.
# Exit codes: 0 all well; 9/10 the stack's highest/lowest byte is not the program's; 11 the guard page is; 12 the byte above the stack is;
#             1 stack_alloc failed; 2 the memory was not zero; 3 stack_free failed; 4 another address than the first;
#             5 a second free was not refused (-22); 6 a free of a wrong address was not refused; 7 0 pages was not refused; 8 65 pages was not.
        .intel_syntax noprefix
        .text
        .globl  _start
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
