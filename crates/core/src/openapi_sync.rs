//! Syncing a collection with the OpenAPI spec it was made from, after the
//! spec changed. A request is the operation with the same method and URL.
//! The spec adds what it has new: operations, parameters, headers, a body
//! where there was none, its description. What was changed by hand stays.
//! An operation the spec dropped is only named, never deleted. The JSON
//! Schema test belongs to the spec: it follows the spec's response schema.

use std::collections::HashSet;

use crate::export::CollectionExport;
use crate::model::{ApiRequest, AssertionKind, BodyType, Collection, Folder, Kv, Protocol, new_id};

/// What a sync changes.
#[derive(Debug, Default)]
pub struct Plan {
    /// The collection, with variables the spec added; None when unchanged.
    pub collection: Option<Collection>,
    /// Folders for tags the collection has none for yet.
    pub folders: Vec<Folder>,
    pub added: Vec<ApiRequest>,
    pub updated: Vec<ApiRequest>,
    /// Names of the requests whose operation is no longer in the spec.
    pub gone: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.collection.is_none() && self.added.is_empty() && self.updated.is_empty()
    }
}

/// What makes a request the same operation: its method and its URL
/// without the query.
fn key(r: &ApiRequest) -> (String, String) {
    let url = r.url.split('?').next().unwrap_or_default().trim().trim_end_matches('/');
    (r.method.as_str().to_owned(), url.to_owned())
}

/// Adds the rows of `from` whose key `to` has none of; whether it did.
fn add_missing(to: &mut Vec<Kv>, from: &[Kv]) -> bool {
    let mut changed = false;
    for row in from {
        if !to.iter().any(|r| r.key.eq_ignore_ascii_case(&row.key)) {
            to.push(Kv { id: new_id(), ..row.clone() });
            changed = true;
        }
    }
    changed
}

/// The plan to bring `collection`, with its `folders` and `requests`, in
/// line with `spec`, the collection the spec converts to now.
pub fn plan(collection: &Collection, folders: &[Folder], requests: &[ApiRequest], spec: &CollectionExport) -> Plan {
    let mut plan = Plan::default();
    let ours: Vec<&ApiRequest> = requests
        .iter()
        .filter(|r| r.collection_id.as_deref() == Some(&collection.id) && r.protocol == Protocol::Http)
        .collect();
    let mut seen = HashSet::new();

    let mut c = collection.clone();
    if add_missing(&mut c.defaults.variables, &spec.collection.defaults.variables) {
        plan.collection = Some(c);
    }

    for fresh in &spec.requests {
        let k = key(fresh);
        seen.insert(k.clone());
        if let Some(old) = ours.iter().find(|r| key(r) == k) {
            let mut r = (*old).clone();
            let mut changed = add_missing(&mut r.query_params, &fresh.query_params);
            changed |= add_missing(&mut r.headers, &fresh.headers);
            if r.body_type == BodyType::None && fresh.body_type != BodyType::None {
                r.body_type = fresh.body_type;
                r.body.clone_from(&fresh.body);
                r.body_drafts = fresh.body_drafts.clone();
                changed = true;
            }
            if !fresh.docs.is_empty() && r.docs != fresh.docs && r.docs.is_empty() {
                r.docs.clone_from(&fresh.docs);
                changed = true;
            }
            let fresh_schema = fresh.assertions.iter().find(|a| a.kind == AssertionKind::Schema);
            match (r.assertions.iter_mut().find(|a| a.kind == AssertionKind::Schema), fresh_schema) {
                (Some(ours), Some(theirs)) if ours.expected != theirs.expected => {
                    ours.expected.clone_from(&theirs.expected);
                    changed = true;
                }
                (None, Some(theirs)) => {
                    r.assertions.push(theirs.clone());
                    changed = true;
                }
                _ => {}
            }
            if changed {
                r.updated_at = crate::now_ms();
                plan.updated.push(r);
            }
            continue;
        }
        // New: into the folder of its tag, made if need be.
        let tag =
            fresh.folder_id.as_deref().and_then(|id| spec.folders.iter().find(|f| f.id == id)).map(|f| f.name.as_str());
        let folder_id = tag.map(|name| {
            let existing = folders
                .iter()
                .chain(&plan.folders)
                .find(|f| f.collection_id == collection.id && f.parent_folder_id.is_none() && f.name == name);
            match existing {
                Some(f) => f.id.clone(),
                None => {
                    let top = folders.iter().filter(|f| f.collection_id == collection.id).count() + plan.folders.len();
                    let f = Folder {
                        id: new_id(),
                        workspace_id: collection.workspace_id.clone(),
                        collection_id: collection.id.clone(),
                        name: name.to_owned(),
                        position: top as f64,
                        ..Folder::default()
                    };
                    let id = f.id.clone();
                    plan.folders.push(f);
                    id
                }
            }
        });
        let position = requests
            .iter()
            .chain(&plan.added)
            .filter(|r| r.collection_id.as_deref() == Some(&collection.id) && r.folder_id == folder_id)
            .map(|r| r.position + 1.0)
            .fold(0.0, f64::max);
        plan.added.push(ApiRequest {
            id: new_id(),
            workspace_id: collection.workspace_id.clone(),
            collection_id: Some(collection.id.clone()),
            folder_id,
            position,
            ..fresh.clone()
        });
    }
    plan.gone = ours.iter().filter(|r| !seen.contains(&key(r))).map(|r| r.name.clone()).collect();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Export;

    fn spec(yaml: &str) -> CollectionExport {
        let value: serde_json::Value = serde_yaml_ng::from_str(yaml).unwrap();
        let Export::Collection(c) = crate::openapi::parse(&value).0 else { panic!() };
        c
    }

    const V1: &str = r#"
openapi: 3.0.3
info: {title: Pets}
servers: [{url: "https://pets.example"}]
paths:
  /pets:
    get: {tags: [pets], summary: List pets}
  /old:
    get: {summary: Old}
"#;

    const V2: &str = r#"
openapi: 3.0.3
info: {title: Pets}
servers: [{url: "https://pets.example"}]
paths:
  /pets:
    get:
      tags: [pets]
      summary: List all pets
      description: Every pet.
      parameters: [{name: limit, in: query, example: 5}]
      responses: {'200': {content: {application/json: {schema: {type: array}}}}}
  /pets/{id}:
    get: {tags: [pets], parameters: [{name: id, in: path, required: true, example: p1}]}
  /owners:
    post:
      tags: [owners]
      requestBody: {content: {application/json: {schema: {type: object}}}}
"#;

    #[test]
    fn adds_new_operations_and_keeps_edits() {
        let v1 = spec(V1);
        let mut requests = v1.requests.clone();
        // Hand edits: a renamed request with a script and an edited param.
        requests[0].name = "Mine".into();
        requests[0].post_response_script.source = "pm.test()".into();
        let plan = plan(&v1.collection, &v1.folders, &requests, &spec(V2));
        assert_eq!(plan.updated.len(), 1);
        let pets = &plan.updated[0];
        assert_eq!(pets.name, "Mine");
        assert_eq!(pets.post_response_script.source, "pm.test()");
        assert_eq!(pets.query_params.iter().map(|k| k.key.as_str()).collect::<Vec<_>>(), ["limit"]);
        assert_eq!(pets.docs, "Every pet.");
        assert_eq!(pets.assertions.len(), 1);
        assert!(pets.assertions[0].expected.contains("array"));
        // A newer response schema replaces the old one.
        let v3 = spec(&V2.replace("type: array", "type: object"));
        let again = super::plan(&v1.collection, &v1.folders, &plan.updated, &v3);
        assert_eq!(again.updated[0].assertions.len(), 1);
        assert!(again.updated[0].assertions[0].expected.contains("object"));
        assert_eq!(plan.added.len(), 2);
        // /pets/{id} goes into the existing "pets" folder, /owners into a new one.
        assert_eq!(plan.added[0].folder_id, v1.requests[0].folder_id);
        assert_eq!(plan.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["owners"]);
        assert_eq!(plan.added[1].folder_id.as_ref(), Some(&plan.folders[0].id));
        assert_eq!(plan.added[1].collection_id.as_ref(), Some(&v1.collection.id));
        assert_eq!(plan.gone, ["Old"]);
        // The new path variable.
        let vars = &plan.collection.as_ref().unwrap().defaults.variables;
        assert!(vars.iter().any(|v| v.key == "id"));
    }

    #[test]
    fn the_same_spec_changes_nothing() {
        let v1 = spec(V1);
        let plan = plan(&v1.collection, &v1.folders, &v1.requests, &spec(V1));
        assert!(plan.is_empty() && plan.gone.is_empty());
    }
}
