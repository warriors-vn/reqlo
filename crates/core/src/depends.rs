//! Requests sent first: a request may name one to send before itself, such
//! as a login that sets the token it uses, and that one may name another.

use crate::model::ApiRequest;

/// How many requests a chain may hold before it is taken for a mistake.
pub const MAX_CHAIN: usize = 10;

/// The ids of the requests to send before `id`, the first to send first.
/// A named request that no longer exists ends the chain there. A loop, or a
/// chain past [`MAX_CHAIN`], is an error that names the requests in it.
pub fn chain(requests: &[ApiRequest], id: &str) -> Result<Vec<String>, String> {
    let find = |id: &str| requests.iter().find(|r| r.id == id);
    let mut seen = vec![id.to_owned()];
    let mut next = find(id).and_then(|r| r.run_first.clone());
    while let Some(first) = next {
        let Some(request) = find(&first) else { break };
        if seen.contains(&first) || seen.len() > MAX_CHAIN {
            seen.push(first);
            let names: Vec<&str> =
                seen.iter().rev().map(|id| find(id).map(|r| r.name.as_str()).unwrap_or("?")).collect();
            return Err(names.join(" → "));
        }
        seen.push(first);
        next = request.run_first.clone();
    }
    seen.remove(0);
    seen.reverse();
    Ok(seen)
}

/// Whether `id` may send `first` before itself: not itself, and not a
/// request that already waits for it.
pub fn allowed(requests: &[ApiRequest], id: &str, first: &str) -> bool {
    first != id && chain(requests, first).is_ok_and(|c| !c.iter().any(|r| r == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(id: &str, first: Option<&str>) -> ApiRequest {
        ApiRequest { id: id.into(), name: id.to_uppercase(), run_first: first.map(Into::into), ..Default::default() }
    }

    #[test]
    fn walks_the_chain_first_to_last() {
        let all = [req("c", Some("b")), req("b", Some("a")), req("a", None), req("x", None)];
        assert_eq!(chain(&all, "c").unwrap(), ["a", "b"]);
        assert!(chain(&all, "a").unwrap().is_empty());
        // A gone request ends it.
        let all = [req("c", Some("gone"))];
        assert!(chain(&all, "c").unwrap().is_empty());
    }

    #[test]
    fn names_a_loop() {
        let all = [req("a", Some("b")), req("b", Some("a"))];
        assert_eq!(chain(&all, "a").unwrap_err(), "A → B → A");
        let all = [req("a", Some("a"))];
        assert!(chain(&all, "a").is_err());
    }

    #[test]
    fn refuses_what_would_loop() {
        let all = [req("a", None), req("b", Some("a")), req("c", Some("b"))];
        assert!(allowed(&all, "c", "a"));
        assert!(!allowed(&all, "a", "c"));
        assert!(!allowed(&all, "a", "a"));
    }
}
