//! `totalcontrol-server` — one device model, served to every front-end.
//!
//! The server owns the model and the meters.  The Remote client is a binding:
//! it reads the state over HTTP and writes parameters over UDP.  The device
//! layer behind the model is a trait, so the same server runs against a
//! captured blob today and a real unit later.
//!
//! ```text
//! cargo run -p totalcontrol-server -- --state state.bin --device "Fireface UCX (1)"
//! ```

use std::env;
use std::net::{TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use log::info;

use totalcontrol_server::backend::{Backend, BlobBackend};
use totalcontrol_server::core_backend::Device as CoreDevice;
use totalcontrol_server::http::{self, Device};
use totalcontrol_server::record::Key;
use totalcontrol_server::remote_client::Client;
use totalcontrol_server::udp;

const USAGE: &str = "\
totalcontrol-server — serve one device model to TotalMix Remote

    --core <device>   serve a totalcontrol-core device (mock, fireface)
    --model <name>    Fireface model for --core fireface: ucx, uc, auto
    --state <path>    start from a captured state blob (default: empty model)
    --device <name>   device name in the list (default: the opened unit)
    --id <number>     device id; change it to make a client reload (default: 1)
    --http <addr>     HTTP address (default: 0.0.0.0:7009)
    --udp <addr>      UDP address (default: 0.0.0.0:7009)
    --meters <path>   replay a captured 264-byte meter frame
    --reply-port <n>  send UDP replies to this port instead of the UDP port
    --extra <path>    add records from a profile blob that the serializer omits

Client mode (drive a running TotalMix FX):

    --connect <host>  connect to this TotalMix FX host instead of serving
    --connect-port <n>  Remote TCP/UDP port (default: 7009)
    --host-port <n>   local UDP port the session binds (default: 7009)
    --get <key>       print one record value (8 hex digits)
    --set <key> <v>   write one record and wait for the state
    --wait-ms <n>     set confirmation timeout (default: 5000)
    --dump-state <path>  write the fetched state blob
";

struct Config {
    core: Option<String>,
    model: Option<String>,
    state: Option<PathBuf>,
    device: Option<String>,
    id: u32,
    http: String,
    udp: String,
    meters: Option<PathBuf>,
    reply_port: Option<u16>,
    extra: Option<PathBuf>,
    connect: Option<String>,
    connect_port: u16,
    host_port: u16,
    get: Option<Key>,
    set: Option<(Key, f32)>,
    wait_ms: u64,
    dump_state: Option<PathBuf>,
}

fn parse_key(text: &str) -> Result<Key, String> {
    let clean: String = text
        .trim()
        .trim_start_matches("0x")
        .chars()
        .filter(|ch| !matches!(ch, ' ' | ':' | '-' | '_'))
        .collect();
    if clean.len() != 8 {
        return Err(format!("key {text} is not 8 hex digits"));
    }
    let mut key = [0u8; 4];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&clean[index * 2..index * 2 + 2], 16)
            .map_err(|_| format!("key {text} is not hex"))?;
    }
    Ok(key)
}

impl Config {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut config = Self {
            core: None,
            model: None,
            state: None,
            device: None,
            id: 1,
            http: "0.0.0.0:7009".to_string(),
            udp: "0.0.0.0:7009".to_string(),
            meters: None,
            reply_port: None,
            extra: None,
            connect: None,
            connect_port: 7009,
            host_port: 7009,
            get: None,
            set: None,
            wait_ms: 5000,
            dump_state: None,
        };
        let mut args = args.peekable();
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--core" => config.core = Some(value()?),
                "--model" => config.model = Some(value()?),
                "--state" => config.state = Some(PathBuf::from(value()?)),
                "--device" => config.device = Some(value()?),
                "--id" => config.id = value()?.parse().map_err(|_| "bad --id")?,
                "--http" => config.http = value()?,
                "--udp" => config.udp = value()?,
                "--meters" => config.meters = Some(PathBuf::from(value()?)),
                "--reply-port" => {
                    config.reply_port = Some(value()?.parse().map_err(|_| "bad --reply-port")?)
                }
                "--extra" => config.extra = Some(PathBuf::from(value()?)),
                "--connect" => config.connect = Some(value()?),
                "--connect-port" => {
                    config.connect_port = value()?.parse().map_err(|_| "bad --connect-port")?
                }
                "--host-port" => {
                    config.host_port = value()?.parse().map_err(|_| "bad --host-port")?
                }
                "--get" => config.get = Some(parse_key(&value()?)?),
                "--set" => {
                    let key = parse_key(&value()?)?;
                    let number: f32 = value()?.parse().map_err(|_| "bad set value")?;
                    config.set = Some((key, number));
                }
                "--wait-ms" => config.wait_ms = value()?.parse().map_err(|_| "bad --wait-ms")?,
                "--dump-state" => config.dump_state = Some(PathBuf::from(value()?)),
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(config)
    }
}

fn run_client(config: &Config, host: &str) -> Result<(), String> {
    let mut client = Client::connect(
        host,
        config.connect_port,
        config.host_port,
        config.device.as_deref(),
    )
    .map_err(|error| format!("connect {host}: {error}"))?;
    println!(
        "device {} id {} nonce {:02x?} records {}",
        client.device,
        client.id,
        client.nonce(),
        client.state().len()
    );
    if let Some(path) = &config.dump_state {
        client
            .dump_state(path)
            .map_err(|error| format!("dump state: {error}"))?;
        println!("state written to {}", path.display());
    }
    if let Some(key) = config.get {
        match client.get(key).map_err(|error| error.to_string())? {
            Some(value) => println!("{key:02x?} = {value}"),
            None => println!("{key:02x?} is absent"),
        }
    }
    if let Some((key, value)) = config.set {
        let old = client.get(key).map_err(|error| error.to_string())?;
        client
            .set_f32(key, value)
            .map_err(|error| format!("set: {error}"))?;
        let confirmed = client
            .wait_for(key, value, Duration::from_millis(config.wait_ms))
            .map_err(|error| error.to_string())?;
        println!(
            "{key:02x?}: {} -> {value} ({})",
            old.map(|value| value.to_string())
                .unwrap_or_else(|| "absent".to_string()),
            if confirmed {
                "confirmed"
            } else {
                "not confirmed"
            }
        );
        if !confirmed {
            return Err("state did not reach the written value".to_string());
        }
    }
    Ok(())
}

/// Bind the UDP socket with `SO_REUSEADDR`.
///
/// A TotalMix Remote client on the same machine binds the wildcard host port.
/// The daemon binds a specific address on that same port; the two can share it
/// only when both sockets allow reuse.  UDP has no connection state, so the
/// option costs nothing.
fn bind_udp_reuse(address: &str) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let target: std::net::SocketAddr = address
        .parse()
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad udp address"))?;
    let socket = Socket::new(Domain::for_address(target), Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&target.into())?;
    Ok(socket.into())
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let config = match Config::parse(env::args().skip(1)) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            std::process::exit(2);
        }
    };

    if let Some(host) = &config.connect {
        if let Err(error) = run_client(&config, host) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    let mut opened_name: Option<String> = None;
    let backend: Box<dyn Backend> = if let Some(kind) = &config.core {
        match CoreDevice::open_model(kind, config.model.as_deref()) {
            Ok(device) => {
                info!("device: {kind}");
                opened_name = Some(device.default_name());
                let extra = config
                    .extra
                    .as_ref()
                    .and_then(|path| std::fs::read(path).ok())
                    .map(|blob| {
                        // The profile supplies the static block 5 records.
                        // They are labels and layout strings; the values are
                        // served as captured until the layout model serializes
                        // them.
                        totalcontrol_server::record::decode_records(&blob)
                            .into_iter()
                            .filter(|(key, _)| {
                                let element = key[2] as u16 | (key[3] as u16) << 8;
                                (element >> 12) & 0x7 == 5
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                info!("profile: {} extra record(s)", extra.len());
                device.backend_with(extra)
            }
            Err(error) => {
                eprintln!("cannot open {kind}: {error}");
                std::process::exit(1);
            }
        }
    } else {
        match &config.state {
            Some(path) => match BlobBackend::load(path) {
                Ok(backend) => {
                    info!("state: {} records from {}", backend.len(), path.display());
                    Box::new(backend)
                }
                Err(error) => {
                    eprintln!("cannot read {}: {error}", path.display());
                    std::process::exit(1);
                }
            },
            None => {
                info!("state: empty model");
                Box::new(BlobBackend::empty())
            }
        }
    };
    let backend = Arc::new(Mutex::new(backend));

    let listener = match TcpListener::bind(&config.http) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("cannot bind http {}: {error}", config.http);
            std::process::exit(1);
        }
    };
    let socket = match bind_udp_reuse(&config.udp) {
        Ok(socket) => socket,
        Err(error) => {
            eprintln!("cannot bind udp {}: {error}", config.udp);
            std::process::exit(1);
        }
    };

    let device = Device {
        name: config
            .device
            .clone()
            .or(opened_name)
            .unwrap_or_else(|| "Fireface UCX (1)".to_string()),
        id: config.id,
    };
    info!(
        "serving {} as id {} on http {} and udp {}",
        device.name, device.id, config.http, config.udp
    );

    // The meter file is read on each heartbeat so a different frame can be
    // tested without restarting the server or the client.
    let meter_path = config.meters.clone();
    // The Remote client binds the host port for replies and may send from a
    // different socket, so every reply goes to the host port unless the
    // command line overrides it.
    // `--reply-port 0` replies to the datagram's source port.  A client build
    // that sends from connected sockets without binding the host port needs
    // this; the default keeps the documented host-port reply.
    let reply_port = match config.reply_port {
        Some(0) => None,
        Some(port) => Some(port),
        None => config
            .udp
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse().ok()),
    };
    info!("udp replies to client port {}", reply_port.unwrap_or(0));
    let udp_backend = Arc::clone(&backend);
    let udp_thread = thread::spawn(move || {
        if let Err(error) = udp::serve(socket, udp_backend, meter_path, reply_port) {
            eprintln!("udp: {error}");
        }
    });

    http::serve(listener, backend, device);
    let _ = udp_thread.join();
}
