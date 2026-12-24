# Chapter 24: floating point in ring 3 - 1.5 * 4.0 + 2.25, compared with 8.25 (all three are exact in binary).
# `movsd`, `mulsd`, `addsd` and `ucomisd` are SSE2 instructions on the `xmm` registers. Without the kernel's `fpu::init`
# the first of them is an invalid opcode (CR4.OSFXSR is off); without a state of its own per thread, any other program
# could change xmm0 under this one's feet. Exit code 0 if the result is 8.25, 1 if not.
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        movsd   xmm0, [rip + one_and_a_half]
        mulsd   xmm0, [rip + four]
        addsd   xmm0, [rip + two_and_a_quarter]
        ucomisd xmm0, [rip + wanted]
        jne     failed
        jp      failed                  # unordered: a NaN
        mov     eax, 1                  # write(1, message, length)
        mov     edi, 1
        lea     rsi, [rip + message]
        mov     edx, offset length
        int     0x80
        xor     edi, edi
        jmp     leave
failed:
        mov     edi, 1
leave:
        mov     eax, 2
        int     0x80
        ud2

        .section .rodata
        .balign 8
one_and_a_half:
        .double 1.5
four:
        .double 4.0
two_and_a_quarter:
        .double 2.25
wanted:
        .double 8.25
message:
        .ascii  "float: 1.5 * 4.0 + 2.25 = 8.25\n"
        .set    length, . - message
