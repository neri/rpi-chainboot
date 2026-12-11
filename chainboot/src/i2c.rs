//! BSC (I2C master), polled.

use crate::mmio::{rd, wr};
use crate::time;

const C: usize = 0x00;
const S: usize = 0x04;
const DLEN: usize = 0x08;
const A: usize = 0x0c;
const FIFO: usize = 0x10;
const DIV: usize = 0x14;
const CLKT: usize = 0x1c;

const C_I2CEN: u32 = 1 << 15;
const C_ST: u32 = 1 << 7;
const C_CLEAR: u32 = 0b11 << 4;
const C_READ: u32 = 1 << 0;

const S_DONE: u32 = 1 << 1;
const S_TXW: u32 = 1 << 2;
const S_TXD: u32 = 1 << 4;
const S_RXD: u32 = 1 << 5;
const S_ERR: u32 = 1 << 8;
const S_CLKT: u32 = 1 << 9;
const S_W1C: u32 = S_DONE | S_ERR | S_CLKT;

/// 100 kHz or slower whatever the core clock is (250 or 400 MHz on BCM2837).
pub const DIV_100K_SAFE: u32 = 4000;
const TIMEOUT_US: u64 = 10_000;

#[derive(Debug)]
pub enum Error {
    /// The address or a data byte was not acknowledged.
    Nack,
    /// The slave held SCL longer than CLKT allows.
    ClockStretch,
    Timeout,
}

pub struct I2c {
    base: usize,
}

#[derive(Clone, Copy)]
pub enum RegisterRead {
    StopStart,
    RepeatedStart,
}

impl I2c {
    /// BSC1, the one on GPIO2/3 (ALT0).  The caller does the pin muxing.
    pub const fn bsc1(periph: usize) -> Self {
        I2c { base: periph + 0x0080_4000 }
    }

    pub fn enable(&self, div: u32) {
        unsafe {
            wr(self.base + C, 0);
            wr(self.base + DIV, div);
            wr(self.base + CLKT, 0x40);
            wr(self.base + S, S_W1C);
            wr(self.base + C, C_I2CEN | C_CLEAR);
        }
    }

    pub fn disable(&self) {
        unsafe {
            wr(self.base + C, C_CLEAR);
            wr(self.base + S, S_W1C);
            wr(self.base + C, 0);
        }
    }

    pub fn read_reg(&self, addr: u8, reg: u8, mode: RegisterRead) -> Result<u8, Error> {
        let deadline = time::deadline(TIMEOUT_US);
        self.start(addr, 1, 0);
        match mode {
            RegisterRead::StopStart => {
                self.wait_for(S_TXD, deadline)?;
                unsafe { wr(self.base + FIFO, u32::from(reg)) };
                self.finish(deadline)?;
                self.start(addr, 1, C_READ);
            }
            RegisterRead::RepeatedStart => {
                // TXW with the FIFO empty means the write is active. Queue the
                // read immediately after the register byte, before a STOP.
                self.wait_for(S_TXW, deadline)?;
                unsafe {
                    wr(self.base + FIFO, u32::from(reg));
                    wr(self.base + DLEN, 1);
                    wr(self.base + C, C_I2CEN | C_ST | C_READ);
                }
            }
        }
        self.wait_for(S_RXD, deadline)?;
        let value = unsafe { rd(self.base + FIFO) as u8 };
        self.finish(deadline)?;
        Ok(value)
    }

    pub fn write_reg(&self, addr: u8, reg: u8, val: u8) -> Result<(), Error> {
        let deadline = time::deadline(TIMEOUT_US);
        self.start(addr, 2, 0);
        for byte in [reg, val] {
            self.wait_for(S_TXD, deadline)?;
            unsafe { wr(self.base + FIFO, u32::from(byte)) };
        }
        self.finish(deadline)
    }

    fn start(&self, addr: u8, len: u32, direction: u32) {
        unsafe {
            wr(self.base + C, C_I2CEN | C_CLEAR);
            wr(self.base + S, S_W1C);
            wr(self.base + A, addr as u32);
            wr(self.base + DLEN, len);
            wr(self.base + C, C_I2CEN | C_ST | direction);
        }
    }

    fn finish(&self, deadline: u64) -> Result<(), Error> {
        self.wait_for(S_DONE, deadline)?;
        unsafe { wr(self.base + S, S_DONE) };
        Ok(())
    }

    fn wait_for(&self, flag: u32, deadline: u64) -> Result<(), Error> {
        loop {
            let s = unsafe { rd(self.base + S) };
            if s & S_ERR != 0 {
                return self.abort(Error::Nack);
            }
            if s & S_CLKT != 0 {
                return self.abort(Error::ClockStretch);
            }
            if s & flag != 0 {
                return Ok(());
            }
            if s & S_DONE != 0 || time::expired(deadline) {
                return self.abort(Error::Timeout);
            }
        }
    }

    fn abort(&self, e: Error) -> Result<(), Error> {
        unsafe {
            wr(self.base + C, C_I2CEN | C_CLEAR);
            wr(self.base + S, S_W1C);
        }
        Err(e)
    }
}
