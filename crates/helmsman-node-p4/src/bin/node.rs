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
//! (write the chase program to flash, stopped, on a node that never had
//! one, for the bench).
//!
//! No boot starts the program: after a power-on, a planned restart or a
//! crash the stored program is loaded and shown stopped until Run, Restart
//! or a deploy (helmsman-nodecore's `runstate` and `sequence`).
//!
//! Power rule, until the board's power-over-Ethernet supply has passed an
//! insulation test: never USB and the Ethernet cable together.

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
use esp_hal::rng::Rng;
use esp_hal::timer::timg::TimerGroup;
use esp_println::println;
use esp_storage::FlashStorage;
use helmsman_iec::{Image, ImageSizes, Program, compile};
use helmsman_node_p4::report::parse_endpoint;
use helmsman_node_p4::state::{self, DeviceLive, IO_BYTES, Job, Live, Shared};
use helmsman_node_p4::{beacon, bind, board, check, ethernet, flash, io, led, ota, server, share_server};
use helmsman_nodecore::api::State;
use helmsman_nodecore::iomap::{self, IoMap, Share, StoredMap};
use helmsman_nodecore::ioplan::Plan;
use helmsman_nodecore::outputs::Outputs;
use helmsman_nodecore::pace;
use helmsman_nodecore::program::{self as record, Found};
use helmsman_nodecore::restart;
use helmsman_nodecore::runstate::{self, Boot, OnFlash};
use helmsman_nodecore::sequence::{Compiled, Done, Sequence, Step as Next, Ticket, What};
use helmsman_nodecore::settings::{Net, Settings};
use helmsman_nodecore::zeros::Zeros;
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
/// How long an image on trial waits to restart when it has no network.
const TRIAL_RETRY: Duration = Duration::from_secs(1);
/// How long a save's reply gets to leave before the node restarts.
const FLUSH_WAIT: Duration = Duration::from_secs(1);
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
            self.gap_min = if self.gap_min == 0 {
                gap
            } else {
                self.gap_min.min(gap)
            };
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
        "helmsman-node-p4 node ({} {})",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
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
    // Why this boot. No boot starts the program whatever the cause; the
    // cause is where an autostart rule would look.
    let cause = restart::cause(restart::Reason::from_code(
        esp_hal::system::reset_reason().map(|r| r as u32),
    ));
    let found = store.as_ref().map_or(Found::Bad, |s| s.found().clone());
    let saved_map = found.stored().map(|s| s.map.clone()).unwrap_or_default();
    let map_ok = !matches!(iomap::stored_map(&saved_map, false), StoredMap::Unusable(_));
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
    // this board cannot run makes no devices, and nothing starts.
    let factory_host = parse_endpoint(E1213_ADDR, E1213_PORT).map_or([192, 168, 3, 60], |e| match e.addr {
        IpAddress::Ipv4(a) => a.octets(),
    });
    let saved_map = found.stored().map(|s| s.map.clone()).unwrap_or_default();
    let mut map_error = None;
    let map = match iomap::stored_map(&saved_map, false) {
        StoredMap::Factory => {
            println!("io map: none on flash; the factory map ({E1213_ADDR}, di0..7, do0..3)");
            IoMap::factory(factory_host, "rio")
        }
        StoredMap::Runs(m) => {
            println!(
                "io map: {} device(s), {} point(s)",
                m.devices.len(),
                m.points.len()
            );
            m
        }
        StoredMap::Unusable(why) => {
            println!(
                "io map: the saved list cannot run here ({why}); no devices, and nothing starts until another list is saved"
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
    let mut program: Option<(String, String, Program)> = None;
    let mut uncompiled = false;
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
                uncompiled = true;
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
        live.out = Outputs::new(map.shares.clone());
        live.zeros = Zeros::new(&io::kinds(plans));
        live.map_error = map_error;
        live.steps = Some(steps);
        if let Some((name, source, p)) = &program {
            live.module.name.clone_from(name);
            live.module.source.clone_from(source);
            live.module.state = Some(State::Stopped);
            live.module.signals = state::signals_of(p, map, &[0; IO_BYTES], &[0; IO_BYTES], &[]);
        }
    });

    // What the boot still has to write down (a record in doubt, a stored
    // program that did not load), before the network.
    let mut runner = Runner {
        shared,
        store,
        map,
        shares,
        program: None,
        binds: alloc::vec::Vec::new(),
        share_binds: alloc::vec::Vec::new(),
        waiting: None,
        fresh: false,
        before: None,
        boot_list: saved_map.clone(),
        rule_passed: None,
    };
    state::with(shared, |live| {
        live.boot_list.clone_from(&saved_map);
        live.boot_uncompiled = uncompiled;
    });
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
    let wired = board::NodeP4PoePins {
        status_led: peripherals.GPIO7,
    };
    let mac = board::mac_address();
    let (stack, net_runner) = match ethernet::init(pins, addressing, seed).await {
        Ok(parts) => parts,
        Err(e) if on_trial => {
            // Standing still here would end the trial only after someone
            // had cycled the power three times: restart, so the boots run
            // out and the old image comes back by itself.
            println!("ethernet init failed on a firmware trial: {e:?}; restarting");
            Timer::after(TRIAL_RETRY).await;
            esp_hal::system::software_reset()
        }
        Err(e) => halt(&alloc::format!("ethernet init failed: {e:?}")).await,
    };
    match ethernet::net_task(net_runner) {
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
        board: board::name(),
        heap_size: HEAP_SIZE,
        scan_ms: 10.0,
        sizes: SIZES,
        shares,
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
        match beacon::beacon_task(stack, settings, shared, mac, board::name(), ctx.heap_size, 10.0) {
            Ok(t) => spawner.spawn(t),
            Err(_) => halt("the beacon task would not spawn").await,
        }
    }

    if board::is_node_p4_poe() {
        match led::led_task(wired.status_led, stack, shared) {
            Ok(t) => spawner.spawn(t),
            Err(_) => halt("the status light task would not spawn").await,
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

    // The scan loop: the steps a request needs, then the scan while the
    // step machine says the program runs. Paced by `pace::next`, so a
    // late scan is followed by the next due one, not by a burst.
    let mut image = Image::new(SIZES);
    let start = Instant::now();
    let period_us = SCAN.as_micros();
    let mut due_us = start.as_micros() + period_us;
    let mut last_report = start;
    let mut scan_count: u64 = 0;
    let mut bench = Bench::default();
    loop {
        Timer::at(Instant::from_micros(due_us)).await;
        let t0 = Instant::now();
        assert!(
            !(ota::BREAK && start.elapsed() > Duration::from_secs(12)),
            "NODE_OTA_BREAK: this image is broken on purpose and never confirms"
        );
        let deadline = Instant::from_micros(due_us);
        let late_us = u32::try_from(t0.saturating_duration_since(deadline).as_micros()).unwrap_or(u32::MAX);
        let was_late = t0 > deadline + SCAN;
        let mut counted = BENCH && bench.start(t0, late_us);

        // What the requests need done: a compile or a flash write stalls
        // this scan, the rest takes no time.
        for _ in 0..8 {
            if !runner.drive() {
                break;
            }
        }
        if runner.fresh {
            runner.fresh = false;
            // This scan held the compile: it is not the new run's.
            bench = Bench::after_deploy();
            counted = false;
        }

        let scans = state::with(shared, |live| live.steps.as_ref().is_some_and(Sequence::scans));
        if let Some(p) = runner.program.as_mut().filter(|_| scans) {
            let (inputs, bank_in, scan) = state::with(shared, |live| {
                let scan = live.out.begin(&mut image.q, &mut image.m);
                (live.inputs, live.out.bank.image, scan)
            });
            image.i[..IO_BYTES].copy_from_slice(&inputs);
            let now = CoreDuration::from_micros(start.elapsed().as_micros());
            bind::apply_inputs(&runner.binds, p, map, &inputs);
            bind::apply_share_inputs(&runner.share_binds, p, shares, &bank_in);
            let t_program = Instant::now();
            let result = p.scan_at(&mut image, now);
            let t_outputs = Instant::now();
            // The shared outputs are collected outside the lock and moved
            // into the bank in the same short hold as the rest.
            let mut bank_out = [0u8; helmsman_nodecore::iomap::SHARE_BYTES];
            if result.is_ok() {
                bind::apply_outputs(&runner.binds, p, map, &mut image.q[..IO_BYTES]);
                bind::apply_share_outputs(&runner.share_binds, p, shares, &mut bank_out);
            }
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
            let next = pace::next(period_us, due_us, Instant::now().as_micros());
            let share_binds = &runner.share_binds;
            let t_publish = Instant::now();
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
                    live.out.publish(scan, &outputs, |bank| {
                        bind::publish_share_outputs(share_binds, shares, &bank_out, bank);
                    });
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
                // Never holds the scan up: a line that cannot go at once
                // is dropped (U11).
                let _ = with_timeout(Duration::from_millis(1), log.send_to(line.as_bytes(), to)).await;
            }
        }
    }
}

/// A step that has to wait: the zeros on their way to the devices, a
/// reply on its way out, or the flash store while a request holds it.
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
    map: &'static IoMap,
    shares: &'static [Share],
    program: Option<Program>,
    binds: alloc::vec::Vec<bind::Bind>,
    share_binds: alloc::vec::Vec<bind::ShareBind>,
    waiting: Option<Wait>,
    /// A program was compiled this tick: the scan that held it is not the
    /// new run's.
    fresh: bool,
    /// The name and source of the program loaded before the deploy under
    /// way, which a Restore loads again.
    before: Option<(String, String)>,
    /// The list text stored when this boot loaded its list: the list every
    /// program loaded until the next restart runs with.
    boot_list: String,
    /// The list save whose first write passed the list-save rule.
    rule_passed: Option<Ticket>,
}

impl Runner {
    fn load(&mut self, p: Program) {
        self.binds = bind::binds_of(&p, self.map);
        self.share_binds = bind::share_binds_of(&p, self.map);
        let (writable, bound) = bind::share_masks(&self.share_binds, self.shares);
        state::with(self.shared, |live| live.out.load(writable, bound));
        self.program = Some(p);
    }

    /// One compiled program and one compile peak at a time is all this
    /// heap holds.
    fn unload(&mut self) {
        self.program = None;
        self.binds.clear();
        self.share_binds.clear();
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
            Next::Fetch(t) => {
                let fetch = state::with(self.shared, |live| job(live, t));
                match fetch {
                    Some(Job::Update(f)) => ota::FETCH.signal(f),
                    _ => state::with(self.shared, |live| {
                        if let Some(s) = live.steps.as_mut() {
                            s.fetched(false);
                        }
                    }),
                }
            }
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
            _ => {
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
        self.unload();
        self.fresh = true;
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
    fn restore(&mut self, cell: &ota::Cell) -> Done {
        self.unload();
        let before = self.before.take();
        let Some((name, source)) = before else {
            state::with(self.shared, |live| {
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

    /// The stateless rule for a list save ([`record::list_save_allowed`]):
    /// flash holds the loaded program on the list this boot runs on.
    fn list_save_allowed(&self, stored: Option<&record::Stored>) -> bool {
        state::with(self.shared, |live| {
            let loaded = (!live.module.source.trim().is_empty()).then_some((live.module.name.as_str(), live.module.source.as_str()));
            record::list_save_ok(stored, loaded, &self.boot_list, live.map_error.is_some() || live.boot_uncompiled)
        })
    }

    /// Writes a frame, reads both slots back and says what flash holds.
    fn write(&mut self, cell: &ota::Cell, what: What, stopped: bool) -> OnFlash {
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
        // The rule is judged on a request's first write; the same frame
        // written again (its read-back was uncertain) is not judged anew,
        // for flash then holds the list the first write passed.
        let refuse = match what {
            What::Map(t) if self.rule_passed != Some(t) => {
                let ok = self.list_save_allowed(s.program());
                if ok {
                    self.rule_passed = Some(t);
                }
                !ok
            }
            _ => false,
        };
        let result = match (what, j) {
            (What::Map(_), _) if refuse => {
                println!(
                    "flash: list not saved; what is stored is not the program loaded, on the list this boot runs on"
                );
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
        let kept = state::with(self.shared, |live| {
            loaded
                && stored
                    .as_ref()
                    .is_some_and(|(n, src)| *n == live.module.name && *src == live.module.source)
        });
        OnFlash {
            ok: result.is_ok(),
            recorded,
            kept,
        }
    }

    fn change(&self, cell: &ota::Cell, t: Ticket) -> bool {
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
            Some(Job::Update(f)) => match ota::select(cell, self.shared) {
                Ok(()) => {
                    state::with(self.shared, |live| {
                        live.fw.fetch =
                            helmsman_nodecore::ota::status::Fetch::Restarting { sha256: f.sha256 };
                    });
                    true
                }
                Err(why) => {
                    println!("ota: not selected ({why})");
                    state::with(self.shared, |live| {
                        live.fw.fetch = helmsman_nodecore::ota::status::Fetch::Failed(why);
                    });
                    false
                }
            },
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
