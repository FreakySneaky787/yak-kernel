# Chapter 34: looks at the *upper halves* of ymm0-ymm15 the moment it starts, before it has written one, and counts the registers whose upper
# half is not zero. Exit code = that number. A new program must start with clean registers: what an earlier program left in the upper halves
# is its own business - and a way into its data, if the kernel does not keep them apart (the lower halves are the business of chapter 24).
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        xor     ebx, ebx
        .macro  peek n
        vmovdqu [rip + buffer], ymm\n
        mov     rax, [rip + buffer + 16]
        or      rax, [rip + buffer + 24]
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
        .balign 32
buffer:
        .skip   32
