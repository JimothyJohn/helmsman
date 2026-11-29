//! The node (docs/EDGE.md Phase 4): settings on flash, a fixed scan of the
//! deployed program, each device of the I/O map on its own I/O task, the box API
//! subset on the settings' port for the canvas, the site beacon, and a
//! report line every 10 s over serial and UDP.
//!
//! First boot: nothing on flash, so the node writes the factory record and
//! answers at 192.168.127.250/16 with no program and no token. Its page
//! (`http://192.168.127.250:8080/`) sets the name, site, address and token;
//! a deploy is `PUT /api/modules/{name}` with the ST source and the token
//! as a bearer. Build-time: `E1213_ADDR` (the block), `NODE_SEED_CHASE=1`
//! (write the chase program to flash when none is there, for the bench).
//!
//! Power rule, until the Waveshare power-over-Ethernet module's isolation is known: never
//! USB and the Ethernet cable together.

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
use embassy_time::{Duration, Instant, Ticker, Timer};
use esp_alloc as _;
use esp_backtrace as _;
use esp_hal::clock::CpuClock;
use esp_hal::rng::Rng;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;
use esp_storage::FlashStorage;
use helmsman_iec::{Image, ImageSizes, Program, compile};
use helmsman_node_p4::report::parse_endpoint;
use helmsman_node_p4::state::{self, DeviceLive, IO_BYTES, Pending, Shared};
use helmsman_node_p4::{beacon, bind, board, check, ethernet, flash, io, ota, server, share_server};
use helmsman_nodecore::api::State;
use helmsman_nodecore::iomap::{self, IoMap, Share};
use helmsman_nodecore::ioplan::Plan;
use helmsman_nodecore::router::Control;
use helmsman_nodecore::settings::{Net, Settings};
use static_cell::StaticCell;

esp_bootloader_esp_idf::esp_app_desc!();

/// Internal heap. The P4 has 768 KB of SRAM, 440 KB of it the application's;
/// the stack takes what the heap and the statics leave. Sixteen devices' static
/// state (their sockets in `ethernet::RESOURCES`, task futures, buffers) took
/// the main stack from 58 KB to 15 KB, under the 32 KB floor `node-build.sh`
/// holds, so the heap gave 32 KB back (320 KB before: docs/EDGE.md "Sixteen devices").
const HEAP_SIZE: usize = 288 * 1024;

/// The remote block (a settings-record field later).
const E1213_ADDR: &str = match option_env!("E1213_ADDR") {
    Some(a) => a,
    None => "192.168.3.60",
};
const E1213_PORT: u16 = 502;
const SEED_CHASE: bool = option_env!("NODE_SEED_CHASE").is_some();

const SCAN: Duration = Duration::from_millis(10);
/// The bench build (`NODE_BENCH=1` at build time, for
/// scripts/node-capacity-bench.py): the report line comes every second and
/// carries where a scan's time goes over the whole run ([`Bench`]), and goes
/// to `NODE_BENCH_SINK` (`a.b.c.d:port`) when the settings name no sink.
const BENCH: bool = option_env!("NODE_BENCH").is_some();
const BENCH_SINK: Option<&str> = option_env!("NODE_BENCH_SINK");
/// Scans a bench build leaves out after a deploy (3 s).
const BENCH_SETTLE: u32 = 300;
const REPORT_EVERY: Duration = Duration::from_secs(if BENCH { 1 } else { 10 });
/// The image a program is compiled against: the map's whole image each way
/// (`iomap::IMAGE_BYTES`, 192) and 64 bytes of memory.
const SIZES: ImageSizes = ImageSizes {
    i: IO_BYTES,
    q: IO_BYTES,
    m: 64,
};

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

/// The time of one step of the scan over the run, µs.
#[derive(Default, Clone, Copy)]
struct Step {
    sum: u64,
    max: u32,
}

impl Step {
    fn add(&mut self, from: Instant, to: Instant) {
        let us = u32::try_from(to.saturating_duration_since(from).as_micros()).unwrap_or(u32::MAX);
        self.sum += u64::from(us);
        self.max = self.max.max(us);
    }

    /// `mean/max`.
    fn text(&self, scans: u64) -> String {
        alloc::format!("{}/{}", self.sum / scans.max(1), self.max)
    }
}

/// Where the scans of a bench build spent their time since the program
/// was loaded: the newest 128 scans of `/api/modules` cannot say what the
/// worst scan of an hour was, or which step it was in.
#[derive(Default)]
struct Bench {
    scans: u64,
    /// Copying the input image and setting the bound inputs.
    inputs: Step,
    /// The program itself.
    program: Step,
    /// Reading the bound outputs into the image.
    outputs: Step,
    /// Building the signal list (every tenth scan).
    signals: Step,
    /// Publishing the scan's results under the lock.
    publish: Step,
    late_max: u32,
    /// The shortest and longest time from one scan's start to the next.
    gap_min: u32,
    gap_max: u32,
    /// Scans whose start came more than a scan after the one before.
    gaps_over: u32,
    /// Scans that started less than half a scan after the one before:
    /// the ticker catching up after a stall.
    gaps_short: u32,
    last: Option<Instant>,
    /// Scans still to skip: a deploy's compile and its write to flash
    /// stall the scans after it, and those are not the run's.
    settle: u32,
}

impl Bench {
    /// A new run, counted from [`BENCH_SETTLE`] scans after now.
    fn after_deploy() -> Self {
        Self {
            settle: BENCH_SETTLE,
            ..Self::default()
        }
    }

    /// Whether this scan counts.
    fn start(&mut self, t0: Instant, late_us: u32) -> bool {
        if self.settle > 0 {
            self.settle -= 1;
            return false;
        }
        self.scans += 1;
        self.late_max = self.late_max.max(late_us);
        if let Some(last) = self.last {
            let gap = u32::try_from(t0.saturating_duration_since(last).as_micros()).unwrap_or(u32::MAX);
            self.gap_min = if self.gap_min == 0 { gap } else { self.gap_min.min(gap) };
            self.gap_max = self.gap_max.max(gap);
            let scan = u32::try_from(SCAN.as_micros()).unwrap_or(u32::MAX);
            self.gaps_over += u32::from(gap > 2 * scan);
            self.gaps_short += u32::from(gap < scan / 2);
        }
        self.last = Some(t0);
        true
    }

    fn text(&self) -> String {
        alloc::format!(
            " bench scans {} in {} prog {} out {} sig {} pub {} us mean/max, late max {} us, gap {}..{} us, {} over 2 scans, {} under half",
            self.scans,
            self.inputs.text(self.scans),
            self.program.text(self.scans),
            self.outputs.text(self.scans),
            self.signals.text(self.scans),
            self.publish.text(self.scans),
            self.late_max,
            self.gap_min,
            self.gap_max,
            self.gaps_over,
            self.gaps_short,
        )
    }
}

static SHARED: StaticCell<Shared> = StaticCell::new();
static MAP: StaticCell<IoMap> = StaticCell::new();
static PLANS: StaticCell<alloc::vec::Vec<Plan>> = StaticCell::new();
static LINKS: io::Links = io::Links::new();
static IO_CTX: StaticCell<io::Ctx> = StaticCell::new();
static SETTINGS: StaticCell<Settings> = StaticCell::new();
static STORE: StaticCell<server::StoreCell> = StaticCell::new();
static CTX: StaticCell<server::Ctx> = StaticCell::new();
static SHARE_CTX: StaticCell<share_server::Ctx> = StaticCell::new();
static LOG_RX_META: StaticCell<[PacketMetadata; 1]> = StaticCell::new();
static LOG_TX_META: StaticCell<[PacketMetadata; 2]> = StaticCell::new();
static LOG_RX: StaticCell<[u8; 64]> = StaticCell::new();
static LOG_TX: StaticCell<[u8; 512]> = StaticCell::new();

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    esp_alloc::heap_allocator!(size: HEAP_SIZE);
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    // The module's PSRAM as a second heap region: esp-alloc fills the
    // internal region first, so the running program stays in SRAM and a
    // compile that outgrows it spills over instead of panicking.
    esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram);

    println!();
    println!(
        "helmsman-node-p4 node ({} {}) on the {}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        board::BOARD
    );

    let rng = Rng::new();
    let seed = (u64::from(rng.random()) << 32) | u64::from(rng.random());
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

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
    let mut program: Option<(String, String, Program)> = None;
    if let Some(stored) = store.as_ref().and_then(|s| s.program().cloned()) {
        match compile(&stored.source, SIZES) {
            Ok(p) => {
                println!(
                    "program: {} ({} bytes) from flash slot {:?}",
                    stored.name,
                    stored.source.len(),
                    stored.slot
                );
                program = Some((stored.name, stored.source, p));
            }
            Err(diags) => {
                println!("program: the stored program no longer compiles:");
                for d in &diags {
                    println!("  {}: {}", d.pos, d.msg);
                }
            }
        }
    } else if SEED_CHASE {
        if let Ok(p) = compile(CHASE, SIZES) {
            if let Some(s) = store.as_mut() {
                match s.write_program("chase", CHASE) {
                    Ok(()) => println!("program: chase seeded to flash"),
                    Err(e) => println!("program: chase not kept ({e})"),
                }
            }
            program = Some((String::from("chase"), String::from(CHASE), p));
        } else {
            println!("program: the built-in chase does not compile?!");
        }
    } else {
        println!("program: none; deploy one with PUT /api/modules/{{name}}");
    }
    // The I/O map (card node-io-map): the text kept beside the program,
    // else the factory map at the build-time block address.
    let factory_host = parse_endpoint(E1213_ADDR, E1213_PORT).map_or([192, 168, 3, 60], |e| match e.addr {
        IpAddress::Ipv4(a) => a.octets(),
    });
    let stored_map = store
        .as_ref()
        .and_then(|s| s.program().map(|p| p.map.clone()))
        .unwrap_or_default();
    let map = if stored_map.trim().is_empty() {
        println!("io map: none on flash; the factory map ({E1213_ADDR}, di0..7, do0..3)");
        IoMap::factory(factory_host, "rio")
    } else {
        match iomap::parse(&stored_map) {
            Ok(m) => {
                println!(
                    "io map: {} device(s), {} point(s)",
                    m.devices.len(),
                    m.points.len()
                );
                m
            }
            Err(e) => {
                println!("io map: the stored map no longer parses ({e}); the factory map");
                IoMap::factory(factory_host, "rio")
            }
        }
    };
    let map: &'static IoMap = MAP.init(map);
    let shares: &'static [Share] = &map.shares;
    let plans: &'static [Plan] = PLANS.init((0..map.devices.len()).map(|k| map.plan(k)).collect());
    let store: &'static server::StoreCell = STORE.init(embassy_sync::mutex::Mutex::new(RefCell::new(store)));

    let shared: &'static Shared = SHARED.init(Mutex::new(RefCell::new(state::Live::default())));
    // Firmware: this boot counts against a trial, or ends one and resets
    // into the old image (card node-ota). Nothing else has the store yet.
    let (on_trial, ota_line) = match store.try_lock() {
        Ok(guard) => ota::on_boot(&guard, shared),
        Err(_) => (false, String::from("ota: the flash store was busy at boot")),
    };
    println!("{ota_line}");
    state::with(shared, |live| {
        live.devices = map
            .devices
            .iter()
            .map(|d| DeviceLive {
                name: d.id.clone(),
                address: alloc::format!(
                    "{}.{}.{}.{}:{}",
                    d.host[0],
                    d.host[1],
                    d.host[2],
                    d.host[3],
                    d.port
                ),
                ..DeviceLive::default()
            })
            .collect();
        live.io_map.clone_from(&map.text);
        live.shares.clone_from(&map.shares);
        if let Some((name, source, p)) = &program {
            live.module.name.clone_from(name);
            live.module.source.clone_from(source);
            live.module.state = Some(State::Running);
            live.module.signals = state::signals_of(p, map, &[0; IO_BYTES], &[0; IO_BYTES], &[]);
        }
    });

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
    let pins = board::EthPins {
        eth: peripherals.ETH,
        ref_clk: peripherals.GPIO50,
        rxd0: peripherals.GPIO29,
        rxd1: peripherals.GPIO30,
        rx_dv: peripherals.GPIO28,
        txd0: peripherals.GPIO34,
        txd1: peripherals.GPIO35,
        tx_en: peripherals.GPIO49,
        mdc: peripherals.GPIO31,
        mdio: peripherals.GPIO52,
        phy_reset: peripherals.GPIO51,
    };
    let mac = board::mac_address();
    let (stack, runner) = match ethernet::init(pins, addressing, seed).await {
        Ok(parts) => parts,
        Err(e) => halt(&alloc::format!("ethernet init failed: {e:?}")).await,
    };
    match ethernet::net_task(runner) {
        Ok(task) => spawner.spawn(task),
        Err(_) => halt("the network task would not spawn").await,
    }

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

    // The tasks: a link for each device of the map (and the cyclic task
    // if one is EtherNet/IP), the server ([`server::CONNECTIONS`]), the beacon.
    let io_ctx: &'static io::Ctx = IO_CTX.init(io::Ctx {
        shared,
        map,
        plans,
        links: &LINKS,
        mac,
    });
    if let Err(why) = io::spawn_all(spawner, stack, io_ctx) {
        halt(why).await;
    }
    let ctx: &'static server::Ctx = CTX.init(server::Ctx {
        shared,
        settings,
        store,
        mac,
        board: board::BOARD,
        heap_size: HEAP_SIZE,
        scan_ms: 10.0,
        sizes: SIZES,
    });
    match ota::fetch_task(stack, ctx) {
        Ok(t) => spawner.spawn(t),
        Err(_) => halt("the firmware task would not spawn").await,
    }
    match check::check_task(stack, shared, settings) {
        Ok(t) => spawner.spawn(t),
        Err(_) => halt("the check task would not spawn").await,
    }
    if on_trial {
        match ota::confirm_task(ctx) {
            Ok(t) => spawner.spawn(t),
            Err(_) => halt("the confirm task would not spawn").await,
        }
    }
    for _ in 0..server::CONNECTIONS {
        match server::http_task(stack, ctx) {
            Ok(t) => spawner.spawn(t),
            Err(_) => halt("an HTTP task would not spawn").await,
        }
    }
    // The node's own Modbus TCP server: only when the map shares something.
    if shares.is_empty() {
        println!("modbus server: off (the map has no share line)");
    } else {
        let share_ctx: &'static share_server::Ctx = SHARE_CTX.init(share_server::Ctx { shared, shares });
        for _ in 0..share_server::CONNECTIONS {
            match share_server::share_task(stack, share_ctx) {
                Ok(t) => spawner.spawn(t),
                Err(_) => halt("a Modbus server task would not spawn").await,
            }
        }
        println!(
            "modbus server: on, port {}, {} shared value(s)",
            helmsman_nodecore::modbus_server::PORT,
            shares.len()
        );
    }
    if !settings.site.is_empty() {
        match beacon::beacon_task(stack, settings, shared, mac, board::BOARD, ctx.heap_size, 10.0) {
            Ok(t) => spawner.spawn(t),
            Err(_) => halt("the beacon task would not spawn").await,
        }
    }

    // The report line's UDP socket, if the settings name a sink.
    let sink = settings
        .log_sink
        .map(|(ip, port)| {
            IpEndpoint::new(
                IpAddress::Ipv4(Ipv4Address::new(ip[0], ip[1], ip[2], ip[3])),
                port,
            )
        })
        .or_else(|| {
            BENCH_SINK
                .filter(|_| BENCH)
                .and_then(helmsman_node_p4::report::parse_endpoint_port)
        });
    let mut log = UdpSocket::new(
        stack,
        LOG_RX_META.init([PacketMetadata::EMPTY; 1]),
        LOG_RX.init([0; 64]),
        LOG_TX_META.init([PacketMetadata::EMPTY; 2]),
        LOG_TX.init([0; 512]),
    );
    let _ = log.bind(0);
    if let Some(to) = sink {
        let _ = log.send_to(ota_line.as_bytes(), to).await;
    }

    // The scan loop.
    let mut image = Image::new(SIZES);
    let mut running = program.map(|(_, _, p)| p);
    // The ports bound to the map's points by name (bind.rs), once a load.
    let mut binds = running
        .as_ref()
        .map(|p| bind::binds_of(p, map))
        .unwrap_or_default();
    // The same for the map's shares and the program's ports.
    let mut share_binds = running
        .as_ref()
        .map(|p| bind::share_binds_of(p, map))
        .unwrap_or_default();
    publish_share_masks(shared, &share_binds, shares);
    let mut stopped = false;
    let start = Instant::now();
    let mut ticker = Ticker::every(SCAN);
    let mut deadline = start + SCAN;
    let mut last_report = start;
    let mut scan_count: u64 = 0;
    let mut bench = Bench::default();
    loop {
        ticker.next().await;
        let t0 = Instant::now();
        assert!(
            !(ota::BREAK && start.elapsed() > Duration::from_secs(12)),
            "NODE_OTA_BREAK: this image is broken on purpose and never confirms"
        );
        let late_us = u32::try_from(t0.saturating_duration_since(deadline).as_micros()).unwrap_or(u32::MAX);
        let was_late = t0 > deadline + SCAN;
        deadline += SCAN;
        let mut counted = BENCH && bench.start(t0, late_us);

        // What a request asked for.
        let pending = state::with(shared, |live| live.pending.take());
        match pending {
            Some(Pending::Deploy { name, source }) => {
                // Free the running program first: one compiled program and
                // one compile peak at a time is all this heap holds.
                let old_source = state::with(shared, |live| live.module.source.clone());
                running = None;
                let result = match compile(&source, SIZES) {
                    Ok(p) => {
                        binds = bind::binds_of(&p, map);
                        share_binds = bind::share_binds_of(&p, map);
                        publish_share_masks(shared, &share_binds, shares);
                        running = Some(p);
                        stopped = false;
                        state::with(shared, |live| {
                            live.module.name.clone_from(&name);
                            live.module.source = source;
                            live.module.state = Some(State::Running);
                            live.module.scans = 0;
                            live.module.late = 0;
                            live.module.over = 0;
                            live.module.last_overrun = None;
                            live.module.exec = state::Ring::default();
                            live.module.lateness = state::Ring::default();
                        });
                        println!("deployed: {name}");
                        // This scan held the compile: it is not the new run's.
                        bench = Bench::after_deploy();
                        counted = false;
                        Ok(())
                    }
                    Err(diags) => {
                        let errors: alloc::vec::Vec<String> = diags
                            .iter()
                            .map(|d| alloc::format!("{}: {}", d.pos, d.msg))
                            .collect();
                        // Back to what ran, if it still compiles.
                        if !old_source.is_empty() {
                            match compile(&old_source, SIZES) {
                                Ok(p) => {
                                    binds = bind::binds_of(&p, map);
                                    share_binds = bind::share_binds_of(&p, map);
                                    publish_share_masks(shared, &share_binds, shares);
                                    running = Some(p);
                                }
                                Err(_) => state::with(shared, |live| {
                                    live.module.state = Some(State::Faulted(String::from(
                                        "deploy refused and the previous program could not be restored",
                                    )));
                                    live.outputs = [0; IO_BYTES];
                                    bind::clear_share_outputs(&share_binds, shares, &mut live.bank.image);
                                }),
                            }
                        }
                        println!("deploy refused: {} error(s)", errors.len());
                        Err(errors)
                    }
                };
                state::with(shared, |live| live.deployed = Some(result));
            }
            Some(Pending::Control(action)) => {
                let state = match (action, running.as_mut()) {
                    (Control::Stop, Some(_)) => {
                        stopped = true;
                        image.q.fill(0);
                        "stopped"
                    }
                    (Control::Run, Some(_)) => {
                        stopped = false;
                        "running"
                    }
                    (Control::Restart, Some(p)) => {
                        p.reset();
                        image.q.fill(0);
                        stopped = false;
                        "running"
                    }
                    (_, None) => "unknown",
                };
                state::with(shared, |live| {
                    live.controlled = Some(state);
                    live.module.state = match state {
                        "stopped" => Some(State::Stopped),
                        "running" => Some(State::Running),
                        _ => live.module.state.clone(),
                    };
                    if state == "stopped" {
                        live.outputs = [0; IO_BYTES];
                        bind::clear_share_outputs(&share_binds, shares, &mut live.bank.image);
                    }
                });
            }
            None => {}
        }

        if let Some(p) = running.as_mut().filter(|_| !stopped) {
            let (inputs, bank_in) = state::with(shared, |live| (live.inputs, live.bank.image));
            image.i[..IO_BYTES].copy_from_slice(&inputs);
            let now = CoreDuration::from_micros(start.elapsed().as_micros());
            bind::apply_inputs(&binds, p, map, &inputs);
            bind::apply_share_inputs(&share_binds, p, shares, &bank_in);
            let t_program = Instant::now();
            let result = p.scan_at(&mut image, now);
            let t_outputs = Instant::now();
            // The shared outputs are collected outside the lock and moved
            // into the bank in the same short hold as the rest.
            let mut bank_out = [0u8; helmsman_nodecore::iomap::SHARE_BYTES];
            if result.is_ok() {
                bind::apply_outputs(&binds, p, map, &mut image.q[..IO_BYTES]);
                bind::apply_share_outputs(&share_binds, p, shares, &mut bank_out);
            }
            let share_ok = result.is_ok();
            let t_done = Instant::now();
            let exec_us = u32::try_from(t0.elapsed().as_micros()).unwrap_or(u32::MAX);
            scan_count += 1;
            let outputs: [u8; IO_BYTES] = image.q[..IO_BYTES].try_into().unwrap_or([0; IO_BYTES]);
            let refresh = scan_count.is_multiple_of(10);
            let signals = refresh.then(|| {
                let links = state::link_states(shared);
                state::signals_of(p, map, &inputs, &outputs, &links)
            });
            let faulted = result.as_ref().err().map(|f| alloc::format!("{f}"));
            let t_publish = Instant::now();
            state::with(shared, |live| {
                live.module.scans += 1;
                live.module.exec.push(exec_us);
                live.module.lateness.push(late_us);
                if was_late {
                    live.module.late += 1;
                    live.module.last_overrun = Some(t0);
                }
                if t0.elapsed() > SCAN {
                    live.module.over += 1;
                }
                match &faulted {
                    Some(text) => {
                        live.module.state = Some(State::Faulted(text.clone()));
                        live.outputs = [0; IO_BYTES];
                        bind::clear_share_outputs(&share_binds, shares, &mut live.bank.image);
                    }
                    None => live.outputs = outputs,
                }
                if share_ok {
                    bind::publish_share_outputs(&share_binds, shares, &bank_out, &mut live.bank.image);
                }
                if let Some(s) = signals {
                    live.module.signals = s;
                    live.seq += 1;
                    live.at = Some(t0);
                }
            });
            if counted {
                bench.inputs.add(t0, t_program);
                bench.program.add(t_program, t_outputs);
                bench.outputs.add(t_outputs, t_done);
                bench.signals.add(t_done, t_publish);
                bench.publish.add(t_publish, Instant::now());
            }
            if let Some(text) = faulted {
                println!("fault: {text}");
                stopped = true;
            }
        } else if scan_count.is_multiple_of(10) {
            scan_count += 1;
            state::with(shared, |live| {
                live.seq += 1;
                live.at = Some(t0);
            });
        } else {
            scan_count += 1;
        }

        if last_report.elapsed() >= REPORT_EVERY {
            last_report = Instant::now();
            let (link_up, ip) = match stack.config_v4() {
                Some(cfg) => (true, Some(cfg.address.address().octets())),
                None => (stack.is_link_up(), None),
            };
            let mut line = state::with(shared, |live| {
                live.link_up = link_up;
                live.ip = ip;
                alloc::format!(
                    "up {}s {} scans {} late {} over {} exec max {} us devices up {} of {} heap used {} B peak {} B external {} B {}",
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
                    live.devices.iter().filter(|d| d.up == Some(true)).count(),
                    live.devices.len(),
                    state::heap().0,
                    esp_alloc::HEAP.stats().max_usage,
                    state::heap().1.map_or(0, |(_, used)| used),
                    ota::report_text(live),
                )
            });
            if BENCH {
                line.push_str(&bench.text());
            }
            println!("{line}");
            if let Some(to) = sink {
                let _ = log.send_to(line.as_bytes(), to).await;
            }
        }
    }
}

/// Tells the Modbus server which shares a program's ports make writable
/// and which have a variable at all.
fn publish_share_masks(shared: &Shared, binds: &[bind::ShareBind], list: &[Share]) {
    let (writable, bound) = bind::share_masks(binds, list);
    state::with(shared, |live| {
        live.bank.writable = writable;
        live.bank.bound = bound;
    });
}

/// Prints the reason and stops.
async fn halt(reason: &str) -> ! {
    println!("FATAL: {reason}");
    loop {
        Timer::after(Duration::from_secs(60)).await;
    }
}
