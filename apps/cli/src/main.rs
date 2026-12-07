use clap::{Parser, Subcommand};
use relay_core::{DeviceDiscovery, find_device};
use relay_transport::HidDiscovery;

#[derive(Parser)]
#[command(name = "relay", about = "Relay hardware diagnostics")]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Devices {
        #[command(subcommand)]
        command: DeviceCommand,
    },
    Doctor,
    Receiver {
        #[command(subcommand)]
        command: ReceiverCommand,
    },
    Headset {
        #[command(subcommand)]
        command: HeadsetCommand,
    },
    Mouse {
        #[command(subcommand)]
        command: MouseCommand,
    },
}
#[derive(Subcommand)]
enum ReceiverCommand {
    Paired { device_id: String },
}
#[derive(Subcommand)]
enum HeadsetCommand {
    Battery {
        device_id: String,
    },
    /// Physical G733 lighting control (HID++ 0x8070).
    Lighting {
        #[command(subcommand)]
        command: LightingCommand,
    },
    /// Native hardware sidetone (HID++ 0x8300).
    Sidetone {
        #[command(subcommand)]
        command: SidetoneCommand,
    },
}
#[derive(Subcommand)]
enum LightingCommand {
    /// Turn lighting off (all discovered zones, or --zone).
    Off {
        #[arg(long)]
        zone: Option<u8>,
    },
    /// Turn lighting on.
    On {
        #[arg(long)]
        zone: Option<u8>,
    },
    /// Set a custom color: "#8B5CF6" or "8B5CF6".
    Color {
        color: String,
        #[arg(long)]
        zone: Option<u8>,
        #[arg(long, default_value_t = 100)]
        brightness: u8,
    },
    /// Set effect: off|fixed|breathing|cycle. Color for fixed/breathing; speed ms.
    Effect {
        effect: String,
        #[arg(long)]
        color: Option<String>,
        #[arg(long)]
        zone: Option<u8>,
        #[arg(long, default_value_t = 100)]
        brightness: u8,
        #[arg(long, default_value_t = 4000)]
        speed: u16,
    },
    /// List discovered lighting zones.
    Zones,
    /// Apply one effect to all zones.
    Sync {
        effect: String,
        #[arg(long)]
        color: Option<String>,
        #[arg(long, default_value_t = 100)]
        brightness: u8,
        #[arg(long, default_value_t = 4000)]
        speed: u16,
    },
}
#[derive(Subcommand)]
enum SidetoneCommand {
    /// Set sidetone level 0-100.
    Set { level: u8 },
}
#[derive(Subcommand)]
enum MouseCommand {
    /// G305 DPI.
    Dpi {
        #[command(subcommand)]
        command: DpiCommand,
    },
    /// G305 polling rate.
    PollingRate {
        #[command(subcommand)]
        command: RateCommand,
    },
    /// List readable capabilities for G305.
    Capabilities,
    /// Onboard profile (P1; hardware-unverified).
    Onboard {
        #[command(subcommand)]
        command: OnboardCommand,
    },
    /// Whether 0x8090 mode status exists (semantics unverified).
    ModeStatus,
}
#[derive(Subcommand)]
enum DpiCommand {
    /// Current DPI.
    Get,
    /// Set DPI (validated against device-supported values, verified readback).
    Set { dpi: u16 },
    /// List supported DPI values/ranges read from hardware.
    List,
}
#[derive(Subcommand)]
enum RateCommand {
    /// Current polling rate Hz.
    Get,
    /// Set polling rate Hz (e.g. 125/250/500/1000; validated + verified).
    Set { hz: u32 },
    /// Supported polling rates Hz read from hardware.
    List,
}
#[derive(Subcommand)]
enum OnboardCommand {
    /// Profile descriptor + mode + active DPI stage.
    Info,
    /// Read one onboard profile sector (256 bytes, CRC-checked).
    Profile {
        #[arg(default_value_t = 0)]
        sector: u16,
    },
    /// Select active DPI stage (setCurrentDpiIndex, verified).
    SetStage { index: u8 },
    /// onboard|host mode.
    Mode { mode: String },
}
#[derive(Subcommand)]
enum DeviceCommand {
    List,
    Inspect { device_id: String },
    Capabilities { device_id: String },
}
fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let source = HidDiscovery;
    match cli.command {
        Command::Receiver {
            command: ReceiverCommand::Paired { device_id },
        } => {
            let name = relay_transport::receiver_paired_name(&device_id)?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"slot": 1, "name": name, "online": null})
                );
            } else {
                println!("Paired slot 1: {name} (online status unknown)");
            }
        }
        Command::Headset {
            command: HeadsetCommand::Battery { device_id },
        } => {
            let battery = relay_transport::g733_battery(&device_id)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&battery)?);
            } else {
                println!(
                    "Battery voltage: {} mV\nCharging: {}",
                    battery.voltage_mv,
                    match battery.charging {
                        Some(true) => "yes",
                        Some(false) => "no",
                        None => "unknown",
                    }
                );
            }
        }
        Command::Mouse { command } => mouse(command, cli.json)?,
        Command::Headset {
            command: HeadsetCommand::Lighting { command },
        } => lighting(command, cli.json)?,
        Command::Headset {
            command:
                HeadsetCommand::Sidetone {
                    command: SidetoneCommand::Set { level },
                },
        } => {
            let mut headset = relay_transport::hardware::G733::open()?;
            headset.set_sidetone(level.min(100))?;
            emit(
                cli.json,
                serde_json::json!({"sidetone": level.min(100), "applied": true}),
                format!("Sidetone set to {}", level.min(100)),
            );
        }
        Command::Devices {
            command: DeviceCommand::List,
        } => {
            let devices = source.devices()?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&devices)?);
            } else if devices.is_empty() {
                println!("No HID interfaces found.");
            } else {
                for d in devices {
                    println!(
                        "{}  {:04x}:{:04x}  {}{}  [{:?}]",
                        d.id,
                        d.vendor_id,
                        d.product_id,
                        d.display_name(),
                        if d.is_logitech() { " (Logitech)" } else { "" },
                        d.support
                    );
                }
            }
        }
        Command::Devices {
            command: DeviceCommand::Inspect { device_id },
        } => {
            let device = find_device(&source, &device_id)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&device)?);
            } else {
                println!("{device:#?}");
            }
        }
        Command::Devices {
            command: DeviceCommand::Capabilities { device_id },
        } => {
            let d = find_device(&source, &device_id)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&d.capabilities)?);
            } else {
                println!("{}: {:?}", d.display_name(), d.capabilities);
            }
        }
        Command::Doctor => {
            let devices = source.devices()?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({"hid_enumeration":"ok", "interfaces":devices.len(), "logitech_interfaces":devices.iter().filter(|d| d.is_logitech()).count()})
                );
            } else {
                println!(
                    "HID enumeration: OK\nHID interfaces: {}\nLogitech interfaces: {}\nG733 battery voltage query available on the supported interface.",
                    devices.len(),
                    devices.iter().filter(|d| d.is_logitech()).count()
                );
            }
        }
    }
    Ok(())
}

fn emit(json: bool, value: serde_json::Value, human: String) {
    if json {
        println!("{}", serde_json::to_string_pretty(&value).unwrap());
    } else {
        println!("{human}");
    }
}

fn parse_hex_color(s: &str) -> Result<(u8, u8, u8), Box<dyn std::error::Error>> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("invalid color '{s}', expected #RRGGBB").into());
    }
    Ok((
        u8::from_str_radix(&s[0..2], 16)?,
        u8::from_str_radix(&s[2..4], 16)?,
        u8::from_str_radix(&s[4..6], 16)?,
    ))
}

fn parse_mode(s: &str) -> Result<relay_logitech::hidpp::LedMode, Box<dyn std::error::Error>> {
    Ok(match s.to_ascii_lowercase().as_str() {
        "off" | "disabled" => relay_logitech::hidpp::LedMode::Off,
        "fixed" | "static" | "color" => relay_logitech::hidpp::LedMode::Static,
        "breathing" | "pulse" => relay_logitech::hidpp::LedMode::Breathing,
        "cycle" | "cycling" => relay_logitech::hidpp::LedMode::Cycle,
        other => {
            return Err(
                format!("unknown effect '{other}'; expected off|fixed|breathing|cycle").into(),
            );
        }
    })
}

fn lighting(command: LightingCommand, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    use relay_logitech::hidpp::{LedMode, Rgb};
    let mut headset = relay_transport::hardware::G733::open()?;
    match command {
        LightingCommand::Off { zone } => {
            let zones = headset.lighting_zones().map(|z| z.len() as u8).unwrap_or(2);
            for z in pick_zones(zone, zones) {
                headset.lighting_off(z)?;
            }
            emit(
                json,
                serde_json::json!({"lighting":"off","applied":true}),
                "Lighting off".into(),
            );
        }
        LightingCommand::On { zone } => {
            let zones = headset.lighting_zones().map(|z| z.len() as u8).unwrap_or(2);
            for z in pick_zones(zone, zones) {
                headset.lighting_on(z)?;
            }
            emit(
                json,
                serde_json::json!({"lighting":"on","applied":true}),
                "Lighting on".into(),
            );
        }
        LightingCommand::Color {
            color,
            zone,
            brightness,
        } => {
            let (r, g, b) = parse_hex_color(&color)?;
            let zones = headset.lighting_zones().map(|z| z.len() as u8).unwrap_or(2);
            for z in pick_zones(zone, zones) {
                headset.set_lighting_color(z, Rgb { r, g, b }, brightness)?;
            }
            emit(
                json,
                serde_json::json!({"color":format!("#{r:02X}{g:02X}{b:02X}"),"applied":true}),
                format!("Color set to #{r:02X}{g:02X}{b:02X}"),
            );
        }
        LightingCommand::Effect {
            effect,
            color,
            zone,
            brightness,
            speed,
        } => {
            let mode = parse_mode(&effect)?;
            let (r, g, b) = color
                .as_deref()
                .map(parse_hex_color)
                .transpose()?
                .unwrap_or((0x00, 0xb6, 0xff));
            let zones = headset.lighting_zones().map(|z| z.len() as u8).unwrap_or(2);
            for z in pick_zones(zone, zones) {
                headset.set_lighting(z, mode, Rgb { r, g, b }, speed, brightness)?;
            }
            emit(
                json,
                serde_json::json!({"effect":effect,"applied":true}),
                format!("Effect {effect} applied"),
            );
        }
        LightingCommand::Sync {
            effect,
            color,
            brightness,
            speed,
        } => {
            let mode = parse_mode(&effect)?;
            let (r, g, b) = color
                .as_deref()
                .map(parse_hex_color)
                .transpose()?
                .unwrap_or((0x00, 0xb6, 0xff));
            headset.sync_lighting(mode, Rgb { r, g, b }, speed, brightness)?;
            emit(
                json,
                serde_json::json!({"sync":true,"applied":true}),
                "Zones synchronized".into(),
            );
        }
        LightingCommand::Zones => {
            let zones = headset.lighting_zones()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&zones.iter().map(|z| serde_json::json!({"index":z.index,"location":z.location,"effects":z.effects.len()})).collect::<Vec<_>>())?);
            } else {
                for z in &zones {
                    println!(
                        "zone {} location {:#06x} effects {}",
                        z.index,
                        z.location,
                        z.effects.len()
                    );
                }
                if zones.is_empty() {
                    println!("no lighting zones discovered");
                }
            }
        }
    }
    let _ = LedMode::Off; // keep import shape stable
    Ok(())
}

fn pick_zones(zone: Option<u8>, count: u8) -> Vec<u8> {
    match zone {
        Some(z) => vec![z],
        None => (0..count.max(1)).collect(),
    }
}

fn mouse(command: MouseCommand, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut mouse = relay_transport::hardware::G305::open()?;
    match command {
        MouseCommand::Dpi { command } => match command {
            DpiCommand::Get => {
                let s = mouse.dpi()?;
                emit(
                    json,
                    serde_json::json!({"current":s.current,"default":s.default}),
                    format!("Current DPI: {} (default {})", s.current, s.default),
                );
            }
            DpiCommand::Set { dpi } => {
                let applied = mouse.set_dpi(dpi)?;
                emit(
                    json,
                    serde_json::json!({"requested":dpi,"applied":applied,"verified":true}),
                    format!("DPI set to {applied} (verified by readback)"),
                );
            }
            DpiCommand::List => {
                let c = mouse.dpi_capabilities()?;
                emit(
                    json,
                    serde_json::json!({"sensors":c.sensors,"supported":c.supported}),
                    format!(
                        "{} sensor(s); {} supported value(s); range {}..={}",
                        c.sensors,
                        c.supported.len(),
                        c.supported.first().copied().unwrap_or(0),
                        c.supported.last().copied().unwrap_or(0)
                    ),
                );
            }
        },
        MouseCommand::PollingRate { command } => match command {
            RateCommand::Get => {
                let hz = mouse.polling_rate()?;
                emit(
                    json,
                    serde_json::json!({"hz":hz}),
                    format!("Polling rate: {hz} Hz"),
                );
            }
            RateCommand::Set { hz } => {
                let applied = mouse.set_polling_rate(hz)?;
                emit(
                    json,
                    serde_json::json!({"requested":hz,"applied":applied,"verified":true}),
                    format!("Polling rate set to {applied} Hz (verified by readback)"),
                );
            }
            RateCommand::List => {
                let r = mouse.supported_polling_rates()?;
                emit(
                    json,
                    serde_json::json!({"hz":r}),
                    format!("Supported rates: {r:?}"),
                );
            }
        },
        MouseCommand::Capabilities => {
            let dpi = mouse.dpi().ok();
            let rates = mouse.supported_polling_rates().ok();
            let onboard = mouse.mode_status_supported().ok();
            emit(
                json,
                serde_json::json!({"dpi":dpi.is_some(),"polling_rate":rates.is_some(),"mode_status_0x8090":onboard}),
                format!(
                    "dpi={} polling={} mode_status={}",
                    dpi.is_some(),
                    rates.is_some(),
                    onboard.unwrap_or(false)
                ),
            );
        }
        MouseCommand::Onboard { command } => match command {
            OnboardCommand::Info => {
                let i = mouse.onboard_info()?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"memory_model_id":i.description.memory_model_id,"profile_format_id":i.description.profile_format_id,"profile_count":i.description.profile_count,"sector_count":i.description.sector_count,"sector_size":i.description.sector_size,"button_count":i.description.button_count,"onboard_mode":i.onboard_mode,"current_dpi_index":i.current_dpi_index})
                    )?
                );
            }
            OnboardCommand::Profile { sector } => {
                let (raw, crc) = mouse.onboard_profile_raw(sector)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"crc_ok":crc,"length":raw.len(),"raw_hex":raw.iter().map(|b| format!("{b:02x}")).collect::<String>()})
                    )?
                );
            }
            OnboardCommand::SetStage { index } => {
                let applied = mouse.set_dpi_stage(index)?;
                emit(
                    json,
                    serde_json::json!({"stage":applied,"verified":true}),
                    format!("DPI stage {applied} active (verified)"),
                );
            }
            OnboardCommand::Mode { mode } => {
                let onboard = mode.eq_ignore_ascii_case("onboard");
                mouse.set_onboard_mode(onboard)?;
                emit(
                    json,
                    serde_json::json!({"onboard":onboard}),
                    format!("Mode set to {mode}"),
                );
            }
        },
        MouseCommand::ModeStatus => {
            let s = mouse.mode_status_supported()?;
            emit(
                json,
                serde_json::json!({"mode_status_0x8090":s,"semantics":"unverified"}),
                format!("0x8090 present: {s} (semantics unverified)"),
            );
        }
    }
    Ok(())
}
