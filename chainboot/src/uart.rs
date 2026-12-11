//! PL011 (UART0) polled driver.
//!
//! No interrupts, no DMA: at 115200 baud a byte takes 87 us and the 16-entry
//! FIFO buys another 1.4 ms, which is an eternity compared to the receive loop.

use core::fmt;

use crate::gpio::{Function, Gpio};
use crate::mmio::{rd, wr};
use crate::time;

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

    pub fn init(&self) {
        unsafe {
            wr(self.uart() + CR, 0);

            // GPIO14/15 to ALT0.  The pull configuration differs between
            // BCM2837 and BCM2711, but `enable_uart=1` has the firmware set it
            // up for us already, so leave it alone.
            let gpio = Gpio::new(self.periph);
            gpio.set_function(14, Function::Alt0);
            gpio.set_function(15, Function::Alt0);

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
        let deadline = time::deadline(timeout_us);
        loop {
            if let Some(b) = self.try_getc() {
                return Some(b);
            }
            if time::expired(deadline) {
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
