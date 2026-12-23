# Chapter 25: a program that starts two programs and waits for both.
# New system calls: 8 spawn(path, path_length, arguments, arguments_length) -> the child's pid;
# 9 wait(pid) -> how the child ended: its exit code (0-255), or 0x100 + the number of the exception that stopped it;
# a negative number is an error.
# First child: /bin/echo with the arguments "child says hi\n" - it prints them and exits with their length, 14.
# Second child: /bin/cli, which executes `cli` and is stopped by the CPU: a general protection fault, 0x100 + 13 = 0x10D.
# The parent is not hurt by that. Exit code: 0 all as expected, 1 the first child, 2 the second one.
        .intel_syntax noprefix
        .text
        .globl  _start
_start:
        mov     eax, 8                  # spawn("/bin/echo", "child says hi\n")
        lea     rdi, [rip + echo]
        mov     esi, offset echo_length
        lea     rdx, [rip + words]
        mov     r10d, offset words_length
        int     0x80
        test    rax, rax
        js      first_failed
        mov     rdi, rax                # wait(pid)
        mov     eax, 9
        int     0x80
        cmp     rax, 14
        jne     first_failed
        mov     eax, 8                  # spawn("/bin/cli", no arguments)
        lea     rdi, [rip + cli]
        mov     esi, offset cli_length
        xor     edx, edx
        xor     r10d, r10d
        int     0x80
        test    rax, rax
        js      second_failed
        mov     rdi, rax
        mov     eax, 9
        int     0x80
        cmp     rax, 0x10D
        jne     second_failed
        mov     eax, 1                  # write(1, message, length)
        mov     edi, 1
        lea     rsi, [rip + message]
        mov     edx, offset message_length
        int     0x80
        xor     edi, edi
        jmp     leave
first_failed:
        mov     edi, 1
        jmp     leave
second_failed:
        mov     edi, 2
leave:
        mov     eax, 2
        int     0x80
        ud2

        .section .rodata
echo:
        .ascii  "/bin/echo"
        .set    echo_length, . - echo
cli:
        .ascii  "/bin/cli"
        .set    cli_length, . - cli
words:
        .ascii  "child says hi\n"
        .set    words_length, . - words
message:
        .ascii  "parent: both children ended as expected\n"
        .set    message_length, . - message
