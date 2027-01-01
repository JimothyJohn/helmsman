//! The green status light of the node-p4-poe board (GPIO7, lit when low):
//! the patterns are [`helmsman_nodecore::led`]'s. The Waveshare board has no
//! such light, so the task is spawned only where the board has one.

use embassy_net::Stack;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::peripherals::GPIO7;
use helmsman_nodecore::api::State;
use helmsman_nodecore::led::Shows;

use crate::state::{self, Shared};

/// How often the light is set: half of the shortest blink.
const TICK: Duration = Duration::from_millis(125);

/// Drives the light for the life of the node.
#[embassy_executor::task]
pub async fn led_task(pin: GPIO7<'static>, stack: Stack<'static>, shared: &'static Shared) -> ! {
    let mut led = Output::new(pin, Level::High, OutputConfig::default());
    loop {
        let running = state::with(shared, |live| matches!(live.module.state, Some(State::Running)));
        let lit = Shows::of(stack.is_link_up(), running).lit(Instant::now().as_millis());
        led.set_level(if lit { Level::Low } else { Level::High });
        Timer::after(TICK).await;
    }
}
