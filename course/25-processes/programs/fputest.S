# Chapter 24: fills xmm0-xmm15 and the MXCSR rounding mode with values of its own - they depend on the time stamp
# counter, so two copies running at once have different ones - and then checks, over and over, that they are still there.
# The timer takes the CPU away from it many times meanwhile: whatever another thread (another copy of this program,
# say) does to the registers must not show. Exit code: 0 all well, 1 an xmm register changed, 2 the MXCSR changed.
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        rdtsc                           # a number that differs between copies
        mov     r12d, eax
        and     r12d, 0xFF
        # expected[n] = 16 copies of the byte (salt + n)
        xor     ecx, ecx
make:
        lea     eax, [r12 + rcx]
        mov     ah, al
        mov     edx, eax
        shl     eax, 16
        or      eax, edx                # four copies of the byte
        mov     edx, ecx
        shl     edx, 4
        lea     rsi, [rip + expected]
        add     rsi, rdx
        mov     [rsi], eax
        mov     [rsi + 4], eax
        mov     [rsi + 8], eax
        mov     [rsi + 12], eax
        inc     ecx
        cmp     ecx, 16
        jb      make
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        movdqu  xmm\n, [rip + expected + 16 * \n]
        .endr
        mov     eax, r12d               # the rounding mode (bits 13-14 of MXCSR): salt mod 4
        and     eax, 3
        shl     eax, 13
        or      eax, 0x1F80
        mov     [rip + mxcsr_wanted], eax
        ldmxcsr [rip + mxcsr_wanted]
        mov     ebx, 400000             # rounds
again:
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        movdqu  [rip + buffer], xmm\n
        mov     rax, [rip + buffer]
        cmp     rax, [rip + expected + 16 * \n]
        jne     bad_xmm
        mov     rax, [rip + buffer + 8]
        cmp     rax, [rip + expected + 16 * \n + 8]
        jne     bad_xmm
        .endr
        stmxcsr [rip + mxcsr_now]
        mov     eax, [rip + mxcsr_now]
        cmp     eax, [rip + mxcsr_wanted]
        jne     bad_mxcsr
        dec     ebx
        jnz     again
        xor     edi, edi
        jmp     leave
bad_xmm:
        mov     edi, 1
        jmp     leave
bad_mxcsr:
        mov     edi, 2
leave:
        mov     eax, 2
        int     0x80
        ud2

        .bss
        .balign 16
expected:
        .skip   256
buffer:
        .skip   16
mxcsr_wanted:
        .skip   4
mxcsr_now:
        .skip   4
