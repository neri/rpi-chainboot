//! Time from the architected counter (CNTPCT_EL0), no interrupts.

/// Microseconds since power-on.  Wraps after a few days of uptime, which is
/// not a situation this program will ever be in.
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

/// Absolute point in time `us` from now, for polling loops.
pub fn deadline(us: u64) -> u64 {
    now_us() + us
}

pub fn expired(deadline: u64) -> bool {
    now_us() >= deadline
}

pub fn delay_us(us: u64) {
    let d = deadline(us);
    while !expired(d) {}
}
