//! PL011 (UART0) polled driver.
//!
//! No interrupts, no DMA: at 115200 baud a byte takes 87 us and the 16-entry
//! FIFO buys another 1.4 ms, which is an eternity compared to the receive loop.

use core::fmt;
use core::ptr::{read_volatile, write_volatile};

const UARTCLK: u32 = 48_000_000;
pub const BAUD: u32 = 115_200;

const IBRD_VAL: u32 = UARTCLK / (16 * BAUD);
const FBRD_VAL: u32 = ((UARTCLK % (16 * BAUD)) * 64 + (8 * BAUD)) / (16 * BAUD);

const DR: usize = 0x00;
const FR: usize = 0x18;
const IBRD: usize = 0x24;
const FBRD: usize = 0x28;
const LCRH: usize = 0x2c;
const CR: usize = 0x30;
const IMSC: usize = 0x38;
const ICR: usize = 0x44;

const FR_BUSY: u32 = 1 << 3;
const FR_RXFE: u32 = 1 << 4;
const FR_TXFF: u32 = 1 << 5;

/// Framing / parity / break / overrun, reported in the upper bits of DR.
const DR_ERR: u32 = 0xf00;

pub struct Uart {
    periph: usize,
}

impl Uart {
    pub const fn new(periph: usize) -> Self {
        Uart { periph }
    }

    const fn uart(&self) -> usize {
        self.periph + 0x0020_1000
    }

    const fn gpio(&self) -> usize {
        self.periph + 0x0020_0000
    }

    pub fn init(&self) {
        unsafe {
            wr(self.uart() + CR, 0);

            // GPIO14/15 to ALT0.  The pull configuration differs between
            // BCM2837 and BCM2711, but `enable_uart=1` has the firmware set it
            // up for us already, so leave it alone.
            let gpfsel1 = self.gpio() + 0x04;
            let mut v = rd(gpfsel1);
            v &= !((0b111 << 12) | (0b111 << 15));
            v |= (0b100 << 12) | (0b100 << 15);
            wr(gpfsel1, v);

            wr(self.uart() + ICR, 0x7ff);
            wr(self.uart() + IBRD, IBRD_VAL);
            wr(self.uart() + FBRD, FBRD_VAL);
            wr(self.uart() + LCRH, (1 << 4) | (0b11 << 5)); // FIFO on, 8N1
            wr(self.uart() + IMSC, 0x7ff); // every interrupt masked
            wr(self.uart() + CR, 1 | (1 << 8) | (1 << 9)); // UARTEN | TXE | RXE
        }
    }

    pub fn putc(&self, c: u8) {
        unsafe {
            while rd(self.uart() + FR) & FR_TXFF != 0 {}
            wr(self.uart() + DR, c as u32);
        }
    }

    pub fn puts(&self, s: &str) {
        for b in s.bytes() {
            if b == b'\n' {
                self.putc(b'\r');
            }
            self.putc(b);
        }
    }

    /// `None` if the FIFO is empty, `Some(Err(()))` if the byte arrived with a
    /// line error (the caller treats that as a corrupt block).
    pub fn try_getc(&self) -> Option<Result<u8, ()>> {
        unsafe {
            if rd(self.uart() + FR) & FR_RXFE != 0 {
                return None;
            }
            let d = rd(self.uart() + DR);
            if d & DR_ERR != 0 {
                return Some(Err(()));
            }
            Some(Ok(d as u8))
        }
    }

    /// Blocks until a byte arrives or `timeout_us` elapses.
    pub fn read(&self, timeout_us: u64) -> Option<Result<u8, ()>> {
        let deadline = now_us() + timeout_us;
        loop {
            if let Some(b) = self.try_getc() {
                return Some(b);
            }
            if now_us() >= deadline {
                return None;
            }
        }
    }

    /// Waits for the transmitter to go idle - call this before handing the CPU
    /// to another kernel, or the tail of the last message is lost.
    pub fn flush(&self) {
        unsafe { while rd(self.uart() + FR) & FR_BUSY != 0 {} }
    }
}

impl fmt::Write for Uart {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.puts(s);
        Ok(())
    }
}

/// Microseconds since power-on, from the architected counter.  Wraps after a
/// few days of uptime, which is not a situation this program will ever be in.
pub fn now_us() -> u64 {
    let (ticks, freq): (u64, u64);
    unsafe {
        core::arch::asm!(
            "mrs {0}, cntpct_el0",
            "mrs {1}, cntfrq_el0",
            out(reg) ticks,
            out(reg) freq,
            options(nomem, nostack),
        );
    }
    // The firmware always programs CNTFRQ, but don't divide by zero if it did not.
    let freq = if freq == 0 { 19_200_000 } else { freq };
    ticks.wrapping_mul(1_000_000) / freq
}

unsafe fn rd(addr: usize) -> u32 {
    unsafe { read_volatile(addr as *const u32) }
}

unsafe fn wr(addr: usize, val: u32) {
    unsafe { write_volatile(addr as *mut u32, val) }
}
