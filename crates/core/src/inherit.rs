//! Collection and folder defaults merged down onto a request, as in the web
//! build's inheritance.ts.

use std::collections::{HashMap, HashSet};

use crate::model::{ApiRequest, Auth, AuthType, Collection, Folder, Kv, RequestDefaults};

/// A request's ancestors, outermost first: its collection, then the folders
/// from the collection's root down to the one it sits in.
#[derive(Debug, Clone, Default)]
pub struct Ancestors {
    pub collection: Option<Collection>,
    pub folders: Vec<Folder>,
}

impl Ancestors {
    /// Walks up from the request's folder. A missing folder or a cycle stops
    /// the walk instead of looping.
    pub fn of(
        collection_id: Option<&str>,
        folder_id: Option<&str>,
        collections: &[Collection],
        folders: &[Folder],
    ) -> Self {
        let collection = collection_id.and_then(|id| collections.iter().find(|c| c.id == id).cloned());
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut current = folder_id.map(str::to_owned);
        while let Some(id) = current {
            if !seen.insert(id.clone()) {
                break;
            }
            let Some(folder) = folders.iter().find(|f| f.id == id) else { break };
            chain.insert(0, folder.clone());
            current = folder.parent_folder_id.clone();
        }
        Self { collection, folders: chain }
    }

    /// Least to most specific.
    fn chain(&self) -> Vec<(&RequestDefaults, &str)> {
        self.collection
            .iter()
            .map(|c| (&c.defaults, c.name.as_str()))
            .chain(self.folders.iter().map(|f| (&f.defaults, f.name.as_str())))
            .collect()
    }

    /// The variables every ancestor contributes, least specific first.
    pub fn variables(&self) -> Vec<Kv> {
        self.chain().into_iter().flat_map(|(d, _)| d.variables.clone()).collect()
    }

    /// The headers and params a request picks up from above, for the
    /// read-only "inherited" rows in the editor.
    pub fn contributions(&self) -> (Vec<Kv>, Vec<Kv>) {
        let chain = self.chain();
        (
            merge_kv(chain.iter().map(|(d, _)| d.headers.as_slice()), true),
            merge_kv(chain.iter().map(|(d, _)| d.query_params.as_slice()), false),
        )
    }
}

/// Merges lists least to most specific; a row replaces any same-keyed row
/// from a less specific level, keeping that row's position. A *disabled* row
/// switches the inherited one off rather than being skipped — unchecking a
/// header shouldn't hand it back to the collection. Header names compare
/// case-insensitively, query keys don't.
pub fn merge_kv<'a>(lists: impl IntoIterator<Item = &'a [Kv]>, case_insensitive: bool) -> Vec<Kv> {
    let mut slots: Vec<Option<Kv>> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for list in lists {
        for kv in list {
            if kv.key.trim().is_empty() {
                continue;
            }
            let lookup = if case_insensitive { kv.key.to_lowercase() } else { kv.key.clone() };
            let slot = *index.entry(lookup).or_insert_with(|| {
                slots.push(None);
                slots.len() - 1
            });
            slots[slot] = kv.enabled.then(|| kv.clone());
        }
    }
    slots.into_iter().flatten().collect()
}

/// The auth a request sends. `Inherit` takes the nearest ancestor that
/// configures something; anything else, an explicit `None` included, is the
/// request's own call. Returns where it came from too.
pub fn resolve_auth(auth: &Auth, ancestors: &Ancestors) -> (Auth, Option<String>) {
    if auth.kind != AuthType::Inherit {
        return (auth.clone(), None);
    }
    for (defaults, name) in ancestors.chain().into_iter().rev() {
        if !matches!(defaults.auth.kind, AuthType::None | AuthType::Inherit) {
            return (defaults.auth.clone(), Some(name.to_owned()));
        }
    }
    (Auth::of(AuthType::None), None)
}

/// Who holds the auth a request sends, so a token fetched for it is saved
/// in the right place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthOwner {
    Request,
    Folder(String),
    Collection(String),
}

/// The owner of the auth [`resolve_auth`] picks; `None` when nothing is sent.
pub fn auth_owner(auth: &Auth, ancestors: &Ancestors) -> Option<AuthOwner> {
    if auth.kind != AuthType::Inherit {
        return Some(AuthOwner::Request);
    }
    let configures = |d: &RequestDefaults| !matches!(d.auth.kind, AuthType::None | AuthType::Inherit);
    if let Some(f) = ancestors.folders.iter().rev().find(|f| configures(&f.defaults)) {
        return Some(AuthOwner::Folder(f.id.clone()));
    }
    ancestors.collection.as_ref().filter(|c| configures(&c.defaults)).map(|c| AuthOwner::Collection(c.id.clone()))
}

/// The request as it goes out: inherited headers and params under its own,
/// `Inherit` auth made concrete.
pub fn apply_defaults(request: &ApiRequest, ancestors: &Ancestors) -> ApiRequest {
    let chain = ancestors.chain();
    let mut out = request.clone();
    out.headers = merge_kv(chain.iter().map(|(d, _)| d.headers.as_slice()).chain([request.headers.as_slice()]), true);
    out.query_params =
        merge_kv(chain.iter().map(|(d, _)| d.query_params.as_slice()).chain([request.query_params.as_slice()]), false);
    out.auth = resolve_auth(&request.auth, ancestors).0;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults(headers: Vec<Kv>, auth: Auth) -> RequestDefaults {
        RequestDefaults { headers, auth, ..RequestDefaults::default() }
    }

    fn bearer(token: &str) -> Auth {
        Auth { token: Some(token.into()), ..Auth::of(AuthType::Bearer) }
    }

    #[test]
    fn walks_folders_root_first_and_survives_cycles() {
        let c = Collection { id: "c".into(), ..Collection::default() };
        let a = Folder { id: "a".into(), collection_id: "c".into(), ..Folder::default() };
        let b = Folder { id: "b".into(), parent_folder_id: Some("a".into()), ..Folder::default() };
        let x = Folder { id: "x".into(), parent_folder_id: Some("y".into()), ..Folder::default() };
        let y = Folder { id: "y".into(), parent_folder_id: Some("x".into()), ..Folder::default() };
        let folders = [a, b, x, y];
        let anc = Ancestors::of(Some("c"), Some("b"), &[c], &folders);
        assert_eq!(anc.folders.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(Ancestors::of(None, Some("x"), &[], &folders).folders.len(), 2);
    }

    #[test]
    fn request_rows_win_and_disabled_rows_switch_inherited_ones_off() {
        let mut off = Kv::new("X-Trace", "");
        off.enabled = false;
        let anc = Ancestors {
            collection: Some(Collection {
                defaults: defaults(
                    vec![Kv::new("Authorization", "col"), Kv::new("X-Trace", "1"), Kv::new("Accept", "a")],
                    Auth::of(AuthType::None),
                ),
                ..Collection::default()
            }),
            folders: vec![],
        };
        let req = ApiRequest { headers: vec![Kv::new("authorization", "mine"), off], ..ApiRequest::default() };
        let out = apply_defaults(&req, &anc);
        let pairs: Vec<_> = out.headers.iter().map(|h| (h.key.as_str(), h.value.as_str())).collect();
        assert_eq!(pairs, [("authorization", "mine"), ("Accept", "a")]);
    }

    #[test]
    fn inherit_takes_the_nearest_configured_auth() {
        let anc = Ancestors {
            collection: Some(Collection {
                name: "API".into(),
                defaults: defaults(vec![], bearer("col")),
                ..Collection::default()
            }),
            folders: vec![
                Folder { name: "Admin".into(), defaults: defaults(vec![], bearer("admin")), ..Folder::default() },
                Folder {
                    name: "Plain".into(),
                    defaults: defaults(vec![], Auth::of(AuthType::None)),
                    ..Folder::default()
                },
            ],
        };
        let (auth, from) = resolve_auth(&Auth::of(AuthType::Inherit), &anc);
        assert_eq!(auth.token.as_deref(), Some("admin"));
        assert_eq!(from.as_deref(), Some("Admin"));
        let (auth, from) = resolve_auth(&Auth::of(AuthType::None), &anc);
        assert_eq!(auth.kind, AuthType::None);
        assert!(from.is_none());
        assert_eq!(resolve_auth(&Auth::of(AuthType::Inherit), &Ancestors::default()).0.kind, AuthType::None);
    }
}
