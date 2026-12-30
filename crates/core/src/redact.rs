//! What an export leaves out: secrets typed into fields. A value written as `{{token}}` is only a pointer to a
//! variable, and stays; the variable itself is blanked if it is secret.
//! Usernames, key names, client ids and URLs are configuration, and stay.

use crate::export::{CollectionExport, WorkspaceExport};
use crate::model::{ApiRequest, Auth, HistoryEntry, Kv, RequestDefaults};

/// Request headers whose value is a credential in itself.
const CREDENTIAL_HEADERS: [&str; 5] = ["authorization", "proxy-authorization", "cookie", "x-api-key", "x-auth-token"];

/// Blanks secrets and counts what it blanked, so the export can say so.
#[derive(Debug, Default)]
pub struct Redactor {
    pub left_out: usize,
}

fn is_literal(value: &str) -> bool {
    !value.is_empty() && !value.contains("{{")
}

impl Redactor {
    fn blank(&mut self, value: &mut String) {
        if is_literal(value) {
            value.clear();
            self.left_out += 1;
        }
    }

    fn blank_opt(&mut self, value: &mut Option<String>) {
        if let Some(v) = value {
            self.blank(v);
        }
    }

    /// Passwords, tokens, API key values and OAuth client secrets; the
    /// cached OAuth token, a live session, goes outright.
    pub fn auth(&mut self, auth: &mut Auth) {
        self.blank_opt(&mut auth.password);
        self.blank_opt(&mut auth.token);
        self.blank_opt(&mut auth.value);
        if let Some(aws) = &mut auth.aws {
            self.blank(&mut aws.secret_key);
            self.blank_opt(&mut aws.session_token);
        }
        if let Some(jwt) = &mut auth.jwt {
            self.blank(&mut jwt.secret);
        }
        if let Some(o) = &mut auth.oauth2 {
            self.blank_opt(&mut o.client_secret);
            if o.cached_token.take().is_some() {
                self.left_out += 1;
            }
        }
    }

    pub fn headers(&mut self, headers: &mut [Kv]) {
        for h in headers {
            if CREDENTIAL_HEADERS.contains(&h.key.trim().to_ascii_lowercase().as_str()) {
                self.blank(&mut h.value);
            }
        }
    }

    pub fn variables(&mut self, vars: &mut [Kv]) {
        for v in vars.iter_mut().filter(|v| v.is_secret() && !v.value.is_empty()) {
            v.value.clear();
            self.left_out += 1;
        }
    }

    pub fn defaults(&mut self, d: &mut RequestDefaults) {
        self.auth(&mut d.auth);
        self.headers(&mut d.headers);
        self.variables(&mut d.variables);
    }

    pub fn request(&mut self, r: &mut ApiRequest) {
        self.auth(&mut r.auth);
        self.headers(&mut r.headers);
    }

    /// The snapshot's credentials, and the response's Set-Cookie, which is
    /// a session the same way a Cookie header is.
    pub fn history(&mut self, h: &mut HistoryEntry) {
        self.auth(&mut h.snapshot.auth);
        self.headers(&mut h.snapshot.headers);
        for (name, value) in h.response_headers.iter_mut() {
            if name.eq_ignore_ascii_case("set-cookie") {
                self.blank(value);
            }
        }
    }

    pub fn collection_export(&mut self, e: &mut CollectionExport) {
        // A path on this machine, of no use elsewhere.
        e.collection.spec_source = None;
        e.collection.git_sync = None;
        self.defaults(&mut e.collection.defaults);
        e.folders.iter_mut().for_each(|f| self.defaults(&mut f.defaults));
        e.requests.iter_mut().for_each(|r| self.request(r));
    }

    pub fn workspace_export(&mut self, e: &mut WorkspaceExport) {
        self.variables(&mut e.workspace.globals);
        e.collections.iter_mut().for_each(|c| {
            c.spec_source = None;
            c.git_sync = None;
            self.defaults(&mut c.defaults)
        });
        e.folders.iter_mut().for_each(|f| self.defaults(&mut f.defaults));
        e.requests.iter_mut().for_each(|r| self.request(r));
        e.environments.iter_mut().for_each(|env| self.variables(&mut env.variables));
        e.history.iter_mut().for_each(|h| self.history(h));
    }
}

/// "Left out 3 secrets…", or nothing when nothing was.
pub fn summary(left_out: usize) -> Option<String> {
    (left_out > 0).then(|| {
        format!(
            "Left out {left_out} secret{} (passwords, tokens and secret variables); {{{{variables}}}} stay as written.",
            if left_out == 1 { "" } else { "s" }
        )
    })
}

/// Puts back what an export blanked, from the copy already here: reading
/// an exported folder back must not wipe the passwords and tokens it left
/// out. Only empty fields are filled, so a value changed in the files wins.
pub mod restore {
    use super::CREDENTIAL_HEADERS;
    use crate::model::{ApiRequest, Auth, Kv, RequestDefaults};

    fn fill(incoming: &mut String, existing: &str) {
        if incoming.is_empty() {
            existing.clone_into(incoming);
        }
    }

    fn fill_opt(incoming: &mut Option<String>, existing: &Option<String>) {
        if incoming.as_deref().unwrap_or("").is_empty() && existing.as_deref().is_some_and(|e| !e.is_empty()) {
            incoming.clone_from(existing);
        }
    }

    pub fn auth(incoming: &mut Auth, existing: &Auth) {
        if incoming.kind != existing.kind {
            return;
        }
        fill_opt(&mut incoming.password, &existing.password);
        fill_opt(&mut incoming.token, &existing.token);
        fill_opt(&mut incoming.value, &existing.value);
        if let (Some(a), Some(b)) = (&mut incoming.aws, &existing.aws) {
            fill(&mut a.secret_key, &b.secret_key);
            fill_opt(&mut a.session_token, &b.session_token);
        }
        if let (Some(a), Some(b)) = (&mut incoming.jwt, &existing.jwt) {
            fill(&mut a.secret, &b.secret);
        }
        if let (Some(a), Some(b)) = (&mut incoming.oauth2, &existing.oauth2) {
            fill_opt(&mut a.client_secret, &b.client_secret);
            if a.cached_token.is_none() {
                a.cached_token.clone_from(&b.cached_token);
            }
        }
    }

    pub fn headers(incoming: &mut [Kv], existing: &[Kv]) {
        for h in incoming.iter_mut().filter(|h| h.value.is_empty()) {
            let key = h.key.trim().to_ascii_lowercase();
            if !CREDENTIAL_HEADERS.contains(&key.as_str()) {
                continue;
            }
            if let Some(old) = existing.iter().find(|o| o.key.trim().eq_ignore_ascii_case(&key) && !o.value.is_empty())
            {
                h.value.clone_from(&old.value);
            }
        }
    }

    pub fn variables(incoming: &mut [Kv], existing: &[Kv]) {
        for v in incoming.iter_mut().filter(|v| v.is_secret() && v.value.is_empty()) {
            if let Some(old) = existing.iter().find(|o| o.key == v.key && !o.value.is_empty()) {
                v.value.clone_from(&old.value);
            }
        }
    }

    pub fn defaults(incoming: &mut RequestDefaults, existing: &RequestDefaults) {
        auth(&mut incoming.auth, &existing.auth);
        headers(&mut incoming.headers, &existing.headers);
        variables(&mut incoming.variables, &existing.variables);
    }

    pub fn request(incoming: &mut ApiRequest, existing: &ApiRequest) {
        auth(&mut incoming.auth, &existing.auth);
        headers(&mut incoming.headers, &existing.headers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AuthType, Environment, OAuth2CachedToken, OAuth2Config, Workspace};

    #[test]
    fn blanks_a_jwt_secret_and_puts_it_back() {
        let jwt = |secret: &str| Auth {
            jwt: Some(crate::model::JwtAuth { secret: secret.into(), payload: "{}".into(), ..Default::default() }),
            ..Auth::of(AuthType::Jwt)
        };
        let mut auth = jwt("-----BEGIN PRIVATE KEY-----");
        let mut r = Redactor::default();
        r.auth(&mut auth);
        assert_eq!((auth.jwt.as_ref().unwrap().secret.as_str(), r.left_out), ("", 1));
        restore::auth(&mut auth, &jwt("kept"));
        assert_eq!(auth.jwt.unwrap().secret, "kept");
        let mut pointer = jwt("{{jwtKey}}");
        Redactor::default().auth(&mut pointer);
        assert_eq!(pointer.jwt.unwrap().secret, "{{jwtKey}}");
    }

    #[test]
    fn blanks_literal_secrets_and_keeps_pointers() {
        let mut secret = Kv::new("password", "hunter2");
        secret.secret = Some(true);
        let mut request = ApiRequest {
            auth: Auth {
                username: Some("ann".into()),
                token: Some("abc".into()),
                oauth2: Some(OAuth2Config {
                    client_id: "id".into(),
                    client_secret: Some("{{clientSecret}}".into()),
                    cached_token: Some(OAuth2CachedToken::default()),
                    ..OAuth2Config::default()
                }),
                ..Auth::of(AuthType::Bearer)
            },
            headers: vec![Kv::new("Authorization", "Bearer x"), Kv::new("Cookie", "{{c}}"), Kv::new("Accept", "*/*")],
            ..ApiRequest::default()
        };
        let mut r = Redactor::default();
        r.request(&mut request);
        assert_eq!(request.auth.username.as_deref(), Some("ann"));
        assert_eq!(request.auth.token.as_deref(), Some(""));
        let o = request.auth.oauth2.as_ref().unwrap();
        assert_eq!((o.client_secret.as_deref(), o.cached_token.is_none()), (Some("{{clientSecret}}"), true));
        let values: Vec<_> = request.headers.iter().map(|h| h.value.as_str()).collect();
        assert_eq!(values, ["", "{{c}}", "*/*"]);
        assert_eq!(r.left_out, 3);

        let mut export = WorkspaceExport {
            schema: "reqlo.workspace".into(),
            version: crate::export::SCHEMA_VERSION,
            exported_at: 0,
            workspace: Workspace { globals: vec![secret.clone(), Kv::new("base", "x")], ..Workspace::default() },
            collections: vec![],
            folders: vec![],
            requests: vec![],
            environments: vec![Environment { variables: vec![secret], ..Environment::default() }],
            history: vec![],
        };
        let mut r = Redactor::default();
        r.workspace_export(&mut export);
        assert_eq!(export.workspace.globals[0].value, "");
        assert_eq!(export.workspace.globals[1].value, "x");
        assert_eq!(export.environments[0].variables[0].value, "");
        assert_eq!(r.left_out, 2);
        assert!(summary(2).unwrap().starts_with("Left out 2 secrets"));
        assert_eq!(summary(0), None);
    }
}
