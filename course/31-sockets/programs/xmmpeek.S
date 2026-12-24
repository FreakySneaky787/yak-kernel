# Chapter 24: looks at xmm0-xmm15 the moment it starts, before it has written one, and counts the registers that are
# not zero. Exit code = that number. A new program must start with clean registers: what an earlier program left in
# them is its own business - and a way into its data, if the kernel does not keep the registers apart.
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        xor     ebx, ebx
        .macro  peek n
        movdqu  [rip + buffer], xmm\n
        mov     rax, [rip + buffer]
        or      rax, [rip + buffer + 8]
        jz      1f
        inc     ebx
1:
        .endm
        .irp    n, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15
        peek    \n
        .endr
        mov     edi, ebx
        mov     eax, 2
        int     0x80
        ud2

        .bss
buffer:
        .skip   16
