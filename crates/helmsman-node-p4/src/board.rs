//! The two ESP32-P4 boards this firmware runs on, in one image: the
//! Waveshare ESP32-P4-ETH on the bench, and our own node-p4-poe Rev A (the
//! `skipper` repository). The pin map is the same on both by design; what
//! sits at the far end of it is not, and the node finds out which at boot
//! ([`crate::ethernet::LinkPhy`] asks the management bus). One image means a
//! network update cannot put the wrong board's firmware on a node.
//!
//! The pins: the map is the one esp-hal's `embassy_ethernet` example
//! documents for the ESP32-P4-Function-EV board and `esp-p4-eth` (tested on
//! the Waveshare board, 2026) records as `BoardConfig::WAVESHARE_P4_ETH`;
//! both agree, and helmsman-compat holds it to node-p4-poe's exported
//! netlist (docs/COMPAT.md). The P4's RMII data pins go through the IO mux,
//! so only these numbers work: RXD0 GPIO29, RXD1 GPIO30, `CRS_DV` GPIO28,
//! TXD0 GPIO34, TXD1 GPIO35, `TX_EN` GPIO49; MDC GPIO31 and MDIO GPIO52;
//! the 50 MHz reference clock comes in on GPIO50; the reset is GPIO51,
//! active low.
//!
//! - **Waveshare ESP32-P4-ETH:** an IP101GRI PHY at MDIO address 1, which
//!   makes the clock from its 25 MHz crystal. Power over Ethernet through
//!   the board's plug-in module, or USB-C. Whether that module is isolated
//!   is not documented anywhere we found; until it is measured, the POE2
//!   rule applies: never USB and the Ethernet cable at the same time.
//! - **node-p4-poe Rev A:** a KSZ8863RLLI switch
//!   ([`helmsman_nodecore::ksz8863`]), which makes the clock from its own
//!   crystal. GPIO51 reaches its reset through a diode, and a 10 k resistor
//!   and 10 uF release it about 0.1 s after the pin does. The green status
//!   light is on GPIO7, lit when low. The module's radio is held in reset
//!   by a resistor on a pin this firmware must never name (helmsman-compat
//!   checks). Its power supply is isolated by design; until the first board
//!   has passed its insulation test the same USB rule applies. None has
//!   been built (2027-01-01).

use core::sync::atomic::{AtomicBool, Ordering};

use esp_hal::peripherals::{
    ETH, GPIO7, GPIO28, GPIO29, GPIO30, GPIO31, GPIO34, GPIO35, GPIO49, GPIO50, GPIO51, GPIO52,
};

/// The Clause 22 address of the Waveshare board's PHY (its strap).
pub const PHY_ADDR: u8 = 1;

/// Whether the switch of node-p4-poe answered at boot.
static HAS_SWITCH: AtomicBool = AtomicBool::new(false);

/// Records that this board is node-p4-poe (the Ethernet bring-up calls it).
pub(crate) fn found_switch() {
    HAS_SWITCH.store(true, Ordering::Relaxed);
}

/// Whether this board is node-p4-poe. Known once [`crate::ethernet::init`]
/// has returned; `false` before.
#[must_use]
pub fn is_node_p4_poe() -> bool {
    HAS_SWITCH.load(Ordering::Relaxed)
}

/// The board, as the console names it. Known once
/// [`crate::ethernet::init`] has returned.
#[must_use]
pub fn name() -> &'static str {
    if is_node_p4_poe() {
        "Skipper node-p4-poe Rev A"
    } else {
        "Waveshare ESP32-P4-ETH"
    }
}

/// The peripherals the Ethernet bring-up takes, moved out of
/// `esp_hal::Peripherals` by the binary.
pub struct EthPins {
    pub eth: ETH<'static>,
    /// `REF_CLK` in, from the PHY or the switch.
    pub ref_clk: GPIO50<'static>,
    pub rxd0: GPIO29<'static>,
    pub rxd1: GPIO30<'static>,
    pub rx_dv: GPIO28<'static>,
    pub txd0: GPIO34<'static>,
    pub txd1: GPIO35<'static>,
    pub tx_en: GPIO49<'static>,
    pub mdc: GPIO31<'static>,
    pub mdio: GPIO52<'static>,
    /// Reset of the PHY or the switch, active low.
    pub phy_reset: GPIO51<'static>,
}

/// What node-p4-poe has beside its Ethernet. On the Waveshare board this
/// pin is not ours, so it is driven only once [`is_node_p4_poe`] is true.
pub struct NodeP4PoePins {
    /// The green status light, lit when low.
    pub status_led: GPIO7<'static>,
}

/// The node's MAC address: the factory one from efuse, which is what the
/// switch and the DHCP server will remember this board by.
#[must_use]
pub fn mac_address() -> [u8; 6] {
    // ESP-IDF derives the Ethernet MAC from the base one (base + 3); the
    // base itself is unique per chip and good enough for one interface.
    let mac = esp_hal::efuse::base_mac_address();
    let mut out = [0u8; 6];
    out.copy_from_slice(mac.as_bytes());
    out
}

/// A serial for the originator side of CIP connections (the target keys a
/// connection on serial, vendor and originator serial): the low four bytes
/// of the MAC, which differ between two boards on one bench.
#[must_use]
pub fn originator_serial(mac: [u8; 6]) -> u32 {
    u32::from_le_bytes([mac[5], mac[4], mac[3], mac[2]])
}
