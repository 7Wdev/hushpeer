//! Spike S2: what Bluetooth LE really does between two devices (HLD §16, needed before M6).
//! `README.md` has the steps. Nothing here is hushpeer's own code or format.

mod engine;
#[cfg(target_os = "linux")]
mod linux;
mod out;
mod radio;
mod tcp;
#[cfg(windows)]
mod win;
mod wire;

use std::{
    collections::HashMap,
    fs::File,
    hash::{BuildHasher, RandomState},
    process::ExitCode,
    sync::Arc,
    thread,
    time::Duration,
};

use engine::Ctx;
use out::Out;
use radio::{Fail, Mode, Radio};

const HELP: &str = "\
ble-spike COMMAND [key=value ...]

  about                     what this machine's radio can do
  serve                     advertise and answer; start this on one device first
  measure                   find that device and measure everything, about 3 minutes
  cycle                     visit it again and again (a phone with its screen off)
  watch                     only listen: how often it is heard, how its address changes
  fan                       links to several devices at once

  mode=gatt|l2cap|l2cap-bare   default gatt; Windows has gatt only
  seconds=10                each speed test
  rounds=10                 how often to come back
  every=30                  seconds between two visits
  minutes=10                how long cycle, watch and serve run
  peers=2                   for fan
  slot=0                    serve: new data every so many seconds, 0 for never
  restart=yes|no            serve: stop and start the advertising for new data; default yes
  also=serve                be found while doing one of the others (both roles at once)
  label=TEXT                written above the results; no names, please
  out=FILE                  write everything there too
  tcp=PORT,PEERS,PIECE,LOSE no radio: sockets on this machine, to try the program itself
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().filter(|c| !c.contains('=')) else {
        eprint!("{HELP}");
        return ExitCode::from(2);
    };
    let mut opts = HashMap::new();
    for a in &args[1..] {
        let Some((k, v)) = a.split_once('=') else {
            eprintln!("not key=value: {a}\n\n{HELP}");
            return ExitCode::from(2);
        };
        opts.insert(k.to_owned(), v.to_owned());
    }
    match run(cmd, &opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", out::scrub(&e));
            ExitCode::FAILURE
        }
    }
}

fn run(cmd: &str, opts: &HashMap<String, String>) -> Result<(), Fail> {
    const KNOWN: [&str; 14] = [
        "mode", "seconds", "rounds", "every", "minutes", "peers", "slot", "restart", "also", "label", "out", "tcp",
        "run", "quiet",
    ];
    if let Some(k) = opts.keys().find(|k| !KNOWN.contains(&k.as_str())) {
        return Err(format!("unknown option {k}"));
    }
    let num = |k: &str, d: u64| match opts.get(k) {
        Some(v) => v.parse::<u64>().map_err(|_| format!("{k} is not a number")),
        None => Ok(d),
    };
    let mode = match opts.get("mode") {
        Some(m) => Mode::parse(m).ok_or("mode is gatt, l2cap or l2cap-bare")?,
        None => Mode::Gatt,
    };
    let file = match opts.get("out") {
        Some(p) => Some(File::create(p).map_err(|e| format!("out: {:?}", e.kind()))?),
        None => None,
    };
    let out = Arc::new(Out::new(file, opts.contains_key("quiet")));
    let radio: Arc<dyn Radio> = match opts.get("tcp") {
        Some(s) => Arc::new(tcp::TcpRadio::parse(s).ok_or("tcp is PORT,PEERS,PIECE,LOSE")?),
        None => system_radio(out.clone())?,
    };
    let run = RandomState::new().hash_one(std::process::id()) as u32;
    let ctx = Arc::new(Ctx { radio, out, run });
    let time = Duration::from_secs(num("seconds", 10)?.clamp(1, 600));
    let minutes = Duration::from_secs(num("minutes", 10)? * 60);
    let slot = num("slot", 0)?;
    let slot = (slot > 0).then(|| (Duration::from_secs(slot), opts.get("restart").is_none_or(|r| r != "no")));

    for (k, v) in ctx.radio.about() {
        ctx.out.row(k, &v);
    }
    if opts.get("also").is_some_and(|a| a == "serve") {
        ctx.serve(slot)?;
    }
    let done = match cmd {
        "about" => Ok(()),
        "serve" => {
            ctx.serve(slot)?;
            thread::sleep(minutes);
            Ok(())
        }
        "measure" => ctx.measure(mode, time, num("rounds", 10)? as u32),
        "cycle" => ctx.cycle(mode, Duration::from_secs(num("every", 30)?), minutes),
        "watch" => ctx.watch(minutes),
        "fan" => ctx.fan(mode, num("peers", 2)? as usize, time),
        _ => return Err(format!("unknown command {cmd}")),
    };
    if let Err(e) = &done {
        ctx.out.row("stopped early", e);
    }
    // What was measured before a failure still counts.
    let label = opts.get("label").map_or(String::new(), |l| format!(", {l}"));
    let table = ctx.out.table(&format!("{} {cmd}{label}", system()));
    if let Some(p) = opts.get("out") {
        std::fs::write(format!("{p}.md"), &table).map_err(|e| format!("out: {:?}", e.kind()))?;
    }
    println!("\n{table}");
    done
}

fn system() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        o => o,
    }
}

#[cfg(windows)]
fn system_radio(out: Arc<Out>) -> Result<Arc<dyn Radio>, Fail> {
    win::WinRadio::open(out).map(|r| r as Arc<dyn Radio>)
}

#[cfg(target_os = "linux")]
fn system_radio(out: Arc<Out>) -> Result<Arc<dyn Radio>, Fail> {
    linux::LinuxRadio::open(out).map(|r| r as Arc<dyn Radio>)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn system_radio(_: Arc<Out>) -> Result<Arc<dyn Radio>, Fail> {
    Err("no radio code for this system, only tcp=".into())
}
