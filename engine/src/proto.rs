//! Wire protocol — mpv-style JSON IPC so the existing Tauri backend and the
//! HTML UI (`fullscreen.js`) keep working unchanged.
//!
//! Inbound (one JSON object per line on stdin):
//!   {"command":["loadfile","<url>"]}
//!   {"command":["stop"]}
//!   {"command":["seek",10,"absolute"|"relative"]}
//!   {"command":["set_property","pause",true]}
//!   {"command":["set_property","volume",50]}
//!   {"command":["set_property","mute",true]}
//!   {"command":["get_property","duration"|"time-pos"|"percent-pos"]}
//!
//! Outbound (one JSON object per line on stdout):
//!   {"event":"start-file","title":"..."}
//!   {"event":"file-loaded"}
//!   {"event":"playback-restart"}
//!   {"event":"property-change","name":"pause","data":false}
//!   {"event":"end-file","reason":"eof"|"stop"|"error"}
//!   {"event":"metadata","duration":123.4,"seekable":true}

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    LoadFile {
        url: String,
    },
    Stop,
    Seek {
        target: SeekTarget,
    },
    SetProperty {
        name: Property,
        value: PropertyValue,
    },
    GetProperty {
        name: Property,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeekTarget {
    AbsoluteSeconds(f64),
    RelativeSeconds(f64),
    AbsolutePercent(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Property {
    Pause,
    Volume,
    Mute,
    Speed,
    UserAgent,
    Referrer,
    Duration,
    TimePos,
    PercentPos,
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    Bool(bool),
    Number(f64),
    Str(String),
}

impl Property {
    fn from_name(name: &str) -> Self {
        match name {
            "pause" => Property::Pause,
            "volume" => Property::Volume,
            "mute" => Property::Mute,
            "speed" => Property::Speed,
            "user-agent" => Property::UserAgent,
            "referrer" | "referer" => Property::Referrer,
            "duration" => Property::Duration,
            "time-pos" => Property::TimePos,
            "percent-pos" => Property::PercentPos,
            other => Property::Unknown(other.to_string()),
        }
    }
}

#[derive(Deserialize)]
struct IpcMessage {
    command: Vec<serde_json::Value>,
}

pub fn parse_line(line: &str) -> Option<Command> {
    let msg: IpcMessage = match serde_json::from_str(line) {
        Ok(m) => m,
        Err(_) => return None,
    };
    let mut args = msg.command.into_iter();
    let op = args.next()?.as_str()?.to_string();
    let cmd = match op.as_str() {
        "loadfile" => {
            let url = args.next()?.as_str()?.to_string();
            Command::LoadFile { url }
        }
        "stop" => Command::Stop,
        "seek" => {
            let target = args.next()?;
            let mode = args.next().and_then(|v| v.as_str().map(str::to_string));
            let as_f64 = |v: &serde_json::Value| -> Option<f64> {
                v.as_f64().or_else(|| v.as_str()?.parse().ok())
            };
            match as_f64(&target).map(|v| (v, mode.as_deref().unwrap_or("relative"))) {
                Some((v, "absolute")) => SeekTarget::AbsoluteSeconds(v),
                Some((v, "relative")) => SeekTarget::RelativeSeconds(v),
                Some((v, "absolute-percent")) => SeekTarget::AbsolutePercent(v),
                Some((v, _)) if v <= 100.0 && mode.as_deref() == Some("percent") => {
                    SeekTarget::AbsolutePercent(v)
                }
                _ => return None,
            }
            .into()
        }
        "set_property" | "set" => {
            let name = Property::from_name(args.next()?.as_str()?);
            let value = match args.next()? {
                serde_json::Value::Bool(b) => PropertyValue::Bool(b),
                serde_json::Value::Number(n) => PropertyValue::Number(n.as_f64().unwrap_or(0.0)),
                serde_json::Value::String(s) => PropertyValue::Str(s),
                _ => return None,
            };
            Command::SetProperty { name, value }
        }
        "get_property" => Command::GetProperty {
            name: Property::from_name(args.next()?.as_str()?),
        },
        _ => return None,
    };
    Some(cmd)
}

impl From<SeekTarget> for Command {
    fn from(target: SeekTarget) -> Command {
        Command::Seek { target }
    }
}

/// Events reported back to the IPC layer / host application.
#[derive(Debug, Clone)]
pub enum Event {
    MediaInfo(crate::MediaInfo),
    FileLoaded,
    PlaybackRestart,
    PropertyChange { name: String, data: bool },
    GetPropertyReply { value: Option<f64> },
    EndFile { reason: String },
}

impl Event {
    pub fn to_json(&self) -> String {
        match self {
            Event::MediaInfo(info) => format!(
                "{{\"event\":\"media-info\",\"has_video\":{},\"has_audio\":{},\"duration\":{},\"seekable\":{}}}",
                info.has_video,
                info.has_audio,
                info.duration
                    .map(|d| serde_json::json!(d).to_string())
                    .unwrap_or_else(|| "null".into()),
                info.seekable
            ),
            Event::FileLoaded => "{\"event\":\"file-loaded\"}".into(),
            Event::PlaybackRestart => "{\"event\":\"playback-restart\"}".into(),
            Event::PropertyChange { name, data } => format!(
                "{{\"event\":\"property-change\",\"name\":\"{name}\",\"data\":{data}}}"),
            Event::GetPropertyReply { value } => match value {
                Some(v) => format!("{{\"event\":\"get-property-reply\",\"data\":{v}}}"),
                None => "{\"event\":\"get-property-reply\",\"data\":null}".into(),
            },
            Event::EndFile { reason } => {
                format!("{{\"event\":\"end-file\",\"reason\":\"{reason}\"}}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_line, Command, Property, PropertyValue};

    #[test]
    fn parses_stream_header_properties_sent_before_load() {
        let ua = parse_line(r#"{"command":["set_property","user-agent","Custom UA"]}"#);
        assert_eq!(
            ua,
            Some(Command::SetProperty {
                name: Property::UserAgent,
                value: PropertyValue::Str("Custom UA".into()),
            })
        );
        let referrer = parse_line(r#"{"command":["set_property","referrer","https://ref.test/"]}"#);
        assert_eq!(
            referrer,
            Some(Command::SetProperty {
                name: Property::Referrer,
                value: PropertyValue::Str("https://ref.test/".into()),
            })
        );
    }

    #[test]
    fn parses_loadfile_url_from_ipc_line() {
        assert_eq!(
            parse_line(r#"{"command":["loadfile","https://provider/live/1.m3u8"]}"#),
            Some(Command::LoadFile {
                url: "https://provider/live/1.m3u8".into(),
            })
        );
    }
}
