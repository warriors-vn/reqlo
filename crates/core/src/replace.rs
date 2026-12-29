//! Find and replace across requests: literal text, matched as typed, in the
//! URL, query params, headers, body and auth of each request.

use crate::model::ApiRequest;

/// Every piece of text in a request that find and replace looks in.
fn texts(r: &mut ApiRequest) -> Vec<&mut String> {
    let mut out: Vec<&mut String> = vec![&mut r.url];
    for kv in r.query_params.iter_mut().chain(r.headers.iter_mut()) {
        out.push(&mut kv.key);
        out.push(&mut kv.value);
    }
    let d = &mut r.body_drafts;
    out.extend([&mut d.json, &mut d.raw, &mut d.xml, &mut d.graphql.query, &mut d.graphql.variables]);
    for kv in d.url_encoded.iter_mut() {
        out.push(&mut kv.key);
        out.push(&mut kv.value);
    }
    for row in d.form_data.iter_mut() {
        out.push(&mut row.key);
        out.push(&mut row.value);
    }
    out.push(&mut r.body);
    let a = &mut r.auth;
    out.extend([&mut a.username, &mut a.password, &mut a.token, &mut a.key, &mut a.value].into_iter().flatten());
    out
}

/// How many times `find` shows up in `request`.
pub fn count(request: &ApiRequest, find: &str) -> usize {
    if find.is_empty() {
        return 0;
    }
    let mut copy = request.clone();
    texts(&mut copy).iter().map(|t| t.matches(find).count()).sum()
}

/// Replaces every `find` in `request` with `with`; returns how many.
pub fn apply(request: &mut ApiRequest, find: &str, with: &str) -> usize {
    if find.is_empty() {
        return 0;
    }
    let mut n = 0;
    for text in texts(request) {
        let found = text.matches(find).count();
        if found > 0 {
            *text = text.replace(find, with);
            n += found;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Auth, Kv};

    #[test]
    fn replaces_everywhere_it_looks() {
        let mut r = ApiRequest {
            url: "https://old.shop/items?host=old.shop".into(),
            query_params: vec![Kv::new("host", "old.shop")],
            headers: vec![Kv::new("Origin", "https://old.shop")],
            auth: Auth { token: Some("old.shop-token".into()), ..Auth::default() },
            ..ApiRequest::default()
        };
        r.body_drafts.json = r#"{"site": "old.shop", "mirror": "old.shop"}"#.into();
        r.pre_request_script.source = "old.shop".into();
        assert_eq!(count(&r, "old.shop"), 7);
        assert_eq!(count(&r, "OLD.shop"), 0);
        assert_eq!(count(&r, ""), 0);
        assert_eq!(apply(&mut r, "old.shop", "{{host}}"), 7);
        assert_eq!(r.url, "https://{{host}}/items?host={{host}}");
        assert_eq!(r.query_params[0].value, "{{host}}");
        assert_eq!(r.headers[0].value, "https://{{host}}");
        assert_eq!(r.auth.token.as_deref(), Some("{{host}}-token"));
        assert_eq!(r.body_drafts.json, r#"{"site": "{{host}}", "mirror": "{{host}}"}"#);
        // Scripts are code, left alone.
        assert_eq!(r.pre_request_script.source, "old.shop");
        assert_eq!(count(&r, "old.shop"), 0);
    }
}
