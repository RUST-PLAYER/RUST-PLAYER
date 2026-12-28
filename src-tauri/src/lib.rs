use std::collections::HashMap;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::process::Child;
use std::process::Command;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use chrono::{DateTime, NaiveDateTime};
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use reqwest::Client;
use serde_json::{json, Value};
use tauri::Emitter;
#[allow(unused_imports)]
use tauri::Manager;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| Client::builder().build().unwrap_or_else(|_| Client::new()))
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let ch = *byte as char;
        if ch.is_ascii_alphanumeric()
            || matches!(ch, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')')
        {
            out.push(ch);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

#[tauri::command]
async fn http_request(
    url: String,
    response_type: Option<String>,
    timeout_ms: Option<u64>,
    fresh: Option<bool>,
    headers: Option<HashMap<String, String>>,
) -> Result<Value, String> {
    let mut request = client()
        .get(&url)
        .timeout(Duration::from_millis(timeout_ms.unwrap_or(20_000)));

    if fresh.unwrap_or(false) {
        request = request
            .header("Cache-Control", "no-cache, no-store")
            .header("Pragma", "no-cache");
    }
    if let Some(headers) = headers {
        for (key, value) in headers {
            request = request.header(key, value);
        }
    }

    let response = request.send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Server returned {}", status.as_u16()));
    }

    let body = response.text().await.map_err(|e| e.to_string())?;
    if response_type.as_deref() == Some("text") {
        return Ok(Value::String(body));
    }
    serde_json::from_str(&body).map_err(|e| format!("Invalid JSON response: {e}"))
}

#[tauri::command]
async fn stalker_request(
    portal_url: String,
    mac: String,
    token: Option<String>,
    params: String,
) -> Result<Value, String> {
    let mut root = portal_url.as_str();
    if root.len() >= 2 && root.as_bytes()[root.len() - 2..].eq_ignore_ascii_case(b"/c") {
        root = &root[..root.len() - 2];
    }
    let endpoint = format!("{root}/portal.php?{params}&JsHttpRequest=1-xml");

    let mut request = client()
        .get(&endpoint)
        .timeout(Duration::from_secs(30))
        .header("Cookie", format!("mac={}", mac.replace(':', "%3A")))
        .header("X-User-Agent", "Model: MAG250; Link: WiFi");
    if let Some(token) = token.as_deref().filter(|t| !t.is_empty()) {
        request = request.header("Authorization", format!("Bearer {token}"));
    }

    let response = request.send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Portal returned {}", status.as_u16()));
    }
    let body = response.text().await.map_err(|e| e.to_string())?;
    serde_json::from_str(&body).map_err(|e| e.to_string())
}

fn normalize_server(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a server URL.".into());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let url = reqwest::Url::parse(&with_scheme)
        .map_err(|_| "Enter a valid HTTP or HTTPS server URL.".to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none_or(|h| h.is_empty())
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Enter a valid HTTP or HTTPS server URL.".into());
    }

    let mut path = url.path().to_string();
    let lower_path = path.to_ascii_lowercase();
    if let Some(pos) = lower_path.find("/player_api.php") {
        path.truncate(pos);
    }
    while path.ends_with('/') {
        path.pop();
    }

    let host = url.host_str().unwrap_or_default();
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    Ok(format!("{}://{host}{port}{path}", url.scheme()))
}

#[tauri::command]
async fn check_xtream(url: String, user: String, pass: String) -> Result<Value, String> {
    let server = normalize_server(&url)?;
    if user.is_empty() || pass.is_empty() {
        return Err("Enter the username and password.".into());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let endpoint = format!(
        "{server}/player_api.php?username={}&password={}&_pulse_check={stamp}",
        encode_component(&user),
        encode_component(&pass)
    );

    let response = client()
        .get(&endpoint)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| {
            "Cannot reach the server. Check the URL and internet connection.".to_string()
        })?;
    let status = response.status();
    if !status.is_success() {
        let code = status.as_u16();
        return Err(match code {
            401 | 403 => "Username or password rejected.",
            404 => "This URL did not return an Xtream server response.",
            _ => "Server error. Try again later.",
        }
        .into());
    }

    let body = response.text().await.map_err(|_| {
        "Cannot reach the server. Check the URL and internet connection.".to_string()
    })?;
    let data: Value = serde_json::from_str(&body)
        .map_err(|_| "This URL did not return an Xtream server response.".to_string())?;
    let user_info = data
        .get("user_info")
        .filter(|v| !v.is_null())
        .cloned()
        .ok_or_else(|| "This URL did not return an Xtream server response.".to_string())?;
    let auth = user_info
        .get("auth")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(true) => "1".into(),
            Value::Bool(false) => "0".into(),
            _ => String::new(),
        })
        .unwrap_or_default();
    if auth != "1" {
        return Err("Username or password rejected.".into());
    }
    Ok(json!({ "url": server, "userInfo": user_info }))
}

fn attr(line: &str, name: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let needle = format!("{}=\"", name.to_ascii_lowercase());
    let Some(pos) = lower.find(&needle) else {
        return String::new();
    };
    let start = pos + needle.len();
    match line[start..].find('"') {
        Some(end) => line[start..start + end].trim().to_string(),
        None => String::new(),
    }
}

fn add_cat(cats: &mut Vec<Value>, index: &mut HashMap<String, String>, name: &str) -> String {
    let trimmed = name.trim();
    let label = if trimmed.is_empty() {
        "Uncategorized"
    } else {
        trimmed
    };
    if let Some(id) = index.get(label) {
        return id.clone();
    }
    let id = (cats.len() + 1).to_string();
    index.insert(label.to_string(), id.clone());
    cats.push(json!({ "category_id": id, "category_name": label }));
    id
}

fn is_stream_url(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("rtsp://")
        || lower.starts_with("rtsps://")
}

struct Pending {
    name: String,
    epg_channel_id: String,
    stream_icon: String,
    group: String,
}

#[tauri::command]
fn parse_m3u(text: String) -> Result<Value, String> {
    let series_re = Regex::new(r"(?i)\bs\d{1,2}\s?e\d{1,2}\b").map_err(|e| e.to_string())?;
    let movie_ext_re =
        Regex::new(r"(?i)\.(mp4|mkv|avi|mov|webm)(\?|$)").map_err(|e| e.to_string())?;
    let movie_group_re = Regex::new(r"(?i)\b(movie|vod|film)\b").map_err(|e| e.to_string())?;
    let container_re = Regex::new(r"\.([a-z0-9]{2,4})$").map_err(|e| e.to_string())?;

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut guide_url = String::new();
    let mut live_cats: Vec<Value> = Vec::new();
    let mut vod_cats: Vec<Value> = Vec::new();
    let mut series_cats: Vec<Value> = Vec::new();
    let mut live_index: HashMap<String, String> = HashMap::new();
    let mut vod_index: HashMap<String, String> = HashMap::new();
    let mut series_index: HashMap<String, String> = HashMap::new();
    let mut live: Vec<Value> = Vec::new();
    let mut vod: Vec<Value> = Vec::new();
    let mut series: Vec<Value> = Vec::new();
    let mut current: Option<Pending> = None;

    for raw in normalized.split('\n') {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXTM3U") {
            let a = attr(line, "x-tvg-url");
            if !a.is_empty() {
                guide_url = a;
            } else {
                let b = attr(line, "url-tvg");
                if !b.is_empty() {
                    guide_url = b;
                }
            }
            continue;
        }
        if line.starts_with("#EXTINF") {
            let title = match line.rfind(',') {
                Some(pos) => line[pos + 1..].trim().to_string(),
                None => String::new(),
            };
            let name = if !title.is_empty() {
                title
            } else {
                let tvg_name = attr(line, "tvg-name");
                if tvg_name.is_empty() {
                    "Untitled".into()
                } else {
                    tvg_name
                }
            };
            let group = {
                let g = attr(line, "group-title");
                if g.is_empty() {
                    "Uncategorized".into()
                } else {
                    g
                }
            };
            current = Some(Pending {
                name,
                epg_channel_id: attr(line, "tvg-id"),
                stream_icon: attr(line, "tvg-logo"),
                group,
            });
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if !is_stream_url(line) {
            current = None;
            continue;
        }

        let meta = current.take().unwrap_or_else(|| {
            let name = line
                .rsplit('/')
                .next()
                .unwrap_or("Channel")
                .split('?')
                .next()
                .unwrap_or("Channel");
            Pending {
                name: if name.is_empty() {
                    "Channel".into()
                } else {
                    name.to_string()
                },
                epg_channel_id: String::new(),
                stream_icon: String::new(),
                group: "Uncategorized".into(),
            }
        });
        let lower = line.to_ascii_lowercase();
        let group_lower = meta.group.to_ascii_lowercase();
        let is_series = lower.contains("/series/") || series_re.is_match(&meta.name);
        let is_movie = !is_series
            && (lower.contains("/movie/")
                || movie_ext_re.is_match(&lower)
                || movie_group_re.is_match(&group_lower));

        if is_series {
            let cat_id = add_cat(&mut series_cats, &mut series_index, &meta.group);
            let id = (series.len() + 1).to_string();
            series.push(json!({
                "series_id": id,
                "name": meta.name,
                "cover": meta.stream_icon,
                "category_id": cat_id,
                "direct_url": line,
            }));
        } else if is_movie {
            let cat_id = add_cat(&mut vod_cats, &mut vod_index, &meta.group);
            let path = lower.split(['?', '#']).next().unwrap_or("");
            let ext = container_re
                .captures(path)
                .map(|c| c[1].to_string())
                .unwrap_or_else(|| "mp4".into());
            let id = (vod.len() + 1).to_string();
            vod.push(json!({
                "stream_id": id,
                "name": meta.name,
                "stream_icon": meta.stream_icon,
                "category_id": cat_id,
                "container_extension": ext,
                "direct_url": line,
            }));
        } else {
            let cat_id = add_cat(&mut live_cats, &mut live_index, &meta.group);
            let id = (live.len() + 1).to_string();
            live.push(json!({
                "stream_id": id,
                "name": meta.name,
                "stream_icon": meta.stream_icon,
                "epg_channel_id": meta.epg_channel_id,
                "category_id": cat_id,
                "direct_url": line,
            }));
        }
    }

    Ok(json!({
        "guideUrl": guide_url,
        "live": { "cats": live_cats, "list": live },
        "vod": { "cats": vod_cats, "list": vod },
        "series": { "cats": series_cats, "list": series },
    }))
}

struct XmlChannel {
    id: String,
    names: Vec<String>,
}

struct XmlProgramme {
    channel: String,
    title: String,
    start: Option<i64>,
    stop: Option<i64>,
    has_title: bool,
}

fn decode_title(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(raw) {
        if let Ok(decoded) = String::from_utf8(bytes) {
            if !decoded.is_empty()
                && !decoded.contains('\u{FFFD}')
                && decoded
                    .chars()
                    .all(|c| c.is_whitespace() || !c.is_control())
            {
                return decoded;
            }
        }
    }
    raw.to_string()
}

fn parse_xmltv_time(value: &str) -> Option<i64> {
    let raw = value.trim();
    if raw.is_empty() {
        return None;
    }
    let mut normalized = raw.to_string();
    if normalized.ends_with('Z') {
        normalized.truncate(normalized.len() - 1);
        normalized.push_str("+0000");
    }
    let mut candidates = vec![normalized.clone()];
    if normalized.contains(' ') {
        candidates.push(normalized.replace(' ', "T"));
    }
    for candidate in &candidates {
        for fmt in [
            "%Y%m%d%H%M%S %z",
            "%Y%m%d%H%M%S%z",
            "%Y%m%d%H%M %z",
            "%Y%m%d%H%M%z",
            "%Y-%m-%dT%H:%M:%S%z",
            "%Y-%m-%dT%H:%M:%S%.f%z",
            "%Y-%m-%dT%H:%M%z",
        ] {
            if let Ok(dt) = DateTime::parse_from_str(candidate, fmt) {
                return Some(dt.timestamp());
            }
        }
        for fmt in ["%Y%m%d%H%M%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
            if let Ok(dt) = NaiveDateTime::parse_from_str(candidate, fmt) {
                return Some(dt.and_utc().timestamp());
            }
        }
    }
    None
}

fn attr_map(e: &quick_xml::events::BytesStart) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for attribute in e.attributes().with_checks(false).flatten() {
        let key = String::from_utf8_lossy(attribute.key.local_name().as_ref()).into_owned();
        let value = attribute
            .unescape_value()
            .map(|v| v.into_owned())
            .unwrap_or_default();
        map.insert(key, value);
    }
    map
}

fn parse_xmltv(xml: &str) -> Result<(Vec<XmlChannel>, Vec<XmlProgramme>), String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut channels: Vec<XmlChannel> = Vec::new();
    let mut programmes: Vec<XmlProgramme> = Vec::new();
    let mut current_channel: Option<XmlChannel> = None;
    let mut current_programme: Option<XmlProgramme> = None;
    let mut capture = 0u8;
    let mut display_buf = String::new();
    let mut title_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.name();
                match name.local_name().as_ref() {
                    b"channel" => {
                        let attrs = attr_map(&e);
                        current_channel = Some(XmlChannel {
                            id: attrs.get("id").cloned().unwrap_or_default(),
                            names: Vec::new(),
                        });
                    }
                    b"display-name" if current_channel.is_some() => {
                        display_buf.clear();
                        capture = 1;
                    }
                    b"programme" => {
                        let attrs = attr_map(&e);
                        current_programme = Some(XmlProgramme {
                            channel: attrs.get("channel").cloned().unwrap_or_default(),
                            title: String::new(),
                            start: attrs.get("start").and_then(|v| parse_xmltv_time(v)),
                            stop: attrs.get("stop").and_then(|v| parse_xmltv_time(v)),
                            has_title: false,
                        });
                    }
                    b"title"
                        if current_programme
                            .as_ref()
                            .is_some_and(|programme| !programme.has_title) =>
                    {
                        title_buf.clear();
                        capture = 2;
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.name();
                if name.local_name().as_ref() == b"channel" {
                    let attrs = attr_map(&e);
                    let id = attrs.get("id").cloned().unwrap_or_default();
                    if !id.is_empty() {
                        channels.push(XmlChannel {
                            id,
                            names: Vec::new(),
                        });
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if capture != 0 {
                    if let Ok(text) = e.unescape() {
                        if capture == 1 {
                            display_buf.push_str(&text);
                        } else {
                            title_buf.push_str(&text);
                        }
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if capture != 0 {
                    let text = String::from_utf8_lossy(&e.into_inner()).into_owned();
                    if capture == 1 {
                        display_buf.push_str(&text);
                    } else {
                        title_buf.push_str(&text);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name();
                match name.local_name().as_ref() {
                    b"display-name" => {
                        if capture == 1 {
                            if let Some(channel) = current_channel.as_mut() {
                                let cleaned = display_buf.trim();
                                if !cleaned.is_empty() {
                                    channel.names.push(cleaned.to_string());
                                }
                            }
                            capture = 0;
                        }
                    }
                    b"title" => {
                        if capture == 2 {
                            if let Some(programme) = current_programme.as_mut() {
                                programme.title = title_buf.trim().to_string();
                                programme.has_title = true;
                            }
                            capture = 0;
                        }
                    }
                    b"channel" => {
                        if let Some(channel) = current_channel.take() {
                            if !channel.id.is_empty() {
                                channels.push(channel);
                            }
                        }
                    }
                    b"programme" => {
                        if let Some(programme) = current_programme.take() {
                            programmes.push(programme);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return Err("Invalid XMLTV response".into()),
            _ => {}
        }
    }

    Ok((channels, programmes))
}

static XML_CACHE: OnceLock<Mutex<HashMap<String, (Instant, String)>>> = OnceLock::new();

fn cached_xml(url: &str) -> Option<String> {
    let cache = XML_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let guard = cache.lock().ok()?;
    let (stamp, body) = guard.get(url)?;
    if stamp.elapsed() < Duration::from_secs(300) {
        Some(body.clone())
    } else {
        None
    }
}

fn store_xml(url: &str, body: &str) {
    let cache = XML_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = cache.lock() {
        guard.insert(url.to_string(), (Instant::now(), body.to_string()));
    }
}

#[tauri::command]
async fn xmltv_programmes(
    url: Option<String>,
    xml: Option<String>,
    channel: Option<String>,
    name: Option<String>,
    now: Option<f64>,
) -> Result<Value, String> {
    let source_url = url.filter(|u| !u.is_empty());
    let xml_text = if let Some(xml) = xml {
        xml
    } else if let Some(url) = source_url.as_deref() {
        if let Some(cached) = cached_xml(url) {
            cached
        } else {
            let response = client()
                .get(url)
                .timeout(Duration::from_secs(60))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = response.status();
            if !status.is_success() {
                return Err(format!("Server returned {}", status.as_u16()));
            }
            let body = response.text().await.map_err(|e| e.to_string())?;
            store_xml(url, &body);
            body
        }
    } else {
        return Err("Missing XMLTV guide URL.".into());
    };

    let (channels, programmes) = parse_xmltv(&xml_text)?;
    let channel_id = channel.unwrap_or_default();
    let display_name = name.unwrap_or_default();
    let mut id = channel_id;
    if !display_name.trim().is_empty() && (id.is_empty() || !channels.iter().any(|c| c.id == id)) {
        let target = display_name.trim().to_ascii_lowercase();
        if let Some(found) = channels.iter().find(|c| {
            c.names
                .iter()
                .any(|n| n.trim().to_ascii_lowercase() == target)
        }) {
            id = found.id.clone();
        }
    }

    let now_secs = now.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    });

    let mut rows: Vec<(i64, i64, String)> = programmes
        .into_iter()
        .filter(|p| p.channel == id)
        .filter_map(|p| {
            let title = decode_title(p.title.trim());
            let start = p.start?;
            let stop = p.stop?;
            if title.is_empty() || stop <= start {
                None
            } else {
                Some((start, stop, title))
            }
        })
        .collect();
    rows.sort_by_key(|r| r.0);

    let output: Vec<Value> = rows
        .into_iter()
        .filter(|(_, stop, _)| (*stop as f64) > now_secs)
        .take(10)
        .map(|(start, stop, title)| json!({ "title": title, "start": start, "end": stop }))
        .collect();
    Ok(Value::Array(output))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn find_player_bin(names: &[&str], extra_paths: &[&str]) -> Option<String> {
    for name in names {
        if Command::new(name)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
        {
            return Some((*name).to_string());
        }
    }
    for path in extra_paths {
        if std::path::Path::new(path).exists() {
            return Some((*path).to_string());
        }
    }
    None
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(serde::Deserialize)]
struct PlayerBounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
mod embedded_player {
    use super::PlayerBounds;
    use std::io::Write;
    use std::process::Child;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use tauri::{AppHandle, Emitter, Manager};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_STYLE,
        HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
        WS_CLIPSIBLINGS, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
        WS_VISIBLE,
    };

    const PLAYER_PREFIX: &str = "mpv-video-";
    static ACTIVE: Mutex<Vec<(String, Embedded)>> = Mutex::new(Vec::new());
    static NEXT_GEN: AtomicU64 = AtomicU64::new(1);

    struct Embedded {
        generation: u64,
        child: Arc<Mutex<Option<Child>>>,
        pipe: Option<String>,
    }

    fn label(slot: &str) -> String {
        let clean: String = slot
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(16)
            .collect();
        let clean = if clean.is_empty() {
            "main".to_string()
        } else {
            clean
        };
        format!("{PLAYER_PREFIX}{clean}")
    }

    pub fn pipe_path(slot: &str) -> String {
        let n = NEXT_GEN.fetch_add(1, Ordering::SeqCst);
        format!(
            r"\\.\pipe\rust-player-mpv-{}-{}-{}",
            std::process::id(),
            label(slot).trim_start_matches(PLAYER_PREFIX),
            n
        )
    }

    pub fn container(app: &AppHandle, slot: &str, bounds: &PlayerBounds) -> Result<HWND, String> {
        let window_label = label(slot);
        let window = match app.get_window(&window_label) {
            Some(w) => w,
            None => tauri::window::WindowBuilder::new(app, &window_label)
                .title("")
                .inner_size(bounds.width.max(1) as f64, bounds.height.max(1) as f64)
                .decorations(false)
                .shadow(false)
                .skip_taskbar(true)
                .resizable(false)
                .focused(false)
                .visible(false)
                .build()
                .map_err(|e| format!("Failed to create embedded video surface: {e}"))?,
        };
        let child = window.hwnd().map_err(|e| e.to_string())?;
        let main = app
            .get_webview_window("main")
            .ok_or_else(|| "Main window not available".to_string())?;
        let parent = main.hwnd().map_err(|e| e.to_string())?;
        unsafe {
            let current = GetWindowLongPtrW(child, GWL_STYLE) as u32;
            let style = (current
                & !(WS_POPUP.0
                    | WS_CAPTION.0
                    | WS_THICKFRAME.0
                    | WS_MINIMIZEBOX.0
                    | WS_MAXIMIZEBOX.0
                    | WS_SYSMENU.0))
                | WS_CHILD.0
                | WS_CLIPCHILDREN.0
                | WS_CLIPSIBLINGS.0
                | WS_VISIBLE.0;
            SetWindowLongPtrW(child, GWL_STYLE, style as isize);
            SetParent(child, Some(parent))
                .map_err(|e| format!("Failed to embed video surface: {e}"))?;
            SetWindowPos(
                child,
                Some(HWND_TOP),
                bounds.x,
                bounds.y,
                bounds.width.max(1),
                bounds.height.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|e| format!("Failed to position video surface: {e}"))?;
        }
        Ok(child)
    }

    fn place(app: &AppHandle, slot: &str, bounds: &PlayerBounds) {
        if let Some(window) = app.get_window(&label(slot)) {
            if let Ok(child) = window.hwnd() {
                unsafe {
                    let _ = SetWindowPos(
                        child,
                        Some(HWND_TOP),
                        bounds.x,
                        bounds.y,
                        bounds.width.max(1),
                        bounds.height.max(1),
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }
        }
    }

    pub fn update_bounds(app: &AppHandle, slot: &str, bounds: &PlayerBounds) {
        let active = ACTIVE
            .lock()
            .map(|list| list.iter().any(|(s, _)| s == slot))
            .unwrap_or(false);
        if !active {
            return;
        }
        place(app, slot, bounds);
    }

    fn hide_container(app: &AppHandle, slot: &str) {
        if let Some(window) = app.get_window(&label(slot)) {
            if let Ok(child) = window.hwnd() {
                unsafe {
                    let _ = ShowWindow(child, SW_HIDE);
                }
            }
        }
    }

    fn stop_slot_inner(app: &AppHandle, slot: &str) -> Option<Embedded> {
        let removed = ACTIVE.lock().ok().and_then(|mut list| {
            list.iter()
                .position(|(s, _)| s == slot)
                .map(|i| list.remove(i).1)
        });
        if let Some(player) = removed.as_ref() {
            if let Ok(mut guard) = player.child.lock() {
                if let Some(mut child) = guard.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        hide_container(app, slot);
        removed
    }

    pub fn stop_slot(app: &AppHandle, slot: &str) {
        stop_slot_inner(app, slot);
    }

    pub fn stop(app: &AppHandle) {
        let slots: Vec<String> = ACTIVE
            .lock()
            .map(|list| list.iter().map(|(s, _)| s.clone()).collect())
            .unwrap_or_default();
        for slot in slots {
            stop_slot_inner(app, &slot);
        }
    }

    pub fn start(app: AppHandle, slot: String, child: Child, pipe: Option<String>) {
        let generation = NEXT_GEN.fetch_add(1, Ordering::SeqCst);
        let slot_handle = Arc::new(Mutex::new(Some(child)));
        if let Ok(mut list) = ACTIVE.lock() {
            if let Some(pos) = list.iter().position(|(s, _)| s == &slot) {
                list.remove(pos);
            }
            list.push((
                slot.clone(),
                Embedded {
                    generation,
                    child: slot_handle.clone(),
                    pipe,
                },
            ));
        }

        // Poll cursor position while the embedded player is active and relay movement
        // to the WebView so fullscreen controls can show over the native HWND surface.
        {
            use windows::Win32::Foundation::POINT;
            use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
            let app_ptr = app.clone();
            let handle_ptr = slot_handle.clone();
            std::thread::spawn(move || {
                let mut last = POINT { x: -1, y: -1 };
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    if handle_ptr.lock().map(|g| g.is_none()).unwrap_or(true) {
                        break;
                    }
                    let mut pt = POINT { x: 0, y: 0 };
                    if unsafe { GetCursorPos(&mut pt).is_ok() }
                        && (pt.x != last.x || pt.y != last.y)
                    {
                        last = pt;
                        let _ = app_ptr.emit("native-player-pointer-move", ());
                    }
                }
            });
        }

        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let exited = {
                let mut guard = match slot_handle.lock() {
                    Ok(g) => g,
                    Err(_) => break,
                };
                match guard.as_mut() {
                    Some(proc) => match proc.try_wait() {
                        Ok(Some(_)) => {
                            guard.take();
                            true
                        }
                        Ok(None) => false,
                        Err(_) => {
                            guard.take();
                            true
                        }
                    },
                    None => break,
                }
            };
            if exited {
                let is_current = ACTIVE
                    .lock()
                    .map(|mut list| {
                        if let Some(pos) = list
                            .iter()
                            .position(|(s, p)| s == &slot && p.generation == generation)
                        {
                            list.remove(pos);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if is_current {
                    hide_container(&app, &slot);
                    let _ = app.emit("native-player-closed", slot.clone());
                }
                break;
            }
        });
    }

    pub fn set_muted(slot: &str, muted: bool) {
        let pipe = ACTIVE.lock().ok().and_then(|list| {
            list.iter()
                .find(|(s, _)| s == slot)
                .and_then(|(_, p)| p.pipe.clone())
        });
        if let Some(pipe) = pipe {
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe)
            {
                let _ = writeln!(file, "{{\"command\":[\"set_property\",\"mute\",{muted}]}}");
                let _ = file.flush();
            }
        }
    }

    pub fn with_pipe(slot: &str, f: impl FnOnce(&str)) {
        let pipe = ACTIVE.lock().ok().and_then(|list| {
            list.iter()
                .find(|(s, _)| s == slot)
                .and_then(|(_, p)| p.pipe.clone())
        });
        if let Some(pipe) = pipe {
            f(&pipe);
        }
    }
}

fn cleanup_native_player(app: &tauri::AppHandle) {
    #[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
    embedded_player::stop(app);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    stop_native_mpv(None);
    #[cfg(not(all(not(any(target_os = "android", target_os = "ios")), windows)))]
    let _ = app;
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
static MPV_PATH: OnceLock<Option<String>> = OnceLock::new();
#[cfg(not(any(target_os = "android", target_os = "ios")))]
type NativeMpvChild = Arc<Mutex<Option<Child>>>;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
type NativeMpvRegistry = Mutex<HashMap<String, (u64, NativeMpvChild)>>;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static NATIVE_MPV_CHILDREN: OnceLock<NativeMpvRegistry> = OnceLock::new();
#[cfg(not(any(target_os = "android", target_os = "ios")))]
static NATIVE_MPV_GENERATION: AtomicU64 = AtomicU64::new(1);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn stop_native_mpv(slot: Option<&str>) {
    let Some(children) = NATIVE_MPV_CHILDREN.get() else {
        return;
    };
    let stopped = if let Ok(mut active) = children.lock() {
        match slot {
            Some(slot) => active
                .remove(slot)
                .map(|(_, child)| vec![child])
                .unwrap_or_default(),
            None => active
                .drain()
                .map(|(_, (_, child))| child)
                .collect::<Vec<_>>(),
        }
    } else {
        Vec::new()
    };
    for child in stopped {
        if let Ok(mut process) = child.lock() {
            if let Some(process) = process.as_mut() {
                let _ = process.kill();
                let _ = process.wait();
            }
            process.take();
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn track_native_mpv(app: tauri::AppHandle, slot: String, child: Child) {
    stop_native_mpv(Some(&slot));
    let generation = NATIVE_MPV_GENERATION.fetch_add(1, Ordering::Relaxed);
    let child = Arc::new(Mutex::new(Some(child)));
    let active = NATIVE_MPV_CHILDREN.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut active) = active.lock() {
        active.insert(slot.clone(), (generation, child.clone()));
    }
    std::thread::spawn(move || loop {
        let exited = match child.lock() {
            Ok(mut process) => match process.as_mut() {
                Some(process) => matches!(process.try_wait(), Ok(Some(_)) | Err(_)),
                None => true,
            },
            Err(_) => true,
        };
        if exited {
            let is_current = active
                .lock()
                .map(|mut active| {
                    if active.get(&slot).map(|(current, _)| *current) == Some(generation) {
                        active.remove(&slot);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if is_current {
                let _ = app.emit("native-player-closed", slot.clone());
            }
            if let Ok(mut process) = child.lock() {
                process.take();
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    });
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn resolve_mpv(app: &tauri::AppHandle) -> Option<String> {
    MPV_PATH
        .get_or_init(|| {
            let exe_name = if cfg!(windows) { "mpv.exe" } else { "mpv" };
            let mut candidates: Vec<std::path::PathBuf> = Vec::new();
            if let Ok(res_dir) = app.path().resource_dir() {
                candidates.push(res_dir.join("resources").join(exe_name));
                candidates.push(res_dir.join(exe_name));
                candidates.push(res_dir.join("mpv").join(exe_name));
                #[cfg(target_os = "macos")]
                candidates.push(res_dir.join("mpv.app").join("Contents/MacOS/mpv"));
            }
            #[cfg(debug_assertions)]
            {
                let source_resources =
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
                candidates.push(source_resources.join(exe_name));
                candidates.push(source_resources.join("mpv").join(exe_name));
                #[cfg(target_os = "macos")]
                candidates.push(source_resources.join("mpv.app").join("Contents/MacOS/mpv"));
            }
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    candidates.push(dir.join("resources").join(exe_name));
                    candidates.push(dir.join(exe_name));
                    candidates.push(dir.join("mpv").join(exe_name));
                    #[cfg(target_os = "macos")]
                    candidates.push(dir.join("mpv.app").join("Contents/MacOS/mpv"));
                }
            }
            for c in candidates {
                if c.exists() {
                    return Some(c.to_string_lossy().into_owned());
                }
            }
            find_player_bin(
                &["mpv", "mpv.exe"],
                &[
                    r"C:\Program Files\mpv\mpv.exe",
                    r"C:\Program Files\mpv.net\mpvnet.exe",
                    "/opt/homebrew/bin/mpv",
                    "/usr/local/bin/mpv",
                    "/usr/bin/mpv",
                ],
            )
        })
        .clone()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn has_embedded_player(app: tauri::AppHandle) -> bool {
    resolve_mpv(&app).is_some()
}

#[cfg(target_os = "android")]
struct AndroidMpvState(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(target_os = "android")]
fn android_mpv_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("mpv")
        .setup(|app, api| {
            let handle = api.register_android_plugin("com.pulse.rustplayer", "MpvPlugin")?;
            app.manage(AndroidMpvState(handle));
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
#[tauri::command]
fn has_embedded_player() -> bool {
    true
}

#[cfg(target_os = "ios")]
#[tauri::command]
fn has_embedded_player(_app: tauri::AppHandle) -> bool {
    false
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn open_native_player(
    app: tauri::AppHandle,
    url: String,
    user_agent: Option<String>,
    referer: Option<String>,
    title: Option<String>,
    embedded: Option<bool>,
    bounds: Option<PlayerBounds>,
    slot: Option<String>,
    muted: Option<bool>,
) -> Result<String, String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("rtsp://")
        || lower.starts_with("rtsps://"))
    {
        return Err("Only http, https, rtsp, and rtsps streams are supported.".into());
    }

    let want_embed = embedded.unwrap_or(false);
    let slot_key = slot.unwrap_or_else(|| "main".to_string());
    let start_muted = muted.unwrap_or(false);
    #[cfg(windows)]
    if want_embed {
        embedded_player::stop_slot(&app, &slot_key);
    }

    #[cfg(not(windows))]
    if want_embed {
        return Err(
            "Embedded native video surfaces are not yet supported on this platform.".into(),
        );
    }

    // Try mpv first (minimal dark Rust-Player-style window + full FFmpeg HEVC/AC3/EAC3/DTS decoding)
    if let Some(bin) = resolve_mpv(&app) {
        #[cfg(windows)]
        if want_embed {
            let b = bounds.unwrap_or(PlayerBounds {
                x: 0,
                y: 0,
                width: 960,
                height: 540,
            });
            let surface = embedded_player::container(&app, &slot_key, &b)?;
            let id = surface.0 as usize;
            let pipe = embedded_player::pipe_path(&slot_key);
            let mut mpv = Command::new(&bin);
            mpv.arg("--force-window=yes")
                .arg("--hwdec=auto")
                .arg("--background-color=#0a0a0a")
                .arg("--border=no")
                .arg("--osc=yes")
                .arg("--osd-bar=no")
                .arg("--osd-color=#ededed")
                .arg(
                    "--script-opts=osc-layout=bottombar,osc-seekbarstyle=bar,osc-hidetimeout=10000,osc-skip_backward_mbtn_left_down_command=seek -10,osc-skip_forward_mbtn_left_down_command=seek 10",
                )
                .arg(format!("--input-ipc-server={pipe}"))
                .arg(format!("--wid=0x{id:x}"));
            if start_muted {
                mpv.arg("--mute=yes");
            }
            if let Some(ua) = user_agent.as_deref().filter(|s| !s.is_empty()) {
                mpv.arg(format!("--user-agent={ua}"));
            }
            if let Some(r) = referer.as_deref().filter(|s| !s.is_empty()) {
                mpv.arg(format!("--referrer={r}"));
            }
            if let Some(t) = title.as_deref().filter(|s| !s.is_empty()) {
                mpv.arg(format!("--title=Rust Player — {t}"));
            } else {
                mpv.arg("--title=Rust Player");
            }
            mpv.arg(&url);
            let child = mpv.spawn().map_err(|error| {
                embedded_player::stop_slot(&app, &slot_key);
                format!("Could not start bundled mpv in the embedded video surface: {error}")
            })?;
            embedded_player::start(app.clone(), slot_key.clone(), child, Some(pipe));
            return Ok("mpv-embedded".into());
        }
        #[cfg(not(windows))]
        let _ = &slot_key;

        let mut mpv = Command::new(bin);
        mpv.arg("--force-window=immediate")
            .arg("--hwdec=auto")
            .arg("--background-color=#0a0a0a")
            .arg("--osd-bar=no")
            .arg("--osd-color=#ededed")
            .arg("--script-opts=osc-layout=bottombar,osc-seekbarstyle=bar,osc-hidetimeout=10000,osc-skip_backward_mbtn_left_down_command=seek -10,osc-skip_forward_mbtn_left_down_command=seek 10")
            .arg("--autofit=70%x70%");
        if let Some(ua) = user_agent.as_deref().filter(|s| !s.is_empty()) {
            mpv.arg(format!("--user-agent={ua}"));
        }
        if let Some(r) = referer.as_deref().filter(|s| !s.is_empty()) {
            mpv.arg(format!("--referrer={r}"));
        }
        if let Some(t) = title.as_deref().filter(|s| !s.is_empty()) {
            mpv.arg(format!("--title=Rust Player — {t}"));
        } else {
            mpv.arg("--title=Rust Player");
        }
        mpv.arg(&url);
        if let Ok(child) = mpv.spawn() {
            track_native_mpv(app.clone(), slot_key.clone(), child);
            return Ok("mpv-window".into());
        }
    }

    if want_embed {
        return Err("Bundled mpv is missing; the embedded video surface cannot start.".into());
    }

    // Fallback to VLC / IINA if mpv is not installed.
    let vlc_paths = [
        r"C:\Program Files\VideoLAN\VLC\vlc.exe",
        r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe",
        "/Applications/VLC.app/Contents/MacOS/VLC",
        "/usr/bin/vlc",
    ];
    if let Some(bin) = find_player_bin(&["vlc", "vlc.exe"], &vlc_paths) {
        let mut vlc = Command::new(bin);
        if let Some(ua) = user_agent.as_deref().filter(|s| !s.is_empty()) {
            vlc.arg(format!(":http-user-agent={ua}"));
        }
        if let Some(r) = referer.as_deref().filter(|s| !s.is_empty()) {
            vlc.arg(format!(":http-referrer={r}"));
        }
        if let Some(t) = title.as_deref().filter(|s| !s.is_empty()) {
            vlc.arg(format!(":meta-title={t}"));
        }
        vlc.arg(&url);
        if vlc.spawn().is_ok() {
            return Ok("vlc".into());
        }
    }

    Err("Install mpv (winget install mpv) or VLC for full HEVC/AC3/EAC3/DTS audio & video.".into())
}

#[cfg(target_os = "android")]
#[tauri::command]
fn open_native_player(
    state: tauri::State<'_, AndroidMpvState>,
    url: String,
    user_agent: Option<String>,
    referer: Option<String>,
    title: Option<String>,
    embedded: Option<bool>,
    bounds: Option<Value>,
    slot: Option<String>,
    muted: Option<bool>,
    is_live: Option<bool>,
) -> Result<String, String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("rtsp://")
        || lower.starts_with("rtsps://"))
    {
        return Err("Only http, https, rtsp, and rtsps streams are supported.".into());
    }
    let request = json!({
        "url": url,
        "userAgent": user_agent.unwrap_or_default(),
        "referer": referer.unwrap_or_default(),
        "title": title.unwrap_or_default(),
        "muted": muted.unwrap_or(false),
        "isLive": is_live.unwrap_or(true),
        "embedded": embedded.unwrap_or(true),
        "bounds": bounds,
        "slot": slot.unwrap_or_else(|| "main".into())
    });
    state
        .0
        .run_mobile_plugin::<()>("openPlayer", request)
        .map_err(|error| format!("Could not open native Android player: {error}"))?;
    Ok("mpv-embedded".into())
}

#[cfg(target_os = "ios")]
#[tauri::command]
fn open_native_player(
    _url: String,
    _user_agent: Option<String>,
    _referer: Option<String>,
    _title: Option<String>,
    _embedded: Option<bool>,
    _slot: Option<String>,
    _muted: Option<bool>,
) -> Result<String, String> {
    Err("Native mpv playback is not configured for iOS.".into())
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
#[tauri::command]
fn set_native_player_bounds(
    app: tauri::AppHandle,
    slot: Option<String>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) {
    embedded_player::update_bounds(
        &app,
        slot.as_deref().unwrap_or("main"),
        &PlayerBounds {
            x,
            y,
            width,
            height,
        },
    );
}

#[cfg(not(all(not(any(target_os = "android", target_os = "ios")), windows)))]
#[tauri::command]
fn set_native_player_bounds(_slot: Option<String>, _x: i32, _y: i32, _width: i32, _height: i32) {}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
#[tauri::command]
fn stop_native_player(app: tauri::AppHandle, slot: Option<String>) {
    match slot.as_deref() {
        Some(slot) => embedded_player::stop_slot(&app, slot),
        None => embedded_player::stop(&app),
    }
    stop_native_mpv(slot.as_deref());
}

#[cfg(target_os = "android")]
#[tauri::command]
fn stop_native_player(state: tauri::State<'_, AndroidMpvState>) {
    let _ = state.0.run_mobile_plugin::<()>("stopPlayer", json!({}));
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), not(windows)))]
#[tauri::command]
fn stop_native_player(slot: Option<String>) {
    stop_native_mpv(slot.as_deref());
}

#[cfg(target_os = "ios")]
#[tauri::command]
fn stop_native_player(_slot: Option<String>) {}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
#[tauri::command]
fn set_native_player_muted(slot: Option<String>, muted: bool) {
    embedded_player::set_muted(slot.as_deref().unwrap_or("main"), muted);
}

#[cfg(not(all(not(any(target_os = "android", target_os = "ios")), windows)))]
#[tauri::command]
fn set_native_player_muted(_slot: Option<String>, _muted: bool) {}

/// Send a raw mpv JSON IPC command to the named slot's pipe (Windows embedded only).
/// The JS overlay uses this for pause, seek, etc. No-ops on non-Windows / non-embedded.
#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
#[tauri::command]
fn native_player_command(
    slot: Option<String>,
    command: Vec<serde_json::Value>,
) -> Result<(), String> {
    use std::io::Write;
    embedded_player::with_pipe(slot.as_deref().unwrap_or("main"), |pipe| {
        let msg = serde_json::json!({ "command": command });
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe)
        {
            let _ = writeln!(file, "{msg}");
            let _ = file.flush();
        }
    });
    Ok(())
}

#[cfg(not(all(not(any(target_os = "android", target_os = "ios")), windows)))]
#[tauri::command]
fn native_player_command(
    _slot: Option<String>,
    _command: Vec<serde_json::Value>,
) -> Result<(), String> {
    Ok(())
}

#[tauri::command]
fn app_version(app: tauri::AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
fn exit_app(app: tauri::AppHandle) {
    app.exit(0);
}

static PROXY_PORT: OnceLock<u16> = OnceLock::new();
static FFMPEG_PATH: OnceLock<Option<String>> = OnceLock::new();

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn resolve_ffmpeg(app: &tauri::AppHandle) -> Option<String> {
    let exe_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(res_dir) = app.path().resource_dir() {
        candidates.push(res_dir.join("resources").join(exe_name));
        candidates.push(res_dir.join(exe_name));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("resources").join(exe_name));
            candidates.push(dir.join(exe_name));
        }
    }
    for c in candidates {
        if c.exists() {
            return Some(c.to_string_lossy().into_owned());
        }
    }
    find_player_bin(
        &[exe_name],
        &[
            r"C:\Program Files\ffmpeg\bin\ffmpeg.exe",
            "/opt/homebrew/bin/ffmpeg",
            "/usr/local/bin/ffmpeg",
            "/usr/bin/ffmpeg",
        ],
    )
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn resolve_ffmpeg(_app: &tauri::AppHandle) -> Option<String> {
    None
}

#[tauri::command]
fn has_ffmpeg(app: tauri::AppHandle) -> bool {
    FFMPEG_PATH.get_or_init(|| resolve_ffmpeg(&app)).is_some()
}

fn rewrite_m3u8(body: &str, base: &reqwest::Url, port: u16, ua: &str, referer: &str) -> String {
    let mut out = String::with_capacity(body.len() + 256);
    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            out.push_str(raw);
            out.push('\n');
            continue;
        }
        let resolved = base
            .join(line)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| line.to_string());
        let mut proxied = format!(
            "http://127.0.0.1:{port}/stream?url={}",
            encode_component(&resolved)
        );
        if !ua.is_empty() {
            proxied.push_str("&ua=");
            proxied.push_str(&encode_component(ua));
        }
        if !referer.is_empty() {
            proxied.push_str("&ref=");
            proxied.push_str(&encode_component(referer));
        }
        out.push_str(&proxied);
        out.push('\n');
    }
    out
}

async fn handle_proxy_conn(mut socket: TcpStream, port: u16) {
    let mut buf = [0u8; 8192];
    let n = match socket.read(&mut buf).await {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req_text = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_text.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    if method == "OPTIONS" {
        let _ = socket
            .write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, OPTIONS\r\nAccess-Control-Allow-Headers: *\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }
    if method != "GET" || !target.starts_with("/stream") {
        let _ = socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }

    let parsed_local = match reqwest::Url::parse(&format!("http://127.0.0.1:{port}{target}")) {
        Ok(u) => u,
        Err(_) => {
            let _ = socket
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            return;
        }
    };

    let mut stream_url = String::new();
    let mut ua = String::new();
    let mut referer = String::new();
    let mut transcode = String::new();
    for (k, v) in parsed_local.query_pairs() {
        match k.as_ref() {
            "url" => stream_url = v.into_owned(),
            "ua" => ua = v.into_owned(),
            "ref" => referer = v.into_owned(),
            "transcode" => transcode = v.into_owned(),
            _ => {}
        }
    }

    let parsed_remote = match reqwest::Url::parse(&stream_url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        _ => {
            let _ = socket
                .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
                .await;
            return;
        }
    };

    // Transcode incompatible audio (AC3/E-AC3/DTS -> AAC) while copying video untouched when requested.
    if transcode == "aac" {
        if let Some(Some(ffmpeg_bin)) = FFMPEG_PATH.get() {
            let mut cmd = tokio::process::Command::new(ffmpeg_bin);
            #[cfg(windows)]
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
            cmd.arg("-hide_banner")
                .arg("-loglevel")
                .arg("error")
                .arg("-fflags")
                .arg("+genpts+discardcorrupt")
                .arg("-reconnect")
                .arg("1")
                .arg("-reconnect_streamed")
                .arg("1")
                .arg("-reconnect_delay_max")
                .arg("5");
            if !ua.is_empty() {
                cmd.arg("-user_agent").arg(&ua);
            }
            if !referer.is_empty() {
                cmd.arg("-headers").arg(format!("Referer: {referer}\r\n"));
            }
            cmd.arg("-i")
                .arg(&stream_url)
                .arg("-map")
                .arg("0:v:0?")
                .arg("-map")
                .arg("0:a:0?")
                .arg("-c:v")
                .arg("copy")
                .arg("-c:a")
                .arg("aac")
                .arg("-ac")
                .arg("2")
                .arg("-b:a")
                .arg("192k")
                .arg("-f")
                .arg("mpegts")
                .arg("-muxdelay")
                .arg("0")
                .arg("pipe:1")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null());

            if let Ok(mut child) = cmd.spawn() {
                if let Some(mut stdout) = child.stdout.take() {
                    let hdr = b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: video/mp2t\r\nConnection: close\r\n\r\n";
                    if socket.write_all(hdr).await.is_ok() {
                        let mut chunk = [0u8; 32768];
                        loop {
                            match stdout.read(&mut chunk).await {
                                Ok(0) | Err(_) => break,
                                Ok(read_n) => {
                                    if socket.write_all(&chunk[..read_n]).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = child.start_kill();
                let _ = child.wait().await;
                return;
            }
        }
    }

    let mut req = client()
        .get(parsed_remote.clone())
        .timeout(Duration::from_secs(30));
    if !ua.is_empty() {
        req = req.header("User-Agent", &ua);
    }
    if !referer.is_empty() {
        req = req.header("Referer", &referer);
    }

    let mut resp = match req.send().await {
        Ok(r) => r,
        Err(_) => {
            let _ = socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n").await;
            return;
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let header = format!(
            "HTTP/1.1 {} {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("Error")
        );
        let _ = socket.write_all(header.as_bytes()).await;
        return;
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    let is_hls = content_type.to_ascii_lowercase().contains("mpegurl")
        || parsed_remote.path().to_ascii_lowercase().ends_with(".m3u8");

    if is_hls {
        if let Ok(text) = resp.text().await {
            let rewritten = rewrite_m3u8(&text, &parsed_remote, port, &ua, &referer);
            let header = format!(
                "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                rewritten.len()
            );
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(rewritten.as_bytes()).await;
        }
        return;
    }

    let header = format!(
        "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
    );
    if socket.write_all(header.as_bytes()).await.is_err() {
        return;
    }
    while let Ok(Some(chunk)) = resp.chunk().await {
        if socket.write_all(&chunk).await.is_err() {
            break;
        }
    }
}

#[tauri::command]
async fn start_stream_proxy(app: tauri::AppHandle) -> Result<u16, String> {
    FFMPEG_PATH.get_or_init(|| resolve_ffmpeg(&app));
    if let Some(&port) = PROXY_PORT.get() {
        return Ok(port);
    }
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to start stream proxy: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let _ = PROXY_PORT.set(port);
    tauri::async_runtime::spawn(async move {
        loop {
            if let Ok((socket, _)) = listener.accept().await {
                tauri::async_runtime::spawn(handle_proxy_conn(socket, port));
            }
        }
    });
    Ok(port)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android_mpv_plugin());
    let app = builder
        .invoke_handler(tauri::generate_handler![
            app_version,
            exit_app,
            has_ffmpeg,
            has_embedded_player,
            start_stream_proxy,
            open_native_player,
            set_native_player_bounds,
            stop_native_player,
            set_native_player_muted,
            native_player_command,
            http_request,
            stalker_request,
            check_xtream,
            parse_m3u,
            xmltv_programmes
        ])
        .build(tauri::generate_context!())
        .expect("error while building Rust Player");
    app.run(|handle, event| {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        match event {
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::Destroyed,
                ..
            } if label == "main" => {
                cleanup_native_player(handle);
                handle.exit(0);
            }
            tauri::RunEvent::Exit => {
                cleanup_native_player(handle);
            }
            _ => {}
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = (handle, event);
    });
}
