//! VideoCore mailbox, property channel: one tag per call.
//!
//! The caches are off, so the shared buffer is coherent without maintenance;
//! the VideoCore is given the uncached bus alias of it.

use crate::mmio::{rd, wr};
use crate::time;

const MBOX: usize = 0xb880;
const READ: usize = 0x00;
const READ_STATUS: usize = 0x18;
const WRITE: usize = 0x20;
const WRITE_STATUS: usize = 0x38;
const FULL: u32 = 1 << 31;
const EMPTY: u32 = 1 << 30;
const CH_PROP: u32 = 8;
const RESPONSE_OK: u32 = 0x8000_0000;
const TIMEOUT_US: u64 = 100_000;

/// Largest value buffer a tag may use, in 32-bit words.
pub const MAX_VALUE_WORDS: usize = 16;
const BUF_WORDS: usize = 6 + MAX_VALUE_WORDS;

pub const TAG_GET_BOARD_REVISION: u32 = 0x0001_0002;

#[repr(C, align(16))]
struct Buf([u32; BUF_WORDS]);

static mut BUF: Buf = Buf([0; BUF_WORDS]);

pub struct Mailbox {
    base: usize,
}

impl Mailbox {
    pub const fn new(periph: usize) -> Self {
        Mailbox { base: periph + MBOX }
    }

    /// Sends one property tag with `value` as the request and copies the
    /// response back into `value`.  Returns the response length in bytes.
    /// `None` on timeout, on an error response, or if `value` is too long.
    pub fn property(&self, tag: u32, value: &mut [u32]) -> Option<usize> {
        let n = value.len();
        if n > MAX_VALUE_WORDS {
            return None;
        }
        let words = (&raw mut BUF) as *mut u32;
        unsafe {
            let w = |i: usize, v: u32| words.add(i).write_volatile(v);
            w(0, ((6 + n) * 4) as u32); // total size
            w(1, 0); // request
            w(2, tag);
            w(3, (n * 4) as u32); // value buffer size
            w(4, 0); // request code
            for (i, v) in value.iter().enumerate() {
                w(5 + i, *v);
            }
            w(5 + n, 0); // end tag
        }

        let msg = ((words as usize as u32) & !0xc000_000f) | 0xc000_0000 | CH_PROP;
        unsafe {
            core::arch::asm!("dsb sy");
            let d = time::deadline(TIMEOUT_US);
            while rd(self.base + WRITE_STATUS) & FULL != 0 {
                if time::expired(d) {
                    return None;
                }
            }
            wr(self.base + WRITE, msg);
            loop {
                while rd(self.base + READ_STATUS) & EMPTY != 0 {
                    if time::expired(d) {
                        return None;
                    }
                }
                // Anything else is a stale reply to someone else's message.
                if rd(self.base + READ) == msg {
                    break;
                }
            }
            core::arch::asm!("dsb sy");

            let r = |i: usize| words.add(i).read_volatile();
            let code = r(4);
            if r(1) != RESPONSE_OK || code & RESPONSE_OK == 0 {
                return None;
            }
            let len = (code & !RESPONSE_OK) as usize;
            for (i, v) in value.iter_mut().enumerate().take(len.div_ceil(4)) {
                *v = r(5 + i);
            }
            Some(len)
        }
    }

    pub fn board_revision(&self) -> Option<u32> {
        let mut v = [0u32; 1];
        self.property(TAG_GET_BOARD_REVISION, &mut v)?;
        Some(v[0])
    }
}
