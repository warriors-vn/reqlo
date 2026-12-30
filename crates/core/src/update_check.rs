//! Whether a newer Reqlo is out, from the GitHub releases API's answer for
//! the latest release.

/// A release newer than the one running.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
}

/// `1.2.3` from `v1.2.3`; a pre-release or build suffix sorts as the plain
/// version before it, so `2.1.0-beta` isn't offered over `2.1.0`.
fn parts(version: &str) -> Option<(Vec<u64>, bool)> {
    let v = version.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match v.split_once(['-', '+']) {
        Some((core, _)) => (core, true),
        None => (v, false),
    };
    let nums = core.split('.').map(|p| p.parse().ok()).collect::<Option<Vec<u64>>>()?;
    (!nums.is_empty()).then_some((nums, pre))
}

/// Whether `latest` is a newer version than `current`.
pub fn newer(current: &str, latest: &str) -> bool {
    let (Some((mut a, a_pre)), Some((mut b, b_pre))) = (parts(current), parts(latest)) else { return false };
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    b > a || (b == a && a_pre && !b_pre)
}

/// The release in `body` (GitHub's `releases/latest` JSON), if it's newer
/// than `current` and not a draft or pre-release.
pub fn check(current: &str, body: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    if v.get("draft").and_then(|d| d.as_bool()) == Some(true)
        || v.get("prerelease").and_then(|d| d.as_bool()) == Some(true)
    {
        return None;
    }
    let tag = v.get("tag_name")?.as_str()?;
    if !newer(current, tag) {
        return None;
    }
    let url = v.get("html_url").and_then(|u| u.as_str()).unwrap_or_default().to_owned();
    Some(Release { version: tag.trim_start_matches(['v', 'V']).to_owned(), url })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(newer("2.0.0", "v2.0.1"));
        assert!(newer("2.0.0", "2.1"));
        assert!(newer("2.1.0-beta", "2.1.0"));
        assert!(!newer("2.0.0", "v2.0.0"));
        assert!(!newer("2.0.0", "2.0.0-rc1"));
        assert!(!newer("2.10.0", "2.9.9"));
        assert!(!newer("2.0.0", "nightly"));
    }

    #[test]
    fn reads_the_latest_release() {
        let body =
            r#"{"tag_name":"v2.3.0","html_url":"https://example.test/r/2.3.0","draft":false,"prerelease":false}"#;
        assert_eq!(
            check("2.0.0", body),
            Some(Release { version: "2.3.0".into(), url: "https://example.test/r/2.3.0".into() })
        );
        assert_eq!(check("2.3.0", body), None);
        assert_eq!(check("2.0.0", &body.replace(r#""prerelease":false"#, r#""prerelease":true"#)), None);
        assert_eq!(check("2.0.0", "not json"), None);
    }
}
