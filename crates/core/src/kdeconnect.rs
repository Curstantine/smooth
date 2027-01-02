//! KDE Connect domain model, helpers, and minimal D-Bus v1 wire codec.
//! Everything here is pure Rust and unit-tested without Windows or a live daemon.

use std::fmt;

pub const SERVICE: &str = "org.kde.kdeconnect";
pub const DAEMON_PATH: &str = "/modules/kdeconnect";
pub const DAEMON_IFACE: &str = "org.kde.kdeconnect.daemon";
pub const DEVICE_IFACE: &str = "org.kde.kdeconnect.device";
pub const BATTERY_IFACE: &str = "org.kde.kdeconnect.device.battery";
pub const CONNECTIVITY_IFACE: &str = "org.kde.kdeconnect.device.connectivity_report";
pub const NOTIFICATIONS_IFACE: &str = "org.kde.kdeconnect.device.notifications";
pub const NOTIFICATION_IFACE: &str = "org.kde.kdeconnect.device.notifications.notification";
pub const FIND_IFACE: &str = "org.kde.kdeconnect.device.findmyphone";
pub const PING_IFACE: &str = "org.kde.kdeconnect.device.ping";
pub const CLIPBOARD_IFACE: &str = "org.kde.kdeconnect.device.clipboard";
pub const SHARE_IFACE: &str = "org.kde.kdeconnect.device.share";
pub const SFTP_IFACE: &str = "org.kde.kdeconnect.device.sftp";
pub const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";

pub const PLUGIN_BATTERY: &str = "kdeconnect_battery";
pub const PLUGIN_CONNECTIVITY: &str = "kdeconnect_connectivity_report";
pub const PLUGIN_NOTIFICATIONS: &str = "kdeconnect_notifications";
pub const PLUGIN_FIND: &str = "kdeconnect_findmyphone";
pub const PLUGIN_PING: &str = "kdeconnect_ping";
pub const PLUGIN_CLIPBOARD: &str = "kdeconnect_clipboard";
pub const PLUGIN_SHARE: &str = "kdeconnect_share";
pub const PLUGIN_SFTP: &str = "kdeconnect_sftp";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceType {
    #[default]
    Unknown,
    Phone,
    Tablet,
    Desktop,
    Laptop,
    Tv,
}

impl DeviceType {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "phone" | "smartphone" => Self::Phone,
            "tablet" => Self::Tablet,
            "desktop" => Self::Desktop,
            "laptop" => Self::Laptop,
            "tv" => Self::Tv,
            _ => Self::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Phone => "Phone",
            Self::Tablet => "Tablet",
            Self::Desktop => "Desktop",
            Self::Laptop => "Laptop",
            Self::Tv => "TV",
            Self::Unknown => "Device",
        }
    }

    pub fn is_mobile(self) -> bool {
        matches!(self, Self::Phone | Self::Tablet)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Battery {
    pub charge: u8,
    pub charging: bool,
    pub has_battery: bool,
}

impl Battery {
    pub fn from_raw(charge: i32, charging: bool, has_battery: bool) -> Self {
        Self { charge: charge.clamp(0, 100) as u8, charging, has_battery: has_battery && charge >= 0 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Connectivity {
    pub network_type: String,
    /// Signal strength on a 0..=4 scale.
    pub strength: i32,
}

impl Connectivity {
    pub fn from_raw(network_type: String, strength: i32) -> Self {
        Self { network_type: network_type.trim().to_string(), strength: strength.clamp(0, 4) }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhoneNote {
    pub id: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub silent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: DeviceType,
    pub paired: bool,
    pub reachable: bool,
    pub plugins: Vec<String>,
    pub battery: Option<Battery>,
    pub connectivity: Option<Connectivity>,
    pub notifications: Vec<PhoneNote>,
}

impl Device {
    pub fn has_plugin(&self, name: &str) -> bool {
        self.plugins.iter().any(|p| p == name)
    }

    /// A usable battery reading, if the device reports one.
    pub fn battery_reading(&self) -> Option<Battery> {
        self.battery.filter(|b| b.has_battery)
    }

    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DaemonState {
    #[default]
    NoDaemon,
    NoDevice,
    Ready,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub state: DaemonState,
    pub devices: Vec<Device>,
}

impl Snapshot {
    /// Picks the device shown on the bar and at the top of the panel.
    /// Priority: preferred ID (if present and reachable) -> reachable mobile device with battery
    /// -> reachable device with battery -> any reachable device -> preferred ID (even offline) -> first paired device.
    pub fn primary(&self, preferred: &str) -> Option<&Device> {
        if !preferred.is_empty() {
            if let Some(d) = self.devices.iter().find(|d| d.id == preferred && d.reachable) {
                return Some(d);
            }
        }
        let best = self.devices.iter().filter(|d| d.reachable).max_by_key(|d| (d.battery_reading().is_some(), d.kind.is_mobile(), d.kind == DeviceType::Phone));
        if best.is_some() {
            return best;
        }
        if !preferred.is_empty() {
            if let Some(d) = self.devices.iter().find(|d| d.id == preferred) {
                return Some(d);
            }
        }
        self.devices.iter().max_by_key(|d| (d.kind == DeviceType::Phone, d.kind.is_mobile()))
    }
}

pub fn device_path(id: &str) -> String {
    format!("{DAEMON_PATH}/devices/{id}")
}

pub fn battery_path(id: &str) -> String {
    format!("{DAEMON_PATH}/devices/{id}/battery")
}

pub fn connectivity_path(id: &str) -> String {
    format!("{DAEMON_PATH}/devices/{id}/connectivity_report")
}

pub fn notifications_path(id: &str) -> String {
    format!("{DAEMON_PATH}/devices/{id}/notifications")
}

pub fn notification_path(id: &str, note_id: &str) -> String {
    format!("{DAEMON_PATH}/devices/{id}/notifications/{note_id}")
}

pub fn plugin_path(id: &str, plugin: &str) -> String {
    format!("{DAEMON_PATH}/devices/{id}/{plugin}")
}

/// Extract `(device_id, rest)` from `/modules/kdeconnect/devices/<id>` or subpaths.
pub fn parse_device_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("/modules/kdeconnect/devices/")?;
    match rest.find('/') {
        Some(i) => Some((&rest[..i], &rest[i + 1..])),
        None => Some((rest, "")),
    }
}

pub fn is_url(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    ["https://", "http://", "ftp://", "mailto:"].iter().any(|p| lower.starts_with(p)) && s.len() > 8
}

/// Converts a Windows file path like `C:\Users\Me\My File.png` into `file:///C:/Users/Me/My%20File.png`.
pub fn path_to_file_url(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let stripped = norm.trim_start_matches('/');
    let mut out = String::from("file:///");
    for b in stripped.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => out.push(b as char),
            _ => {
                out.push('%');
                out.push(hex_nibble(b >> 4));
                out.push(hex_nibble(b & 0x0F));
            }
        }
    }
    out
}

fn hex_nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        _ => (b'A' + (n - 10)) as char,
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(hex_nibble(b >> 4).to_ascii_lowercase());
        out.push(hex_nibble(b & 0x0F).to_ascii_lowercase());
    }
    out
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.trim().as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let nib = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        out.push((nib(pair[0])? << 4) | nib(pair[1])?);
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// D-Bus address parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
    pub nonce_file: Option<String>,
}

/// Parses a `DBUS_SESSION_BUS_ADDRESS` string (possibly `;`-separated) and returns the first TCP endpoint.
pub fn parse_address(raw: &str) -> Option<Address> {
    for entry in raw.trim().trim_end_matches('\0').split(';') {
        let entry = entry.trim();
        let (kind, params) = entry.split_once(':')?;
        if !matches!(kind, "tcp" | "nonce-tcp") {
            continue;
        }
        let mut host = None;
        let mut port = None;
        let mut nonce_file = None;
        for kv in params.split(',') {
            let Some((k, v)) = kv.split_once('=') else { continue };
            let v = percent_decode(v);
            match k {
                "host" => host = Some(v),
                "port" => port = v.parse::<u16>().ok(),
                "noncefile" => nonce_file = Some(v),
                _ => {}
            }
        }
        if let (Some(host), Some(port)) = (host, port) {
            if !host.is_empty() && port > 0 {
                return Some(Address { host, port, nonce_file });
            }
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(decoded) = hex_decode(&s[i + 1..i + 3]) {
                out.extend_from_slice(&decoded);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------------------
// Minimal D-Bus v1 wire protocol codec
// ---------------------------------------------------------------------------

pub const MSG_CALL: u8 = 1;
pub const MSG_RETURN: u8 = 2;
pub const MSG_ERROR: u8 = 3;
pub const MSG_SIGNAL: u8 = 4;

const HDR_PATH: u8 = 1;
const HDR_INTERFACE: u8 = 2;
const HDR_MEMBER: u8 = 3;
const HDR_ERROR_NAME: u8 = 4;
const HDR_REPLY_SERIAL: u8 = 5;
const HDR_DESTINATION: u8 = 6;
const HDR_SENDER: u8 = 7;
const HDR_SIGNATURE: u8 = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    Int16(i16),
    Uint16(u16),
    Int32(i32),
    Uint32(u32),
    Int64(i64),
    Uint64(u64),
    Double(f64),
    String(String),
    ObjectPath(String),
    Signature(String),
    Array(String, Vec<Value>),
    Struct(Vec<Value>),
    Variant(Box<Value>),
    DictEntry(Box<Value>, Box<Value>),
}

impl Value {
    /// Unwraps nested `Variant` wrappers.
    pub fn unbox(&self) -> &Value {
        match self {
            Value::Variant(v) => v.unbox(),
            other => other,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.unbox() {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self.unbox() {
            Value::Int32(v) => Some(*v),
            Value::Uint32(v) => i32::try_from(*v).ok(),
            Value::Int16(v) => Some(*v as i32),
            Value::Uint16(v) => Some(*v as i32),
            Value::Byte(v) => Some(*v as i32),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.unbox() {
            Value::String(s) | Value::ObjectPath(s) | Value::Signature(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_strings(&self) -> Option<Vec<String>> {
        match self.unbox() {
            Value::Array(_, items) => Some(items.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()),
            _ => None,
        }
    }

    pub fn sig(&self) -> String {
        match self {
            Value::Byte(_) => "y".into(),
            Value::Bool(_) => "b".into(),
            Value::Int16(_) => "n".into(),
            Value::Uint16(_) => "q".into(),
            Value::Int32(_) => "i".into(),
            Value::Uint32(_) => "u".into(),
            Value::Int64(_) => "x".into(),
            Value::Uint64(_) => "t".into(),
            Value::Double(_) => "d".into(),
            Value::String(_) => "s".into(),
            Value::ObjectPath(_) => "o".into(),
            Value::Signature(_) => "g".into(),
            Value::Array(elem_sig, _) => format!("a{elem_sig}"),
            Value::Struct(items) => {
                let mut s = String::from("(");
                for it in items {
                    s.push_str(&it.sig());
                }
                s.push(')');
                s
            }
            Value::Variant(_) => "v".into(),
            Value::DictEntry(k, v) => format!("{{{}{}}}", k.sig(), v.sig()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub msg_type: u8,
    pub flags: u8,
    pub serial: u32,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub reply_serial: Option<u32>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub signature: String,
    pub body: Vec<Value>,
}

impl Message {
    pub fn method_call(serial: u32, dest: &str, path: &str, iface: &str, member: &str, body: Vec<Value>) -> Self {
        let signature: String = body.iter().map(Value::sig).collect();
        Self {
            msg_type: MSG_CALL,
            flags: 0,
            serial,
            path: Some(path.into()),
            interface: Some(iface.into()),
            member: Some(member.into()),
            destination: Some(dest.into()),
            signature,
            body,
            ..Default::default()
        }
    }

    pub fn is_signal(&self, iface: &str, member: &str) -> bool {
        self.msg_type == MSG_SIGNAL && self.interface.as_deref() == Some(iface) && self.member.as_deref() == Some(member)
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "type={} serial={} iface={:?} member={:?} path={:?}", self.msg_type, self.serial, self.interface, self.member, self.path)
    }
}

fn align_to(buf: &mut Vec<u8>, align: usize) {
    let rem = buf.len() % align;
    if rem != 0 {
        buf.resize(buf.len() + (align - rem), 0);
    }
}

fn elem_align(sig: &str) -> usize {
    match sig.as_bytes().first().copied().unwrap_or(b'y') {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h' => 4,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 1,
    }
}

fn write_string(buf: &mut Vec<u8>, s: &str) {
    align_to(buf, 4);
    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
}

fn write_sig(buf: &mut Vec<u8>, s: &str) {
    buf.push(s.len() as u8);
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
}

fn write_value(buf: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Byte(b) => buf.push(*b),
        Value::Bool(b) => {
            align_to(buf, 4);
            buf.extend_from_slice(&(*b as u32).to_le_bytes());
        }
        Value::Int16(x) => {
            align_to(buf, 2);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        Value::Uint16(x) => {
            align_to(buf, 2);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        Value::Int32(x) => {
            align_to(buf, 4);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        Value::Uint32(x) => {
            align_to(buf, 4);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        Value::Int64(x) => {
            align_to(buf, 8);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        Value::Uint64(x) => {
            align_to(buf, 8);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        Value::Double(x) => {
            align_to(buf, 8);
            buf.extend_from_slice(&x.to_le_bytes());
        }
        Value::String(s) | Value::ObjectPath(s) => write_string(buf, s),
        Value::Signature(s) => write_sig(buf, s),
        Value::Variant(inner) => {
            let s = inner.sig();
            write_sig(buf, &s);
            write_value(buf, inner);
        }
        Value::Struct(items) => {
            align_to(buf, 8);
            for it in items {
                write_value(buf, it);
            }
        }
        Value::DictEntry(k, v) => {
            align_to(buf, 8);
            write_value(buf, k);
            write_value(buf, v);
        }
        Value::Array(elem_sig, items) => {
            align_to(buf, 4);
            let len_pos = buf.len();
            buf.extend_from_slice(&0u32.to_le_bytes());
            align_to(buf, elem_align(elem_sig));
            let start = buf.len();
            for it in items {
                write_value(buf, it);
            }
            let len = (buf.len() - start) as u32;
            buf[len_pos..len_pos + 4].copy_from_slice(&len.to_le_bytes());
        }
    }
}

pub fn encode_message(msg: &Message) -> Vec<u8> {
    let mut body_buf = Vec::new();
    for v in &msg.body {
        write_value(&mut body_buf, v);
    }
    let mut fields: Vec<Value> = Vec::new();
    let push_field = |fields: &mut Vec<Value>, code: u8, val: Value| {
        fields.push(Value::Struct(vec![Value::Byte(code), Value::Variant(Box::new(val))]));
    };
    if let Some(p) = &msg.path {
        push_field(&mut fields, HDR_PATH, Value::ObjectPath(p.clone()));
    }
    if let Some(i) = &msg.interface {
        push_field(&mut fields, HDR_INTERFACE, Value::String(i.clone()));
    }
    if let Some(m) = &msg.member {
        push_field(&mut fields, HDR_MEMBER, Value::String(m.clone()));
    }
    if let Some(e) = &msg.error_name {
        push_field(&mut fields, HDR_ERROR_NAME, Value::String(e.clone()));
    }
    if let Some(r) = msg.reply_serial {
        push_field(&mut fields, HDR_REPLY_SERIAL, Value::Uint32(r));
    }
    if let Some(d) = &msg.destination {
        push_field(&mut fields, HDR_DESTINATION, Value::String(d.clone()));
    }
    if let Some(s) = &msg.sender {
        push_field(&mut fields, HDR_SENDER, Value::String(s.clone()));
    }
    if !msg.signature.is_empty() {
        push_field(&mut fields, HDR_SIGNATURE, Value::Signature(msg.signature.clone()));
    }

    let mut out = Vec::with_capacity(64 + body_buf.len());
    out.push(b'l'); // little-endian
    out.push(msg.msg_type);
    out.push(msg.flags);
    out.push(1); // protocol version 1
    out.extend_from_slice(&(body_buf.len() as u32).to_le_bytes());
    out.extend_from_slice(&msg.serial.to_le_bytes());
    write_value(&mut out, &Value::Array("(yv)".into(), fields));
    align_to(&mut out, 8);
    out.extend_from_slice(&body_buf);
    out
}

/// Decodes the 16-byte fixed prefix (12-byte header + 4-byte header-fields array length).
/// Returns `(little_endian, msg_type, flags, body_len, fields_len)`.
pub fn decode_prefix(prefix: &[u8; 16]) -> Result<(bool, u8, u8, usize, usize), &'static str> {
    let le = match prefix[0] {
        b'l' => true,
        b'B' => false,
        _ => return Err("invalid dbus endianness"),
    };
    let rd_u32 = |s: &[u8]| {
        let a: [u8; 4] = s.try_into().unwrap();
        if le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        }
    };
    let body_len = rd_u32(&prefix[4..8]) as usize;
    let fields_len = rd_u32(&prefix[12..16]) as usize;
    Ok((le, prefix[1], prefix[2], body_len, fields_len))
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    le: bool,
}

impl<'a> Reader<'a> {
    fn align(&mut self, a: usize) -> Result<(), &'static str> {
        let rem = self.pos % a;
        if rem != 0 {
            let skip = a - rem;
            if self.pos + skip > self.data.len() {
                return Err("truncated dbus padding");
            }
            self.pos += skip;
        }
        Ok(())
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let end = self.pos.checked_add(n).ok_or("dbus offset overflow")?;
        if end > self.data.len() {
            return Err("truncated dbus message");
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, &'static str> {
        self.align(2)?;
        let b: [u8; 2] = self.take(2)?.try_into().unwrap();
        Ok(if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }

    fn u32(&mut self) -> Result<u32, &'static str> {
        self.align(4)?;
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }

    fn u64(&mut self) -> Result<u64, &'static str> {
        self.align(8)?;
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(if self.le { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) })
    }

    fn string(&mut self) -> Result<String, &'static str> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        let _nul = self.u8()?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn sig(&mut self) -> Result<String, &'static str> {
        let len = self.u8()? as usize;
        let bytes = self.take(len)?;
        let _nul = self.u8()?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn value(&mut self, sig: &mut &str) -> Result<Value, &'static str> {
        let first = sig.as_bytes().first().copied().ok_or("empty dbus signature")?;
        *sig = &sig[1..];
        match first {
            b'y' => Ok(Value::Byte(self.u8()?)),
            b'b' => Ok(Value::Bool(self.u32()? != 0)),
            b'n' => Ok(Value::Int16(self.u16()? as i16)),
            b'q' => Ok(Value::Uint16(self.u16()?)),
            b'i' => Ok(Value::Int32(self.u32()? as i32)),
            b'u' => Ok(Value::Uint32(self.u32()?)),
            b'x' => Ok(Value::Int64(self.u64()? as i64)),
            b't' => Ok(Value::Uint64(self.u64()?)),
            b'd' => Ok(Value::Double(f64::from_bits(self.u64()?))),
            b's' => Ok(Value::String(self.string()?)),
            b'o' => Ok(Value::ObjectPath(self.string()?)),
            b'g' => Ok(Value::Signature(self.sig()?)),
            b'v' => {
                let inner_sig = self.sig()?;
                let mut rest = inner_sig.as_str();
                Ok(Value::Variant(Box::new(self.value(&mut rest)?)))
            }
            b'a' => {
                let elem_sig = split_one_type(sig)?;
                let len = self.u32()? as usize;
                self.align(elem_align(elem_sig))?;
                let end = self.pos.checked_add(len).ok_or("dbus array overflow")?;
                if end > self.data.len() {
                    return Err("truncated dbus array");
                }
                let mut items = Vec::new();
                while self.pos < end {
                    let mut es = elem_sig;
                    items.push(self.value(&mut es)?);
                }
                Ok(Value::Array(elem_sig.into(), items))
            }
            b'(' => {
                self.align(8)?;
                let inner = take_balanced(sig, b'(', b')')?;
                let mut rest = inner;
                let mut items = Vec::new();
                while !rest.is_empty() {
                    items.push(self.value(&mut rest)?);
                }
                Ok(Value::Struct(items))
            }
            b'{' => {
                self.align(8)?;
                let inner = take_balanced(sig, b'{', b'}')?;
                let mut rest = inner;
                let k = self.value(&mut rest)?;
                let v = self.value(&mut rest)?;
                Ok(Value::DictEntry(Box::new(k), Box::new(v)))
            }
            _ => Err("unsupported dbus type"),
        }
    }
}

fn split_one_type<'a>(sig: &mut &'a str) -> Result<&'a str, &'static str> {
    let start = *sig;
    let first = start.as_bytes().first().copied().ok_or("truncated dbus type")?;
    match first {
        b'a' => {
            *sig = &start[1..];
            let _ = split_one_type(sig)?;
            let consumed = start.len() - sig.len();
            Ok(&start[..consumed])
        }
        b'(' => {
            *sig = &start[1..];
            let _ = take_balanced(sig, b'(', b')')?;
            let consumed = start.len() - sig.len();
            Ok(&start[..consumed])
        }
        b'{' => {
            *sig = &start[1..];
            let _ = take_balanced(sig, b'{', b'}')?;
            let consumed = start.len() - sig.len();
            Ok(&start[..consumed])
        }
        _ => {
            *sig = &start[1..];
            Ok(&start[..1])
        }
    }
}

fn take_balanced<'a>(sig: &mut &'a str, open: u8, close: u8) -> Result<&'a str, &'static str> {
    let s = *sig;
    let mut depth = 1usize;
    for (i, b) in s.bytes().enumerate() {
        if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                *sig = &s[i + 1..];
                return Ok(&s[..i]);
            }
        }
    }
    Err("unclosed dbus container")
}

/// Decodes a complete D-Bus message starting at the 16-byte prefix.
pub fn decode_message(bytes: &[u8]) -> Result<Message, &'static str> {
    if bytes.len() < 16 {
        return Err("truncated dbus header");
    }
    let prefix: [u8; 16] = bytes[..16].try_into().unwrap();
    let (le, msg_type, flags, body_len, fields_len) = decode_prefix(&prefix)?;
    let mut r = Reader { data: bytes, pos: 8, le };
    let serial = r.u32()?;
    // Header fields array starts right after the 4-byte length at offset 12..16.
    r.pos = 16;
    let fields_end = r.pos.checked_add(fields_len).ok_or("dbus fields overflow")?;
    if fields_end > bytes.len() {
        return Err("truncated dbus fields");
    }
    let mut msg = Message { msg_type, flags, serial, ..Default::default() };
    while r.pos < fields_end {
        let mut sig = "(yv)";
        let Value::Struct(pair) = r.value(&mut sig)? else { continue };
        if pair.len() != 2 {
            continue;
        }
        let code = match pair[0] {
            Value::Byte(c) => c,
            _ => continue,
        };
        match code {
            HDR_PATH => msg.path = pair[1].as_str().map(str::to_owned),
            HDR_INTERFACE => msg.interface = pair[1].as_str().map(str::to_owned),
            HDR_MEMBER => msg.member = pair[1].as_str().map(str::to_owned),
            HDR_ERROR_NAME => msg.error_name = pair[1].as_str().map(str::to_owned),
            HDR_REPLY_SERIAL => {
                if let Value::Uint32(rs) = pair[1].unbox() {
                    msg.reply_serial = Some(*rs);
                }
            }
            HDR_DESTINATION => msg.destination = pair[1].as_str().map(str::to_owned),
            HDR_SENDER => msg.sender = pair[1].as_str().map(str::to_owned),
            HDR_SIGNATURE => {
                if let Some(s) = pair[1].as_str() {
                    msg.signature = s.to_owned();
                }
            }
            _ => {}
        }
    }
    r.align(8)?;
    let body_end = r.pos.checked_add(body_len).ok_or("dbus body overflow")?;
    if body_end > bytes.len() {
        return Err("truncated dbus body");
    }
    let mut bsig = msg.signature.as_str();
    while !bsig.is_empty() && r.pos <= body_end {
        msg.body.push(r.value(&mut bsig)?);
    }
    Ok(msg)
}

/// Computes the total wire byte length of a message from its 16-byte prefix.
pub fn message_len(prefix: &[u8; 16]) -> Result<usize, &'static str> {
    let (_, _, _, body_len, fields_len) = decode_prefix(prefix)?;
    let header_end = 16usize.checked_add(fields_len).ok_or("dbus size overflow")?;
    let padded_header = (header_end + 7) & !7;
    padded_header.checked_add(body_len).ok_or("dbus size overflow")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tcp_and_nonce_tcp_addresses() {
        let a = parse_address("unix:path=/tmp/foo;tcp:host=127.0.0.1,port=51234,family=ipv4,guid=abc\0").unwrap();
        assert_eq!(a, Address { host: "127.0.0.1".into(), port: 51234, nonce_file: None });
        let b = parse_address("nonce-tcp:host=localhost,port=12345,noncefile=C%3A%5Ctemp%5Cn").unwrap();
        assert_eq!(b, Address { host: "localhost".into(), port: 12345, nonce_file: Some(r"C:\temp\n".into()) });
        assert!(parse_address("unix:path=/tmp/dbus").is_none());
        assert!(parse_address("tcp:host=localhost,port=0").is_none());
    }

    #[test]
    fn primary_device_priority() {
        let dev = |id: &str, kind, reachable, has_battery: bool| Device {
            id: id.into(),
            name: id.into(),
            kind,
            paired: true,
            reachable,
            battery: has_battery.then_some(Battery { charge: 80, charging: false, has_battery: true }),
            ..Default::default()
        };
        let snap = Snapshot {
            state: DaemonState::Ready,
            devices: vec![dev("laptop", DeviceType::Laptop, true, true), dev("offline-phone", DeviceType::Phone, false, true), dev("phone", DeviceType::Phone, true, true)],
        };
        assert_eq!(snap.primary("").unwrap().id, "phone");
        assert_eq!(snap.primary("laptop").unwrap().id, "laptop");
        // Offline preference falls back to a reachable phone.
        assert_eq!(snap.primary("offline-phone").unwrap().id, "phone");
        let off = Snapshot { state: DaemonState::Ready, devices: vec![dev("a", DeviceType::Phone, false, false), dev("b", DeviceType::Phone, false, false)] };
        assert_eq!(off.primary("b").unwrap().id, "b");
    }

    #[test]
    fn dbus_round_trip_method_call_and_containers() {
        let call = Message::method_call(7, SERVICE, &battery_path("dev1"), PROPS_IFACE, "GetAll", vec![Value::String(BATTERY_IFACE.into())]);
        let wire = encode_message(&call);
        let prefix: [u8; 16] = wire[..16].try_into().unwrap();
        assert_eq!(message_len(&prefix).unwrap(), wire.len());
        let decoded = decode_message(&wire).unwrap();
        assert_eq!(decoded.msg_type, MSG_CALL);
        assert_eq!(decoded.serial, 7);
        assert_eq!(decoded.destination.as_deref(), Some(SERVICE));
        assert_eq!(decoded.path.as_deref(), Some("/modules/kdeconnect/devices/dev1/battery"));
        assert_eq!(decoded.member.as_deref(), Some("GetAll"));
        assert_eq!(decoded.body[0].as_str(), Some(BATTERY_IFACE));

        let sig = Message {
            msg_type: MSG_SIGNAL,
            serial: 9,
            path: Some(battery_path("dev1")),
            interface: Some(BATTERY_IFACE.into()),
            member: Some("refreshed".into()),
            signature: "bi".into(),
            body: vec![Value::Bool(true), Value::Int32(84)],
            ..Default::default()
        };
        let decoded = decode_message(&encode_message(&sig)).unwrap();
        assert!(decoded.is_signal(BATTERY_IFACE, "refreshed"));
        assert_eq!(decoded.body[0].as_bool(), Some(true));
        assert_eq!(decoded.body[1].as_i32(), Some(84));

        // Dict of string -> variant (like GetAll reply)
        let dict = Message {
            msg_type: MSG_RETURN,
            serial: 10,
            reply_serial: Some(7),
            signature: "a{sv}".into(),
            body: vec![Value::Array(
                "{sv}".into(),
                vec![
                    Value::DictEntry(Box::new(Value::String("charge".into())), Box::new(Value::Variant(Box::new(Value::Int32(62))))),
                    Value::DictEntry(Box::new(Value::String("isCharging".into())), Box::new(Value::Variant(Box::new(Value::Bool(false))))),
                ],
            )],
            ..Default::default()
        };
        let decoded = decode_message(&encode_message(&dict)).unwrap();
        assert_eq!(decoded.reply_serial, Some(7));
        let Value::Array(_, entries) = &decoded.body[0] else { panic!("expected array") };
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn parses_device_paths_urls_and_file_urls() {
        assert_eq!(parse_device_path("/modules/kdeconnect/devices/abc/battery"), Some(("abc", "battery")));
        assert_eq!(parse_device_path("/modules/kdeconnect/devices/abc"), Some(("abc", "")));
        assert_eq!(parse_device_path("/modules/kdeconnect"), None);
        assert!(is_url("https://example.com/a?b=1"));
        assert!(!is_url("not a url"));
        assert_eq!(path_to_file_url(r"C:\Users\Me\My File.png"), "file:///C:/Users/Me/My%20File.png");
    }

    #[test]
    fn hex_round_trip_and_clamping() {
        assert_eq!(hex_encode(&[0x0a, 0xff]), "0aff");
        assert_eq!(hex_decode("0AFF"), Some(vec![0x0a, 0xff]));
        assert!(!Battery::from_raw(-1, false, true).has_battery);
        assert_eq!(Battery::from_raw(140, true, true).charge, 100);
        assert_eq!(Connectivity::from_raw(" 5G ".into(), 9), Connectivity { network_type: "5G".into(), strength: 4 });
    }
}
