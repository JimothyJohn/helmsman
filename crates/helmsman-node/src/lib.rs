//! The edge node's firmware library (docs/EDGE.md): what the two binaries
//! share. `bench` (Phase 1) needs none of it; `modbus` (Phase 2, the `net`
//! feature) brings the POE2's board bring-up, the Ethernet stack and the
//! Modbus TCP client over it.

#![no_std]

extern crate alloc;

#[cfg(feature = "api")]
pub mod beacon;
#[cfg(feature = "net")]
pub mod board;
#[cfg(feature = "net")]
pub mod ethernet;
#[cfg(feature = "api")]
pub mod flash;
#[cfg(feature = "api")]
pub mod io;
#[cfg(feature = "net")]
pub mod modbus;
#[cfg(feature = "api")]
pub mod server;
#[cfg(feature = "api")]
pub mod state;

/// What esp-backtrace calls once the panic message and the backtrace are
/// on the console: restart. The node comes back with its program loaded
/// and stopped (no boot starts it), not silent until its reset button is
/// pressed, which esp-backtrace's default would leave it.
#[unsafe(no_mangle)]
extern "Rust" fn custom_halt() -> ! {
    // Let the console drain first, as on the P4.
    esp_hal::delay::Delay::new().delay_millis(250);
    esp_hal::system::software_reset()
}
