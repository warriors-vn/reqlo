use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// What the test server saw: the raw request head and its body.
#[derive(Debug, Clone, Default)]
struct Seen {
    head: String,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Vec<String> {
        let prefix = format!("{}:", name.to_lowercase());
        self.head
            .lines()
            .filter(|l| l.to_lowercase().starts_with(&prefix))
            .map(|l| l[prefix.len()..].trim().to_owned())
            .collect()
    }
}

/// A one-file HTTP/1.1 server: every connection gets `respond(request)`
/// written back verbatim. Returns its base URL and everything it saw.
async fn serve(
    respond: impl Fn(&Seen, u16) -> Vec<Vec<u8>> + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let respond = Arc::new(respond);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else { return };
            let log = log.clone();
            let respond = respond.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let split = loop {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..split]).into_owned();
                let length = head
                    .lines()
                    .find_map(|l| {
                        let l = l.to_lowercase();
                        l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while buf.len() < split + length {
                    let n = socket.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let request = Seen { head, body: buf[split..].to_vec() };
                log.lock().unwrap().push(request.clone());
                for part in respond(&request, port) {
                    if socket.write_all(&part).await.is_err() {
                        return;
                    }
                    let _ = socket.flush().await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let _ = socket.shutdown().await;
            });
        }
    });
    (format!("http://127.0.0.1:{port}"), seen)
}

fn reply(status: &str, headers: &[(&str, &str)], body: &str) -> Vec<Vec<u8>> {
    let mut out = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n", body.len());
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    vec![out.into_bytes()]
}

fn request(url: &str) -> OutgoingRequest {
    OutgoingRequest {
        url: url.to_owned(),
        method: "GET".to_owned(),
        headers: vec![],
        body: None,
        follow_redirects: true,
        verify_tls: true,
        digest: None,
        http_version: HttpVersion::Auto,
    }
}

/// Sends and collects the head and the whole body.
async fn run(req: OutgoingRequest) -> Result<(ResponseHead, Vec<u8>, usize), SendError> {
    let client = HttpClient::new("reqlo-test").unwrap();
    let mut head = None;
    let mut body = Vec::new();
    let mut chunks = 0;
    client
        .send(
            req,
            |h| head = Some(h),
            |c| {
                chunks += 1;
                body.extend_from_slice(&c);
            },
        )
        .await?;
    Ok((head.expect("head"), body, chunks))
}

#[tokio::test]
async fn sends_method_headers_and_body_as_written() {
    let (base, seen) =
        serve(|_, _| reply("201 Created", &[("set-cookie", "a=1"), ("set-cookie", "b=2"), ("x-id", "7")], "done"))
            .await;
    let mut req = request(&format!("{base}/items?q=1"));
    req.method = "POST".into();
    req.headers = vec![
        ("Content-Type".into(), "application/json".into()),
        // The two a browser would never let through.
        ("Cookie".into(), "session=abc".into()),
        ("Origin".into(), "https://example.test".into()),
        ("X-Dup".into(), "one".into()),
        ("X-Dup".into(), "two".into()),
    ];
    req.body = Some(br#"{"name":"x"}"#.to_vec());

    let (head, body, _) = run(req).await.unwrap();
    assert_eq!(head.status, 201);
    assert_eq!(head.status_text, "Created");
    assert_eq!(body, b"done");
    let cookies: Vec<_> = head.headers.iter().filter(|(n, _)| n == "set-cookie").map(|(_, v)| v.as_str()).collect();
    assert_eq!(cookies, ["a=1", "b=2"]);

    let seen = seen.lock().unwrap()[0].clone();
    assert!(seen.head.starts_with("POST /items?q=1 HTTP/1.1"), "{}", seen.head);
    assert_eq!(seen.body, br#"{"name":"x"}"#);
    assert_eq!(seen.header("cookie"), ["session=abc"]);
    assert_eq!(seen.header("origin"), ["https://example.test"]);
    assert_eq!(seen.header("x-dup"), ["one", "two"]);
    assert_eq!(seen.header("user-agent"), ["reqlo-test"]);
    assert_eq!(seen.header("accept"), ["*/*"]);
}

#[tokio::test]
async fn request_headers_override_the_defaults() {
    let (base, seen) = serve(|_, _| reply("200 OK", &[], "")).await;
    let mut req = request(&base);
    req.headers = vec![("User-Agent".into(), "mine".into()), ("Accept".into(), "text/csv".into())];
    run(req).await.unwrap();
    let seen = seen.lock().unwrap()[0].clone();
    assert_eq!(seen.header("user-agent"), ["mine"]);
    assert_eq!(seen.header("accept"), ["text/csv"]);
}

#[tokio::test]
async fn follows_redirects_unless_told_not_to() {
    let (base, _) = serve(|seen, _| {
        if seen.head.starts_with("GET /old") {
            reply("302 Found", &[("location", "/new")], "")
        } else {
            reply("200 OK", &[], "arrived")
        }
    })
    .await;

    let (head, body, _) = run(request(&format!("{base}/old"))).await.unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(body, b"arrived");
    assert!(head.url.ends_with("/new"));

    let mut manual = request(&format!("{base}/old"));
    manual.follow_redirects = false;
    let (head, _, _) = run(manual).await.unwrap();
    assert_eq!(head.status, 302);
    assert!(head.headers.contains(&("location".into(), "/new".into())));
}

#[tokio::test]
async fn drops_credentials_when_a_redirect_changes_host() {
    // 127.0.0.1 -> localhost: same server, different host.
    let (base, seen) = serve(|seen, port| {
        if seen.head.starts_with("GET /start") {
            reply("307 Temporary Redirect", &[("location", &format!("http://localhost:{port}/end"))], "")
        } else {
            reply("200 OK", &[], "")
        }
    })
    .await;
    let mut req = request(&format!("{base}/start"));
    req.headers = vec![("Authorization".into(), "Bearer secret".into())];
    run(req).await.unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0].header("authorization"), ["Bearer secret"]);
    assert!(seen[1].header("authorization").is_empty());
}

#[tokio::test]
async fn gives_up_on_a_redirect_loop() {
    let (base, _) = serve(|_, _| reply("302 Found", &[("location", "/again")], "")).await;
    let err = run(request(&base)).await.unwrap_err();
    assert!(matches!(err, SendError::TooManyRedirects), "{err}");
}

#[tokio::test]
async fn streams_the_body_as_it_arrives() {
    let (base, _) = serve(|_, _| {
        vec![
            b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n".to_vec(),
            b"6\r\ndata 1\r\n".to_vec(),
            b"6\r\ndata 2\r\n".to_vec(),
            b"0\r\n\r\n".to_vec(),
        ]
    })
    .await;
    let (_, body, chunks) = run(request(&base)).await.unwrap();
    assert_eq!(body, b"data 1data 2");
    assert!(chunks >= 2, "expected the body in pieces, got {chunks}");
}

#[tokio::test]
async fn explains_a_refused_connection() {
    // Bind then drop to get a port nothing is listening on.
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let err = run(request(&format!("http://127.0.0.1:{port}/"))).await.unwrap_err();
    let text = err.to_string();
    assert!(text.starts_with(&format!("Couldn't connect to 127.0.0.1:{port}")), "{text}");
    assert!(text.contains("ECONNREFUSED"), "{text}");
}

#[tokio::test]
async fn refuses_what_it_cannot_send() {
    assert!(matches!(run(request("not a url")).await.unwrap_err(), SendError::InvalidUrl(_)));
    assert!(matches!(
        run(request("file:///etc/passwd")).await.unwrap_err(),
        SendError::UnsupportedScheme(s) if s == "file"
    ));
    let mut bad_method = request("http://127.0.0.1:9/");
    bad_method.method = "GE T".into();
    assert!(matches!(run(bad_method).await.unwrap_err(), SendError::InvalidMethod(_)));
    let mut bad_header = request("http://127.0.0.1:9/");
    bad_header.headers = vec![("Bad Name".into(), "x".into())];
    assert!(matches!(run(bad_header).await.unwrap_err(), SendError::InvalidHeader(_)));
}

/// An HTTPS server with a self-signed certificate for `localhost`, answering
/// every request with 200 "secure".
async fn serve_self_signed() -> String {
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(certified.signing_key.serialize_der().into());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certified.cert.der().clone()], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else { return };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                // A refused handshake is the point of one of the tests.
                let Ok(mut tls) = acceptor.accept(socket).await else { return };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let _ = tls.write_all(&reply("200 OK", &[], "secure")[0]).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    format!("https://localhost:{port}/")
}

#[tokio::test]
async fn a_self_signed_certificate_is_refused_unless_the_check_is_off() {
    let url = serve_self_signed().await;
    let err = run(request(&url)).await.unwrap_err();
    let text = err.to_string();
    assert!(matches!(err, SendError::Connect { .. }), "{text}");
    assert!(text.contains("turn off the certificate check"), "{text}");

    let (head, body, _) = run(OutgoingRequest { verify_tls: false, ..request(&url) }).await.unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(body, b"secure");
}

/// Remembers every Set-Cookie it is given and sends back `name=value` for
/// each, whatever the URL.
#[derive(Default)]
struct TestJar(Mutex<Vec<String>>);

impl CookieStore for TestJar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &CookieHeader>, _: &Url) {
        let mut kept = self.0.lock().unwrap();
        for h in headers {
            kept.push(h.to_str().unwrap().split(';').next().unwrap().to_owned());
        }
    }

    fn cookies(&self, _: &Url) -> Option<CookieHeader> {
        let kept = self.0.lock().unwrap();
        (!kept.is_empty()).then(|| CookieHeader::from_str(&kept.join("; ")).unwrap())
    }
}

#[tokio::test]
async fn cookies_set_on_a_redirect_come_back_and_a_written_cookie_header_wins() {
    let (base, seen) = serve(|req, port| {
        if req.head.starts_with("GET /login") {
            let location = format!("http://127.0.0.1:{port}/home");
            reply("302 Found", &[("set-cookie", "session=abc; Path=/"), ("location", &location)], "")
        } else {
            reply("200 OK", &[], "home")
        }
    })
    .await;
    let jar = Arc::new(TestJar::default());
    let client = HttpClient::with_cookies("reqlo-test", Some(jar.clone())).unwrap();
    let send = |req| client.send(req, |_| {}, |_| {});
    send(request(&format!("{base}/login"))).await.unwrap();
    send(request(&format!("{base}/other"))).await.unwrap();
    let mut own = request(&format!("{base}/mine"));
    own.headers.push(("Cookie".into(), "mine=1".into()));
    send(own).await.unwrap();

    let seen = seen.lock().unwrap();
    let cookies: Vec<Vec<String>> = seen.iter().map(|s| s.header("cookie")).collect();
    assert_eq!(
        cookies,
        [vec![], vec!["session=abc".to_owned()], vec!["session=abc".to_owned()], vec!["mine=1".to_owned()]]
    );
    assert_eq!(*jar.0.lock().unwrap(), ["session=abc"]);
}

#[tokio::test]
async fn a_manual_proxy_carries_the_request_except_for_the_bypassed_hosts() {
    let (proxy, through) = serve(|_, _| reply("200 OK", &[], "via proxy")).await;
    let (direct, _) = serve(|_, _| reply("200 OK", &[], "direct")).await;
    let settings = |bypass: &str| ProxySettings { mode: ProxyMode::Manual, url: proxy.clone(), bypass: bypass.into() };
    let body = |client: HttpClient, url: String| async move {
        let mut body = Vec::new();
        client.send(request(&url), |_| {}, |c| body.extend_from_slice(&c)).await.unwrap();
        String::from_utf8(body).unwrap()
    };

    let client = HttpClient::configured("reqlo-test", None, settings(""), vec![]).unwrap();
    assert_eq!(body(client.clone(), "http://api.example.invalid/users?page=2".into()).await, "via proxy");
    assert_eq!(body(client, format!("{direct}/local")).await, "via proxy");
    let heads: Vec<String> =
        through.lock().unwrap().iter().map(|s| s.head.lines().next().unwrap().to_owned()).collect();
    assert_eq!(heads[0], "GET http://api.example.invalid/users?page=2 HTTP/1.1");
    assert!(heads[1].starts_with("GET http://127.0.0.1:"), "{}", heads[1]);

    let client = HttpClient::configured("reqlo-test", None, settings(DEFAULT_BYPASS), vec![]).unwrap();
    assert_eq!(body(client, format!("{direct}/local")).await, "direct");
    let client =
        HttpClient::configured("reqlo-test", None, ProxySettings { mode: ProxyMode::Off, ..settings("") }, vec![])
            .unwrap();
    assert_eq!(body(client, format!("{direct}/local")).await, "direct");
}

#[test]
fn a_proxy_address_is_checked() {
    let manual = |url: &str| ProxySettings { mode: ProxyMode::Manual, url: url.into(), bypass: String::new() };
    assert!(manual("http://proxy.example.com:8080").check().is_ok());
    assert!(manual("socks5h://user:pw@10.0.0.1:1080").check().is_ok());
    assert!(manual("").check().unwrap_err().contains("Enter"));
    assert!(manual("proxy:8080").check().unwrap_err().contains("starts with"));
    assert!(manual("ftp://proxy").check().unwrap_err().contains("ftp"));
    assert!(ProxySettings { mode: ProxyMode::System, ..manual("") }.check().is_ok());
    assert!(HttpClient::configured("t", None, manual("nope"), vec![]).is_err());
}

/// A CA, a client certificate it signed (in PEM files under `dir`), and an
/// HTTPS server for `localhost` that only answers a client showing one.
async fn serve_mutual_tls(dir: &std::path::Path) -> (String, ClientCert) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair};
    let mut ca_params = CertificateParams::new(vec![]).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(ca_params, KeyPair::generate().unwrap()).unwrap();
    let mut client_params = CertificateParams::new(vec!["reqlo-client".to_owned()]).unwrap();
    client_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let client_key = KeyPair::generate().unwrap();
    let client_cert = client_params.signed_by(&client_key, &ca).unwrap();
    std::fs::write(dir.join("client.pem"), client_cert.pem()).unwrap();
    std::fs::write(dir.join("client.key"), client_key.serialize_pem()).unwrap();

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    let verifier =
        rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build().unwrap();
    let server = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(server.signing_key.serialize_der().into());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![server.cert.der().clone()], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else { return };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(socket).await else { return };
                let mut buf = [0u8; 4096];
                let _ = tls.read(&mut buf).await;
                let _ = tls.write_all(&reply("200 OK", &[], "hello, client")[0]).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    let cert = ClientCert {
        host: format!("localhost:{port}"),
        cert: dir.join("client.pem").display().to_string(),
        key: dir.join("client.key").display().to_string(),
    };
    (format!("https://localhost:{port}/"), cert)
}

#[tokio::test]
async fn a_client_certificate_goes_to_the_hosts_it_is_for() {
    let dir = std::env::temp_dir().join(format!("reqlo-mtls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (url, cert) = serve_mutual_tls(&dir).await;
    let send = |certs: Vec<ClientCert>| {
        let req = OutgoingRequest { verify_tls: false, ..request(&url) };
        async move {
            let client = HttpClient::configured("reqlo-test", None, ProxySettings::default(), certs).unwrap();
            let mut body = Vec::new();
            client.send(req, |_| {}, |c| body.extend_from_slice(&c)).await.map(|_| String::from_utf8(body).unwrap())
        }
    };

    assert_eq!(send(vec![cert.clone()]).await.unwrap(), "hello, client");
    // A new connection: looked up, connected, then the handshake.
    let client = HttpClient::configured("reqlo-test", None, ProxySettings::default(), vec![cert.clone()]).unwrap();
    let timing = client.send(OutgoingRequest { verify_tls: false, ..request(&url) }, |_| {}, |_| {}).await.unwrap();
    assert!(!timing.reused, "{timing:?}");
    assert!(timing.dns.is_some() && timing.tcp.is_some() && timing.tls.is_some(), "{timing:?}");
    // In one file, and for every port.
    let both = dir.join("both.pem");
    let pem = std::fs::read_to_string(&cert.cert).unwrap() + &std::fs::read_to_string(&cert.key).unwrap();
    std::fs::write(&both, pem).unwrap();
    let one_file = ClientCert { host: "localhost".into(), cert: both.display().to_string(), key: String::new() };
    assert_eq!(send(vec![one_file]).await.unwrap(), "hello, client");

    assert!(send(vec![]).await.is_err());
    assert!(send(vec![ClientCert { host: "api.example.com".into(), ..cert.clone() }]).await.is_err());
    let missing = ClientCert { key: dir.join("nope.key").display().to_string(), ..cert };
    let err = send(vec![missing]).await.unwrap_err().to_string();
    assert!(err.contains("Couldn't read the client key"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_client_certificate_matches_by_host_and_port() {
    let cert = |host: &str| ClientCert { host: host.into(), ..ClientCert::default() };
    let url = |s: &str| Url::parse(s).unwrap();
    assert!(cert("api.example.com").matches(&url("https://API.example.com/x")));
    assert!(cert("api.example.com:443").matches(&url("https://api.example.com/x")));
    assert!(!cert("api.example.com:8443").matches(&url("https://api.example.com/x")));
    assert!(cert("*.example.com").matches(&url("https://a.b.example.com:8443/")));
    assert!(!cert("*.example.com").matches(&url("https://example.com/")));
    assert!(!cert("example.com").matches(&url("https://notexample.com/")));
    assert!(!cert("").matches(&url("https://example.com/")));
    assert!(cert("[::1]:8443").matches(&url("https://[::1]:8443/")));
    assert!(cert("::1").matches(&url("https://[::1]:8443/")));
}

/// A server that wants Digest auth: a 401 and a challenge, then a check of
/// the answer, worked out here from the cnonce the client chose.
async fn serve_digest(qop: &'static str) -> (String, Arc<Mutex<Vec<Seen>>>) {
    serve(move |seen, _| {
        let challenge =
            format!(r#"Digest realm="reqlo", nonce="abc123", opaque="xyz", algorithm=SHA-256, qop="{qop}""#);
        let Some(answer) = seen.header("authorization").into_iter().next() else {
            return reply(
                "401 Unauthorized",
                &[("www-authenticate", "Basic realm=\"other\""), ("www-authenticate", &challenge)],
                "who are you?",
            );
        };
        let param = |name: &str| {
            answer
                .trim_start_matches("Digest ")
                .split(", ")
                .find_map(|p| p.strip_prefix(&format!("{name}=")))
                .unwrap_or("")
                .trim_matches('"')
                .to_owned()
        };
        let target = seen.head.split(' ').nth(1).unwrap_or("").to_owned();
        let method = seen.head.split(' ').next().unwrap_or("").to_owned();
        let c = digest::pick(&[&challenge]).unwrap();
        let expected = digest::authorization(&c, "ann", "s3cret", &method, &target, &seen.body, &param("cnonce"));
        if param("uri") == target && answer == expected {
            reply("200 OK", &[], &format!("welcome {}", param("username")))
        } else {
            reply("401 Unauthorized", &[("www-authenticate", &challenge)], "wrong answer")
        }
    })
    .await
}

#[tokio::test]
async fn a_digest_login_answers_the_servers_challenge() {
    let (base, seen) = serve_digest("auth").await;
    let login = |user: &str, pass: &str| Some((user.to_owned(), pass.to_owned()));
    let (head, body, _) =
        run(OutgoingRequest { digest: login("ann", "s3cret"), ..request(&format!("{base}/me?x=1")) }).await.unwrap();
    assert_eq!((head.status, String::from_utf8(body).unwrap().as_str()), (200, "welcome ann"));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].header("authorization").is_empty(), "the first go carries no login");

    // A wrong password gets the server's second 401 back, not a loop.
    let (head, body, _) = run(OutgoingRequest { digest: login("ann", "nope"), ..request(&base) }).await.unwrap();
    assert_eq!((head.status, String::from_utf8(body).unwrap().as_str()), (401, "wrong answer"));
    // Without a login the 401 comes straight back.
    let (head, _, _) = run(request(&base)).await.unwrap();
    assert_eq!(head.status, 401);
}

#[tokio::test]
async fn a_digest_login_sends_the_body_again_and_hashes_it_for_auth_int() {
    let (base, seen) = serve_digest("auth-int").await;
    let req = OutgoingRequest {
        method: "POST".into(),
        body: Some(b"{\"a\":1}".to_vec()),
        digest: Some(("ann".into(), "s3cret".into())),
        ..request(&format!("{base}/items"))
    };
    let (head, _, _) = run(req).await.unwrap();
    assert_eq!(head.status, 200);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.iter().map(|s| s.body.as_slice()).collect::<Vec<_>>(), [b"{\"a\":1}".as_slice(); 2]);
    assert!(seen[1].header("authorization")[0].contains("qop=auth-int"));
}

#[tokio::test]
async fn plain_http_has_no_handshake() {
    let (base, _) = serve(|_, _| reply("200 OK", &[], "hi")).await;
    let client = HttpClient::new("reqlo-test").unwrap();
    let timing = client.send(request(&format!("{base}/a")), |_| {}, |_| {}).await.unwrap();
    // An IP address isn't looked up.
    assert_eq!((timing.dns, timing.tls), (None, None), "{timing:?}");
    assert!(timing.tcp.is_some() && !timing.reused, "{timing:?}");
}

#[tokio::test]
async fn http1_only_works_where_http2_only_cannot() {
    let url = serve_self_signed().await;
    let (head, body, _) =
        run(OutgoingRequest { verify_tls: false, http_version: HttpVersion::Http1, ..request(&url) }).await.unwrap();
    assert_eq!((head.version.as_str(), body.as_slice()), ("HTTP/1.1", b"secure".as_slice()));
    // The server speaks only HTTP/1.1, so a forced HTTP/2 can't get an answer.
    let forced = OutgoingRequest { verify_tls: false, http_version: HttpVersion::Http2, ..request(&url) };
    assert!(tokio::time::timeout(Duration::from_secs(5), run(forced)).await.map_or(true, |r| r.is_err()));
}

#[tokio::test]
async fn http2_over_plain_http_starts_with_the_preface() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let first = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 24];
        socket.read_exact(&mut buf).await.unwrap();
        buf
    });
    let req = OutgoingRequest { http_version: HttpVersion::Http2, ..request(&format!("http://127.0.0.1:{port}/")) };
    let _ = tokio::time::timeout(Duration::from_secs(2), run(req)).await;
    assert_eq!(&first.await.unwrap(), b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
}

#[tokio::test]
async fn a_throttled_client_is_slow_and_an_offline_one_fails() {
    let body = vec![b'x'; 4000];
    let answer = body.clone();
    let (base, _) = serve(move |_, _| {
        let mut out =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", answer.len()).into_bytes();
        out.extend_from_slice(&answer);
        vec![out]
    })
    .await;
    let get = || OutgoingRequest {
        url: format!("{base}/big"),
        method: "GET".into(),
        headers: vec![],
        body: None,
        follow_redirects: true,
        verify_tls: true,
        digest: None,
        http_version: HttpVersion::Auto,
    };
    // 300 ms of latency, then 4000 bytes at 10 000 a second: about 0.7 s.
    let slow = HttpClient::new("t").unwrap().throttled(Some(Throttle {
        latency_ms: 300,
        down_bytes_per_sec: 10_000,
        ..Throttle::default()
    }));
    let started = std::time::Instant::now();
    let mut got = Vec::new();
    let mut pieces = 0;
    slow.send(
        get(),
        |_| {},
        |c| {
            pieces += 1;
            got.extend_from_slice(&c)
        },
    )
    .await
    .unwrap();
    let took = started.elapsed();
    assert_eq!(got, body);
    assert!(took >= Duration::from_millis(650), "{took:?}");
    assert!(pieces >= 4, "{pieces}");

    let offline = HttpClient::new("t").unwrap().throttled(Some(Throttle { offline: true, ..Throttle::default() }));
    let e = offline.send(get(), |_| {}, |_| {}).await.unwrap_err().to_string();
    assert!(e.contains("network is off"), "{e}");
    // No throttle: as fast as it comes.
    let started = std::time::Instant::now();
    HttpClient::new("t").unwrap().throttled(Some(Throttle::default())).send(get(), |_| {}, |_| {}).await.unwrap();
    assert!(started.elapsed() < Duration::from_millis(300));
}
