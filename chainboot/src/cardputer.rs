//! M5Stack CardputerZero support: route GPIO14/15 to the Grove port.
//!
//! On the CardputerZero (a Raspberry Pi CM0 on M5Stack's carrier) UART0 does
//! not reach the outside world by itself.  The Grove port gets GPIO14/15
//! through an analog switch (FSW7227) whose enable is tied to the Grove 5 V
//! rail, and that rail is switched by IO4 of the M5IOE1 I/O expander, an MCU at
//! 0x4F on I2C1.  It is off at power-on.  The switch's select line is GPIO4
//! (low = UART, high = I2C1) with only a 100 k pull-down on the board, which
//! loses to the SoC's default pull-up on that pin.
//!
//! Nothing here may disturb an ordinary Raspberry Pi, whose GPIO2/3/4 are
//! header pins with arbitrary user hardware on them.  So we only act once two
//! independent checks pass:
//!
//!   1. the firmware reports the board type as CM0 (mailbox, revision code);
//!   2. an M5IOE1 answers at 0x4F with its REV register reading 0x5A, the same
//!      check M5Stack's Linux driver (m5ioe1.c) uses.
//!
//! On anything other than a CM0 we touch no GPIO and no I2C at all.  On a CM0
//! without the expander GPIO2/3 are put back the way we found them.

use crate::gpio::{Function, Gpio};
use crate::i2c::{self, I2c, RegisterRead};
use crate::mbox::Mailbox;
use crate::time::delay_us;

/// What `init` found, for the banner.
pub enum Status {
    /// Not a CM0: nothing was touched.
    NotCm0,
    /// A CM0, but no M5IOE1 answered: GPIO2/3 restored, nothing else touched.
    NoExpander,
    /// CardputerZero: Grove 5 V on, Grove port switched to UART.
    GroveUart,
    /// CardputerZero, but writing the expander failed.
    Failed(&'static str),
}

impl Status {
    /// `None` when there is nothing worth printing (every ordinary Pi).
    pub fn msg(&self) -> Option<&'static str> {
        match self {
            Status::NotCm0 => None,
            Status::NoExpander => Some("board=cm0 cardputerzero=no"),
            Status::GroveUart => Some("cardputerzero grove=uart grove5v=on"),
            Status::Failed(why) => Some(why),
        }
    }
}

/// Board type field of a new-style revision code (bits 4..11).
const REV_TYPE_CM0: u32 = 0x1b;
const REV_NEW_STYLE: u32 = 1 << 23;

const PIN_SDA1: u32 = 2;
const PIN_SCL1: u32 = 3;
const PIN_GROVE_SEL: u32 = 4; // low = UART, high = I2C1

const M5IOE1_ADDR: u8 = 0x4f;
const M5IOE1_REV: u8 = 0x02;
const M5IOE1_REV_ID: u8 = 0x5a;
const M5IOE1_GPIO_M_L: u8 = 0x03; // direction of IO1..IO8, 1 = output
const M5IOE1_GPIO_O_L: u8 = 0x05; // output level of IO1..IO8
const M5IOE1_GPIO_I_L: u8 = 0x07; // sampled level of IO1..IO8
const M5IOE1_GPIO_DRV_L: u8 = 0x13; // drive mode of IO1..IO8, 0 = push-pull
const M5IOE1_READY: u8 = 0xb0;
const GROVE_5V: u8 = 1 << 3; // IO4 (PYG4_GROVE_EN)

/// The M5IOE1 may be asleep and miss the first transfer that wakes it.
const RETRIES: u32 = 5;

pub fn init(periph: usize) -> Status {
    if !is_cm0(periph) {
        return Status::NotCm0;
    }

    let gpio = Gpio::new(periph);
    let saved = (gpio.function_raw(PIN_SDA1), gpio.function_raw(PIN_SCL1));
    gpio.set_function(PIN_SDA1, Function::Alt0);
    gpio.set_function(PIN_SCL1, Function::Alt0);
    let bus = I2c::bsc1(periph);
    bus.enable(i2c::DIV_100K_SAFE);

    // Select the transfer format with a read-only ID check before configuring IO4.
    let mode = [RegisterRead::StopStart, RegisterRead::RepeatedStart].into_iter().find(|&mode| {
        matches!(retry(|| bus.read_reg(M5IOE1_ADDR, M5IOE1_REV, mode)), Ok(M5IOE1_REV_ID))
    });
    let Some(mode) = mode else {
        bus.disable();
        gpio.restore_function(PIN_SDA1, saved.0);
        gpio.restore_function(PIN_SCL1, saved.1);
        return Status::NoExpander;
    };

    // Select the UART side of the Grove switch before its enable comes up.
    gpio.output(PIN_GROVE_SEL, false);

    let status = match enable_grove_5v(&bus, mode) {
        Ok(()) => Status::GroveUart,
        Err(why) => Status::Failed(why),
    };
    bus.disable();

    // Let the 5 V rail and the switch's enable settle before the first banner.
    delay_us(10_000);
    status
}

fn is_cm0(periph: usize) -> bool {
    match Mailbox::new(periph).board_revision() {
        Some(rev) => rev & REV_NEW_STYLE != 0 && (rev >> 4) & 0xff == REV_TYPE_CM0,
        None => false,
    }
}

fn enable_grove_5v(bus: &I2c, mode: RegisterRead) -> Result<(), &'static str> {
    let rd = |reg, stage| retry(|| bus.read_reg(M5IOE1_ADDR, reg, mode)).map_err(|_| stage);
    let wr = |reg, val, stage| retry(|| bus.write_reg(M5IOE1_ADDR, reg, val)).map_err(|_| stage);

    // M5Stack's driver writes READY once it has identified the chip.
    wr(M5IOE1_READY, 1, "cardputerzero error stage=ready")?;

    // Read-modify-write: the other bits are the backlight, LCD reset and so on.
    // Level first, then direction, so the pin never drives the wrong way.
    let o = rd(M5IOE1_GPIO_O_L, "cardputerzero error stage=read-out")?;
    wr(M5IOE1_GPIO_O_L, o | GROVE_5V, "cardputerzero error stage=write-out")?;
    let m = rd(M5IOE1_GPIO_M_L, "cardputerzero error stage=read-dir")?;
    wr(M5IOE1_GPIO_M_L, m | GROVE_5V, "cardputerzero error stage=write-dir")?;
    // Preserve the existing drive mode if IO4 is already driving EN high.
    // Otherwise R188 holds an open-drain output low; switch IO4 to push-pull.
    if matches!(rd(M5IOE1_GPIO_I_L, "cardputerzero error stage=read-level"), Ok(v) if v & GROVE_5V != 0) {
        return Ok(());
    }
    let drive = rd(M5IOE1_GPIO_DRV_L, "cardputerzero error stage=read-drive")?;
    wr(M5IOE1_GPIO_DRV_L, drive & !GROVE_5V, "cardputerzero error stage=write-drive")?;
    if rd(M5IOE1_GPIO_I_L, "cardputerzero error stage=read-level")? & GROVE_5V == 0 {
        return Err("cardputerzero error stage=enable-low");
    }
    Ok(())
}

fn retry<T>(mut f: impl FnMut() -> Result<T, i2c::Error>) -> Result<T, i2c::Error> {
    let mut last = Err(i2c::Error::Timeout);
    for _ in 0..RETRIES {
        last = f();
        if last.is_ok() {
            break;
        }
        delay_us(1_000);
    }
    last
}
