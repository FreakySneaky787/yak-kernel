# YAK – Yet Another Kernel

YAK is a small x86-64 operating system written from scratch in Rust, for **learning how a kernel works** by
reading, running, testing and changing one. It runs in QEMU (BIOS and UEFI).

![YAK shell running in QEMU: uname, cpu, netinfo, ps and df](images/shell.png)

## Where to start
1. **Get it running** – the [quick start in the README](../README.md#quick-start): host packages, `make run`,
   `make check`.
2. **Follow one thing through the kernel** – the [walkthroughs](walkthrough/README.md) trace a boot, a key press, a
   pipeline and a page fault through the code, with links to every function involved.
3. **Change something and watch what happens** – the [experiments](EXPERIMENTS.md), each with a measured result.
4. **Build on it** – [adding a syscall, a program, a test](HACKING.md).

The [learning notes](LEARN.md) explain every subsystem in the order it was built; the [design notes](DESIGN.md) give
the reasons behind each decision, and the [bug log](BUGS.md) tells what went wrong and how it was found.

## The course
YAK is a [course](course/README.md) in which you **rebuild the kernel chapter by chapter**: 36 chapters from a kernel
that prints one line to the serial port to one with address spaces, programs in ring 3, pipes, signals, threads and a
network stack up to TCP, DHCP, DNS and HTTP. Every chapter is a runnable, tested state of its own, comes with
[exercises](exercises.md) (37, each checked by a script) and ends with a look at how it can go wrong. Release
[2.0.0](https://github.com/FreakySneaky787/yak-kernel/releases/tag/v2.0.0) is the first one with all 36 chapters;
what is missing, and what nobody has tried yet, is listed under "Known limitations" in the
[progress log](PROGRESS.md). The plan and its history are in the [roadmap](ROADMAP.md).

## About
YAK is free software under the GNU General Public License v3 or later
([LICENSE](../LICENSE)), developed by FreakySneaky787 together with an AI assistant. Source code and issues:
[github.com/FreakySneaky787/yak-kernel](https://github.com/FreakySneaky787/yak-kernel).
