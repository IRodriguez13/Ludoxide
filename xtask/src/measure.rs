//! `cargo xtask measure`: memory and idle CPU of running programs, on Linux.
//!
//! RSS counts shared libraries in full for every process, so it can't be
//! added up fairly; PSS splits them between the programs using them. What was
//! moved to swap still belongs to the program: compare PSS + swap.

use std::process::{Command, Stdio};
use std::time::Duration;

const USAGE: &str = "usage: cargo xtask measure SECONDS NAME...        every process of yours with one of these names
       cargo xtask measure SECONDS --run COMMAND...  start it, let it settle for 20 s, measure it, close it";

pub fn measure(args: &[String]) -> Result<(), String> {
    let (secs, rest) = args.split_first().ok_or(USAGE)?;
    let secs = Duration::from_secs(secs.parse().ok().filter(|s| *s > 0).ok_or(USAGE)?);
    match rest {
        [run, program, args @ ..] if run == "--run" => {
            let mut child = Command::new(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("{program}: {e}"))?;
            std::thread::sleep(Duration::from_secs(20));
            let report = sample(secs, || vec![child.id()]);
            let _ = child.kill();
            let _ = child.wait();
            report
        }
        [name, ..] if name != "--run" => sample(secs, || named(rest)),
        _ => Err(USAGE.into()),
    }
}

/// Our processes with one of these names, as `ps -o comm` shows them.
fn named(names: &[String]) -> Vec<u32> {
    let pids = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok());
    // Another user's smaps can't be read: they're left out here.
    pids.filter(|p| read(*p, "comm").is_some_and(|c| names.iter().any(|n| n == c.trim_end())) && read(*p, "smaps_rollup").is_some()).collect()
}

fn read(pid: u32, file: &str) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/{file}")).ok()
}

/// CPU time used so far, in clock ticks.
fn ticks(pid: u32) -> Option<u64> {
    let stat = read(pid, "stat")?;
    // The name, in brackets, can hold spaces and brackets.
    let mut fields = stat.rsplit_once(") ")?.1.split(' ').skip(11);
    Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
}

fn sample(time: Duration, pids: impl Fn() -> Vec<u32>) -> Result<(), String> {
    let hz = Command::new("getconf").arg("CLK_TCK").output().map_err(|e| e.to_string())?.stdout;
    let hz: f64 = String::from_utf8_lossy(&hz).trim().parse().map_err(|_| "getconf CLK_TCK gave no number")?;
    let before: Vec<(u32, u64)> = pids().into_iter().filter_map(|p| Some((p, ticks(p)?))).collect();
    if before.is_empty() {
        return Err("nothing running to measure".into());
    }
    std::thread::sleep(time);
    let used: u64 = before.iter().filter_map(|(p, t)| Some(ticks(*p)?.saturating_sub(*t))).sum();
    let maps: Vec<String> = pids().into_iter().filter_map(|p| read(p, "smaps_rollup")).collect();
    if maps.is_empty() {
        return Err("it closed while being measured".into());
    }
    let mb = |keys: &[&str]| -> f64 {
        let lines = maps.iter().flat_map(|m| m.lines());
        lines.filter_map(|l| l.split_once(':')).filter(|(k, _)| keys.contains(k)).filter_map(|(_, v)| v.trim().trim_end_matches(" kB").parse::<f64>().ok()).sum::<f64>() / 1024.0
    };
    let (pss, swap) = (mb(&["Pss"]), mb(&["SwapPss"]));
    println!(
        "processes {}  RSS {:.0} MB  PSS {pss:.0} MB  own {:.0} MB  swap {swap:.0} MB  PSS+swap {:.0} MB  CPU {:.2}% of a core",
        maps.len(),
        mb(&["Rss"]),
        mb(&["Private_Clean", "Private_Dirty"]),
        pss + swap,
        used as f64 / hz / time.as_secs_f64() * 100.0
    );
    Ok(())
}
