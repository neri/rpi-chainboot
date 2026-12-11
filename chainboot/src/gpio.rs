//! GPIO function select and output level.  Pulls are left alone: the register
//! layout differs between BCM2837 and BCM2711 and nothing here needs them.

use crate::mmio::{rd, wr};

const GPFSEL0: usize = 0x00;
const GPSET0: usize = 0x1c;
const GPCLR0: usize = 0x28;

#[derive(Clone, Copy)]
#[repr(u32)]
#[allow(dead_code)] // the full set, so the next user doesn't look up the encoding
pub enum Function {
    Input = 0b000,
    Output = 0b001,
    Alt0 = 0b100,
    Alt1 = 0b101,
    Alt2 = 0b110,
    Alt3 = 0b111,
    Alt4 = 0b011,
    Alt5 = 0b010,
}

#[derive(Clone, Copy)]
pub struct Gpio {
    base: usize,
}

impl Gpio {
    pub const fn new(periph: usize) -> Self {
        Gpio { base: periph + 0x0020_0000 }
    }

    pub fn set_function(&self, pin: u32, f: Function) {
        self.set_function_raw(pin, f as u32);
    }

    /// The current 3-bit function of `pin`, to hand back to `restore_function`.
    pub fn function_raw(&self, pin: u32) -> u32 {
        let (reg, shift) = Self::fsel(pin);
        unsafe { (rd(self.base + reg) >> shift) & 0b111 }
    }

    pub fn restore_function(&self, pin: u32, raw: u32) {
        self.set_function_raw(pin, raw);
    }

    pub fn set_level(&self, pin: u32, high: bool) {
        let reg = if high { GPSET0 } else { GPCLR0 };
        unsafe { wr(self.base + reg + (pin as usize / 32) * 4, 1 << (pin % 32)) };
    }

    /// Drives `pin` to `high` without a glitch: level first, then direction.
    pub fn output(&self, pin: u32, high: bool) {
        self.set_level(pin, high);
        self.set_function(pin, Function::Output);
    }

    fn set_function_raw(&self, pin: u32, raw: u32) {
        let (reg, shift) = Self::fsel(pin);
        unsafe {
            let v = rd(self.base + reg) & !(0b111 << shift);
            wr(self.base + reg, v | ((raw & 0b111) << shift));
        }
    }

    const fn fsel(pin: u32) -> (usize, u32) {
        (GPFSEL0 + (pin as usize / 10) * 4, (pin % 10) * 3)
    }
}
