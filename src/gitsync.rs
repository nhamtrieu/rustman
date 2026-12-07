//! Collections in Git repositories.
//!
//! A linked collection is mirrored to one pretty-printed JSON file inside a repository. The app
//! writes the file whenever the collection changes and reloads the collection when the file
//! changes underneath it (a pull, a branch switch, a restore, an edit by another tool), so the
//! working tree always matches what the app shows. Git itself is the system `git`, run off the
//! UI thread, so it uses the user's own config, SSH keys and credential helpers.
//!
//! Secrets (tokens, passwords, API keys, client secrets) are left out of the file unless the
//! link asks for them; the local values stay in the workspace and are put back after a reload.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;
use uuid::Uuid;

use serde_json::Value;

use crate::model::{Auth, Body, Collection, Example, Folder, Item, OAuth2, Request, RequestSettings};

/// File format version written in every collection file.
const FORMAT: u32 = 1;

/// Suffix of collection files, used to find them in a cloned repository.
pub const FILE_SUFFIX: &str = ".rustman.json";

#[derive(Deserialize)]
struct FileDoc {
    rustman: u32,
    collection: Collection,
}

/// The file contents for a collection: fields left at their default value are left out, so
/// the file (and its diffs) only show what was actually set.
pub fn render(c: &Collection, include_secrets: bool) -> String {
    let mut c = c.clone();
    if !include_secrets {
        strip_secrets(&mut c);
    }
    let mut value = serde_json::to_value(&c).unwrap_or(Value::Null);
    Compact::new().collection(&mut value);
    let doc = serde_json::json!({ "rustman": FORMAT, "collection": value });
    let mut out = serde_json::to_string_pretty(&doc).unwrap_or_default();
    out.push('\n');
    out
}

/// Drops the fields that deserialization fills in by itself. Each struct is compared with its
/// own `Default` (what serde uses for a missing field), and a nested struct that is not
/// default as a whole is compacted against the default of its type.
struct Compact {
    collection: Value,
    folder: Value,
    request: Value,
    example: Value,
    auth: Value,
    body: Value,
    settings: Value,
    oauth2: Value,
}

/// Kept even when they look like a default: they identify the item and make the file readable.
const ALWAYS_KEPT: [&str; 2] = ["id", "name"];

impl Compact {
    fn new() -> Self {
        fn json(x: impl serde::Serialize) -> Value {
            serde_json::to_value(x).unwrap_or_default()
        }
        Self {
            collection: json(Collection::default()),
            folder: json(Folder::new("")),
            request: json(Request::default()),
            example: json(Example::default()),
            auth: json(Auth::default()),
            body: json(Body::default()),
            settings: json(RequestSettings::default()),
            oauth2: json(OAuth2::default()),
        }
    }

    /// Removes the fields of `obj` equal to `default`'s, then compacts nested structs.
    fn strip(&self, obj: &mut Value, default: &Value) {
        let (Some(map), Some(def)) = (obj.as_object_mut(), default.as_object()) else { return };
        map.retain(|k, v| ALWAYS_KEPT.contains(&k.as_str()) || def.get(k) != Some(v));
        for (k, v) in map.iter_mut() {
            let nested = match k.as_str() {
                "auth" => &self.auth,
                "body" | "request_body" => &self.body,
                "settings" => &self.settings,
                "oauth2" => &self.oauth2,
                _ => continue,
            };
            self.strip(v, nested);
        }
    }

    /// Key/value rows: only an empty description can go (the other fields are required).
    fn rows(rows: Option<&mut Value>) {
        for row in rows.and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(m) = row.as_object_mut()
                && m.get("description").and_then(Value::as_str) == Some("")
            {
                m.remove("description");
            }
        }
    }

    fn collection(&self, v: &mut Value) {
        Self::rows(v.get_mut("variables"));
        self.items(v.get_mut("items"));
        self.strip(v, &self.collection);
    }

    fn items(&self, items: Option<&mut Value>) {
        for item in items.and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(f) = item.get_mut("Folder") {
                self.items(f.get_mut("items"));
                self.strip(f, &self.folder);
            } else if let Some(r) = item.get_mut("Request") {
                self.request(r);
            }
        }
    }

    fn request(&self, r: &mut Value) {
        Self::rows(r.get_mut("params"));
        Self::rows(r.get_mut("headers"));
        if let Some(b) = r.get_mut("body") {
            Self::rows(b.get_mut("urlencoded"));
        }
        for e in r.get_mut("examples").and_then(Value::as_array_mut).into_iter().flatten() {
            Self::rows(e.get_mut("request_headers"));
            Self::rows(e.get_mut("headers"));
            if let Some(b) = e.get_mut("request_body") {
                Self::rows(b.get_mut("urlencoded"));
            }
            self.strip(e, &self.example);
        }
        self.strip(r, &self.request);
    }
}

/// Reads a collection file. Merge conflict markers get their own message.
pub fn parse(text: &str) -> Result<Collection, String> {
    if text.lines().any(|l| l.starts_with("<<<<<<< ") || l == "=======" || l.starts_with(">>>>>>> ")) {
        return Err("The file has merge conflicts. Resolve them (keep one side of each <<<<<<< ======= >>>>>>> block), then commit.".into());
    }
    let doc: FileDoc = serde_json::from_str(text).map_err(|e| format!("Not a Rustman collection file: {e}"))?;
    if doc.rustman > FORMAT {
        return Err(format!("The file was written by a newer Rustman (format {})", doc.rustman));
    }
    Ok(doc.collection)
}

/// `My API` → `my-api.rustman.json`.
pub fn file_name_for(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.trim().chars() {
        if ch.is_alphanumeric() {
            slug.extend(ch.to_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    format!("{}{FILE_SUFFIX}", if slug.is_empty() { "collection" } else { slug })
}

// ---------------------------------------------------------------------------
// Keeping a collection and its file in step
// ---------------------------------------------------------------------------

/// What to do with a linked collection's file, given the contents the app last wrote or read
/// (`last`), what is on disk now (`disk`) and what the collection renders to now (`desired`).
#[derive(Debug, PartialEq)]
pub enum SyncAction {
    /// File and collection agree.
    InSync,
    /// Only the app changed since: write `desired`.
    Write,
    /// The file changed on disk (pull, branch switch, another editor): it wins.
    Import(Box<Collection>),
    /// The file changed on disk but cannot be read (merge conflict, broken JSON): leave it.
    Unreadable(String),
    /// The file was there and is gone (a branch without it): leave the collection alone.
    Missing,
}

pub fn decide(last: Option<&str>, disk: Option<&str>, desired: &str) -> SyncAction {
    match disk {
        Some(d) if d == desired => SyncAction::InSync,
        Some(d) if last == Some(d) => SyncAction::Write,
        Some(d) => match parse(d) {
            Ok(c) => SyncAction::Import(Box::new(c)),
            Err(e) => SyncAction::Unreadable(e),
        },
        None if last.is_some() => SyncAction::Missing,
        // Not written yet.
        None => SyncAction::Write,
    }
}

// ---------------------------------------------------------------------------
// Secrets
// ---------------------------------------------------------------------------

/// The secret fields of an auth, always in the same order.
fn secrets_mut(a: &mut Auth) -> [&mut String; 12] {
    let o = &mut *a.oauth2;
    [
        &mut a.bearer_token,
        &mut a.basic_password,
        &mut a.api_key_value,
        &mut a.aws_secret_key,
        &mut a.aws_session_token,
        &mut a.digest_password,
        &mut o.access_token,
        &mut o.refresh_token,
        &mut o.id_token,
        &mut o.client_secret,
        &mut o.password,
        &mut o.code_verifier,
    ]
}

/// Every auth of a collection, keyed by its owner's id (the collection, a folder, a request).
fn for_each_auth(c: &mut Collection, f: &mut impl FnMut(Uuid, &mut Auth)) {
    fn walk(items: &mut [Item], f: &mut impl FnMut(Uuid, &mut Auth)) {
        for item in items {
            match item {
                Item::Folder(folder) => {
                    f(folder.id, &mut folder.auth);
                    walk(&mut folder.items, f);
                }
                Item::Request(r) => f(r.id, &mut r.auth),
            }
        }
    }
    f(c.id, &mut c.auth);
    walk(&mut c.items, f);
}

/// A value is a secret to leave out unless it only refers to a variable (`{{token}}`), which
/// is safe to share and needed to make the request work.
fn is_literal(v: &str) -> bool {
    !v.is_empty() && !v.contains("{{")
}

pub fn strip_secrets(c: &mut Collection) {
    for_each_auth(c, &mut |_, a| {
        let token_stripped = is_literal(&a.oauth2.access_token);
        for s in secrets_mut(a) {
            if is_literal(s) {
                s.clear();
            }
        }
        if token_stripped {
            a.oauth2.expires_at = None;
        }
    });
}

/// After reading a file without secrets: fills the empty secret fields from the local copy of
/// the same collection (matched by owner id).
pub fn restore_secrets(incoming: &mut Collection, local: &Collection) {
    let mut local = local.clone();
    let mut saved = std::collections::HashMap::new();
    for_each_auth(&mut local, &mut |id, a| {
        saved.insert(id, a.clone());
    });
    for_each_auth(incoming, &mut |id, a| {
        let Some(mut old) = saved.remove(&id) else { return };
        let token_restored = a.oauth2.access_token.is_empty() && !old.oauth2.access_token.is_empty();
        for (dst, src) in secrets_mut(a).into_iter().zip(secrets_mut(&mut old)) {
            if dst.is_empty() && !src.is_empty() {
                *dst = std::mem::take(src);
            }
        }
        if token_restored {
            a.oauth2.expires_at = old.oauth2.expires_at;
        }
    });
}

// ---------------------------------------------------------------------------
// Running git
// ---------------------------------------------------------------------------

/// Runs `git` in `dir` and returns stdout, or git's error message.
pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        // Never wait for a password on a terminal nobody sees: fail with git's message instead.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { "Git is not installed (the `git` command was not found)".to_string() } else { format!("Cannot run git: {e}") }
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = if stderr.trim().is_empty() { stdout.trim().to_string() } else { stderr.trim().to_string() };
        Err(if msg.is_empty() { format!("git {} failed", args.first().unwrap_or(&"")) } else { msg })
    }
}

/// The repository root containing `path` (a file or a folder), if any.
pub fn repo_root(path: &Path) -> Option<PathBuf> {
    let dir = if path.is_dir() { path } else { path.parent()? };
    let dir = existing_ancestor(dir)?;
    git(&dir, &["rev-parse", "--show-toplevel"]).ok().map(|s| PathBuf::from(s.trim()))
}

fn existing_ancestor(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.is_dir()).map(Path::to_path_buf)
}

/// `path` relative to `root`, with `/` separators, as git shows it.
pub fn rel_path(root: &Path, path: &Path) -> String {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let root = canon(root);
    // The file may not exist yet: canonicalize its folder.
    let path = match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => canon(dir).join(name),
        _ => canon(path),
    };
    let rel = path.strip_prefix(&root).unwrap_or(&path);
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

// ---------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FileState {
    #[default]
    Clean,
    Modified,
    /// New file, not committed yet.
    Untracked,
    Added,
    Deleted,
    Conflict,
}

impl FileState {
    /// Letter shown next to the file, like editors do.
    pub fn letter(self) -> &'static str {
        match self {
            FileState::Clean => "",
            FileState::Modified => "M",
            FileState::Untracked => "U",
            FileState::Added => "A",
            FileState::Deleted => "D",
            FileState::Conflict => "!",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            FileState::Clean => "No changes",
            FileState::Modified => "Modified",
            FileState::Untracked => "New file",
            FileState::Added => "Added",
            FileState::Deleted => "Deleted",
            FileState::Conflict => "Merge conflict",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Commit {
    pub hash: String,
    pub short: String,
    pub author: String,
    /// "3 hours ago"
    pub when: String,
    pub subject: String,
}

#[derive(Clone, Debug, Default)]
pub struct RepoStatus {
    pub root: PathBuf,
    /// The collection file, relative to the root.
    pub rel: String,
    /// `None` when HEAD is detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub file: FileState,
    /// Other changed files in the repository (not committed by Rustman).
    pub other_changes: usize,
    pub merging: bool,
    pub branches: Vec<String>,
    pub remotes: Vec<String>,
    /// Commits that touched the collection file, newest first.
    pub log: Vec<Commit>,
}

/// Parses `git status --porcelain=v2 --branch` for the file `rel`.
fn parse_status(text: &str, rel: &str, st: &mut RepoStatus) {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            st.branch = (rest != "(detached)").then(|| rest.to_string());
        } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            st.upstream = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for part in rest.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    st.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    st.behind = n.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with('#') {
            continue;
        } else {
            let (state, path) = match line.split_once(' ') {
                Some(("?", path)) => (FileState::Untracked, path.to_string()),
                // 1 XY sub mH mI mW hH hI path
                Some(("1", rest)) => {
                    let xy = rest.get(..2).unwrap_or("");
                    let path = rest.splitn(8, ' ').nth(7).unwrap_or("").to_string();
                    (xy_state(xy), path)
                }
                // 2 XY sub mH mI mW hH hI score path<TAB>orig
                Some(("2", rest)) => {
                    let xy = rest.get(..2).unwrap_or("");
                    let path = rest.splitn(9, ' ').nth(8).unwrap_or("").split('\t').next().unwrap_or("").to_string();
                    (xy_state(xy), path)
                }
                // u XY sub m1 m2 m3 mW h1 h2 h3 path
                Some(("u", rest)) => (FileState::Conflict, rest.splitn(10, ' ').nth(9).unwrap_or("").to_string()),
                _ => continue,
            };
            if unquote(&path) == rel {
                st.file = state;
            } else {
                st.other_changes += 1;
            }
        }
    }
}

fn xy_state(xy: &str) -> FileState {
    if xy.contains('D') {
        FileState::Deleted
    } else if xy.starts_with('A') {
        FileState::Added
    } else {
        FileState::Modified
    }
}

/// Git quotes paths with special characters in porcelain output (`"a b.json"`).
fn unquote(p: &str) -> String {
    match p.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\"").replace("\\\\", "\\"),
        None => p.to_string(),
    }
}

const LOG_SEP: char = '\u{1f}';

fn parse_log(text: &str) -> Vec<Commit> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split(LOG_SEP);
            Some(Commit {
                hash: p.next()?.to_string(),
                short: p.next()?.to_string(),
                author: p.next()?.to_string(),
                when: p.next()?.to_string(),
                subject: p.next()?.to_string(),
            })
        })
        .collect()
}

/// Everything the Source Control panel shows for the collection file at `path`.
pub fn status(path: &Path) -> Result<RepoStatus, String> {
    let root = repo_root(path).ok_or_else(|| format!("'{}' is not inside a Git repository", path.parent().unwrap_or(path).display()))?;
    let rel = rel_path(&root, path);
    let mut st = RepoStatus { root: root.clone(), rel: rel.clone(), ..Default::default() };
    parse_status(&git(&root, &["status", "--porcelain=v2", "--branch", "--untracked-files=all"])?, &rel, &mut st);
    st.merging = git(&root, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok();
    st.branches = git(&root, &["for-each-ref", "--format=%(refname:short)", "refs/heads"])?.lines().map(str::to_string).collect();
    st.remotes = git(&root, &["remote"])?.lines().map(str::to_string).collect();
    let format = format!("--format=%H{LOG_SEP}%h{LOG_SEP}%an{LOG_SEP}%ar{LOG_SEP}%s");
    // A repository without commits has no log yet.
    if git(&root, &["rev-parse", "-q", "--verify", "HEAD"]).is_ok() {
        st.log = parse_log(&git(&root, &["log", "-n", "50", &format, "--", &rel])?);
    }
    Ok(st)
}

// ---------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum Op {
    Commit(String),
    Pull,
    Push,
    Fetch,
    Switch(String),
    NewBranch(String),
    /// Throw away the uncommitted changes of the collection file.
    Discard,
    AbortMerge,
    AddRemote(String),
    /// Write the file as it was in a commit (the app then reloads the collection).
    Restore(String),
}

impl Op {
    pub fn label(&self) -> &'static str {
        match self {
            Op::Commit(_) => "Commit",
            Op::Pull => "Pull",
            Op::Push => "Push",
            Op::Fetch => "Fetch",
            Op::Switch(_) => "Switch branch",
            Op::NewBranch(_) => "Create branch",
            Op::Discard => "Discard changes",
            Op::AbortMerge => "Abort merge",
            Op::AddRemote(_) => "Add remote",
            Op::Restore(_) => "Restore",
        }
    }
}

/// Runs an operation on the repository of the collection file `path`; returns a short summary.
pub fn run(path: &Path, op: &Op) -> Result<String, String> {
    let root = repo_root(path).ok_or("The collection file is not inside a Git repository")?;
    let rel = rel_path(&root, path);
    let rel = rel.as_str();
    match op {
        Op::Commit(message) => {
            let message = message.trim();
            if message.is_empty() {
                return Err("Enter a commit message".into());
            }
            git(&root, &["add", "--", rel])?;
            let merging = git(&root, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).is_ok();
            // Only the collection file, so other work in the repository is left alone. A merge
            // has to be committed as a whole.
            let out = if merging { git(&root, &["commit", "-m", message])? } else { git(&root, &["commit", "-m", message, "--", rel])? };
            Ok(out.lines().next().unwrap_or("Committed").to_string())
        }
        Op::Pull => {
            git(&root, &["pull", "--no-edit"]).map_err(|e| {
                if e.contains("no tracking information") { "This branch has no upstream branch to pull from. Push it first.".to_string() } else { e }
            })?;
            Ok("Pulled".into())
        }
        Op::Push => {
            let has_upstream = git(&root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_ok();
            if has_upstream {
                git(&root, &["push"])?;
            } else {
                let remotes = git(&root, &["remote"])?;
                let remote = remotes.lines().find(|r| *r == "origin").or_else(|| remotes.lines().next()).ok_or("This repository has no remote. Add one first.")?;
                git(&root, &["push", "-u", remote, "HEAD"])?;
            }
            Ok("Pushed".into())
        }
        Op::Fetch => {
            git(&root, &["fetch", "--all", "--prune"])?;
            Ok("Fetched".into())
        }
        Op::Switch(branch) => {
            git(&root, &["switch", branch])?;
            Ok(format!("Switched to {branch}"))
        }
        Op::NewBranch(name) => {
            let name = name.trim();
            if name.is_empty() {
                return Err("Enter a branch name".into());
            }
            git(&root, &["switch", "-c", name])?;
            Ok(format!("Created and switched to {name}"))
        }
        Op::Discard => {
            git(&root, &["restore", "--staged", "--worktree", "--source=HEAD", "--", rel])?;
            Ok("Changes discarded".into())
        }
        Op::AbortMerge => {
            git(&root, &["merge", "--abort"])?;
            Ok("Merge aborted".into())
        }
        Op::AddRemote(url) => {
            let url = url.trim();
            if url.is_empty() {
                return Err("Enter the remote's URL".into());
            }
            git(&root, &["remote", "add", "origin", url])?;
            Ok("Remote 'origin' added".into())
        }
        Op::Restore(hash) => {
            let text = git(&root, &["show", &format!("{hash}:{rel}")])?;
            parse(&text)?;
            std::fs::write(path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            Ok(format!("Restored the version from {}", &hash[..hash.len().min(7)]))
        }
    }
}

/// `git init` in `dir`.
pub fn init(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    git(dir, &["init"]).map(|_| ())
}

/// Clones `url` into `dir` (which must not exist or be empty) and returns the collection files
/// found in it.
pub fn clone(url: &str, dir: &Path) -> Result<Vec<PathBuf>, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("Enter the repository URL".into());
    }
    let parent = dir.parent().ok_or("Choose a folder to clone into")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    git(parent, &["clone", "--", url, &dir.to_string_lossy()])?;
    Ok(find_collection_files(dir))
}

/// Collection files in a folder tree (`*.rustman.json`), skipping `.git`.
pub fn find_collection_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != ".git" && n != "node_modules" && n != "target") {
                    stack.push(p);
                }
            } else if p.to_string_lossy().ends_with(FILE_SUFFIX) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Repository name from a clone URL: `git@github.com:me/api.git` → `api`.
pub fn repo_name(url: &str) -> String {
    let tail = url.trim().trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or("");
    let name = tail.strip_suffix(".git").unwrap_or(tail);
    if name.is_empty() { "repository".into() } else { name.to_string() }
}

/// The diff of the collection file against the last commit (the whole file when it is new).
pub fn diff(path: &Path) -> Result<String, String> {
    let root = repo_root(path).ok_or("The collection file is not inside a Git repository")?;
    let rel = rel_path(&root, path);
    let has_head = git(&root, &["rev-parse", "-q", "--verify", "HEAD"]).is_ok();
    let tracked = has_head && git(&root, &["cat-file", "-e", &format!("HEAD:{rel}")]).is_ok();
    if !tracked {
        let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        return Ok(text.lines().map(|l| format!("+{l}\n")).collect());
    }
    git(&root, &["diff", "--no-color", "-U3", "HEAD", "--", &rel])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AuthKind, Folder, Request};

    fn sample() -> Collection {
        let mut c = Collection { name: "Shop API".into(), ..Default::default() };
        c.auth = Auth { kind: AuthKind::Bearer, bearer_token: "coll-secret".into(), ..Default::default() };
        let mut f = Folder::new("Users");
        f.auth = Auth { kind: AuthKind::Basic, basic_username: "admin".into(), basic_password: "{{admin_pw}}".into(), ..Default::default() };
        let mut r = Request { name: "Login".into(), ..Default::default() };
        r.auth.kind = AuthKind::OAuth2;
        r.auth.oauth2.access_token = "tok".into();
        r.auth.oauth2.expires_at = Some(99);
        r.auth.oauth2.client_id = "public-id".into();
        r.auth.oauth2.client_secret = "shh".into();
        f.items.push(Item::Request(r));
        c.items.push(Item::Folder(f));
        c
    }

    #[test]
    fn secrets_are_stripped_and_restored() {
        let local = sample();
        let text = render(&local, false);
        assert!(!text.contains("coll-secret") && !text.contains("shh") && !text.contains("\"tok\""), "{text}");
        assert!(text.contains("{{admin_pw}}"), "variable references stay");
        assert!(text.contains("public-id"), "non-secret fields stay");

        let mut back = parse(&text).unwrap();
        assert_ne!(back, local);
        restore_secrets(&mut back, &local);
        assert_eq!(back, local, "a round trip through the file loses nothing locally");

        assert!(render(&local, true).contains("coll-secret"), "include_secrets keeps them");
    }

    #[test]
    fn incoming_values_win_over_local_secrets() {
        let local = sample();
        let mut incoming = local.clone();
        incoming.auth.bearer_token = "{{new_token}}".into();
        restore_secrets(&mut incoming, &local);
        assert_eq!(incoming.auth.bearer_token, "{{new_token}}");
    }

    #[test]
    fn files_leave_out_defaults_without_losing_anything() {
        use crate::model::{BodyMode, Example, KeyValue, RawLang, RequestKind};
        let mut c = sample();
        // Values that look empty but are not the default of their field.
        c.auth = Auth::none();
        let mut r = Request { name: "".into(), url: "{{base}}/x".into(), kind: RequestKind::WebSocket, ..Default::default() };
        r.headers.push(KeyValue::new("X-A", ""));
        r.headers.push(KeyValue { enabled: false, ..KeyValue::new("X-B", "1") });
        r.body.mode = BodyMode::Raw;
        r.body.raw_lang = RawLang::Text;
        r.settings.verify_ssl = false;
        r.auth.oauth2.header_prefix = String::new();
        r.examples.push(Example { headers: vec![], ..Example::from_request(&r, "e") });
        c.items.push(Item::Request(r));
        c.items.push(Item::Request(Request::default()));
        let text = render(&c, true);
        assert_eq!(parse(&text).unwrap(), c, "{text}");
        for noise in ["\"params\": []", "\"raw\": \"\"", "\"description\": \"\"", "\"follow_redirects\"", "\"pre_request_script\""] {
            assert!(!text.contains(noise), "{noise} in\n{text}");
        }
        assert!(text.contains("\"verify_ssl\": false"));
        assert!(text.contains("\"header_prefix\": \"\""), "an emptied field with a non-empty default stays");
    }

    #[test]
    fn file_format_and_names() {
        let c = sample();
        let text = render(&c, true);
        assert!(text.starts_with("{\n  \"rustman\": 1,"), "{}", &text[..40]);
        assert_eq!(parse(&text).unwrap(), c);
        assert!(parse("{\n<<<<<<< HEAD\n=======\n>>>>>>> main\n}").unwrap_err().contains("merge conflicts"));
        assert!(parse("{\"rustman\": 9, \"collection\": {}}").unwrap_err().contains("newer"));
        assert!(parse("[]").is_err());
        assert_eq!(file_name_for("Shop API v2!"), "shop-api-v2.rustman.json");
        assert_eq!(file_name_for("  "), "collection.rustman.json");
        assert_eq!(file_name_for("Đơn hàng"), "đơn-hàng.rustman.json");
        assert_eq!(repo_name("git@github.com:me/api.git"), "api");
        assert_eq!(repo_name("https://github.com/me/my-api/"), "my-api");
    }

    #[test]
    fn sync_decisions() {
        let c = sample();
        let v1 = render(&c, false);
        let mut c2 = c.clone();
        c2.name = "Renamed in the app".into();
        let v2 = render(&c2, false);
        // First link: nothing on disk yet.
        assert_eq!(decide(None, None, &v1), SyncAction::Write);
        assert_eq!(decide(Some(&v1), Some(&v1), &v1), SyncAction::InSync);
        // The app changed the collection.
        assert_eq!(decide(Some(&v1), Some(&v1), &v2), SyncAction::Write);
        // A pull brought v2 while the app still has v1: the file wins.
        match decide(Some(&v1), Some(&v2), &v1) {
            SyncAction::Import(got) => assert_eq!(got.name, "Renamed in the app"),
            other => panic!("{other:?}"),
        }
        // On startup the app has no memory of the file: a different file wins too.
        assert!(matches!(decide(None, Some(&v2), &v1), SyncAction::Import(_)));
        let conflict = format!("<<<<<<< HEAD\n{v1}=======\n{v2}>>>>>>> theirs\n");
        assert!(matches!(decide(Some(&v1), Some(&conflict), &v1), SyncAction::Unreadable(e) if e.contains("merge conflicts")));
        assert_eq!(decide(Some(&v1), None, &v1), SyncAction::Missing);
    }

    #[test]
    fn porcelain_status() {
        let text = "# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n\
                    1 .M N... 100644 100644 100644 aaa bbb api/shop.rustman.json\n\
                    1 M. N... 100644 100644 100644 aaa bbb README.md\n\
                    ? notes.txt\n";
        let mut st = RepoStatus::default();
        parse_status(text, "api/shop.rustman.json", &mut st);
        assert_eq!((st.branch.as_deref(), st.upstream.as_deref(), st.ahead, st.behind), (Some("main"), Some("origin/main"), 2, 1));
        assert_eq!((st.file, st.other_changes), (FileState::Modified, 2));

        let mut st = RepoStatus::default();
        parse_status("# branch.head (detached)\n? \"my api.rustman.json\"\nu UU N... 1 1 1 1 a b c x.json\n", "my api.rustman.json", &mut st);
        assert_eq!((st.branch, st.file, st.other_changes), (None, FileState::Untracked, 1));
    }

    /// A scratch folder with a repository, removed afterwards.
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn scratch(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("rustman-git-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn git_ok(dir: &Path, args: &[&str]) {
        git(dir, args).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    }
    fn identity(dir: &Path) {
        git_ok(dir, &["config", "user.name", "Test"]);
        git_ok(dir, &["config", "user.email", "test@example.com"]);
        git_ok(dir, &["config", "commit.gpgsign", "false"]);
    }

    #[test]
    fn commit_push_pull_and_restore_with_real_git() {
        if git(Path::new("."), &["--version"]).is_err() {
            eprintln!("git not installed, skipping");
            return;
        }
        let tmp = scratch("flow");
        let remote = tmp.0.join("remote.git");
        std::fs::create_dir_all(&remote).unwrap();
        git_ok(&remote, &["init", "--bare", "-b", "main"]);

        // First clone: create the file, commit, push (sets the upstream).
        let a = tmp.0.join("a");
        init(&a).unwrap();
        identity(&a);
        git_ok(&a, &["checkout", "-b", "main"]);
        let file_a = a.join("api").join("shop.rustman.json");
        std::fs::create_dir_all(file_a.parent().unwrap()).unwrap();
        let mut c = sample();
        std::fs::write(&file_a, render(&c, false)).unwrap();
        let st = status(&file_a).unwrap();
        assert_eq!((st.rel.as_str(), st.file, st.log.len()), ("api/shop.rustman.json", FileState::Untracked, 0));
        assert!(diff(&file_a).unwrap().starts_with("+{"));
        // Something else changed in the repo is not committed with the collection.
        std::fs::write(a.join("notes.txt"), "mine").unwrap();
        run(&file_a, &Op::Commit("Add shop collection".into())).unwrap();
        let st = status(&file_a).unwrap();
        assert_eq!((st.file, st.other_changes, st.log.len()), (FileState::Clean, 1, 1));
        assert_eq!(st.log[0].subject, "Add shop collection");
        assert!(run(&file_a, &Op::Push).unwrap_err().contains("no remote"));
        run(&file_a, &Op::AddRemote(remote.to_string_lossy().into())).unwrap();
        run(&file_a, &Op::Push).unwrap();
        assert_eq!(status(&file_a).unwrap().upstream.as_deref(), Some("origin/main"));

        // Second clone finds the collection file.
        let b = tmp.0.join("b");
        let files = clone(&remote.to_string_lossy(), &b).unwrap();
        assert_eq!(files, vec![b.join("api").join("shop.rustman.json")]);
        identity(&b);

        // A change pushed from `a` arrives in `b` with a pull.
        c.name = "Shop API v2".into();
        std::fs::write(&file_a, render(&c, false)).unwrap();
        assert_eq!(status(&file_a).unwrap().file, FileState::Modified);
        assert!(diff(&file_a).unwrap().contains("+    \"name\": \"Shop API v2\""));
        run(&file_a, &Op::Commit("Rename".into())).unwrap();
        run(&file_a, &Op::Push).unwrap();
        run(&files[0], &Op::Pull).unwrap();
        let pulled = parse(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert_eq!(pulled.name, "Shop API v2");

        // Restore the first version, and discard it again.
        let first = status(&files[0]).unwrap().log.last().unwrap().hash.clone();
        run(&files[0], &Op::Restore(first)).unwrap();
        assert_eq!(parse(&std::fs::read_to_string(&files[0]).unwrap()).unwrap().name, "Shop API");
        assert_eq!(status(&files[0]).unwrap().file, FileState::Modified);
        run(&files[0], &Op::Discard).unwrap();
        assert_eq!(status(&files[0]).unwrap().file, FileState::Clean);

        // Branches.
        run(&files[0], &Op::NewBranch("feature/x".into())).unwrap();
        let st = status(&files[0]).unwrap();
        assert_eq!(st.branch.as_deref(), Some("feature/x"));
        assert!(st.branches.contains(&"main".to_string()));
        run(&files[0], &Op::Switch("main".into())).unwrap();
        assert!(run(&files[0], &Op::Commit("  ".into())).is_err());
    }

    #[test]
    fn conflicting_changes_end_in_a_merge_that_can_be_aborted() {
        if git(Path::new("."), &["--version"]).is_err() {
            return;
        }
        let tmp = scratch("conflict");
        let remote = tmp.0.join("remote.git");
        std::fs::create_dir_all(&remote).unwrap();
        git_ok(&remote, &["init", "--bare", "-b", "main"]);
        let a = tmp.0.join("a");
        init(&a).unwrap();
        identity(&a);
        git_ok(&a, &["checkout", "-b", "main"]);
        git_ok(&a, &["config", "pull.rebase", "false"]);
        let file_a = a.join("c.rustman.json");
        let mut c = sample();
        std::fs::write(&file_a, render(&c, false)).unwrap();
        run(&file_a, &Op::Commit("one".into())).unwrap();
        run(&file_a, &Op::AddRemote(remote.to_string_lossy().into())).unwrap();
        run(&file_a, &Op::Push).unwrap();

        let b = tmp.0.join("b");
        let file_b = clone(&remote.to_string_lossy(), &b).unwrap().remove(0);
        identity(&b);
        git_ok(&b, &["config", "pull.rebase", "false"]);
        c.description = "from b".into();
        std::fs::write(&file_b, render(&c, false)).unwrap();
        run(&file_b, &Op::Commit("b".into())).unwrap();
        run(&file_b, &Op::Push).unwrap();

        c.description = "from a".into();
        std::fs::write(&file_a, render(&c, false)).unwrap();
        run(&file_a, &Op::Commit("a".into())).unwrap();
        assert!(run(&file_a, &Op::Push).is_err(), "rejected: behind the remote");
        assert!(run(&file_a, &Op::Pull).is_err(), "conflict");
        let st = status(&file_a).unwrap();
        assert!(st.merging);
        assert_eq!(st.file, FileState::Conflict);
        assert!(parse(&std::fs::read_to_string(&file_a).unwrap()).unwrap_err().contains("merge conflicts"));
        run(&file_a, &Op::AbortMerge).unwrap();
        let st = status(&file_a).unwrap();
        assert!(!st.merging);
        assert_eq!(st.file, FileState::Clean);
    }
}
