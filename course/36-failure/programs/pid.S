# Chapter 25: exits with the low 8 bits of its own process number - system call 10, getpid.
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        mov     eax, 10                 # getpid
        int     0x80
        mov     edi, eax                # exit(pid & 0xFF): exit keeps the low 8 bits
        mov     eax, 2
        int     0x80
        ud2
