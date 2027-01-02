//! Minimal synchronous D-Bus v1 TCP client for Windows (`libdbus` autolaunch compatible).
//! Discovers the running session bus via `DBUS_SESSION_BUS_ADDRESS` or the `DBusDaemonAddressInfo`
//! named shared memory mapping published by `dbus-daemon.exe`.

use smooth_core::kdeconnect::{decode_message, encode_message, hex_encode, message_len, parse_address, Address, Message, Value, MSG_ERROR, MSG_RETURN, MSG_SIGNAL};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenUser, SID, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const DBUS_SERVICE: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const DBUS_IFACE: &str = "org.freedesktop.DBus";
const MAX_MSG_BYTES: usize = 4 * 1024 * 1024;

pub struct Conn {
    stream: TcpStream,
    serial: u32,
    pending: VecDeque<Message>,
    read_timeout: Duration,
}

impl Conn {
    /// Connects to the active Windows D-Bus session bus, if one is running.
    pub fn connect_session() -> Result<Self, String> {
        let raw = find_session_address().ok_or_else(|| "no active D-Bus session bus".to_string())?;
        let addr = parse_address(&raw).ok_or_else(|| format!("unsupported D-Bus address: {raw}"))?;
        Self::connect(&addr)
    }

    pub fn connect(addr: &Address) -> Result<Self, String> {
        let host = if addr.host.eq_ignore_ascii_case("localhost") { "127.0.0.1" } else { addr.host.as_str() };
        let target = format!("{host}:{}", addr.port);
        let mut addrs: Vec<_> = target.to_socket_addrs().map_err(|e| e.to_string())?.collect();
        if addrs.is_empty() {
            return Err("cannot resolve D-Bus host".into());
        }
        // Prefer IPv4 first because `libdbus` on Windows listens on `127.0.0.1`.
        addrs.sort_by_key(|a| !a.is_ipv4());
        let mut last_err = String::new();
        let mut stream = None;
        for sock_addr in addrs {
            match TcpStream::connect_timeout(&sock_addr, Duration::from_secs(3)) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        let mut stream = stream.ok_or(last_err)?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));

        // `nonce-tcp` requires sending the 16-byte nonce file contents before the SASL NUL byte.
        if let Some(nonce_path) = &addr.nonce_file {
            let nonce = std::fs::read(nonce_path).map_err(|e| format!("failed to read nonce file: {e}"))?;
            stream.write_all(&nonce).map_err(|e| e.to_string())?;
        }

        authenticate(&mut stream)?;
        let mut conn = Self { stream, serial: 1, pending: VecDeque::new(), read_timeout: Duration::from_millis(250) };
        let _ = conn.call(DBUS_SERVICE, DBUS_PATH, DBUS_IFACE, "Hello", vec![])?;
        let _ = conn.stream.set_read_timeout(Some(conn.read_timeout));
        Ok(conn)
    }

    pub fn set_read_timeout(&mut self, timeout: Duration) {
        self.read_timeout = timeout;
        let _ = self.stream.set_read_timeout(Some(timeout));
    }

    fn next_serial(&mut self) -> u32 {
        let s = self.serial;
        self.serial = self.serial.wrapping_add(1).max(1);
        s
    }

    pub fn send(&mut self, msg: &Message) -> Result<(), String> {
        let wire = encode_message(msg);
        self.stream.write_all(&wire).map_err(|e| e.to_string())
    }

    pub fn call(&mut self, dest: &str, path: &str, iface: &str, member: &str, body: Vec<Value>) -> Result<Message, String> {
        let serial = self.next_serial();
        let req = Message::method_call(serial, dest, path, iface, member, body);
        self.send(&req)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let prev = self.read_timeout;
        let _ = self.stream.set_read_timeout(Some(Duration::from_secs(2)));
        let result = loop {
            if Instant::now() >= deadline {
                break Err(format!("timed out waiting for {iface}.{member}"));
            }
            match read_one(&mut self.stream) {
                Ok(msg) if (msg.msg_type == MSG_RETURN || msg.msg_type == MSG_ERROR) && msg.reply_serial == Some(serial) => {
                    if msg.msg_type == MSG_ERROR {
                        let detail = msg.body.first().and_then(Value::as_str).unwrap_or("");
                        break Err(format!("{}: {detail}", msg.error_name.as_deref().unwrap_or("DBusError")));
                    }
                    break Ok(msg);
                }
                Ok(msg) => {
                    if msg.msg_type == MSG_SIGNAL {
                        self.pending.push_back(msg);
                    }
                }
                Err(ReadErr::Timeout) => continue,
                Err(ReadErr::Fatal(e)) => break Err(e),
            }
        };
        let _ = self.stream.set_read_timeout(Some(prev));
        result
    }

    pub fn call_no_reply(&mut self, dest: &str, path: &str, iface: &str, member: &str, body: Vec<Value>) -> Result<(), String> {
        let serial = self.next_serial();
        let mut req = Message::method_call(serial, dest, path, iface, member, body);
        req.flags = 1; // NO_REPLY_EXPECTED
        self.send(&req)
    }

    pub fn add_match(&mut self, rule: &str) -> Result<(), String> {
        let _ = self.call(DBUS_SERVICE, DBUS_PATH, DBUS_IFACE, "AddMatch", vec![Value::String(rule.into())])?;
        Ok(())
    }

    /// Returns the next buffered or incoming message, `Ok(None)` on read timeout, or `Err` on disconnect.
    pub fn recv_timeout(&mut self) -> Result<Option<Message>, String> {
        if let Some(m) = self.pending.pop_front() {
            return Ok(Some(m));
        }
        match read_one(&mut self.stream) {
            Ok(m) => Ok(Some(m)),
            Err(ReadErr::Timeout) => Ok(None),
            Err(ReadErr::Fatal(e)) => Err(e),
        }
    }
}

enum ReadErr {
    Timeout,
    Fatal(String),
}

fn read_exact_kind(stream: &mut TcpStream, buf: &mut [u8], allow_timeout: bool) -> Result<(), ReadErr> {
    let mut filled = 0;
    while filled < buf.len() {
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Err(ReadErr::Fatal("D-Bus connection closed".into())),
            Ok(n) => filled += n,
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(ref e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
                if allow_timeout && filled == 0 {
                    return Err(ReadErr::Timeout);
                }
                if filled == 0 {
                    return Err(ReadErr::Timeout);
                }
                return Err(ReadErr::Fatal("timed out mid-message".into()));
            }
            Err(e) => return Err(ReadErr::Fatal(e.to_string())),
        }
    }
    Ok(())
}

fn read_one(stream: &mut TcpStream) -> Result<Message, ReadErr> {
    let mut prefix = [0u8; 16];
    read_exact_kind(stream, &mut prefix, true)?;
    let total = message_len(&prefix).map_err(|e| ReadErr::Fatal(e.into()))?;
    if !(16..=MAX_MSG_BYTES).contains(&total) {
        return Err(ReadErr::Fatal(format!("invalid D-Bus message size: {total}")));
    }
    let mut buf = vec![0u8; total];
    buf[..16].copy_from_slice(&prefix);
    if total > 16 {
        read_exact_kind(stream, &mut buf[16..], false)?;
    }
    decode_message(&buf).map_err(|e| ReadErr::Fatal(e.into()))
}

// ---------------------------------------------------------------------------
// Session bus discovery (DBUS_SESSION_BUS_ADDRESS + libdbus shared memory)
// ---------------------------------------------------------------------------

pub fn find_session_address() -> Option<String> {
    if let Ok(env) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        if !env.trim().is_empty() && !env.trim().starts_with("autolaunch:") {
            return Some(env);
        }
    }
    let mut candidates = Vec::with_capacity(24);
    let sid = current_user_sid();
    let scopes = install_path_scopes();
    for prefix in ["", r"Local\", r"Global\"] {
        if let Some(ref sid) = sid {
            candidates.push(format!("{prefix}DBusDaemonAddressInfo-{sid}"));
        }
        for scope in &scopes {
            candidates.push(format!("{prefix}DBusDaemonAddressInfo-{scope}"));
            if let Some(ref sid) = sid {
                candidates.push(format!("{prefix}DBusDaemonAddressInfo-{sid}-{scope}"));
                candidates.push(format!("{prefix}DBusDaemonAddressInfo-{scope}-{sid}"));
            }
        }
        candidates.push(format!("{prefix}DBusDaemonAddressInfo"));
    }
    for name in candidates {
        if let Some(addr) = read_shared_memory_string(&name) {
            if !addr.is_empty() {
                return Some(addr);
            }
        }
    }
    None
}

/// Candidate `libdbus` `autolaunch:scope=*install-path` identifiers for standard KDE Connect install dirs.
fn install_path_scopes() -> Vec<String> {
    let mut dirs = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Programs").join("KDE Connect"));
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(var) {
            dirs.push(PathBuf::from(root).join("KDE Connect"));
        }
    }
    let mut scopes = Vec::new();
    for dir in dirs {
        let base = dir.to_string_lossy().into_owned();
        let bin = dir.join("bin").to_string_lossy().into_owned();
        for raw in [base, bin] {
            let trimmed = raw.trim_end_matches(['\\', '/']).to_string();
            for variant in [
                trimmed.clone(),
                format!("{trimmed}\\"),
                trimmed.to_ascii_lowercase(),
                format!("{}\\", trimmed.to_ascii_lowercase()),
                trimmed.replace('\\', "/"),
                format!("{}/", trimmed.replace('\\', "/")),
                trimmed.replace('\\', "/").to_ascii_lowercase(),
                format!("{}/", trimmed.replace('\\', "/").to_ascii_lowercase()),
            ] {
                let h = hex_encode(&sha1(variant.as_bytes()));
                if !scopes.contains(&h) {
                    scopes.push(h);
                }
                if !scopes.contains(&variant) {
                    scopes.push(variant);
                }
            }
        }
    }
    scopes
}

fn read_shared_memory_string(name: &str) -> Option<String> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let handle = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(wide.as_ptr())).ok()?;
        let view: MEMORY_MAPPED_VIEW_ADDRESS = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            let _ = CloseHandle(handle);
            return None;
        }
        // `libdbus` writes a NUL-terminated ASCII bus address (at most ~1 KB) into the mapping.
        let bytes = std::slice::from_raw_parts(view.Value as *const u8, 2048);
        let len = bytes.iter().position(|&b| b == 0).unwrap_or(0);
        let s = std::str::from_utf8(&bytes[..len]).ok().map(|s| s.trim().to_string());
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(handle);
        s.filter(|s| !s.is_empty())
    }
}

/// Returns the current process user's Windows SID string (e.g. `S-1-5-21-...`).
pub fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), needed, &mut needed).is_ok();
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        format_sid(user.User.Sid.0 as *const SID)
    }
}

unsafe fn format_sid(sid: *const SID) -> Option<String> {
    if sid.is_null() {
        return None;
    }
    let sid = unsafe { &*sid };
    let rev = sid.Revision;
    let count = sid.SubAuthorityCount as usize;
    let id_auth = &sid.IdentifierAuthority.Value;
    let auth: u64 = ((id_auth[0] as u64) << 40) | ((id_auth[1] as u64) << 32) | ((id_auth[2] as u64) << 24) | ((id_auth[3] as u64) << 16) | ((id_auth[4] as u64) << 8) | (id_auth[5] as u64);
    let mut out = format!("S-{rev}-{auth}");
    let sub_ptr = sid.SubAuthority.as_ptr();
    for i in 0..count {
        let sub = unsafe { *sub_ptr.add(i) };
        out.push('-');
        out.push_str(&sub.to_string());
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// SASL authentication (EXTERNAL -> DBUS_COOKIE_SHA1 -> ANONYMOUS)
// ---------------------------------------------------------------------------

fn authenticate(stream: &mut TcpStream) -> Result<(), String> {
    stream.write_all(&[0u8]).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);

    let send_line = |s: &mut TcpStream, line: &str| -> Result<(), String> { s.write_all(format!("{line}\r\n").as_bytes()).map_err(|e| e.to_string()) };
    let read_line = |r: &mut BufReader<TcpStream>| -> Result<String, String> {
        let mut line = String::new();
        let n = r.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("D-Bus closed during auth".into());
        }
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    };

    // 1. Try EXTERNAL with the current Windows SID hex-encoded.
    if let Some(sid) = current_user_sid() {
        send_line(stream, &format!("AUTH EXTERNAL {}", hex_encode(sid.as_bytes())))?;
        let resp = read_line(&mut reader)?;
        if resp.starts_with("OK ") {
            send_line(stream, "BEGIN")?;
            return Ok(());
        }
    }

    // 2. Try DBUS_COOKIE_SHA1 using %USERPROFILE%\.dbus-keyrings.
    let user = std::env::var("USERNAME").unwrap_or_default();
    if !user.is_empty() {
        send_line(stream, &format!("AUTH DBUS_COOKIE_SHA1 {}", hex_encode(user.as_bytes())))?;
        let resp = read_line(&mut reader)?;
        if let Some(hex_data) = resp.strip_prefix("DATA ") {
            if let Some(raw_bytes) = smooth_core::kdeconnect::hex_decode(hex_data) {
                let text = String::from_utf8_lossy(&raw_bytes);
                let mut parts = text.split_whitespace();
                if let (Some(context), Some(id), Some(server_challenge)) = (parts.next(), parts.next(), parts.next()) {
                    if let Some(cookie) = read_dbus_cookie(context, id) {
                        let client_challenge = format!("{:016x}{:016x}", std::process::id(), crate::util::now());
                        let combined = format!("{server_challenge}:{client_challenge}:{cookie}");
                        let digest = hex_encode(&sha1(combined.as_bytes()));
                        let reply = format!("{client_challenge} {digest}");
                        send_line(stream, &format!("DATA {}", hex_encode(reply.as_bytes())))?;
                        let resp2 = read_line(&mut reader)?;
                        if resp2.starts_with("OK ") {
                            send_line(stream, "BEGIN")?;
                            return Ok(());
                        }
                    } else {
                        send_line(stream, "CANCEL")?;
                        let _ = read_line(&mut reader);
                    }
                } else {
                    send_line(stream, "CANCEL")?;
                    let _ = read_line(&mut reader);
                }
            } else {
                send_line(stream, "CANCEL")?;
                let _ = read_line(&mut reader);
            }
        }
    }

    // 3. Fallback: ANONYMOUS (in case the local daemon allows it).
    send_line(stream, "AUTH ANONYMOUS")?;
    let resp = read_line(&mut reader)?;
    if resp.starts_with("OK ") {
        send_line(stream, "BEGIN")?;
        return Ok(());
    }
    Err(format!("D-Bus authentication rejected: {resp}"))
}

fn read_dbus_cookie(context: &str, cookie_id: &str) -> Option<String> {
    if context.contains(['/', '\\', '.']) {
        return None;
    }
    let home = std::env::var_os("USERPROFILE")?;
    let path = PathBuf::from(home).join(".dbus-keyrings").join(context);
    let content = std::fs::read_to_string(path).ok()?;
    for line in content.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(id), Some(_time), Some(cookie)) = (parts.next(), parts.next(), parts.next()) {
            if id == cookie_id {
                return Some(cookie.to_string());
            }
        }
    }
    None
}

/// Compact RFC 3174 / FIPS 180-4 SHA-1 for `DBUS_COOKIE_SHA1` auth only.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, val) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&val.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_rfc_vector() {
        assert_eq!(hex_encode(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn reads_current_user_sid() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    #[test]
    #[ignore]
    fn probe_live_kdeconnect_dbus() {
        let addr = find_session_address();
        println!("session_addr={addr:?}");
        let mut conn = Conn::connect_session().expect("connect_session");
        let reply = conn
            .call(smooth_core::kdeconnect::SERVICE, smooth_core::kdeconnect::DAEMON_PATH, smooth_core::kdeconnect::DAEMON_IFACE, "devices", vec![Value::Bool(false), Value::Bool(true)])
            .expect("daemon.devices");
        println!("devices={:?}", reply.body);
    }
}
