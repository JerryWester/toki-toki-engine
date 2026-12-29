//! `toki-matchmaker`: introduces the players of the online quick match to each
//! other. See `docs/MATCHMAKING.md`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::ExitCode;

use toki_matchmaker::{DEFAULT_PORT, serve, socket};

const USAGE: &str = "usage: toki-matchmaker [PORT | IP:PORT]...

Listens on UDP port 7777 of every network of this machine, over IPv4 and IPv6,
or where it is told to: a port, or an address with a port. TOKI_MATCHMAKER does
the same as the arguments, separated by commas.";

/// Where to listen for one argument.
fn places(text: &str) -> Option<Vec<SocketAddr>> {
    if let Ok(port) = text.parse() {
        return Some(everywhere(port));
    }
    text.parse().ok().map(|address| vec![address])
}

fn everywhere(port: u16) -> Vec<SocketAddr> {
    let all = [
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    ];
    all.map(|ip| SocketAddr::new(ip, port)).to_vec()
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut arguments: Vec<_> = std::env::args().skip(1).collect();
    if arguments.is_empty()
        && let Ok(text) = std::env::var("TOKI_MATCHMAKER")
    {
        let parts = text.split(',').map(str::trim).filter(|t| !t.is_empty());
        arguments = parts.map(str::to_owned).collect();
    }
    let places = match arguments.is_empty() {
        true => Some(everywhere(DEFAULT_PORT)),
        false => (arguments.iter())
            .map(|text| places(text))
            .collect::<Option<Vec<_>>>()
            .map(|places| places.concat()),
    };
    let Some(places) = places else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };

    let mut sockets = Vec::new();
    for place in places {
        match socket::bind(place) {
            Ok(socket) => {
                log::info!("listening on {place}");
                sockets.push(socket);
            }
            // Some machines have no IPv6.
            Err(e) => log::warn!("can't listen on {place}: {e}"),
        }
    }
    if sockets.is_empty() {
        log::error!("nowhere to listen");
        return ExitCode::FAILURE;
    }
    match serve(&sockets) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log::error!("{e}");
            ExitCode::FAILURE
        }
    }
}
