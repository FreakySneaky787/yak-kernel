# Chapter 34: the same as fputest, for the 256-bit registers of AVX: fills ymm0-ymm15 - *all 32 bytes of each*, so also the upper halves,
# which FXSAVE does not keep - with values of its own (they depend on the time stamp counter, so two copies running at once have different ones)
# and then checks, over and over, that they are still there. The timer takes the CPU away from it many times meanwhile: whatever another
# program does to the registers must not show. Exit code: 0 all well, 1 a ymm register changed (2 would be the MXCSR, not looked at here).
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        rdtsc                           # a number that differs between copies
        mov     r12d, eax
        and     r12d, 0xFF
        # expected[n] = 32 bytes: byte i of register n is (salt + 32 * n + i) - the upper half differs from the lower one
        xor     ecx, ecx                # the byte index 0..511
make:
        lea     eax, [r12 + rcx]
        lea     rsi, [rip + expected]
        mov     [rsi + rcx], al
        inc     ecx
        cmp     ecx, 512
        jb      make
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        vmovdqu ymm\n, [rip + expected + 32 * \n]
        .endr
        mov     ebx, 400000             # rounds
again:
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        vmovdqu [rip + buffer], ymm\n
        mov     rax, [rip + buffer]
        cmp     rax, [rip + expected + 32 * \n]
        jne     bad
        mov     rax, [rip + buffer + 8]
        cmp     rax, [rip + expected + 32 * \n + 8]
        jne     bad
        mov     rax, [rip + buffer + 16]
        cmp     rax, [rip + expected + 32 * \n + 16]
        jne     bad
        mov     rax, [rip + buffer + 24]
        cmp     rax, [rip + expected + 32 * \n + 24]
        jne     bad
        .endr
        dec     ebx
        jnz     again
        xor     edi, edi
        jmp     leave
bad:
        mov     edi, 1
leave:
        mov     eax, 2
        int     0x80
        ud2

        .bss
        .balign 32
expected:
        .skip   512
buffer:
        .skip   32
