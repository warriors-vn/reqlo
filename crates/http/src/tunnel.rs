//! A TCP connection to a host through a proxy, for what reqwest doesn't
//! carry itself (WebSockets): an HTTP `CONNECT` tunnel or a SOCKS5 one.

use std::net::{IpAddr, SocketAddr};

use base64::Engine as _;
use percent_encoding::percent_decode_str;
use reqwest::Url;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{ProxyMode, ProxySettings};

/// The most a proxy's answer to `CONNECT` may take before its blank line.
const MAX_HEAD: usize = 16 * 1024;

/// The proxy a connection to `host` over `scheme` (`ws`, `wss`, `http`,
/// `https`) goes through, or none to connect straight.
pub fn proxy_for(settings: &ProxySettings, scheme: &str, host: &str) -> Result<Option<Url>, String> {
    let (address, bypass) = match settings.mode {
        ProxyMode::Off => return Ok(None),
        ProxyMode::Manual => {
            settings.check()?;
            (settings.url.trim().to_owned(), settings.bypass.clone())
        }
        ProxyMode::System => {
            let secure = matches!(scheme, "wss" | "https");
            let names: &[&str] = if secure { &["https_proxy", "HTTPS_PROXY"] } else { &["http_proxy", "HTTP_PROXY"] };
            let found = names.iter().chain(&["all_proxy", "ALL_PROXY"]).find_map(|name| env(name));
            let Some(address) = found else { return Ok(None) };
            (address, env("no_proxy").or_else(|| env("NO_PROXY")).unwrap_or_default())
        }
    };
    if bypassed(&bypass, host) {
        return Ok(None);
    }
    // The variables often leave the scheme out: `proxy.corp:3128`.
    let address = if address.contains("://") { address } else { format!("http://{address}") };
    Url::parse(&address).map(Some).map_err(|_| format!("“{address}” isn't a proxy address."))
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Whether `host` is on a comma separated list of hosts to reach straight:
/// `*`, a name (`example.com` or `.example.com`, either covering its
/// subdomains), an address, or a range (`10.0.0.0/8`).
pub fn bypassed(list: &str, host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    let ip = host.parse::<IpAddr>().ok();
    list.split(',').map(str::trim).filter(|e| !e.is_empty()).any(|entry| {
        let entry = entry.to_ascii_lowercase();
        if entry == "*" {
            return true;
        }
        if let Some((net, bits)) = entry.split_once('/') {
            let (Some(ip), Ok(net), Ok(bits)) = (ip, net.parse::<IpAddr>(), bits.parse::<u32>()) else { return false };
            return in_range(ip, net, bits);
        }
        let entry = entry.trim_start_matches("*.").trim_start_matches('.').trim_start_matches('[');
        let entry = entry.trim_end_matches(']');
        if let (Some(ip), Ok(other)) = (ip, entry.parse::<IpAddr>()) {
            return ip == other;
        }
        // A port after the name only narrows it in curl; Reqlo ignores it.
        let entry = entry.rsplit_once(':').filter(|(_, p)| p.parse::<u16>().is_ok()).map_or(entry, |(name, _)| name);
        host == entry || host.ends_with(&format!(".{entry}"))
    })
}

fn in_range(ip: IpAddr, net: IpAddr, bits: u32) -> bool {
    match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) if bits <= 32 => {
            let mask = u32::MAX.checked_shl(32 - bits).unwrap_or(0);
            u32::from(ip) & mask == u32::from(net) & mask
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) if bits <= 128 => {
            let mask = u128::MAX.checked_shl(128 - bits).unwrap_or(0);
            u128::from(ip) & mask == u128::from(net) & mask
        }
        _ => false,
    }
}

/// A connection to `host:port` that runs through `proxy`.
pub async fn open(proxy: &Url, host: &str, port: u16) -> Result<TcpStream, String> {
    let scheme = proxy.scheme();
    let proxy_host = proxy.host_str().ok_or_else(|| format!("The proxy address {proxy} has no host."))?;
    let proxy_port = proxy.port_or_known_default().unwrap_or(if scheme.starts_with("socks") { 1080 } else { 80 });
    let login = (!proxy.username().is_empty()).then(|| {
        let decode = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
        (decode(proxy.username()), decode(proxy.password().unwrap_or("")))
    });
    let mut stream = TcpStream::connect((proxy_host.trim_start_matches('[').trim_end_matches(']'), proxy_port))
        .await
        .map_err(|e| format!("Couldn't connect to the proxy {proxy_host}:{proxy_port}: {e}"))?;
    match scheme {
        "http" => connect_tunnel(&mut stream, host, port, login).await?,
        "socks5" | "socks5h" => socks5(&mut stream, host, port, login, scheme == "socks5h").await?,
        "https" => return Err("A WebSocket can't go through an https:// proxy yet; use its http:// address.".into()),
        other => return Err(format!("A proxy address can't start with {other}://.")),
    }
    Ok(stream)
}

async fn connect_tunnel(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    login: Option<(String, String)>,
) -> Result<(), String> {
    let authority = format!("{host}:{port}");
    let mut head = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some((user, password)) = login {
        let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        head.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    head.push_str("\r\n");
    let lost = |e: std::io::Error| format!("The proxy dropped the connection: {e}");
    stream.write_all(head.as_bytes()).await.map_err(lost)?;
    // Byte by byte, so nothing past the blank line is read off the tunnel.
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        if answer.len() >= MAX_HEAD {
            return Err("The proxy's answer to CONNECT never ended.".into());
        }
        let byte = stream.read_u8().await.map_err(lost)?;
        answer.push(byte);
    }
    let answer = String::from_utf8_lossy(&answer);
    let status = answer.lines().next().and_then(|l| l.split_once(' ')).map_or("", |(_, s)| s.trim());
    if status.starts_with("200") {
        Ok(())
    } else if status.starts_with("407") {
        Err("The proxy wants a login (407). Put user:password@ before its host in the proxy address.".into())
    } else {
        Err(format!("The proxy wouldn't open a tunnel to {authority}: {status}."))
    }
}

async fn socks5(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    login: Option<(String, String)>,
    remote_dns: bool,
) -> Result<(), String> {
    let lost = |e: std::io::Error| format!("The SOCKS proxy dropped the connection: {e}");
    let greeting: &[u8] = if login.is_some() { &[5, 2, 0, 2] } else { &[5, 1, 0] };
    stream.write_all(greeting).await.map_err(lost)?;
    let mut choice = [0u8; 2];
    stream.read_exact(&mut choice).await.map_err(lost)?;
    if choice[0] != 5 {
        return Err("That proxy doesn't speak SOCKS5.".into());
    }
    match (choice[1], &login) {
        (0, _) => {}
        (2, Some((user, password))) => {
            if user.len() > 255 || password.len() > 255 {
                return Err("A SOCKS login can't be longer than 255 bytes.".into());
            }
            let mut auth = vec![1, user.len() as u8];
            auth.extend_from_slice(user.as_bytes());
            auth.push(password.len() as u8);
            auth.extend_from_slice(password.as_bytes());
            stream.write_all(&auth).await.map_err(lost)?;
            let mut status = [0u8; 2];
            stream.read_exact(&mut status).await.map_err(lost)?;
            if status[1] != 0 {
                return Err("The SOCKS proxy turned the login down.".into());
            }
        }
        (2, None) => return Err("The SOCKS proxy wants a login. Put user:password@ before its host.".into()),
        _ => return Err("The SOCKS proxy accepts none of the ways Reqlo can sign in.".into()),
    }

    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let address = match bare.parse::<IpAddr>() {
        Ok(ip) => Some(SocketAddr::new(ip, port)),
        Err(_) if remote_dns => None,
        Err(_) => Some(
            tokio::net::lookup_host((bare, port))
                .await
                .ok()
                .and_then(|mut found| found.next())
                .ok_or_else(|| format!("Couldn't find {bare}. socks5h:// lets the proxy look it up."))?,
        ),
    };
    let mut request = vec![5, 1, 0];
    match address {
        Some(SocketAddr::V4(a)) => {
            request.push(1);
            request.extend_from_slice(&a.ip().octets());
        }
        Some(SocketAddr::V6(a)) => {
            request.push(4);
            request.extend_from_slice(&a.ip().octets());
        }
        None => {
            if bare.len() > 255 {
                return Err("That host name is too long for SOCKS.".into());
            }
            request.push(3);
            request.push(bare.len() as u8);
            request.extend_from_slice(bare.as_bytes());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await.map_err(lost)?;

    let mut reply = [0u8; 4];
    stream.read_exact(&mut reply).await.map_err(lost)?;
    if reply[1] != 0 {
        let why = match reply[1] {
            2 => "its rules don't allow it",
            3 => "the network can't be reached",
            4 => "the host can't be reached",
            5 => "the host refused the connection",
            6 => "it timed out",
            _ => "it failed",
        };
        return Err(format!("The SOCKS proxy couldn't connect to {host}:{port}: {why}."));
    }
    // The address the proxy bound, which nothing here needs.
    let rest = match reply[3] {
        1 => 4,
        4 => 16,
        3 => stream.read_u8().await.map_err(lost)? as usize,
        _ => return Err("The SOCKS proxy sent an answer Reqlo can't read.".into()),
    };
    let mut skip = vec![0u8; rest + 2];
    stream.read_exact(&mut skip).await.map_err(lost)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bypass_list_matches_names_addresses_and_ranges() {
        let list = "localhost, .internal, example.com:8080, 10.0.0.0/8, ::1, [fe80::1]";
        for host in ["localhost", "api.internal", "example.com", "a.example.com", "10.2.3.4", "[::1]", "fe80::1"] {
            assert!(bypassed(list, host), "{host}");
        }
        for host in ["internal.org", "notexample.com", "11.0.0.1", "127.0.0.1", "[::2]"] {
            assert!(!bypassed(list, host), "{host}");
        }
        assert!(bypassed("*", "anything"));
        assert!(!bypassed("", "localhost"));
        assert!(bypassed("192.168.1.0/24", "192.168.1.200"));
        assert!(!bypassed("192.168.1.0/24", "192.168.2.1"));
    }

    #[test]
    fn a_manual_proxy_routes_all_but_the_bypassed() {
        let manual =
            ProxySettings { mode: ProxyMode::Manual, url: "socks5h://p:1080".into(), bypass: "localhost".into() };
        assert_eq!(proxy_for(&manual, "wss", "api.example.com").unwrap().unwrap().as_str(), "socks5h://p:1080");
        assert_eq!(proxy_for(&manual, "ws", "localhost").unwrap(), None);
        let off = ProxySettings { mode: ProxyMode::Off, ..manual };
        assert_eq!(proxy_for(&off, "ws", "api.example.com").unwrap(), None);
    }
}
