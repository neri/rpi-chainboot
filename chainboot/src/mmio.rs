//! Peripheral register access.  The MMU is off, so every access is already
//! Device-nGnRnE; volatile is what keeps the compiler from merging or dropping
//! them.

use core::ptr::{read_volatile, write_volatile};

#[inline(always)]
pub unsafe fn rd(addr: usize) -> u32 {
    unsafe { read_volatile(addr as *const u32) }
}

#[inline(always)]
pub unsafe fn wr(addr: usize, val: u32) {
    unsafe { write_volatile(addr as *mut u32, val) }
}
