//! Event-driven KDE Connect watcher over the Windows D-Bus session bus.
//! Runs on a single background thread only while the KDE Connect island is enabled.

use crate::dbus::Conn;
use crate::{util, Post};
use smooth_core::kdeconnect::*;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Cmd {
    Refresh,
    Ring(String),
    Ping(String),
    SendClipboard(String),
    ShareUrl(String, String),
    Browse(String),
    DismissNote(String, String),
    Stop,
}

/// Keeps the KDE Connect watcher thread alive as long as it is held.
pub struct Watch {
    tx: Sender<Cmd>,
}

impl Watch {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
    pub fn sender(&self) -> Sender<Cmd> {
        self.tx.clone()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
    }
}

pub fn watch(post: Post<Snapshot>) -> Watch {
    let (tx, rx) = channel();
    util::thread("kdeconnect", move || run(rx, post));
    Watch { tx }
}

fn run(rx: Receiver<Cmd>, post: Post<Snapshot>) {
    let mut last = Snapshot::default();
    let mut backoff = Duration::from_secs(5);
    let mut emit = |snap: &Snapshot| {
        if *snap != last {
            last = snap.clone();
            post(snap.clone());
        }
    };

    loop {
        if let Ok(mut conn) = Conn::connect_session() {
            if subscribe(&mut conn).is_ok() {
                if let Ok(mut snap) = fetch_snapshot(&mut conn) {
                    backoff = Duration::from_secs(5);
                    emit(&snap);
                    conn.set_read_timeout(Duration::from_millis(400));
                    let stop = event_loop(&mut conn, &rx, &mut snap, &mut emit);
                    if stop {
                        return;
                    }
                    continue;
                }
            }
        }

        let offline = Snapshot { state: DaemonState::NoDaemon, devices: vec![] };
        emit(&offline);
        match rx.recv_timeout(backoff) {
            Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Cmd::Refresh) => backoff = Duration::from_secs(5),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

fn subscribe(conn: &mut Conn) -> Result<(), String> {
    for iface in [DAEMON_IFACE, DEVICE_IFACE, BATTERY_IFACE, CONNECTIVITY_IFACE, NOTIFICATIONS_IFACE] {
        conn.add_match(&format!("type='signal',interface='{iface}'"))?;
    }
    Ok(())
}

fn event_loop(conn: &mut Conn, rx: &Receiver<Cmd>, snap: &mut Snapshot, emit: &mut impl FnMut(&Snapshot)) -> bool {
    loop {
        loop {
            match rx.try_recv() {
                Ok(Cmd::Stop) => return true,
                Ok(Cmd::Refresh) => match fetch_snapshot(conn) {
                    Ok(fresh) => {
                        *snap = fresh;
                        emit(snap);
                    }
                    Err(_) => return false,
                },
                Ok(cmd) => exec_cmd(conn, cmd),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return true,
            }
        }
        match conn.recv_timeout() {
            Ok(Some(msg)) => {
                let mut refetch = false;
                let mut changed = false;
                if let Some(iface) = msg.interface.as_deref() {
                    let member = msg.member.as_deref().unwrap_or("");
                    match (iface, member) {
                        (DAEMON_IFACE, "deviceAdded" | "deviceRemoved" | "deviceListChanged") => refetch = true,
                        (DEVICE_IFACE, "reachableChanged" | "pairStateChanged" | "pluginsChanged") => refetch = true,
                        (DEVICE_IFACE, "nameChanged") => {
                            if let (Some((id, _)), Some(name)) = (msg.path.as_deref().and_then(parse_device_path), msg.body.first().and_then(Value::as_str)) {
                                if let Some(d) = snap.devices.iter_mut().find(|d| d.id == id) {
                                    d.name = name.to_string();
                                    changed = true;
                                }
                            }
                        }
                        (BATTERY_IFACE, "refreshed") => {
                            if let (Some((id, _)), Some(charging), Some(charge)) =
                                (msg.path.as_deref().and_then(parse_device_path), msg.body.first().and_then(Value::as_bool), msg.body.get(1).and_then(Value::as_i32))
                            {
                                if let Some(d) = snap.devices.iter_mut().find(|d| d.id == id) {
                                    d.battery = Some(Battery::from_raw(charge, charging, true));
                                    changed = true;
                                }
                            }
                        }
                        (CONNECTIVITY_IFACE, "refreshed") => {
                            if let (Some((id, _)), Some(net_type), Some(strength)) =
                                (msg.path.as_deref().and_then(parse_device_path), msg.body.first().and_then(Value::as_str), msg.body.get(1).and_then(Value::as_i32))
                            {
                                if let Some(d) = snap.devices.iter_mut().find(|d| d.id == id) {
                                    d.connectivity = Some(Connectivity::from_raw(net_type.to_string(), strength));
                                    changed = true;
                                }
                            }
                        }
                        (NOTIFICATIONS_IFACE, "notificationPosted" | "notificationRemoved" | "allNotificationsRemoved") => {
                            if let Some((id, _)) = msg.path.as_deref().and_then(parse_device_path) {
                                if let Some(d) = snap.devices.iter_mut().find(|d| d.id == id) {
                                    d.notifications = fetch_notifications(conn, id);
                                    changed = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if refetch {
                    match fetch_snapshot(conn) {
                        Ok(fresh) => {
                            *snap = fresh;
                            emit(snap);
                        }
                        Err(_) => return false,
                    }
                } else if changed {
                    emit(snap);
                }
            }
            Ok(None) => {}
            Err(_) => return false,
        }
    }
}

fn exec_cmd(conn: &mut Conn, cmd: Cmd) {
    match cmd {
        Cmd::Ring(id) => {
            let _ = conn.call_no_reply(SERVICE, &plugin_path(&id, "findmyphone"), FIND_IFACE, "ring", vec![]);
        }
        Cmd::Ping(id) => {
            let _ = conn.call_no_reply(SERVICE, &plugin_path(&id, "ping"), PING_IFACE, "sendPing", vec![]);
        }
        Cmd::SendClipboard(id) => {
            let _ = conn.call_no_reply(SERVICE, &plugin_path(&id, "clipboard"), CLIPBOARD_IFACE, "sendClipboard", vec![]);
        }
        Cmd::ShareUrl(id, url) => {
            let _ = conn.call_no_reply(SERVICE, &plugin_path(&id, "share"), SHARE_IFACE, "shareUrl", vec![Value::String(url)]);
        }
        Cmd::Browse(id) => {
            let _ = conn.call_no_reply(SERVICE, &plugin_path(&id, "sftp"), SFTP_IFACE, "startBrowsing", vec![]);
        }
        Cmd::DismissNote(id, note_id) => {
            let _ = conn.call_no_reply(SERVICE, &notification_path(&id, &note_id), NOTIFICATION_IFACE, "dismiss", vec![]);
        }
        Cmd::Refresh | Cmd::Stop => {}
    }
}

fn get_prop(conn: &mut Conn, path: &str, iface: &str, prop: &str) -> Result<Value, String> {
    let reply = conn.call(SERVICE, path, PROPS_IFACE, "Get", vec![Value::String(iface.into()), Value::String(prop.into())])?;
    reply.body.into_iter().next().ok_or_else(|| "empty property reply".into())
}

fn fetch_snapshot(conn: &mut Conn) -> Result<Snapshot, String> {
    // Query paired devices (`onlyReachable = false, onlyPaired = true`).
    let reply = conn.call(SERVICE, DAEMON_PATH, DAEMON_IFACE, "devices", vec![Value::Bool(false), Value::Bool(true)])?;
    let ids = reply.body.first().and_then(Value::as_strings).unwrap_or_default();
    if ids.is_empty() {
        return Ok(Snapshot { state: DaemonState::NoDevice, devices: vec![] });
    }
    let mut devices = Vec::with_capacity(ids.len());
    for id in ids {
        let path = device_path(&id);
        let name = get_prop(conn, &path, DEVICE_IFACE, "name").ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| id.clone());
        let kind = get_prop(conn, &path, DEVICE_IFACE, "type").ok().and_then(|v| v.as_str().map(DeviceType::parse)).unwrap_or_default();
        let reachable = get_prop(conn, &path, DEVICE_IFACE, "isReachable").ok().and_then(|v| v.as_bool()).unwrap_or(false);
        let paired = get_prop(conn, &path, DEVICE_IFACE, "isPaired").ok().and_then(|v| v.as_bool()).unwrap_or(true);
        let plugins = conn.call(SERVICE, &path, DEVICE_IFACE, "loadedPlugins", vec![]).ok().and_then(|r| r.body.first().and_then(Value::as_strings)).unwrap_or_default();

        let mut dev = Device { id: id.clone(), name, kind, paired, reachable, plugins, ..Default::default() };
        if dev.reachable {
            if dev.has_plugin(PLUGIN_BATTERY) {
                let bp = battery_path(&id);
                let charge = get_prop(conn, &bp, BATTERY_IFACE, "charge").ok().and_then(|v| v.as_i32()).unwrap_or(-1);
                let charging = get_prop(conn, &bp, BATTERY_IFACE, "isCharging").ok().and_then(|v| v.as_bool()).unwrap_or(false);
                let has_battery = get_prop(conn, &bp, BATTERY_IFACE, "hasBattery").ok().and_then(|v| v.as_bool()).unwrap_or(charge >= 0);
                dev.battery = Some(Battery::from_raw(charge, charging, has_battery));
            }
            if dev.has_plugin(PLUGIN_CONNECTIVITY) {
                let cp = connectivity_path(&id);
                let net_type = get_prop(conn, &cp, CONNECTIVITY_IFACE, "cellularNetworkType").ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                let strength = get_prop(conn, &cp, CONNECTIVITY_IFACE, "cellularNetworkStrength").ok().and_then(|v| v.as_i32()).unwrap_or(-1);
                if !net_type.is_empty() || strength >= 0 {
                    dev.connectivity = Some(Connectivity::from_raw(net_type, strength.max(0)));
                }
            }
            if dev.has_plugin(PLUGIN_NOTIFICATIONS) {
                dev.notifications = fetch_notifications(conn, &id);
            }
        }
        devices.push(dev);
    }
    Ok(Snapshot { state: DaemonState::Ready, devices })
}

fn fetch_notifications(conn: &mut Conn, device_id: &str) -> Vec<PhoneNote> {
    let Ok(reply) = conn.call(SERVICE, &notifications_path(device_id), NOTIFICATIONS_IFACE, "activeNotifications", vec![]) else {
        return vec![];
    };
    let ids = reply.body.first().and_then(Value::as_strings).unwrap_or_default();
    let mut notes = Vec::with_capacity(ids.len().min(12));
    for note_id in ids.into_iter().take(12) {
        let p = notification_path(device_id, &note_id);
        let app = get_prop(conn, &p, NOTIFICATION_IFACE, "appName").ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        let title = get_prop(conn, &p, NOTIFICATION_IFACE, "title").ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        let text = get_prop(conn, &p, NOTIFICATION_IFACE, "text").ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        let silent = get_prop(conn, &p, NOTIFICATION_IFACE, "silent").ok().and_then(|v| v.as_bool()).unwrap_or(false);
        if !app.is_empty() || !title.is_empty() || !text.is_empty() {
            notes.push(PhoneNote { id: note_id, app, title, text, silent });
        }
    }
    notes
}

/// Launches the KDE Connect desktop app if installed via standalone installer or PATH.
pub fn open_app() {
    let mut candidates: Vec<PathBuf> = vec![];
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(var) {
            let base = PathBuf::from(root).join("KDE Connect").join("bin");
            candidates.push(base.join("kdeconnect-app.exe"));
            candidates.push(base.join("kdeconnect-indicator.exe"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local).join("Programs").join("KDE Connect").join("bin");
        candidates.push(base.join("kdeconnect-app.exe"));
        candidates.push(base.join("kdeconnect-indicator.exe"));
    }
    for exe in candidates {
        if exe.is_file() {
            util::run(&exe.to_string_lossy(), "", false);
            return;
        }
    }
    util::open("kdeconnect-app");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn probe_live_snapshot() {
        let mut conn = Conn::connect_session().expect("connect_session");
        let snap = fetch_snapshot(&mut conn).expect("fetch_snapshot");
        println!("state={:?} devices={:#?}", snap.state, snap.devices);
        assert_ne!(snap.state, DaemonState::NoDaemon);
    }
}
