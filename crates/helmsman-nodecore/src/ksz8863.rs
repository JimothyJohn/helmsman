//! The Ethernet switch on the node-p4-poe board (Microchip KSZ8863RLLI),
//! as far as the node needs it: whether it is there, and whether a cable
//! has a link.
//!
//! The switch is not a PHY. The P4's MAC talks RMII to its third port,
//! which stays at 100 Mb/s full duplex whatever is plugged into the jack:
//! register 6 comes out of reset with bit 6 (half duplex) and bit 4
//! (10 Mb/s) clear (KSZ8863 DS00002335B, Table 4-6, p. 43). The switch
//! stores each frame and sends it on at the partner's speed. So the MAC
//! must never follow a jack's negotiated speed, as it does behind a PHY: a
//! 10 Mb/s or half-duplex partner would cut the node off from its own
//! switch.
//!
//! Each jack has a PHY inside the chip that answers the ordinary
//! management registers, at address 1 for port 1 and 2 for port 2
//! (section 4.1, p. 36). Nothing is written to them: auto-negotiation is
//! on after reset (register 0 bit 12, p. 37).

/// The management addresses of the two jacks' PHYs.
pub const PORTS: [u8; 2] = [1, 2];

/// Basic status (register 1), and its link bit.
const STATUS: u8 = 1;
const LINK_UP: u16 = 1 << 2;
/// The identifier registers, and what the chip answers there (p. 38).
const ID_HIGH: u8 = 2;
const ID_LOW: u8 = 3;
const KSZ8863_HIGH: u16 = 0x0022;
const KSZ8863_LOW: u16 = 0x1430;
/// The low four bits of an identifier are the chip's revision (IEEE 802.3
/// clause 22.2.4.3.1), so they are not compared.
const REVISION: u16 = 0x000F;

/// Whether the switch is on the management bus: both its ports answer with
/// its identifier. `read` is `(address, register)`.
pub fn is_present(mut read: impl FnMut(u8, u8) -> u16) -> bool {
    PORTS
        .iter()
        .all(|&port| read(port, ID_HIGH) == KSZ8863_HIGH && read(port, ID_LOW) & !REVISION == KSZ8863_LOW)
}

/// Whether either jack has a link. Negotiation need not have completed: a
/// partner with a fixed speed never negotiates, and the switch works with
/// it all the same.
pub fn link_up(mut read: impl FnMut(u8, u8) -> u16) -> bool {
    PORTS.iter().any(|&port| read(port, STATUS) & LINK_UP != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port 1's and port 2's basic status on a chip with the datasheet's
    /// identifier, revision 1.
    fn chip(status: [u16; 2]) -> impl FnMut(u8, u8) -> u16 {
        move |port, reg| match (port, reg) {
            (1 | 2, 1) => status[usize::from(port) - 1],
            (1 | 2, 2) => 0x0022,
            (1 | 2, 3) => 0x1431,
            _ => 0xFFFF,
        }
    }

    /// The capability bits that are always set, with no link.
    const IDLE: u16 = 0x7808;

    #[test]
    fn the_switch_is_recognised_whatever_its_revision() {
        assert!(is_present(chip([IDLE, IDLE])));
    }

    #[test]
    fn a_board_with_one_phy_is_not_the_switch() {
        // Another maker's PHY at address 1, nobody at 2.
        let other = |port: u8, reg: u8| match (port, reg) {
            (1, 2) => 0x1234,
            (1, 3) => 0x5678,
            _ => 0xFFFF,
        };
        assert!(!is_present(other));
        // A lone Microchip PHY with the switch's identifier.
        let mut one = chip([IDLE, IDLE]);
        assert!(!is_present(|port, reg| if port == 1 {
            one(1, reg)
        } else {
            0xFFFF
        }));
    }

    #[test]
    fn a_dead_bus_is_not_the_switch() {
        assert!(!is_present(|_, _| 0xFFFF));
        assert!(!is_present(|_, _| 0));
    }

    #[test]
    fn either_jack_gives_a_link() {
        assert!(!link_up(chip([IDLE, IDLE])));
        assert!(link_up(chip([IDLE | 0x24, IDLE])));
        assert!(link_up(chip([IDLE, IDLE | 0x24])));
    }

    #[test]
    fn a_partner_that_does_not_negotiate_still_has_a_link() {
        // Link up (bit 2) with auto-negotiation not complete (bit 5 clear).
        assert!(link_up(chip([IDLE | 0x04, IDLE])));
    }
}
