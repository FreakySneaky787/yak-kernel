#!/usr/bin/env bash
# Cargo runner (see kernel/.cargo/config.toml): packs the kernel ELF together with Limine into a bootable ISO
# and starts QEMU. Three modes:
#   run    `cargo run`: QEMU window, serial port on this terminal
#   test   `cargo test`: headless; the test kernel ends QEMU through the isa-debug-exit device,
#          whose exit status says whether all tests passed
#   check  KERNEL_MODE=check: headless; passes when the serial output contains every line of expected.txt
#          (or of the file named by EXPECTED)
# KERNEL_SMP (optional): how many CPUs QEMU gets, 4 if not set (from chapter 14 on)
# KERNEL_CPU (optional): the CPU model, `qemu64,+smep,+smap,+xsave,+xsaveopt,+avx` if not set (chapter 34: QEMU's qemu64 has none of these features)
# From chapter 16 on, QEMU gets a SATA disk too: build/disk.img, made fresh by mkdisk.sh for every start (a
#   FAT32 volume since chapter 17)
# KERNEL_CMDLINE (optional) becomes the kernel's command line, e.g. KERNEL_CMDLINE=fault=page
# KEYS (optional, check mode): keys to type once the serial output contains the line KEYS_AFTER - QEMU `sendkey`
#   names, separated by spaces, e.g. KEYS="shift-h i ret"
set -euo pipefail

ELF="$(realpath "$1")"
cd "$(dirname "$0")" # the chapter folder: limine.conf, expected.txt and build/ are here
LIMINE="${LIMINE_DIR:-vendor/limine}"

# `cargo test` builds the test kernel as kernel-<16 hex digits>, `cargo run` the normal one as kernel
if [[ -z "${KERNEL_MODE:-}" ]]; then
    if [[ "$(basename "$ELF")" =~ -[0-9a-f]{16}$ ]]; then KERNEL_MODE=test; else KERNEL_MODE=run; fi
fi

ISO_ROOT=build/iso_root
ISO=build/kernel.iso
rm -rf "$ISO_ROOT"
mkdir -p "$ISO_ROOT/boot/limine" "$ISO_ROOT/EFI/BOOT"
cp "$ELF" "$ISO_ROOT/boot/kernel"
cp limine.conf "$ISO_ROOT/boot/limine/"
if [[ -n "${KERNEL_CMDLINE:-}" ]]; then
    echo "    cmdline: $KERNEL_CMDLINE" >> "$ISO_ROOT/boot/limine/limine.conf"
fi
cp "$LIMINE"/limine-bios.sys "$LIMINE"/limine-bios-cd.bin "$LIMINE"/limine-uefi-cd.bin "$ISO_ROOT/boot/limine/"
cp "$LIMINE/BOOTX64.EFI" "$ISO_ROOT/EFI/BOOT/"

# One ISO that boots with BIOS (El Torito) and UEFI
xorriso -as mkisofs -R -r -J \
    -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table \
    -hfsplus -apm-block-size 2048 \
    --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image \
    --protective-msdos-label \
    "$ISO_ROOT" -o "$ISO" 2>/dev/null

# The test disk: a FAT32 volume with known files (mkdisk.sh, from chapter 17 on). Made fresh, so a run never sees
# what an earlier one did to it.
./mkdisk.sh build/disk.img

# The files QEMU's built-in TFTP server hands out (chapter 31): hello.txt (one line) and numbers.txt (the numbers 1 to 300, one per line:
#   1092 bytes, so three blocks of TFTP)
mkdir -p build/tftp
printf 'Hello from the TFTP server!\n' > build/tftp/hello.txt
seq 1 300 > build/tftp/numbers.txt

# -netdev user + -device e1000 (chapter 30): a network card, behind QEMU's own user-mode network - the guest is 10.0.2.15, the
#   gateway 10.0.2.2 is QEMU, and no root rights or setup on the host are needed
# guestfwd=tcp:10.0.2.100:7-cmd:cat (chapter 32): a connection from the guest to 10.0.2.100 port 7 makes QEMU start the host command `cat`
#   and join its input and output to the connection: a real TCP server that sends back what it gets (an echo server), with no port on the
#   host and no setup. When the guest closes its end, `cat` sees the end of its input and ends - the guest sees the end of the stream.
# two more of these (chapter 33): 10.0.2.101 port 80 is `sh servers/httpd.sh` (a web server: the request on standard input, the response on
#   standard output) and 10.0.2.102 port 53 is `python3 servers/dnsd.py` (a name server that speaks DNS over TCP). The tests of HTTP and DNS talk
#   to *them*, through the real card, the real TCP of chapter 32 and QEMU's real handshake. `python3` and `sh` must be on the host
#   (`make docs-check` needs python3 anyway).
# isa-debug-exit: a write of value v to port 0xF4 ends QEMU with exit status (v << 1) | 1
# -cpu qemu64: from chapter 12 on with a local APIC again - chapters 6 to 11 turned it off (-apic), so that the
#   PIC's interrupts reached the CPU (bug #25)
#   +smep,+smap,+xsave,+xsaveopt,+avx (chapter 34; +xsaveopt because QEMU 8.2.2 hangs at the first write of CR4.OSXSAVE with +xsave alone - found by experiment, cause not looked into): the CPU offers what the kernel now switches on - the page-protection bits SMEP and SMAP, and the XSAVE
#   area with the upper halves of the ymm registers; the kernel says what it found and works without them too
QEMU=(qemu-system-x86_64 -M q35 -cpu "${KERNEL_CPU:-qemu64,+smep,+smap,+xsave,+xsaveopt,+avx}" -smp "${KERNEL_SMP:-4}" -m 128M -cdrom "$ISO" -boot d -no-reboot
      -device isa-debug-exit,iobase=0xf4,iosize=0x04
      -drive file=build/disk.img,format=raw,if=none,id=disk -device ide-hd,drive=disk,bus=ide.0
      -netdev "user,id=net0,tftp=build/tftp,guestfwd=tcp:10.0.2.100:7-cmd:cat,guestfwd=tcp:10.0.2.101:80-cmd:sh servers/httpd.sh,guestfwd=tcp:10.0.2.102:53-cmd:python3 servers/dnsd.py" -device e1000,netdev=net0)
# 180 seconds since chapter 36 (90 since chapter 32, 30 before): the tests of TCP wait for connections to end (a second of TIME-WAIT each), and since chapter 36
# the tests go through every failure point and every damaged byte; the run takes about 90 (measured, see the page) - a test that hangs is still found, after 3 minutes
TIMEOUT="${KERNEL_TEST_TIMEOUT:-180}"

case "$KERNEL_MODE" in
run)
    exec "${QEMU[@]}" -serial stdio
    ;;
test)
    set +e
    timeout --foreground "$TIMEOUT" "${QEMU[@]}" -display none -serial stdio
    code=$?
    set -e
    case $code in
        33)  echo "[test] PASS"; exit 0 ;;  # 0x10: all tests passed
        124) echo "[test] FAIL: timeout after ${TIMEOUT}s - a test hangs?"; exit 1 ;;
        *)   echo "[test] FAIL: QEMU exit status $code"; exit 1 ;;  # 35 = 0x11: a test failed
    esac
    ;;
check)
    # the normal kernel halts when it is done, so we watch its output and stop QEMU ourselves
    LOG=build/serial.log
    EXPECTED="${EXPECTED:-expected.txt}"
    # QEMU's monitor reads its commands from a FIFO, so this script can type on the emulated keyboard;
    # <> opens it for reading and writing at once, which does not wait for a reader on the other side
    rm -f build/monitor.fifo
    mkfifo build/monitor.fifo
    exec 3<>build/monitor.fifo
    # QEMU's own messages, e.g. "terminating on signal 15" when we stop it, go to build/qemu.log
    "${QEMU[@]}" -display none -serial "file:$LOG" -monitor stdio <&3 >build/monitor.log 2>build/qemu.log &
    QEMU_PID=$!
    trap 'kill $QEMU_PID 2>/dev/null || true' EXIT
    all_lines_seen() {
        while IFS= read -r line; do
            grep -qF -- "$line" "$LOG" 2>/dev/null || return 1
        done < "$EXPECTED"
    }
    qemu_running() { kill -0 "$QEMU_PID" 2>/dev/null; }
    type_keys() {
        for key in $KEYS; do
            echo "sendkey $key" >&3
            sleep 0.2 # sendkey holds a key down for 100 ms
        done
    }
    keys_typed=no
    for _ in $(seq 1 "$TIMEOUT"); do
        sleep 1
        if [[ -n "${KEYS:-}" && $keys_typed == no ]] && grep -qF -- "$KEYS_AFTER" "$LOG" 2>/dev/null; then
            type_keys
            keys_typed=yes
        fi
        if all_lines_seen || ! qemu_running; then break; fi
    done
    if all_lines_seen; then
        echo "[check] PASS - the serial output contains every line of $EXPECTED"
        exit 0
    fi
    # with -no-reboot, QEMU ends by itself when the machine resets - after a triple fault
    qemu_running || echo "[check] QEMU ended by itself: the machine reset (a triple fault?)"
    echo "[check] FAIL - expected every line of $EXPECTED:"
    cat "$EXPECTED"
    echo "[check] the kernel printed (build/serial.log):"
    cat "$LOG"
    [[ -z "${KEYS:-}" || $keys_typed == yes ]] || echo "[check] the keys were not typed: no line \"$KEYS_AFTER\" came"
    if [[ -s build/qemu.log ]]; then echo "QEMU said (build/qemu.log):"; cat build/qemu.log; fi
    exit 1
    ;;
esac
