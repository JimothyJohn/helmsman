//! The node (docs/EDGE.md Phase 4): settings on flash, a fixed scan of the
//! deployed program, the remote block on its own I/O task, the box API
//! subset on the settings' port for the canvas, the site beacon, and a
//! report line every 10 s over serial and UDP.
//!
//! First boot: nothing on flash, so the node writes the factory record and
//! answers at 192.168.127.250/16 with no program and no token. Its page
//! (`http://192.168.127.250:8080/`) sets the name, site, address and token;
//! a deploy is `PUT /api/modules/{name}` with the ST source and the token
//! as a bearer. Build-time: `E1213_ADDR` (the block), `NODE_SEED_CHASE=1`
//! (write the chase program to flash, stopped, on a node that never had
//! one, for the bench).
//!
//! No boot starts the program: after a power-on, a planned restart or a
//! crash the stored program is loaded and shown stopped until Run, Restart
//! or a deploy (helmsman-nodecore's `runstate` and `sequence`).
//!
//! Power rule, until the board's PoE isolation is known: never USB and the
//! Ethernet cable together (the POE-ISO is isolated; the POE2 is not).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use core::cell::RefCell;
use core::time::Duration as CoreDuration;

use embassy_executor::Spawner;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, IpEndpoint, Ipv4Address, Ipv4Cidr, StaticConfigV4};
use embassy_sync::blocking_mutex::Mutex;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_alloc as _;
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::rng::{Rng, TrngSource};
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;
use esp_storage::FlashStorage;
use helmsman_iec::{Image, ImageSizes, Program, compile};
use helmsman_node::state::{self, IO_BYTES, Job, Live, PointNames, Shared};
use helmsman_node::{beacon, ethernet, flash, io, server};
use helmsman_nodecore::api::State;
use helmsman_nodecore::iomap::{self, IoMap, StoredMap};
use helmsman_nodecore::outputs::Outputs;
use helmsman_nodecore::pace;
use helmsman_nodecore::program::{self as record, Found};
use helmsman_nodecore::restart;
use helmsman_nodecore::runstate::{self, Boot, OnFlash};
use helmsman_nodecore::sequence::{Compiled, Done, Sequence, Step as Next, Ticket, What};
use helmsman_nodecore::settings::{Net, Settings};
use helmsman_nodecore::zeros::{Kind, Zeros};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!(
    env!("CARGO_PKG_VERSION"),
    env!("CARGO_PKG_NAME"),
    esp_bootloader_esp_idf::BUILD_TIME,
    esp_bootloader_esp_idf::BUILD_DATE,
    esp_bootloader_esp_idf::ESP_IDF_COMPATIBLE_VERSION,
    esp_bootloader_esp_idf::MMU_PAGE_SIZE,
    0,
    u16::MAX,
    esp_bootloader_esp_idf::SECURE_VERSION
);

/// The main stack is what the linker leaves above .bss, and the task pools
/// sit at the very top of .bss: at 112 KiB of heap the node's stack was
/// 42 KiB and compiling the program at boot overran it by a few hundred
/// bytes, which flipped the network tasks' state to "spawned" so the first
/// spawn failed Busy (2026-11-08, three flashes). 96 KiB leaves about
/// 58 KiB of stack; the heap peaked at 162 KiB of the 192 KiB that remain.
const HEAP_SIZE: usize = 96 * 1024;
const DRAM2_HEAP_SIZE: usize = 96 * 1024;

/// The remote block the factory map names (the stored map wins once one
/// is saved, card node-io-map).
const E1213_ADDR: &str = match option_env!("E1213_ADDR") {
    Some(a) => a,
    None => "192.168.3.60",
};
const E1213_PORT: u16 = 502;
const SEED_CHASE: bool = option_env!("NODE_SEED_CHASE").is_some();

const SCAN: Duration = Duration::from_millis(10);
/// How long a save's reply gets to leave before the node restarts.
const FLUSH_WAIT: Duration = Duration::from_secs(1);
const REPORT_EVERY: Duration = Duration::from_secs(10);
const SIZES: ImageSizes = ImageSizes { i: 32, q: 32, m: 64 };

/// The bench program: a one-of-three chase on DO-00..02 every 500 ms.
const CHASE: &str = "
PROGRAM chase
VAR
  tick : TON;
  step : INT;
  di0 AT %IX0.0 : BOOL;
  di1 AT %IX0.1 : BOOL;
  di2 AT %IX0.2 : BOOL;
  do0 AT %QX0.0 : BOOL;
  do1 AT %QX0.1 : BOOL;
  do2 AT %QX0.2 : BOOL;
  seen AT %QX1.0 : BOOL;
END_VAR
  tick(IN := NOT tick.Q, PT := T#500ms);
  IF tick.Q THEN
    step := step + 1;
    IF step > 2 THEN step := 0; END_IF;
  END_IF;
  do0 := step = 0;
  do1 := step = 1;
  do2 := step = 2;
  seen := (di0 = do0) AND (di1 = do1) AND (di2 = do2);
END_PROGRAM
";

static SHARED: StaticCell<Shared> = StaticCell::new();
static NAMES: StaticCell<PointNames> = StaticCell::new();
static SETTINGS: StaticCell<Settings> = StaticCell::new();
static STORE: StaticCell<server::StoreCell> = StaticCell::new();
static CTX: StaticCell<server::Ctx> = StaticCell::new();
static LOG_RX_META: StaticCell<[PacketMetadata; 1]> = StaticCell::new();
static LOG_TX_META: StaticCell<[PacketMetadata; 2]> = StaticCell::new();
static LOG_RX: StaticCell<[u8; 64]> = StaticCell::new();
static LOG_TX: StaticCell<[u8; 512]> = StaticCell::new();

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_alloc::heap_allocator!(size: HEAP_SIZE);
    esp_alloc::heap_allocator!(#[unsafe(link_section = ".dram2_uninit")] size: DRAM2_HEAP_SIZE);
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    let timg0 = TimerGroup::new(peripherals.TIMG0);

    println!();
    println!(
        "helmsman-node node ({} {}) on the {}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        helmsman_node::board::BOARD
    );

    let _trng = TrngSource::new(peripherals.RNG, peripherals.ADC1);
    let rng = Rng::new();
    let seed = (u64::from(rng.random()) << 32) | u64::from(rng.random());
    esp_rtos::start(timg0.timer0);

    // Settings and the program, from flash.
    let mut store = match flash::Store::open(FlashStorage::new(peripherals.FLASH)) {
        Ok(s) => Some(s),
        Err(e) => {
            println!("flash: {e}; settings and programs will not persist");
            None
        }
    };
    let settings: &'static Settings = SETTINGS.init(match store.as_mut() {
        Some(s) => flash::boot_settings(s),
        None => Settings::factory(),
    });
    // Why this boot. No boot starts the program whatever the cause; the
    // cause is where an autostart rule would look.
    let cause = restart::cause(restart::Reason::from_code(
        esp_hal::system::reset_reason().map(|r| r as u32),
    ));
    // What this board runs of a map: one Modbus TCP block (`one_block`).
    let found = store.as_ref().map_or(Found::Bad, |s| s.found().clone());
    let saved_map = found.stored().map(|s| s.map.clone()).unwrap_or_default();
    let map_ok = !matches!(iomap::stored_map(&saved_map, true), StoredMap::Unusable(_));
    // A record that says running is written down as stopped before the
    // compile: a crash in it, or any later boot, finds it stopped.
    let early = runstate::before_compile(&found, cause, map_ok);
    if early.write
        && let Some(s) = store.as_mut()
    {
        match s.write_flag(true) {
            Ok(()) => println!("program: written down as stopped before it is loaded"),
            Err(e) => println!("program: could not write it down as stopped ({e})"),
        }
    }
    if SEED_CHASE
        && let Some(s) = store.as_mut()
        && s.found().may_seed()
    {
        // Twice, so the two slots hold two records in a row.
        let seeded = s
            .write_program("chase", CHASE, true)
            .and_then(|()| s.write_program("chase", CHASE, true));
        match seeded {
            Ok(()) => println!("program: chase seeded to flash, stopped"),
            Err(e) => println!("program: chase not kept ({e})"),
        }
    }
    let found = store.as_mut().map_or(Found::Bad, |s| s.reread().clone());
    // The I/O map (card node-io-map): the text kept beside the program,
    // else the factory map at the build-time block address. A saved map
    // this board cannot run makes no device, and nothing starts.
    let factory_host = parse_endpoint(E1213_ADDR, E1213_PORT).map_or([192, 168, 3, 60], |e| match e.addr {
        IpAddress::Ipv4(a) => a.octets(),
    });
    let saved_map = found.stored().map(|s| s.map.clone()).unwrap_or_default();
    let mut map_error = None;
    let map = match iomap::stored_map(&saved_map, true) {
        StoredMap::Factory => {
            println!("io map: none on flash; the factory map ({E1213_ADDR}, di0..7, do0..3)");
            IoMap::factory(factory_host, "rio")
        }
        StoredMap::Runs(m) => m,
        StoredMap::Unusable(why) => {
            println!(
                "io map: the saved list cannot run here ({why}); no device, and nothing starts until another list is saved"
            );
            map_error = Some(why);
            IoMap {
                devices: alloc::vec::Vec::new(),
                points: alloc::vec::Vec::new(),
                shares: alloc::vec::Vec::new(),
                text: saved_map.clone(),
            }
        }
    };
    let block_map = if map_error.is_none() {
        let Ok(b) = map.one_block() else {
            halt("the factory map is not a one-block map").await
        };
        println!(
            "io map: {} at {}.{}.{}.{}:{} unit {}, {} inputs, {} coils",
            b.device,
            b.host[0],
            b.host[1],
            b.host[2],
            b.host[3],
            b.port,
            b.unit,
            b.input_count(),
            b.coil_count()
        );
        Some(b)
    } else {
        None
    };
    let names: &'static PointNames = NAMES.init(
        block_map
            .as_ref()
            .map_or_else(PointNames::default, PointNames::of),
    );
    let mut program: Option<(String, String, Program)> = None;
    match found.stored().filter(|s| !s.source.trim().is_empty()) {
        Some(stored) if map_error.is_none() => match compile(&stored.source, SIZES) {
            Ok(p) => {
                println!(
                    "program: {} ({} bytes) from flash slot {:?}, stopped",
                    stored.name,
                    stored.source.len(),
                    stored.slot
                );
                program = Some((stored.name.clone(), stored.source.clone(), p));
            }
            Err(diags) => {
                println!("program: the stored program no longer compiles:");
                for d in &diags {
                    println!("  {}: {}", d.pos, d.msg);
                }
            }
        },
        Some(_) => println!("program: not loaded while the list cannot run here"),
        None => println!("program: none; deploy one with PUT /api/modules/{{name}}"),
    }
    let steps = Sequence::boot(
        &found,
        Boot {
            loads: program.is_some(),
            map_ok: map_error.is_none(),
            cause,
            was_running: early.was_running,
        },
    );
    let block = block_map.as_ref().map(|b| {
        (
            IpEndpoint::new(
                IpAddress::Ipv4(Ipv4Address::new(b.host[0], b.host[1], b.host[2], b.host[3])),
                b.port,
            ),
            b.unit,
            b.input_count(),
            b.coil_count(),
        )
    });
    let store: &'static server::StoreCell = STORE.init(embassy_sync::mutex::Mutex::new(RefCell::new(store)));

    let shared: &'static Shared = SHARED.init(Mutex::new(RefCell::new(state::Live::default())));
    state::with(shared, |live| {
        if let (Some(b), Some((at, ..))) = (&block_map, &block) {
            live.device.name.clone_from(&b.device);
            live.device.address = alloc::format!("{at}");
        }
        live.io_map.clone_from(&map.text);
        live.out = Outputs::new(alloc::vec::Vec::new());
        live.zeros = Zeros::new(&match block {
            Some((.., 0)) => alloc::vec![Kind::NoOutputs],
            Some(_) => alloc::vec![Kind::Answers],
            None => alloc::vec::Vec::new(),
        });
        live.map_error = map_error;
        live.steps = Some(steps);
        if let Some((name, source, p)) = &program {
            live.module.name.clone_from(name);
            live.module.source.clone_from(source);
            live.module.state = Some(State::Stopped);
            live.module.signals = state::signals_of(p, &[0; IO_BYTES], &[0; IO_BYTES], names);
        }
    });

    // What the boot still has to write down (a record in doubt, a stored
    // program that did not load), before the network.
    let mut runner = Runner {
        shared,
        store,
        program: None,
        waiting: None,
        before: None,
        boot_list: saved_map.clone(),
        frame_failed: false,
    };
    if let Some((_, _, p)) = program {
        runner.load(p);
    }
    let boot_steps = Instant::now();
    while boot_steps.elapsed() < Duration::from_secs(3) {
        if runner.drive() {
            continue;
        }
        if runner.waiting.is_none() {
            break;
        }
        Timer::after(Duration::from_millis(10)).await;
    }

    // The network, as the settings say.
    let addressing = match settings.net {
        Net::Dhcp => ethernet::Addressing::Dhcp,
        Net::Static { ip, prefix, gateway } =>
        {
            #[allow(clippy::default_trait_access)]
            ethernet::Addressing::Static(StaticConfigV4 {
                address: Ipv4Cidr::new(Ipv4Address::new(ip[0], ip[1], ip[2], ip[3]), prefix),
                gateway: (gateway != [0; 4])
                    .then(|| Ipv4Address::new(gateway[0], gateway[1], gateway[2], gateway[3])),
                dns_servers: Default::default(),
            })
        }
    };
    let phy_power = Output::new(peripherals.GPIO12, Level::Low, OutputConfig::default());
    let (stack, net_runner, emac_ptr) = match ethernet::init(phy_power, seed) {
        Ok(parts) => parts,
        Err(e) => halt(&alloc::format!("ethernet init failed: {e:?}")).await,
    };
    let mac = helmsman_node::board::ethernet_mac(esp_hal::efuse::Efuse::mac_address());
    // A spawn that fails must say so: an ignored one looks like a hang.
    spawner
        .spawn(ethernet::eth_net_task(net_runner))
        .expect("spawn net task");
    spawner
        .spawn(ethernet::eth_link_task(emac_ptr))
        .expect("spawn link task");
    spawner
        .spawn(ethernet::eth_dhcp_task(stack, emac_ptr, addressing))
        .expect("spawn address task");

    println!("waiting for the link...");
    let waited = Instant::now();
    loop {
        if embassy_time::with_timeout(Duration::from_secs(5), stack.wait_config_up())
            .await
            .is_ok()
        {
            break;
        }
        println!(
            "still waiting for the link after {} s (link {})",
            waited.elapsed().as_secs(),
            if stack.is_link_up() { "up" } else { "down" }
        );
    }
    if let Some(cfg) = stack.config_v4() {
        println!("address {}; API on port {}", cfg.address, settings.api_port);
    }

    // The tasks: the block (as the map says; none on a list this board
    // cannot run), the server (two connections), the beacon.
    if let Some((at, unit, input_count, coil_count)) = block {
        spawner
            .spawn(io::io_task(stack, at, unit, input_count, coil_count, shared))
            .ok();
    }
    let ctx: &'static server::Ctx = CTX.init(server::Ctx {
        shared,
        settings,
        store,
        mac,
        board: helmsman_node::board::BOARD,
        heap_size: HEAP_SIZE + DRAM2_HEAP_SIZE,
        scan_ms: 10.0,
        sizes: SIZES,
    });
    spawner.spawn(server::http_task(stack, ctx)).ok();
    spawner.spawn(server::http_task(stack, ctx)).ok();
    if !settings.site.is_empty() {
        spawner
            .spawn(beacon::beacon_task(
                stack,
                settings,
                shared,
                mac,
                helmsman_node::board::BOARD,
                ctx.heap_size,
                10.0,
            ))
            .ok();
    }

    // The report line's UDP socket, if the settings name a sink.
    let sink = settings.log_sink.map(|(ip, port)| {
        IpEndpoint::new(
            IpAddress::Ipv4(Ipv4Address::new(ip[0], ip[1], ip[2], ip[3])),
            port,
        )
    });
    let mut log = UdpSocket::new(
        stack,
        LOG_RX_META.init([PacketMetadata::EMPTY; 1]),
        LOG_RX.init([0; 64]),
        LOG_TX_META.init([PacketMetadata::EMPTY; 2]),
        LOG_TX.init([0; 512]),
    );
    let _ = log.bind(0);

    // The scan loop: the steps a request needs, then the scan while the
    // step machine says the program runs. Paced by `pace::next`, so a
    // late scan is followed by the next due one, not by a burst.
    let mut image = Image::new(SIZES);
    let start = Instant::now();
    let period_us = SCAN.as_micros();
    let mut due_us = start.as_micros() + period_us;
    let mut last_report = start;
    let mut scan_count: u64 = 0;
    loop {
        Timer::at(Instant::from_micros(due_us)).await;
        let t0 = Instant::now();
        let deadline = Instant::from_micros(due_us);
        let late_us = u32::try_from(t0.saturating_duration_since(deadline).as_micros()).unwrap_or(u32::MAX);
        let was_late = t0 > deadline + SCAN;

        // What the requests need done: a compile or a flash write stalls
        // this scan, the rest takes no time.
        for _ in 0..8 {
            if !runner.drive() {
                break;
            }
        }

        let scans = state::with(shared, |live| live.steps.as_ref().is_some_and(Sequence::scans));
        if let Some(p) = runner.program.as_mut().filter(|_| scans) {
            let (inputs, scan) = state::with(shared, |live| {
                let scan = live.out.begin(&mut image.q, &mut image.m);
                (live.inputs, scan)
            });
            image.i[..IO_BYTES].copy_from_slice(&inputs);
            let now = CoreDuration::from_micros(start.elapsed().as_micros());
            let result = p.scan_at(&mut image, now);
            let exec_us = u32::try_from(t0.elapsed().as_micros()).unwrap_or(u32::MAX);
            scan_count += 1;
            let outputs: [u8; IO_BYTES] = image.q[..IO_BYTES].try_into().unwrap_or([0; IO_BYTES]);
            let refresh = scan_count.is_multiple_of(10);
            let signals = refresh.then(|| state::signals_of(p, &inputs, &outputs, names));
            let faulted = result.as_ref().err().map(|f| alloc::format!("{f}"));
            let next = pace::next(period_us, due_us, Instant::now().as_micros());
            state::with(shared, |live| {
                live.module.scans += 1;
                live.module.exec.push(exec_us);
                live.module.lateness.push(late_us);
                if was_late {
                    live.module.late += 1;
                    live.module.last_overrun = Some(t0);
                }
                if t0.elapsed() > SCAN || next.missed > 0 {
                    live.module.over += 1;
                }
                if let Some(text) = &faulted {
                    // Stopped, zeroed and written down as stopped.
                    live.module.state = Some(State::Faulted(text.clone()));
                    live.out.zero();
                    live.zeros.begin(Instant::now().as_millis());
                    if let Some(s) = live.steps.as_mut() {
                        s.fault();
                    }
                } else {
                    live.out.publish(scan, &outputs, |_| {});
                }
                if let Some(s) = signals {
                    live.module.signals = s;
                    live.seq += 1;
                    live.at = Some(t0);
                }
            });
            if let Some(text) = faulted {
                println!("fault: {text}");
            }
            due_us = next.at_us;
        } else {
            if scan_count.is_multiple_of(10) {
                state::with(shared, |live| {
                    live.seq += 1;
                    live.at = Some(t0);
                });
            }
            scan_count += 1;
            due_us = pace::next(period_us, due_us, Instant::now().as_micros()).at_us;
        }

        if last_report.elapsed() >= REPORT_EVERY {
            last_report = Instant::now();
            let (link_up, ip) = match stack.config_v4() {
                Some(cfg) => (true, Some(cfg.address.address().octets())),
                None => (stack.is_link_up(), None),
            };
            let line = state::with(shared, |live| {
                live.link_up = link_up;
                live.ip = ip;
                alloc::format!(
                    "up {}s {} scans {} late {} over {} exec max {} us device {} heap used {} B peak {} B",
                    start.elapsed().as_secs(),
                    if live.module.state.is_some() {
                        live.module.name.as_str()
                    } else {
                        "no program"
                    },
                    live.module.scans,
                    live.module.late,
                    live.module.over,
                    live.module.exec.spread().map_or(0.0, |s| s.max),
                    match live.device.up {
                        Some(true) => "up",
                        Some(false) => "down",
                        None => "?",
                    },
                    esp_alloc::HEAP.used(),
                    esp_alloc::HEAP.stats().max_usage,
                )
            });
            println!("{line}");
            if let Some(to) = sink {
                // Never holds the scan up: a line that cannot go at once
                // is dropped (U11).
                let _ = with_timeout(Duration::from_millis(1), log.send_to(line.as_bytes(), to)).await;
            }
        }
    }
}

/// A step that has to wait: the zeros on their way to the block, a reply
/// on its way out, or the flash store while a request holds it.
#[derive(Clone, Copy)]
enum Wait {
    Zeros,
    Flush(Instant),
    Again(Next),
}

/// Carries out the steps [`Sequence::poll`] gives, between scans, and owns
/// the loaded program.
struct Runner {
    shared: &'static Shared,
    store: &'static server::StoreCell,
    program: Option<Program>,
    waiting: Option<Wait>,
    /// The name and source of the program loaded before the deploy under
    /// way, which a Restore loads again.
    before: Option<(String, String)>,
    /// The list text stored when this boot loaded its list: the list every
    /// program loaded until the next restart runs with.
    boot_list: String,
    /// A request's frame write failed since the last Restore: the Restore
    /// settles whether flash still holds what it loads.
    frame_failed: bool,
}

impl Runner {
    fn load(&mut self, p: Program) {
        state::with(self.shared, |live| live.out.load(0, 0));
        self.program = Some(p);
    }

    fn done(&self, done: Done) {
        state::with(self.shared, |live| {
            if let Some(s) = live.steps.as_mut() {
                s.done(done);
            }
        });
    }

    /// Carries out one step; false when there is none to take now.
    fn drive(&mut self) -> bool {
        let now = Instant::now();
        match self.waiting {
            Some(Wait::Zeros) => {
                if !state::with(self.shared, |live| live.zeros.over(now.as_millis())) {
                    return false;
                }
                self.waiting = None;
                self.done(Done::Zeros);
                return true;
            }
            Some(Wait::Flush(since)) => {
                if !state::with(self.shared, |live| live.flushed) && since.elapsed() < FLUSH_WAIT {
                    return false;
                }
                self.waiting = None;
                self.done(Done::Flushed);
                return true;
            }
            Some(Wait::Again(step)) => {
                self.waiting = None;
                self.slow(step);
                // Still busy: nothing more to do this tick.
                return self.waiting.is_none();
            }
            None => {}
        }
        let step = state::with(self.shared, |live| {
            let step = live.steps.as_mut()?.poll()?;
            match step {
                Next::Zero => {
                    live.out.zero();
                    live.zeros.begin(now.as_millis());
                    if live.module.state == Some(State::Running) {
                        live.module.state = Some(State::Stopped);
                    }
                }
                Next::Start { reset } => {
                    if reset {
                        live.out.restart();
                    }
                    live.module.state = Some(State::Running);
                }
                Next::Reset => {
                    println!("restarting, stopped on flash");
                    esp_hal::system::software_reset();
                }
                _ => {}
            }
            Some(step)
        });
        let Some(step) = step else { return false };
        match step {
            Next::Zero | Next::Reset => {}
            Next::AwaitZeros => self.waiting = Some(Wait::Zeros),
            Next::Flush => self.waiting = Some(Wait::Flush(now)),
            Next::Start { reset } => {
                if reset && let Some(p) = self.program.as_mut() {
                    p.reset();
                }
                println!("program: running");
            }
            // This board takes no update (the router refuses one first).
            Next::Fetch(_) => state::with(self.shared, |live| {
                if let Some(s) = live.steps.as_mut() {
                    s.fetched(false);
                }
            }),
            Next::Compile(_) | Next::Restore | Next::Write { .. } | Next::Change(_) => self.slow(step),
        }
        true
    }

    /// The steps that take the flash store or the heap; a store busy with
    /// a request is tried again next tick.
    fn slow(&mut self, step: Next) {
        let Ok(guard) = self.store.try_lock() else {
            self.waiting = Some(Wait::Again(step));
            return;
        };
        let done = match step {
            Next::Compile(t) => Done::Compiled(self.compile(t)),
            Next::Restore => self.restore(&guard),
            Next::Write { what, stopped } => Done::Wrote(self.write(&guard, what, stopped)),
            Next::Change(t) => Done::Changed(self.change(&guard, t)),
            _ => return,
        };
        drop(guard);
        self.done(done);
    }

    fn compile(&mut self, t: Ticket) -> Compiled {
        let Some(j) = state::with(self.shared, |live| job(live, t)) else {
            return Compiled::Refused {
                restored: self.program.is_some(),
            };
        };
        let (name, source, map_text, with_map) = match j {
            Job::Deploy { name, source } => {
                let text = state::with(self.shared, |live| live.io_map.clone());
                (name, source, text, false)
            }
            Job::DeployMap { name, source, map } => (name, source, map, true),
            Job::Map(_) | Job::Settings(_) => {
                return Compiled::Refused {
                    restored: self.program.is_some(),
                };
            }
        };
        let (old_name, old_source) = state::with(self.shared, |live| {
            let loaded = live.module.state.is_some();
            (
                live.module.name.clone(),
                if loaded {
                    live.module.source.clone()
                } else {
                    String::new()
                },
            )
        });
        self.before = (!old_source.trim().is_empty()).then(|| (old_name, old_source.clone()));
        self.frame_failed = false;
        // Free the loaded program first: one compiled program and one
        // compile peak at a time is all this heap holds (2026-11-08).
        self.program = None;
        let fits = || {
            if record::fits(&name, &source, &map_text).is_ok() {
                Compiled::Fits
            } else {
                Compiled::TooBig
            }
        };
        match compile(&source, SIZES) {
            // A new list's program runs only after the restart that loads
            // the list; this one is dropped.
            Ok(p) if with_map => {
                drop(p);
                println!("deploy with a new list: {name} compiles; it runs after the restart");
                fits()
            }
            Ok(p) => {
                self.load(p);
                state::with(self.shared, |live| {
                    live.module.name.clone_from(&name);
                    live.module.source.clone_from(&source);
                    live.module.state = Some(State::Stopped);
                    live.module.scans = 0;
                    live.module.late = 0;
                    live.module.over = 0;
                    live.module.last_overrun = None;
                    live.module.exec = state::Ring::default();
                    live.module.lateness = state::Ring::default();
                });
                println!("deployed: {name}");
                fits()
            }
            Err(diags) => {
                let errors: alloc::vec::Vec<String> = diags
                    .iter()
                    .map(|d| alloc::format!("{}: {}", d.pos, d.msg))
                    .collect();
                println!("deploy refused: {} error(s)", errors.len());
                state::with(self.shared, |live| {
                    // A reply that timed out never takes its errors back:
                    // only the last few are kept.
                    if live.refused.len() >= 4 {
                        live.refused.remove(0);
                    }
                    live.refused.push((t, errors));
                });
                // Back to what was loaded, if it still compiles.
                if !old_source.trim().is_empty()
                    && let Ok(p) = compile(&old_source, SIZES)
                {
                    self.load(p);
                }
                Compiled::Refused {
                    restored: self.program.is_some(),
                }
            }
        }
    }

    /// The program loaded before the deploy under way, loaded again and
    /// stopped, on the list it ran with. Kept only when flash holds that
    /// same program and list: after a frame that failed but landed, flash
    /// holds the deploy's pair, and its program is never loaded on a list
    /// it was not deployed with.
    fn restore(&mut self, cell: &RefCell<Option<flash::Store>>) -> Done {
        self.program = None;
        let before = self.before.take();
        let failed = core::mem::take(&mut self.frame_failed);
        let Some((name, source)) = before else {
            state::with(self.shared, |live| {
                // Nothing is loaded, and flash may hold a failed frame's
                // program.
                live.diverged |= failed;
                live.module.state = None;
                live.module.name.clear();
                live.module.source.clear();
            });
            println!("program: nothing was loaded before the deploy; none is loaded");
            return Done::Restored {
                loaded: false,
                kept: false,
            };
        };
        let stored = cell.borrow().as_ref().and_then(|s| s.program().cloned());
        let kept = stored
            .as_ref()
            .is_some_and(|s| s.name == name && s.source == source && s.map == self.boot_list);
        // After a failed frame, flash may hold what that frame meant (in one
        // copy) instead of what is loaded now.
        if failed && !kept {
            state::with(self.shared, |live| live.diverged = true);
        }
        if let Ok(p) = compile(&source, SIZES) {
            self.load(p);
            state::with(self.shared, |live| {
                live.module.name.clone_from(&name);
                live.module.source.clone_from(&source);
                live.module.state = Some(State::Stopped);
            });
            if kept {
                println!("program: {name} loaded again, stopped");
            } else {
                println!("program: {name} loaded again, stopped; flash no longer holds it");
            }
            Done::Restored { loaded: true, kept }
        } else {
            state::with(self.shared, |live| {
                live.module.state = None;
                live.module.name.clear();
                live.module.source.clear();
            });
            println!("program: {name} no longer compiles; none is loaded");
            Done::Restored {
                loaded: false,
                kept: false,
            }
        }
    }

    /// Writes a frame, reads both slots back and says what flash holds.
    fn write(&mut self, cell: &RefCell<Option<flash::Store>>, what: What, stopped: bool) -> OnFlash {
        let j = match what {
            What::Stored => None,
            What::Deploy(t) | What::Map(t) | What::DeployMap(t) => {
                state::with(self.shared, |live| job(live, t))
            }
        };
        let mut slot = cell.borrow_mut();
        let Some(s) = slot.as_mut() else {
            return OnFlash {
                ok: false,
                recorded: None,
                kept: false,
            };
        };
        let before = s.program().map(|p| (p.slot, p.seq));
        let diverged = state::with(self.shared, |live| live.diverged);
        let result = match (what, j) {
            (What::Map(_), _) if diverged => {
                println!("flash: list not saved; what is stored differs from what runs since a save failed");
                state::with(self.shared, |live| live.list_refused = true);
                Err(flash::StoreError::Flash)
            }
            (What::Stored, _) => s.write_flag(stopped),
            // Beside the list this boot runs on, never flash's: after a
            // frame that failed but landed, flash may hold a list the
            // program was never loaded with.
            (What::Deploy(_), Some(Job::Deploy { name, source })) => {
                s.write_record(&name, &source, &self.boot_list, stopped)
            }
            (What::Map(_), Some(Job::Map(text))) => s.write_map(&text, stopped),
            (What::DeployMap(_), Some(Job::DeployMap { name, source, map })) => {
                s.write_record(&name, &source, &map, stopped)
            }
            _ => Err(flash::StoreError::NoPartition),
        };
        if let Err(e) = &result {
            println!("flash: not written ({e})");
        }
        let recorded = s.reread().recorded();
        // Kept: flash holds the loaded program with the list it runs on.
        let stored = s
            .program()
            .filter(|p| p.map == self.boot_list)
            .map(|p| (p.name.clone(), p.source.clone()));
        let loaded = self.program.is_some();
        let changed = s.program().map(|p| (p.slot, p.seq)) != before;
        let kept = state::with(self.shared, |live| {
            let kept = loaded
                && stored
                    .as_ref()
                    .is_some_and(|(n, src)| *n == live.module.name && *src == live.module.source);
            // A failed write that still changed the record parts flash
            // from what runs; only a write judged written that leaves flash
            // holding what runs joins them again.
            if result.is_err() && changed && !kept {
                live.diverged = true;
            } else if result.is_ok() && kept {
                live.diverged = false;
            }
            kept
        });
        if result.is_err() && !matches!(what, What::Stored) {
            self.frame_failed = true;
        }
        OnFlash {
            ok: result.is_ok(),
            recorded,
            kept,
        }
    }

    fn change(&self, cell: &RefCell<Option<flash::Store>>, t: Ticket) -> bool {
        match state::with(self.shared, |live| job(live, t)) {
            Some(Job::Settings(settings)) => {
                let written = cell
                    .borrow_mut()
                    .as_mut()
                    .map_or(Err(flash::StoreError::NoPartition), |s| {
                        s.write_settings(&settings)
                    });
                if let Err(e) = &written {
                    println!("settings: not written ({e})");
                }
                written.is_ok()
            }
            _ => false,
        }
    }
}

/// What the request with this ticket carries.
fn job(live: &Live, t: Ticket) -> Option<Job> {
    live.jobs.iter().find(|(k, _)| *k == t).map(|(_, j)| j.clone())
}

/// Prints the reason and stops.
async fn halt(reason: &str) -> ! {
    println!("FATAL: {reason}");
    loop {
        Timer::after(Duration::from_secs(60)).await;
    }
}

/// `a.b.c.d` with `port`.
fn parse_endpoint(addr: &str, port: u16) -> Option<IpEndpoint> {
    let mut octets = [0u8; 4];
    let mut n = 0;
    for part in addr.split('.') {
        if n == 4 {
            return None;
        }
        octets[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then(|| {
        IpEndpoint::new(
            IpAddress::Ipv4(Ipv4Address::new(octets[0], octets[1], octets[2], octets[3])),
            port,
        )
    })
}
