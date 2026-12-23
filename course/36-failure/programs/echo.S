# Chapter 25: a program with arguments. The kernel starts it with RDI = the address of its arguments (a string on its
# stack) and RSI = their length. It writes them to the console and exits with their length (low 8 bits).
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        mov     rbx, rdi                # the system calls need rdi and rsi themselves
        mov     r12, rsi
        mov     eax, 1                  # write(1, arguments, length)
        mov     edi, 1
        mov     rsi, rbx
        mov     rdx, r12
        int     0x80
        mov     rdi, r12                # exit(length)
        mov     eax, 2
        int     0x80
        ud2
