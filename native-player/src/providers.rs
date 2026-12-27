use crate::models::{AppSettings, Category, EpgEntry, LiveFormat, Playlist, StreamItem, Tab};
use reqwest::blocking::Client;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Command;
use std::time::Duration;

pub fn http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("RustPlayer/1.0")
        .build()
        .map_err(|e| e.to_string())
}

pub fn normalize_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Enter a server or playlist URL.".into());
    }
    let with_scheme = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = url::Url::parse(&with_scheme).map_err(|_| "Invalid URL.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("URL must be a valid http:// or https:// address.".into());
    }
    Ok(with_scheme)
}

pub fn xtream_api(p: &Playlist, action: &str) -> Result<Value, String> {
    let base = normalize_url(&p.url)?;
    let mut u = url::Url::parse(&format!("{base}/player_api.php")).map_err(|e| e.to_string())?;
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("username", &p.user);
        q.append_pair("password", &p.pass);
        if !action.is_empty() {
            q.append_pair("action", action);
        }
    }
    let resp = http_client()?
        .get(u)
        .send()
        .map_err(|e| format!("Network error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Server returned {}", resp.status()));
    }
    resp.json::<Value>()
        .map_err(|e| format!("Invalid JSON response: {e}"))
}

pub fn fetch_xtream_tab(p: &Playlist, tab: Tab) -> Result<(Vec<Category>, Vec<StreamItem>), String> {
    let (cat_act, list_act) = match tab {
        Tab::Live => ("get_live_categories", "get_live_streams"),
        Tab::Vod => ("get_vod_categories", "get_vod_streams"),
        Tab::Series => ("get_series_categories", "get_series"),
    };
    let cats_json = xtream_api(p, cat_act)?;
    let list_json = xtream_api(p, list_act)?;

    let cats = cats_json
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|c| Category {
                    id: c["category_id"].as_str().unwrap_or_default().to_string(),
                    name: c["category_name"].as_str().unwrap_or("Category").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    let items = list_json
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|x| {
                    let id = if tab == Tab::Series {
                        x["series_id"].to_string().trim_matches('"').to_string()
                    } else {
                        x["stream_id"].to_string().trim_matches('"').to_string()
                    };
                    StreamItem {
                        id,
                        name: x["name"].as_str().unwrap_or("Untitled").to_string(),
                        category_id: x["category_id"].as_str().unwrap_or_default().to_string(),
                        icon: x["stream_icon"]
                            .as_str()
                            .or_else(|| x["cover"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                        direct_url: None,
                        container_ext: x["container_extension"]
                            .as_str()
                            .unwrap_or("mp4")
                            .to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    Ok((cats, items))
}

pub fn build_stream_url(p: &Playlist, tab: Tab, item: &StreamItem, fmt: LiveFormat) -> Result<String, String> {
    if let Some(direct) = &item.direct_url {
        return Ok(direct.clone());
    }
    let base = normalize_url(&p.url)?;
    let (kind, ext) = match tab {
        Tab::Live => ("live", fmt.ext()),
        Tab::Vod => ("movie", item.container_ext.as_str()),
        Tab::Series => ("series", item.container_ext.as_str()),
    };
    Ok(format!(
        "{base}/{kind}/{}/{}/{}.{ext}",
        url_encode(&p.user),
        url_encode(&p.pass),
        url_encode(&item.id)
    ))
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

pub struct ParsedM3u {
    pub live: (Vec<Category>, Vec<StreamItem>),
    pub vod: (Vec<Category>, Vec<StreamItem>),
    pub series: (Vec<Category>, Vec<StreamItem>),
}

pub fn parse_m3u(text: &str) -> ParsedM3u {
    let mut live_cats: HashMap<String, String> = HashMap::new();
    let mut vod_cats: HashMap<String, String> = HashMap::new();
    let mut series_cats: HashMap<String, String> = HashMap::new();
    let (mut live, mut vod, mut series) = (Vec::new(), Vec::new(), Vec::new());

    let mut cur_name = String::new();
    let mut cur_group = String::from("Uncategorized");
    let mut cur_logo = String::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXTINF") {
            cur_name = line
                .rfind(',')
                .map(|i| line[i + 1..].trim().to_string())
                .unwrap_or_else(|| "Untitled".into());
            cur_group = extract_attr(line, "group-title").unwrap_or_else(|| "Uncategorized".into());
            cur_logo = extract_attr(line, "tvg-logo").unwrap_or_default();
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if !(line.starts_with("http://")
            || line.starts_with("https://")
            || line.starts_with("rtsp://")
            || line.starts_with("rtsps://"))
        {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let is_series = lower.contains("/series/");
        let is_movie = !is_series
            && (lower.contains("/movie/")
                || lower.ends_with(".mp4")
                || lower.ends_with(".mkv")
                || lower.ends_with(".webm"));

        if is_series {
            let cid = get_or_insert_cat(&mut series_cats, &cur_group);
            series.push(StreamItem {
                id: (series.len() + 1).to_string(),
                name: std::mem::take(&mut cur_name),
                category_id: cid,
                icon: std::mem::take(&mut cur_logo),
                direct_url: Some(line.to_string()),
                container_ext: "mkv".into(),
            });
        } else if is_movie {
            let cid = get_or_insert_cat(&mut vod_cats, &cur_group);
            vod.push(StreamItem {
                id: (vod.len() + 1).to_string(),
                name: std::mem::take(&mut cur_name),
                category_id: cid,
                icon: std::mem::take(&mut cur_logo),
                direct_url: Some(line.to_string()),
                container_ext: "mp4".into(),
            });
        } else {
            let cid = get_or_insert_cat(&mut live_cats, &cur_group);
            live.push(StreamItem {
                id: (live.len() + 1).to_string(),
                name: std::mem::take(&mut cur_name),
                category_id: cid,
                icon: std::mem::take(&mut cur_logo),
                direct_url: Some(line.to_string()),
                container_ext: "ts".into(),
            });
        }
        cur_group = "Uncategorized".into();
    }

    ParsedM3u {
        live: (cats_to_vec(live_cats), live),
        vod: (cats_to_vec(vod_cats), vod),
        series: (cats_to_vec(series_cats), series),
    }
}

fn extract_attr(line: &str, name: &str) -> Option<String> {
    let key = format!("{name}=\"");
    let start = line.find(&key)? + key.len();
    let end = line[start..].find('"')? + start;
    Some(line[start..end].trim().to_string())
}

fn get_or_insert_cat(map: &mut HashMap<String, String>, name: &str) -> String {
    if let Some(id) = map.get(name) {
        return id.clone();
    }
    let id = (map.len() + 1).to_string();
    map.insert(name.to_string(), id.clone());
    id
}

fn cats_to_vec(map: HashMap<String, String>) -> Vec<Category> {
    let mut v: Vec<Category> = map
        .into_iter()
        .map(|(name, id)| Category { id, name })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Launches native mpv (minimal dark Rust-Player-style window) or VLC with full FFmpeg decoding.
pub fn launch_native_player(url: &str, title: &str, settings: &AppSettings) -> Result<&'static str, String> {
    let mpv_candidates = [
        "mpv",
        "mpv.exe",
        r"C:\Program Files\mpv\mpv.exe",
        "/opt/homebrew/bin/mpv",
        "/usr/local/bin/mpv",
    ];
    for bin in mpv_candidates {
        let mut mpv = Command::new(bin);
        mpv.arg("--force-window=immediate")
            .arg("--hwdec=auto")
            .arg("--background-color=#0a0a0a")
            .arg("--osd-bar=no")
            .arg("--osd-color=#ededed")
            .arg("--script-opts=osc-layout=slimbox,osc-seekbarstyle=bar,osc-hidetimeout=2000")
            .arg(format!("--title=Rust Player — {title}"));
        if !settings.user_agent.is_empty() {
            mpv.arg(format!("--user-agent={}", settings.user_agent));
        }
        if !settings.referer.is_empty() {
            mpv.arg(format!("--referrer={}", settings.referer));
        }
        mpv.arg(url);
        if mpv.spawn().is_ok() {
            return Ok("mpv");
        }
    }

    let vlc_candidates = [
        "vlc",
        "vlc.exe",
        r"C:\Program Files\VideoLAN\VLC\vlc.exe",
        r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe",
        "/Applications/VLC.app/Contents/MacOS/VLC",
    ];
    for bin in vlc_candidates {
        let mut vlc = Command::new(bin);
        vlc.arg(format!(":meta-title={title}"));
        if !settings.user_agent.is_empty() {
            vlc.arg(format!(":http-user-agent={}", settings.user_agent));
        }
        if !settings.referer.is_empty() {
            vlc.arg(format!(":http-referrer={}", settings.referer));
        }
        vlc.arg(url);
        if vlc.spawn().is_ok() {
            return Ok("VLC");
        }
    }

    Err("Install mpv (winget install mpv) or VLC for full HEVC/AC3/DTS playback.".into())
}

pub fn is_adult_category(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    ["adult", "xxx", "18+", "porn", "erotic"]
        .iter()
        .any(|k| l.contains(k))
}

pub fn normalize_mac(raw: &str) -> Result<String, String> {
    let hex: String = raw
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if hex.len() != 12 {
        return Err("Enter a valid MAC address (e.g. 00:1A:79:XX:XX:XX).".into());
    }
    Ok(format!(
        "{}:{}:{}:{}:{}:{}",
        &hex[0..2],
        &hex[2..4],
        &hex[4..6],
        &hex[6..8],
        &hex[8..10],
        &hex[10..12]
    ))
}

pub fn fetch_stalker_channels(p: &Playlist) -> Result<(Vec<Category>, Vec<StreamItem>), String> {
    let base = normalize_url(&p.url)?.trim_end_matches("/c").to_string();
    let mac = normalize_mac(&p.mac)?;
    let client = http_client()?;
    let cookie = format!("mac={mac}");

    let hs: Value = client
        .get(format!("{base}/portal.php?type=stb&action=handshake&token=&JsHttpRequest=1-xml"))
        .header("Cookie", &cookie)
        .header("X-User-Agent", "Model: MAG250; Link: WiFi")
        .send()
        .map_err(|e| format!("Portal unreachable: {e}"))?
        .json()
        .map_err(|e| format!("Invalid handshake response: {e}"))?;

    let token = hs["js"]["token"]
        .as_str()
        .ok_or_else(|| "Portal rejected MAC address or handshake failed.".to_string())?;
    let auth = format!("Bearer {token}");

    let genres_json: Value = client
        .get(format!("{base}/portal.php?type=itv&action=get_genres&JsHttpRequest=1-xml"))
        .header("Cookie", &cookie)
        .header("Authorization", &auth)
        .send()
        .map_err(|e| e.to_string())?
        .json()
        .map_err(|e| e.to_string())?;

    let chans_json: Value = client
        .get(format!("{base}/portal.php?type=itv&action=get_all_channels&JsHttpRequest=1-xml"))
        .header("Cookie", &cookie)
        .header("Authorization", &auth)
        .send()
        .map_err(|e| e.to_string())?
        .json()
        .map_err(|e| e.to_string())?;

    let cats = genres_json["js"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|g| Category {
                    id: g["id"].to_string().trim_matches('"').to_string(),
                    name: g["title"].as_str().unwrap_or("Category").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    let raw_list = chans_json["js"]["data"]
        .as_array()
        .or_else(|| chans_json["js"].as_array());

    let items = raw_list
        .map(|arr| {
            arr.iter()
                .map(|ch| {
                    let cmd = ch["cmd"].as_str().unwrap_or("").trim();
                    let cleaned = cmd.strip_prefix("ffmpeg ").unwrap_or(cmd).trim();
                    let direct = if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
                        Some(cleaned.to_string())
                    } else {
                        None
                    };
                    StreamItem {
                        id: ch["id"].to_string().trim_matches('"').to_string(),
                        name: ch["name"].as_str().unwrap_or("Channel").to_string(),
                        category_id: ch["tv_genre_id"].to_string().trim_matches('"').to_string(),
                        icon: ch["logo"].as_str().unwrap_or_default().to_string(),
                        direct_url: direct,
                        container_ext: "ts".into(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    Ok((cats, items))
}

pub fn fetch_xtream_epg(p: &Playlist, stream_id: &str) -> Vec<EpgEntry> {
    let Ok(base) = normalize_url(&p.url) else { return Vec::new() };
    let Ok(mut u) = url::Url::parse(&format!("{base}/player_api.php")) else { return Vec::new() };
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("username", &p.user);
        q.append_pair("password", &p.pass);
        q.append_pair("action", "get_short_epg");
        q.append_pair("stream_id", stream_id);
        q.append_pair("limit", "6");
    }
    let Ok(resp) = http_client().and_then(|c| c.get(u).send().map_err(|e| e.to_string())) else {
        return Vec::new();
    };
    let Ok(json) = resp.json::<Value>() else { return Vec::new() };
    json["epg_listings"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|e| {
                    let title = e["title"].as_str()?.to_string();
                    let start = e["start"].as_str().unwrap_or("").to_string();
                    Some(EpgEntry { start, title })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Launches up to 4 streams side-by-side in mpv (Multi-view).
pub fn launch_multiview(urls: &[(String, String)], settings: &AppSettings) -> Result<usize, String> {
    if urls.is_empty() {
        return Err("No channels selected for multi-view.".into());
    }
    let geom = ["50%x50%+0+0", "50%x50%+50%+0", "50%x50%+0+50%", "50%x50%+50%+50%"];
    let mut launched = 0usize;
    for (idx, (title, url)) in urls.iter().take(4).enumerate() {
        let mut cmd = Command::new("mpv");
        cmd.arg("--force-window=immediate")
            .arg(format!("--geometry={}", geom[idx]))
            .arg(format!("--title={title}"));
        if idx > 0 {
            cmd.arg("--mute=yes");
        }
        if !settings.user_agent.is_empty() {
            cmd.arg(format!("--user-agent={}", settings.user_agent));
        }
        if !settings.referer.is_empty() {
            cmd.arg(format!("--referrer={}", settings.referer));
        }
        cmd.arg(url);
        if cmd.spawn().is_ok() {
            launched += 1;
        }
    }
    if launched == 0 {
        Err("Install mpv to use multi-view playback.".into())
    } else {
        Ok(launched)
    }
}
