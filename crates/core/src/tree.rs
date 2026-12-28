//! Moving things around the sidebar tree: where a dragged collection, folder
//! or request lands, and which saved docs change because of it.

use crate::model::{ApiRequest, Collection, Folder};

/// What is being dragged.
#[derive(Debug, Clone, PartialEq)]
pub enum Dragged {
    Collection(String),
    Folder(String),
    Request(String),
}

/// The row it is dropped on. Dropping on a request puts the dragged item
/// just before it; dropping on a container puts it inside, at the end.
#[derive(Debug, Clone, PartialEq)]
pub enum DropOn {
    Collection(String),
    Folder(String),
    Request(String),
    /// The requests that belong to no collection.
    Drafts,
}

/// The docs a move changed, ready to save.
#[derive(Debug, Default, PartialEq)]
pub struct Moved {
    pub collections: Vec<Collection>,
    pub folders: Vec<Folder>,
    pub requests: Vec<ApiRequest>,
}

impl Moved {
    pub fn is_empty(&self) -> bool {
        self.collections.is_empty() && self.folders.is_empty() && self.requests.is_empty()
    }
}

/// Where the item goes: a container and the position it takes there.
fn slot<'a>(positions: impl Iterator<Item = (&'a str, f64)>, before: Option<&str>, me: &str) -> f64 {
    let mut siblings: Vec<(&str, f64)> = positions.filter(|(id, _)| *id != me).collect();
    siblings.sort_by(|a, b| a.1.total_cmp(&b.1));
    match before.and_then(|b| siblings.iter().position(|(id, _)| *id == b)) {
        Some(0) => siblings[0].1 - 1.0,
        Some(i) => (siblings[i - 1].1 + siblings[i].1) / 2.0,
        None => siblings.last().map_or(0.0, |(_, p)| p + 1.0),
    }
}

/// Whether `folder` is `ancestor` or sits somewhere below it.
fn within(folders: &[Folder], folder: &str, ancestor: &str) -> bool {
    let mut at = Some(folder.to_owned());
    // Bounded, so a corrupt parent cycle can't hang the app.
    for _ in 0..=folders.len() {
        let Some(id) = at else { return false };
        if id == ancestor {
            return true;
        }
        at = folders.iter().find(|f| f.id == id).and_then(|f| f.parent_folder_id.clone());
    }
    false
}

/// Works out a drop. None when it isn't allowed (a folder into itself, a
/// folder among the drafts) or changes nothing.
pub fn move_item(
    collections: &[Collection],
    folders: &[Folder],
    requests: &[ApiRequest],
    dragged: &Dragged,
    on: &DropOn,
) -> Option<Moved> {
    let mut moved = Moved::default();
    match dragged {
        Dragged::Request(id) => {
            let mut r = requests.iter().find(|r| &r.id == id)?.clone();
            let (collection, folder, before) = match on {
                DropOn::Request(other) => {
                    if other == id {
                        return None;
                    }
                    let o = requests.iter().find(|r| &r.id == other)?;
                    (o.collection_id.clone(), o.folder_id.clone(), Some(other.as_str()))
                }
                DropOn::Folder(f) => {
                    let f = folders.iter().find(|x| &x.id == f)?;
                    (Some(f.collection_id.clone()), Some(f.id.clone()), None)
                }
                DropOn::Collection(c) => (Some(collections.iter().find(|x| &x.id == c)?.id.clone()), None, None),
                DropOn::Drafts => (None, None, None),
            };
            if before.is_none() && r.collection_id == collection && r.folder_id == folder {
                return None;
            }
            let siblings = requests
                .iter()
                .filter(|s| s.collection_id == collection && s.folder_id == folder)
                .map(|s| (s.id.as_str(), s.position));
            r.position = slot(siblings, before, id);
            r.collection_id = collection;
            r.folder_id = folder;
            moved.requests.push(r);
        }
        Dragged::Folder(id) => {
            let mut f = folders.iter().find(|f| &f.id == id)?.clone();
            let (collection, parent) = match on {
                DropOn::Folder(g) => {
                    let g = folders.iter().find(|x| &x.id == g)?;
                    (g.collection_id.clone(), Some(g.id.clone()))
                }
                DropOn::Collection(c) => (collections.iter().find(|x| &x.id == c)?.id.clone(), None),
                DropOn::Request(r) => {
                    let r = requests.iter().find(|x| &x.id == r)?;
                    (r.collection_id.clone()?, r.folder_id.clone())
                }
                DropOn::Drafts => return None,
            };
            if parent.as_deref().is_some_and(|p| within(folders, p, id)) {
                return None;
            }
            if f.collection_id == collection && f.parent_folder_id == parent {
                return None;
            }
            let siblings = folders
                .iter()
                .filter(|s| s.collection_id == collection && s.parent_folder_id == parent)
                .map(|s| (s.id.as_str(), s.position));
            f.position = slot(siblings, None, id);
            if f.collection_id != collection {
                // Everything inside follows it to the other collection.
                for sub in folders.iter().filter(|s| s.id != *id && within(folders, &s.id, id)) {
                    let mut sub = sub.clone();
                    sub.collection_id = collection.clone();
                    moved.folders.push(sub);
                }
                for r in requests.iter().filter(|r| r.folder_id.as_deref().is_some_and(|f| within(folders, f, id))) {
                    let mut r = r.clone();
                    r.collection_id = Some(collection.clone());
                    moved.requests.push(r);
                }
            }
            f.collection_id = collection;
            f.parent_folder_id = parent;
            moved.folders.insert(0, f);
        }
        Dragged::Collection(id) => {
            let DropOn::Collection(other) = on else { return None };
            if other == id {
                return None;
            }
            let mut c = collections.iter().find(|c| &c.id == id)?.clone();
            c.position = slot(collections.iter().map(|c| (c.id.as_str(), c.position)), Some(other), id);
            moved.collections.push(c);
        }
    }
    Some(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(id: &str, position: f64) -> Collection {
        Collection { id: id.into(), position, ..Collection::default() }
    }

    fn folder(id: &str, collection: &str, parent: Option<&str>, position: f64) -> Folder {
        Folder {
            id: id.into(),
            collection_id: collection.into(),
            parent_folder_id: parent.map(Into::into),
            position,
            ..Folder::default()
        }
    }

    fn req(id: &str, collection: Option<&str>, folder: Option<&str>, position: f64) -> ApiRequest {
        ApiRequest {
            id: id.into(),
            collection_id: collection.map(Into::into),
            folder_id: folder.map(Into::into),
            position,
            ..ApiRequest::default()
        }
    }

    #[test]
    fn moves_requests() {
        let cols = [col("c1", 0.0), col("c2", 1.0)];
        let folders = [folder("f1", "c1", None, 0.0)];
        let reqs = [req("a", Some("c1"), None, 0.0), req("b", Some("c1"), None, 1.0), req("c", Some("c1"), None, 2.0)];
        let run = |d: &Dragged, on: &DropOn| move_item(&cols, &folders, &reqs, d, on);

        // Before a sibling: between its neighbours, or ahead of the first.
        let m = run(&Dragged::Request("c".into()), &DropOn::Request("b".into())).unwrap();
        assert_eq!(m.requests[0].position, 0.5);
        let m = run(&Dragged::Request("c".into()), &DropOn::Request("a".into())).unwrap();
        assert_eq!(m.requests[0].position, -1.0);

        // Into a folder, another collection, the drafts: at the end.
        let m = run(&Dragged::Request("a".into()), &DropOn::Folder("f1".into())).unwrap();
        assert_eq!(
            (m.requests[0].folder_id.as_deref(), m.requests[0].collection_id.as_deref()),
            (Some("f1"), Some("c1"))
        );
        let m = run(&Dragged::Request("a".into()), &DropOn::Collection("c2".into())).unwrap();
        assert_eq!(m.requests[0].collection_id.as_deref(), Some("c2"));
        let m = run(&Dragged::Request("a".into()), &DropOn::Drafts).unwrap();
        assert_eq!((m.requests[0].collection_id.as_ref(), m.requests[0].position), (None, 0.0));

        // Nothing to do.
        assert!(run(&Dragged::Request("a".into()), &DropOn::Request("a".into())).is_none());
        assert!(run(&Dragged::Request("a".into()), &DropOn::Collection("c1".into())).is_none());
    }

    #[test]
    fn moves_folders_and_what_they_hold() {
        let cols = [col("c1", 0.0), col("c2", 1.0)];
        let folders =
            [folder("f1", "c1", None, 0.0), folder("f2", "c1", Some("f1"), 0.0), folder("g", "c2", None, 0.0)];
        let reqs = [req("in", Some("c1"), Some("f2"), 0.0), req("out", Some("c1"), None, 0.0)];
        let run = |d: &Dragged, on: &DropOn| move_item(&cols, &folders, &reqs, d, on);

        // Not into itself or below itself, never among the drafts.
        assert!(run(&Dragged::Folder("f1".into()), &DropOn::Folder("f1".into())).is_none());
        assert!(run(&Dragged::Folder("f1".into()), &DropOn::Folder("f2".into())).is_none());
        assert!(run(&Dragged::Folder("f1".into()), &DropOn::Drafts).is_none());

        // To another collection, taking its subfolders and requests along.
        let m = run(&Dragged::Folder("f1".into()), &DropOn::Folder("g".into())).unwrap();
        assert_eq!(m.folders.len(), 2);
        assert_eq!((m.folders[0].id.as_str(), m.folders[0].parent_folder_id.as_deref()), ("f1", Some("g")));
        assert!(m.folders.iter().all(|f| f.collection_id == "c2"));
        assert_eq!(m.requests.len(), 1);
        assert_eq!((m.requests[0].id.as_str(), m.requests[0].collection_id.as_deref()), ("in", Some("c2")));

        // Out to the collection's top level, next to a request there.
        let m = run(&Dragged::Folder("f2".into()), &DropOn::Request("out".into())).unwrap();
        assert_eq!((m.folders[0].parent_folder_id.as_ref(), m.folders[0].position), (None, 1.0));
        assert!(m.requests.is_empty());
    }

    #[test]
    fn reorders_collections() {
        let cols = [col("c1", 0.0), col("c2", 1.0), col("c3", 2.0)];
        let m =
            move_item(&cols, &[], &[], &Dragged::Collection("c3".into()), &DropOn::Collection("c2".into())).unwrap();
        assert_eq!(m.collections[0].position, 0.5);
        assert!(move_item(&cols, &[], &[], &Dragged::Collection("c1".into()), &DropOn::Folder("x".into())).is_none());
    }
}
