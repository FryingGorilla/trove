//! How the server is doing: a sample each minute, kept for a week.
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::store::{Db, Module};

const KEEP_HOURS: u32 = 7 * 24;
/// The most points a graph gets; more would not be seen.
const POINTS: i64 = 168;

pub const MODULE: Module = Module {
    name: "monitor",
    migrations: &["CREATE TABLE samples (
        time INTEGER PRIMARY KEY,
        cpu REAL NOT NULL,
        memory REAL NOT NULL,
        disk REAL NOT NULL,
        battery REAL,
        temperature REAL,
        hottest REAL)"],
    // Not exported: it describes a machine, not your data.
    tables: &[],
    routes: Router::new,
};

#[derive(Serialize, Clone, Copy, Default)]
struct Sample {
    time: u64,
    /// Percent of the processors busy since the last sample.
    cpu: f32,
    /// Percent in use.
    memory: f32,
    disk: f32,
    battery: Option<f32>,
    /// Degrees Celsius.
    temperature: Option<f32>,
    /// The warmest of all sensors.
    hottest: Option<f32>,
    plugged: Option<bool>,
}

fn read(path: impl AsRef<Path>) -> Option<String> {
    Some(std::fs::read_to_string(path).ok()?.trim().to_string())
}

/// Total and idle processor time so far.
fn processor() -> Option<(u64, u64)> {
    let text = read("/proc/stat")?;
    let fields: Vec<u64> = text
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|f| f.parse().ok())
        .collect();
    Some((fields.iter().sum(), fields.get(3)? + fields.get(4)?))
}

fn busy(before: (u64, u64), now: (u64, u64)) -> f32 {
    let total = now.0.saturating_sub(before.0) as f32;
    if total == 0.0 {
        return 0.0;
    }
    100.0 * (1.0 - now.1.saturating_sub(before.1) as f32 / total)
}

#[derive(Serialize)]
struct Sensor {
    name: String,
    /// Degrees Celsius.
    value: f32,
}

/// Every temperature the kernel reports.
fn sensors() -> Vec<Sensor> {
    let list = |dir: &str| -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .collect();
        all.sort();
        all
    };
    let degrees = |path: PathBuf| -> Option<f32> {
        let raw: f32 = read(path)?.parse().ok()?;
        // Millidegrees, or on some phones tenths or whole degrees.
        let value = if raw.abs() >= 1000.0 {
            raw / 1000.0
        } else if raw.abs() >= 200.0 {
            raw / 10.0
        } else {
            raw
        };
        (value > 1.0 && value < 150.0).then_some(value)
    };
    let mut found = Vec::new();
    for zone in list("/sys/class/thermal") {
        if let (Some(name), Some(value)) = (read(zone.join("type")), degrees(zone.join("temp"))) {
            found.push(Sensor { name, value });
        }
    }
    for chip in list("/sys/class/hwmon") {
        let Some(chip_name) = read(chip.join("name")) else {
            continue;
        };
        for n in 1..=8 {
            let Some(value) = degrees(chip.join(format!("temp{n}_input"))) else {
                continue;
            };
            let label = read(chip.join(format!("temp{n}_label")));
            let name = match label {
                Some(label) => format!("{chip_name} {label}"),
                None => chip_name.clone(),
            };
            if !found.iter().any(|s| s.name == name) {
                found.push(Sensor { name, value });
            }
        }
    }
    found
}

fn memory() -> Option<f32> {
    let text = read("/proc/meminfo")?;
    let field = |name: &str| -> Option<f32> {
        let line = text.lines().find(|l| l.starts_with(name))?;
        line.split_whitespace().nth(1)?.parse().ok()
    };
    Some(100.0 * (1.0 - field("MemAvailable:")? / field("MemTotal:")?))
}

/// Bytes.
#[derive(Serialize)]
struct Space {
    total: u64,
    free: u64,
    /// What Trove's own directory takes.
    data: u64,
}

fn size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

fn space(dir: &Path) -> Option<Space> {
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a C string and `stat` is a plain struct that the call fills.
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut stat) == 0).then_some(stat)?
    };
    let block = stat.f_frsize as u64;
    let used = (stat.f_blocks - stat.f_bfree) as u64 * block;
    let free = stat.f_bavail as u64 * block;
    Some(Space {
        total: used + free,
        free,
        data: size(dir),
    })
}

fn disk(dir: &Path) -> Option<f32> {
    let space = space(dir)?;
    Some(100.0 * (space.total - space.free) as f32 / space.total as f32)
}

/// The machine's own battery: phones call it "battery", laptops "BAT0".
fn battery(supply: &Path) -> Option<PathBuf> {
    let named = supply.join("battery");
    if named.exists() {
        return Some(named);
    }
    std::fs::read_dir(supply)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path()))
        // A mouse's or headset's battery says it belongs to a device.
        .find(|p| {
            read(p.join("type")).as_deref() == Some("Battery")
                && read(p.join("scope")).as_deref() != Some("Device")
        })
}

/// Whether something is feeding the machine. Only what can: phones also list
/// charger chips and power they give to others, "online" at all times.
fn plugged(supply: &Path) -> Option<bool> {
    let online: Vec<bool> = std::fs::read_dir(supply)
        .ok()?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            read(p.join("type"))
                .is_some_and(|t| t == "Mains" || t == "Wireless" || t.starts_with("USB"))
        })
        .filter_map(|p| Some(read(p.join("online"))? != "0"))
        .collect();
    (!online.is_empty()).then(|| online.contains(&true))
}

/// Battery percent, temperature and whether a charger is connected.
fn power() -> (Option<f32>, Option<f32>, Option<bool>) {
    let supply = Path::new("/sys/class/power_supply");
    let own = battery(supply);
    let number = |name: &str| read(own.as_ref()?.join(name))?.parse::<f32>().ok();
    let plugged = plugged(supply);
    // Tenths of a degree.
    (
        number("capacity"),
        number("temp").map(|t| t / 10.0),
        plugged,
    )
}

fn sample(dir: &Path, cpu: f32) -> Sample {
    let (battery, temperature, plugged) = power();
    Sample {
        time: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        cpu,
        memory: memory().unwrap_or_default(),
        disk: disk(dir).unwrap_or_default(),
        battery,
        temperature,
        hottest: sensors().iter().map(|s| s.value).reduce(f32::max),
        plugged,
    }
}

pub(crate) fn backup_warning(dir: &Path) -> Option<&'static str> {
    let backups = dir.join("backups");
    match crate::backup::dailies(&backups) {
        Ok(copies) => match copies.last().filter(|copy| copy.recent()) {
            Some(copy) if copy.verified(&backups) => None,
            Some(_) => Some(
                "The daily database snapshot has not passed verification. Check Settings → Server.",
            ),
            None => {
                Some("No daily database snapshot in the last two days. Check Settings → Server.")
            }
        },
        Err(_) => Some("Could not check the daily database snapshots. See Settings → Server."),
    }
}

fn warnings(now: &Sample, backup: Option<&'static str>, vault: Option<bool>) -> Vec<&'static str> {
    [
        (now.plugged == Some(false), "The charger is not connected."),
        (now.battery.is_some_and(|b| b < 20.0), "The battery is low."),
        (
            now.temperature.is_some_and(|t| t >= 45.0),
            "The battery is hot.",
        ),
        (now.disk > 90.0, "The disk is nearly full."),
        (now.memory > 90.0, "Memory is nearly full."),
        (vault == Some(false), "Vaultwarden is not answering."),
    ]
    .into_iter()
    .filter_map(|(on, text)| on.then_some(text))
    .chain(backup)
    .collect()
}

fn keep(db: &Db, s: &Sample) -> rusqlite::Result<()> {
    let conn = db.lock();
    conn.execute(
        "INSERT OR REPLACE INTO samples VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        (
            s.time as i64,
            s.cpu,
            s.memory,
            s.disk,
            s.battery,
            s.temperature,
            s.hottest,
        ),
    )?;
    conn.execute(
        "DELETE FROM samples WHERE time < ?1",
        [s.time as i64 - i64::from(KEEP_HOURS) * 3600],
    )?;
    Ok(())
}

/// The average of each slice of the last `hours`, oldest first.
fn history(db: &Db, now: u64, hours: u32) -> rusqlite::Result<Vec<Sample>> {
    let span = i64::from(hours) * 3600;
    let slice = (span / POINTS).max(60);
    let conn = db.lock();
    let mut query = conn.prepare(
        "SELECT max(time), avg(cpu), avg(memory), avg(disk), avg(battery),
                avg(temperature), avg(hottest)
         FROM samples WHERE time > ?1 GROUP BY time / ?2 ORDER BY 1",
    )?;
    query
        .query_map((now as i64 - span, slice), |r| {
            Ok(Sample {
                time: r.get::<_, i64>(0)? as u64,
                cpu: r.get(1)?,
                memory: r.get(2)?,
                disk: r.get(3)?,
                battery: r.get(4)?,
                temperature: r.get(5)?,
                hottest: r.get(6)?,
                plugged: None,
            })
        })?
        .collect()
}

/// Samples every minute. It never returns.
pub async fn run(db: Db, dir: PathBuf) {
    let mut before = processor().unwrap_or_default();
    tokio::time::sleep(Duration::from_secs(1)).await;
    loop {
        let now = processor().unwrap_or_default();
        if let Err(e) = keep(&db, &sample(&dir, busy(before, now))) {
            crate::log::error("monitor", &e.to_string());
        }
        before = now;
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

#[derive(Serialize)]
struct Status {
    now: Sample,
    history: Vec<Sample>,
    sensors: Vec<Sensor>,
    space: Option<Space>,
    uptime: u64,
    warnings: Vec<&'static str>,
}

#[derive(Deserialize)]
struct Range {
    hours: Option<u32>,
}

pub fn routes(dir: &Path) -> Router<Db> {
    let dir: Arc<Path> = dir.into();
    Router::new().route(
        "/api/status",
        get(
            async move |State(db): State<Db>, Query(range): Query<Range>| {
                // A quarter second is enough to say how busy it is right now.
                let before = processor().unwrap_or_default();
                tokio::time::sleep(Duration::from_millis(250)).await;
                let now = sample(&dir, busy(before, processor().unwrap_or_default()));
                // Only watched if it is installed.
                let vault = if Path::new("/etc/init.d/vaultwarden").exists() {
                    Some(
                        tokio::net::TcpStream::connect("127.0.0.1:8222")
                            .await
                            .is_ok(),
                    )
                } else {
                    None
                };
                let hours = range.hours.unwrap_or(24).clamp(1, KEEP_HOURS);
                let history = history(&db, now.time, hours)?;
                let uptime = read("/proc/uptime")
                    .and_then(|t| t.split('.').next()?.parse().ok())
                    .unwrap_or_default();
                Result::Ok(Json(Status {
                    warnings: warnings(&now, backup_warning(&dir), vault),
                    now,
                    history,
                    sensors: sensors(),
                    space: space(&dir),
                    uptime,
                }))
            },
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_battery_and_what_feeds_it() {
        let dir = tempfile::tempdir().unwrap();
        let add = |name: &str, kind: &str, online: &str| {
            let at = dir.path().join(name);
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("type"), kind).unwrap();
            std::fs::write(at.join("online"), online).unwrap();
        };
        add("BAT0", "Battery", "1");
        assert_eq!(battery(dir.path()), Some(dir.path().join("BAT0")));
        // A charger chip that always says "online" feeds nothing.
        add("chip", "Unknown", "3");
        add("usb", "USB", "0");
        assert_eq!(plugged(dir.path()), Some(false));
        add("usb", "USB", "1");
        assert_eq!(plugged(dir.path()), Some(true));
    }
}
