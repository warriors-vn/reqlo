//! AWS Signature Version 4: signs a request, once its URL, headers and body
//! are final, with an access key, for one region and service.

use hmac::{Hmac, KeyInit as _, Mac as _};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use sha2::{Digest as _, Sha256};

use crate::model::AwsSigV4;
use crate::resolve::set_header;

/// What AWS leaves unencoded: letters, digits and `-_.~`.
const UNRESERVED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn encode(text: &str) -> String {
    utf8_percent_encode(text, UNRESERVED).to_string()
}

/// `20150830T123600Z` for a time in milliseconds since the epoch, in UTC.
pub fn amz_date(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// Adds `X-Amz-Date`, `X-Amz-Security-Token` (for a session), for S3
/// `X-Amz-Content-Sha256`, and the `Authorization` header that signs them
/// with the host. `Err` when the URL can't be signed.
pub fn sign(
    aws: &AwsSigV4,
    method: &str,
    url: &str,
    headers: &mut Vec<(String, String)>,
    body: &[u8],
    now_ms: i64,
) -> Result<(), String> {
    let url = url::Url::parse(url).map_err(|_| "AWS Signature needs a full URL.".to_owned())?;
    let host = match (url.host_str(), url.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_owned(),
        _ => return Err("AWS Signature needs a URL with a host.".into()),
    };
    if aws.access_key.trim().is_empty() || aws.secret_key.is_empty() {
        return Err("AWS Signature needs an access key and a secret key.".into());
    }
    let region = if aws.region.trim().is_empty() { "us-east-1" } else { aws.region.trim() };
    let service = aws.service.trim();
    if service.is_empty() {
        return Err("AWS Signature needs the service, e.g. s3 or execute-api.".into());
    }

    let date_time = amz_date(now_ms);
    let date = &date_time[..8];
    let payload = sha256_hex(body);
    let s3 = service == "s3";

    set_header(headers, "X-Amz-Date", date_time.clone());
    if s3 {
        set_header(headers, "X-Amz-Content-Sha256", payload.clone());
    }
    let token = aws.session_token.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if let Some(token) = token {
        set_header(headers, "X-Amz-Security-Token", token.to_owned());
    }

    // Each segment decoded, then encoded the AWS way; twice for every
    // service but S3.
    let path = if url.path().is_empty() { "/" } else { url.path() };
    let segments: Vec<String> = path
        .split('/')
        .map(|s| {
            let once = encode(&percent_decode_str(s).decode_utf8_lossy());
            if s3 { once } else { encode(&once) }
        })
        .collect();
    let canonical_uri = segments.join("/");

    let mut query: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (encode(&k), encode(&v))).collect();
    query.sort();
    let canonical_query = query.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");

    let mut signed: Vec<(String, String)> = vec![("host".into(), host)];
    for (k, v) in headers.iter() {
        let name = k.to_ascii_lowercase();
        if name.starts_with("x-amz-") {
            signed.push((name, v.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    }
    signed.sort();
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_names = signed.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");

    let canonical = format!(
        "{}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_names}\n{payload}",
        method.to_ascii_uppercase()
    );
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{date_time}\n{scope}\n{}", sha256_hex(canonical.as_bytes()));

    let key = ["aws4_request"]
        .iter()
        .fold(hmac(&hmac(&hmac(format!("AWS4{}", aws.secret_key).as_bytes(), date), region), service), |k, part| {
            hmac(&k, part)
        });
    let signature = hex(&hmac(&key, &to_sign));
    set_header(
        headers,
        "Authorization",
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_names}, Signature={signature}",
            aws.access_key.trim()
        ),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys and time AWS's own SigV4 test suite uses.
    fn example() -> AwsSigV4 {
        AwsSigV4 {
            access_key: "AKIDEXAMPLE".into(),
            secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            region: "us-east-1".into(),
            service: "service".into(),
            session_token: None,
        }
    }
    const AT: i64 = 1_440_938_160_000; // 2015-08-30T12:36:00Z

    fn signature(headers: &[(String, String)]) -> &str {
        let auth = &headers.iter().find(|(k, _)| k == "Authorization").unwrap().1;
        auth.rsplit("Signature=").next().unwrap()
    }

    #[test]
    fn the_time_is_written_in_utc() {
        assert_eq!(amz_date(AT), "20150830T123600Z");
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(951_782_400_000), "20000229T000000Z");
    }

    #[test]
    fn get_vanilla_from_the_aws_test_suite() {
        let mut headers = vec![];
        sign(&example(), "GET", "https://example.amazonaws.com/", &mut headers, b"", AT).unwrap();
        assert_eq!(signature(&headers), "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31");
        let auth = &headers.iter().find(|(k, _)| k == "Authorization").unwrap().1;
        assert!(
            auth.starts_with(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, "
            ),
            "{auth}"
        );
        assert!(headers.contains(&("X-Amz-Date".into(), "20150830T123600Z".into())));
    }

    #[test]
    fn the_query_is_sorted_before_signing() {
        let mut headers = vec![];
        let url = "https://example.amazonaws.com/?Param2=value2&Param1=value1";
        sign(&example(), "GET", url, &mut headers, b"", AT).unwrap();
        assert_eq!(signature(&headers), "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500");
    }

    #[test]
    fn s3_and_a_session_sign_their_own_headers() {
        let aws = AwsSigV4 { service: "s3".into(), session_token: Some("tok".into()), ..example() };
        let mut headers = vec![("Content-Type".into(), "text/plain".into())];
        sign(&aws, "PUT", "https://bucket.s3.amazonaws.com/a b.txt", &mut headers, b"hi", AT).unwrap();
        let get = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(
            get("X-Amz-Content-Sha256"),
            Some("8f434346648f6b96df89dda901c5176b10a6d83961dd3c1ac88b59b2dc327aa4")
        );
        assert_eq!(get("X-Amz-Security-Token"), Some("tok"));
        assert!(
            get("Authorization")
                .unwrap()
                .contains("SignedHeaders=host;x-amz-content-sha256;x-amz-date;x-amz-security-token,")
        );
    }

    #[test]
    fn what_cant_be_signed_says_why() {
        let mut headers = vec![];
        let no_key = AwsSigV4 { access_key: String::new(), ..example() };
        assert!(sign(&no_key, "GET", "https://x.io/", &mut headers, b"", AT).unwrap_err().contains("access key"));
        let no_service = AwsSigV4 { service: " ".into(), ..example() };
        assert!(sign(&no_service, "GET", "https://x.io/", &mut headers, b"", AT).unwrap_err().contains("service"));
        assert!(sign(&example(), "GET", "not a url", &mut headers, b"", AT).is_err());
        assert!(headers.is_empty());
    }
}
