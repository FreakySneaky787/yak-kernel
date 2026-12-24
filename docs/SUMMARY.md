# Summary

[Welcome](index.md)

# The course

- [Build a kernel, chapter by chapter](course/README.md)
  - [1 – Booting with Limine](course/01-boot.md)
  - [2 – Testing without an operating system](course/02-tests.md)
  - [3 – Text on the screen](course/03-console.md)
  - [4 – GDT and TSS](course/04-gdt.md)
  - [5 – Interrupts and exceptions](course/05-interrupts.md)
  - [6 – Hardware interrupts and the timer](course/06-timer.md)
  - [7 – The keyboard](course/07-keyboard.md)
  - [8 – Physical memory](course/08-frames.md)
  - [9 – Paging](course/09-paging.md)
  - [10 – The heap](course/10-heap.md)
  - [11 – A first shell](course/11-shell.md)
  - [12 – ACPI and the APIC](course/12-apic.md)
  - [13 – Threads and a scheduler](course/13-threads.md)
  - [14 – The other CPUs](course/14-smp.md)
  - [15 – One scheduler for all CPUs](course/15-scheduler.md)
  - [16 – PCI and a SATA disk](course/16-ahci.md)
  - [17 – Reading FAT32](course/17-fat32.md)
  - [18 – Writing FAT32](course/18-fat32-write.md)
  - [19 – A block cache, and the disk's interrupt](course/19-disk-irq.md)
  - [20 – Ring 3 and the first system call](course/20-ring3.md)
  - [21 – Address spaces and ELF files](course/21-elf.md)
  - [22 – Files for programs](course/22-files.md)
  - [23 – A heap for programs: brk and demand paging](course/23-demand-paging.md)
  - [24 – Floating point and SSE state](course/24-fpu.md)
  - [25 – Processes](course/25-processes.md)
  - [26 – The shell as a program](course/26-shell.md)
  - [27 – Pipes](course/27-pipes.md)
  - [28 – Signals](course/28-signals.md)
  - [29 – Threads and futexes](course/29-threads.md)
  - [30 – The network: e1000, Ethernet, ARP, IPv4 and ping](course/30-network.md)
  - [31 – UDP and sockets](course/31-sockets.md)
  - [32 – TCP](course/32-tcp.md)
  - [33 – DHCP, DNS and HTTP](course/33-dhcp-dns-http.md)
  - [34 – SMEP, SMAP and XSAVE](course/34-smep-smap-xsave.md)
  - [35 – Giving memory back](course/35-memory-reclaim.md)
  - [36 – Testing how a kernel fails](course/36-failure.md)
- [Exercises](exercises.md)
- [Diagrams](diagrams.md)
- [Glossary](glossary.md)

# Understand the kernel

- [Walkthroughs](walkthrough/README.md)
  - [01 – From power-on to /bin/sh](walkthrough/01-boot.md)
  - [02 – A key press reaches a program](walkthrough/02-keypress.md)
  - [03 – cat /README.txt | wc](walkthrough/03-pipeline.md)
  - [04 – A page fault in a program](walkthrough/04-page-fault.md)
- [Experiments](EXPERIMENTS.md)
- [Extending YAK](HACKING.md)

# Reference

- [Learning notes](LEARN.md)
- [Design decisions](DESIGN.md)
- [Bug log](BUGS.md)

# The project

- [Goals](GOALS.md)
- [Roadmap](ROADMAP.md)
- [Progress](PROGRESS.md)
- [Making a release](RELEASING.md)
