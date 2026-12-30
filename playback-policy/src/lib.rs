//! Shared playback egress policy.
//!
//! Media URLs can arrive from untrusted playlist/catalog content, and the
//! native players follow redirects and nested HLS URLs on their own. The
//! checks here are used by the Tauri launch command and by the native players:
//! top-level URLs are validated before playback, and a loopback HTTP proxy
//! enforces the same policy for every HTTP(S) request the player makes.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use url::{Host, Url};

pub const LOCAL_NETWORK_BLOCKED: &str = "This stream uses a local/private network address. Edit the playlist and enable local network access to continue.";
pub const CLEARTEXT_HTTP_BLOCKED: &str = "This stream uses unencrypted HTTP. Edit the playlist and confirm the HTTP warning to continue.";
pub const RTSP_LOCAL_CONSENT_REQUIRED: &str = "RTSP streams require local/private network access consent because the player cannot restrict their connection destinations. Edit the playlist and enable local/private network access to continue.";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlaybackPolicy {
    pub allow_local: bool,
    pub allow_http: bool,
}

impl PlaybackPolicy {
    pub fn new(allow_local: bool, allow_http: bool) -> Self {
        Self {
            allow_local,
            allow_http,
        }
    }

    fn needs_proxy(self) -> bool {
        !(self.allow_local && self.allow_http)
    }
}

pub fn is_local_hostname(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host == "local"
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".home.arpa")
}

pub fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || octets[0] == 0
        || octets[0] >= 240
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0)
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 2)
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19))
        || (octets[0] == 198 && octets[1] == 51 && octets[2] == 100)
        || (octets[0] == 203 && octets[1] == 0 && octets[2] == 113))
}

pub fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    let segments = ip.segments();
    // Only global unicast (2000::/3) is public. Also exclude the IANA
    // special-purpose blocks inside it so non-global destinations cannot
    // bypass local-network consent.
    if (segments[0] & 0xe000) != 0x2000 {
        return false;
    }
    !((segments[0] == 0x2001 && (segments[1] & 0xfe00) == 0) // 2001::/23 IETF protocol assignments
        || (segments[0] == 0x2001 && segments[1] == 0x0db8) // 2001:db8::/32 documentation
        || segments[0] == 0x2002 // 2002::/16 6to4
        || (segments[0] == 0x3fff && (segments[1] & 0xf000) == 0)) // 3fff::/20 documentation
}

pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_ipv4(ip),
        IpAddr::V6(ip) => is_public_ipv6(ip),
    }
}

fn port_for(url: &Url) -> u16 {
    url.port_or_known_default().unwrap_or(match url.scheme() {
        "https" => 443,
        "http" => 80,
        "rtsps" => 322,
        _ => 554,
    })
}

fn validate_host(host: Host<&str>, port: u16) -> Result<(), String> {
    match host {
        Host::Ipv4(ip) => {
            if !is_public_ipv4(ip) {
                return Err(LOCAL_NETWORK_BLOCKED.into());
            }
        }
        Host::Ipv6(ip) => {
            if !is_public_ipv6(ip) {
                return Err(LOCAL_NETWORK_BLOCKED.into());
            }
        }
        Host::Domain(name) => {
            if is_local_hostname(name) {
                return Err(LOCAL_NETWORK_BLOCKED.into());
            }
            let addrs: Vec<SocketAddr> = (name, port)
                .to_socket_addrs()
                .map_err(|_| "Could not resolve the stream host.".to_string())?
                .collect();
            if addrs.is_empty() {
                return Err("Could not resolve the stream host.".into());
            }
            if addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
                return Err(LOCAL_NETWORK_BLOCKED.into());
            }
        }
    }
    Ok(())
}

/// Validates a media URL against the active playlist policy. For HTTP(S),
/// public-only policies perform a DNS preflight here and the native proxy
/// repeats resolution and validation at connection time so DNS rebinding
/// cannot bypass the check. Redirects and nested HLS resources are checked per
/// request by that proxy.
///
/// FFmpeg opens RTSP control sockets directly and can negotiate separate
/// UDP/RTP sockets, outside the HTTP filtering proxy. Those destinations cannot
/// be enforced at connection time, so RTSP(S) fails closed unless the user has
/// explicitly consented to local/private network access (at which point there
/// is no destination restriction left to bypass).
pub fn validate_media_url(raw: &str, policy: PlaybackPolicy) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|_| "Enter a valid stream URL.".to_string())?;
    match url.scheme() {
        "http" | "https" | "rtsp" | "rtsps" => {}
        _ => return Err("Only HTTP, HTTPS, RTSP, and RTSPS streams are supported.".into()),
    }
    if matches!(url.scheme(), "rtsp" | "rtsps") && !policy.allow_local {
        return Err(RTSP_LOCAL_CONSENT_REQUIRED.into());
    }
    if url.scheme() == "http" && !policy.allow_http {
        return Err(CLEARTEXT_HTTP_BLOCKED.into());
    }
    let host = url
        .host()
        .ok_or_else(|| "Enter a valid stream host.".to_string())?;
    if !policy.allow_local {
        validate_host(host, port_for(&url))?;
    }
    Ok(url)
}

/// Protocol whitelist applied to FFmpeg/mpv inputs. Leaving `http` out when
/// cleartext HTTP is not allowed blocks nested HTTP redirects/HLS segments as
/// an additional layer on top of the filtering proxy.
pub fn protocol_whitelist(policy: PlaybackPolicy) -> &'static str {
    if policy.allow_http {
        "http,https,tls,tcp,httpproxy,crypto,data"
    } else {
        "https,tls,tcp,httpproxy,crypto,data"
    }
}

/// Protocol whitelist for a specific top-level media URL. HTTP(S)/HLS inputs
/// must not be able to open nested RTSP/UDP/RTP resources outside the HTTP
/// policy proxy; RTSP(S) inputs may use their required transport protocols.
pub fn protocol_whitelist_for_url(raw: &str, policy: PlaybackPolicy) -> &'static str {
    let is_rtsp = Url::parse(raw.trim())
        .map(|url| matches!(url.scheme(), "rtsp" | "rtsps"))
        .unwrap_or(false);
    if !is_rtsp {
        return protocol_whitelist(policy);
    }
    // RTSP is an AVFMT_NOFILE demuxer: the top-level scheme is handled by the
    // demuxer, while lower transports are opened as tcp/tls/http. Omitting
    // rtsp/rtsps here blocks cross-origin RTSP redirects (ff_format_check_set_url)
    // while still allowing the initial RTSP connection.
    if policy.allow_http {
        "rtp,udp,tls,tcp,http,https,httpproxy,crypto,data"
    } else {
        "rtp,udp,tls,tcp,https,httpproxy,crypto,data"
    }
}

/// Clears proxy bypass variables in a dedicated player process so the local
/// policy proxy cannot be skipped through `no_proxy`.
pub fn clear_proxy_environment() {
    for key in ["no_proxy", "NO_PROXY"] {
        std::env::remove_var(key);
    }
}

fn parse_authority(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    let authority = authority.trim();
    if authority.is_empty()
        || authority
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err("invalid target authority".into());
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, tail)) = rest.split_once(']') else {
            return Err("invalid IPv6 target authority".into());
        };
        if host.is_empty() {
            return Err("missing target host".into());
        }
        let port = if tail.is_empty() {
            default_port
        } else if let Some(port) = tail.strip_prefix(':') {
            port.parse::<u16>()
                .map_err(|_| "invalid target port".to_string())?
        } else {
            return Err("invalid target authority".into());
        };
        return Ok((host.to_ascii_lowercase(), port));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            let port = port
                .parse::<u16>()
                .map_err(|_| "invalid target port".to_string())?;
            (host, port)
        }
        _ => (authority, default_port),
    };
    if host.is_empty() {
        return Err("missing target host".into());
    }
    Ok((host.to_ascii_lowercase(), port))
}

fn resolve_target(
    host: &str,
    port: u16,
    policy: PlaybackPolicy,
) -> Result<Vec<SocketAddr>, String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !policy.allow_local && !is_public_ip(ip) {
            return Err(LOCAL_NETWORK_BLOCKED.into());
        }
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    if !policy.allow_local && is_local_hostname(host) {
        return Err(LOCAL_NETWORK_BLOCKED.into());
    }
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|_| "Could not resolve the stream host.".to_string())?
        .collect();
    if addrs.is_empty() {
        return Err("Could not resolve the stream host.".into());
    }
    if !policy.allow_local && addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
        return Err(LOCAL_NETWORK_BLOCKED.into());
    }
    Ok(addrs)
}

fn connect_target(addrs: &[SocketAddr]) -> Result<TcpStream, String> {
    let mut last_error = None;
    for addr in addrs {
        match TcpStream::connect_timeout(addr, Duration::from_secs(20)) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error
        .map(|error| error.to_string())
        .unwrap_or_else(|| "Could not reach the stream host.".into()))
}

fn send_denied(stream: &mut TcpStream, status: &str) {
    let response = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn read_request_head(stream: &mut TcpStream) -> Result<String, String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
    let mut bytes = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    while bytes.len() < 65_536 {
        stream
            .read_exact(&mut byte)
            .map_err(|_| "incomplete request header".to_string())?;
        bytes.push(byte[0]);
        if bytes.ends_with(b"\r\n\r\n") {
            return String::from_utf8(bytes).map_err(|_| "invalid request header".into());
        }
    }
    Err("request header too large".into())
}

fn relay_tunnel(client: TcpStream, target: TcpStream) {
    let Ok(mut client_read) = client.try_clone() else {
        return;
    };
    let Ok(mut target_read) = target.try_clone() else {
        return;
    };
    let mut client_write = client;
    let mut target_write = target;
    let upstream = thread::spawn(move || {
        let _ = io::copy(&mut client_read, &mut target_write);
        let _ = target_write.shutdown(std::net::Shutdown::Write);
    });
    let _ = io::copy(&mut target_read, &mut client_write);
    let _ = client_write.shutdown(std::net::Shutdown::Write);
    let _ = upstream.join();
}

fn handle_connect(stream: &mut TcpStream, target: &str, policy: PlaybackPolicy) {
    let Ok((host, port)) = parse_authority(target, 443) else {
        send_denied(stream, "400 Bad Request");
        return;
    };
    let addrs = match resolve_target(&host, port, policy) {
        Ok(addrs) => addrs,
        Err(_) => {
            send_denied(stream, "403 Forbidden");
            return;
        }
    };
    let target = match connect_target(&addrs) {
        Ok(target) => target,
        Err(_) => {
            send_denied(stream, "502 Bad Gateway");
            return;
        }
    };
    let _ = stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
    let _ = stream.flush();
    let _ = stream.set_read_timeout(None);
    let Ok(client) = stream.try_clone() else {
        return;
    };
    relay_tunnel(client, target);
}

fn forward_http(
    stream: &mut TcpStream,
    method: &str,
    target_url: &str,
    lines: &[&str],
    policy: PlaybackPolicy,
) {
    if !policy.allow_http {
        send_denied(stream, "403 Forbidden");
        return;
    }
    let Ok(url) = Url::parse(target_url) else {
        send_denied(stream, "400 Bad Request");
        return;
    };
    if url.scheme() != "http" {
        send_denied(stream, "400 Bad Request");
        return;
    }
    let Some(parsed_host) = url.host() else {
        send_denied(stream, "400 Bad Request");
        return;
    };
    let (host, host_header) = match parsed_host {
        Host::Ipv4(ip) => (ip.to_string(), ip.to_string()),
        Host::Ipv6(ip) => (ip.to_string(), format!("[{ip}]")),
        Host::Domain(domain) => (domain.to_string(), domain.to_string()),
    };
    let port = url.port_or_known_default().unwrap_or(80);
    let addrs = match resolve_target(&host, port, policy) {
        Ok(addrs) => addrs,
        Err(_) => {
            send_denied(stream, "403 Forbidden");
            return;
        }
    };
    let Ok(mut target) = connect_target(&addrs) else {
        send_denied(stream, "502 Bad Gateway");
        return;
    };
    let mut origin = url.path().to_string();
    if origin.is_empty() {
        origin.push('/');
    }
    if let Some(query) = url.query() {
        origin.push('?');
        origin.push_str(query);
    }
    let mut request = format!("{method} {origin} HTTP/1.1\r\n");
    let mut saw_host = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let lower = name.trim().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "proxy-connection" | "proxy-authorization" | "connection"
        ) {
            continue;
        }
        if lower == "host" {
            saw_host = true;
        }
        request.push_str(name.trim());
        request.push_str(": ");
        request.push_str(value.trim());
        request.push_str("\r\n");
    }
    if !saw_host {
        request.push_str("Host: ");
        request.push_str(&host_header);
        if let Some(explicit_port) = url.port() {
            request.push(':');
            request.push_str(&explicit_port.to_string());
        }
        request.push_str("\r\n");
    }
    request.push_str("Connection: close\r\n\r\n");
    if target.write_all(request.as_bytes()).is_err() {
        send_denied(stream, "502 Bad Gateway");
        return;
    }
    let _ = stream.set_read_timeout(None);
    let _ = io::copy(&mut target, stream);
    let _ = stream.flush();
}

fn handle_client(mut stream: TcpStream, policy: PlaybackPolicy) {
    let Ok(head) = read_request_head(&mut stream) else {
        return;
    };
    let mut request_lines = head.split("\r\n");
    let Some(request_line) = request_lines.next() else {
        return;
    };
    let mut parts = request_line.split_whitespace();
    let Some(method) = parts.next() else {
        return;
    };
    let Some(target) = parts.next() else {
        return;
    };
    let lines: Vec<&str> = request_lines.filter(|line| !line.is_empty()).collect();
    if method.eq_ignore_ascii_case("CONNECT") {
        handle_connect(&mut stream, target, policy);
    } else if method.eq_ignore_ascii_case("GET")
        || method.eq_ignore_ascii_case("HEAD")
        || method.eq_ignore_ascii_case("OPTIONS")
    {
        forward_http(&mut stream, method, target, &lines, policy);
    } else {
        send_denied(&mut stream, "405 Method Not Allowed");
    }
}

/// Loopback HTTP proxy used by the native players. Every HTTP request and
/// HTTPS CONNECT is validated against the active playlist policy, including
/// redirects and nested HLS child playlists/segments.
pub struct FilteringProxy {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FilteringProxy {
    pub fn start(policy: PlaybackPolicy) -> Result<Self, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|error| format!("Could not start playback network policy: {error}"))?;
        let addr = listener
            .local_addr()
            .map_err(|error| format!("Could not start playback network policy: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("Could not start playback network policy: {error}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        thread::spawn(move || handle_client(stream, policy));
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn start_for(policy: PlaybackPolicy) -> Result<Option<Self>, String> {
        if policy.needs_proxy() {
            Self::start(policy).map(Some)
        } else {
            Ok(None)
        }
    }
}

impl Drop for FilteringProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn proxy_roundtrip(proxy: &FilteringProxy, request: &str) -> String {
        let mut stream = TcpStream::connect(proxy.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        String::from_utf8_lossy(&response).into_owned()
    }

    fn http_server(response: &'static str) -> (SocketAddr, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while stream.read_exact(&mut byte).is_ok() {
                request.push(byte[0]);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            stream.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        (addr, handle)
    }

    #[test]
    fn validates_media_urls_against_policy() {
        let closed = PlaybackPolicy::default();
        let local_ok = PlaybackPolicy::new(true, false);
        let all_ok = PlaybackPolicy::new(true, true);

        assert!(validate_media_url("https://8.8.8.8/live/1.m3u8", closed).is_ok());
        for blocked in [
            "http://example.com/live/1.m3u8",
            "http://127.0.0.1:8080/live/1.m3u8",
            "https://127.0.0.1:8080/live/1.m3u8",
            "https://[::1]/live/1.m3u8",
            "https://[::ffff:7f00:1]/live/1.m3u8",
            "https://[::ffff:127.0.0.1]/live/1.m3u8",
            "https://10.0.0.2/live.m3u8",
            "https://192.0.2.1/live.m3u8",
            "https://198.51.100.1/live.m3u8",
            "https://203.0.113.1/live.m3u8",
            "https://240.0.0.1/live.m3u8",
            "https://[2001:db8::1]/live.m3u8",
            "https://[2001:2::1]/live.m3u8",
            "https://[3fff::1]/live.m3u8",
            "https://[2001::1]/live.m3u8",
            "https://[2002::1]/live.m3u8",
            "https://[5f00::1]/live.m3u8",
            "https://[64:ff9b::1]/live.m3u8",
            "https://[4000::1]/live.m3u8",
            "https://[100::1]/live.m3u8",
            "https://[ff02::1]/live.m3u8",
            "https://[::ffff:c633:6401]/live.m3u8",
            "https://[::ffff:cb00:7101]/live.m3u8",
            "http://2130706433/live.m3u8",
            "http://127.1/live.m3u8",
            "http://0x7f000001/live.m3u8",
            "https://localhost/live.m3u8",
            "https://router.local/live.m3u8",
            "rtsp://192.168.1.20/live",
            "file:///etc/passwd",
            "ftp://example.com/live",
        ] {
            assert!(
                validate_media_url(blocked, closed).is_err(),
                "expected blocked: {blocked}"
            );
        }
        assert!(validate_media_url("https://127.0.0.1/live.m3u8", local_ok).is_ok());
        assert!(validate_media_url("http://8.8.8.8/live.m3u8", all_ok).is_ok());
        assert!(validate_media_url("http://127.0.0.1/live.m3u8", local_ok).is_err());
        assert!(validate_media_url("https://[::ffff:7f00:1]/live.m3u8", closed).is_err());
        assert!(validate_media_url("https://[2001:4860:4860::8888]/", closed).is_ok());
        assert!(validate_media_url("https://[2606:4700:4700::1111]/", closed).is_ok());

        let rtsp_error = validate_media_url("rtsp://8.8.8.8/live?token=secret", closed)
            .expect_err("public RTSP must fail closed without local consent");
        assert!(rtsp_error.contains("RTSP streams require"), "{rtsp_error}");
        assert!(!rtsp_error.contains("8.8.8.8"));
        assert!(!rtsp_error.contains("token=secret"));
        assert!(
            validate_media_url("rtsp://8.8.8.8/live", PlaybackPolicy::new(false, true)).is_err(),
            "HTTP consent alone must not enable direct RTSP connections"
        );
        assert!(
            validate_media_url("rtsp://8.8.8.8/live", PlaybackPolicy::new(true, false)).is_ok(),
            "fully consented RTSP should remain available"
        );
        assert!(validate_media_url("rtsps://8.8.8.8/live", local_ok).is_ok());
        assert!(validate_media_url("rtsp://192.168.1.20/live", local_ok).is_ok());
    }

    #[test]
    fn protocol_whitelist_omits_http_without_consent() {
        let strict = protocol_whitelist(PlaybackPolicy::default());
        assert!(!strict.split(',').any(|item| item == "http"));
        assert!(strict.split(',').any(|item| item == "https"));
        assert!(!strict
            .split(',')
            .any(|item| matches!(item, "rtsp" | "rtp" | "udp")));
        let allowed = protocol_whitelist(PlaybackPolicy::new(false, true));
        assert!(allowed.split(',').any(|item| item == "http"));
        let rtsp = protocol_whitelist_for_url(
            "rtsp://192.168.1.20/live",
            PlaybackPolicy::new(true, false),
        );
        assert!(rtsp.split(',').any(|item| item == "rtp"));
        assert!(rtsp.split(',').any(|item| item == "udp"));
        assert!(!rtsp.split(',').any(|item| item == "http"));
        assert!(!rtsp.split(',').any(|item| item == "rtsp"));
        assert!(!rtsp.split(',').any(|item| item == "rtsps"));
    }

    #[test]
    fn proxy_denies_private_ipv6_http_and_connect_targets() {
        let proxy = FilteringProxy::start(PlaybackPolicy::default()).unwrap();
        let response = proxy_roundtrip(
            &proxy,
            "GET http://[::1]:9/stream HTTP/1.1\r\nHost: [::1]:9\r\n\r\n",
        );
        assert!(response.starts_with("HTTP/1.1 403"), "{response}");
        let mapped = proxy_roundtrip(
            &proxy,
            "GET http://[::ffff:127.0.0.1]:9/stream HTTP/1.1\r\nHost: [::ffff:127.0.0.1]:9\r\n\r\n",
        );
        assert!(mapped.starts_with("HTTP/1.1 403"), "{mapped}");
        let connect = proxy_roundtrip(&proxy, "CONNECT [::1]:9 HTTP/1.1\r\nHost: [::1]:9\r\n\r\n");
        assert!(connect.starts_with("HTTP/1.1 403"), "{connect}");
    }

    #[test]
    fn proxy_blocks_http_and_private_targets_before_contacting_them() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();

        let proxy = FilteringProxy::start(PlaybackPolicy::default()).unwrap();
        let response = proxy_roundtrip(
            &proxy,
            &format!("GET http://127.0.0.1:{port}/stream HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        );
        assert!(response.starts_with("HTTP/1.1 403"), "{response}");
        assert!(listener.accept().is_err(), "blocked target was contacted");

        let local_http = FilteringProxy::start(PlaybackPolicy::new(true, false)).unwrap();
        let response = proxy_roundtrip(
            &local_http,
            &format!("GET http://127.0.0.1:{port}/stream HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        );
        assert!(response.starts_with("HTTP/1.1 403"), "{response}");
        assert!(
            listener.accept().is_err(),
            "blocked HTTP target was contacted"
        );

        let connect_response = proxy_roundtrip(
            &proxy,
            &format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
        );
        assert!(
            connect_response.starts_with("HTTP/1.1 403"),
            "{connect_response}"
        );
        assert!(
            listener.accept().is_err(),
            "blocked CONNECT target was contacted"
        );

        let hostname_response = proxy_roundtrip(
            &proxy,
            &format!("CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        );
        assert!(
            hostname_response.starts_with("HTTP/1.1 403"),
            "{hostname_response}"
        );
    }

    #[test]
    fn proxy_forwards_consented_local_http_and_preserves_stream_headers() {
        let (addr, server) =
            http_server("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
        let proxy = FilteringProxy::start(PlaybackPolicy::new(true, true)).unwrap();
        let response = proxy_roundtrip(
            &proxy,
            &format!(
                "GET http://127.0.0.1:{}/live/1.ts?token=abc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUser-Agent: Test UA\r\nReferer: https://ref.example/\r\nProxy-Connection: Keep-Alive\r\n\r\n",
                addr.port(),
                addr.port()
            ),
        );
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("hello"), "{response}");
        let forwarded = server.join().unwrap();
        assert!(
            forwarded.starts_with("GET /live/1.ts?token=abc HTTP/1.1\r\n"),
            "{forwarded}"
        );
        assert!(forwarded.contains("User-Agent: Test UA\r\n"), "{forwarded}");
        assert!(
            forwarded.contains("Referer: https://ref.example/\r\n"),
            "{forwarded}"
        );
        assert!(
            !forwarded.to_ascii_lowercase().contains("proxy-connection:"),
            "{forwarded}"
        );
        assert!(forwarded.contains("Connection: close\r\n"), "{forwarded}");
    }

    #[test]
    fn proxy_denies_plain_http_when_local_is_allowed_but_http_is_not() {
        let (addr, _server) =
            http_server("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno");
        let proxy = FilteringProxy::start(PlaybackPolicy::new(true, false)).unwrap();
        let response = proxy_roundtrip(
            &proxy,
            &format!(
                "GET http://127.0.0.1:{}/stream HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
                addr.port()
            ),
        );
        assert!(response.starts_with("HTTP/1.1 403"), "{response}");
    }
}
