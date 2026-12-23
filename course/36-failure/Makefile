# Chapter 36 - testing how a kernel fails: faults put in on purpose, damaged messages, a lossy wire, and the mutation script.
#   make mutate  break one line at a time (mutations.json) and see which tests notice: python3 mutate.py mutations.json (4 to 90 s per mutation; the 18 of the list about 10 minutes)
#   KERNEL_SMP=1 make test (or 2, ...) runs it with another number of CPUs; 4 if not set
#   make programs  build the user programs (programs/*.S) with `as` and `ld` into build/programs/; mkdisk.sh puts
#               them into /bin of the test disk
#   make user   build the programs written in Rust (user/src/bin/*.rs, chapters 26 to 33: the shell, upper, wc, count, spin, stubborn, killer, threads, udp, tcp, dns, http) with cargo into
#               build/user/bin/; mkdisk.sh puts them into /bin too
#   make run    build the programs and the kernel and boot it in a QEMU window (serial output in this terminal), with
#               a 64 MiB FAT32 test disk (build/disk.img, made by mkdisk.sh with mkfs.fat and mtools);
#               KERNEL_CMDLINE=fault=page make run (or fault=stack, fault=overflow, fault=heap, fault=smap, fault=smep) crashes it on purpose
#   make test   run the unit tests inside the kernel (`cargo test`) and check the disk they wrote with fsck.fat
#               and mtools (check-disk.sh), then boot the normal kernel, type forty-seven commands into its shell,
#               check their output and the disk again - and boot it twice more with a fault on purpose,
#               which the handlers must report, once more with a real stack overflow into a guard page, and once
#               more asking the heap for more than it may map, and twice more (chapter 34): the kernel reads a byte of a
#               user page without opening the door (fault=smap) and calls code in a user page (fault=smep)
LIMINE_DIR ?= $(CURDIR)/vendor/limine
LIMINE_BRANCH := v11.x-binary
KERNEL := kernel/target/x86_64-unknown-none/debug/kernel
export LIMINE_DIR
# what the check types (QEMU key names = US key positions), one command per line:
#   echo Hi  YAK!    with Shift and Caps Lock - two spaces, but echo prints one
#   echo shelx<-l    a typo erased with Backspace
#   nope             no such command
#   mem
#   threads
#   netinfo          the card: MAC, link, address, frames
#   ping 10.0.2.2    four echo requests to QEMU's gateway
#   write hi.txt hello disk
#   append hi.txt and more
#   cat hi.txt
#   run /bin/hello   a program from the disk, in ring 3
#   run /bin/copy    a program that copies /hello.txt to /copy.txt
#   run /bin/heap    a program with a heap of 32 MiB of which it touches three pages
#   run /bin/float   a program that calculates with f64 in ring 3
#   run /bin/ymmpeek a program that counts the 256-bit registers whose upper half is not zero at its start (chapter 34): 0
#   run /bin/ymmtest a program that fills the 256-bit registers of AVX and checks them 400 000 times while others run (chapter 34)
#   run /bin/stackcycle  asks for a stack with a guard page 300 times and gives it back (chapter 35): 0
#   run /bin/stackguard  a thread runs off the end of its stack and the guard page ends the program (chapter 35): Killed("page fault")
#   run /bin/brkrace    a thread reads a heap page while the main thread moves the break below it (chapter 35): Killed("page fault")
#   run /bin/echo hello world   a program with arguments: it prints them and exits with their length, 11
#   run /bin/sh      the shell as a program (chapter 26), and in it:
#   echo hi          a program of /bin with an argument: it exits with the length, 2, which the shell reports
#   cli              a program the CPU stops: a general protection fault
#   nope             no such program
#   count 1000 | wc  a pipe: `count` writes 1000 lines, more than a pipe holds, `wc` counts them: 1000 1000 3893
#   echo hi | upper  the assembler program `echo` into the Rust program `upper`: HI, and echo's exit code 2
#   count 5 > /nums.txt, wc < /nums.txt, count 2 >> /nums.txt, wc < /nums.txt   redirection into and out of a file
#   killer           starts `spin`, sends it SIGTERM (and, to be sure, SIGKILL) and says how it ended: by signal 15
#   killer stubborn  a program that ignores SIGTERM: SIGKILL ends it - signal 9
#   spin             a loop that never ends; the three `shift` keys give the shell time to start it, then Ctrl+C ends it
#   threads          four threads count to 400000 under a mutex (a futex underneath)
#   threads futex    one thread sleeps on a word, another changes it and wakes it
#   udp              two sockets of one program talk over 127.0.0.1
#   udp tftp hello.txt   a file from QEMU's TFTP server: a datagram out through the card, the answer back
#   tcp              a server and a client in one program: 100000 bytes over 127.0.0.1 and back in capitals
#   tcp echo         the client side of a real connection through the card: 20000 bytes to the host command `cat` behind QEMU, and back
#   dns config       what DHCP told the kernel: address, mask, gateway, name server (netconfig, system call 33)
#   dns local        a name server and a client in one program over 127.0.0.1: an alias, upper case, no such name, no such type, a wrong id, no answer
#   dns www.yak.test tcp 10.0.2.102   a real name server behind QEMU (servers/dnsd.py, DNS over TCP): an alias, followed to its address
#   http 10.0.2.101 /   a real web server behind QEMU (servers/httpd.sh): GET, the status, the body
#   http yak.test /host dns-tcp 10.0.2.102   the same, with the name looked up first; the page shows the Host header the client sent
#   exit             ends the shell; then the kernel's shell: `sleep 1500` and `sockets` - with the thread of the network all connections of the
#                    programs above (each waits a second in TIME-WAIT) are gone: 0 UDP, 0 TCP
TYPED := e c h o spc shift-h i spc spc caps_lock y a k caps_lock shift-1 ret \
	e c h o spc s h e l x backspace l ret \
	n o p e ret \
	m e m ret \
	t h r e a d s ret \
	n e t i n f o ret \
	p i n g spc 1 0 dot 0 dot 2 dot 2 ret \
	w r i t e spc h i dot t x t spc h e l l o spc d i s k ret \
	a p p e n d spc h i dot t x t spc a n d spc m o r e ret \
	c a t spc h i dot t x t ret \
	r u n spc slash b i n slash h e l l o ret \
	r u n spc slash b i n slash c o p y ret \
	r u n spc slash b i n slash h e a p ret \
	r u n spc slash b i n slash f l o a t ret \
	r u n spc slash b i n slash y m m p e e k ret \
	r u n spc slash b i n slash y m m t e s t ret \
	r u n spc slash b i n slash s t a c k c y c l e ret \
	r u n spc slash b i n slash s t a c k g u a r d ret \
	r u n spc slash b i n slash b r k r a c e ret \
	r u n spc slash b i n slash e c h o spc h e l l o spc w o r l d ret \
	r u n spc slash b i n slash s h ret \
	e c h o spc h i ret \
	c l i ret \
	n o p e ret \
	c o u n t spc 1 0 0 0 spc shift-backslash spc w c ret \
	e c h o spc h i spc shift-backslash spc u p p e r ret \
	c o u n t spc 5 spc shift-dot spc slash n u m s dot t x t ret \
	w c spc shift-comma spc slash n u m s dot t x t ret \
	c o u n t spc 2 spc shift-dot shift-dot spc slash n u m s dot t x t ret \
	w c spc shift-comma spc slash n u m s dot t x t ret \
	k i l l e r ret \
	k i l l e r spc s t u b b o r n ret \
	s p i n ret shift shift shift ctrl-c \
	t h r e a d s ret \
	t h r e a d s spc f u t e x ret \
	u d p ret \
	u d p spc t f t p spc h e l l o dot t x t ret \
	t c p ret \
	t c p spc e c h o ret \
	d n s spc c o n f i g ret \
	d n s spc l o c a l ret \
	d n s spc w w w dot y a k dot t e s t spc t c p spc 1 0 dot 0 dot 2 dot 1 0 2 ret \
	h t t p spc 1 0 dot 0 dot 2 dot 1 0 1 spc slash ret \
	h t t p spc y a k dot t e s t spc slash h o s t spc d n s minus t c p spc 1 0 dot 0 dot 2 dot 1 0 2 ret \
	e x i t ret \
	s l e e p spc 1 5 0 0 ret \
	s o c k e t s ret

# The user programs (chapter 21): each programs/NAME.S becomes the ELF file build/programs/NAME. `as` assembles,
# `ld` links with user.ld (code at 0x400000, data at 0x401000); max-page-size keeps the segments one page apart.
PROGRAMS := $(patsubst programs/%.S,build/programs/%,$(wildcard programs/*.S))

# The programs in Rust (chapter 26): every user/src/bin/NAME.rs becomes build/user/bin/NAME. cargo decides what needs
# building, so the target always runs it.
USER_BINS := $(notdir $(basename $(wildcard user/src/bin/*.rs)))

.PHONY: run test clean programs user mutate

programs: $(PROGRAMS)

user:
	cd user && cargo build --release
	mkdir -p build/user/bin
	for name in $(USER_BINS); do cp user/target/x86_64-yak-user/release/$$name build/user/bin/$$name; done

build/programs/%: programs/%.S programs/user.ld
	mkdir -p build/programs build/objects
	as -o build/objects/$*.o $<
	ld -z max-page-size=0x1000 -T programs/user.ld -o $@ build/objects/$*.o

run: $(LIMINE_DIR)/limine-bios-cd.bin programs user
	cd kernel && cargo run

test: $(LIMINE_DIR)/limine-bios-cd.bin programs user
	cd kernel && cargo test
	./check-disk.sh tests
	cd kernel && cargo build
	KERNEL_MODE=check KEYS_AFTER="Shell: type help" KEYS="$(TYPED)" ./run-qemu.sh $(KERNEL)
	./check-disk.sh shell
	KERNEL_MODE=check KERNEL_CMDLINE=fault=page EXPECTED=expected-page-fault.txt ./run-qemu.sh $(KERNEL)
	KERNEL_MODE=check KERNEL_CMDLINE=fault=stack EXPECTED=expected-double-fault.txt ./run-qemu.sh $(KERNEL)
	KERNEL_MODE=check KERNEL_CMDLINE=fault=overflow EXPECTED=expected-overflow.txt ./run-qemu.sh $(KERNEL)
	KERNEL_MODE=check KERNEL_CMDLINE=fault=heap EXPECTED=expected-heap.txt ./run-qemu.sh $(KERNEL)
	KERNEL_MODE=check KERNEL_CMDLINE=fault=smap EXPECTED=expected-smap.txt ./run-qemu.sh $(KERNEL)
	KERNEL_MODE=check KERNEL_CMDLINE=fault=smep EXPECTED=expected-smep.txt ./run-qemu.sh $(KERNEL)

mutate:
	python3 mutate.py mutations.json

# The Limine bootloader is downloaded, not part of our code
$(LIMINE_DIR)/limine-bios-cd.bin:
	git clone --depth=1 --branch=$(LIMINE_BRANCH) https://github.com/limine-bootloader/limine.git $(LIMINE_DIR)

clean:
	rm -rf build kernel/target user/target
