//! The web build's export files (`reqlo.workspace`, `reqlo.collection`), so
//! a workspace moves to the desktop app in one import and back again.

use serde::{Deserialize, Serialize};

use crate::model::{ApiRequest, Collection, Environment, Folder, HistoryEntry, Millis, Workspace};

/// The newest export format this build reads and writes.
pub const SCHEMA_VERSION: u32 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceExport {
    pub schema: String,
    pub version: u32,
    #[serde(default)]
    pub exported_at: Millis,
    pub workspace: Workspace,
    #[serde(default)]
    pub collections: Vec<Collection>,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub requests: Vec<ApiRequest>,
    #[serde(default)]
    pub environments: Vec<Environment>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionExport {
    pub schema: String,
    pub version: u32,
    #[serde(default)]
    pub exported_at: Millis,
    pub collection: Collection,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub requests: Vec<ApiRequest>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // parsed once per import
pub enum Export {
    Workspace(WorkspaceExport),
    Collection(CollectionExport),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExportError {
    NotJson(String),
    UnknownSchema,
    TooNew(u32),
    Invalid(String),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotJson(e) => write!(f, "This file isn't valid JSON: {e}"),
            Self::UnknownSchema => f.write_str("This isn't a Reqlo workspace or collection export."),
            Self::TooNew(v) => write!(
                f,
                "This export is format {v}, newer than this version of Reqlo reads ({SCHEMA_VERSION}). Update Reqlo and try again."
            ),
            Self::Invalid(e) => write!(f, "This export is damaged: {e}"),
        }
    }
}

impl std::error::Error for ExportError {}

pub fn parse(text: &str) -> Result<Export, ExportError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| ExportError::NotJson(e.to_string()))?;
    let version = value.get("version").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let schema = value.get("schema").and_then(|v| v.as_str()).unwrap_or("");
    if !matches!(schema, "reqlo.workspace" | "reqlo.collection") {
        return Err(ExportError::UnknownSchema);
    }
    if version > SCHEMA_VERSION {
        return Err(ExportError::TooNew(version));
    }
    let invalid = |e: serde_json::Error| ExportError::Invalid(e.to_string());
    Ok(if schema == "reqlo.workspace" {
        Export::Workspace(serde_json::from_value(value).map_err(invalid)?)
    } else {
        Export::Collection(serde_json::from_value(value).map_err(invalid)?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AuthType, BodyType, HttpMethod};

    #[test]
    fn reads_a_sparse_older_web_export() {
        let text = r#"{
          "schema": "reqlo.workspace", "version": 3, "exportedAt": 1,
          "workspace": {"id": "w", "name": "Team", "createdAt": 1, "updatedAt": 1},
          "collections": [{"id": "c", "workspaceId": "w", "name": "API", "position": 0, "createdAt": 1,
            "defaults": {"auth": {"type": "bearer", "token": "{{tok}}"}, "headers": [], "queryParams": [], "variables": []}}],
          "requests": [{"id": "r", "workspaceId": "w", "collectionId": "c", "folderId": null, "name": "List",
            "method": "POST", "url": "{{base}}/x", "headers": [{"id": "h", "key": "A", "value": "1", "enabled": true}],
            "bodyType": "x-www-form-urlencoded", "auth": {"type": "inherit"}, "someFutureField": true}],
          "environments": [], "history": []
        }"#;
        let Export::Workspace(ws) = parse(text).unwrap() else { panic!("expected a workspace") };
        assert_eq!(ws.workspace.name, "Team");
        assert_eq!(ws.collections[0].defaults.auth.kind, AuthType::Bearer);
        let r = &ws.requests[0];
        assert_eq!((r.method, r.body_type, r.auth.kind), (HttpMethod::Post, BodyType::UrlEncoded, AuthType::Inherit));
        assert_eq!(r.collection_id.as_deref(), Some("c"));
        assert!(r.follows_redirects());
        assert_eq!(r.mock.status, 200);
    }

    #[test]
    fn round_trips_camel_case() {
        let ws = WorkspaceExport {
            schema: "reqlo.workspace".into(),
            version: SCHEMA_VERSION,
            exported_at: 0,
            workspace: Workspace::default(),
            collections: vec![],
            folders: vec![],
            requests: vec![ApiRequest::default()],
            environments: vec![],
            history: vec![],
        };
        let json = serde_json::to_string(&ws).unwrap();
        assert!(
            json.contains("\"bodyDrafts\"")
                && json.contains("\"preRequestScript\"")
                && json.contains("\"type\":\"inherit\"")
        );
        assert_eq!(parse(&json).unwrap(), Export::Workspace(ws));
    }

    #[test]
    fn refuses_other_files() {
        assert_eq!(parse(r#"{"info": {}}"#), Err(ExportError::UnknownSchema));
        assert_eq!(parse(r#"{"schema": "reqlo.collection", "version": 99}"#), Err(ExportError::TooNew(99)));
        assert!(matches!(parse("nope"), Err(ExportError::NotJson(_))));
    }
}
