//! Host side of rpi-chainboot.
//!
//! Everything here is convenience: the loader speaks plain YMODEM-1K, so
//! `minicom` + `lrzsz` can replace this tool whenever it gets in the way.

mod term;
mod wire;

use anyhow::{bail, Context, Result};
use clap::Parser;
use serialport::SerialPort;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(version, about = "Send a kernel8.img to a board running rpi-chainboot")]
struct Args {
    /// Image to send
    image: PathBuf,

    /// Serial port (guessed from /dev if omitted)
    #[arg(short, long)]
    port: Option<String>,

    /// Line speed, which must match the loader's
    #[arg(short, long, default_value_t = 115_200)]
    baud: u32,

    /// Wait for the loader's banner first, so the board can be powered on afterwards
    #[arg(short, long)]
    wait: bool,

    /// Seconds --wait is willing to wait for the loader
    #[arg(long, default_value_t = 60)]
    timeout: u64,

    /// Exit after the transfer instead of staying attached as a terminal
    #[arg(long)]
    no_monitor: bool,

    /// Key that leaves the terminal, as a Ctrl- combination. Ctrl-C always works too.
    #[arg(long, default_value = "]", value_name = "CHAR")]
    escape: char,

    /// Skip the CRC32 check against what the loader reports
    #[arg(long)]
    no_verify: bool,

    /// Trace the transfer block by block
    #[arg(short, long)]
    verbose: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();

    let data = std::fs::read(&args.image)
        .with_context(|| format!("cannot read {}", args.image.display()))?;
    let name = args
        .image
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("kernel8.img");

    let path = match &args.port {
        Some(p) => p.clone(),
        None => guess_port()?,
    };
    let mut port = serialport::new(&path, args.baud)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(serialport::FlowControl::None)
        .timeout(Duration::from_millis(100))
        .open()
        .with_context(|| format!("cannot open {path}"))?;

    eprintln!("{path} @ {} - sending {name} ({} bytes)", args.baud, data.len());

    // Without --wait, fail fast if nothing is listening; with it, sit around
    // long enough for someone to walk over and power the board on.
    let patience = if args.wait {
        eprintln!("waiting for the loader (power on the board now)...");
        Duration::from_secs(args.timeout)
    } else {
        Duration::from_secs(5)
    };

    // The loader's 'C' poll is the handshake; anything else it says on the way
    // past goes to the screen.
    let mut echoed = Vec::new();
    let polled = wire::wait_for_poll(port.as_mut(), patience, &mut echoed);
    std::io::stderr().write_all(&echoed)?;
    polled?;

    wire::send(port.as_mut(), name, &data, args.verbose)?;
    eprintln!("transfer complete");

    if !args.no_verify {
        verify(port.as_mut(), &data)?;
    }

    if !args.no_monitor {
        term::monitor(port.as_mut(), term::ctrl(args.escape))?;
    }
    Ok(())
}

/// Reads the loader's `chainboot: recv ... crc32=` line and compares it with ours.
/// A mismatch vetoes the jump, which the loader gives us 500 ms to do.
fn verify(port: &mut dyn SerialPort, data: &[u8]) -> Result<()> {
    let want = wire::crc32(data);
    let deadline = Instant::now() + Duration::from_millis(400);
    let mut line = String::new();
    let mut out = std::io::stderr();

    while let Some(b) = wire::read_byte(port, deadline) {
        if b == b'\n' {
            if let Some(got) = crc_of(&line) {
                out.write_all(line.trim_start().as_bytes())?;
                out.write_all(b"\n")?;
                if got != want {
                    wire::abort(port)?;
                    bail!("CRC32 mismatch: loader has {got:#010x}, image is {want:#010x} - boot vetoed");
                }
                eprintln!("crc32 {want:#010x} ok");
                return Ok(());
            }
            line.clear();
        } else if b != b'\r' {
            line.push(b as char);
        }
    }
    eprintln!("warning: no crc32 report from the loader (it will boot anyway)");
    Ok(())
}

fn crc_of(line: &str) -> Option<u32> {
    let rest = line.split("crc32=0x").nth(1)?;
    let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u32::from_str_radix(&hex, 16).ok()
}

/// Looks for exactly one obvious USB serial adapter.
fn guess_port() -> Result<String> {
    let mut found = Vec::new();
    for dir in ["/dev"] {
        let Ok(entries) = std::fs::read_dir(Path::new(dir)) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("ttyUSB") || name.starts_with("ttyACM") || name.starts_with("tty.usb") {
                found.push(format!("{dir}/{name}"));
            }
        }
    }
    found.sort();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => bail!("no serial port found; pass --port"),
        _ => bail!("several serial ports found ({}); pass --port", found.join(", ")),
    }
}
