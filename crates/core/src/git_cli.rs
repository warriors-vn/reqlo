//! Git for a synced folder, through the `git` on the PATH: what changed in
//! the folder, committing just the folder, pulling and pushing. Git asks
//! nothing on a terminal here: a push that needs a password fails instead.

use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// None when the folder isn't inside a Git repository.
    pub repo: Option<Repo>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Repo {
    /// The branch, or "(detached)".
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// The folder's changes, paths relative to the folder.
    pub changes: Vec<Change>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub kind: ChangeKind,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Conflicted,
}

impl ChangeKind {
    /// The letter `git status` shows.
    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Conflicted => "U",
        }
    }
}

fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(["-c", "core.quotepath=off"]);
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        cmd.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

/// Runs git; its output, or what it said went wrong.
fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git(dir).args(args).output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "Git isn't installed, or isn't on the PATH.".to_owned(),
        _ => format!("Git couldn't start: {e}"),
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let said = [stderr.trim(), stdout.trim()].into_iter().find(|s| !s.is_empty()).unwrap_or("it failed");
    // The last lines carry the reason; hints before them repeat themselves.
    let lines: Vec<&str> = said.lines().filter(|l| !l.trim_start().starts_with("hint:")).collect();
    let tail = lines[lines.len().saturating_sub(4)..].join("\n");
    Err(tail)
}

/// What changed in `dir`, and where its branch stands.
pub fn status(dir: &Path) -> Result<Status, String> {
    if !dir.is_dir() {
        return Err(format!("{} isn't a folder.", dir.display()));
    }
    let inside = git(dir).args(["rev-parse", "--is-inside-work-tree"]).output();
    match inside {
        Ok(o) if o.status.success() => {}
        Ok(_) => return Ok(Status { repo: None }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("Git isn't installed, or isn't on the PATH.".into());
        }
        Err(e) => return Err(format!("Git couldn't start: {e}")),
    }
    let prefix = run(dir, &["rev-parse", "--show-prefix"])?.trim().to_owned();
    let text = run(dir, &["status", "--porcelain=v2", "--branch", "--untracked-files=all", "--", "."])?;
    Ok(Status { repo: Some(parse_status(&text, &prefix)) })
}

fn parse_status(text: &str, prefix: &str) -> Repo {
    let mut repo = Repo::default();
    let rel = |p: &str| p.strip_prefix(prefix).unwrap_or(p).to_owned();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            repo.branch = head.to_owned();
        } else if let Some(up) = line.strip_prefix("# branch.upstream ") {
            repo.upstream = Some(up.to_owned());
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    repo.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    repo.behind = n.parse().unwrap_or(0);
                }
            }
        } else if let Some(path) = line.strip_prefix("? ") {
            repo.changes.push(Change { kind: ChangeKind::Added, path: rel(path) });
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            // "1 XY sub mH mI mW hH hI path", "2 XY ... score path\torig",
            // "u XY sub m1 m2 m3 mW h1 h2 h3 path".
            let fields = match &line[..1] {
                "1" => 8,
                "2" => 9,
                _ => 10,
            };
            let mut parts = line.splitn(fields + 1, ' ');
            let xy = parts.nth(1).unwrap_or("..");
            let Some(rest) = parts.nth(fields - 2) else { continue };
            let path = rest.split('\t').next().unwrap_or(rest);
            let kind = if line.starts_with('u') {
                ChangeKind::Conflicted
            } else if line.starts_with('2') {
                ChangeKind::Renamed
            } else if xy.contains('D') {
                ChangeKind::Deleted
            } else if xy.contains('A') {
                ChangeKind::Added
            } else {
                ChangeKind::Modified
            };
            repo.changes.push(Change { kind, path: rel(path) });
        }
    }
    if repo.branch == "(detached)" || repo.branch.is_empty() {
        repo.branch = "(detached)".into();
    }
    repo
}

/// The file at `path` (relative to `dir`) as the last commit has it, or
/// None when it isn't there (or nothing was committed yet).
pub fn committed(dir: &Path, path: &str) -> Result<Option<String>, String> {
    let out =
        git(dir).args(["show", &format!("HEAD:./{path}")]).output().map_err(|e| format!("Git couldn't start: {e}"))?;
    Ok(out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// One commit that changed a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    /// Seconds since the epoch.
    pub when: i64,
    pub author: String,
    pub subject: String,
    /// The file's path in that commit, from the repository's top, which a
    /// rename since makes differ from today's.
    pub path: String,
}

/// The last `limit` commits that changed the file at `path` (relative to
/// `dir`), newest first, following it through renames.
pub fn log(dir: &Path, path: &str, limit: usize) -> Result<Vec<Commit>, String> {
    let text = run(
        dir,
        &[
            "log",
            "--follow",
            &format!("-n{limit}"),
            "--format=%x1e%H%x1f%h%x1f%at%x1f%an%x1f%s",
            "--name-only",
            "--",
            &format!("./{path}"),
        ],
    )
    .or_else(|e| if e.contains("does not have any commits") { Ok(String::new()) } else { Err(e) })?;
    Ok(parse_log(&text))
}

fn parse_log(text: &str) -> Vec<Commit> {
    text.split('\x1e')
        .filter_map(|record| {
            let mut lines = record.lines();
            let head = lines.next()?;
            let mut f = head.split('\x1f');
            let (hash, short, when, author) = (f.next()?, f.next()?, f.next()?, f.next()?);
            let subject = f.next().unwrap_or_default();
            let path = lines.map(str::trim).find(|l| !l.is_empty())?;
            Some(Commit {
                hash: hash.into(),
                short: short.into(),
                when: when.parse().unwrap_or(0),
                author: author.into(),
                subject: subject.into(),
                path: path.into(),
            })
        })
        .collect()
}

/// The file at `path` (from the repository's top) as commit `hash` has it.
pub fn file_at(dir: &Path, hash: &str, path: &str) -> Result<String, String> {
    run(dir, &["show", &format!("{hash}:{path}")])
}

/// Makes `dir` a repository of its own.
pub fn init(dir: &Path) -> Result<(), String> {
    run(dir, &["init"]).map(|_| ())
}

/// Commits what changed in `dir`, and only that, even when other files of
/// the repository are staged. Returns git's one-line summary.
pub fn commit(dir: &Path, message: &str) -> Result<String, String> {
    let message = message.trim();
    if message.is_empty() {
        return Err("Write a commit message first.".into());
    }
    run(dir, &["add", "-A", "--", "."])?;
    let out = run(dir, &["commit", "-m", message, "--", "."])?;
    Ok(out.lines().next().unwrap_or_default().trim().to_owned())
}

/// Pulls without merging or rebasing: only when the branch can move ahead.
pub fn pull(dir: &Path) -> Result<String, String> {
    let out = run(dir, &["pull", "--ff-only"])?;
    Ok(out.lines().find(|l| !l.trim().is_empty()).unwrap_or("Pulled.").trim().to_owned())
}

/// Pushes the branch; one without an upstream goes to `origin` under its
/// own name and tracks it from then on.
pub fn push(dir: &Path, has_upstream: bool) -> Result<(), String> {
    if has_upstream { run(dir, &["push"]).map(|_| ()) } else { run(dir, &["push", "-u", "origin", "HEAD"]).map(|_| ()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap().status.success();
        assert!(ok, "git {args:?}");
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("reqlo-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn identify(repo: &Path) {
        sh(repo, &["config", "user.name", "Test"]);
        sh(repo, &["config", "user.email", "test@example.invalid"]);
        sh(repo, &["config", "commit.gpgsign", "false"]);
    }

    #[test]
    fn reads_porcelain_v2() {
        let text = "# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n\
                    1 .M N... 100644 100644 100644 a b api/users/get.json\n\
                    1 D. N... 100644 000000 000000 a b api/old.json\n\
                    2 R. N... 100644 100644 100644 a b R100 api/new name.json\tapi/was.json\n\
                    u UU N... 100644 100644 100644 100644 a b c api/both.json\n\
                    ? api/fresh.json\n";
        let repo = parse_status(text, "api/");
        assert_eq!(
            (repo.branch.as_str(), repo.upstream.as_deref(), repo.ahead, repo.behind),
            ("main", Some("origin/main"), 2, 1)
        );
        let got: Vec<_> = repo.changes.iter().map(|c| (c.kind.letter(), c.path.as_str())).collect();
        assert_eq!(
            got,
            [
                ("M", "users/get.json"),
                ("D", "old.json"),
                ("R", "new name.json"),
                ("U", "both.json"),
                ("A", "fresh.json")
            ]
        );
    }

    #[test]
    fn commits_only_the_folder_then_pushes_and_pulls() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let root = temp("flow");
        let (remote, a, b) = (root.join("remote.git"), root.join("a"), root.join("b"));
        std::fs::create_dir_all(&remote).unwrap();
        sh(&remote, &["init", "--bare", "-b", "main"]);
        std::fs::create_dir_all(a.join("api")).unwrap();
        sh(&a, &["init", "-b", "main"]);
        identify(&a);
        sh(&a, &["remote", "add", "origin", remote.to_str().unwrap()]);
        let api = a.join("api");
        assert_eq!(status(&root).unwrap().repo, None);

        std::fs::write(api.join("get.json"), "{}").unwrap();
        std::fs::write(a.join("other.txt"), "x").unwrap();
        let repo = status(&api).unwrap().repo.unwrap();
        assert_eq!(repo.changes, [Change { kind: ChangeKind::Added, path: "get.json".into() }]);
        assert!(commit(&api, "  ").is_err());
        assert!(commit(&api, "Add get").unwrap().contains("Add get"));
        // other.txt, outside the folder, stays uncommitted.
        assert!(status(&api).unwrap().repo.unwrap().changes.is_empty());
        assert!(status(&a).unwrap().repo.unwrap().changes.iter().any(|c| c.path == "other.txt"));

        push(&api, false).unwrap();
        let repo = status(&api).unwrap().repo.unwrap();
        assert_eq!((repo.upstream.as_deref(), repo.ahead), (Some("origin/main"), 0));

        // Someone else pushes; pulling brings it.
        Command::new("git").args(["clone", "-q"]).arg(&remote).arg(&b).output().unwrap();
        identify(&b);
        std::fs::write(b.join("api/get.json"), "{\"a\":1}").unwrap();
        sh(&b, &["commit", "-qam", "Edit"]);
        sh(&b, &["push", "-q"]);
        pull(&api).unwrap();
        assert_eq!(std::fs::read_to_string(api.join("get.json")).unwrap(), "{\"a\":1}");

        let history = log(&api, "get.json", 10).unwrap();
        let subjects: Vec<&str> = history.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["Edit", "Add get"]);
        assert_eq!(history[1].path, "api/get.json");
        assert_eq!(file_at(&api, &history[1].hash, &history[1].path).unwrap(), "{}");
        // Renamed: still followed.
        sh(&a, &["mv", "api/get.json", "api/list.json"]);
        commit(&api, "Rename").unwrap();
        let history = log(&api, "list.json", 10).unwrap();
        assert_eq!((history.len(), history[2].path.as_str()), (3, "api/get.json"));
        assert!(log(&api, "nothing.json", 10).unwrap().is_empty());
        std::fs::remove_file(api.join("list.json")).unwrap();
        let repo = status(&api).unwrap().repo.unwrap();
        assert_eq!(repo.changes[0].kind, ChangeKind::Deleted);
        let fresh = temp("fresh");
        sh(&fresh, &["init", "-q"]);
        assert!(log(&fresh, "x.json", 5).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&fresh);
        let _ = std::fs::remove_dir_all(&root);
    }
}
