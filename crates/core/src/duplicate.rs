//! Copies of requests, collections and environments: fresh ids all the way
//! down, so a copy never shares a row, rule or folder with its source.

use std::collections::HashMap;

use crate::model::{ApiRequest, Collection, Environment, Folder, Kv, new_id, now_ms};

/// "Name (copy)", or "Name (copy 2)" and on when that is taken.
pub fn copy_name<'a>(name: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: Vec<String> = taken.into_iter().map(str::to_lowercase).collect();
    let base = name.trim();
    let mut candidate = format!("{base} (copy)");
    let mut n = 2;
    while taken.contains(&candidate.to_lowercase()) {
        candidate = format!("{base} (copy {n})");
        n += 1;
    }
    candidate
}

fn fresh_rows(rows: &mut [Kv]) {
    rows.iter_mut().for_each(|r| r.id = new_id());
}

/// A request with new ids for itself and everything it lists. Where it goes
/// and what it is called are the caller's to set.
fn fresh_request(source: &ApiRequest) -> ApiRequest {
    let mut r = source.clone();
    r.id = new_id();
    fresh_rows(&mut r.headers);
    fresh_rows(&mut r.query_params);
    fresh_rows(&mut r.body_drafts.url_encoded);
    r.body_drafts.form_data.iter_mut().for_each(|row| row.id = new_id());
    r.extracts.iter_mut().for_each(|e| e.id = new_id());
    r.assertions.iter_mut().for_each(|a| a.id = new_id());
    r.websocket.message_drafts.iter_mut().for_each(|m| m.id = new_id());
    r.favorite = None;
    let now = now_ms();
    r.created_at = now;
    r.updated_at = now;
    r
}

/// A copy of the request just below it, in the same place.
pub fn request(requests: &[ApiRequest], id: &str) -> Option<ApiRequest> {
    let source = requests.iter().find(|r| r.id == id)?;
    let siblings: Vec<&ApiRequest> = requests
        .iter()
        .filter(|r| r.collection_id == source.collection_id && r.folder_id == source.folder_id)
        .collect();
    let next = siblings.iter().map(|r| r.position).filter(|p| *p > source.position).reduce(f64::min);
    let mut copy = fresh_request(source);
    copy.position = next.map_or(source.position + 1.0, |n| (source.position + n) / 2.0);
    copy.name = copy_name(&source.name, siblings.iter().map(|r| r.name.as_str()));
    Some(copy)
}

/// A copy of the collection, its folders and requests, after the last
/// collection.
pub fn collection(
    collections: &[Collection],
    folders: &[Folder],
    requests: &[ApiRequest],
    id: &str,
) -> Option<(Collection, Vec<Folder>, Vec<ApiRequest>)> {
    let source = collections.iter().find(|c| c.id == id)?;
    let mut copy = source.clone();
    copy.id = new_id();
    copy.name = copy_name(&source.name, collections.iter().map(|c| c.name.as_str()));
    copy.position = collections.iter().map(|c| c.position).fold(-1.0, f64::max) + 1.0;
    copy.created_at = now_ms();

    let ids: HashMap<&str, String> =
        folders.iter().filter(|f| f.collection_id == id).map(|f| (f.id.as_str(), new_id())).collect();
    let new_folders = folders
        .iter()
        .filter(|f| f.collection_id == id)
        .map(|f| Folder {
            id: ids[f.id.as_str()].clone(),
            collection_id: copy.id.clone(),
            parent_folder_id: f.parent_folder_id.as_deref().and_then(|p| ids.get(p).cloned()),
            created_at: copy.created_at,
            ..f.clone()
        })
        .collect();
    let mut new_requests: Vec<ApiRequest> = Vec::new();
    let mut request_ids: HashMap<&str, String> = HashMap::new();
    for r in requests.iter().filter(|r| r.collection_id.as_deref() == Some(id)) {
        let mut c = fresh_request(r);
        c.favorite = r.favorite;
        c.collection_id = Some(copy.id.clone());
        c.folder_id = r.folder_id.as_deref().and_then(|f| ids.get(f).cloned());
        request_ids.insert(r.id.as_str(), c.id.clone());
        new_requests.push(c);
    }
    // A request sent first from the same collection is its copy's too.
    for c in &mut new_requests {
        if let Some(new) = c.run_first.as_deref().and_then(|f| request_ids.get(f)) {
            c.run_first = Some(new.clone());
        }
    }
    Some((copy, new_folders, new_requests))
}

pub fn environment(environments: &[Environment], id: &str) -> Option<Environment> {
    let source = environments.iter().find(|e| e.id == id)?;
    let mut copy = source.clone();
    copy.id = new_id();
    copy.name = copy_name(&source.name, environments.iter().map(|e| e.name.as_str()));
    fresh_rows(&mut copy.variables);
    copy.created_at = now_ms();
    Some(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_copies() {
        assert_eq!(copy_name("Login", ["Login"]), "Login (copy)");
        assert_eq!(copy_name("Login", ["Login", "login (COPY)", "Login (copy 2)"]), "Login (copy 3)");
    }

    #[test]
    fn copies_a_request_below_itself() {
        let a = ApiRequest { name: "A".into(), position: 0.0, headers: vec![Kv::default()], ..Default::default() };
        let b = ApiRequest { name: "B".into(), position: 1.0, ..Default::default() };
        let other = ApiRequest { collection_id: Some("c".into()), position: 0.5, ..Default::default() };
        let all = [a.clone(), b.clone(), other];
        let copy = request(&all, &a.id).unwrap();
        assert_eq!((copy.name.as_str(), copy.position), ("A (copy)", 0.5));
        assert_ne!(copy.id, a.id);
        assert_ne!(copy.headers[0].id, a.headers[0].id);
        assert_eq!(request(&all, &b.id).unwrap().position, 2.0);
    }

    #[test]
    fn copies_a_collection_with_its_tree() {
        let c = Collection { name: "API".into(), ..Default::default() };
        let top = Folder { collection_id: c.id.clone(), ..Default::default() };
        let sub = Folder { collection_id: c.id.clone(), parent_folder_id: Some(top.id.clone()), ..Default::default() };
        let r = ApiRequest { collection_id: Some(c.id.clone()), folder_id: Some(sub.id.clone()), ..Default::default() };
        let stray = ApiRequest::default();
        let then =
            ApiRequest { collection_id: Some(c.id.clone()), run_first: Some(r.id.clone()), ..Default::default() };
        let outside =
            ApiRequest { collection_id: Some(c.id.clone()), run_first: Some(stray.id.clone()), ..Default::default() };
        let all = [r.clone(), stray.clone(), then, outside];
        let (copy, folders, requests) =
            collection(std::slice::from_ref(&c), &[top.clone(), sub.clone()], &all, &c.id).unwrap();
        assert_eq!((copy.name.as_str(), copy.position), ("API (copy)", 1.0));
        assert_eq!(folders.len(), 2);
        assert!(folders.iter().all(|f| f.collection_id == copy.id && f.id != top.id && f.id != sub.id));
        assert_eq!(folders[1].parent_folder_id.as_ref(), Some(&folders[0].id));
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].folder_id.as_ref(), Some(&folders[1].id));
        // Send-first follows the copy within it, and stays put outside it.
        assert_eq!(requests[1].run_first.as_ref(), Some(&requests[0].id));
        assert_eq!(requests[2].run_first.as_ref(), Some(&stray.id));
        assert_eq!(requests[0].collection_id.as_ref(), Some(&copy.id));
    }
}
