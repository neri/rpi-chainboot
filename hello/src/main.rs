//! Prints what it was handed and then echoes, so a successful serial boot is
//! obvious and the terminal is visibly still alive afterwards.

#![no_std]
#![no_main]

use core::fmt::{self, Write};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};

core::arch::global_asm!(
    r#"
.section .text.boot
.globl _start
_start:
    mrs     x1, mpidr_el1
    and     x1, x1, #3
    cbz     x1, 1f
0:  wfe
    b       0b
1:  ldr     x1, =__bss_start
    ldr     x2, =__bss_end
2:  cmp     x1, x2
    b.hs    3f
    str     xzr, [x1], #8
    b       2b
3:  ldr     x1, =__stack_top
    mov     sp, x1
    b       hello_main              // x0 = DTB
    .ltorg
"#
);

#[unsafe(no_mangle)]
pub extern "C" fn hello_main(dtb: u64) -> ! {
    let midr = sysreg!("midr_el1");
    let el = sysreg!("CurrentEL") >> 2;
    let mut u = Uart(if (midr >> 4) & 0xfff == 0xd08 { 0xfe00_0000 } else { 0x3f00_0000 });
    u.init();

    let _ = writeln!(u, "\nhello: progC alive");
    let _ = writeln!(u, "hello: CurrentEL = {el}");
    let _ = writeln!(u, "hello: MIDR_EL1  = {midr:#010x}");
    let dtb_ok = dtb != 0 && unsafe { u32::from_be_bytes(*(dtb as *const [u8; 4])) } == 0xd00d_feed;
    let _ = writeln!(u, "hello: x0 (dtb)  = {dtb:#010x} magic={}", if dtb_ok { "ok" } else { "none" });
    let _ = writeln!(u, "hello: echo mode - type something");

    loop {
        if let Some(c) = u.getc() {
            u.putc(c);
            if c == b'\r' {
                u.putc(b'\n');
            }
        }
    }
}

macro_rules! sysreg {
    ($name:literal) => {{
        let v: u64;
        unsafe { core::arch::asm!(concat!("mrs {}, ", $name), out(reg) v, options(nomem, nostack)) };
        v
    }};
}
use sysreg;

struct Uart(usize);

impl Uart {
    fn reg(&self, off: usize) -> usize {
        self.0 + 0x0020_1000 + off
    }

    fn init(&self) {
        unsafe {
            write_volatile(self.reg(0x30) as *mut u32, 0);
            write_volatile(self.reg(0x44) as *mut u32, 0x7ff);
            write_volatile(self.reg(0x24) as *mut u32, 26); // 115200 from a 48 MHz UARTCLK
            write_volatile(self.reg(0x28) as *mut u32, 3);
            write_volatile(self.reg(0x2c) as *mut u32, (1 << 4) | (0b11 << 5));
            write_volatile(self.reg(0x38) as *mut u32, 0x7ff);
            write_volatile(self.reg(0x30) as *mut u32, 1 | (1 << 8) | (1 << 9));
        }
    }

    fn putc(&self, c: u8) {
        unsafe {
            while read_volatile(self.reg(0x18) as *const u32) & (1 << 5) != 0 {}
            write_volatile(self.reg(0x00) as *mut u32, c as u32);
        }
    }

    fn getc(&self) -> Option<u8> {
        unsafe {
            if read_volatile(self.reg(0x18) as *const u32) & (1 << 4) != 0 {
                return None;
            }
            Some(read_volatile(self.reg(0x00) as *const u32) as u8)
        }
    }
}

impl fmt::Write for Uart {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                self.putc(b'\r');
            }
            self.putc(b);
        }
        Ok(())
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        unsafe { core::arch::asm!("wfe") }
    }
}
