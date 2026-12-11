//! rpi-chainboot: a serial bootloader for bare-metal Raspberry Pi work.
//!
//! The firmware starts us as kernel8.img; we move ourselves out of the way,
//! receive a replacement kernel over UART0 with YMODEM-1K, and jump to it.

#![no_std]
#![no_main]

mod boot;
mod cardputer;
mod crc;
mod gpio;
mod i2c;
mod mbox;
mod mmio;
mod time;
mod uart;
mod ymodem;

use core::fmt::Write;
use core::panic::PanicInfo;
use uart::Uart;

/// Where the firmware would have put a kernel, and where we put the one we
/// receive.  We have already vacated it (see link.ld).
const KERNEL_DST: usize = 0x0008_0000;
/// Everything from KERNEL_DST up to the loader itself is fair game.
const KERNEL_MAX: usize = 0x0200_0000 - KERNEL_DST;

const DTB_DST: usize = 0x0210_0000;
const DTB_MAX: usize = 0x0010_0000;
const FDT_MAGIC: u32 = 0xd00d_feed;

#[unsafe(no_mangle)]
pub extern "C" fn chainboot_main(dtb_from_firmware: u64) -> ! {
    let (periph, board) = detect_board();
    let mut u = Uart::new(periph);
    u.init();
    // Connect Grove after TX is idling high, and before printing the banner.
    let carrier = cardputer::init(periph);

    let dtb = relocate_dtb(dtb_from_firmware);
    let _ = writeln!(
        u,
        "\nchainboot: rpi-chainboot {} board={} periph={:#010x} el={} dtb={:#010x}",
        env!("CARGO_PKG_VERSION"),
        board,
        periph,
        current_el(),
        dtb,
    );
    if let Some(msg) = carrier.msg() {
        let _ = writeln!(u, "chainboot: {}", msg);
    }

    let mut name = [0u8; 64];
    loop {
        let _ = writeln!(
            u,
            "chainboot: ready proto=ymodem-1k dst={:#010x} max={:#010x} baud={}",
            KERNEL_DST,
            KERNEL_MAX,
            uart::BAUD,
        );

        // Nothing may be printed between here and the end of the transfer: it
        // would land in the middle of the sender's stream.
        let result = ymodem::receive(&u, KERNEL_DST as *mut u8, KERNEL_MAX, &mut name);

        match result {
            Err(e) => {
                let _ = writeln!(u, "chainboot: error {}", e.msg());
            }
            Ok(t) => {
                let image = unsafe { core::slice::from_raw_parts(KERNEL_DST as *const u8, t.len) };
                let _ = writeln!(
                    u,
                    "chainboot: recv name={} size={} crc32={:#010x}",
                    core::str::from_utf8(&name[..t.name_len]).unwrap_or("?"),
                    t.len,
                    crc::crc32(image),
                );

                // Give the host 500 ms to veto the jump - it compares the CRC32
                // above against its own.  A plain terminal sends nothing, so it
                // just boots.
                if let Some(Ok(b'A')) = u.read(500_000) {
                    let _ = writeln!(u, "chainboot: error aborted-by-host");
                    continue;
                }

                let _ = writeln!(u, "chainboot: boot dst={:#010x} x0={:#010x}\n", KERNEL_DST, dtb);
                u.flush();
                unsafe { enter_kernel(KERNEL_DST, dtb) }
            }
        }
    }
}

/// Peripheral base from the core type, which works even when no device tree was
/// handed to us (QEMU's `-kernel`, or a card without a .dtb).
fn detect_board() -> (usize, &'static str) {
    let midr: u64;
    unsafe {
        core::arch::asm!("mrs {}, midr_el1", out(reg) midr, options(nomem, nostack));
    }
    match (midr >> 4) & 0xfff {
        0xd08 => (0xfe00_0000, "bcm2711"), // Cortex-A72: Pi 4 / 400 / CM4
        0xd03 => (0x3f00_0000, "bcm2837"), // Cortex-A53: Pi 3 / Zero 2 W / Pi 2 v1.2
        _ => (0x3f00_0000, "unknown"),
    }
}

fn current_el() -> u64 {
    let el: u64;
    unsafe {
        core::arch::asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack));
    }
    el >> 2
}

/// Copies the device tree somewhere we control, because the kernel we are about
/// to receive gets written over 0x00080000 and the firmware may well have put
/// the DTB in the way.  Returns 0 if there is nothing usable to pass on.
fn relocate_dtb(src: u64) -> u64 {
    if src == 0 || src & 7 != 0 {
        return 0;
    }
    // Already inside our reserved area (or clobbered by our own relocation) -
    // leave it be rather than copying it onto itself.
    if (DTB_DST..DTB_DST + DTB_MAX).contains(&(src as usize)) {
        return src;
    }
    let p = src as *const u8;
    let (magic, total) = unsafe {
        (
            u32::from_be_bytes(*(p as *const [u8; 4])),
            u32::from_be_bytes(*(p.add(4) as *const [u8; 4])) as usize,
        )
    };
    if magic != FDT_MAGIC || !(64..=DTB_MAX).contains(&total) {
        return 0;
    }
    unsafe { core::ptr::copy_nonoverlapping(p, DTB_DST as *mut u8, total) };
    DTB_DST as u64
}

/// Hands over exactly the way the firmware would have: x0 = DTB, x1..x3 = 0,
/// interrupts masked, MMU and caches off.
unsafe fn enter_kernel(entry: usize, dtb: u64) -> ! {
    unsafe {
        core::arch::asm!(
            "msr daifset, #0xf",
            "dsb sy",
            "ic iallu",
            "dsb sy",
            "isb",
            "mov x1, xzr",
            "mov x2, xzr",
            "mov x3, xzr",
            "br x4",
            in("x4") entry,
            in("x0") dtb,
            options(noreturn),
        )
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // The UART is already up by the time anything can panic.
    Uart::new(detect_board().0).puts("\nchainboot: panic\n");
    loop {
        unsafe { core::arch::asm!("wfe") }
    }
}
