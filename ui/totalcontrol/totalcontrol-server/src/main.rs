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

use log::info;

use totalcontrol_server::backend::{Backend, BlobBackend};
use totalcontrol_server::core_backend::Device as CoreDevice;
use totalcontrol_server::http::{self, Device};
use totalcontrol_server::meter;
use totalcontrol_server::udp;

const USAGE: &str = "\
totalcontrol-server — serve one device model to TotalMix Remote

    --core <device>   serve a totalcontrol-core device (mock) instead of a blob
    --state <path>    start from a captured state blob (default: empty model)
    --device <name>   device name in the list (default: Fireface UCX (1))
    --id <number>     device id; change it to make a client reload (default: 1)
    --http <addr>     HTTP address (default: 0.0.0.0:7009)
    --udp <addr>      UDP address (default: 0.0.0.0:7009)
    --meters <path>   replay a captured 264-byte meter frame
    --reply-port <n>  also send UDP replies to this port of the client
    --extra <path>    add records from a profile blob that the serializer omits
";

struct Config {
    core: Option<String>,
    state: Option<PathBuf>,
    device: String,
    id: u32,
    http: String,
    udp: String,
    meters: Option<PathBuf>,
    reply_port: Option<u16>,
    extra: Option<PathBuf>,
}

impl Config {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut config = Self {
            core: None,
            state: None,
            device: "Fireface UCX (1)".to_string(),
            id: 1,
            http: "0.0.0.0:7009".to_string(),
            udp: "0.0.0.0:7009".to_string(),
            meters: None,
            reply_port: None,
            extra: None,
        };
        let mut args = args.peekable();
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--core" => config.core = Some(value()?),
                "--state" => config.state = Some(PathBuf::from(value()?)),
                "--device" => config.device = value()?,
                "--id" => config.id = value()?.parse().map_err(|_| "bad --id")?,
                "--http" => config.http = value()?,
                "--udp" => config.udp = value()?,
                "--meters" => config.meters = Some(PathBuf::from(value()?)),
                "--reply-port" => {
                    config.reply_port = Some(value()?.parse().map_err(|_| "bad --reply-port")?)
                }
                "--extra" => config.extra = Some(PathBuf::from(value()?)),
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(config)
    }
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

    let backend: Box<dyn Backend> = if let Some(kind) = &config.core {
        match CoreDevice::open(kind) {
            Ok(device) => {
                info!("device: {kind}");
                let extra = config
                    .extra
                    .as_ref()
                    .and_then(|path| std::fs::read(path).ok())
                    .map(|blob| {
                        // Only the static block 5 table is taken from the
                        // profile; every live parameter comes from the device.
                        // The profile supplies the block 5 key set; the
                        // values are zero because the table is not decoded.
                        totalcontrol_server::record::decode_records(&blob)
                            .into_iter()
                            .filter(|(key, _)| {
                                let element = key[2] as u16 | (key[3] as u16) << 8;
                                (element >> 12) & 0x7 == 5
                            })
                            .map(|(key, _)| (key, [0u8; 4]))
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
    let socket = match UdpSocket::bind(&config.udp) {
        Ok(socket) => socket,
        Err(error) => {
            eprintln!("cannot bind udp {}: {error}", config.udp);
            std::process::exit(1);
        }
    };

    let device = Device {
        name: config.device.clone(),
        id: config.id,
    };
    info!(
        "serving {} as id {} on http {} and udp {}",
        device.name, device.id, config.http, config.udp
    );

    let meter_template = config.meters.as_ref().and_then(|path| {
        std::fs::read(path)
            .ok()
            .filter(|data| data.len() == meter::FRAME_LEN)
    });
    let udp_backend = Arc::clone(&backend);
    let udp_thread = thread::spawn(move || {
        if let Err(error) = udp::serve(socket, udp_backend, meter_template, config.reply_port) {
            eprintln!("udp: {error}");
        }
    });

    http::serve(listener, backend, device);
    let _ = udp_thread.join();
}
