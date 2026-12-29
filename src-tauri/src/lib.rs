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
#[derive(Clone, Copy, serde::Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
struct PlayerBounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[derive(Clone, Debug, serde::Serialize)]
struct NativePlayerLaunch {
    mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    slot: String,
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
mod embedded_player {
    use super::PlayerBounds;
    use std::process::Child;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use tauri::{AppHandle, Emitter, Manager};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowLongPtrW, IsIconic, SetParent, SetWindowLongPtrW,
        SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SW_HIDE, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_APPWINDOW,
        WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
        WS_VISIBLE,
    };

    const PLAYER_PREFIX: &str = "mpv-video-";
    static ACTIVE: Mutex<Vec<(String, Embedded)>> = Mutex::new(Vec::new());
    static NEXT_GEN: AtomicU64 = AtomicU64::new(1);

    struct Embedded {
        generation: u64,
        child: Arc<Mutex<Option<Child>>>,
        bounds: PlayerBounds,
    }

    fn client_origin(parent: HWND) -> (i32, i32) {
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            let _ = ClientToScreen(parent, &mut origin);
        }
        (origin.x, origin.y)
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
                & !(WS_CHILD.0
                    | WS_CAPTION.0
                    | WS_THICKFRAME.0
                    | WS_MINIMIZEBOX.0
                    | WS_MAXIMIZEBOX.0
                    | WS_SYSMENU.0))
                | WS_POPUP.0
                | WS_CLIPCHILDREN.0
                | WS_CLIPSIBLINGS.0
                | WS_VISIBLE.0;
            SetWindowLongPtrW(child, GWL_STYLE, style as isize);

            let current_ex = GetWindowLongPtrW(child, GWL_EXSTYLE) as u32;
            let ex_style = (current_ex
                & !(WS_EX_APPWINDOW.0
                    | WS_EX_CLIENTEDGE.0
                    | WS_EX_WINDOWEDGE.0
                    | WS_EX_DLGMODALFRAME.0))
                | WS_EX_TOOLWINDOW.0
                | WS_EX_NOACTIVATE.0;
            SetWindowLongPtrW(child, GWL_EXSTYLE, ex_style as isize);

            // WebView2 renders through DirectComposition above child HWNDs,
            // so the video surface is a borderless top-level overlay placed
            // over the app's video rectangle and kept above the app while the
            // app is active.
            let _ = SetParent(child, None);
            let (origin_x, origin_y) = client_origin(parent);
            SetWindowPos(
                child,
                Some(HWND_TOP),
                origin_x + bounds.x,
                origin_y + bounds.y,
                bounds.width.max(1),
                bounds.height.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|e| format!("Failed to position video surface: {e}"))?;
        }
        Ok(child)
    }

    fn place(app: &AppHandle, slot: &str, bounds: &PlayerBounds) {
        let Some(window) = app.get_window(&label(slot)) else {
            return;
        };
        let Ok(child) = window.hwnd() else {
            return;
        };
        let Some(main) = app.get_webview_window("main") else {
            return;
        };
        let Ok(parent) = main.hwnd() else {
            return;
        };
        unsafe {
            let foreground = GetForegroundWindow();
            if IsIconic(parent).as_bool() || (foreground != parent && foreground != child) {
                let _ = ShowWindow(child, SW_HIDE);
                return;
            }
            let (origin_x, origin_y) = client_origin(parent);
            let _ = SetWindowPos(
                child,
                Some(HWND_TOP),
                origin_x + bounds.x,
                origin_y + bounds.y,
                bounds.width.max(1),
                bounds.height.max(1),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn update_bounds(app: &AppHandle, slot: &str, bounds: &PlayerBounds) {
        let active = ACTIVE
            .lock()
            .map(|mut list| {
                if let Some((_, player)) = list.iter_mut().find(|(s, _)| s == slot) {
                    player.bounds = *bounds;
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if active {
            place(app, slot, bounds);
        }
    }

    /// Keeps the owned video surface aligned with the main window as it moves,
    /// resizes, changes DPI, or minimizes/restores.
    pub fn sync_window(app: &AppHandle) {
        let entries: Vec<(String, PlayerBounds)> = ACTIVE
            .lock()
            .map(|list| {
                list.iter()
                    .map(|(slot, player)| (slot.clone(), player.bounds))
                    .collect()
            })
            .unwrap_or_default();
        for (slot, bounds) in entries {
            place(app, &slot, &bounds);
        }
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

    fn emit_status(app: &AppHandle, slot: &str, generation: u64, status: &str, detail: &str) {
        let is_current = ACTIVE
            .lock()
            .map(|list| {
                list.iter()
                    .any(|(s, player)| s == slot && player.generation == generation)
            })
            .unwrap_or(false);
        if !is_current {
            return;
        }
        let mut payload = serde_json::json!({ "slot": slot, "status": status });
        if !detail.is_empty() {
            payload["detail"] = serde_json::Value::String(detail.to_string());
        }
        let _ = app.emit("native-player-status", payload);
    }

    pub fn start(app: AppHandle, slot: String, mut child: Child, bounds: PlayerBounds) {
        let generation = NEXT_GEN.fetch_add(1, Ordering::SeqCst);
        let stdout = child.stdout.take();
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
                    bounds,
                },
            ));
        }

        if let Some(stdout) = stdout {
            use std::io::{BufRead, BufReader};
            let reader_app = app.clone();
            let reader_slot = slot.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    match value.get("event").and_then(|event| event.as_str()) {
                        Some("file-loaded") | Some("playback-restart") => {
                            emit_status(&reader_app, &reader_slot, generation, "playing", "");
                        }
                        Some("end-file") => {
                            let reason = value
                                .get("reason")
                                .and_then(|reason| reason.as_str())
                                .unwrap_or("");
                            if reason == "error" || reason == "eof" {
                                let detail = if reason == "eof" {
                                    "Stream ended."
                                } else {
                                    "Playback failed."
                                };
                                emit_status(&reader_app, &reader_slot, generation, "error", detail);
                            }
                        }
                        _ => {}
                    }
                }
            });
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
        let line = format!("{{\"command\":[\"set_property\",\"mute\",{muted}]}}");
        write_command(slot, &line);
    }

    /// Sends one raw JSON command line to the player process's stdin.
    pub fn write_command(slot: &str, line: &str) {
        use std::io::Write;
        let Ok(list) = ACTIVE.lock() else { return };
        let Some((_, player)) = list.iter().find(|(s, _)| s == slot) else {
            return;
        };
        let Ok(mut guard) = player.child.lock() else {
            return;
        };
        if let Some(child) = guard.as_mut() {
            if let Some(stdin) = child.stdin.as_mut() {
                let _ = writeln!(stdin, "{line}");
                let _ = stdin.flush();
            }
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
static PLAYER_PATH: OnceLock<Option<String>> = OnceLock::new();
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
fn resolve_player(app: &tauri::AppHandle) -> Option<String> {
    PLAYER_PATH
        .get_or_init(|| {
            let exe_name = if cfg!(windows) {
                "rustplay.exe"
            } else {
                "rustplay"
            };
            let mut candidates: Vec<std::path::PathBuf> = Vec::new();
            if let Ok(res_dir) = app.path().resource_dir() {
                // Bundled playback engine under resources/player/
                candidates.push(res_dir.join("resources").join("player").join(exe_name));
                candidates.push(res_dir.join("player").join(exe_name));
                candidates.push(res_dir.join(exe_name));
            }
            #[cfg(debug_assertions)]
            {
                // Dev builds: workspace target dir and a pre-placed resource.
                let source_resources =
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources");
                candidates.push(source_resources.join("player").join(exe_name));
                candidates.push(source_resources.join(exe_name));
            }
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    candidates.push(dir.join("resources").join("player").join(exe_name));
                    candidates.push(dir.join("player").join(exe_name));
                    candidates.push(dir.join(exe_name));
                }
            }
            for c in candidates {
                if c.exists() {
                    return Some(c.to_string_lossy().into_owned());
                }
            }
            None
        })
        .clone()
}

/// Launch arguments for the playback engine.
fn engine_command(bin: &str, url: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.arg(url);
    cmd
}

#[tauri::command]
fn player_platform() -> &'static str {
    std::env::consts::OS
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tauri::command]
fn has_embedded_player(app: tauri::AppHandle) -> bool {
    resolve_player(&app).is_some()
}

#[cfg(target_os = "android")]
struct AndroidMpvState(tauri::plugin::PluginHandle<tauri::Wry>);

#[cfg(target_os = "android")]
static ANDROID_APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();

#[cfg(target_os = "android")]
fn android_mpv_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("mpv")
        .setup(|app, api| {
            let _ = ANDROID_APP_HANDLE.set(app.clone());
            let handle = api.register_android_plugin("com.pulse.rustplayer", "MpvPlugin")?;
            app.manage(AndroidMpvState(handle));
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_pulse_rustplayer_MpvPlugin_nativeStatus(
    mut env: jni::JNIEnv<'_>,
    _this: jni::objects::JObject<'_>,
    session: jni::objects::JString<'_>,
    slot: jni::objects::JString<'_>,
    status: jni::objects::JString<'_>,
    detail: jni::objects::JString<'_>,
) {
    fn read(env: &mut jni::JNIEnv<'_>, value: &jni::objects::JString<'_>) -> String {
        env.get_string(value).map(Into::into).unwrap_or_default()
    }
    let session = read(&mut env, &session);
    let slot = read(&mut env, &slot);
    let status = read(&mut env, &status);
    let detail = read(&mut env, &detail);
    if session.is_empty() || status.is_empty() {
        return;
    }
    if let Some(app) = ANDROID_APP_HANDLE.get() {
        let _ = app.emit(
            "native-player-status",
            json!({
                "session": session,
                "slot": if slot.is_empty() { "main".to_string() } else { slot },
                "status": status,
                "detail": detail,
            }),
        );
    }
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
) -> Result<NativePlayerLaunch, String> {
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

    if let Some(bin) = resolve_player(&app) {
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
            let mut engine = engine_command(&bin, &url);
            engine.stdout(std::process::Stdio::piped());
            engine.arg(format!("--wid=0x{id:x}"));
            if start_muted {
                engine.arg("--mute");
            }
            if let Some(ua) = user_agent.as_deref().filter(|s| !s.is_empty()) {
                engine.arg(format!("--user-agent={ua}"));
            }
            if let Some(r) = referer.as_deref().filter(|s| !s.is_empty()) {
                engine.arg(format!("--referrer={r}"));
            }
            if let Some(t) = title.as_deref().filter(|s| !s.is_empty()) {
                engine.arg(format!("--title=Rust Player — {t}"));
            }
            let child = engine.spawn().map_err(|error| {
                embedded_player::stop_slot(&app, &slot_key);
                format!(
                    "Could not start the playback engine in the embedded video surface: {error}"
                )
            })?;
            embedded_player::start(app.clone(), slot_key.clone(), child, b);
            return Ok(NativePlayerLaunch {
                mode: "engine-embedded".into(),
                session: None,
                slot: slot_key,
            });
        }
        #[cfg(not(windows))]
        let _ = (want_embed, bounds, start_muted);

        let mut engine = engine_command(&bin, &url);
        if let Some(ua) = user_agent.as_deref().filter(|s| !s.is_empty()) {
            engine.arg(format!("--user-agent={ua}"));
        }
        if let Some(r) = referer.as_deref().filter(|s| !s.is_empty()) {
            engine.arg(format!("--referrer={r}"));
        }
        if let Some(t) = title.as_deref().filter(|s| !s.is_empty()) {
            engine.arg(format!("--title=Rust Player — {t}"));
        }
        if let Ok(child) = engine.spawn() {
            track_native_mpv(app.clone(), slot_key.clone(), child);
            return Ok(NativePlayerLaunch {
                mode: "engine-window".into(),
                session: None,
                slot: slot_key,
            });
        }
    }

    Err(
        "The Rust Player playback engine is missing or could not start. Reinstall Rust Player."
            .into(),
    )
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
) -> Result<NativePlayerLaunch, String> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("rtsp://")
        || lower.starts_with("rtsps://"))
    {
        return Err("Only http, https, rtsp, and rtsps streams are supported.".into());
    }
    let slot_key = slot.unwrap_or_else(|| "main".into());
    let request = json!({
        "url": url,
        "userAgent": user_agent.unwrap_or_default(),
        "referer": referer.unwrap_or_default(),
        "title": title.unwrap_or_default(),
        "muted": muted.unwrap_or(false),
        "isLive": is_live.unwrap_or(true),
        "embedded": embedded.unwrap_or(true),
        "bounds": bounds,
        "slot": slot_key.clone()
    });
    let response: Value = state
        .0
        .run_mobile_plugin::<Value>("openPlayer", request)
        .map_err(|error| format!("Could not open native Android player: {error}"))?;
    let session = response
        .get("session")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Ok(NativePlayerLaunch {
        mode: "mpv-embedded".into(),
        session,
        slot: slot_key,
    })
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
) -> Result<NativePlayerLaunch, String> {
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
    let _ = state.0.run_mobile_plugin::<Value>("stopPlayer", json!({}));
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

/// Send a JSON IPC command to the playback engine's stdin. Works on all
/// desktop platforms (embedded on Windows, tracked child on macOS/Linux).
#[cfg(all(not(any(target_os = "android", target_os = "ios")), windows))]
#[tauri::command]
fn native_player_command(
    slot: Option<String>,
    command: Vec<serde_json::Value>,
) -> Result<(), String> {
    let msg = serde_json::json!({ "command": command });
    embedded_player::write_command(slot.as_deref().unwrap_or("main"), &msg.to_string());
    Ok(())
}

#[cfg(all(not(any(target_os = "android", target_os = "ios")), not(windows)))]
#[tauri::command]
fn native_player_command(
    slot: Option<String>,
    command: Vec<serde_json::Value>,
) -> Result<(), String> {
    use std::io::Write;
    let msg = serde_json::json!({ "command": command }).to_string();
    let Some(children) = NATIVE_MPV_CHILDREN.get() else {
        return Ok(());
    };
    if let Ok(active) = children.lock() {
        if let Some((_, child)) = active.get(slot.as_deref().unwrap_or("main")) {
            if let Ok(mut guard) = child.lock() {
                if let Some(process) = guard.as_mut() {
                    if let Some(stdin) = process.stdin.as_mut() {
                        let _ = writeln!(stdin, "{msg}");
                        let _ = stdin.flush();
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android_mpv_plugin());
    let app = builder
        .invoke_handler(tauri::generate_handler![
            app_version,
            exit_app,
            has_embedded_player,
            player_platform,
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
            tauri::RunEvent::WindowEvent { label, event, .. } if label == "main" => {
                if matches!(&event, tauri::WindowEvent::Destroyed) {
                    cleanup_native_player(handle);
                    handle.exit(0);
                } else {
                    #[cfg(windows)]
                    if matches!(
                        &event,
                        tauri::WindowEvent::Moved(_)
                            | tauri::WindowEvent::Resized(_)
                            | tauri::WindowEvent::ScaleFactorChanged { .. }
                            | tauri::WindowEvent::Focused(_)
                    ) {
                        embedded_player::sync_window(handle);
                    }
                }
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
