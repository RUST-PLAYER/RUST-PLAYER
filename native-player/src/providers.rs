use crate::models::{AppSettings, Category, LiveFormat, Playlist, StreamItem, Tab};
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

/// Launches native mpv (preferred) or VLC with full FFmpeg decoding and custom HTTP headers.
pub fn launch_native_player(url: &str, title: &str, settings: &AppSettings) -> Result<&'static str, String> {
    let mut mpv = Command::new("mpv");
    mpv.arg("--force-window=immediate");
    mpv.arg(format!("--title={title}"));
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

    let mut vlc = Command::new("vlc");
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

    Err("No native player found. Install mpv or VLC for full HEVC/AC3/DTS playback.".into())
}
