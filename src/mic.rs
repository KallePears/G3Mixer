use crate::protocol::{self, MIC_BATTERY, MIC_LINK, MIC_SYNC};
use hidapi::{DeviceInfo, HidApi, HidDevice};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

const VID: u16 = 0x352f;
const RECEIVER: u16 = 0x041f;
const WIRED: [u16; 2] = [0x041e, 0x0427];

struct Link {
    dev: HidDevice,
    id: u8,
    wired: bool,
}

pub fn spawn(updates: Sender<Option<Option<u8>>>) {
    thread::spawn(move || loop {
        if let Some(link) = open() {
            watch(&link, &updates);
            let _ = updates.send(None);
        }
        thread::sleep(Duration::from_secs(3));
    });
}

fn is_mic(d: &DeviceInfo) -> bool {
    d.vendor_id() == VID && (d.product_id() == RECEIVER || WIRED.contains(&d.product_id()))
}

fn is_control(d: &DeviceInfo) -> bool {
    let path = d.path().to_string_lossy().to_lowercase();
    path.contains("mi_00&col03") || d.usage_page() >= 0xff00
}

fn open() -> Option<Link> {
    let api = HidApi::new().ok()?;
    let mut candidates: Vec<&DeviceInfo> = api
        .device_list()
        .filter(|d| is_mic(d) && is_control(d))
        .collect();
    candidates.sort_by_key(|d| !d.path().to_string_lossy().to_lowercase().contains("col03"));
    candidates.into_iter().find_map(|d| {
        let dev = api.open_path(d.path()).ok()?;
        let mut desc = [0u8; 4096];
        let id = dev
            .get_report_descriptor(&mut desc)
            .map(|n| protocol::output_report_id(&desc[..n]))
            .unwrap_or(0);
        let link = Link {
            dev,
            id,
            wired: d.product_id() != RECEIVER,
        };
        ask(&link, MIC_LINK).then_some(link)
    })
}

fn ask(link: &Link, addr: u16) -> bool {
    let frame = protocol::with_report_id(protocol::read_frame(addr), link.id);
    link.dev.write(&frame).is_ok()
}

fn ask_battery(link: &Link) -> bool {
    MIC_BATTERY.iter().all(|&addr| ask(link, addr))
}

fn watch(link: &Link, updates: &Sender<Option<Option<u8>>>) {
    let mut buf = [0u8; 65];
    let mut linked = 0u16;
    let mut sync: Option<u16> = None;
    let mut batteries: [Option<u16>; 2] = [None, None];
    let mut shown: Option<Option<u8>> = None;
    let mut next_poll = Instant::now();
    let mut recheck: Option<Instant> = None;
    let mut errors = 0;
    loop {
        if Instant::now() >= next_poll {
            if !((link.wired || ask(link, MIC_LINK)) && ask_battery(link)) {
                return;
            }
            let wait = if matches!(shown, Some(Some(_))) {
                20
            } else {
                3
            };
            next_poll = Instant::now() + Duration::from_secs(wait);
        }
        if recheck.is_some_and(|t| Instant::now() >= t) {
            recheck = None;
            if !ask_battery(link) {
                return;
            }
        }
        let n = match link.dev.read_timeout(&mut buf, 250) {
            Ok(n) => n,
            Err(_) => {
                errors += 1;
                if errors >= 5 {
                    return;
                }
                continue;
            }
        };
        errors = 0;
        for (addr, value) in protocol::parse(&buf[..n]) {
            match addr {
                MIC_LINK => {
                    if value != linked {
                        recheck = Some(Instant::now() + Duration::from_millis(500));
                    }
                    linked = value;
                }
                MIC_SYNC => {
                    if sync != Some(value) {
                        recheck = Some(Instant::now() + Duration::from_millis(500));
                    }
                    sync = Some(value);
                }
                a if a == MIC_BATTERY[0] => batteries[0] = Some(value),
                a if a == MIC_BATTERY[1] => batteries[1] = Some(value),
                _ => {}
            }
        }
        let status = protocol::mic_battery(linked, batteries, link.wired);
        if status != shown {
            shown = status;
            let _ = updates.send(status);
        }
    }
}
