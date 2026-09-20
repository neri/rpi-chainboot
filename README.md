# rpi-chainboot

A bootloader that receives `kernel8.img` over UART, so bare-metal Raspberry Pi
development does not require swapping the SD card for every build.

```
chainboot        progA  device-side bootloader (the kernel8.img on the SD card)
chainboot-send   progB  host-side sender and serial monitor
hello            progC  test kernel
```

Transfer uses **YMODEM-1K**, the same protocol as lrzsz (`sb`), so minicom can
send images just as well as `chainboot-send`.

Design notes and decisions: [docs/design.md](docs/design.md).

## Requirements

```bash
rustup target add aarch64-unknown-none
# llvm-objcopy (llvm package) or cargo-binutils
# optional: qemu-system-aarch64, minicom, lrzsz
```

## Build

```bash
make            # all three
make chainboot       # out/chainboot-kernel8.img
make hello      # out/hello-kernel8.img
make send       # target/release/chainboot-send
```

## SD card

```bash
make sdcard     # kernel8.img and config.txt into out/boot/
```

Copy `out/boot/` onto the FAT partition, then add `bootcode.bin` (Pi 3 only),
`start*.elf`, `fixup*.dat` and `*.dtb` from the
[firmware repository](https://github.com/raspberrypi/firmware).

Key `config.txt` settings:

```ini
enable_uart=1
dtoverlay=disable-bt   # move PL011 from Bluetooth to GPIO14/15
```

Wiring: GND, Pi TXD (pin 8) → host RXD, host TXD → Pi RXD (pin 10).
115200 8N1, **no flow control**.

## Usage

```bash
make run PORT=/dev/ttyUSB0            # send hello, boot it, then monitor
./target/release/chainboot-send --port /dev/ttyUSB0 --wait path/to/kernel8.img
```

`--wait` waits for the board to be powered on; without it the sender gives up
after 5 seconds.

### Serial monitor

The monitor starts once the transfer completes. Exit with **`Ctrl-]`** or
**`Ctrl-C`**. On keyboards where `Ctrl-]` is awkward (JIS layouts, for example)
the escape key can be changed:

```bash
chainboot-send --escape q ...    # exit with Ctrl-Q
```

The terminal runs in raw mode during the monitor, so its own LF→CRLF
translation is off; a bare LF from the kernel gets a CR added automatically
(never doubled when a CR is already there).

### Sending with minicom

```bash
minicom -D /dev/ttyUSB0 -b 115200
# Ctrl-A O → Serial port setup → F and G both No (disable flow control)
# power on the board: the banner and CCCC appear
# Ctrl-A S → ymodem → pick the file
```

## QEMU

```bash
make qemu                             # exit with Ctrl-A X
make qemu-pty                         # then chainboot-send --port /dev/pts/N
```

## What it looks like

```
chainboot: rpi-chainboot 0.1.0 board=bcm2837 periph=0x3f000000 el=2 dtb=0x02100000
chainboot: ready proto=ymodem-1k dst=0x00080000 max=0x01f80000 baud=115200
CCCC...                                       ← receive poll, every 3 seconds
chainboot: recv name=kernel8.img size=27512 crc32=0x1a2b3c4d
chainboot: boot dst=0x00080000 x0=0x02100000
```

- progA relocates itself to `0x02000000` at startup, so the received kernel
  lands at the usual `0x00080000`. **No PIE or other constraints on it.**
- The kernel is entered the way the firmware would do it: x0 = DTB, x1–x3 = 0,
  EL2, MMU off.
- After the transfer `chainboot-send` verifies the CRC32 and, on a mismatch,
  aborts the boot within 500 ms. A minicom transfer has nobody to do that, so
  it boots regardless.

## License

MIT OR Apache-2.0
