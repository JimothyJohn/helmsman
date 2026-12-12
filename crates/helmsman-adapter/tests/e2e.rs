//! Adapter and originator from this repo talking over real loopback
//! sockets: discovery, explicit reads, Class 1 data both ways, timeouts,
//! and garbage on every port.

use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

use helmsman_adapter::device::lock_ref;
use helmsman_adapter::{Adapter, Device, DeviceConfig, ServerConfig};
use helmsman_proto::cip::class;
use helmsman_proto::discover::sweep;
use helmsman_proto::scanner::{Input, IoConfig, IoConnection};
use helmsman_proto::session::Session;
use proptest::prelude::*;

fn start(peer_io_port: u16) -> Adapter {
    let mut cfg = DeviceConfig::opener_sample();
    cfg.initial_watchdog = Duration::from_millis(500);
    Adapter::start(
        Device::new(cfg),
        &ServerConfig {
            bind: Ipv4Addr::LOCALHOST,
            encap_port: 0,
            io_port: 0,
            peer_io_port,
            ..ServerConfig::default()
        },
    )
    .unwrap()
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

/// Waits for `expected` to arrive as input. A wait that runs out fails the
/// test saying it timed out, what each side did and the last input seen,
/// so the failure shows which side went quiet.
fn wait_for_echo(conn: &IoConnection, expected: &[u8], timeout: Duration) -> Input {
    match conn.wait_for_input_eq(expected, timeout) {
        Some(i) if i.data == expected => i,
        _ => panic!(
            "timed out after {timeout:?}: the input {expected:?} never arrived. \
             Packets sent {}, received {}, ignored {}; last input seen {:?}",
            conn.packets_sent(),
            conn.packets_received(),
            conn.packets_ignored(),
            conn.latest_input().map(|i| i.data),
        ),
    }
}

#[test]
fn discovery_and_identity_over_real_sockets() {
    let a = start(1);
    let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let r = sweep(&sock, a.encap_addr(), Duration::from_millis(500)).unwrap();
    assert_eq!(r.found.len(), 1, "{r:?}");
    assert_eq!(r.found[0].identity.product_name, b"OpENer PC");
    assert_eq!(r.found[0].identity.socket_address.port, a.encap_addr().port());

    let mut s = Session::connect(a.encap_addr(), Duration::from_secs(2)).unwrap();
    assert_eq!(
        s.get_attribute_single(class::IDENTITY, 1, 1).unwrap(),
        1u16.to_le_bytes()
    );
    assert_eq!(a.sessions(), 1);
    s.close();
    assert!(wait_until(Duration::from_secs(2), || a.sessions() == 0));
}

/// Scanner output reaches assembly 150 and assembly 100 reaches the
/// scanner, then a `Forward_Close` ends the connection. The inactivity
/// timeout is RPI x 2^(7+2), about 5 s: the data half is not about the
/// timeout, and an 80 ms one let a runner that starved the sender thread for
/// that long between open and the first packet lose the connection, so
/// assembly 150 never got the output (macOS CI, 2026-12-02, PR 707).
#[test]
fn class1_carries_data_both_directions() {
    let scanner_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let a = start(scanner_sock.local_addr().unwrap().port());
    let dev = a.device();
    let mut s = Session::connect(a.encap_addr(), Duration::from_secs(2)).unwrap();
    let mut cfg = IoConfig::exclusive_owner(151, 150, 100, 32, 32, Duration::from_millis(10));
    cfg.timeout_multiplier = 7;
    let conn = IoConnection::open(&mut s, &scanner_sock, a.io_addr(), cfg).unwrap();

    // O->T: scanner output lands in assembly 150.
    conn.set_output(&[0x5A; 32]).unwrap();
    assert!(
        wait_until(Duration::from_secs(10), || lock_ref(&dev).assembly(150)
            == Some(&[0x5A; 32][..])),
        "assembly 150 never got the scanner's output"
    );
    assert!(wait_until(Duration::from_secs(10), || lock_ref(&dev).scanner_running()));

    // T->O: the application writes assembly 100, the scanner sees it.
    lock_ref(&dev).write_assembly(100, &[0xA5; 32]).unwrap();
    let got = wait_for_echo(&conn, &[0xA5; 32], Duration::from_secs(10));
    assert_eq!(got.data, vec![0xA5; 32]);
    assert_eq!(conn.packets_ignored(), 0);

    conn.close(&mut s).unwrap();
    assert_eq!(lock_ref(&dev).connections().len(), 0);
    assert_eq!(lock_ref(&dev).stats.timeouts, 0);
    s.close();
}

/// A connection that stops producing without a `Forward_Close` is timed out
/// at RPI x multiplier (10 ms x 2^3 = 80 ms here) and ownership is dropped.
/// The short watchdog is the point, and a stalled runner cannot fail this
/// test: a connection that is dropped early is timed out all the same.
#[test]
fn class1_without_a_close_times_out_and_can_be_opened_again() {
    let scanner_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let a = start(scanner_sock.local_addr().unwrap().port());
    let dev = a.device();
    let mut s = Session::connect(a.encap_addr(), Duration::from_secs(2)).unwrap();
    let cfg = IoConfig::exclusive_owner(151, 150, 100, 32, 32, Duration::from_millis(10));
    let conn = IoConnection::open(&mut s, &scanner_sock, a.io_addr(), cfg).unwrap();

    drop(conn);
    assert!(
        wait_until(Duration::from_secs(10), || lock_ref(&dev)
            .connections()
            .is_empty()),
        "connection never timed out"
    );
    assert!(!lock_ref(&dev).scanner_running());
    assert_eq!(lock_ref(&dev).stats.timeouts, 1);

    // And it can be opened again. This one is not about the timeout:
    // close stops the sender before the Forward_Close goes out, and a
    // watchdog of 80 ms let a slow machine time it out first, answering
    // "connection not found" (macOS CI, 2026-11-23). Multiplier 7 is about 5 s.
    let mut cfg = IoConfig::exclusive_owner(151, 150, 100, 32, 32, Duration::from_millis(10));
    cfg.timeout_multiplier = 7;
    let conn = IoConnection::open(&mut s, &scanner_sock, a.io_addr(), cfg).unwrap();
    conn.close(&mut s).unwrap();
    assert_eq!(lock_ref(&dev).connections().len(), 0);
    s.close();
}

#[test]
fn garbage_on_every_port_does_not_stop_service() {
    let a = start(1);
    // TCP: a header claiming 65535 bytes then a hang-up; a bad options field; random junk.
    for junk in [
        vec![
            0x6F, 0x00, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        vec![
            0x65, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0,
        ],
        (0..200u8).collect(),
    ] {
        let mut t = TcpStream::connect(a.encap_addr()).unwrap();
        let _ = t.write_all(&junk);
    }
    let u = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    for junk in [vec![], vec![0x63], (0..255u8).collect::<Vec<_>>()] {
        let _ = u.send_to(&junk, a.encap_addr());
        let _ = u.send_to(&junk, a.io_addr());
    }
    // Still serves a well-formed session.
    let mut s = Session::connect(a.encap_addr(), Duration::from_secs(2)).unwrap();
    assert_eq!(
        s.get_attribute_single(class::IDENTITY, 1, 3).unwrap(),
        65001u16.to_le_bytes()
    );
    s.close();
}

#[test]
fn unregistered_session_and_double_register() {
    use helmsman_proto::encap::{Frame, Status};
    use helmsman_proto::explicit;
    use std::io::Read;
    let a = start(1);
    let mut t = TcpStream::connect(a.encap_addr()).unwrap();
    t.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let req = helmsman_proto::cip::Request::get_attribute_single(1, 1, 1);
    t.write_all(&explicit::send_rr_data(0xDEAD, [1; 8], 0, &req))
        .unwrap();
    let mut buf = [0u8; 64];
    let n = t.read(&mut buf).unwrap();
    let (f, _) = Frame::decode(&buf[..n]).unwrap();
    assert_eq!(f.header.status, Status::InvalidSessionHandle as u32);
    assert_eq!(f.header.sender_context, [1; 8]);

    t.write_all(&explicit::register_session([2; 8])).unwrap();
    let n = t.read(&mut buf).unwrap();
    let (f, _) = Frame::decode(&buf[..n]).unwrap();
    assert_eq!(f.header.status, 0);
    t.write_all(&explicit::register_session([3; 8])).unwrap();
    let n = t.read(&mut buf).unwrap();
    let (f, _) = Frame::decode(&buf[..n]).unwrap();
    assert_eq!(
        f.header.status,
        Status::InvalidCommand as u32,
        "second register on one socket"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    /// Arbitrary bytes as an explicit request never panic the device and
    /// always get a reply with the reply bit set.
    #[test]
    fn any_request_bytes_get_a_reply(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
        let mut d = Device::new(DeviceConfig::opener_sample());
        let r = helmsman_adapter::device::handle_bytes(&mut d, &bytes, Ipv4Addr::LOCALHOST, Instant::now());
        prop_assert!(r.service & 0x80 != 0);
    }

    #[test]
    fn any_io_datagram_is_dropped_or_accepted_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..120)) {
        let mut d = Device::new(DeviceConfig::opener_sample());
        let _ = d.on_io_packet(&bytes, Ipv4Addr::LOCALHOST, Instant::now());
    }
}

#[test]
fn adapter_binds_its_documented_defaults() {
    // Not binding them here (they may be taken); just pin the contract.
    let d = ServerConfig::default();
    assert_eq!((d.encap_port, d.io_port, d.peer_io_port), (44818, 2222, 2222));
    let _ = SocketAddrV4::new(Ipv4Addr::LOCALHOST, d.encap_port);
}
