#[macro_use]
extern crate async_trait;
#[macro_use]
extern crate atomic_enum;

use crate::settings::Settings;
use crate::sink::create_sinks;
use crate::source::create_sources;
use crate::state::State;
use async_ctrlc::CtrlC;
use tracing::{error, info};

mod identity;
mod log;
#[cfg(feature = "matrix")]
mod matrix;
mod settings;
mod sink;
mod source;
#[cfg(feature = "ssh")]
mod ssh_session;
mod state;

async fn run(config: Settings) {
    let mut state = State::new(
        config.general,
        #[cfg(feature = "matrix")]
        config.matrix,
    );
    create_sinks(&config.sink, &mut state)
        .await
        .expect("Failed to init sinks.");
    create_sources(&config.source, &mut state)
        .await
        .expect("Failed to init sources.");
    // This will never complete.
    state.run().await;
}

#[cfg(feature = "systemd-watchdog")]
async fn pet_watchdog_task() {
    let Ok(usec_str) = std::env::var("WATCHDOG_USEC") else {
        info!("skipping systemd watchdog petting: no watchdog enabled");
        return;
    };
    let Ok(socket_path) = std::env::var("NOTIFY_SOCKET") else {
        tracing::warn!("skipping systemd watchdog petting: no socket available");
        return;
    };
    let Ok(usec) = usec_str.parse::<u64>() else {
        tracing::warn!("skipping systemd watchdog petting: usec unparsable");
        return;
    };
    if usec == 0 {
        tracing::warn!("skipping systemd watchdog petting: usec is 0");
        return;
    }
    let sock = match std::os::unix::net::UnixDatagram::unbound() {
        Ok(sock) => sock,
        Err(err) => {
            tracing::warn!(
                ?err,
                "skipping systemd watchdog petting: failed to create datagram socket"
            );
            return;
        }
    };

    const THREE_MINUTES: chrono::TimeDelta = chrono::TimeDelta::new(3 * 60, 0).unwrap();

    let interval = std::time::Duration::from_micros(usec / 2);
    loop {
        tokio::time::sleep(interval).await;
        if chrono::Utc::now() - *state::LAST_SINK_PROCESSING.lock().unwrap() >= THREE_MINUTES {
            tracing::warn!("not petting watchdog: state sink processing stalling");
        } else {
            if let Err(err) = sock.send_to(b"WATCHDOG=1", &socket_path) {
                error!("watchdog petting failed: {err}")
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let _log = log::setup().expect("failed setting up logging");
    let ctrlc = CtrlC::new().expect("failed creating Ctrl+C handler");
    info!("Started.");
    let config = match settings::read() {
        Ok(v) => v,
        Err(e) => {
            error!("Failed reading config: {e}");
            panic!("Failed reading config: {e}");
        }
    };

    #[cfg(feature = "systemd-watchdog")]
    tokio::spawn(pet_watchdog_task());

    tokio::select! {
        _ = ctrlc => {},
        _ = run(config) => {}
    }

    info!("Quitting.");
}
